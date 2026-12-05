# Changelog

All notable changes to **Kuroha Desktop** (`kuroha.xrnix.app`) are documented in this file.

---

## [0.8.0] — 2026-12-06 (First Public Beta)

This is the first public beta release of **Kuroha Desktop** for Linux, Windows, and macOS (Apple Silicon).

### Discovery & Source Browsing
- **Explore without extensions**: Built-in **Trending**, **Top Rated**, and **Recently Updated** feeds powered by AniList GraphQL with automatic MangaDex fallback.
- **Explore & Source Filters**: Matching 720px filter modals supporting origin (Manga, Manhwa, Manhua), release status, content rating, all 18 official AniList genres, and 24+ themes/demographics.
- **Two-tier caching**: Memory + `blake3`-keyed disk cache (30-minute fresh TTL, 24-hour stale-while-revalidate) with background prefetching for instant repeat navigation.
- **Source Browse overhaul**: 6-column full-bleed cover grid, pinned header with editorial underline tabs, `SAVED` badges on library titles, and unified Source Filters.

### Home, Library & Feed
- **Home**: Resume-reading hero card, active reading deck, recently added titles, and offline-ready shelf.
- **Library & Categories**: Organize titles across **All**, custom categories, **Read Later**, **On Device**, **Bookmarks**, and **Tracking**.
- **Per-category flags**: Configure visibility, feed update sweeps, inclusion in `All`, automatic chapter downloads, and unread badge hiding per custom category.
- **Feed & History**: Background library update sweeps with chronological chapter release feed and reading history tracking.

### Series Overview & Reader
- **Series Detail**: Clean metadata layout, **Save & Organize** modal (`In Library`, `Bookmark`, `Read Later`, and custom categories), and a dedicated **Download Chapters** modal (all unread, next N unread, or custom chapter ranges like `1, 3, 5-10`).
- **Gallery-grade GPUI Reader**:
  - **Left-to-Right**, **Right-to-Left**, and continuous **Webtoon** reading modes with optional page gaps and page preloading.
  - Auto-hiding floating gallery top bar, floating bottom pill dock with page scrubber, continuous `2px` bottom progress hairline, slide-over **Chapters** drawer, and floating **Reader Display** settings modal.
  - Keyboard navigation (`V` to toggle mode, `F` for fullscreen, `Arrow Keys` / `Space` to turn pages or scroll, `Esc` to close).

### Offline Downloads & Storage Sync
- **Download Queue**: Multi-chapter queuing as image folders or portable `.cbz` archives, with per-series pause, resume, and cancel controls.
- **Live Offline Sync**: **Library → On Device** and **Downloads → Saved Offline** stay synchronized automatically whenever chapters are downloaded or deleted.
- **Image Pipeline (`kuroha-media`)**: Native decoding for AVIF (`rav1d`), JPEG XL, WebP, PNG, and JPEG, plus webtoon slicing and CBZ/archive handling.

### Extensions, Trackers, Sync & Backups
- **Sandboxed JVM Extension Bridge**: Runs Android Mihon/Tachiyomi extension JARs out-of-process over stdin/stdout JSON-RPC inside a bundled, memory-capped `jlink` Java 21 runtime.
- **Extension Hub**: Add extension repositories, install/remove extensions, configure per-source preferences, and solve Cloudflare or site challenges in an embedded WebView (`wry`).
- **Trackers & Discord RPC**: Sync reading progress with **AniList**, **MyAnimeList**, **Kitsu**, and **MangaUpdates** (tokens stored via OS keyring), and broadcast activity to **Discord Rich Presence** with optional NSFW privacy filtering.
- **Sync & Backups**: Cross-device sync via **SyncYomi** and `.tachibk` protobuf backup export/restore.

### UI, Motion & Settings
- **Dark & Light Themes**: Switchable in **Settings → Appearance**.
- **Consistent Iconography & Motion**: Unified Lucide SVG icon set, pinned settings rail with independent pane scrolling, smooth animated pill toggles, and unhurried editorial motion curves (`420ms` sidebar glide with active brass detent).

### Packaging & Installers
- **Linux**: Flatpak bundle (`Kuroha-0.8.0-linux-x86_64.flatpak`, app ID `kuroha.xrnix.app`) and portable tarball (`Kuroha-0.8.0-linux-x86_64.tar.gz`).
- **Windows**: Inno Setup installer (`Kuroha-Setup-0.8.0-windows-x86_64.exe`, installs to `Program Files\Kuroha`) and portable archive (`Kuroha-0.8.0-windows-x86_64.zip`).
- **macOS (Apple Silicon)**: Drag-and-drop disk image (`Kuroha-0.8.0-macos-arm64.dmg`) containing `Kuroha.app`.
- **Verification**: `SHA256SUMS.txt` included with every release.

### Known Beta Notes
- First public beta (`v0.8.0`): expect occasional UI quirks, edge cases in third-party extensions, and ongoing refinements across platforms.
- macOS builds are ad-hoc signed; right-click **Kuroha** → **Open** on first launch if Gatekeeper prompts.
