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

Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\package.ps1` to create the Windows and server tools archives under `dist\`. The Windows package includes the Steamworks redistributable selected by Cargo. The EXE, window and tray icons are built from `assets/icon.png`. At runtime the launcher reads theme images from DayZ's installed launcher resources. The screenshots show the installed theme. The source and Windows package contain no standalone retail artwork.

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
