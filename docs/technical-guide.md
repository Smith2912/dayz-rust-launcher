# DayZ Rust Launcher reference

[Back to the player guide](../README.md) · [Benchmark details](#benchmark-details) · [Mod list recovery](#server-requirements) · [Privacy and sharing](#optional-peer-discovery) · [File checks](#file-verification-and-repair) · [Build instructions](#build-from-source)

## Check the Windows download

The Windows release is unsigned. Compare the ZIP with the [published checksums for the latest release](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/SHA256SUMS.txt) if you downloaded the latest version. Run this in the download folder.

```powershell
Get-FileHash .\DayZLauncher-Rust.zip -Algorithm SHA256
```

## Benchmark details

### Live server lists

On December 22, 2026, I ran the installed DayZ launcher’s server browser (version `1.06.164.368`) and DayZ Rust Launcher v0.1.0 (release mode, revision `fb4fa16`) on the same Windows 11 PC with a Ryzen 5 9600X. I kept Steam online and ran one launcher at a time. Each run used a fresh process, requested Official and Community together, and counted live names only. I left Steam and Windows caches alone.

The timer starts just before the two requests. It stops at each milestone when the browser delivers that many distinct addresses with a server name, before drawing the screen. This measures how soon there are names to browse. It excludes startup, Workshop downloads and loading into DayZ.

- **Vanilla.** The [test helper](benchmarks/Stock.cs) loads the installed launcher’s own `ServerBrowserService`, `OfficialServerListSource` and `InternetServerListSource`. It counts each game address and port once in `ExpandedRaw` batches. It runs the Steam callbacks with Workshop monitoring off. The directory can finish before the server details arrive, so the helper continues counting for 30 seconds.
- **Rust.** The [live refresh test](../src/gui/steam.rs) counts distinct game addresses and ports in named `ListRow` events. It runs until the lists finish and checks the final counts. The table uses the first occurrence of each milestone.

Vanilla requests additional server details and delivers rows in batches. Rust can show a Community name before looking up that server’s required mods. The launchers can apply different filters and receive different replies. A faster time here does **not** establish how long a full refresh or a join takes.

#### Individual runs

The table follows the order tested. Times are milliseconds to the first 1, 100 and 250 names in each list, plus 1,000 for Community. A dash means the list returned no names. These are the six paired trials, excluding setup and a separate vanilla pilot.

| Pair | Launcher | Official 1 | 100 | 250 | Community 1 | 100 | 250 | 1,000 |
|---:|:---|---:|---:|---:|---:|---:|---:|---:|
| 1 | Rust | 1930 | 2605 | 4467 | 1210 | 1710 | 1960 | 4467 |
| 1 | Vanilla | 2507 | 4507 | 6508 | 2507 | 2507 | 4507 | 14524 |
| 2 | Vanilla | 2509 | 4510 | 6510 | 1509 | 2509 | 4510 | 15515 |
| 2 | Rust | 1718 | 2364 | 4284 | 1174 | 1663 | 1928 | 4476 |
| 3 | Vanilla | — | — | — | 1503 | 2503 | 4503 | 15517 |
| 3 | Rust | 1127 | 1830 | 3731 | — | — | — | — |
| 4 | Rust | 1937 | 2678 | 4506 | — | — | — | — |
| 4 | Vanilla | — | — | — | 2506 | 2506 | 4506 | 17529 |
| 5 | Vanilla | 2505 | 4506 | 6506 | 2505 | 2505 | 4506 | 14521 |
| 5 | Rust | 1742 | 2449 | 4308 | 1058 | 1557 | 1812 | 4352 |
| 6 | Rust | 1922 | 2567 | 4398 | 1416 | 1917 | 2186 | 4691 |
| 6 | Vanilla | 2508 | 4509 | 6512 | 2509 | 2509 | 4509 | 18526 |

I used the median for each launcher across the same successful pairs (1, 2, 5, 6). For an even number of measurements I averaged the middle two. I rounded individual times to milliseconds before calculating medians. In pairs 3 and 4, vanilla delivered zero Official names in 30 seconds and Rust received zero Community addresses from Steam. Both Rust tests failed their final count check. Neither pair contributes a time to the comparison. I increased the pause between tests from about four seconds to 25–30 seconds for the last pairs. The cause of the empty lists is unknown.

Steam printed `m_pRulesResponseTarget` warnings during vanilla runs 2, 5 and 6. In runs 5 and 6 they came after the last timed milestone. All three runs reached every milestone. In the one matched pair without warnings, 1,000 Community names took 14.52 s for vanilla and 4.47 s for Rust. With all matched runs the figures were 15.02 s and 4.47 s.

<details>
<summary>Repeat the live tests on Windows</summary>

Start Steam, close both launchers and run each test separately from the repository root. Leave time between requests. The helper targets this installed DayZ build and depends on its internal class names. Update the game path for your installation. The compiler and output are local, and no game files are redistributed.

```powershell
# Vanilla, in a separate PowerShell session
$game = 'C:\Program Files (x86)\Steam\steamapps\common\DayZ'
$lib = "$game\Launcher"
$env:DAYZ_BENCH_DIR = $game
$env:SteamAppId = '221100'
$env:SteamGameId = '221100'
$env:Path = "$lib;$env:Path"
$out = Join-Path $env:TEMP ("DayZBench-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $out | Out-Null
& "$env:WINDIR\Microsoft.NET\Framework\v4.0.30319\csc.exe" /nologo /platform:x86 /optimize+ `
    "/out:$out\Stock.exe" "/r:$game\DayZLauncher.exe" "/r:$lib\SteamLayerWrap.dll" `
    "/r:$lib\SharedResources.dll" "/r:$lib\Utils.dll" /r:System.Xml.Linq.dll docs\benchmarks\Stock.cs
if ($LASTEXITCODE) { throw 'Could not build the vanilla test helper' }
Push-Location $out
try { .\Stock.exe 30 } finally { Pop-Location }
```

```powershell
# Rust, with the build prerequisites below
cargo test --release --locked --bin dayz-launcher-rs live_public_refresh -- --ignored --nocapture
```

Vanilla prints the list, milestone and elapsed milliseconds. Rust prints the unit with the time. Keep failed attempts in the record. The Rust test fails its final check if it gets 200 or fewer Official servers or 9,000 or fewer Community servers. Steam can print account information, so keep raw logs private.

</details>

### Opening the launcher

I started the installed `DayZLauncher.exe` and the Windows v0.1.0 release of `dayz-launcher-rs.exe` without arguments, using each executable’s own folder. I started the stopwatch immediately before PowerShell’s `Start-Process -WindowStyle Hidden`, then checked the process about every 10 ms until Windows reported a responding main window titled “DayZ Launcher”. Both programs exposed this window. This measures the first responding window, which can precede fully drawn controls and server results.

| Pair | Started first | Vanilla | Rust |
|---:|---|---:|---:|
| 1 | Vanilla | 1,506 ms | 723 ms |
| 2 | Rust | 871 ms | 426 ms |
| 3 | Rust | 881 ms | 476 ms |
| 4 | Vanilla | 917 ms | 438 ms |
| **Median** | | **899 ms** | **457 ms** |

I checked the window title again three seconds later, requested a normal close and waited for exit before the next test. All eight launches exited cleanly. The PC was already running Steam, and I did not clear caches between launches.

### Earlier Rust-only refresh test

On December 21, 2026, a separate release-mode run finished 287 Official servers in 8.03 s and 9,702 Community servers in 26.82 s, including retries and timeouts. The first 100 names took 2.09 s and 1.37 s respectively. These single-run results are separate from the paired comparison.

In a separate earlier comparison of two **Rust development builds**, the Official tab finished in 9.99 s for 288 servers and then 5.40 s for 290. Community finished in 121.72 s for 9,730 servers and then 26.08 s for 9,749. These single runs had different response counts and network conditions.

### v0.2.0 Performance Pass

Measured on December 28, 2026 on the same Windows 11 PC (Ryzen 5 9600X, Crucial P310 NVMe, RTX 5070) with release profile `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`. See [performance-and-roadmap.md](performance-and-roadmap.md) for architecture details and the Phase 2 roadmap.

#### Live server lists (`v0.2.0`, `glow-backend`, `Fast = 420 / 2400`, O(1) `ep_to_gen`, `+64` Official headroom)

Two spaced uncached `live_public_refresh` runs (25 s cooldown, zero disk cache reads or writes). Steamworks supplies the directory stream; the custom 16-socket non-blocking UDP A2S engine (`src/gui/a2s_engine.rs`) performs all live `A2S_INFO` queries and pipelines Official `A2S_RULES` + RSA-SHA256 verification.

| Run | Official 1 | 100 | 250 | Complete | Community 1 | 100 | 250 | 1,000 | 5,000 | 9,000 | Complete | Retries |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 1996 ms | 2248 ms | 2548 ms | 7482 ms (288/292) | 1103 ms | 1167 ms | 1279 ms | 1932 ms | 4127 ms | 6575 ms | 8545 ms (9565/10000) | 3 / 657 |
| 2 | 696 ms | 1110 ms | 1439 ms | 6281 ms (290/292) | 506 ms | 678 ms | 816 ms | 1284 ms | 3249 ms | 5299 ms | 6922 ms (9605/10000) | 3 / 441 |
| **Mean** | **1346 ms** | **1679 ms** | **1994 ms** | **6881 ms** | **804 ms** | **923 ms** | **1048 ms** | **1608 ms** | **3688 ms** | **5937 ms** | **7734 ms** | |

An earlier `680 / 3600` pacing experiment produced 3× more packet retries (`1,472–2,128` vs `441–842`) and fewer Official replies, so `Fast` remained at `420 / 2400`.

#### Startup & GPU backend A/B (`eframe 0.27`, no `persistence`, 4 paired runs each)

| Build | EXE size | Frame 1 | Vanilla median | Rust median |
|---|---:|---:|---:|---:|
| `glow-backend` (default, before Frame-1 breather) | 11,494,400 B | 147 ms | 865.5 ms | **440.0 ms** |
| `glow-backend` (default, final decoupled Frame 1/2) | 11,492,352 B | 144 ms | 984.5 ms | **469.0 ms** |
| `wgpu-backend` (optional Cargo feature) | 16,165,376 B | 753 ms | 935.0 ms | 487.5 ms |

Stage trace on the decoupled `glow-backend` release build: `elev=8ms paths=8ms win=11ms f1=144ms art=158ms cat=169ms mods=175ms steam=236ms`. Remaining time to Windows' `MainWindowHandle`/`Responding` is dominated by OS launch overhead (~80 ms), `winit`/OpenGL context creation (~136 ms), and initial OpenGL driver texture upload/swap.

#### Browser index, binary caches & mod verification (`v0.2.0`)

- **Binary catalog & filter/sort (`benchmark_local_browser`):**
  - Official (`official-v2.bin`, `41,908` B vs `102,590` B JSON, -59%): 283 rows cold load+index **`550.5 µs`** (was `5.59 ms`, 10.2× faster), filter+sort (44 hits) **`3.78 µs`**, cached frame hit **`6 ns`**, unfiltered **`96 ns`**.
  - Community (`community-v2.bin`, `1,838,463` B vs `3,924,333` B JSON, -53%): 9,698 rows cold load+index **`10.30 ms`** (was `13.86 ms`), filter+sort (2,932 hits) **`201.7 µs`**, cached frame hit **`6 ns`**, unfiltered **`730 ns`**.
- **Cold raw NVMe SHA-1 library scan (`entire_installed_library`, `sha1` SHA-NI + `FILE_FLAG_SEQUENTIAL_SCAN`):**
  - 179 mods / 2,596 files / `54,036,269,605` bytes (**54.04 GB**) in **`12.94 s`** (**`4.18 GB/s`**, 12 workers / 1 MiB buffer; 8 workers / 2 MiB took `13.18 s` / `4.10 GB/s`). At that rate, v0.1.0's `31.29 GB` takes `~7.49 s` vs `15.72 s` (`1.99 GB/s`).
- **Warm 80-mod check (`subscribed_mod_gate`, 1,155 files, 5 repeats):**
  - `442.9`, `183.9`, `202.5`, `252.7`, `195.7 ms` — median **`202.5 ms`** (down from `247.3 ms`), with overlapped local USN checks taking **`0.78–1.06 ms`** (down from `27.8 ms`, ~26–30× faster) inside the live Steam `query_items` round trip.
- **Pre-warmed 80-mod Join (`prewarmed_mod_gate`, Review → Join, 3 repeats):**
  - `33.3`, `29.1`, `30.8 ms` — median **`30.8 ms`** (reuses fresh <15 s speculative Steam timestamps while still running live `item_state`, `item_install_info`, USN, and manifest checks).
- **Consolidated binary cache sizes (`%LOCALAPPDATA%\dayz-launcher-rs`):**
  - `verified-v2.bin`: `292,547` B (single file replacing 179 `verified-v1/*.json` files totaling `1,537,595` B, -81%).
  - `font-cache-v1.bin`: `1,383,467` B (launcher's own rasterized Arial DirectWrite atlases; zero extracted DayZ artwork written to disk).
  - `official-key-v1.json`: `415` B (cached BI RSA public key with 24h background refresh and 60s rotation fallback).
- **New diagnostics & controls:**
  - **Ctrl+Shift+P** (or **Options → Launcher Options → Show performance HUD**) toggles an optional lightweight overlay showing frame ms / FPS, Working Set RAM, UDP sent/received/in-flight counts, last filter µs, and hash GB/s.
  - **Options → Launcher Options → Server refresh speed** selects `Safe` (160 in-flight / 700 pkt/s), `Fast` (default adaptive, 420 / 2,400), or `Ludicrous` (1,100 / 5,500).

### v0.3.0 Smart Server Intelligence & Zero-Friction Join

Built on top of the `v0.2.0` release with zero new crate dependencies and zero compiler warnings (`dayz-launcher-rs.exe` is `11,778,048` B, +285 KB vs `v0.2.0`; 91 passing unit tests, 0 failed, 17 ignored).

- **Steam Friends-on-server radar (`src/gui/friends.rs`):** Polls `ISteamFriends::GetFriendGamePlayed` every 10 s from local Steam client memory (zero network traffic, never writes friend Steam IDs or persona names to disk). Indexes `(ip_u32, game_port)` with `query_port` fallback, renders inline emerald badges/tooltips on matching server rows, merges live friend servers into the **Friends** tab, and backs the `friend` search token.
- **Instant fuzzy & structured tag search (`src/gui/browser.rs`):** Parses structured tokens once per query outside the row loop (`map:`, `note:`, `ping:<`/`<=`/`>`/`>=`, `players:`, `1pp`/`3pp`, `modded`/`vanilla`, `unlocked`/`locked`, `nonfull`/`nonempty`/`empty`, `be`, `day`/`night`, `friend`, `fav`, `noted`). Free terms use SIMD `memchr::memmem` first, falling back to zero-allocation tight-subsequence and word-initial acronym matching (`wwpve`, `skhl`, `livnia`, `chrns`).
- **Personal server notes & passive population history (`src/gui/intel.rs`):** Loaded off the UI thread during bootstrap. Notes save atomically to `%LOCALAPPDATA%\dayz-launcher-rs\server-intel-v1.json` (512-char cap, control-char stripped, searchable in main search and `note:`). Population samples persist in CRC32-checked `%LOCALAPPDATA%\dayz-launcher-rs\pop-history-v1.bin` (`DZPOP001` v1, 15-min dedupe, 48 samples/server, 2,500-server cap prioritizing favorites and noted servers). Rendered as a sparkline with hover tooltip and note editor inside the expanded server card (`src/gui/servers_page.rs`).
- **Post-crash / kick RPT & BattlEye diagnostic analyzer (`src/diagnostics.rs`):** Reads up to 128 KiB tails of the newest `DayZ_x64_*.RPT`, `crash_*.log`, and matching `script_<stamp>.log` under `%LOCALAPPDATA%\DayZ`, plus in-session `BeEvent` messages. Runs automatically on abnormal exit / BE error or on demand (**BattlEye → Analyze Last Crash / Kick** and **Launcher log**). Redacts `C:\Users\<name>\` to `%USERPROFILE%`, detects BE file blocks, service/init errors, PBO/signature/missing-addon kicks, script crashes, GPU/memory crashes, and Windows exit codes, and attributes Workshop culprit mods for one-click **Verify & Repair Mod**.
- **Opt-in `dayz://` protocol handler (`src/protocol.rs`, `src/params.rs`):** Strictly validates `dayz://connect/<ipv4>[:<port>][/<query_port>]` (rejects control chars, whitespace, `?`, `#`, `@`, `\`, extra segments, unspecified/multicast/broadcast IPs, and port `0`). Strips all `dayz://` args in `CommandParameters::parse` so they never reach `DayZ_x64.exe`, and routes valid links into the One-Click Join Review modal. Registration under `HKCU\Software\Classes\dayz` (zero UAC) is strictly opt-in under **Options → Launcher Options → Desktop Integration**.
- **Opt-in single-server slot watcher (`src/gui/watcher.rs`, `src/gui/desktop.rs`, `src/gui/a2s_engine.rs`):** Polls only the selected server every 3 s via `a2s_engine::enqueue_details` (also fixes `silent_finish` generation cleanup in `GenState::maybe_finish`). Alerts on `players < max_players` using Win32 `MessageBeep` + `FlashWindowEx` and footer **Join** / **Dismiss** actions; **Auto-Join when open** defaults to off.

#### Local browser benchmark (`v0.3.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 280 | `542 µs` | `7.68 µs` (85 hits) | `2.08 µs` (20 hits) | `7 ns` | `110 ns` |
| Community | 9,698 | `10.45 ms` | `262.1 µs` (3,310 hits) | `158.6 µs` (2,254 hits) | `7 ns` | `716 ns` |

`installed_theme` passed in `0.02 s`.

### v0.4.0 Power-User Mod & Disk Manager

Built on top of `v0.3.0` with zero new crate dependencies and zero compiler warnings (`dayz-launcher-rs.exe` is `12,075,008` B, +297 KB vs `v0.3.0`; **99 passed, 0 failed, 18 ignored**).

- **Shareable compact modpack codes (`src/packcode.rs`, `src/presets.rs`):** `DZPACK1:<base64url>` payload with version byte, optional sanitized name (≤ 64 UTF-8 bytes), LEB128 count, zig-zag signed delta varints preserving exact load order, and trailing CRC32 (`< 600` chars for 70 mods). Tolerates whitespace/line wraps, rejects corruption/version mismatch/empty lists, and is auto-detected by `presets::parse_workshop_list` inside `.txt` files.
- **Live Workshop download speed & ETA (`src/gui/downloads.rs`, `src/gui/steam.rs`):** Polls `ISteamUGC::item_state` and `item_download_info` (250 ms active / 2 s idle) with EMA-smoothed speed (`0.35 / 0.65`) and ETA. Feeds the footer summary, top **Mods** banner, per-mod inline progress bars, and amber **Update** buttons.
- **Mod dependency & PBO conflict detector (`src/mod_graph.rs`):** Off-UI parallel scanner reading PBO `sreV` prefixes, `$pboprefix$`, rapified `\x00raP` `config.bin`, and `config.cpp` (`CfgPatches` + `requiredAddons`) with per-mod `addons` mtime caching. Ignores vanilla `DZ_*`/`dayz_*` and core addons, flags missing dependencies (with 1-click **Enable Provider**), load-order inversions (with 1-click **Fix Order** / **Fix All Order Issues**), and PBO prefix / `CfgPatches` collisions. Verified read-only against 40 real installed Workshop mods (121 PBOs): **`98.4 ms`** parallel scan, **`140.7 µs`** graph analysis.
- **Opt-in Workshop Disk Cleaner (`src/cleaner.rs`):** On-demand parallel scan of `workshop/content/221100` (skipping NTFS junctions/reparse points), cross-referencing enabled mods, `.preset2` + `dayz.defaultpreset2`, and `%LOCALAPPDATA%\dayz-launcher-rs\server-mods-v1`. Classifies **Leftover**, **Unused**, and **In use** items. Two-step confirmation required before unsubscribing or deleting unsubscribed leftover folders; deletion enforces canonical parent under `workshop/content/221100`, refuses subscribed IDs, and removes dangling `!dzbl/@*_<id>` junctions without following them.

#### Local browser benchmark (`v0.4.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 280 | `518.6 µs` | `7.44 µs` (85 hits) | `2.25 µs` (20 hits) | `7 ns` | `116 ns` |
| Community | 9,698 | `10.00 ms` | `268.9 µs` (3,310 hits) | `157.5 µs` (2,254 hits) | `6 ns` | `728 ns` |

`installed_theme` passed in `0.02 s`.

### v0.5.0 System Tweaker & Server Owner Ecosystem

Built on top of `v0.4.0` with zero new crate dependencies and zero compiler warnings (`dayz-launcher-rs.exe` is `12,212,736` B, +138 KB vs `v0.4.0`; **105 passed, 0 failed, 18 ignored**).

- **Per-server mod-update diffs (`src/gui/review.rs`, `src/gui/review/sources.rs`, `src/gui/servers_page.rs`):** Pure `compute_mod_diff()` compares current advertised/verified server mod lists against `previous_snapshot()` (last confirmed join or verified snapshot), computing `added`, `removed`, `updated` (local Steam `NEEDS_UPDATE` / `install_info.timestamp > prev_at`), and `reordered`. Surfaced on the Join Review header, `[NEW]`/`[UPDATED]` mod pills, and muted removed-IDs footer.
- **Launch & CPU performance profiles + Quick Tweaks (`src/profiles.rs`, `src/gui/pages.rs`):** Atomic JSON store (`%LOCALAPPDATA%\dayz-launcher-rs\launch-profiles-v1.json`) loaded off the UI thread during bootstrap, stripping control chars, indices `3`/`12`, and `-password=` from `raw_args`. Appends `FIELDS[15..20]` (`cpuCount`, `noSplash`, `skipIntro`, `noborder`, `malloc`) without shifting `0..15` for `session.json` compatibility. Adds width-gated Parameters toolbar profile switcher (`(Default)`, `Save`, `New`, `Del`, optional linked preset) and `Tweaks` popup (`High FPS` via `recommended_cpu_count()`, `Fast Borderless`, `Creator / Modding`, `Clear Performance Tweaks`).
- **Rich verified server cards (`src/gui/review/sources.rs`, `src/gui/browser.rs`, `src/gui/servers_page.rs`, `Publish-DayZMods.ps1`, `SERVER-MANIFEST.md`):** Optional `"card"` object inside user-pinned HTTPS manifests (`schema: 1`, backward-compatible when omitted) with strict text sanitization and URL validation (`discord` limited to `https://discord.gg/`, `https://discord.com/invite/`, `https://discordapp.com/invite/`; `website` public `https://`; ≤ 8 rules). Never trusts unpinned A2S strings; cached per configured source URL + expiry with `browser.card_cache` invalidation on fresh requirements; renders expanded-row `"Owner Info ↗"` pill and Join Review `"VERIFIED OWNER CARD"` panel.

#### Local browser benchmark (`v0.5.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `528.2 µs` | `7.7 µs` (86 hits) | `2.071 µs` (15 hits) | `7 ns` | `99 ns` |
| Community | 9,466 | `10.648 ms` | `270.5 µs` (3,265 hits) | `158.1 µs` (2,257 hits) | `6 ns` | `737 ns` |

`installed_theme` passed in `0.02 s`; `Publish-DayZMods.ps1` passed minimal mode, full `card` mode, and invalid Discord URL rejection checks.

### v0.6.0 Core Hardening & Foundation

Built on top of `v0.5.0` with zero new crate dependencies and zero `cargo clippy --all-targets -- -D warnings` lints (`dayz-launcher-rs.exe` is `12,275,200` B, +62 KB vs `v0.5.0`; **112 passed, 0 failed, 18 ignored**).

- **Multi-library Steam DayZ discovery (`src/locator.rs`):** Checks `DAYZ_GAME_DIR` (if set and containing `DayZ_x64.exe`), Bohemia registry keys (`HKLM` and `WOW6432Node`), Steam registry roots (`HKLM`, `WOW6432Node`, `HKCU`), modern and legacy `steamapps\libraryfolders.vdf` entries, and standard Steam paths across `C:`–`G:`.
- **Single-instance guard & live `dayz://` IPC (`src/instance.rs`, `src/main.rs`, `src/gui/desktop.rs`, `src/gui.rs`):** Acquires `Local\DayZRustLauncher_SingleInstance_v1` and listens on session-scoped `\\.\pipe\DayZRustLauncher_IPC_v1_s{session_id}` (disabled during headless `-nolauncher` and debug `DAYZ_UI_CAPTURE` sweeps). Secondary launches and `dayz://connect/...` links validate payloads strictly via `protocol::parse_connect_uri`, restore/focus the running window, and route links into Join Review.
- **Opt-in update checker & support tools (`src/updates.rs`, `src/gui/pages.rs`):** Adds **Options → Updates & Support** with manual **Check for updates** (`api.github.com` only on click, 8 s timeout, 64 KiB body cap, strict release URL allowlist, never auto-downloads), **Open data folder**, and **Copy diagnostics** (redacted summary excluding Steam IDs and local paths).
- **Hygiene, CI & templates:** Switched `Views::save()` to atomic `session::store()`, removed non-test `.unwrap()` calls in shell/font/texture/preferences paths, resolved all 24 clippy lints, and added `.github/workflows/ci.yml`, `.github/ISSUE_TEMPLATE/`, and `CHANGELOG.md`.

#### Local browser benchmark (`v0.6.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `4.628 ms` | `7.704 µs` (86 hits) | `1.965 µs` (15 hits) | `6 ns` | `101 ns` |
| Community | 9,466 | `14.975 ms` | `259.9 µs` (3,265 hits) | `165.3 µs` (2,257 hits) | `6 ns` | `727 ns` |

`installed_theme` passed in `0.04 s`; `Publish-DayZMods.ps1` passed minimal, card, and invalid Discord URL rejection checks.

### v0.7.0 Pre-Join Intelligence & Network Telemetry

Built on top of `v0.6.0` with zero new crate dependencies and zero `cargo clippy --all-targets -- -D warnings` lints (`dayz-launcher-rs.exe` is `12,339,200` B, +64 KB vs `v0.6.0`; **117 passed, 0 failed, 18 ignored**).

- **Pre-join download size & free-space guard (`src/gui/telemetry.rs`, `src/gui.rs`, `src/gui/review.rs`, `src/gui/servers_page.rs`):** When Join Review finishes with missing Workshop IDs, spawns `missing-sizes` to batch `ISteamUGC::query_items` (`set_allow_cached_response(300)`, chunks of 50, 6 s deadline) for `file_size` and reads exact `free_bytes_available_to_caller` via Win32 `GetDiskFreeSpaceExW` on the Workshop drive. Displays a `Ok` / `Low` (`< total + 1 GiB`) / `Insufficient` (`< total`) banner above the mod list and inline per-mod sizes (`Not installed (...)`) without blocking review.
- **On-demand 5-packet A2S stability probe (`src/gui/telemetry.rs`, `src/gui.rs`, `src/gui/servers_page.rs`):** Sends 5 spaced `A2S_INFO` packets (160 ms interval, 1,100 ms timeout, handling `0x41` challenge replies), computes min/avg/max RTT, mean consecutive absolute jitter, and loss %, grades `Stable` / `Moderate` / `Unstable` / `Unreachable`, and renders 5 mini latency bars inside the expanded server card.
- **Sunrise / sunset countdown (`src/gui/telemetry.rs`, `src/gui/servers_page.rs`):** Parses `HH:MM`, `etm` (day accel), and `entm` (night accel multiplier) tags using the same `06:00–19:00` daylight boundary as `browser.rs`, showing estimated real-world minutes to Sunrise/Sunset on the sun/moon hover tooltip and `"In-Game Time:"` detail line.

#### Local browser benchmark (`v0.7.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `816.5 µs` | `7.63 µs` (86 hits) | `1.964 µs` (15 hits) | `6 ns` | `97 ns` |
| Community | 9,466 | `11.180 ms` | `263.6 µs` (3,265 hits) | `157.7 µs` (2,257 hits) | `6 ns` | `734 ns` |

`installed_theme` passed in `0.03 s`.

### v0.8.0 Server Organization, Comparison & Playtime / Mod Updates

Built on top of `v0.7.0` with zero new crate dependencies and zero `cargo clippy --all-targets -- -D warnings` lints (`dayz-launcher-rs.exe` is `12,472,832` B, +134 KB vs `v0.7.0`; **121 passed, 0 failed, 18 ignored**).

- **Collections, wipe countdowns & local playtime (`src/gui/intel.rs`, `src/gui/browser.rs`, `src/gui.rs`, `src/gui/servers_page.rs`):** Backward-compatible `#[serde(default)]` fields on `server-intel-v1.json` store per-server `collections`, `wipes`, and `stats` (`total_secs`, `sessions`, `last_played_unix`, `crashes`), preserved during population pruning. Adds `active_collection` to `CacheKey`, `group:` / `col:` / `played` search tokens, Favorites bottom-strip collection pills, and automatic session timing from `GameSeen` to `Exited`.
- **Side-by-side server compare (`src/gui/compare.rs`, `src/gui/review.rs`, `src/gui/servers_page.rs`):** Exposes `previous_snapshot` via `pub(in crate::gui)` and compares pinned pairs across metadata plus shared, unique, and missing Workshop IDs.
- **1-click Rejoin on crash (`src/gui/pages.rs`):** Adds **Rejoin Server** to the diagnostic modal when `last_launched_server` is set and DayZ is idle.
- **Workshop Updates feed & Update All (`src/gui/downloads.rs`, `src/gui/mods_page.rs`, `src/gui.rs`):** Adds `outdated_ids()`, `format_relative_age()`, local `item_install_info` timestamp refresh, toolbar **Updates** button (amber dot + count when updates exist), **More → Recent Workshop Updates...**, and modal with **Update All (N)**.

#### Local browser benchmark (`v0.8.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `549.9 µs` | `7.828 µs` (86 hits) | `2.173 µs` (16 hits) | `7 ns` | `111 ns` |
| Community | 9,513 | `11.551 ms` | `299.7 µs` (3,338 hits) | `165.5 µs` (2,273 hits) | `7 ns` | `811 ns` |

`installed_theme` passed in `0.02 s`.

### v0.9.0 DayZ Config & Keybind Manager, Visual Tweaker & Power-User UI

Built on top of `v0.8.0` with zero new crate dependencies and zero `cargo clippy --all-targets -- -D warnings` lints (**127 passed, 0 failed, 18 ignored**).

- **Config & keybind snapshot manager (`src/dayz_config.rs`):** Resolves `Documents\DayZ` via `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders` (`Personal`, expanding `%USERPROFILE%`), falling back to `Shell Folders` and `%USERPROFILE%\Documents\DayZ`. Filters strictly to top-level `DayZ.cfg`, non-`chars` `*.DayZProfile`, `*.core.xml`, `*.dayz_preset_*.xml`, and `*.preset_*.xml`. Stores snapshots atomically under `%LOCALAPPDATA%\dayz-launcher-rs\config-snapshots-v1\<id>\` with `meta.json`, maintaining `auto-backup-original` and `auto-backup-latest`. `restore_snapshot()` loads payloads into memory before running `ensure_safety_backup()` so restoring `auto-backup-latest` never clobbers itself.
- **Lossless visual FPS tweaker (`src/dayz_config.rs`, `src/gui/pages.rs`):** Updates `viewDistance`, `preferredObjectViewDistance`, `sceneComplexity`, `shadowZDistance`, `fov` (radians on disk, live 16:9 horizontal readout in UI), `headBob`, `mouseSmoothing` in `*_settings.DayZProfile` and `VSync`, `PostFX`, `FXAA` in `DayZ.cfg` while preserving CRLF/LF line endings, comments, and every untouched key verbatim. Disables Apply/Restore while DayZ is running.
- **Official `.html` preset import & drag-and-drop (`src/presets.rs`, `src/gui/mods_page.rs`, `src/gui/review.rs`, `src/gui.rs`):** `parse_html_preset()` strips BOM and extracts unique Steam Workshop IDs in exact document order from `<tr data-type="ModContainer">` rows (falling back to any `steamcommunity.com/sharedfiles/filedetails/?id=` link when no container rows exist). `import_ids()` handles `.html`/`.htm` (plus HTML sniffing on unknown extensions). Window-level egui `hovered_files`/`dropped_files` routes dropped lists straight into Server Join Review when open, otherwise into **Mods**.
- **Compact Pro server table & accent themes (`src/gui.rs`, `src/gui/pages.rs`, `src/gui/servers_page.rs`):** Adds `compact_servers: bool` (30px row density vs default 42px) and `accent_theme: AccentTheme` (`DayzRed` default matching literal `RED`/`RED_HOVER`, `TacticalOlive`, `FrostlineCyan`, `AmberNight`) to `Preferences` in `ui.json` via `#[serde(default)]`. Uses an atomic `ACTIVE_ACCENT` slot and keeps semantic error/danger/ping/leftover warnings on literal `RED`/`RED_HOVER`.

#### Local browser benchmark (`v0.9.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `4.345 ms` | `7.72 µs` (86 hits) | `2.138 µs` (16 hits) | `7 ns` | `105 ns` |
| Community | 9,513 | `16.107 ms` | `266.7 µs` (3,338 hits) | `158.3 µs` (2,273 hits) | `7 ns` | `797 ns` |

`installed_theme` passed in `0.04 s`.

### v1.0.0 Local Test Server, Offline Practice Mode & Final 1.0 Verification

Built on top of `v0.9.0` with zero new crate dependencies and zero `cargo clippy --all-targets -- -D warnings` lints (**133 passed, 0 failed, 18 ignored**).

- **Multi-library `DayZServer_x64.exe` discovery (`src/locator.rs`):** Adds `locate_server_dir(game_dir)` checking `DAYZ_SERVER_DIR`, sibling `DayZServer` directory, all `libraryfolders.vdf` Steam libraries, and standard `C:`–`G:` Steam paths.
- **Isolated local server sandbox (`src/local_server.rs`, `src/gui.rs`, `src/gui/pages.rs`, `src/gui/servers_page.rs`):** Persists `local-server.json` and writes `serverDZ.cfg`, `server-mods.par`, and `-profiles=` logs strictly under `%LOCALAPPDATA%\dayz-launcher-rs\local-server-v1\`. Discovers official and custom `mpmissions` folders, sanitizes `hostname`/`mission`, runs a background `local-server-supervisor` thread polling loopback `A2S_INFO` (with `0x41` challenge handling) every 1 s, and uses `next_launch_be_override` so local `BattlEye = 0` practice never mutates the public server `use_be` setting. `on_exit` signals and joins the supervisor thread so closing the launcher never leaves an orphaned `DayZServer_x64.exe`.
- **Server crash/RPT diagnostics (`src/diagnostics.rs`):** Factors out `analyze_in_dir()` to inspect whichever of `DayZ_x64_*.RPT` or `DayZServer_x64_*.RPT` is newer and exposes `analyze_server_logs()` for automatic unexpected-exit analysis and the modal's **Analyze Logs** button.

#### Local browser benchmark (`v1.0.0`, release, `benchmark_local_browser`)

| Catalog | Rows | Cold load+index | Filter+sort | Smart+tag (`map:ch ping:<120 nonfull be`) | Cached hit | Unfiltered |
|---|---:|---:|---:|---:|---:|---:|
| Official | 290 | `623.8 µs` | `8.192 µs` (86 hits) | `3.234 µs` (16 hits) | `14 ns` | `119 ns` |
| Community | 9,513 | `11.051 ms` | `287.1 µs` (3,338 hits) | `189.7 µs` (2,273 hits) | `11 ns` | `1.092 µs` |

`installed_theme` passed in `0.02 s`.

### v1.0.1 Workshop Installed-Status Sync & Large Download Reliability

- **Authoritative Workshop sync (`src/gui/mods_page.rs`, `src/gui.rs`, `src/gui/review.rs`, `src/gui/servers_page.rs`):** Adds `merge_steam_workshop()` called on Steam connect (post-bootstrap), at the end of `BootstrapReady`, and before `missing_ids` estimation in `GuiEvent::Requirements`. Expands `apply_downloads()` to insert newly installed Workshop entries (`enabled = false`, `meta.cpp` name, signature check) without mutating the active preset. `LauncherApp::missing()` now checks both `mod_list` and live `ISteamUGC::item_state()`, and Join Review distinguishes `Downloading…`, `Not installed`, `Update available`, and `Installed`.
- **Resilient multi-GB Workshop preflight (`src/preflight.rs`, `src/integrity.rs`):** Adds progressive retries (`3s` / `6s` / `12s`) for transient Steam `DownloadItemResult` failures while aborting immediately on permanent errors, a 20 s `wait_for_install_settle()` loop for multi-GB ACF commits, a 4-item concurrent queue cap, missed-callback recovery in the 2 s poll tick, active-validation-aware stall limits (`900s` active / `300s` idle with a single 60 s kick if idle), a 5 s final stamp-settle wait, and longer `integrity.rs` retries (`10s` for `appworkshop_221100.acf`, `5s` for `depotcache` manifests).

### Workshop and large lists

- **80 already installed Workshop mods.** An earlier Rust build took 28.76 s. After the changes, the first full check read 31,292,673,840 bytes in 15.72 s. Five repeat checks took 307.5, 231.2, 247.3, 265.2 and 204.5 ms. The median was 247.3 ms. Those repeats checked live Steam versions, verified installed files and prepared the mod order. No downloads were needed.
- **79 installed mods on a server reporting overflow.** In the live connection test an instrumented release build invoked Join and the review action in code. The server reported 79 entries. The launcher's check took 294 ms from preparation to verified launch arguments. The game log matched all 79 IDs in order, and the client received gameplay settings from the server. This checks a real connection with an overflow warning. It cannot prove recovery of mods that the server left out entirely.
- **Repeat file checks only.** Five fresh read-only checks of that 79-mod setup took 33.7, 25.2, 28.0, 27.8 and 26.0 ms. Each reused 1,144 unchanged file results and checked one empty file. Those times exclude Steam and server lookups.
- **Large text list.** The release test `huge_text_import_is_ordered_and_rejects_partial_input` read 50,000 unique example Workshop numbers from text in memory in 3.44 ms. It checked order and duplicate handling. It did not download, load or start DayZ with 50,000 mods.

## Using the launcher

- **Play** uses the loaded mod order. Open the arrow beside Play for **Play without mods**. The BattlEye page controls anti-cheat for client launches. The launcher waits for the BattlEye process to finish before enabling Play again.
- **Servers** loads names from Steam. Official results also require server signature verification. Opening Servers starts both public lists together. The launcher asks Steam for the current directory, updates named rows from individual live Steam replies and retries unresponsive entries once. The two tabs share a bounded pool of requests. Both tabs show the last named results during refresh when available. Closing during refresh preserves the previous snapshot while any of its rows are still waiting for a live update. Refresh runs again on demand or when returning to results older than two minutes. Addresses are searchable and appear in server details. If a server name is clipped, hover over the row. Click **Join** or double-click a server for automatic setup. Use **More details** on an expanded row to inspect the setup without launching.
- **Workshop** checks live Steam versions in batches on each launch. Missing, updating or unconfirmed items go through Steam's download queue. The launcher waits for each requested download, checks the installed manifests and verifies install state again before starting DayZ. Use **Cancel** to stop the launch. Steam may finish requests already sent. Repair requests another download. Steam manages subscriptions and storage.
- **Mods** supports local folders, watched directories, load order via the left drag grip, and preset import and export. F5 rescans the mod folders. Saved and renamed presets use the existing DayZ Launcher preset directory. Explicitly deleting a preset removes that shared file.
- **Parameters** accepts Windows quoting. Passwords and the free-form command line are excluded from the saved launcher session. Command-line arguments can still be visible to the game and Windows.
- **Ctrl+Shift+L** opens the launcher log. F12 also opens it and may trigger Steam's screenshot shortcut. Start with **-safemode** to ignore saved selections and preferences for one run.

Launcher preferences, session, news and named server caches live under **%LOCALAPPDATA%\dayz-launcher-rs**. Server snapshots expire after seven days. Cached occupancy and ping describe the earlier refresh. The Rust launcher reads vanilla launcher caches when available.

## One-click join

**Join**, double-click and **Direct Connect** use the same checks. Enter an IPv4 address and game port for Direct Connect. For a server with an unpublished or unusual query port, enter both ports in the address box, for example `192.0.2.1:2302/27016`. The launcher looks up known ports first and falls back to the game port plus one.

The launcher asks the live server for its identity and requirements, checks the game build, BattlEye setting and required map DLC, then prepares the server's mod order for that launch. It keeps your selected preset unchanged. Close the requirements window or press Escape to cancel the lookup. Use **Cancel** during verification.

New Steam subscriptions require confirmation by default. To authorize them across servers, enable **Options → One-click join → Automatically subscribe to missing Steam Workshop mods**. This can start large downloads. Safe mode disables that permission. A locked server still needs its password. An incomplete reply, unavailable item or version mismatch stops automatic launch. Overflow or inferred orders need review unless they exactly match a recent join you confirmed for this server. An unexpectedly cut reply with a complete readable mod section can be reviewed manually.

After a Workshop file fails verification, the launcher asks Steam to refresh the affected items once, then rechecks the setup. If verification still fails, it stops without starting DayZ. Local mod files are never replaced.

## Large mod lists

On **Mods → Preset → Import**, select a DayZ preset or a UTF-8 text file. Use Workshop numbers, steam-prefixed IDs or Steam shared-file links separated by spaces, line breaks, commas or semicolons. For example, the following lines select two Workshop items in order.

```text
1559212036
steam:1565871491
```

Duplicates keep their first position. Missing items stay in the selected list. Server setup follows the subscription preference above.

### Server requirements

Setup requests Workshop IDs directly from the DayZ server. A cut in the signatures or description does not discard complete mod records. If the server sets its overflow flag, the launcher still warns that it may have omitted requirements before declaring the count.

When a record has a name but no ID, setup checks numeric folders such as `@1646187754` against current DayZ Workshop metadata. For a named gap without a saved match, the launcher looks for two listed mods with the same publisher and a shared name prefix of at least six letters or digits. It checks that publisher’s DayZ catalog for one exact title and checks the ID again through Steam. This lookup stays within Steam and does not use DZSA. Local and peer suggestions for named gaps also need a matching Steam title. The launcher shows recovered IDs for review before subscriptions or setup. Unresolved records block automatic setup. If Steam cannot verify even a server-supplied ID, the recovered list stays visible and the launcher identifies the first unavailable item. Setup checks all selected Workshop IDs before starting any new subscriptions.

After Steam and local file verification pass for a reviewed setup, the launcher records the server's ordered Workshop IDs in **%LOCALAPPDATA%\dayz-launcher-rs\server-mods-v1**. For a cut inside the mod list it can restore a missing suffix from the last seven days. The server address, both ports, name, map, version, declared count and every received ID in order must match. A replay never renews the saved timestamp. Setup checks the restored mods through Steam again. History records local verification. It cannot establish that a player logged in. A matching prefix cannot prove the unseen suffix is unchanged.

On a timeout, a previous list is visible for reference only. **Retry server** repeats the query. **Import complete mod list** accepts a trusted owner's Workshop ID list or preset. Direct Connect also checks the selected server before launching.

### Local recovery

No game server changes are required. The launcher checks a matching player-confirmed join, verified setup history, recent paired DayZ client logs and server-specific presets before asking peers. A suggestion must preserve the position of every known ID, including those after a missing ID. An incomplete reply also needs the declared total. When the server reports overflow after sending all listed records, confirmed joins, gameplay logs and peer reports may suggest additional IDs. Review the suggested order before confirming setup. Workshop verification still runs for every item.

After playing, expand that server and open **More details → Discovery** and choose **I joined · Save locally** if you reached gameplay. This records the last matching reviewed Workshop setup for seven days from launch. Starting the game alone does not count. A changed order or additional local mods cannot create this record.

The reader checks up to 32 recent client RPT files with matching gameplay synchronization logs under **%LOCALAPPDATA%\DayZ**. Only supported numeric Workshop folder formats are accepted. Many sessions lack these signals. It also checks recent **.preset2** files in the vanilla preset directory named exactly after the server or its IP and game port, for example **192.0.2.1_2302.preset2**. Presets alone cannot extend the declared count. Stale, ambiguous or incompatible evidence is skipped. The launcher keeps raw logs and presets on this PC.

### Optional peer discovery

Open **Servers → Join → Discovery**. No launcher website, account, hosted database or game server changes are required. A previous discovery URL never opts you in. The chosen mode applies across public servers and is saved on this computer. Safe mode and screenshot captures do not start the peer network.

- **Off** is the default. Direct server queries and local recovery still work. Switching to Off stops peer lookups, announcements and sharing.
- **Local network** asks nearby launchers over IPv4 multicast. It needs no Internet directory. The multicast group is 239.255.78.91 on UDP 39687 with a one-hop limit.
- **Internet + local network** also starts a Mainline BitTorrent DHT node using public bootstrap peers. The DHT exchanges peer addresses for a server fingerprint. The launcher fetches signed lists directly over TCP 39687. It does not fetch torrents or put mod lists into the DHT. DHT participation uses a separate UDP socket and can respond to routing requests.

Only incomplete or overflow replies with usable live IDs can use peer suggestions. The launcher skips password-protected servers, non-public game addresses and servers lacking identity data. Owner lists remain optional. If the server is unreachable, or nobody has a matching list, existing retry and import options remain available.

#### Share one successful setup

1. Reach gameplay with that server's reviewed Workshop list and exit DayZ.
2. Reopen **Join → Discovery**. Select the desired peer mode if necessary. This refreshes server requirements.
3. Use **I joined · Share with peers** to share the last matching setup. **I joined · Save locally** keeps it private. Enabling a mode alone never shares a list.
4. Leave the launcher open to answer requests. Changing mode, turning discovery off, closing the launcher or reaching 24 hours from launch ends sharing. Restarting preserves the selected mode and requires a new sharing decision. Previously distributed reports and DHT address announcements can outlast the session.

The network can see your IP address and a fingerprint derived from the server endpoint, name, map and version. It may be possible to identify a public server from its fingerprint. A shared report contains this fingerprint, launch time, ordered IDs and a server-specific signing identity. Peer transfers are signed and readable in transit. They exclude account IDs, player names, passwords, local paths and raw logs. No firewall rules or port forwarding settings are changed. A firewall, blocked multicast, NAT or a lack of reachable publishers can prevent recovery. There is no relay.

#### What the launcher accepts

Two distinct signing keys must agree on the whole order. A valid conflicting report in the lookup prevents a suggestion. An agreed pair is cached separately for each network mode under **%LOCALAPPDATA%\dayz-launcher-rs\peer-cache-v1**. Both signatures and the original 24-hour lifetime are checked again on reuse. Keep **peer-secret-v1.json** private. Peer frames are capped at 2 MiB each and up to eight peer addresses are contacted per lookup.

Signatures identify keys. A person can create multiple keys. A match is a suggestion that must agree with the server's received IDs and applicable count. Check the proposed mods before confirmation. Steam subscription, download and file checks still apply.

### Optional owner-hosted lists

In server setup, click **Manifest URL**, enter the trusted owner's direct HTTPS JSON link, and select **Save and check**. The URL is saved locally for that server. A configured manifest is requested alongside the live query each time setup opens. Select **Manifest URL → Remove** to return to direct checks and history. A saved manifest takes priority over recovery. Peer discovery has a separate, optional setting.

The file must match the server and the order of the observed IDs. An expired, unreachable or conflicting configured manifest blocks automatic setup. A fully received ordinary list must agree exactly. An overflow response can be extended. Use a trusted link because the host controls the additional IDs. The launcher rejects credentials, query strings, fragments and redirects, and limits downloads to 16 MiB. Server owners can generate the file with [Publish-DayZMods.ps1](../Publish-DayZMods.ps1). See the [manifest guide](../SERVER-MANIFEST.md) for the format and validation rules.

## File verification and repair

Play, server joins and headless launches all wait for mod checks. Workshop verification uses on-disk Steam metadata, file sizes and content hashes. Missing metadata, unexpected addon PBOs, outdated files or download errors block launch. Check Steam downloads and the launcher log before retrying. Local mods need readable addon PBOs with valid embedded checksums. These checks do not establish publisher identity or guarantee a server accepts the signing key.

The first check reads all Workshop files. For repeat launches the launcher opens each file again and checks its size, installed manifest, expected digest, Windows volume and file identity, file change record (USN) and timestamps. Only an unchanged match can reuse a previous successful hash from `%LOCALAPPDATA%\dayz-launcher-rs\verified-v1`. New or changed files, missing records and unsupported filesystems trigger full content checks. Incremental checks cannot detect silent storage damage that leaves the recorded revision unchanged. Set `DAYZ_LAUNCHER_FULL_VERIFY=1` before starting the launcher to ask Steam to process every item and re-read all bytes. Local PBO checks always read the contents.

There is no fixed mod count in the launcher. Long mod arguments go into a plain text parameter file under **%LOCALAPPDATA%\dayz-launcher-rs\launch**. The generated file contains only the mod list. Other options still need to fit the Windows command line. External plain text parameter files support one option per line, without nested parameter files or preprocessor directives. Play without mods skips external parameter files. DayZ and individual servers can have their own limits.

## Fast modded server handshake (`v1.0.1`)

When **Options → One-click join → Fast server handshake** is enabled (default on, skipped in `-safemode`), the launcher removes controllable stalls between clicking **Join** and DayZ reaching `netcrypt::connected::client`:

- **Full-stack surgical OS page-cache pre-warmer & range cache (`src/warmup.rs`):** Profiles of heavily modded DayZ clients show that out of tens of gigabytes of PBOs, DayZ only reads headers, `config.bin`/`config.cpp`/`texHeaders.bin`, `.c`/`.h`/`.hpp` scripts, animation graphs/sets (`.asi`/`.agr`/`.asy`), `.bisign` signatures, and trailing SHA-1 footers during boot-to-handshake (skipping textures, models, and lazily-streamed `.anm` clips). Right after startup completes, `WarmupController::prewarm_base_game_async()` warms `DayZ_BE.exe`, `DayZ_x64.exe`, top-level DLLs, `dta\`, `addons\`, and DLC `addons\` in the idle background; on Join Review, `prewarm_workshop_async()` offloads `item_install_info` lookup off the UI thread and warms required mod boot sets in exact server load order without cancelling already-in-flight work. Parsed PBO byte-range plans are persisted in CRC32-protected `pbo-ranges-v1.bin` (invalidated on `(mtime_ns, len)` change) so repeat launches skip header parsing completely. Uses read-only default cached I/O (`share_mode(7)`, no `FILE_FLAG_SEQUENTIAL_SCAN`), RAM budget `min(512 MiB, avail_phys / 10)` (skipped below 1 GiB free RAM), 120 s cooldown, and instant cancellation on exit or server switch. Game and Workshop files are never modified.
- **Pipelined Join Review A2S queries (`src/gui/a2s_engine.rs`, `src/gui/review/join.rs`):** `a2s_engine::query_direct()` uses a single non-blocking UDP socket to send `A2S_INFO` and `A2S_RULES` simultaneously at `t = 0`, handling shared or distinct challenges, out-of-order multi-packet split reassembly, and 400 ms packet-loss retransmission (falling back to `ssq` only for unsupported bzip2 splits).
- **Parallel manifest verification & in-memory USN cache (`src/integrity.rs`, `src/integrity/revisions.rs`):** Manifest decoding and `addons/` scans run on the worker pool alongside SHA-NI file hashing. `verified-v2.bin` stays cached in memory as `Arc<Records>` (keyed by `(mtime, len)`), pre-warmed after bootstrap, and flushed asynchronously off the launch critical path. `appworkshop_221100.acf` `(mtime, len)` stamps avoid redundant end-of-verify re-parses when unchanged.
- **Overlapped Steam version queries & launch polish (`src/preflight.rs`, `src/params.rs`, `src/gui.rs`, `src/executor.rs`, `src/gui/review/sources/local.rs`):** `preflight::prepare()` fires `live_versions()` on a scoped thread before running local `item_install_info` + USN checks (60 s speculative TTL). On server joins, `params::apply_fast_join_flags()` appends `-noSplash`, `-skipIntro`, `-noPause`, `-world=empty`, and `-cpuCount=<recommended>` only where the user has not already supplied that key. `launch_worker` spawns before `save_session()`, `poll_preflight` skips the duplicate Win32 process snapshot when preflight finished in `< 250 ms`, `wait_for_game_process` polls at 50 ms / 100 ms instead of sleeping 500 ms upfront, and local RPT recovery reads 32 KiB / 16 lines.

The launcher cannot modify closed-source DayZ engine steps (e.g., Enfusion script compilation) or server-side login countdown timers/queues.

## Build from source

Install [Rust](https://rustup.rs/) with the stable `x86_64-pc-windows-msvc` toolchain, Visual Studio Build Tools with **Desktop development with C++**, and a Windows SDK including the resource compiler. You can compile and run the default tests without a game installation. Running the launcher requires DayZ.

```powershell
git clone https://github.com/Smith2912/dayz-rust-launcher.git
cd dayz-rust-launcher
```

From the project root run

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Release
cargo test --locked --bin dayz-launcher-rs
```

The build script places the matching Steamworks runtime beside the executable in **target\release**. Omit **-Release** for debug. The opt-in integration tests use the network. Run them individually. The live_public_refresh test starts both public lists without reading or writing the local cache. It counts unique named replies, including only signature-verified Official results. The live_steam_lists test also covers the other Steam lists.

```powershell
cargo test --locked --bin dayz-launcher-rs live_news -- --ignored --nocapture
cargo test --release --locked --bin dayz-launcher-rs live_public_refresh -- --ignored --nocapture
cargo test --locked --bin dayz-launcher-rs live_steam_lists -- --ignored --nocapture
```

To check the whole installed library, run `cargo test --release --locked --bin dayz-launcher-rs entire_installed_library -- --ignored --nocapture`. To exercise Steam downloads for already installed subscriptions and stop before starting the game, run `cargo test --release --locked --bin dayz-launcher-rs subscribed_mod_gate -- --ignored --nocapture`. These tests do not join servers or change subscriptions.

### Packaging and tests

Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\package.ps1` to create the Windows installer (`DayZLauncher-Rust-Setup.exe`, when Inno Setup 6 is installed), portable ZIP, server tools archive, and `SHA256SUMS.txt` under `dist\`. Pass `-RequireInstaller` (used by CI) to fail if `ISCC.exe` is unavailable. The installer script (`installer/DayZLauncher.iss`) installs per-user into `%LOCALAPPDATA%\Programs\DayZ Rust Launcher` (zero UAC elevation), auto-closes any running launcher instance during upgrade/uninstall, optionally registers `dayz://` HKCU handlers, preserves `%LOCALAPPDATA%\dayz-launcher-rs` on upgrades and silent uninstalls, and supports silent switches such as `/VERYSILENT /NORESTART`. The Windows package includes the Steamworks redistributable selected by Cargo. The EXE, window, tray, and installer icons/wizard bitmaps are built from `assets/icon.png` in `build.rs`. At runtime the launcher reads theme images from DayZ's installed launcher resources. The screenshots show the installed theme. The source and Windows package contain no standalone retail artwork.

To check the installed theme without starting the game, run `cargo test --locked --release --bin dayz-launcher-rs installed_theme -- --ignored`. Live server tests use Steam and can vary with network conditions. Keep private addresses and account information out of shared logs.

## Troubleshooting

| Symptom | What to check |
|---|---|
| Steam DLL missing | Extract the entire Windows ZIP again. Keep the included DLL beside the EXE. |
| Game not found or missing images | Start DayZ once through Steam, then verify the installation. The launcher checks the Windows registry and standard Steam library paths. |
| Stale server name, player count or ping | Refresh the list. Cached rows remain visible while live results arrive. |
| Large mod setup stops | Check Steam Downloads, free disk space, the first unavailable item and the launcher log. Cancel leaves existing Steam requests in progress. |
| Graphics or startup problem | Try `.\dayz-launcher-rs.exe -safemode` or `.\dayz-launcher-rs.exe -nohwa` from PowerShell. |

For a bug report, include the version, steps, expected result and relevant redacted lines from **Ctrl+Shift+L**. Use [private reporting](../SECURITY.md) for vulnerabilities.
