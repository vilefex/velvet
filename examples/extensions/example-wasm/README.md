<sub>[← README](../../../README.md) · [Extension guide](../../../docs/EXTENSIONS.md)</sub>

# 🧱 Wasm extensions

A Wasm extension is any module that exports the ABI described in
[`docs/EXTENSIONS.md`](../../../docs/EXTENSIONS.md#webassembly) (`memory`, `alloc`, `call`) and optionally
imports `velvet.fetch`. It can be written in Rust, Zig, C, AssemblyScript and others.

## Manifest

```json
{ "id": "my.wasm", "name": "My source", "lang": "en", "version": 1,
  "base_url": "https://example.org", "kind": "wasm", "entry": "source.wasm" }
```

## Runtime

The Rust core interprets the module with `wasmi` (no JIT, so it is allowed on iOS) with a fuel limit that stops
runaway modules.
