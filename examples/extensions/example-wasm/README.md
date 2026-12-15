# Wasm extensions

A Wasm extension is any module exporting the ABI described in
[`docs/EXTENSIONS.md`](../../../docs/EXTENSIONS.md) (`memory`, `alloc`, `call`)
and optionally importing `velvet.fetch`. It can be written in Rust, Zig, C,
AssemblyScript, … Manifest:

```json
{ "id": "my.wasm", "name": "My source", "lang": "en", "version": 1,
  "base_url": "https://example.org", "kind": "wasm", "entry": "source.wasm" }
```

The Rust core interprets the module with `wasmi` (no JIT, so it is allowed on
iOS) with a fuel limit that stops runaway modules.
