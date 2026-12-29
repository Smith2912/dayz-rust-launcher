# DayZ Rust Launcher — Ultra-Performance Pass & Feature Roadmap

## Non-Negotiable Guardrails

1. **Universal Windows x64 compatibility:** Runtime CPU feature dispatch only (`sha1 0.10` auto-dispatches SHA-NI via `cpufeatures`; `memchr` auto-dispatches AVX2/SSE2). Distributable builds must never use `-C target-cpu=native`.
2. **Zero integrity shortcuts:** Every Workshop file must still match Steam's installed manifest, size, and SHA-1 (or exact Windows volume serial + 128-bit FileId + USN + ChangeTime + LastWriteTime + size + manifest + digest match). Local PBO checks remain full SHA-1. Official server RSA-SHA256 signature verification remains mandatory.
3. **Zero extracted DayZ artwork on disk:** `src/gui/art.rs` memory-maps `DayZLauncher.resources.dll` in place and never writes extracted images to disk. Only the launcher's own rasterized Arial DirectWrite glyph atlas (`font-cache-v1.bin`) may be cached locally.
4. **Strict zero-backend privacy:** Zero external launcher servers, accounts, or telemetry. Full compatibility with vanilla `.preset2` and `FavouriteServers.xml`.
5. **Reproducible paired benchmarks:** `live_public_refresh` remains 100% uncached (zero cache read/write).

---

## Phase 1: Ultra-Performance Pass (v0.2.0 Local)

### Performance Budgets (Ryzen 5 9600X, NVMe)

| Metric | Vanilla | v0.1.0 Baseline | v0.2.0 Target |
|---|---:|---:|---:|
| Startup to first responding window | 899 ms | 457 ms | **< 120 ms** |
| 1,000 live Community names (uncached) | 15.02 s | 4.47 s | **< 1.0 s** |
| Full ~9,700 Community refresh (uncached) | — | 26.82 s | **< 5.0 s** |
| 250 verified Official servers (uncached) | 6.51 s | 4.35 s | **< 1.5 s** |
| 10,000-row filter + sort | — | multi-ms/frame | **< 0.5 ms** (0 ms idle) |
| Cold 80-mod (~31 GB) SHA-1 verify | — | 15.72 s | **< 5.5 s** (NVMe-bound) |
| Warm 79-mod repeat preflight check | — | 247.3 ms | **< 100 ms** (< 6–10 ms local USN) |

### Architecture Changes

- **Build profile & binary hygiene:** Release profile tuned to `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`. Optional PGO build helper in `scripts/build-pgo.ps1`. Pre-baked 64×64 and 16×16 RGBA launcher icons generated in `build.rs` (zero runtime `Lanczos3` resize).
- **Direct Win32 process management (`src/winproc.rs`):** Replaces `sysinfo` entirely with Toolhelp32 snapshots, `NtQueryInformationProcess(ProcessCommandLineInformation)`, `OpenProcess(SYNCHRONIZE)` + `WaitForSingleObject`, `K32GetProcessMemoryInfo`, and `SetThreadPriority(THREAD_PRIORITY_BELOW_NORMAL)`.
- **Telemetry & Performance HUD (`src/perf.rs`):** Zero-overhead startup stage timer logged to `Ctrl+Shift+L` and `tracing::info!`, plus atomic runtime counters feeding an optional toggleable Performance HUD (`Options → Launcher Options → Show performance HUD` or `Ctrl+Shift+P`, off by default).
- **Non-blocking startup:** Eliminates duplicate `GamePaths::locate()` and `Views::new()`. Defers `steam.connect()` until after Frame 1 paints. Loads `art.rs` via memory-mapped `DayZLauncher.resources.dll` with SIMD `memchr::memmem` resource table lookup and parallel image decoding off the UI thread. Moves `SteamStatus`, mod scan, presets, news cache, and binary catalog loading off the startup critical path.
- **Cached DirectWrite typography (`src/gui/typography.rs`):** Shares one `IDWriteFactory`/`IDWriteFontCollection`, stores Latin-1 glyphs in a flat `[Option<(Rect, f32)>; 256]` table plus `FxHashMap<(u16, u16), f32>` kerning pairs, caches the launcher's own rasterized Arial atlas in `%LOCALAPPDATA%\dayz-launcher-rs\font-cache-v1.bin` keyed on `arial.ttf` size/mtime, and avoids per-call `String` allocations.
- **Compact binary caches (`src/bincache.rs`):** Versioned little-endian format with magic + CRC32 + atomic rename for `official-v2.bin`, `community-v2.bin`, `verified-v2.bin` (consolidating per-manifest JSON files into one file), and `font-cache-v1.bin`. Keeps human-readable JSON for tiny `session.json` / `ui.json`, and keeps 1-time migration fallbacks from v1 JSON files.
- **Sub-0.5 ms server browser (`src/gui/browser.rs`, `src/gui/servers_page.rs`):** Pre-indexed `ServerRow` fields (`ip_u32`, `query_port`, `name_lower`, `map_lower`, bitpacked `flags`, `time_mins`), `FxHashSet` favorites lookup, `memchr::memmem::Finder` filtering, and dirty-keyed visible row index caching (0 ms when unchanged).
- **Custom multi-socket UDP A2S engine (`src/gui/a2s_engine.rs`):** Dedicated thread with 8–16 non-blocking IPv4 UDP sockets (`SO_RCVBUF = 2 MiB`, `SO_SNDBUF = 1 MiB`), adaptive token-bucket + AIMD congestion control (`Safe`, `Fast` default, `Ludicrous`), 3-tier priority queue (Official/Favorites/cached burst, fresh Community, single retry), zero-alloc `A2S_INFO` state machine, and pipelined `A2S_RULES` multi-packet split reassembly + RSA-SHA256 verification using a disk-cached BI RSA public key with background refresh and rotation fallback.
- **Zero-wait streaming directory (`src/gui/live.rs`):** Drains `GetServerDetails(i)` from Steamworks `RequestInternetServerList` immediately on every tick (no 600 ms freeze stall), releases Steam sockets as soon as stable (`120 ms`), auto-retries once on Steam CM 0-count responses, and bursts Favorites + cached endpoints at `t = 0 ms` in GUI mode (never in `live_public_refresh`).
- **NVMe-saturating mod verification (`src/integrity.rs`, `src/integrity/revisions.rs`):** Switches bulk file hashing from `ring` to `sha1 0.10` (runtime SHA-NI dispatch), opens files with `FILE_FLAG_SEQUENTIAL_SCAN` + `FILE_SHARE_READ`, eliminates redundant `metadata()` syscall via `FileStandardInfo`, uses file-level LPT work-stealing across tuned worker threads with 1–2 MiB reusable buffers, and persists all USN revisions in `verified-v2.bin`.
- **Overlapped preflight & speculative pre-warm (`src/preflight.rs`):** Runs local USN checks concurrently with Steam's `live_versions()` query, wakes UI via `egui::Context::request_repaint()` immediately on completion, pumps Steam callbacks at 1–2 ms during preflight/review, and supports a short-lived (15 s) low-priority speculative version check on server review/expand without skipping live `item_state`/`item_install_info`/USN/manifest checks.

---

## Phase 2: Feature Roadmap (v0.3–v0.5)

Seamless DayZ dark/red visual theme with optional expanded Pro views. Every feature wave is gated by Phase 1's performance budgets.

### Wave 1 (v0.3) — Smart Server Intelligence + Zero-Friction Join *(Shipped in `v0.3.0`)*
- **Default-on passive features:**
  - Steam Friends-on-server radar (`ISteamFriends::GetFriendGamePlayed`).
  - Instant fuzzy and structured tag search (e.g., `map:sakhal ping:<80 1pp`).
  - Automatic post-crash/kick RPT & BattlEye diagnostic analyzer with 1-click Repair / Re-verify.
  - Personal server notes and passive local population history.
- **Opt-in features:**
  - `dayz://` HKCU protocol registration (zero UAC).
  - Slot-open auto-queue single-server A2S watcher with toast/sound/auto-join.
- **Verified gates:** 91/91 unit tests passing, 0 compiler warnings, `benchmark_local_browser` on 9,698 Community rows at `262.1 µs` filter+sort / `158.6 µs` smart+tag / `7 ns` cached hit, `installed_theme` passed, EXE `11,778,048` B.

### Wave 2 (v0.4) — Power-User Mod & Disk Manager *(Shipped in `v0.4.0`)*
- Orphaned GB Workshop cleaner.
- Mod dependency & PBO conflict graph.
- Shareable compact modpack codes.
- Live in-launcher Workshop download speed/ETA monitor.
- **Verified gates:** 99/99 unit tests passing, 0 compiler warnings, 40 real mods (121 PBOs) scanned in `98.4 ms` / analyzed in `140.7 µs`, `benchmark_local_browser` on 9,698 Community rows at `268.9 µs` filter+sort / `157.5 µs` smart+tag / `6 ns` cached hit, `installed_theme` passed, EXE `12,075,008` B.

### Wave 3 (v0.5) — System Tweaker + Server Owner Ecosystem *(Shipped in `v0.5.0`)*
- Per-server mod-update diffs.
- CPU/launch performance profiles & multi-profile switcher.
- Rich verified server cards (Discord/wipe/rules metadata).
- **Verified gates:** 105/105 unit tests passing, 0 compiler warnings, `Publish-DayZMods.ps1` minimal/card/validation tests passing, `benchmark_local_browser` on 9,466 Community rows at `270.5 µs` filter+sort / `158.1 µs` smart+tag / `6 ns` cached hit, `installed_theme` passed, EXE `12,212,736` B.

---

## Phase 3: Road to v1.0.0

Step-by-step milestone releases gated by zero compiler/clippy warnings, zero new performance regressions, and full live screenshot verification.

### v0.6.0 — Core Hardening & Foundation *(Shipped in `v0.6.0`)*
- Multi-library Steam discovery (`libraryfolders.vdf` modern & legacy + `HKLM`/`WOW6432Node`/`HKCU` + `C:`–`G:` + `DAYZ_GAME_DIR`).
- Single-instance guard + session-scoped Windows named-pipe `dayz://` forwarding.
- Opt-in GitHub update checker (`Options → Updates & Support`), Open data folder, and Copy redacted diagnostics.
- Atomic `ui.json` saves, non-test `.unwrap()` cleanup, 0-warning `cargo clippy --all-targets -- -D warnings`, GitHub Actions CI, issue templates, and `CHANGELOG.md`.
- **Verified gates:** 112/112 unit tests passing, 0 clippy warnings, `Publish-DayZMods.ps1` self-test passing, `benchmark_local_browser` on 9,466 Community rows at `259.9 µs` filter+sort / `165.3 µs` smart+tag / `6 ns` cached hit, `installed_theme` passed, EXE `12,275,200` B (`0.6.0`).

### v0.7.0 — Pre-Join Intelligence & Network Telemetry *(Shipped in `v0.7.0`)*
- Pre-join missing-mod download size (MB/GB) and Workshop drive free-space guard.
- On-demand 5-packet A2S ping, jitter, and packet-loss stability probe.
- Real-world sunrise/sunset countdown from server in-game time and day/night acceleration.
- **Verified gates:** 117/117 unit tests passing, 0 clippy warnings, `benchmark_local_browser` on 9,466 Community rows at `263.6 µs` filter+sort / `157.7 µs` smart+tag / `6 ns` cached hit, `installed_theme` passed, EXE `12,339,200` B (`0.7.0`).

### v0.8.0 — Server Organization, Comparison & Playtime / Mod Updates *(Shipped in `v0.8.0`)*
- Custom favorite server collections/folders.
- Side-by-side server compare (ping, shared vs extra mods, download GB).
- 1-click Rejoin Same Server from the crash/kick analyzer.
- Local per-server playtime, session, and wipe tracker.
- Recent Workshop mod updates feed with 1-click Update All Outdated.
- **Verified gates:** 121/121 unit tests passing, 0 clippy warnings, `benchmark_local_browser` on 9,513 Community rows at `299.7 µs` filter+sort / `165.5 µs` smart+tag / `7 ns` cached hit, `installed_theme` passed, EXE `12,472,832` B (`0.8.0`).

### v0.9.0 — DayZ Config & Keybind Manager + Visual Tweaker + Power-User UI *(Shipped in `v0.9.0`)*
- `Documents\DayZ` keybind, HUD, and video config snapshot backup & restore (`src/dayz_config.rs`).
- Safe visual FPS/graphics config tweaker (`viewDistance`, `preferredObjectViewDistance`, `sceneComplexity`, `shadowZDistance`, FOV, `headBob`, `mouseSmoothing`, `VSync`, `PostFX`, `FXAA`) with automatic backup.
- Official `.html` preset import + drag-and-drop file import onto the launcher window.
- Compact Pro server table density (`30px` rows) and optional accent themes (`DayZ Red`, `Tactical Olive`, `Frostline Cyan`, `Amber Night`).
- **Verified gates:** 127/127 unit tests passing, 0 clippy warnings, `benchmark_local_browser` on 9,513 Community rows at `266.7 µs` filter+sort / `158.3 µs` smart+tag / `7 ns` cached hit, `installed_theme` passed, EXE `12,750,848` B (`0.9.0`).

### v1.0.0 — Local Test Server / Offline Practice Mode & Final 1.0 Release *(Shipped in `v1.0.0`)*
- One-click isolated `DayZServer_x64.exe` / offline practice mode (`src/local_server.rs`) using the active mod preset, multi-library discovery (`src/locator.rs`), Mod Graph pre-check, loopback A2S readiness probe + optional auto-join, and server `.RPT` crash analysis (`src/diagnostics.rs`).
- **Verified gates:** 133/133 unit tests passing, 0 clippy warnings, `benchmark_local_browser` on 9,513 Community rows at `287.1 µs` filter+sort / `189.7 µs` smart+tag / `11 ns` cached hit, `installed_theme` passed, EXE `12,888,064` B (`1.0.0`).
