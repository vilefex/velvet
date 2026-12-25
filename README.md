<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Velvet app icon">
</p>

<h1 align="center">Velvet</h1>

A manga reader for iOS in the spirit of Mihon: library, updates, history,
categories, extensions, and a fast reader (paged LTR/RTL with zoom, webtoon with
auto-scroll).

| Layer | Tech |
|-------|------|
| UI (lists, reader) | Swift + UIKit, diffable data sources, ProMotion-aware |
| Core (network, parsers, cache, database, extension engine) | Rust (`velvet-core`) |
| Bridge | [UniFFI](https://mozilla.github.io/uniffi-rs/) proc-macros – Swift bindings are generated |
| Extensions | declarative CSS rules · JavaScript (QuickJS) · WebAssembly (wasmi) |

Velvet is an independent, from-scratch implementation. It is not affiliated
with Mihon and contains none of its code. Velvet ships **no content sources**;
you are responsible for the extensions you install and for respecting the terms of
the sites they access.

## Layout

```
core/            Rust crate `velvet-core` (+ unit tests)
uniffi-bindgen/  tiny binary that runs the UniFFI generator
ios/             Swift app (XcodeGen spec in ios/project.yml)
scripts/         build-ios.sh (XCFramework + bindings), package-ipa.sh
examples/        sample extensions and a repository index
server/          token-broker: keeps tracker client secrets off the device (docs/TRACKER_APPS.md)
docs/            ARCHITECTURE.md, EXTENSIONS.md, FEATURES.md, TRACKER_APPS.md
.github/         CI: Rust checks + iOS artifacts
```

## Build (macOS, Xcode 15+)

```bash
brew install xcodegen
rustup toolchain install stable

scripts/build-ios.sh                         # Rust -> XCFramework + ios/Generated/velvet_core.swift
(cd ios && xcodegen generate)                # creates ios/Velvet.xcodeproj
open ios/Velvet.xcodeproj                    # run on a simulator or device
```

Core only (any OS): `cargo test --workspace`.

## CI artifacts

`.github/workflows/ci.yml` runs `fmt`, `clippy` and tests on Linux, then on macOS:

* `VelvetCoreFFI.xcframework.zip` + `velvet_core.swift` (the UniFFI output)
* `Velvet-simulator.app.zip`
* `Velvet-unsigned.ipa` – re-sign with AltStore / Sideloadly / your own profile

Pushing a tag `v*` also publishes these files as a GitHub Release.

## Extensions

See [docs/EXTENSIONS.md](docs/EXTENSIONS.md). In the app: *Browse → Extensions → +*,
then add a repository `index.json` or a manifest URL. Samples live in
`examples/extensions`.

### Ready-made sources

`extensions/` holds MangaDex, MangaPill, Weeb Central (en) and MangaLib, Senkuro, InkStory,
MangaBuff, COM-X, Remanga, MangaPoisk, ReadManga (ru). See [docs/SOURCES.md](docs/SOURCES.md).

## Status / roadmap

Implemented: library with categories, chapter sync, read progress, history,
updates, reader (paged/webtoon), extensions (3 kinds), image cache, **tracking services**
(MangaBaka, MyAnimeList, AniList, Kitsu, MangaUpdates, Shikimori, Bangumi, Hikka - connect with one tap through the
service's own login page), **backups**, **offline downloads** (per-chapter download buttons, a Downloads library of
titles that opens in the regular reader, fully offline), **extension-provided Browse filters** and **background library updates**
(BGTaskScheduler). See [docs/FEATURES.md](docs/FEATURES.md).

## License

MIT, see [LICENSE](LICENSE).
