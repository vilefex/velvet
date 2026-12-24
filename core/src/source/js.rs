//! QuickJS-backed extensions.
//!
//! A script defines global functions `popularManga(page)`, `latestUpdates(page)`,
//! `searchManga({query, page})`, `mangaDetails(url)`, `chapterList(url)` and
//! `pageList(url)`. They run synchronously and may use:
//!
//! * `velvet.fetch(urlOrRequest)` → `{status, url, headers, body}`
//! * `velvet.select(html, cssSelector)` → `[{text, html, attrs}]`
//! * `velvet.log(...)`
//! * `velvet.settings` (user settings, string values) and `velvet.adult` (18+ content enabled)

use std::time::{Duration, Instant};

use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime};
use serde_json::Value;

use super::script::{Host, ScriptEngine};
use crate::error::{Result, VelvetError};

const PRELUDE: &str = r#"
globalThis.velvet = {
  fetch: function (req) {
    if (typeof req === 'string') req = { url: req };
    var res = JSON.parse(__velvet_fetch(JSON.stringify(req)));
    if (res.error) throw new Error(res.error);
    return res;
  },
  select: function (html, selector) { return JSON.parse(__velvet_select(html, selector)); },
  log: function () {},
  settings: {},
  adult: false
};
// Default importer: an extension only says which links are its titles (`linkToUrl`).
globalThis.parseLinks = function (links) {
  if (typeof globalThis.linkToUrl !== 'function') return [];
  var byUrl = {}, out = [];
  links.forEach(function (l) {
    var url = globalThis.linkToUrl(l.href);
    if (!url) return;
    var item = Object.prototype.hasOwnProperty.call(byUrl, url) ? byUrl[url] : null;
    if (!item) { item = byUrl[url] = { url: url, title: '', cover_url: null }; out.push(item); }
    if (!item.title && l.title) item.title = l.title;
    if (!item.cover_url && l.cover_url) item.cover_url = l.cover_url;
  });
  return out;
};
globalThis.__velvet_call = function (method, args) {
  var fn = globalThis[method];
  if (typeof fn !== 'function') throw new Error('extension does not implement ' + method);
  return JSON.stringify(fn(args));
};
"#;

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const STACK_LIMIT: usize = 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

pub struct JsEngine {
    code: String,
}

impl JsEngine {
    /// Validates that the script at least parses.
    pub fn new(code: String) -> Result<Self> {
        let engine = Self { code };
        let rt = engine.runtime()?;
        let ctx = Context::full(&rt).map_err(js_err)?;
        ctx.with(|ctx| {
            ctx.eval::<(), _>(PRELUDE).catch(&ctx).map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(engine.code.as_str())
                .catch(&ctx)
                .map_err(|e| e.to_string())
        })
        .map_err(|e| VelvetError::Extension(format!("script failed to load: {e}")))?;
        Ok(engine)
    }

    fn runtime(&self) -> Result<Runtime> {
        let rt = Runtime::new().map_err(js_err)?;
        rt.set_memory_limit(MEMORY_LIMIT);
        rt.set_max_stack_size(STACK_LIMIT);
        let started = Instant::now();
        rt.set_interrupt_handler(Some(Box::new(move || started.elapsed() > CALL_TIMEOUT)));
        Ok(rt)
    }
}

fn js_err(e: rquickjs::Error) -> VelvetError {
    VelvetError::Extension(e.to_string())
}

impl ScriptEngine for JsEngine {
    fn call(&self, method: &str, args: &Value, host: &Host) -> Result<String> {
        let rt = self.runtime()?;
        let ctx = Context::full(&rt).map_err(js_err)?;
        let host = host.clone();
        let settings_js = format!(
            "velvet.settings = {}; velvet.adult = velvet.settings.adult === '1';",
            host.settings.to_json()
        );
        ctx.with(|ctx| -> std::result::Result<String, String> {
            let globals = ctx.globals();
            globals
                .set(
                    "__velvet_fetch",
                    Function::new(ctx.clone(), move |req: String| -> String { host.fetch(&req) })
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            globals
                .set(
                    "__velvet_select",
                    Function::new(ctx.clone(), |ctx: Ctx<'_>, html: String, selector: String| {
                        crate::html::select_all(&html, &selector)
                            .and_then(|nodes| Ok(serde_json::to_string(&nodes)?))
                            .map_err(|e| rquickjs::Exception::throw_message(&ctx, &e.to_string()))
                    })
                    .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;

            ctx.eval::<(), _>(PRELUDE).catch(&ctx).map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(settings_js).catch(&ctx).map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(self.code.as_str())
                .catch(&ctx)
                .map_err(|e| e.to_string())?;

            let invocation = format!(
                "__velvet_call({}, {})",
                serde_json::to_string(method).map_err(|e| e.to_string())?,
                args
            );
            ctx.eval::<String, _>(invocation).catch(&ctx).map_err(|e| e.to_string())
        })
        .map_err(|e| VelvetError::Extension(format!("{method}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::HttpClient;
    use std::sync::Arc;

    fn host() -> (tokio::runtime::Runtime, Host) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let host = Host {
            http: Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
            handle: rt.handle().clone(),
            settings: Arc::new(crate::settings::Settings::default()),
            rewrite: None,
        };
        (rt, host)
    }

    #[test]
    fn runs_script_with_select() {
        let (_rt, host) = host();
        let engine = JsEngine::new(
            r#"
            function popularManga(page) {
              var nodes = velvet.select('<ul><li><a href="/m/1">One</a></li></ul>', 'li a');
              return { mangas: nodes.map(function (n) { return { url: n.attrs.href, title: n.text }; }),
                       has_next: page < 3 };
            }
            "#
            .into(),
        )
        .unwrap();
        let out = engine.call("popularManga", &serde_json::json!(1), &host).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mangas"][0]["title"], "One");
        assert_eq!(v["has_next"], true);
    }

    #[test]
    fn reports_missing_method_and_syntax_errors() {
        let (_rt, host) = host();
        let engine = JsEngine::new("function a(){}".into()).unwrap();
        let err = engine.call("pageList", &serde_json::json!("x"), &host).unwrap_err();
        assert!(err.to_string().contains("does not implement"));
        assert!(JsEngine::new("function (".into()).is_err());
    }

    #[test]
    fn interrupts_are_per_runtime_and_scripts_are_isolated() {
        let (_rt, host) = host();
        let engine = JsEngine::new("var n = 0; function popularManga(){ n++; return n; }".into()).unwrap();
        for _ in 0..2 {
            assert_eq!(engine.call("popularManga", &serde_json::json!(1), &host).unwrap(), "1");
        }
    }
}
