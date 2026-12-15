//! HTML helpers shared by the declarative source and the scripting hosts.

use std::collections::BTreeMap;

use scraper::{ElementRef, Html, Selector};
use serde::Serialize;

use crate::error::{Result, VelvetError};

#[derive(Debug, Serialize)]
pub struct NodeData {
    pub text: String,
    pub html: String,
    pub attrs: BTreeMap<String, String>,
}

pub fn element_text(el: ElementRef<'_>) -> String {
    let joined: String = el.text().collect::<Vec<_>>().join(" ");
    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_selector(sel: &str) -> Result<Selector> {
    Selector::parse(sel).map_err(|e| VelvetError::Parse(format!("bad selector `{sel}`: {e}")))
}

/// Runs a CSS selector and returns text, inner HTML and attributes of every match.
pub fn select_all(html: &str, selector: &str) -> Result<Vec<NodeData>> {
    let doc = Html::parse_document(html);
    let sel = parse_selector(selector)?;
    Ok(doc
        .select(&sel)
        .map(|el| NodeData {
            text: element_text(el),
            html: el.inner_html(),
            attrs: el
                .value()
                .attrs()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        })
        .collect())
}

/// Extracts a value from `el` using the `css@attr` mini-language:
///
/// * `"h1"`        – text of the first `h1` below `el`
/// * `"a.t@href"`  – `href` of the first `a.t` below `el`
/// * `"@src"`      – `src` of `el` itself
/// * `"@text"`     – text of `el` itself
pub fn extract(el: ElementRef<'_>, spec: &str) -> Option<String> {
    let (sel, attr) = match spec.rsplit_once('@') {
        Some((s, a)) => (s.trim(), Some(a.trim())),
        None => (spec.trim(), None),
    };
    let target = if sel.is_empty() {
        el
    } else {
        el.select(&Selector::parse(sel).ok()?).next()?
    };
    let value = match attr {
        None | Some("text") => element_text(target),
        Some("html") => target.inner_html(),
        Some(a) => target.value().attr(a)?.to_string(),
    };
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// Like [`extract`] but collects every match (used for genres).
pub fn extract_all(el: ElementRef<'_>, spec: &str) -> Vec<String> {
    let (sel, attr) = match spec.rsplit_once('@') {
        Some((s, a)) => (s.trim(), Some(a.trim())),
        None => (spec.trim(), None),
    };
    let Ok(selector) = Selector::parse(sel) else {
        return Vec::new();
    };
    el.select(&selector)
        .filter_map(|n| {
            let v = match attr {
                None | Some("text") => element_text(n),
                Some(a) => n.value().attr(a)?.to_string(),
            };
            let v = v.trim().to_string();
            (!v.is_empty()).then_some(v)
        })
        .collect()
}

/// Resolves a possibly relative reference against `base`.
pub fn resolve_url(base: &str, href: &str) -> String {
    if href.starts_with("data:") {
        return href.to_string();
    }
    url::Url::parse(base)
        .and_then(|b| b.join(href))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| href.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_modes() {
        let doc = Html::parse_document(
            r#"<div class="c"><a class="t" href="/m/1"> Hello   World </a><img src="x.png"></div>"#,
        );
        let root = doc.select(&Selector::parse(".c").unwrap()).next().unwrap();
        assert_eq!(extract(root, "a.t").as_deref(), Some("Hello World"));
        assert_eq!(extract(root, "a.t@href").as_deref(), Some("/m/1"));
        assert_eq!(extract(root, "img@src").as_deref(), Some("x.png"));
        assert_eq!(extract(root, "nope"), None);
    }

    #[test]
    fn resolves_relative_urls() {
        assert_eq!(resolve_url("https://a.test/x/y", "/z"), "https://a.test/z");
        assert_eq!(resolve_url("https://a.test/x/", "z"), "https://a.test/x/z");
        assert_eq!(resolve_url("https://a.test", "https://b.test/q"), "https://b.test/q");
    }
}
