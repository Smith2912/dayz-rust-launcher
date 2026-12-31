# Changelog

All notable changes to **DayZ Rust Launcher** are documented here.

## v1.0.4 — Automatic Self-Updater & Out-of-the-Box Local Mods / External Servers
- **Automatic verified self-updater (`src/updates.rs`, `installer/DayZLauncher.iss`, `src/gui.rs`, `src/gui/pages.rs`):** Background GitHub release checks 3s after startup (default on, toggleable under **Options → Updates & Support**), strict HTTPS allowlist, mandatory SHA-256 verification against `SHA256SUMS.txt` (`ring::digest::SHA256`), automatic silent install + relaunch via Inno Setup `/RELAUNCH` (or safe parameterized portable ZIP swap with `.old` rollback), 8-second cancelable idle countdown in the footer, automatic deferral to install-on-close when playing/downloading/reviewing, anti-loop cooldown, and cleanup of old staged versions.
- **Local mods & external servers out of the gate (`src/gui/mods_page.rs`, `src/integrity.rs`, `src/gui/a2s_engine.rs`, `src/gui/browser.rs`, `src/gui/steam.rs`, `src/gui/review.rs`, `src/gui/review/join.rs`, `src/gui/servers_page.rs`, `src/gui.rs`):** Auto-discovers `DayZ\@*` folders plus both `userDirectories` and `knownLocalMods` from `Local.json`, reads `meta.cpp` display names for local mods, supports fast local preflight compatible with obfuscated/PBO-Tools and unpacked dev mods, discovers external local DayZ servers on `127.0.0.1` (`27016`, `2303–2305`, `27017–27018`) in the **LAN** tab and includes loopback favorites, auto-probes `[port + 1, 27016, 27017]` on Direct Connect, auto-matches unpublished/local server mods (`steam_id = 0`) with inline **Folder** / **Pick folder…** actions, and always keeps **JOIN WITH CURRENT MODS** + **Retry** available in Join Review.

## v1.0.3 — Accurate Mod Dependency Graph & 1-Click Load-Order Fix
- **Fixed false-positive "Missing dependency" errors in Mod Graph (`src/mod_graph.rs`):** Scans `config.bin`/`config.cpp` at any subfolder depth inside PBOs (preferring compiled `config.bin` over sibling `config.cpp`), decompresses DayZ/Arma `Cprs` (LZSS) config entries with checksum verification, strips `//` & `/* ... */` comments outside strings, and ignores optional `#ifdef`/`#if` integration blocks while preserving `#ifndef` guards. Eliminates false missing-dependency warnings for built-in stubs (e.g., `MMG Base Storage` → `codelock`), optional integrations (e.g., `LBmaster_Garage`), and commented examples (e.g., `gebsfish`).
- **Grouped PBO prefix & CfgPatches conflicts (`src/mod_graph.rs`, `src/gui/mods_page.rs`):** Collapses multi-mod and multi-PBO overlaps into one row per conflicting mod set with hover tooltips showing all mods and shared prefixes/classes instead of repeating duplicate pairwise rows.
- **One-click full-graph load-order fix (`src/mod_graph.rs`):** Upgraded **Fix All Order Issues** to stable Kahn topological sorting over all enabled mod dependencies (with source-SCC cycle handling), resolving multi-hop dependency chains in a single click without breaking already-valid load order.

## v1.0.2 — Dummy-Proof Windows Installer
- **Dummy-proof Windows installer (`installer/DayZLauncher.iss`, `build.rs`, `package.ps1`, `.github/workflows/ci.yml`):** Added a single-file, zero-UAC Inno Setup 6 installer (`DayZLauncher-Rust-Setup.exe`) installing per-user to `%LOCALAPPDATA%\Programs\DayZ Rust Launcher` with 2-click express defaults (`DisableDirPage`, `DisableProgramGroupPage`, `DisableReadyPage`), Steam/DayZ auto-detection welcome screen, automatic safe in-place upgrade (auto-closing any open or tray-minimized launcher), Desktop & Start Menu shortcuts, optional `dayz://` HKCU link checkbox, clean Apps & Features uninstaller (preserving user settings unless confirmed), branded wizard BMPs generated in `build.rs`, and CI packaging enforcement via `package.ps1 -RequireInstaller`.

## v1.0.1 — Zero-Waste Fast Modded Handshake, Workshop Sync & Large Download Reliability
- **Full-stack surgical OS page-cache pre-warmer & persistent boot-range cache (`src/warmup.rs`, default-on under Options → One-click join):** Pre-warms `DayZ_BE.exe`, `DayZ_x64.exe`, core DLLs, vanilla `dta\` + `addons\` + DLC `addons\` (in the idle background after launcher startup), and required Workshop mod PBO boot sets in exact server load order using read-only default cached I/O (`share_mode(7)`, zero `FILE_FLAG_SEQUENTIAL_SCAN`, zero game file modification, RAM-budget capped at `min(512 MiB, avail_phys / 10)`). Drops lazily-streamed `.anm` animation clips to shrink the vanilla + mod boot set dramatically, persists parsed PBO header byte ranges in CRC32-protected `pbo-ranges-v1.bin` (invalidated on `(mtime_ns, len)` change) so repeat launches skip header parsing completely, deduplicates in-flight warmup dirs without self-cancelling on auto-join, and offloads `item_install_info` lookup off the UI thread. Also automatically applies `-noSplash`, `-skipIntro`, `-noPause`, `-world=empty`, and `-cpuCount=<cores>` on server joins without overriding user flags.
- **Pipelined single-socket Join Review A2S queries (`src/gui/a2s_engine.rs`, `src/gui/review/join.rs`):** Replaces dual `ssq::Client` sockets with a single non-blocking UDP socket sending `A2S_INFO` + `A2S_RULES` simultaneously at `t = 0`, handling shared or distinct challenges, out-of-order split packet reassembly, and 400 ms fast packet-loss retransmission (with automatic fallback for bzip2 splits).
- **Parallelized manifest verification & overlapped preflight (`src/integrity.rs`, `src/integrity/revisions.rs`, `src/preflight.rs`, `src/executor.rs`, `src/gui/review/sources/local.rs`):** Moved manifest decoding and `addons/` scanning onto the worker pool, cached `verified-v2.bin` in memory (`Arc<Records>`) with asynchronous post-launch flush, cached `appworkshop_221100.acf` `(mtime, len)` stamps to skip redundant re-parses, fired Steam's live version query concurrently before local `item_install_info` + USN checks, extended speculative version cache TTL to `60s`, spawned `DayZ_BE.exe` before saving `session.json`, skipped duplicate Win32 process snapshots on fast preflights (`< 250 ms`), tightened `wait_for_game_process` polling to `50 ms`/`100 ms`, and trimmed local RPT header reads to `32 KiB` / 16 lines.
- **Fixed installed Workshop mods showing as "Not installed" in Join Review:** Synced `self.mod_list` with live `ISteamUGC` subscriptions immediately after Steam connects, after bootstrap completes, and right before estimating missing mods in `GuiEvent::Requirements`. Updated `mods_page::apply_downloads` to insert newly downloaded Workshop items (unchecked so active presets stay untouched) with `meta.cpp` display names, updated `LauncherApp::missing` to honor live `ItemState::INSTALLED`, and surfaced `"Downloading…"` / `"Update available"` statuses accurately in the Join Review list.
- **Fixed multi-GB (`> 4 GB`) Workshop downloads failing halfway through on transient Steam errors:** Added progressive automatic retry (`3s` / `6s` / `12s`, up to 3 attempts) for transient `DownloadItemResult` failures (while failing immediately on permanent errors like `AccessDenied`, `Banned`, or `DiskFull`), added a 20 s post-callback settle wait so Steam finishes committing `appworkshop_221100.acf` and clearing `DOWNLOADING`, lowered concurrent download queueing from 8 to 4, added missed-callback recovery and active-validation-aware stall limits (`900s` active / `300s` idle), added a 5 s end-of-preflight state settle wait, and increased `integrity.rs` index/manifest read retries (`10s` / `5s`).

## v1.0.0 — Local Test Server, Offline Practice Mode & 1.0 Release
- **Isolated local test server & offline practice mode (`src/local_server.rs`):** Launches `DayZServer_x64.exe` strictly inside `%LOCALAPPDATA%\dayz-launcher-rs\local-server-v1\` with generated `serverDZ.cfg`, `server-mods.par`, and isolated `profiles\` logs (never modifying Steam `DayZServer` files). Accessible from **Play → Local Test Server / Practice…** and **Servers → LAN → Local Test Server…**.
- **Multi-library `DayZServer_x64.exe` discovery (`src/locator.rs`):** Finds DayZ Server across `DAYZ_SERVER_DIR`, sibling installs, Steam `libraryfolders.vdf`, and standard `C:`–`G:` Steam libraries, with a one-click Steam install link (`steam://install/223350`) when missing.
- **Mod Graph pre-check, loopback A2S readiness & auto-join:** Flags dependency/order/conflict issues before booting, polls `127.0.0.1:<query_port>` every 1 s on a background supervisor thread until live, optionally auto-joins with a temporary BattlEye override (leaving public server `use_be` untouched), shows footer status with **Open** / **Stop**, and cleanly stops the server on launcher exit.
- **Server `.RPT` crash diagnostics (`src/diagnostics.rs`):** Extended `diagnostics` with `analyze_server_logs()` to parse `DayZServer_x64_*.RPT` alongside `crash_*.log` / `script_*.log` on unexpected exit or on demand (**Analyze Logs**).

## v0.9.0 — DayZ Config & Keybind Manager, Visual Tweaker & Power-User UI
- **`Documents\DayZ` config & keybind snapshot manager (`src/dayz_config.rs`):** Discovers the user's real Documents folder via Windows Shell registry keys, saves named snapshots of `DayZ.cfg`, `*_settings.DayZProfile`, and `*.dayz_preset_*.xml` keybinds (excluding logs and `chars.DayZProfile`) under `%LOCALAPPDATA%\dayz-launcher-rs\config-snapshots-v1`, creates automatic `auto-backup-original` / `auto-backup-latest` backups before every edit or restore, and supports safe atomic restore.
- **Safe visual FPS & graphics tweaker:** Losslessly updates `viewDistance`, `preferredObjectViewDistance`, `sceneComplexity`, `shadowZDistance`, `fov` (with 16:9 horizontal readout), `headBob`, `mouseSmoothing`, `VSync`, `PostFX`, and `FXAA` while preserving comments, line endings, resolution, and player name. Includes **Competitive FPS**, **Balanced**, and **High Quality** presets (preserving current FOV).
- **Official `.html` preset import & drag-and-drop:** Added `presets::parse_html_preset` for Bohemia `.html` mod exports (preserving exact `ModContainer` order) across **Mods → Preset → Import** and **Server Join Review**, plus full-window drag-and-drop overlay and import.
- **Compact Pro server table & accent themes:** Added `compact_servers` (30px rows) and `accent_theme` (`DayZ Red`, `Tactical Olive`, `Frostline Cyan`, `Amber Night`) persisted in `ui.json`, applied live across launcher chrome while keeping semantic error/warning indicators on red.

## v0.8.0 — Server Organization, Comparison & Playtime / Mod Updates
- **Favorite server collections, wipe countdowns & local playtime tracker:** Extended `server-intel-v1.json` (backward compatible via `#[serde(default)]`) with per-server collections (`group:` / `col:` tokens + clickable pills on **Favorites**), `YYYY-MM-DD` wipe-date countdown badges, and local playtime/session/crash tracking (`played` token) recorded automatically between `GameSeen` and `Exited`.
- **Side-by-side server compare:** Pin up to 2 servers via **Compare** on expanded rows to inspect map, players, ping, time, playtime, wipe, shared mods, unique mod IDs, and missing mods with **Join A**, **Join B**, **Swap**, and **Clear**.
- **1-click Rejoin after crash/kick:** Added **Rejoin Server** to the post-crash/kick diagnostic modal when a last-launched server is available.
- **Recent Workshop mod updates feed & Update All:** Added **Updates** button on the **Mods** toolbar (and **More → Recent Workshop Updates...**) listing outdated mods at top with per-mod **Update** and **Update All (N)** plus recently updated Workshop timestamps.

## v0.7.0 — Pre-Join Intelligence & Network Telemetry
- **Pre-join download size & Workshop drive free-space guard:** Queries cached Steam Workshop `file_size` metadata in batches for missing mods, shows per-mod sizes on Join Review rows, checks exact free bytes on the Workshop drive (`GetDiskFreeSpaceExW`), and displays green/amber/red space warnings (`< 1 GiB` margin = Low, `< total` = Insufficient).
- **On-demand 5-packet A2S ping, jitter & packet-loss probe:** Click **Ping test** on any expanded server row to send 5 spaced `A2S_INFO` queries (handling challenge replies) and view `Stable`/`Moderate`/`Unstable`/`Unreachable` grades, average RTT, jitter, packet loss, and 5 mini latency bars.
- **Real-world sunrise/sunset countdown:** Parses server `HH:MM`, `etm`, and `entm` tags to display estimated real-world minutes until sunrise or sunset on the server row sun/moon tooltip and **In-Game Time** detail field.

## v0.6.0 — Core Hardening & Foundation

### Highlights
- **Multi-drive Steam library discovery:** Automatically finds DayZ across all configured Steam libraries via `libraryfolders.vdf` (modern and legacy formats), Steam registry roots (`HKLM`, `WOW6432Node`, `HKCU`), common drive letters (`C:`–`G:`), and an optional `DAYZ_GAME_DIR` environment override.
- **Single-instance & live `dayz://` forwarding:** Opening a second launcher window or clicking a `dayz://connect/IP:PORT` link while the launcher is already running restores the existing window and routes the validated join link straight into Join Review over a session-scoped Windows named pipe.
- **Opt-in GitHub update checker & support tools:** New **Options → Updates & Support** section with a manual **Check for updates** button (strictly opt-in, URL-validated, never auto-downloads), **Open data folder**, and **Copy diagnostics** (redacted summary excluding Steam IDs and local paths).
- **Hardened codebase & CI:** Eliminated all `cargo clippy --all-targets -- -D warnings` lints, removed non-test `.unwrap()` calls in shell/font/texture/preferences paths, switched preference saves to atomic writes, and added GitHub Actions CI plus bug/feature issue templates.

## v0.5.0 — System Tweaker & Server Owner Ecosystem
- Per-server mod-update diffs (`added`, `removed`, `updated`, `reordered`) in Join Review against the last confirmed join or verified snapshot.
- Launch & CPU performance profiles (`launch-profiles-v1.json`) with optional preset links, appended `FIELDS[15..20]` (`cpuCount`, `noSplash`, `skipIntro`, `noborder`, `malloc`), and one-click Quick Tweaks (`High FPS`, `Fast Borderless`, `Creator / Modding`).
- Rich verified server cards (`tagline`, `discord`, `website`, `wipeSchedule`, `lastWipe`, `nextWipe`, `rules`) in user-pinned HTTPS manifests (`schema: 1`), `Publish-DayZMods.ps1` flags, and `SERVER-MANIFEST.md`.

## v0.4.0 — Power-User Mod & Disk Manager
- Shareable compact modpack codes (`DZPACK1:...`) preserving exact load order.
- Live Workshop download progress bars, MB/s speed, and ETA inside **Mods** and the footer.
- Offline PBO `sreV` / `\x00raP` / `config.cpp` dependency, load-order, and conflict detector with one-click fixes.
- Opt-in Workshop Disk Cleaner showing per-mod GB, leftover folders, and two-step safe cleanup.

## v0.3.0 — Smart Server Intelligence & Zero-Friction Join
- Steam Friends-on-server radar (zero network, never writes friend IDs or names to disk).
- Structured tag & fuzzy search across ~10,000 servers (`map:`, `ping:`, `1pp`/`3pp`, `modded`, `friend`, acronyms).
- Private personal server notes and passive local population-history sparklines.
- Automatic post-crash / kick RPT & BattlEye diagnostic analyzer with one-click mod repair.
- Opt-in `dayz://` HKCU protocol registration (no admin prompt) and single-server open-slot watcher.

## v0.2.0 — Ultra-Performance Pass
- Custom 16-socket non-blocking UDP A2S engine (`Safe`, `Fast`, `Ludicrous`) with pipelined Official RSA verification.
- SHA-NI accelerated bulk Workshop hashing (`~4.18 GB/s` cold NVMe) with overlapped USN revision checks.
- Binary caches (`official-v2.bin`, `community-v2.bin`, `verified-v2.bin`, `font-cache-v1.bin`).
- Direct Win32 process helpers replacing `sysinfo`, decoupled startup, and optional Performance HUD (`Ctrl+Shift+P`).

## v0.1.0 — Initial Public Release
- One-click server join with live requirements checks, BattlEye handoff, Workshop verification/repair, and non-destructive mod presets.
- Overflow/incomplete server mod-list recovery (local history, logs, presets, opt-in peer discovery, pinned owner manifests).
- Custom executable/window/tray icon and runtime loading of installed DayZ launcher theme images.
