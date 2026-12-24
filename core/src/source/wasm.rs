//! WebAssembly extensions (interpreted with `wasmi`, so they also run on iOS
//! where JIT compilation is forbidden).
//!
//! ABI (all strings are UTF-8 JSON, pointers are into the guest's memory):
//!
//! guest exports
//! * `memory`
//! * `alloc(len: i32) -> i32`
//! * `call(method_ptr, method_len, args_ptr, args_len) -> i64` – result packed
//!   as `(ptr << 32) | len`, `0` meaning failure
//!
//! host imports (module `velvet`)
//! * `fetch(req_ptr: i32, req_len: i32) -> i64` – same packing; the host
//!   allocates the response inside the guest through `alloc`

use serde_json::Value;
use wasmi::{Caller, Config, Engine, Extern, Linker, Memory, Module, Store};

use super::script::{Host, ScriptEngine};
use crate::error::{Result, VelvetError};

const FUEL: u64 = 2_000_000_000;
const MAX_RESULT: usize = 32 * 1024 * 1024;

pub struct WasmEngine {
    engine: Engine,
    module: Module,
}

struct State {
    host: Host,
}

impl WasmEngine {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module =
            Module::new(&engine, bytes).map_err(|e| VelvetError::Extension(format!("invalid wasm module: {e}")))?;
        for export in ["memory", "alloc", "call"] {
            if module.get_export(export).is_none() {
                return Err(VelvetError::Extension(format!("wasm module must export `{export}`")));
            }
        }
        Ok(Self { engine, module })
    }
}

fn ext_err(e: impl std::fmt::Display) -> VelvetError {
    VelvetError::Extension(e.to_string())
}

fn pack(ptr: i32, len: usize) -> i64 {
    ((ptr as u32 as i64) << 32) | (len as u32 as i64)
}

fn unpack(v: i64) -> (usize, usize) {
    (((v as u64) >> 32) as usize, (v as u64 & 0xffff_ffff) as usize)
}

fn read(memory: &Memory, store: impl wasmi::AsContext, ptr: usize, len: usize) -> Result<Vec<u8>> {
    if len > MAX_RESULT {
        return Err(VelvetError::Extension("wasm result too large".into()));
    }
    let mut buf = vec![0u8; len];
    memory.read(store, ptr, &mut buf).map_err(ext_err)?;
    Ok(buf)
}

impl ScriptEngine for WasmEngine {
    fn call(&self, method: &str, args: &Value, host: &Host) -> Result<String> {
        let mut store = Store::new(&self.engine, State { host: host.clone() });
        store.set_fuel(FUEL).map_err(ext_err)?;

        let mut linker = Linker::<State>::new(&self.engine);
        linker
            .func_wrap(
                "velvet",
                "fetch",
                |mut caller: Caller<'_, State>, ptr: i32, len: i32| -> i64 {
                    let run = |caller: &mut Caller<'_, State>| -> Result<i64> {
                        let memory = caller
                            .get_export("memory")
                            .and_then(Extern::into_memory)
                            .ok_or_else(|| ext_err("no memory export"))?;
                        let req = read(&memory, &*caller, ptr as u32 as usize, len as u32 as usize)?;
                        let req = String::from_utf8(req).map_err(ext_err)?;
                        let response = caller.data().host.fetch(&req).into_bytes();
                        let alloc = caller
                            .get_export("alloc")
                            .and_then(Extern::into_func)
                            .ok_or_else(|| ext_err("no alloc export"))?
                            .typed::<i32, i32>(&*caller)
                            .map_err(ext_err)?;
                        let dst = alloc.call(&mut *caller, response.len() as i32).map_err(ext_err)?;
                        memory
                            .write(&mut *caller, dst as u32 as usize, &response)
                            .map_err(ext_err)?;
                        Ok(pack(dst, response.len()))
                    };
                    run(&mut caller).unwrap_or(0)
                },
            )
            .map_err(ext_err)?;

        let instance = linker
            .instantiate(&mut store, &self.module)
            .and_then(|pre| pre.start(&mut store))
            .map_err(ext_err)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| ext_err("no memory export"))?;
        let alloc = instance.get_typed_func::<i32, i32>(&store, "alloc").map_err(ext_err)?;
        let entry = instance
            .get_typed_func::<(i32, i32, i32, i32), i64>(&store, "call")
            .map_err(ext_err)?;

        let args_json = args.to_string();
        let put = |store: &mut Store<State>, data: &[u8]| -> Result<i32> {
            let ptr = alloc.call(&mut *store, data.len() as i32).map_err(ext_err)?;
            memory.write(&mut *store, ptr as u32 as usize, data).map_err(ext_err)?;
            Ok(ptr)
        };
        let m_ptr = put(&mut store, method.as_bytes())?;
        let a_ptr = put(&mut store, args_json.as_bytes())?;

        let packed = entry
            .call(&mut store, (m_ptr, method.len() as i32, a_ptr, args_json.len() as i32))
            .map_err(|e| VelvetError::Extension(format!("{method}: {e}")))?;
        if packed == 0 {
            return Err(VelvetError::Extension(format!("{method}: extension reported failure")));
        }
        let (ptr, len) = unpack(packed);
        let out = read(&memory, &store, ptr, len)?;
        String::from_utf8(out).map_err(ext_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::HttpClient;
    use std::sync::Arc;
    use std::time::Duration;

    const RESULT: &str = r#"{"mangas":[{"url":"/w/1","title":"From Wasm"}],"has_next":false}"#;

    fn module() -> Vec<u8> {
        let wat = format!(
            r#"(module
                (memory (export "memory") 1)
                (data (i32.const 64) "{}")
                (global $bump (mut i32) (i32.const 4096))
                (func (export "alloc") (param $len i32) (result i32)
                    (local $p i32)
                    (local.set $p (global.get $bump))
                    (global.set $bump (i32.add (global.get $bump) (local.get $len)))
                    (local.get $p))
                (func (export "call") (param i32 i32 i32 i32) (result i64)
                    (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const {}))))"#,
            RESULT.replace('"', "\\\""),
            RESULT.len()
        );
        wat::parse_str(wat).unwrap()
    }

    #[test]
    fn calls_into_guest() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let host = Host {
            http: Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
            handle: rt.handle().clone(),
            settings: std::sync::Arc::new(crate::settings::Settings::default()),
            rewrite: None,
        };
        let engine = WasmEngine::new(&module()).unwrap();
        let out = engine.call("popularManga", &serde_json::json!(1), &host).unwrap();
        assert_eq!(out, RESULT);
    }

    #[test]
    fn rejects_modules_without_abi() {
        let bytes = wat::parse_str("(module (memory (export \"memory\") 1))").unwrap();
        assert!(WasmEngine::new(&bytes).is_err());
        assert!(WasmEngine::new(b"not wasm").is_err());
    }
}
