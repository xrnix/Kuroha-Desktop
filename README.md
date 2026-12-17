# Kuroha

**Kuroha** is a free, open-source, native desktop manga, manhwa, and manhua reader built with **Rust** and **GPUI**. It is designed as a fast, local-first desktop app with SQLite persistence, a native pure-Rust source engine, optional Mihon/Tachiyomi extension compatibility, offline archiving, and true cross-platform sync with [Kuroha for Android](https://github.com/xrnix/Kuroha).

> **Beta Notice:** Kuroha Desktop is in active **beta** (`v0.8.6`). Core reading, library, offline downloads, extension repositories, trackers, and cross-platform sync are in place, though source-specific quirks or rough edges can still happen. Please report issues on [GitHub Issues](https://github.com/xrnix/Kuroha-Desktop/issues).

---

## Key Features

### Native GPU-Accelerated Reader
- **Reading Modes**: **Left-to-Right**, **Right-to-Left**, and continuous **Webtoon** vertical strip mode with configurable page gaps, ultrawide side margins, scroll speed, and auto-detection for long-strip manhwa/manhua.
- **Display & Comfort**: Reader canvas themes (**Default**, **OLED Black**, **Sepia**, **White**), **Night Dimming**, **Warm Eye-Care Tint**, configurable background page preloading, and an auto-hiding floating HUD with a page scrubber and slide-over chapter drawer.
- **Modern Image Pipeline (`kuroha-media`)**: Native decoding for **AVIF** (`rav1d`), **JPEG XL** (`jxl-oxide`), **WebP**, **PNG**, and **JPEG**, webtoon slicing, and local `.cbz` / `.zip` / `.epub` reading with `ComicInfo.xml` metadata parsing.

### Dual Source Engine (Zero Baked-In Sources)
- **No Preloaded Sites**: Kuroha ships with **no baked-in source URLs or content repositories**. You choose and add your own extension repositories in **Extensions**.
- **Pure-Rust Engine (`kuroha-sources`)**: Executes native Tier 1 CMS parsers, Tier 2 declarative specs, and Tier 3 sandboxed QuickJS scripts natively in Rust with warm HTTP/2 connection pooling, gzip/ETag catalog caching, and cached CSS/regex parsing. Supports Ed25519-signed Kuroha repositories (`index.json`) with unified multi-language brand grouping and mirror selection.
- **Mihon / Tachiyomi Compatibility & Auto-Mapping**: Optionally run Android extension JARs (`index.min.json` / `index.pb` repos) inside an isolated, memory-capped JVM bridge. Choose **Rust Only**, **JVM Only**, or **Both** in Settings—inactive engines stay at 0 MB RAM, and switching between **Rust Only** and **JVM Only** automatically maps existing library sources to the active engine without manual migration.
- **Embedded Challenge WebView**: Handle Cloudflare or site verification challenges directly inside an embedded WebView (`wry`).

### Cross-Platform Sync, Trackers & Backups
- **Google Drive Sync (Schema v3)**: Sync your library, exact chapter & page reading progress, categories, bookmarks, tracking links, and sources seamlessly with **Kuroha for Android** using your own Google Drive's private `appDataFolder`. Supports debounced **On change** sync, scheduled intervals (5 min, 15 min, Hourly), or **Manual** sync.
- **SyncYomi**: Built-in support for self-hosted SyncYomi servers.
- **7 Native Trackers**: Link and sync reading progress with **AniList**, **MyAnimeList**, **Kitsu**, **Shikimori**, **Bangumi**, **MangaUpdates**, and **MangaBaka**.
- **Backups & Discord**: Full `.tachibk` protobuf backup export and restore, plus optional **Discord Rich Presence** with NSFW hiding.

### Discovery, Library & Command Palette
- **Explore Without Extensions**: Browse **Trending**, **Top Rated**, and **Recently Updated** catalogs from AniList (with automatic MangaDex fallback), filter by origin, status, content rating, 18 genres, and 24+ themes, or hit **Surprise me** to open a random series from your installed sources (with an optional NSFW toggle in Settings).
- **Library, Categories & Feed**: Organize titles across **All**, custom categories (with per-category visibility, feed sweep, auto-download, and unread-badge flags), **Read Later**, **On Device**, **Bookmarks**, and **Tracking**.
- **Offline Downloads**: Queue whole series, all unread chapters, next N unread, or custom ranges (`1, 3, 5-10`) as image folders or `.cbz` archives with per-series pause, resume, and cancel.
- **Instant Command Palette (`Ctrl+K` / `Cmd+K`)**: Resume recent reads, trigger quick actions, search your library (`#`), browse sources (`@`), or jump to any section (`>`) without touching the mouse.

---

## Privacy & Security

- **100% Local-First**: Your library, history, and preferences live in a local SQLite database (`rusqlite`).
- **Zero Telemetry & No Proprietary Backend**: No analytics, no crash-reporting phone-home, no ads, and no accounts required.
- **Private Cloud Sync**: Google Drive sync uses only the restricted `drive.appdata` scope inside *your own* Google Drive account; OAuth refresh tokens and tracker credentials are stored in your OS keyring (`libsecret` / Keychain / Credential Manager).
- **Incognito & Adult Content Controls**: Global Incognito mode, NSFW-only Incognito mode, Discord NSFW hiding, and a global **Disable NSFW** switch.
- **Open Source**: Licensed under **GPL-3.0** and built transparently via GitHub Actions.

---

## Installation

Download the latest build for your platform from [GitHub Releases](https://github.com/xrnix/Kuroha-Desktop/releases).

### Linux (Flatpak — recommended)
```bash
flatpak install --user Kuroha-0.8.6-linux-x86_64.flatpak
flatpak run kuroha.xrnix.app
```

For a portable install, extract `Kuroha-0.8.6-linux-x86_64.tar.gz` anywhere and run `Kuroha/bin/kuroha-reader`.

### Windows
Run `Kuroha-Setup-0.8.6-windows-x86_64.exe` (installs to `Program Files\Kuroha` by default), or extract `Kuroha-0.8.6-windows-x86_64.zip` and run `Kuroha\kuroha-reader.exe`.

### macOS (Apple Silicon)
Open `Kuroha-0.8.6-macos-arm64.dmg` and drag **Kuroha** into **Applications**. Release builds are ad-hoc signed; if Gatekeeper blocks the first launch, right-click **Kuroha** and choose **Open**.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+K` / `Cmd+K` | Open global Command Palette (`#` series, `@` sources, `>` actions, `Tab` cycle scopes) |
| `Ctrl+B` / `Cmd+B` | Toggle sidebar navigation rail |
| `V` | Switch reader mode (Paged / Webtoon) |
| `F` | Toggle fullscreen inside reader |
| `Arrow Keys` / `Space` | Turn pages or scroll |
| `Esc` | Close open modal, drawer, or reader |

---

## Architecture

```
kuroha-desktop/
├── desktop/                # GPUI UI, SQLite store, download manager, reader, tracker & sync clients
├── crates/kuroha-sources/  # Pure-Rust source engine (Tier 1 CMS, Tier 2 declarative, Tier 3 QuickJS)
├── crates/kuroha-media/    # Image decoding (AVIF, JXL, WebP, PNG, JPEG), slicing, CBZ/EPUB/ComicInfo
├── jvm-bridge/             # Optional Kotlin/JVM worker for Mihon/Tachiyomi extension JARs (JSON-RPC)
└── packaging/              # Flatpak manifest, Inno Setup installer, macOS DMG packager, icons
```

- **UI & Rendering**: Native GPU-accelerated rendering via [GPUI](https://github.com/zed-industries/zed) (Blade backend) with `Geist`, `Google Sans`, and `GeistMono` bundled directly into the binary.
- **Persistence**: Local SQLite (`rusqlite`) with debounced writes, OS keyring integration (`keyring`), and `.tachibk` protobuf backup import/export.
- **Extension Isolation**: Native Rust parsers run in-process with interrupt-guarded QuickJS; optional Mihon/Tachiyomi JARs run out-of-process in a memory-capped JVM (`-Xmx64m` default, configurable in **Settings → Storage & Network**).

---

## Building from Source

### Prerequisites
- **Rust** (stable, edition 2024)
- **NASM** (required by `rav1d` for AVIF assembly on Linux/Windows)
- **JDK 17+** *(optional — only needed if building the `jvm-bridge` worker for Mihon/Tachiyomi JARs)*

On **Ubuntu / Debian**, install the system headers first:
```bash
sudo apt update
sudo apt install -y pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libwayland-dev libasound2-dev libsecret-1-dev libfontconfig1-dev \
  libssl-dev nasm
```

### Build & Run
```bash
# Build and launch the desktop app
cargo run --release -p kuroha-reader

# (Optional) Build the JVM extension bridge for Mihon/Tachiyomi JARs
cd jvm-bridge && ./gradlew installDist && cd ..
```

### Run Tests
```bash
cargo test --workspace
```

---

## Packaging Metadata

| Property | Value |
| --- | --- |
| Application Name | Kuroha |
| Generic Name | Manga Reader |
| Package ID | `kuroha.xrnix.app` |
| Install Directory | `Kuroha` |
| Current Release | `v0.8.6` (Beta) — see [CHANGELOG.md](CHANGELOG.md) |

---

## License

Kuroha is free software released under the [GNU General Public License v3.0](LICENSE).
