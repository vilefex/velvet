<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Иконка Velvet">
</p>

<h1 align="center">Velvet</h1>

<p align="center">
  Быстрая расширяемая читалка манги для iOS в духе Mihon.<br>
  Swift + UIKit поверх ядра на Rust.
</p>

<p align="center">
  <a href="https://github.com/vilefex/velvet/actions/workflows/ci.yml"><img src="https://github.com/vilefex/velvet/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/vilefex/velvet/releases"><img src="https://img.shields.io/github/v/release/vilefex/velvet?label=release" alt="Последний релиз"></a>
  <img src="https://img.shields.io/badge/iOS-16%2B-black?logo=apple" alt="iOS 16+">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="Лицензия MIT"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Русский</b>
</p>

---

## ✨ Возможности

| | |
|---|---|
| 📚 **Библиотека** | Категории, обновления, история, выбор переводчика для тайтла |
| 📖 **Читалка** | Постраничный режим слева направо и справа налево с зумом, вебтун с автопрокруткой, до 120 Гц |
| 🧩 **Расширения** | CSS-правила, JavaScript (QuickJS) или WebAssembly (wasmi), со своими фильтрами |
| 🔄 **Трекеры** | MangaBaka, MyAnimeList, AniList, Kitsu, MangaUpdates, Shikimori¹, Bangumi¹, Hikka |
| ⬇️ **Офлайн** | Скачивание по главам с сохраняемой очередью и библиотекой загрузок |
| 💾 **Бэкапы** | Проверяемые файлы `.velvetbackup`, восстановление слиянием или заменой |
| 🌙 **Фон** | Автообновление библиотеки через `BGTaskScheduler` |

<sub>¹ Нужна сборка с зарегистрированным приложением и брокером токенов, см. <a href="docs/TRACKER_APPS.md">TRACKER_APPS.md</a>.</sub>

## 📲 Установка

1. Скачайте **`velvet.ipa`** из [релизов](https://github.com/vilefex/velvet/releases).
2. Подпишите и установите через AltStore, Sideloadly или свой профиль.
3. Добавьте репозиторий расширений.

> IPA **не подписан**: без переподписи он не установится.

## 🧩 Расширения

В самом приложении источников **нет**. Откройте *Browse → Extensions → +* и вставьте ссылку:

```text
https://raw.githubusercontent.com/vilefex/velvet/main/extensions/index.json
```

| Язык | Источники |
|---|---|
| 🇷🇺 Русский | MangaLib · Senkuro · InkStory · MangaBuff · COM-X · Remanga · MangaPoisk · ReadManga |
| 🇬🇧 Английский | MangaDex · MangaPill · Weeb Central |

Подробности: [SOURCES.md](docs/SOURCES.md). Как написать своё расширение: [EXTENSIONS.md](docs/EXTENSIONS.md).

> [!WARNING]
> Скрипт импорта аккаунта выполняется на странице сайта, где вы авторизованы. Ставьте расширения только из
> репозиториев, которым доверяете.

## 🛠 Сборка из исходников

Нужны macOS с Xcode 15+ и [rustup](https://rustup.rs).

```bash
brew install xcodegen
rustup toolchain install stable

scripts/build-ios.sh                  # Rust -> XCFramework + Swift-биндинги
(cd ios && xcodegen generate)         # создаёт ios/Velvet.xcodeproj
open ios/Velvet.xcodeproj
```

Неподписанный IPA (`build/ipa/velvet.ipa`) собирает `scripts/package-ipa.sh`.
Тесты ядра запускаются на любой ОС: `cargo test --workspace`.

## 🚀 Релизы

Тег `v*` публикует GitHub Release, к которому прикреплён **только `velvet.ipa`**:

```bash
git tag v0.1.0
git push origin v0.1.0
```

Архивы *Source code* GitHub добавляет к каждому релизу сам. Сборки для симулятора и фреймворк остаются в
артефактах workflow (`velvet-ios`) 30 дней.

Перед тегом укажите ту же версию в `MARKETING_VERSION` в [`ios/project.yml`](ios/project.yml), иначе проверка
обновлений в приложении будет сравнивать со старым номером.

## 📚 Документация (на английском)

[Возможности](docs/FEATURES.md) · [Источники](docs/SOURCES.md) · [Расширения](docs/EXTENSIONS.md) ·
[Архитектура](docs/ARCHITECTURE.md) · [Приложения трекеров](docs/TRACKER_APPS.md) ·
[Брокер токенов](server/token-broker/README.md)

## ⚖️ Лицензия

[MIT](LICENSE) © 2026 vilefex. Velvet — независимая реализация: проект не связан с Mihon и не содержит его
кода. За установленные расширения и соблюдение правил сайтов отвечает пользователь.
