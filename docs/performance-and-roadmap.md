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
