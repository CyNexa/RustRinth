# RustRinth — Detailed Implementation Plan & Architecture Roadmap

> [!NOTE]
> **Status:** Completed — Phases 1–5 core architecture and modules are implemented in pure Rust (`src/paths.rs`, `src/db.rs`, `src/api/`, `src/net/`, `src/auth/`, `src/launcher/`, `src/pack/`, `src/ui/`) with migrations `0001`–`0004`, and the temporary `reference/` directory has been removed. See [README.md](file:///e:/RustRinth/README.md) for the current project overview and usage instructions. The document below is preserved as the architectural design record.

> **Purpose:** An actionable, phased, beginner-friendly Rust roadmap for **RustRinth**—a lightweight, 100% native desktop Minecraft launcher and Modrinth mod manager built with **Rust (Edition 2024)** and **Iced `0.14`**.
>
> This document audits our initial plan ([native_rust_modrinth_launcher_plan.md](file:///e:/RustRinth/native_rust_modrinth_launcher_plan.md)) against the real Modrinth desktop monorepo extracted into `reference/modrinth-code/` (commit `40db6f5`, Rust Edition 2024), aligns with the existing scaffold in `src/`, `Cargo.toml`, and `migrations/0001_init.sql`, and lays out Phases 1 → 5 in incremental, self-learning-friendly steps.

---

## Table of Contents

1. [Current Scaffold Status](#1-current-scaffold-status)
2. [Audit: Initial Plan vs. Real Modrinth Internals](#2-audit-initial-plan-vs-real-modrinth-internals)
3. [Architecture & Modrinth Feature Parity Matrix](#3-architecture--modrinth-feature-parity-matrix)
4. [SQLite Schema Evolution Plan](#4-sqlite-schema-evolution-plan)
5. [Detailed Phased Roadmap (Phase 1 → Phase 5)](#5-detailed-phased-roadmap-phase-1--phase-5)
6. [Risks, Pitfalls & Mitigations](#6-risks-pitfalls--mitigations)
7. [Testing & Verification Strategy](#7-testing--verification-strategy)

---

## 1. Current Scaffold Status

The workspace already contains a clean starter scaffold matching the initial plan:

| File | Current Status |
| :--- | :--- |
| [Cargo.toml](file:///e:/RustRinth/Cargo.toml) | Rust Edition `2024`, crate name `rustrinth` `0.1.0`. Dependencies: `iced 0.14` (`tokio`, `image`, `wgpu`, `tiny-skia`), `tokio 1` (`full`), `sqlx 0.8` (`runtime-tokio`, `sqlite`), `reqwest 0.12` (`json`, `stream`), `serde 1` (`derive`), `serde_json 1`, `anyhow 1`, `thiserror 2`, `directories 6`. |
| [migrations/0001_init.sql](file:///e:/RustRinth/migrations/0001_init.sql) | Defines `instances`, `instance_projects`, and `settings` (seeded with `renderer = 'gpu'` and `close_on_launch = 'false'`). |
| [src/main.rs](file:///e:/RustRinth/src/main.rs) | Resolves OS data dir (`rustrinth.db`), opens SQLite + runs migrations on a short-lived current-thread Tokio runtime, drops it before `unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") }`, builds `ModrinthClient`, launches `ui::run`. |
| [src/db.rs](file:///e:/RustRinth/src/db.rs) | `RendererMode`, `AppSettings`, `Instance`, `InstanceProject`, `Database` (`connect`, `connect_in_memory`, `run_migrations`, settings CRUD, `list_instances`). Includes 2 async unit tests. |
| [src/api.rs](file:///e:/RustRinth/src/api.rs) | `ModrinthClient` with custom `User-Agent`, `ApiError` (`thiserror`), `search_projects`, `get_project_versions`, and Serde models (`SearchResponse`, `ProjectHit`, `ProjectVersion`, `VersionFile`). Includes 2 Serde unit tests. |
| [src/launcher.rs](file:///e:/RustRinth/src/launcher.rs) | Starter stub types: `JavaInstallation`, `LaunchConfig`, empty `detect_java_installations()`, placeholder `launch_instance()`. |
| [src/ui/mod.rs](file:///e:/RustRinth/src/ui/mod.rs) | Working Iced `0.14` Elm-architecture shell with `Tab::{Instances, Search, Settings}`, `Message`, `update`, `view`, async `Task::perform` for search and settings writes. |
| [src/ui/search.rs](file:///e:/RustRinth/src/ui/search.rs) | Search input, submit button, loading/error states, scrollable result cards. |
| [src/ui/settings.rs](file:///e:/RustRinth/src/ui/settings.rs) | GPU (`wgpu`) / CPU (`tiny-skia`) toggle with restart banner, and `close_on_launch` toggler. |
| [src/ui/instances.rs](file:///e:/RustRinth/src/ui/instances.rs) | Placeholder list view reading `&InstancesState`. |

---

## 2. Audit: Initial Plan vs. Real Modrinth Internals

### What `native_rust_modrinth_launcher_plan.md` Gets Right
- **Zero WebView / pure native architecture:** Real Modrinth (`apps/app` + `apps/app-frontend`) runs a Vue 3 SPA inside Tauri v2, which adds webview memory overhead and JS↔Rust IPC plumbing. Going pure Rust + Iced eliminates that entire layer.
- **Direct public API integration:** Talking to `https://api.modrinth.com/v2` directly avoids depending on `packages/app-lib` (`theseus`), which pulls in Tauri-specific state, analytics SDK, sandbox helpers, and a Gradle-built Java agent (`theseus.jar`).
- **Dual renderer toggle (`wgpu` / `tiny-skia`):** Correctly reads SQLite before starting Iced and uses `ICED_BACKEND=tiny-skia` when CPU rendering is selected. Our scaffold improves this further for **Rust 2024** by dropping the single-threaded Tokio bootstrap runtime before mutating env vars.
- **Clean module decoupling:** Separating `db`, `api`, `launcher`, and `ui/` mirrors good Elm/hexagonal boundaries and keeps the codebase approachable for a JS/Python/SQL developer learning Rust.
- **Sensible starter schema:** `instances`, `instance_projects`, and `settings` give an immediate foundation for Phase 1–3 without burying a beginner under Modrinth's 60 SQLite migrations.
- **Modrinth API etiquette:** Setting a descriptive `User-Agent` header on the shared `reqwest::Client`.

### Real Modrinth Features & Edge Cases Missing from the Initial Plan
Inspecting `reference/modrinth-code/` reveals several essential real-world subsystems and edge cases that must be accounted for to actually download, install, and launch modern modded Minecraft:

1. **Minecraft & Mod Loader Launch Metadata (`launcher-meta.modrinth.com` / Piston Meta)**
   - The initial plan mentions spawning Minecraft with Java, but does not specify fetching version manifests, asset indexes, asset objects, libraries, log4j configs, or natives.
   - Modrinth uses `https://launcher-meta.modrinth.com/` (note: the older `daedalus` crate has been replaced by `packages/minecraft-meta-manifest` + `packages/minecraft-meta-model`).
   - Fabric (`v0`), Forge (`v0`), Quilt (`v1`), and NeoForge (`v0`) all ship partial manifests that must be merged onto the base vanilla `VersionManifest` via `merge_partial_version()` (`packages/app-lib/src/launcher/profile.rs`), including replacing `${modrinth.gameVersion}` (`DUMMY_REPLACE_STRING`) and deduplicating `group:artifact` libraries when `include_in_classpath` is `true`.
   - **Forge and NeoForge** additionally require running sequential Java `processors` with `data` substitutions before launch.

2. **Content Hashing & Integrity Verification (SHA-1 / SHA-512)**
   - Minecraft assets/libraries use SHA-1; Modrinth files provide SHA-1 and SHA-512 hashes. Every downloaded `.jar`, asset object, library, and `.mrpack` file should be streamed to a staging file, hashed during download, verified before atomic rename, and never trusted blindly (`packages/app-lib/src/util/content_hash.rs`).
   - Modrinth also runs a content-addressable store (`store/content` + `store/staging`) using reflink/hardlink/copy (`packages/app-lib/src/state/content_store/mod.rs`). We should design this as an **optional later optimization** (Phase 5) so Phases 1–4 stay simple.

3. **`.mrpack` Modpacks (Install & Export)**
   - A huge share of Modrinth usage is `.mrpack` archives: zip files containing `modrinth.index.json`, `overrides/`, and `client-overrides/` (`packages/app-lib/src/api/pack/install_mrpack.rs`).
   - Installing a pack requires parsing `env` (`client`/`server` `"required" | "optional" | "unsupported"`), downloading files concurrently (concurrency = `4`), verifying SHA-1/SHA-512, preventing Zip Slip on overrides extraction, and resolving the declared Minecraft + loader versions.
   - Exporting an instance to `.mrpack` (`packages/app-lib/src/api/instance/export_mrpack.rs`) is high value and straightforward once we track hashes and project/version IDs.

4. **Microsoft OAuth → Xbox → SISU → XSTS → Minecraft Services Token Chain**
   - Launching online-mode Minecraft requires more than a bare Microsoft OAuth token. Modrinth (`packages/app-lib/src/state/minecraft_auth.rs`) performs a multi-step chain involving:
     - P-256 ECDSA Proof-of-Possession (PoP) device key & token (`device.auth.xboxlive.com`)
     - SISU authenticate (PKCE S256) & authorize (`sisu.xboxlive.com`)
     - Microsoft OAuth token exchange/refresh (`login.live.com/oauth20_token.srf`)
     - XSTS authorization (`xsts.auth.xboxlive.com/xsts/authorize`) with specific `XErr` codes (`2148916222`..`2148916238`)
     - Minecraft Services login (`api.minecraftservices.com/launcher/login`)
     - Entitlement/ownership check (`entitlements/license?requestId={uuid}`)
     - Player profile fetch (`minecraft/profile`)
   - *Important third-party client ID caveat:* Modrinth uses Mojang's official client ID `00000000402b5328`. See [Section 6](#6-risks-pitfalls--mitigations) before deciding how to register RustRinth's own app credentials.

5. **Java Runtime Discovery & Auto-Installation (Azul Zulu)**
   - Minecraft versions require specific Java majors (e.g., MC 1.20.5+ / 1.21.x → Java 21; 1.18–1.20.4 → Java 17; older → Java 8).
   - Real Modrinth checks `PATH`, `JAVA_HOME`, its own `meta/java_versions/` directory, standard OS directories, and Windows Registry keys (`packages/app-lib/src/util/jre.rs`).
   - Instead of bundling Modrinth's `theseus.jar` (`JavaInfo`), our pure-Rust launcher can invoke `java -XshowSettings:properties -version` (or `javaw.exe` fallback note — `java.exe` writes properties to stderr cleanly).
   - Auto-installing missing runtimes queries the Azul Zulu metadata API (`packages/app-lib/src/api/jre.rs`), handling Windows ARM64 quirks (`<17` falls back to `x86_64`, `==17` uses `jdk`) and writing an incomplete-install marker file during extraction.

6. **API Rate Limiting, Backoff, Concurrency & Headers**
   - `packages/app-lib/src/util/fetch.rs` implements a local rate limiter of **120 RPM + 50 burst**, respects HTTP `429 Retry-After`, adds a `FetchFence` backoff on repeated failures, and sends a `modrinth-download-meta` JSON header (`reason`, `game_version`, `loader`, `dependent_on`).
   - Download concurrency defaults are **`8`** for Minecraft client assets/libraries (`packages/app-lib/src/launcher/download.rs:41`) and **`4`** for modpack files (`packages/app-lib/src/api/pack/install_mrpack.rs:46`).

7. **Dependency Resolution & Version Filtering**
   - Installing a mod like Sodium or Fabric Mod X without automatically fetching its `required` dependencies (e.g., Fabric API, Cloth Config) leads to immediate game crashes.
   - `GET /v2/project/{id}/version` returns `dependencies` (`project_id`, `version_id`, `dependency_type`: `required` / `optional` / `incompatible` / `embedded`), plus `game_versions` and `loaders` filters so we always pick a compatible file.

8. **Icon/Image Caching & API Metadata Caching**
   - Decoding remote PNG/WEBP icons repeatedly or fetching unchanged tag/project metadata hits rate limits and wastes memory/CPU (especially under `tiny-skia`). Adding a lightweight TTL `cache` table and on-disk `icons/` cache keeps scrolling fast and polite.

9. **Instance Launch Extras & Security Flags**
   - Modrinth injects `-XX:-UseBASE64Intrinsics` on **Java >= 17** as a mitigation for **CVE-2026-114938** (`packages/app-lib/src/launcher/args.rs:144-166`).
   - It also tracks running child processes (`pid`, start time), supports `pre_launch` / `wrapper` / `post_exit` hooks, streams stdout/stderr logs, and reads `logs/latest.log`.
   - Note: Modrinth embeds `theseus.jar` as a `-javaagent` with a local RPC server for quick-play injection (`packages/app-lib/src/launcher/mod.rs:1221-1235`). **We treat this as optional/deferred** to stay 100% pure Rust without a Gradle build.

10. **Minor Alignment Notes on the Initial Plan vs. Scaffold**
    - The initial plan listed `Edition 2021/2024`; our `Cargo.toml` uses **Edition `2024`**, which makes `std::env::set_var` `unsafe`.
    - The initial plan wrote `loader` examples as `"vanilla", "fabric", "neoforge", "quilt"`; we should also accept `"forge"` (and remember `launcher-meta.modrinth.com` uses path segment **`neo`**, not `neoforge`!).
    - Iced `0.14` uses `iced::application(boot, update, view)` (as already implemented in [src/ui/mod.rs](file:///e:/RustRinth/src/ui/mod.rs)).

---

## 3. Architecture & Modrinth Feature Parity Matrix

### Why Pure Rust + Iced (Zero WebView, No `app-lib`)?

| Criterion | Tauri + Vue + `packages/app-lib` (`theseus`) | RustRinth (Pure Rust + Iced `0.14`) |
| :--- | :--- | :--- |
| **Runtime Memory** | WebView2/Chromium process + Rust backend | Single native binary; 0% GPU when idle; optional `tiny-skia` CPU renderer |
| **Build Complexity** | Node/pnpm + Vue + Tauri + Rust + Gradle (`theseus.jar`) | Pure `cargo build` |
| **Learning Curve** | Must navigate 60 SQLite migrations, IPC macros, Vue reactivity, analytics SDK | Small, explicit Elm-architecture modules (`State → Message → update → view`) |
| **Coupling** | Tied to Modrinth hosting, ads, friends/social, telemetry | Focused strictly on launching Minecraft & managing Modrinth content |

### Target `src/` Module Layout

As Phases 2–5 grow, expand `src/` gradually (never all at once):

```text
rustrinth/
├── Cargo.toml
├── migrations/
│   ├── 0001_init.sql                    # Existing: instances, instance_projects, settings
│   ├── 0002_auth_and_java.sql           # Planned: minecraft_users, minecraft_device_tokens, java_versions
│   ├── 0003_content_and_cache.sql       # Planned: richer instance_projects hashes/deps, cache table
│   ├── 0004_modpacks_and_processes.sql  # Planned: modpack links, instance overrides, processes
│   ├── 0005_content_store_opt.sql       # Optional: CAS store_blobs & store_instance_files
│   └── 0006_modrinth_auth_opt.sql       # Optional: modrinth_users session table
└── src/
    ├── main.rs                          # Bootstrap Tokio -> read renderer -> env var -> Iced
    ├── paths.rs                         # OS data dirs (instances, meta, store, icons, logs)
    ├── db.rs                            # SQLite pool, migrations, CRUD helpers
    ├── api/                             # (split from src/api.rs in Phase 2/3)
    │   ├── mod.rs                       # ModrinthClient, rate limiter, Retry-After, download-meta
    │   ├── models.rs                    # Serde structs for Modrinth v2 + tags + dependencies
    │   └── meta.rs                      # launcher-meta.modrinth.com / Piston Meta client
    ├── net/
    │   ├── mod.rs
    │   └── download.rs                  # Streaming download + SHA-1/SHA-512 verify + atomic rename
    ├── pack/
    │   ├── mod.rs
    │   ├── mrpack.rs                    # .mrpack parser, installer (concurrency=4), Zip Slip guard
    │   └── export.rs                    # Export instance -> .mrpack
    ├── auth/
    │   ├── mod.rs                       # Token lifecycle & keyring integration
    │   └── microsoft.rs                 # Device token (P-256 PoP), SISU, OAuth, XSTS, MC Services
    ├── launcher/                        # (split from src/launcher.rs in Phase 4)
    │   ├── mod.rs                       # Orchestrated prepare -> download -> processors -> spawn
    │   ├── jre.rs                       # Discovery (PATH/JAVA_HOME/Registry) + Azul Zulu install
    │   ├── profile.rs                   # merge_partial_version() & ${modrinth.gameVersion}
    │   ├── library.rs                   # Artifact path mapping, OS/feature parse_rules()
    │   ├── download.rs                  # Client JAR, assets, libs, natives, log4j (concurrency=8)
    │   ├── processors.rs                # Sequential Forge/NeoForge processor runner
    │   └── args.rs                      # Classpath, JVM flags (CVE-2026-114938), MC game args
    ├── content_store.rs                 # Optional Phase 5: SHA-512 CAS (hardlink/reflink/copy)
    └── ui/
        ├── mod.rs                       # App state, Tab, Message, update(), view(), subscription()
        ├── instances.rs                 # Library list/grid, create/delete, launch button
        ├── instance_detail.rs           # Content list, toggle/update, settings overrides, logs
        ├── search.rs                    # Modrinth search, filters, icon thumbnails, install picker
        ├── project_detail.rs            # Description, versions list, dependency preview
        ├── downloads.rs                 # Background download/install progress bar/panel
        ├── accounts.rs                  # Microsoft sign-in, active profile, token status
        └── settings.rs                  # GPU/CPU renderer, RAM, Java path, close-on-launch
```

### Target On-Disk Data Directory Layout

Mirrors `packages/app-lib/src/state/dirs.rs`, rooted under `directories::ProjectDirs::from("io", "rustrinth", "RustRinth").data_dir()` (e.g., `%APPDATA%\rustrinth\RustRinth\data\` on Windows):

```text
data/
├── rustrinth.db                 # SQLite database
├── instances/<instance_slug>/   # Per-instance game_dir (mods/, shaderpacks/, resourcepacks/, saves/, logs/, config/)
├── meta/
│   ├── versions/<ver_id>/       # Merged version JSON + client.jar
│   ├── libraries/               # Maven-layout JARs (shared across instances)
│   ├── assets/
│   │   ├── indexes/             # <asset_index>.json (SHA-1 verified)
│   │   └── objects/<hh>/<hash>  # Content-addressed Minecraft assets
│   ├── log_configs/             # Log4j XML configs
│   ├── natives/<ver_id>/        # Extracted native DLLs/SOs/dylibs
│   └── java_versions/           # Auto-installed Azul Zulu runtimes
├── icons/                       # Cached project & instance icons
├── store/                       # (Optional Phase 5 CAS)
│   ├── content/                 # SHA-512 blobs
│   └── staging/                 # In-flight downloads before atomic rename
└── launcher_logs/               # RustRinth's own diagnostic logs
```

### Modrinth Feature Parity Matrix

Every referenced path below has been verified to exist in `reference/modrinth-code/`.

| `reference/modrinth-code/` Module / Frontend View | Purpose in Modrinth | Target RustRinth Module | Strategy |
| :--- | :--- | :--- | :--- |
| `packages/app-lib/src/lib.rs`, `state/mod.rs`, `state/db.rs`, `state/dirs.rs` | Global state singleton, SQLite pool, directory layout | `src/main.rs`, `src/db.rs`, `src/paths.rs` | **Re-implement cleanly** (pass handles explicitly into Iced `App` instead of global `OnceCell`) |
| `packages/app-lib/src/util/fetch.rs` | Rate limiter (120 RPM + 50 burst), `Retry-After`, `FetchFence`, `modrinth-download-meta` | `src/api/mod.rs`, `src/net/download.rs` | **Re-implement cleanly** (token bucket + `Retry-After` + streaming SHA-1/512) |
| `packages/app-lib/src/util/content_hash.rs`, `state/content_store/mod.rs` | SHA-1/512 hashing; CAS blobs with reflink/hardlink/copy | `src/net/download.rs` (Phase 3), `src/content_store.rs` (Phase 5) | **Hash in Phase 3; CAS optional in Phase 5** |
| `packages/app-lib/src/state/cache.rs`, `api/tags.rs`, `api/metadata.rs` | Modrinth v2 REST + tags + TTL JSON cache | `src/api/mod.rs`, `src/api/models.rs`, `src/api/meta.rs` | **Re-implement cleanly** (start with v2 only; skip v3 social/orgs) |
| `packages/minecraft-meta-manifest/src/{minecraft,profile}.rs` | Mojang & loader manifest Serde models | `src/api/meta.rs` | **Re-implement minimal subset** (only fields needed to download & launch) |
| `packages/app-lib/src/launcher/{mod,args,download,library,profile}.rs` | Merge manifests, parse rules, download assets/libs, build args, launch | `src/launcher/{mod,args,download,library,profile,processors}.rs` | **Re-implement cleanly** (full vanilla + Fabric/Quilt/Forge/NeoForge support) |
| `packages/app-lib/src/launcher/quick_play_version.rs` (+ `theseus.jar` RPC) | Quick-play world/server injection via Java agent | *(Deferred)* | **Optional / Later** (avoid Gradle/Java agent; support native `--quickPlaySingleplayer` / `--quickPlayMultiplayer` args for MC 1.20+ only) |
| `packages/app-lib/src/launcher/hooks.rs`, `launcher/sandbox.rs` | Pre/wrapper/post hooks; Linux/macOS sandboxing | Hooks in `src/launcher/mod.rs` (Phase 5) | **Hooks optional; sandbox deferred** |
| `packages/app-lib/src/api/jre.rs`, `util/jre.rs` | Java discovery (incl. Win registry) & Azul Zulu auto-install | `src/launcher/jre.rs` | **Re-implement cleanly** (probe `java -XshowSettings:properties -version`, no `theseus.jar`) |
| `packages/app-lib/src/state/minecraft_auth.rs` | Microsoft/Xbox/SISU/XSTS/MC auth with P-256 PoP | `src/auth/microsoft.rs`, `src/auth/mod.rs` | **Re-implement cleanly** (see client ID & keyring notes in Section 6) |
| `packages/app-lib/src/api/mr_auth.rs` | Modrinth account OAuth (collections, follows, publishing) | `migrations/0006_...sql` | **Optional / Later** (public browse/install needs no Modrinth login) |
| `packages/app-lib/src/api/instance/{content,files,groups,hidden,icon,install,lifecycle,run}.rs` | Instance CRUD, content toggle, grouping, icons, launch | `src/db.rs`, `src/ui/instances.rs`, `src/ui/instance_detail.rs` | **Re-implement core; defer groups/hidden/sync** |
| `packages/app-lib/src/api/pack/install_mrpack.rs`, `api/instance/export_mrpack.rs` | `.mrpack` install & export | `src/pack/mrpack.rs`, `src/pack/export.rs` | **Implement in Phase 5 (parser/installer can start late Phase 3)** |
| `packages/app-lib/src/api/pack/import/{atlauncher,curseforge,gdlauncher,mmc}.rs` | Import from ATLauncher, CurseForge, GDLauncher, MultiMC/Prism | *(Deferred)* | **Defer** (add MultiMC/Prism `.zip` later if desired) |
| `packages/app-lib/src/api/{logs,process,settings,worlds}.rs` | Logs, running PIDs, settings, world listing | `src/launcher/mod.rs`, `src/ui/instance_detail.rs`, `src/ui/settings.rs` | **Logs/process/settings: Implement; worlds: Optional** |
| `packages/app-lib/src/install/mod.rs` | Durable install job queue & crash recovery | `src/ui/downloads.rs` | **Simplified in-memory `Task` progress in Phase 3; recovery optional** |
| `packages/modrinth-content-management/src/lib.rs`, `packages/modrinth-sandbox/src/lib.rs` | Shared content lock/sandbox helper crates | *(Out of scope)* | **Defer** (keep workspace single-crate initially) |
| `apps/app/src/main.rs` | Tauri v2 desktop wrapper, updater, deep links, ads | `src/main.rs` | **Replaced by Iced `0.14`** (no WebView, no ads, no Tauri) |
| `apps/app-frontend/src/features/library/pages/library-page/index.vue` (`/`) | Home / Library | `src/ui/instances.rs` | **Re-implement natively** |
| `apps/app-frontend/src/features/browse/pages/BrowsePage.vue` (`/browse/:projectType`) | Browse Mods / Shaders / Resource Packs / Modpacks | `src/ui/search.rs` | **Re-implement natively** (project type filter + facets + icons) |
| `apps/app-frontend/src/pages/project/Index.vue` (`/project/:id`) | Project description, versions, gallery | `src/ui/project_detail.rs` | **Implement description & versions; gallery optional** |
| `apps/app-frontend/src/pages/instance/layout.vue` + `features/instances/pages/ContentPage.vue` | Instance content management | `src/ui/instance_detail.rs` | **Re-implement natively** |
| `apps/app-frontend/src/pages/instance/logs/index.vue` (`/instance/:id/logs`) | Live stdout/stderr & saved log viewer | `src/ui/instance_detail.rs` (Logs tab) | **Re-implement natively** (capped ring buffer) |
| `apps/app-frontend/src/pages/instance/files/index.vue`, `screenshots/index.vue`, `share/index.vue`, `quickplay-page/index.vue` | File browser, screenshots, instance sharing, worlds | *(Deferred)* | **Optional / Later** ("Open Folder" button covers files initially) |
| `apps/app-frontend/src/pages/Skins.vue`, `Screenshots.vue`, `User.vue` | 3D skin viewer, global screenshots, creator profile | *(Deferred)* | **Defer** (link out to `modrinth.com` for profiles) |
| `/hosting/manage/*`, friends, ads, analytics, onboarding checklist, synced options | Modrinth paid hosting, social, telemetry | *(Out of scope)* | **Do not implement** |

---

## 4. SQLite Schema Evolution Plan

`sqlx::migrate!("./migrations")` embeds and applies numbered SQL files in order at startup. **Never edit an already-applied migration (`0001_init.sql`)**—always add a new numbered file so existing user databases upgrade cleanly.

### Existing: `migrations/0001_init.sql` (Applied)
- `instances` (`id`, `name`, `mc_version`, `loader`, `loader_version`, `path`, `playtime_seconds`, `last_played_at`, `created_at`)
- `instance_projects` (`id`, `instance_id`, `modrinth_project_id`, `modrinth_version_id`, `project_type`, `file_name`, `enabled`)
- `settings` (`key`, `value` — seeded with `renderer = 'gpu'`, `close_on_launch = 'false'`)

### Planned: `migrations/0002_auth_and_java.sql` (Phase 4)
Maps cleanly to the core tables in `reference/modrinth-code/packages/app-lib/migrations/20240711194701_init.sql` while keeping secrets guidance explicit.

```sql
-- Discovered or auto-installed Java runtimes keyed by major version (e.g., 8, 17, 21)
CREATE TABLE IF NOT EXISTS java_versions (
    major_version INTEGER PRIMARY KEY,
    full_version TEXT NOT NULL,
    architecture TEXT NOT NULL,         -- e.g., "x86_64", "aarch64"
    path TEXT NOT NULL,                 -- path to java / javaw.exe
    source TEXT NOT NULL DEFAULT 'detected' -- "detected" | "azul_zulu" | "manual"
);

-- Minecraft accounts (tokens ideally stored in OS keyring; columns store keyring ref
-- or encrypted/fallback token depending on user preference)
CREATE TABLE IF NOT EXISTS minecraft_users (
    uuid TEXT PRIMARY KEY,
    active INTEGER NOT NULL DEFAULT 0,
    username TEXT NOT NULL,
    access_token TEXT NOT NULL,         -- Consider moving to OS keyring (see Section 6)
    refresh_token TEXT NOT NULL,        -- Consider moving to OS keyring (see Section 6)
    expires INTEGER NOT NULL            -- Unix timestamp (seconds)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_minecraft_users_active_one
    ON minecraft_users(active) WHERE active = 1;

-- P-256 ECDSA PoP device token for Xbox / SISU authentication
CREATE TABLE IF NOT EXISTS minecraft_device_tokens (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    uuid TEXT NOT NULL,
    private_key_pem TEXT NOT NULL,      -- PKCS#8 PEM (prefer OS keyring in production)
    x TEXT NOT NULL,
    y TEXT NOT NULL,
    issue_instant INTEGER NOT NULL,
    not_after INTEGER NOT NULL,
    token TEXT NOT NULL,
    display_claims_json TEXT NOT NULL
);

-- Extra global launcher defaults
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_max_memory_mb', '4096');
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_resolution_w', '854');
INSERT OR IGNORE INTO settings (key, value) VALUES ('default_resolution_h', '480');
INSERT OR IGNORE INTO settings (key, value) VALUES ('custom_java_args', '');
INSERT OR IGNORE INTO settings (key, value) VALUES ('instances_dir', '');
```

> **Fix vs. upstream SQLite quirk:** In Modrinth's `20240711194701_init.sql`, `CREATE UNIQUE INDEX minecraft_users_active ON minecraft_users(active)` prevents having *two* inactive (`active = 0`) accounts! Using a **partial unique index** (`WHERE active = 1`) allows unlimited saved accounts while guaranteeing at most one active account.

### Planned: `migrations/0003_content_and_cache.sql` (Phase 3)
Adds hash tracking, dependency provenance, unique file constraints, and TTL API/metadata caching (analogous to Modrinth's `cache` and `instance_files` tables in `20260611120000_instances-content-foundation.sql`).

```sql
-- Track hashes, sizes, relative path, and update/dependency metadata
ALTER TABLE instance_projects ADD COLUMN rel_path TEXT;        -- e.g., "mods/sodium.jar"
ALTER TABLE instance_projects ADD COLUMN sha1 TEXT;
ALTER TABLE instance_projects ADD COLUMN sha512 TEXT;
ALTER TABLE instance_projects ADD COLUMN file_size INTEGER;
ALTER TABLE instance_projects ADD COLUMN is_dependency INTEGER NOT NULL DEFAULT 0;
ALTER TABLE instance_projects ADD COLUMN installed_at DATETIME DEFAULT CURRENT_TIMESTAMP;

CREATE UNIQUE INDEX IF NOT EXISTS idx_instance_projects_unique_file
    ON instance_projects(instance_id, file_name);

-- Generic TTL cache for Modrinth tags, project metadata, and launcher-meta manifests
CREATE TABLE IF NOT EXISTS cache (
    id TEXT NOT NULL,
    data_type TEXT NOT NULL,            -- e.g., "project", "tags_loader", "meta_minecraft"
    alias TEXT,
    data TEXT NOT NULL,                 -- JSON payload
    expires_at INTEGER NOT NULL,        -- Unix timestamp (seconds)
    PRIMARY KEY (id, data_type)
);
CREATE INDEX IF NOT EXISTS idx_cache_expires ON cache(expires_at);
```

### Planned: `migrations/0004_modpacks_and_processes.sql` (Phase 5)
Tracks linked `.mrpack` modpacks, per-instance launch overrides, and running Minecraft processes.

```sql
-- Modpack linkage & per-instance launch overrides
ALTER TABLE instances ADD COLUMN icon_path TEXT;
ALTER TABLE instances ADD COLUMN linked_project_id TEXT;
ALTER TABLE instances ADD COLUMN linked_version_id TEXT;
ALTER TABLE instances ADD COLUMN override_java_path TEXT;
ALTER TABLE instances ADD COLUMN override_max_memory_mb INTEGER;
ALTER TABLE instances ADD COLUMN override_jvm_args TEXT;        -- JSON array of strings
ALTER TABLE instances ADD COLUMN hook_pre_launch TEXT;
ALTER TABLE instances ADD COLUMN hook_wrapper TEXT;
ALTER TABLE instances ADD COLUMN hook_post_exit TEXT;

-- Active spawned Minecraft processes (crash/playtime recovery)
CREATE TABLE IF NOT EXISTS processes (
    pid INTEGER PRIMARY KEY,
    instance_id TEXT NOT NULL,
    start_time INTEGER NOT NULL,
    executable TEXT NOT NULL,
    FOREIGN KEY (instance_id) REFERENCES instances(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_processes_instance ON processes(instance_id);
```

### Optional Future Migrations (Post-MVP)
- **`0005_content_store_opt.sql`:** Mirrors `packages/app-lib/migrations/20260910120000_shared-content-store.sql` (`store_blobs(sha512, size, ref_count)`, `store_instance_files(instance_id, rel_path, sha512)`) for deduplicating identical mod JARs across instances via hardlinks/reflinks.
- **`0006_modrinth_auth_opt.sql`:** Optional `modrinth_users(id, active, session_id, expires)` if Modrinth account sign-in (collections/follows) is ever added.

### Schema Design Guidelines
- Always keep `.foreign_keys(true)` enabled on every SQLite connection (already set in [src/db.rs](file:///e:/RustRinth/src/db.rs)).
- Enable WAL mode (`PRAGMA journal_mode = WAL`) once concurrent download workers write to SQLite alongside UI reads.
- Store timestamps consistently as UTC Unix seconds (`INTEGER`) in new tables to avoid SQLite string-format sorting surprises.

---

## 5. Detailed Phased Roadmap (Phase 1 → Phase 5)

Each phase ends in a **runnable, testable app** and introduces a manageable set of Rust concepts.

---

### Phase 1: Foundation Hardening (Database, Paths & Polite Modrinth Client)
*(~80% already scaffolded — focus on finishing the foundation cleanly)*

**Goal:** Lock down OS paths, SQLite helpers, Modrinth v2 client with rate limiting, and `launcher-meta.modrinth.com` version catalog fetching.

**Files to create / modify:**
- Create `src/paths.rs` (`AppPaths` struct resolving `db_path`, `instances_dir`, `meta_dir`, `libraries_dir`, `assets_dir`, `natives_dir`, `java_versions_dir`, `icons_dir`, `store_dir`, `launcher_logs_dir`).
- Expand [src/db.rs](file:///e:/RustRinth/src/db.rs): add `insert_instance`, `delete_instance`, `list_instance_projects`, `insert_instance_project`, `set_project_enabled`, `remove_instance_project`, and enable SQLite WAL mode.
- Refactor [src/api.rs](file:///e:/RustRinth/src/api.rs) → `src/api/{mod.rs, models.rs, meta.rs}`:
  - Add a simple token-bucket rate limiter (**120 RPM + 50 burst**), `429 Retry-After` parsing, and `modrinth-download-meta` JSON header helper.
  - Add `search_projects_filtered(query, project_type, loader, game_version, offset, limit)`, `get_project(id)`, `get_version(id)`, `get_projects_batch(ids)`, `get_versions_from_hashes(sha1s)`, `get_tags(kind)`.
  - Add `MetaClient` in `src/api/meta.rs` for vanilla and loader manifests.

**Key structs / enums:**
- `AppPaths`, `ProjectType` (`Mod`, `ResourcePack`, `Shader`, `Modpack`), `Loader` (`Vanilla`, `Fabric`, `Quilt`, `Forge`, `NeoForge`), `DownloadMeta`, `VersionDependency`, `FileHashes` (`sha1`, `sha512`).
- `VanillaCatalog`, `LoaderCatalog`, `LoaderVersion` (remember: `neoforge` maps to path segment `neo`).

**Exact HTTP endpoints:**
- `GET https://api.modrinth.com/v2/search?query=&facets=&limit=&offset=`
- `GET https://api.modrinth.com/v2/project/{id}`
- `GET https://api.modrinth.com/v2/project/{id}/version?loaders=&game_versions=`
- `GET https://api.modrinth.com/v2/projects?ids=[...]`
- `GET https://api.modrinth.com/v2/versions?ids=[...]`
- `POST https://api.modrinth.com/v2/version_files` (hash lookup)
- `POST https://api.modrinth.com/v2/version_files/update_many` (check updates)
- `GET https://api.modrinth.com/v2/tag/{category|loader|game_version}`
- `GET https://launcher-meta.modrinth.com/minecraft/v0/manifest.json` (upstream fallback: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` — verify latest `CURRENT_FORMAT_VERSION` in `packages/minecraft-meta-manifest/src/minecraft.rs` when implementing)
- `GET https://launcher-meta.modrinth.com/{fabric|forge|neo}/v0/manifest.json`
- `GET https://launcher-meta.modrinth.com/quilt/v1/manifest.json`

**Verification milestones:**
- `cargo test` passes for `AppPaths`, SQLite CRUD (create/list/delete instance, cascade delete of `instance_projects`), Serde fixtures (including `dependencies` & `hashes`), and `Retry-After` parser.
- Manual check: a small test/debug print fetches live MC versions + Fabric loader versions from `launcher-meta.modrinth.com` and Sodium versions from Modrinth v2.

**Rust concepts introduced (with JS/Python analogies):**
- Modules & visibility (`mod`, `pub`, `pub(crate)`) — like ES module exports, but directory-tree scoped.
- Ownership & borrowing (`&str` vs `String`, `&Path` vs `PathBuf`, `.clone()` on `Arc`-backed handles like `Database` and `ModrinthClient`).
- `Result<T, E>` & `Option<T>`, `?` operator, `thiserror` (typed library errors) vs `anyhow` (app-level context errors).
- `serde` attributes (`#[serde(default)]`, `#[serde(rename = "...")]`, `#[serde(rename_all = "snake_case")]`).
- Parameterized SQL queries via `sqlx::query(...).bind(...)` and `#[derive(FromRow)]`.

---

### Phase 2: Native UI Shell Upgrade (Iced `0.14` Navigation, Filters & Icon Cache)
*(Core shell already works — upgrade browsing & UX before heavy downloads)*

**Goal:** Turn the starter UI into a responsive, pleasant native launcher shell with filtered browsing, cached project icons, a project detail view, and clean error/toast feedback.

**Files to create / modify:**
- Update [src/ui/mod.rs](file:///e:/RustRinth/src/ui/mod.rs) (add `Tab::ProjectDetail(String)`, `Tab::InstanceDetail(String)`, sidebar badge/status, shared `HashMap<String, iced::widget::image::Handle>` bounded icon cache).
- Upgrade [src/ui/search.rs](file:///e:/RustRinth/src/ui/search.rs):
  - Project type selector (`Mod`, `Shader`, `Resource Pack`, `Modpack`).
  - Optional MC version & Loader filter pickers (populated from `launcher-meta.modrinth.com` or tags).
  - Pagination ("Load more" / Next & Prev).
  - Async icon thumbnail display (skip decoding when missing; fall back to placeholder).
- Create `src/ui/project_detail.rs`:
  - Show title, author, summary/body text (plain text or simple markdown renderer later), and compatible version list (`version_number`, `game_versions`, `loaders`, `version_type`, `Install` button).
- Expand [src/ui/settings.rs](file:///e:/RustRinth/src/ui/settings.rs):
  - Show resolved data directory path, default RAM slider/input, default MC resolution, renderer toggle (`GPU (wgpu)` vs `CPU (tiny-skia)`), `close_on_launch`.

**Iced `0.14` `Message` / `Task` flows:**
- `SearchFilterChanged { project_type, loader, mc_version }` → updates state, triggers `SubmitSearch`.
- `SearchCompleted(Result<SearchResponse, String>)` → stores results, queues `Task::batch` of `FetchIcon(project_id, url)` only for uncached icons.
- `IconLoaded(String, Result<Vec<u8>, String>)` → creates `image::Handle::from_bytes(...)` and inserts into bounded cache (evict oldest when > ~100–150 icons).
- `OpenProject(project_id)` → switches view and runs `Task::batch([fetch_project, fetch_versions])`.
- `ProjectLoaded(...)`, `VersionsLoaded(...)`.

**Verification milestones:**
- `cargo run` launches cleanly on **both** `GPU (wgpu)` and `CPU (tiny-skia)` settings.
- Searching `sodium`, filtering by `fabric` + `1.21.4`, paging results, opening Sodium's version list, and viewing cached icons all work smoothly with zero UI freezes.

**Rust concepts introduced:**
- Iced Elm architecture (`State → Message → update → view`) — similar to Redux/useReducer, with compile-time exhaustive `match`.
- Lifetimes on `view(&self) -> Element<'_, Message>` (the returned widget tree borrows strings from `App` instead of cloning them).
- `Task::perform` and `Task::batch` for non-blocking async work returning `Message`s.
- Enums carrying data (`enum Tab { Instances, InstanceDetail(String), ... }`) — discriminated unions on steroids.

---

### Phase 3: Instance Management, Content Downloads, Integrity & Dependencies

**Goal:** Create/manage local Minecraft instances, download compatible mods/shaders/resource packs with streaming SHA-1/SHA-512 verification, auto-install required dependencies, toggle mods on/off, and inspect/update installed content.

**Files to create / modify:**
- Add `migrations/0003_content_and_cache.sql`.
- Create `src/net/mod.rs` and `src/net/download.rs`:
  - `download_file_verified(client, url, dest, expected_sha1, expected_sha512, meta_header, progress_tx)`:
    1. Streams bytes with `reqwest::Response::bytes_stream()` into a temp `.part` file in staging.
    2. Updates `Sha1` + `Sha512` hashers chunk-by-chunk as bytes arrive.
    3. Verifies expected hashes before atomic `tokio::fs::rename` into final destination (cleans up `.part` on any error).
- Upgrade [src/ui/instances.rs](file:///e:/RustRinth/src/ui/instances.rs):
  - Create-instance form/modal: Name, MC version (dropdown from `launcher-meta`), Loader (`vanilla`, `fabric`, `quilt`, `neoforge`, `forge`), Loader version (auto-fetched for selected MC version).
  - Creates folder structure (`mods/`, `shaderpacks/`, `resourcepacks/`, `saves/`, `config/`, `logs/`), inserts row into SQLite.
  - Delete instance (confirm dialog → removes SQLite row + deletes folder on disk).
  - Target-instance picker when clicking "Install" in Search / Project Detail.
- Create `src/ui/instance_detail.rs`:
  - Displays installed mods/shaders/resource packs grouped by `project_type`.
  - Toggle enabled/disabled: renames `foo.jar` ↔ `foo.jar.disabled` on disk and updates `enabled` in SQLite (roll back if rename fails!).
  - Remove mod (deletes file + DB row).
  - "Check for updates" button calling `POST /v2/version_files/update_many` with installed SHA-1 hashes.
  - "Open Folder" button (`explorer.exe` on Windows / `open` / `xdg-open`).
- Create `src/ui/downloads.rs`:
  - Compact bottom/sidebar progress indicator showing active download name, bytes downloaded / total, and error messages.
- **Dependency resolution logic** (helper in `src/api/mod.rs` or `src/pack/mod.rs`):
  - Before installing a version, inspect `version.dependencies`.
  - For each `dependency_type == "required"`: resolve matching `version_id` or query `get_project_versions` filtered by instance `(loader, mc_version)`, skip if already installed, avoid cycles with a `HashSet<String>`.

**Iced `0.14` `Message` / `Task` / `Subscription` flows:**
- `CreateInstanceSubmit` → validates input, creates directories, inserts into SQLite, reloads `instances.items`.
- `InstallVersion { instance_id, version }` → spawns async dependency resolution + download via `Task::run(iced::stream::channel(...), Message::InstallProgress)` so the UI receives smooth incremental progress updates without freezing!
- `ToggleProjectEnabled { project_row_id, enabled }` → async `tokio::fs::rename` + SQLite update.
- `CheckUpdates(instance_id)` → hashes files if missing, posts to `update_many`, marks updatable items.

**Exact HTTP endpoints:**
- `POST https://api.modrinth.com/v2/version_files/update_many`
- CDN downloads from `VersionFile::url` (e.g., `https://cdn.modrinth.com/...`) with `User-Agent` and `modrinth-download-meta` header.

**Verification milestones:**
- Creating a Fabric `1.21.4` instance writes a row to SQLite and creates its directories under `%APPDATA%\rustrinth\RustRinth\data\instances\...`.
- Installing **Sodium** into that instance verifies SHA-1/SHA-512, auto-installs required dependencies (if any), drops the `.jar` into `mods/`, and records rows in `instance_projects`.
- Toggling Sodium off renames it to `.jar.disabled` and persists across app restarts; deleting the instance cleans up both DB and disk.
- Tampering with an expected hash in a unit test causes download failure and removes the `.part` file without overwriting destination.

**Rust concepts introduced:**
- Streaming async I/O (`futures_util::StreamExt` / `bytes_stream()`, `tokio::io::AsyncWriteExt`, incremental hashing).
- `iced::Task::run` with `iced::stream::channel` (progress events flowing from a background download task into `update()`).
- Safe filesystem mutations & error rollback patterns (staging `.part` file + atomic rename).
- `HashSet` cycle detection and recursive/BFS graph traversal for dependencies.

---

### Phase 4: Java Discovery, Launch Pipeline, Auth & Live Log Streaming

**Goal:** Authenticate with Microsoft/Minecraft Services, discover or auto-install Java runtimes, download all Minecraft game assets/libraries, merge loader manifests (+ Forge/NeoForge processors), spawn Minecraft, and stream live stdout/stderr logs.

**Add crates when entering Phase 4:** `p256`, `sha1`, `sha2`, `hex`, `base64`, `zip`, `flate2` + `tar` (Linux/macOS Zulu archives), `uuid`, `url`, `rand`, `winreg` (Windows registry, `#[cfg(windows)]`), `dunce` (clean Windows canonical paths), `keyring` (optional but strongly recommended for tokens).

**Files to create / modify:**
- Add `migrations/0002_auth_and_java.sql`.
- Create `src/auth/microsoft.rs` and `src/auth/mod.rs`:
  - Generate/load P-256 ECDSA key pair for PoP signing (`Signature` header over timestamp, HTTP method, path, body).
  - Run the OAuth + Xbox + SISU + XSTS + Minecraft Services chain (system default browser + local `127.0.0.1` HTTP callback listener — zero embedded webview!).
  - Map XSTS `XErr` codes (`2148916222` AgeVerification, `2148916227` Banned, `2148916229` Restricted, `2148916233` NoXboxProfile, `2148916234` TermsNotAccepted, `2148916235` RegionUnavailable, `2148916236|2148916237` AdultVerification, `2148916238` Underage) to friendly user messages.
  - Refresh expired tokens transparently before launch.
  - *Read Section 6 carefully regarding client ID registration & `00000000402b5328`!*
- Create `src/launcher/jre.rs`:
  - Discovery order: instance override → `meta/java_versions/` → `JAVA_HOME` → `PATH` → standard OS dirs → Windows Registry (`HKEY_LOCAL_MACHINE\SOFTWARE\{JavaSoft,Eclipse Foundation,Eclipse Adoptium,Microsoft}\...`, checking both `KEY_WOW64_64KEY` and `KEY_WOW64_32KEY` — note: use single backslashes inside Rust raw strings `r"..."`).
  - Probe each candidate by running `java -XshowSettings:properties -version` (capturing stderr for `java.version`, `os.arch`) and map to `javaw.exe` when launching Minecraft on Windows if preferred (keep `java.exe` if you want reliable stdout/stderr pipe capture!).
  - Auto-install missing Java major version via Azul Zulu API, handling Windows ARM64 rules (`<17` → `x86_64`, `==17` → `jdk`), Zip Slip protection, and `.rustrinth-incomplete` marker file.
- Create `src/launcher/profile.rs`:
  - Implement `merge_partial_version(partial, vanilla)` matching `packages/app-lib/src/launcher/profile.rs`:
    1. Replace `${modrinth.gameVersion}` with actual `game_version`.
    2. Remove vanilla libraries sharing `group:artifact` with loader libraries where `include_in_classpath == true`.
    3. Append loader libraries and `arguments` (`jvm` / `game`).
    4. Override `id`, `main_class`, `minecraft_arguments`, timestamps, and preserve `data` & `processors`.
- Create `src/launcher/library.rs`:
  - Convert Maven coordinates `group:artifact:version[:classifier][@ext]` → relative path.
  - Implement `parse_rules(rules, os, arch, features)` (`allow` / `disallow`).
- Create `src/launcher/download.rs`:
  - Download client JAR, assets index (SHA-1 verified), asset objects, libraries (filtered by `parse_rules`), log4j config, extract natives into `meta/natives/<ver_id>/`.
  - Use bounded concurrency = **`8`** (`futures::stream::iter(...).buffer_unordered(8)`).
- Create `src/launcher/processors.rs`:
  - For Forge/NeoForge: iterate `processors` sequentially, filter by `sides` (`"client"`), substitute `data` tokens (`[group:artifact]`, `'literal'`, `{MINECRAFT_JAR}`, `{SIDE}`, etc.), check expected `outputs` SHA-1 (skip if already valid!), execute via Java with processor classpath + `Main-Class` from JAR manifest.
- Create `src/launcher/args.rs`:
  - Build classpath (`client.jar` + filtered non-native `include_in_classpath` libraries joined with `;` on Windows / `:` on Unix).
  - Build JVM args: substitute `${natives_directory}`, `${library_directory}`, `${classpath_separator}`, `${launcher_name}`, `${launcher_version}`, `${version_name}`; add `-Xmx{max_memory_mb}M`; add **`-XX:-UseBASE64Intrinsics` on Java >= 17 (CVE-2026-114938)**; append custom user args (rejecting overrides of launcher-managed flags).
  - Build game args (modern `arguments.game` and legacy `minecraftArguments` fallback) with auth UUID, username, access token, asset index, game dir, assets dir, resolution.
- Expand `src/launcher/mod.rs`:
  - Orchestrate full launch, spawn via `tokio::process::Command` with `stdout(Stdio::piped())` / `stderr(Stdio::piped())`, optionally close/exit launcher if `close_on_launch == true`, track playtime on exit.
  - Redact `access_token` from any logged command line or UI log output!
- Create `src/ui/accounts.rs` and add Logs sub-view in `src/ui/instance_detail.rs` (ring buffer capped at e.g. 2,000 lines so RAM stays tiny).

**Exact HTTP endpoints:**
- **Azul Zulu API:** `GET https://api.azul.com/metadata/v1/zulu/packages?arch={arch}&java_version={java_version}&os={os}&archive_type={archive_type}&javafx_bundled=false&java_package_type={package_type}&crac_supported=false&release_status=ga&availability_types=CA&page_size=1`
- **Mojang Assets / Libraries:**
  - `GET https://resources.download.minecraft.net/{hash[..2]}/{hash}`
  - `GET https://libraries.minecraft.net/{maven_path}` (default fallback when library entry has no custom repo URL)
- **Microsoft / Xbox / Minecraft Services auth chain:**
  1. `POST https://device.auth.xboxlive.com/device/authenticate` (P-256 PoP signed)
  2. `POST https://sisu.xboxlive.com/authenticate` (PKCE S256 → `msa_oauth_redirect` + `SessionId`)
  3. System browser sign-in → capture authorization `code`
  4. `POST https://login.live.com/oauth20_token.srf` (exchange & refresh)
  5. `POST https://sisu.xboxlive.com/authorize`
  6. `POST https://xsts.auth.xboxlive.com/xsts/authorize` (`RelyingParty: "rp://api.minecraftservices.com/"`)
  7. `POST https://api.minecraftservices.com/launcher/login`
  8. `GET https://api.minecraftservices.com/entitlements/license?requestId={uuid}`
  9. `GET https://api.minecraftservices.com/minecraft/profile`

**Verification milestones:**
- Java discovery finds installed JDKs/JREs on Windows and reports accurate major versions & architectures.
- Vanilla Minecraft `1.21.4` launches to main menu with live logs visible in RustRinth (access token redacted!).
- Fabric `1.21.4` + Sodium launches smoothly with loader merging verified.
- NeoForge (or Forge) executes processors sequentially and launches successfully; second launch skips already-verified processor outputs.
- Enabling `close_on_launch` exits the launcher cleanly after spawning Minecraft (detached child keeps running).

**Rust concepts introduced:**
- `tokio::process::Command`, `Stdio::piped()`, `BufReader::lines()` for non-blocking log streaming.
- Bounded concurrency (`futures::stream::buffer_unordered(8)` / `Semaphore`).
- Platform-specific conditional compilation (`#[cfg(windows)]`, `#[cfg(unix)]`).
- Cryptography & encoding basics (`p256`, `sha2`, `base64`), secret redaction in `Debug`/logs.
- `Drop` / process lifecycle management (avoiding zombie processes, detaching when `close_on_launch`).

---

### Phase 5: `.mrpack` Modpacks, Export/Import, Optional CAS Store & Polish

**Goal:** Deliver full Modrinth modpack workflows (install & export `.mrpack`), per-instance overrides, optional content deduplication, and polish for daily-driver use.

**Files to create / modify:**
- Add `migrations/0004_modpacks_and_processes.sql` (and optionally `0005_content_store_opt.sql`).
- Create `src/pack/mrpack.rs`:
  - Open `.mrpack` zip archive (either local file or downloaded from Modrinth search).
  - Parse `modrinth.index.json` (`formatVersion`, `game`, `versionId`, `name`, `dependencies` map for `minecraft`, `fabric-loader`, `quilt-loader`, `forge`, `neoforge`, `files[]` with `path`, `hashes.{sha1,sha512}`, `env.{client,server}`, `downloads[]`, `fileSize`).
  - Filter out files where `env.client == "unsupported"`.
  - Guard every zip entry path (file downloads **and** `overrides/` / `client-overrides/`) against Zip Slip (`..`, absolute paths, Windows drive letters).
  - Download modpack files concurrently (**concurrency = `4`**) with fallback across `downloads[]` URLs, verify SHA-1/SHA-512, record in `instance_projects`.
  - Extract `overrides/` first, then `client-overrides/` on top (so client overrides win).
- Create `src/pack/export.rs`:
  - Generate `modrinth.index.json` from tracked `instance_projects` (fetching missing download URLs/hashes if needed).
  - Bundle untracked config/resource files into `overrides/` (excluding `logs/`, `crash-reports/`, `saves/` unless user opts in, and stripping sensitive files!).
  - Write `.mrpack` zip archive.
- Expand `src/ui/instance_detail.rs`:
  - Per-instance overrides tab: custom Java path, RAM override, extra JVM args, optional `pre_launch` / `wrapper` / `post_exit` hooks.
  - "Export `.mrpack`" button + "Import `.mrpack`" button on Instances tab (file picker dialog via `rfd`).
- *(Optional)* Create `src/content_store.rs`:
  - Content-addressable store under `store/content/<sha512>` with `reflink` (if supported) → `std::fs::hard_link` → `tokio::fs::copy` fallback, reference-counted in SQLite.
  - Garbage-collect unreferenced blobs only when no instance references them.
- Polish:
  - Diagnostic log file in `launcher_logs/` using `tracing` + `tracing-subscriber` (with token redaction).
  - Keyboard shortcuts (Ctrl+F focuses search, Enter launches selected instance).
  - Crash report detector (when Minecraft exits non-zero, auto-open Logs tab and offer to open newest `crash-reports/*.txt`).

**Verification milestones:**
- Installing a popular Fabric/NeoForge `.mrpack` from Modrinth search creates a fully playable instance with all overrides and mods verified.
- Exporting that instance produces a valid `.mrpack` that re-imports cleanly into a second instance.
- Unit test rejects a crafted `.mrpack` containing `../../evil.dll` or `C:\Windows\evil.dll`.
- Optional CAS test confirms two instances sharing Sodium store only one physical copy on disk (hardlink).

**Rust concepts introduced:**
- `zip` archive streaming & defensive path validation (`Component::Normal`).
- `tracing` structured logging & spans.
- Reference counting / GC invariants on disk + SQLite transactions (`sqlx::Transaction`).
- Graceful UX polish (cancellation tokens via `tokio_util::sync::CancellationToken`).

---

## 6. Risks, Pitfalls & Mitigations

| Risk / Pitfall | Details | Mitigation |
| :--- | :--- | :--- |
| **Rust 2024 `std::env::set_var` is `unsafe`** | Mutating process env vars while other threads exist is UB on POSIX. | Already handled in [src/main.rs](file:///e:/RustRinth/src/main.rs): use a single-threaded `new_current_thread()` Tokio runtime, explicitly `drop(bootstrap_rt)` before calling `unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") }`, and only then start Iced. Keep this invariant intact when adding `paths.rs` or `tracing`! |
| **Microsoft OAuth Client ID (`00000000402b5328`) & App Approval** | `reference/modrinth-code/packages/app-lib/src/state/minecraft_auth.rs:1056` uses `MICROSOFT_CLIENT_ID = "00000000402b5328"` and redirect `https://login.live.com/oauth20_desktop.srf` with Xbox `TitleId = "1794566092"`. **That is Mojang's official Launcher client ID**, not a generic public key. Impersonating Mojang's client ID violates Microsoft/Mojang guidelines and can break or get blocked without notice. | **Register your own Microsoft Entra ID (Azure AD) application** configured for personal Microsoft accounts + mobile/desktop loopback redirect (`http://127.0.0.1` with dynamic port) using PKCE S256, and apply to Mojang/Microsoft for Minecraft Services API access on that client ID. Document a config/env var (`RUSTRINTH_MS_CLIENT_ID`) rather than hardcoding someone else's ID. Never commit client secrets. |
| **Plaintext Token Storage** | Storing `access_token`, `refresh_token`, and the P-256 device private key in plaintext SQLite exposes the user's Minecraft account if `rustrinth.db` is copied or synced. | Prefer OS credential storage (Windows Credential Manager / DPAPI, macOS Keychain, Linux Secret Service via the `keyring` crate) for refresh tokens and P-256 private keys, storing only UUID, username, expiry, and a keyring reference in SQLite. Always redact tokens from logs and panic/error strings. |
| **Windows Paths, Spaces & `\\?\` Prefixes** | `std::fs::canonicalize()` on Windows returns extended-length verbatim paths (`\\?\C:\...`), which break older Java versions and some Forge processors. Spaces in usernames (`C:\Users\First Last\...`) break unquoted args. Also note Modrinth's own `util/jre.rs:54-59` has a double-backslash typo inside raw strings (`r"SOFTWARE\\JavaSoft\\JRE"`)! | Use **`dunce::canonicalize()`** (same crate Modrinth uses in `launcher/args.rs:12`), pass arguments via `Command::args(&[...])` (never shell strings!), and write Windows Registry paths with **single backslashes** inside `r"..."`. |
| **`javaw.exe` vs `java.exe` on Windows** | `javaw.exe` detaches stdin/stdout/stderr (no console window), which means `Stdio::piped()` captures zero log output when probing `-XshowSettings:properties` or streaming live logs. | Always probe Java using `java.exe`. For launching Minecraft, use `java.exe` with `CREATE_NO_WINDOW` (`0x0800_0000` via `std::os::windows::process::CommandExt::creation_flags`) when capturing live logs, or `javaw.exe` only when `close_on_launch` detaches logs. |
| **Modrinth API Rate Limits & Etiquette** | Modrinth enforces rate limits (~300 RPM public, Modrinth app caps itself locally at **120 RPM + 50 burst**). Missing `User-Agent` or ignoring `429 Retry-After` leads to blocks. | Keep descriptive `User-Agent` (`rustrinth/<ver> (<repo-or-contact>)`), implement local token bucket + `Retry-After` respect, cache search/tags/metadata in SQLite, and send `modrinth-download-meta` JSON header on downloads. |
| **Iced `0.14` Image & Memory Growth** | Caching unbounded raw decoded bitmaps or full-resolution 4K project icons balloons RAM and slows down `tiny-skia` software blitting. | Cap the in-memory icon cache (e.g., LRU of 128 entries), skip downloading icons larger than a sane byte threshold (e.g., 2 MB), and downscale thumbnails (e.g., 64×64) off the UI thread before creating `image::Handle`. |
| **GPU (`wgpu`) vs CPU (`tiny-skia`) Behavior** | `wgpu` may fail to initialize on broken/headless/VM GPU drivers; `tiny-skia` uses CPU cycles on large scrolling lists or animations. | Keep both backends compiled in. On `tiny-skia`, avoid continuous animations/spinners (which burn CPU every frame) and keep lists paginated. Log the active backend on startup, and consider documenting an automatic fallback hint (`--cpu` CLI flag or env var) if `wgpu` fails to create a window. |
| **Forge / NeoForge Processor Execution** | Processors fail silently if run out of order, with the wrong Java version (e.g., Java 8 vs 17/21), or with missing `data` substitutions. | Execute `processors` strictly sequentially, verify each JAR's `Main-Class` manifest attribute, skip steps whose `outputs` already match expected SHA-1 hashes, capture full stdout/stderr on failure, and surface the failing processor name in the UI. |
| **CVE-2026-114938 & JVM Flags** | Real Modrinth explicitly passes `-XX:-UseBASE64Intrinsics` for **Java >= 17** (`packages/app-lib/src/launcher/args.rs:144-166`). User-supplied `-cp`/`-Djava.library.path` flags can break launching. | Automatically append `-XX:-UseBASE64Intrinsics` whenever detected `java_major_version >= 17`. Reject or warn on custom user JVM args that override launcher-managed options (`-cp`, `-classpath`, `--class-path`, `-Djava.library.path`, etc.). |
| **Zip Slip & Incomplete Extractions** | Malicious `.mrpack` archives or interrupted Java runtime extractions can write outside target folders or leave corrupted runtimes. | Validate every archive entry resolves under target root (reject `..`, root prefixes, symlinks). Write an incomplete marker file (e.g. `.rustrinth-incomplete`) before extracting Java runtimes or packs, removing it only after full verification succeeds. |

---

## 7. Testing & Verification Strategy

### 1. Automated Unit Tests (`cargo test`)
Keep tests fast, deterministic, and 100% offline:
- **Database (`src/db.rs`):** Run all migrations on `Database::connect_in_memory()`, verify default settings, test instance CRUD, verify `ON DELETE CASCADE` deletes `instance_projects`, verify partial unique index on `minecraft_users(active) WHERE active = 1`, verify TTL `cache` expiration.
- **Serde Fixtures (`src/api/`):** Parse saved JSON snapshots for `/v2/search`, `/v2/project/{id}/version` (including `dependencies` and `hashes`), `modrinth.index.json`, Mojang `VersionManifest`, and Fabric/NeoForge/Quilt/Forge `ProfileMetadata`.
- **Rate Limiter & Backoff (`src/api/mod.rs`):** Parse numeric `Retry-After: 12` and HTTP-date `Retry-After`, verify token bucket pacing.
- **Hashing & Downloads (`src/net/download.rs`):** Verify SHA-1 & SHA-512 mismatch detection and cleanup of `.part` staging files using local temporary files (`tempfile`).
- **Path & Archive Safety (`src/pack/mrpack.rs`):** Reject `../escape`, `/etc/passwd`, `C:\evil`, and backslash traversal inside mock zip entries; verify `env.client == "unsupported"` filtering.
- **Launcher Pure Logic (`src/launcher/`):**
  - `library.rs`: Maven coordinate → path (`group:artifact:version[:classifier][@ext]`), OS/feature `parse_rules()` truth table across Windows/Linux/macOS & x86_64/aarch64.
  - `profile.rs`: `merge_partial_version()` replaces `${modrinth.gameVersion}`, deduplicates `include_in_classpath` libraries, preserves `data`/`processors`, appends args in order.
  - `args.rs`: Classpath separator (`;` vs `:`), placeholder substitution, `-XX:-UseBASE64Intrinsics` added on Java >= 17 and omitted on Java 8/11, rejection of overridden managed JVM flags, token redaction.
  - `jre.rs`: Parse captured `-XshowSettings:properties -version` outputs for Java 8 (`1.8.0_412`), Java 17, and Java 21 (Adoptium, Zulu, Microsoft builds).

### 2. Integration Tests (`tests/` or `#[ignore]`)
- **Local HTTP stub server tests** (e.g., `wiremock` or a tiny `tokio::net::TcpListener` mock): simulate `429 Retry-After`, chunked file download + hash check, and partial download retry without hitting live Modrinth servers in CI.
- **Opt-in live smoke tests (`cargo test -- --ignored`):** Query real Modrinth v2 (`/v2/search?query=sodium`), `launcher-meta.modrinth.com`, and Azul Zulu metadata API to catch upstream schema changes early.

### 3. Manual Smoke Checks on Windows
Run at the end of each relevant phase:
1. **Renderer toggle:** Switch GPU (`wgpu`) → CPU (`tiny-skia`) in Settings, restart, confirm `ICED_BACKEND=tiny-skia` takes effect cleanly (check GPU usage = 0% while scrolling), switch back to GPU.
2. **Search & icons:** Query `"sodium"`, switch project type to Shader/Resource Pack/Modpack, verify pagination and icon caching (second launch or repeat search loads smoothly).
3. **Instance & mod lifecycle:** Create Fabric `1.21.4` instance → install Sodium (verify `.jar` + hash + dependency install) → toggle disabled (`.jar.disabled`) → restart app (state persists) → delete instance (folder + DB rows gone).
4. **Java & Launch:** Verify discovery finds installed JDKs; launch **Vanilla `1.21.4`**, **Fabric `1.21.4` + Sodium**, and **NeoForge/Forge**; verify live log streaming works with redacted access token and zero zombie processes on exit.
5. **Close-on-launch:** Enable `close_on_launch`, launch Minecraft, confirm RustRinth exits cleanly while Minecraft continues running.
6. **`.mrpack` round-trip:** Install a real `.mrpack` modpack, launch it, export it back to `.mrpack`, and confirm re-import works cleanly.
7. **Windows edge cases:** Test with an instance path containing spaces (e.g. `Test Pack (1.21.4)`) and confirm clean launching with zero `\\?\` path failures.

---

*Next recommended step:* Complete the remaining **Phase 1** items (`src/paths.rs`, instance/project CRUD in `src/db.rs`, rate-limiting/filter endpoints in `src/api/`, and `src/api/meta.rs`), keeping each commit small and accompanied by unit tests.
