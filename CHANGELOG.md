# Changelog

All notable changes to **RustRinth** are documented in this file.

## [1.1.0] - 2026-12-31

### Added

- A title-bar download widget with live byte and file counts, progress, and the latest completion or error message.
- Quick open, session notification history, keyboard shortcuts and confirmation dialogs for removing profiles, Java records and installed files.
- Custom instance artwork, built-in block illustrations and a compact content table with project artwork, creators and installed versions.
- A single-launcher data lock and process recovery on Windows and Linux. Reopening the launcher checks process identity before restoring a running game.
- Experimental Linux x86-64 packaging for X11 and Wayland, plus a portable Windows ZIP. Both archives include documentation, font licenses and separate SHA-256 checksums.

### Changed

- Replaced the Iced frontend with eframe/egui and OpenGL. Redesigned navigation, window controls, typography, scrollbars and compact layouts.
- Moved Discover filters to the sidebar. Search now waits briefly for typing to stop and ignores superseded results.
- Consolidated account and Java management. Launch defaults now have validation, unsaved-change indicators, Save and Discard.
- Protected shared resources and active instances during launch and play. Conflicting installs and writes are serialized; logs and Stop remain accessible.
- The launcher version, Windows executable metadata, archive names and Modrinth user agent now derive from Cargo metadata.

### Fixed

- Starting or finishing an install no longer moves the current page. Late game status messages no longer restart completed progress.
- Quick installs keep the originally selected instance even if the Discover target changes during the request.
- Updating a disabled project preserves the `.disabled` suffix. Partial install failures refresh installed content, and missing files or failed cleanup are reported.
- Added project path validation and checks for conflicting enable/disable files. Instance deletion now reports filesystem errors before deleting the database record.
- Fixed stale instance artwork and metadata, narrow-window overflow, and incorrect file counts during modpack installation.

### Removed

- `.mrpack` export, per-row version switching and the CPU renderer option. Modpack installation from Discover and bulk content updates remain available.

### Upgrade notes

Close 1.0.0 and any games it launched before upgrading. Back up the data folder first. Microsoft sign-in remains unavailable. See the [README](README.md) for platform requirements and limitations.

## [1.0.0] - 2026-12-26 (MVP Release)

First stable **MVP** release of RustRinth — a lightweight, 100% native pure-Rust (Edition 2024) desktop Minecraft launcher and Modrinth mod manager with zero WebView, zero Electron, zero Tauri, and zero Node.js.

### Added
- **Modrinth-Authentic Native UI (Iced `0.14`)**:
  - Official dark-mode design system tokens (`#16181C` canvas, `#27292E` chrome/cards, `#34363C` raised surfaces, `#1BD96A` brand emerald, `#FF496E` danger, platform loader colors).
  - Desktop shell with `48px` top title/breadcrumb bar (Back/Forward navigation history + tooltips, breadcrumbs, download badge, sidebar toggle), `64px` circular icon rail (Library, Discover, quick instance switcher, `+`, Accounts & Java, Settings), `20px` rounded viewport frame, and collapsible `256px` emerald-tinted right sidebar (`Playing as`, `Running` / `Quick play`, `Java & System`).
  - Pure-Rust anti-aliased SDF icon library (`src/ui/icons.rs`, zero extra dependencies).
  - Animated shimmer skeleton loaders and indeterminate emerald progress bars across Search, Project Detail, Java detection/install, and Instance creation/import.
- **Library & Instance Management**:
  - **"Jump back in"** strip (running first, then most recently played, then highest playtime).
  - **2-column instance grid** with live text search and inline Loader filter pills (`All`, `Fabric`, `NeoForge`, `Forge`, `Quilt`, `Vanilla`).
  - Full support for **Vanilla**, **Fabric**, **Quilt**, **NeoForge**, and **Forge** (including Minecraft `26.4.1`+ with Java 25).
  - Instance detail view with **Content** (toggle enable/disable, remove, check updates, export `.mrpack`), **Logs** (batched stdout/stderr viewer + crash report detection), and **Settings/Overrides** (version/loader switcher, Java path override, RAM, extra JVM args, `pre_launch` / `wrapper` / `post_exit` hooks).
  - Strict `.mrpack` modpack import and export with Zip Slip & symlink protection.
- **Discover Content (Modrinth v2 API)**:
  - Project type pill tabs (`Mods`, `Resource Packs`, `Shaders`, `Modpacks`), MC version/loader filters, pagination, project detail view, cycle-safe required dependency resolution, and one-click install.
- **Accounts & Java**:
  - Local **Offline Accounts** (3–16 chars, deterministic UUIDs) for singleplayer and LAN testing.
  - Automatic Java runtime detection (including existing **Modrinth App** installations), custom executable / folder import, and one-click **Azul Zulu Java 25, 21, and 17** installation.
- **Persistence & Diagnostics**:
  - SQLite WAL database (`0001_init.sql`–`0004_modpacks_and_processes.sql`), 15-minute catalog cache / 24-hour manifest cache, startup stale-process & expired-cache pruning.
  - Structured file logging at `launcher_logs/rustrinth.log` (truncated above 5 MiB; override via `RUST_LOG`).
  - Switchable **GPU (`wgpu`)** and **CPU (`tiny-skia`)** rendering backends plus **Close on Launch** mode to free 100% of launcher RAM/VRAM while playing.
  - Version badge displayed in Settings and the pinned right-sidebar footer; `User-Agent` automatically derives from `CARGO_PKG_VERSION`.

### Performance & Memory Optimizations
- **Fast Cached Launches**: `.verified` and `.extracted` manifest-fingerprinted stamp files skip re-hashing unchanged assets/libraries and skip re-extracting unchanged natives on repeat launches; unhashed loader libraries are reused cleanly instead of re-downloaded.
- **Tighter RAM Footprint**:
  - SQLite pool reduced from `5` to `2` connections with `cache_size = -2000` (~2 MiB cap per connection) and `temp_store = MEMORY`.
  - In-memory decoded icon LRU cache capped at `48` entries (down from `128`), backed by instant SHA-1 disk cache in `icons/`.
  - Built-in SDF icon raster cache reduced from `48×48` to `36×36` RGBA (~44% less memory, still crisp at 12–24px).
  - Live game log buffer capped at `1,000` lines (down from `2,000`), batched into `40`-line widgets (`≤25` widgets) with `shrink_to_fit()` on clear/switch.
  - `icon_inflight` releases spare capacity once idle; shimmer timer (`33ms`) runs only while loading/downloading (**0% idle CPU**).
  - Lean release build profile (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`).

### Fixed
- **Double-launch race guard**: Tracks `launching_ids` so double-clicking Play cannot spawn duplicate launch pipelines (disables the circular Play button with a `"Launching…"` indicator until started/failed).
- **Running/launching delete guard**: Blocks deleting an instance while it is running or launching.
- **Cross-instance log isolation**: Launch status, stdout/stderr, and crash reports only populate the active instance detail buffer; switching instances releases previous log buffers.
- **Duplicate `.mrpack` import guard**: Ignores repeat Import clicks while an import is already running.
- **Right-sidebar scroll layout**: Moved the version/tip footer outside the `scrollable` container so it stays cleanly pinned at the bottom.
- **Previously resolved in MVP**: Fixed duplicate active account card, search/version query arg swap, Minecraft `26.4.1` null feature rules, Fabric `${modrinth.gameVersion}` placeholder & Quilt `versionGroups` lookup, and duplicate JAR on mod update.

### Known Limitations (Post-MVP Roadmap)
- Online **Microsoft sign-in** is intentionally disabled in `1.0.0` until an official Mojang-approved Entra ID Client ID is registered for RustRinth. Use local **Offline Accounts** for singleplayer and LAN play.
