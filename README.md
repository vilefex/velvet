<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Velvet app icon">
</p>

<h1 align="center">Velvet</h1>

<p align="center">
  A fast, extensible manga reader for iOS in the spirit of Mihon.<br>
  Swift + UIKit on top of a Rust core.
</p>

<p align="center">
  <a href="https://github.com/vilefex/velvet/actions/workflows/ci.yml"><img src="https://github.com/vilefex/velvet/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/vilefex/velvet/releases"><img src="https://img.shields.io/github/v/release/vilefex/velvet?label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/iOS-16%2B-black?logo=apple" alt="iOS 16+">
  <img src="https://img.shields.io/badge/Swift-5-F05138?logo=swift&logoColor=white" alt="Swift 5">
  <img src="https://img.shields.io/badge/core-Rust-000000?logo=rust" alt="Rust core">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

<p align="center">
  <b>English</b> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <a href="#-features">Features</a> ·
  <a href="#-install">Install</a> ·
  <a href="#-extensions">Extensions</a> ·
  <a href="#-build-from-source">Build</a> ·
  <a href="#-documentation">Docs</a>
</p>

---

## ✨ Features

| | |
|---|---|
| 📚 **Library** | Categories, updates, history, per-title translator choice |
| 📖 **Reader** | Paged left-to-right / right-to-left with zoom, webtoon mode with auto-scroll, up to 120 Hz |
| 🧩 **Extensions** | Declarative CSS rules, JavaScript (QuickJS) or WebAssembly (wasmi), with their own Browse filters |
| 🔄 **Tracking** | MangaBaka, MyAnimeList, AniList, Kitsu, MangaUpdates, Shikimori¹, Bangumi¹, Hikka |
| ⬇️ **Offline** | Per-chapter downloads with a persistent queue and a Downloads library |
| 💾 **Backups** | Verified `.velvetbackup` files with merge or replace restore |
| 🌙 **Background** | Automatic library updates through `BGTaskScheduler` |

<sub>¹ Needs a build with a registered application and a token broker, see <a href="docs/TRACKER_APPS.md">TRACKER_APPS.md</a>.</sub>

## 📲 Install

1. Download **`velvet.ipa`** from [Releases](https://github.com/vilefex/velvet/releases).
2. Sign and install it with AltStore, Sideloadly or your own provisioning profile.
3. Add the extension repository (below).

> The IPA is **unsigned**: it cannot be installed without re-signing.

## 🧩 Extensions

Velvet ships **no content sources** inside the app. To add the ready-made ones, open
*Browse → Extensions → +* and paste this repository URL:

```text
https://raw.githubusercontent.com/vilefex/velvet/main/extensions/index.json
```

| Language | Sources |
|---|---|
| 🇬🇧 English | MangaDex · MangaPill · Weeb Central |
| 🇷🇺 Russian | MangaLib · Senkuro · InkStory · MangaBuff · COM-X · Remanga · MangaPoisk · ReadManga |

Details for each source are in [SOURCES.md](docs/SOURCES.md). To write your own, start with
[EXTENSIONS.md](docs/EXTENSIONS.md) and the samples in [`examples/extensions`](examples/extensions).

> [!WARNING]
> An extension's account import script runs inside the signed-in site page. Only install extensions from
> repositories you trust.

## 🏗 Architecture

| Layer | Tech |
|---|---|
| UI (lists, reader) | Swift + UIKit, diffable data sources, ProMotion-aware |
| Core (network, parsers, cache, database, extension engine) | Rust (`velvet-core`) |
| Bridge | [UniFFI](https://mozilla.github.io/uniffi-rs/) proc-macros, Swift bindings are generated |
| Extensions | CSS rules · QuickJS · wasmi |

```text
core/              Rust crate velvet-core (+ unit tests)
uniffi-bindgen/    tiny binary that runs the UniFFI generator
ios/               Swift app (XcodeGen spec in ios/project.yml)
extensions/        ready-made sources and their repository index
examples/          sample extensions
server/            token broker: keeps tracker client secrets off the device
scripts/           build-ios.sh (XCFramework + bindings), package-ipa.sh
docs/              documentation
.github/           CI and releases
```

## 🛠 Build from source

Requires macOS with Xcode 15+ and [rustup](https://rustup.rs).

```bash
brew install xcodegen
rustup toolchain install stable

scripts/build-ios.sh                  # Rust -> XCFramework + Swift bindings
(cd ios && xcodegen generate)         # creates ios/Velvet.xcodeproj
open ios/Velvet.xcodeproj             # run on a simulator or device
```

To make the unsigned IPA (`build/ipa/velvet.ipa`), run `scripts/package-ipa.sh` after the first two steps.

The core builds and tests on any OS:

```bash
cargo test --workspace
```

## 🚀 CI and releases

[`ci.yml`](.github/workflows/ci.yml) checks formatting, Clippy and tests on Linux, tests the token broker,
then builds and tests the app on macOS.

Pushing a `v*` tag publishes a GitHub Release with **one attached file, `velvet.ipa`**:

```bash
git tag v0.1.0
git push origin v0.1.0
```

GitHub adds its own *Source code* archives to every release. Simulator and framework builds stay available
as workflow artifacts (`velvet-ios`) for 30 days.

The app's version is `MARKETING_VERSION` in [`ios/project.yml`](ios/project.yml). Set it to match the tag
before tagging, otherwise the in-app update check compares against the old number.

## 📚 Documentation

| Document | About |
|---|---|
| [Features](docs/FEATURES.md) | Tracking, backups, downloads, filters, background updates |
| [Sources](docs/SOURCES.md) | Ready-made sources and their settings |
| [Extensions](docs/EXTENSIONS.md) | Writing your own extension |
| [Architecture](docs/ARCHITECTURE.md) | How the app is put together |
| [Tracker apps](docs/TRACKER_APPS.md) | Registering OAuth applications (maintainers) |
| [Token broker](server/token-broker/README.md) | Running the secrets service |

## 🤝 Feedback

Found a bug? [Open an issue](https://github.com/vilefex/velvet/issues/new). In the app, *More → Velvet* also
links to the repository and checks for updates.

## ⚖️ License and disclaimer

[MIT](LICENSE) © 2026 vilefex.

Velvet is an independent, from-scratch implementation. It is not affiliated with Mihon and contains none of
its code. You are responsible for the extensions you install and for respecting the terms of the sites they
access.
