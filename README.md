# Kuroha

Kuroha is a native desktop manga, manhwa, and manhua reader built with Rust and GPUI. It runs as a fast, local-first desktop app with SQLite persistence, built-in AniList and MangaDex discovery, offline chapter archiving, and compatibility with Android Mihon/Tachiyomi extensions through a bundled JVM bridge.

Designed as the desktop counterpart to [Kuroha for Android](https://github.com/xrnix/Kuroha).

> **Beta Notice:** Kuroha Desktop is currently in **beta** (`v0.8.0`). Core reading, library, offline downloads, and extension workflows are in place, though you may still run into rough edges, visual quirks, or source-specific bugs while things are actively polished. If something breaks, please open an issue on [GitHub Issues](https://github.com/xrnix/Kuroha-desktop/issues).

---

## Highlights

- **Explore without extensions** — Browse trending titles, top-rated charts, and recent updates pulled directly from AniList (with automatic MangaDex fallback). Filter by origin (Manga, Manhwa, Manhua), release status, content rating, all 18 official AniList genres, and 24+ themes/demographics. A two-tier memory and disk cache keeps repeat visits instant.
- **Library & custom categories** — Organize your collection across **All**, custom categories, **Read Later**, **On Device**, **Bookmarks**, and **Tracking**. Each custom category has independent toggles for library visibility, feed update sweeps, inclusion in the global `All` tab, auto-downloads, and unread badges.
- **Home & Feed** — Pick up where you left off with a resume hero, reading deck, recently added series, and offline-ready titles. Run background update sweeps across your library and read new chapter releases chronologically in **Feed**.
- **Gallery-grade reader** — Read in **Left-to-Right**, **Right-to-Left**, or continuous **Webtoon** mode with optional page gaps, page preloading, a chapter drawer, a page scrubber, and an auto-hiding floating HUD.
- **Offline downloads** — Queue whole series, all unread chapters, the next N unread chapters, or custom ranges (e.g. `1, 3, 5-10`) as image folders or `.cbz` archives. Pause, resume, or cancel per series. **Library → On Device** and **Downloads → Saved Offline** stay synced automatically.
- **Trackers, Discord & Sync** — Link series to **AniList**, **MyAnimeList**, **Kitsu**, and **MangaUpdates**, broadcast reading status via **Discord Rich Presence** (with optional NSFW hiding), sync across devices with **SyncYomi**, and export or restore `.tachibk` backups.
- **Extension hub & Challenge WebView** — Add extension repositories, manage installed sources, configure per-source preferences, and pass Cloudflare or site challenges inside an embedded WebView (`wry`).

---

## Installation

Download the installer or bundle for your platform from [GitHub Releases](https://github.com/xrnix/Kuroha-desktop/releases). Every release bundles its own trimmed `jlink` Java runtime for the extension bridge—no separate Java installation is needed.

### Linux (Flatpak — recommended)
```bash
flatpak install --user Kuroha-0.8.0-linux-x86_64.flatpak
flatpak run kuroha.xrnix.app
```

For a portable install, extract `Kuroha-0.8.0-linux-x86_64.tar.gz` anywhere and launch `Kuroha/bin/kuroha-reader`.

### Windows
Run `Kuroha-Setup-0.8.0-windows-x86_64.exe` (installs to `Program Files\Kuroha` by default), or extract `Kuroha-0.8.0-windows-x86_64.zip` and run `Kuroha\kuroha-reader.exe`.

### macOS (Apple Silicon)
Open `Kuroha-0.8.0-macos-arm64.dmg` and drag **Kuroha** into **Applications**. Release builds are ad-hoc signed; if Gatekeeper blocks the first launch, right-click **Kuroha** and choose **Open**.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+K` / `Cmd+K` | Open global command palette |
| `Ctrl+B` / `Cmd+B` | Toggle sidebar rail |
| `V` | Switch reader mode (Paged / Webtoon) |
| `F` | Toggle fullscreen inside reader |
| `Arrow Keys` / `Space` | Turn pages or scroll |
| `Esc` | Close open modal, drawer, or reader |

---

## Architecture

Kuroha splits rendering and I/O cleanly between Rust and a sandboxed JVM worker:

```
kuroha-desktop/
├── desktop/              # GPUI UI, SQLite store, download manager, reader, tracker & sync clients
├── crates/kuroha-media/  # Image decoding (AVIF, JXL, WebP, PNG, JPEG), slicing, and archive readers
├── jvm-bridge/           # Lightweight Kotlin/JVM shim executing Mihon/Tachiyomi extension JARs over stdin/stdout JSON-RPC
└── packaging/            # Flatpak manifest, Inno Setup script, macOS Info.plist & DMG packager, icons
```

- **UI & Rendering**: Native GPU-accelerated windowing via [GPUI](https://github.com/zed-industries/zed) with `Geist`, `Google Sans`, and `GeistMono` bundled directly into the binary.
- **Persistence**: Local SQLite (`rusqlite`) with debounced writes, OS keyring integration (`keyring`) for tracker/sync tokens, and `.tachibk` protobuf backup support.
- **Extension Isolation**: Extension JARs run out-of-process in a memory-capped JVM (`-Xmx64m` default, configurable in **Settings → Storage & Network**) so misbehaving sources never crash the UI.

---

## Building from Source

### Prerequisites
- **Rust** (stable, edition 2024)
- **JDK 17+** (for building `jvm-bridge`)
- **NASM** (needed by `rav1d` for AVIF assembly on Linux/Windows)

On **Ubuntu / Debian**, install the system headers first:
```bash
sudo apt update
sudo apt install -y pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libxcb1-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libwayland-dev libasound2-dev libsecret-1-dev libfontconfig1-dev \
  libssl-dev nasm
```

### 1. Build the JVM extension bridge
```bash
cd jvm-bridge
./gradlew installDist
cd ..
```

### 2. Build and run the desktop app
```bash
cargo run --release -p kuroha-reader
```

To run the test suite:
```bash
cargo test --workspace
(cd jvm-bridge && ./gradlew test)
```

---

## Packaging Metadata

| Property | Value |
| --- | --- |
| Application Name | Kuroha |
| Generic Name | Manga Reader |
| Package ID | `kuroha.xrnix.app` |
| Install Directory | `Kuroha` |
| Current Release | `v0.8.0` (Beta) — see [CHANGELOG.md](CHANGELOG.md) |

---

## License

Kuroha is free software released under the [GNU General Public License v3.0](LICENSE).
