# Changelog

All notable changes to **Kuroha Desktop** (`kuroha.xrnix.app`) are documented in this file.

---

## [0.8.6] — 2026-12-17

All-platform release for Linux (Flatpak + Tarball), Windows (Installer + Portable), and macOS (Apple Silicon DMG).

### Manga & Webtoon Reader
- **Unified Continuous Webtoon Strip**: Replaced bottom-scroll chapter jumps with a single multi-chapter `StripPage` list (`ListState::splice`) matching Kuroha Android—next chapters append seamlessly with zero gap, zero scroll reset, automatic chapter/read-state tracking, and a per-chapter bottom progress bar.
- **Instant Paged Chapter Transitions**: Preloaded chapter transitions for LTR and RTL paged reading modes with zero transition delay.
- **Arbitrary Zoom & Controls**: Added pinch-to-zoom, `Ctrl + Scroll`, and `Ctrl + / − / 0` shortcuts across Manga and Webtoon modes with an on/off toggle, plus a full tabbed Reading Settings modal (`Layout & Zoom`, `Display & Filters`, `Controls`) and an animated slide-in/out chapters drawer.
- **Redesigned Reader Chrome**: Floating top/bottom reader HUD with cleaner visual hierarchy, scrubber, and quiet zoom indicator.

### Novel Reader & LNReader Addon
- **Full-Screen Novel Reader**: Native GPUI novel reader with 7 editorial themes, custom novel-only `.ttf`/`.otf` font loading, Bionic Reading, live preview settings modal, and matching animated open/close chapters drawer.
- **LNReader Extension Integration**: Browse, install, and manage LNReader novel plugins directly from Extensions alongside manga sources.

### Google Drive Sync (Android ↔ Desktop SCHEMA 3 Novel Parity)
- **Novel Source & Metadata Sync**: Preserves `NOVEL_*` sources verbatim across desktop/Android sync, excludes local EPUBs, and adds backward-compatible additive SCHEMA 3 fields (`novel_bookmarks`, `novel_highlights`, `novel_reader_prefs`, `installed_novel_plugins`) with LWW merge and local persistence.

### Stats & App-Wide UI Standardization
- **Reading Stats Overhaul**: Dedicated `stats_view` with rich reading analytics and activity metrics.
- **Unified Settings & Modal System**: Applied the recessed dark-card grouped layout (`CLR_BG` cards inside `CLR_SURFACE` with `CLR_RULE` hairline dividers, full-width segmented tabs, and unified headers/scrims) across Manga Settings, Novel Settings, App Settings, Downloads, Save & Organize, Library, Extensions, Explore, and Source Filter modals.

---

## [0.8.5] — 2026-12-16

All-platform release for Linux (Flatpak + Tarball), Windows (Installer + Portable), and macOS (Apple Silicon DMG).

### Source Engine & Performance
- **Automatic Rust ↔ JVM Source Mapping**: Switching between **Rust Only** and **JVM Only** in Settings now automatically remaps existing library sources to the matching source on the active engine—opening titles cleanly without a migration popup (disabled in **Both** mode).
- **Faster Rust Source Loading**:
  - Switched Rust catalog fetches from `identity` to `gzip`/`deflate` (~8.5× smaller payload), added `If-None-Match` ETag (`304 Not Modified`) caching and a 6-hour startup fresh-cache skip, and reused the existing warm `HttpClient` across catalog reloads.
  - Raised per-host HTTP concurrency gate from 2 to 6 (with automatic HTTP 429 throttling), tuned connection pooling (`pool_max_idle_per_host(12)`, `120s` idle timeout), increased cover grid concurrency from 2 to 6, and scaled the Rust source Tokio runtime from 2 to 4 worker threads.
  - Cached compiled CSS `Selector`s and chapter-number `Regex`es in `kuroha-sources::html`, and avoided full `BrandGroup` cloning on every RPC/image call.

### Google Drive Sync (Android ↔ Desktop Parity)
- **Full Library & Category Sync**: Uncategorized pinned library titles now emit and merge cleanly via Android's `t:Default` category, Read Later syncs to `t:Read Later`, and `ShelfCategory.sync_uid` persists Android category UIDs verbatim across SQLite migrations.
- **Full Tracking Section Sync**: Fixed Android ↔ Desktop `ScrobblerService` ID mapping (`Shikimori`, `AniList`, `MAL`, `Kitsu`, `MangaBaka`), added `_gd_id` fallback for Android scrobblings absent from `rep.manga`, included tracked-only titles in **Library → Tracking**, and bumped merge epoch to `v4`.

### UI, Series Preview & Feed
- **Series Detail Preview Overhaul**: Redesigned manga preview layout with a distinct hero/metadata card, cleaner action bar, and improved chapter list presentation.
- **Feed Cutoff Fix & Check Updates**: Feed now filters out chapters released before you added or started reading a series (`started_at = min(added_at, first_read_at)`) and includes a **Check Updates** button directly in the Feed header.
- **App-Wide UI Standardization**: Unified card radii (`12px`), surfaces, hairline borders, and accent headers across Home, Feed, History, Series Detail, and Settings.

---

## [0.8.4] — 2026-12-15

All-platform release for Linux (Flatpak + Tarball), Windows (Installer + Portable), and macOS (Apple Silicon DMG).

### Cross-Platform Google Drive Sync
- **True Android ↔ Desktop Parity**: Fixed reading progress sync so chapter-level page progress no longer overwrites total series read percentage, and added exact page-level (`page_index` / `page_count`) sync across devices.
- **Full Replica Merge**: Resolved missing older Android entries during merge, aligned synced payload fields with Kuroha Android Schema v3, and added debounced **On change** auto-sync alongside 5 min, 15 min, Hourly, and Manual intervals.
- **Cleaner Sync Settings**: Removed redundant OAuth Client ID/Secret input fields (using built-in credentials) and converted **Sync frequency** into an anchored dropdown menu.

### Command Palette, Explore & Settings
- **Command Palette Overhaul**: Instant keyboard-triggered open (no entrance delay), scope switcher (`All`, `Series`, `Sources`, `Actions`), prefix shortcuts (`#`, `@`, `>`), Continue Reading quick resume, SFW-first default source list, and ranked query matching.
- **Direct "Surprise me"**: Picks a random installed source and random series and opens it directly in the series drawer instead of running a title search, with a new **Include NSFW in Surprise me** toggle under **Settings → Privacy & Content**.

### Sources, Reader & Performance
- **Atsumaru Page Ordering**: Fixed scrambled/cut-off page order on certain Atsumaru series.
- **Parser & WebView Hardening**: Updates across `atsumaru`, `comix`, `galleryadults`, `html_cms`, `mangathemesia`, `tier2`, and Cloudflare challenge handling.
- **Cover Grid & Texture Cache**: Improved image decoding, cover grid rendering, and memory management.

---

## [0.8.3] — 2026-12-13

All-platform release for Linux (Flatpak + Tarball), Windows (Installer + Portable), and macOS (Apple Silicon DMG).

### Performance, GPUI & Runtime
- **Low-Memory GPUI Backend**: Switched `gpui` / `gpui_platform` to standalone `xrnix/kuroha-gpui` (`0.2.2` Blade) for reduced idle and active memory usage.
- **CPU Spike Fix**: Guarded `source_browse` pagination trigger to stop scheduling redundant deferred tasks on every render frame.
- **On-Demand JRE & Single-Flight Caching**: Added `jvm_runtime.rs` for on-demand Adoptium JRE provisioning and `flights.rs` single-flight request deduplication.
- **WebKitGTK Memory Tuning**: Stripped `webview_mgr.rs` settings to minimize background WebKit process memory.

### Sync, Trackers, Local Media & Sources
- **Google Drive Sync & Trackers**: Updated `gdrive_sync.rs` toward Android parity with build-time client configuration (`build.rs`) and expanded `tracker_client.rs`.
- **Local Media Metadata**: Added `kuroha-media/src/local_metadata.rs` for `.cbz`/`.zip`/`.epub` and `ComicInfo.xml` metadata parsing.
- **Pure-Rust Source Engine (`kuroha-sources`)**: Added `mangaswat` and `servers` modules, expanded `html.rs` / `tier3` gallery extraction, and improved chapter pagination and Cloudflare error propagation across Tier 1 engines.

---

## [0.8.2] — 2026-12-10

All-platform release for Linux (Flatpak + Tarball), Windows (Installer + Portable), and macOS (Apple Silicon DMG).

### Pure-Rust Source Engine (`kuroha-sources`)
- **Comix Support**: Added native `Comix` Tier 1 engine (`crates/kuroha-sources/src/tier1/comix.rs`) wired into `CmsEngine`.
- **Tier 1 / Tier 2 / Tier 3 Hardening**:
  - Updated HTTP client (`http.rs`) and `source_check` audit tooling.
  - Improved HTML/JSON parsing across `html.rs`, `tier1/` (`madara`, `mangathemesia`, `html_cms`, `keyoapp`, `gigaviewer`, `guya`, `mangaplus`, `mangapill`, `niadd`, `pizzareader`, `solomanga`, `tcbscans`, `toomics`, `duckscans`, `dbmultiverse`, `leagueoflegends`, `mangamillion`, `mangapluscreators`, `rokuhentai`, `thelibraryofohara`), `tier2`, and `tier3` QuickJS fallback paths.
- **Packaging**: Added `v0.8.2` AppStream metadata and bumped desktop/media/installer versions to `0.8.2`.

---

## [0.8.1] — 2026-12-08

### Pure-Rust + QuickJS Engine & Brand Catalog
- **Pure-Rust Source Engine (`kuroha-sources`)**: Added standalone Tier 1 CMS engines (`batoto`, `comiciviewer`, `MangaBox` JSON chapter API, `FmReader` CSS `background-image` + `data-enc` decoding, and dozens of site engines), Tier 2 declarative specs, and Tier 3 embedded QuickJS runtime with interrupt guards.
- **Unified Brand Model & Lazy Bridge**: Grouped language/domain variants into `BrandGroup`s with favicon badges, language toggles, and custom mirror selection (`brand_prefs.json`), plus `SourceEngineMode` (`RustOnly` | `JvmOnly` | `Both`) keeping idle RAM at 0 MB for inactive engines.
- **Unified Repositories**: Single **Add Extension Repository** flow auto-detecting Ed25519-signed Kuroha `index.json` (pinned public key, zero baked-in source URLs) and Mihon/Keiyoushi `index.min.json` / `index.pb`.

### Sync, Reader, Flatpak & Fixes
- **Google Drive Sync**: Added cross-platform Google Drive `appDataFolder` sync compatible with Kuroha Android Schema v3 (loopback OAuth + PKCE, OS keyring refresh token storage, selective sync).
- **Reader & Privacy**: Added reader background themes (`Default`, `OLED Black`, `Sepia`, `White`), night dimming, warm eye-care tint, webtoon side margins, global Incognito mode, and local reading statistics.
- **Flatpak & Network Fixes**: Upgraded Flatpak runtime to GNOME 49, disabled WebKit DMA-BUF renderer for `OffscreenWindow`, fixed `XDG_DATA_HOME` persistence + flush-on-exit, handled gzip/non-UTF-8/protobuf repo-add responses, and fixed Linux `apt-get` timeouts in release CI.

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
