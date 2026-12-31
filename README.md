<p align="center">
  <img src="assets/icon.png" alt="DayZ Rust Launcher icon" width="128" />
</p>

# DayZ Rust Launcher

I rebuilt the DayZ launcher for Windows to make it easier to switch between modded servers. Pick a server and click **Join**. The launcher works out which mods you need, gets them through Steam and starts DayZ with them in the right order. Your usual mod list stays intact.

**[Download Windows Installer (Recommended)](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust-Setup.exe)** · [Portable ZIP](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust.zip) · [How to play](#how-to-play) · [Vanilla comparison](#vanilla-vs-dayz-rust-launcher) · [Benchmarks](#benchmarks) · [Screenshots](#screenshots) · [Release notes](https://github.com/Smith2912/dayz-rust-launcher/releases/latest)

## New features and improvements

- **One-click Local Test Server and offline practice mode.** Open the arrow beside **Play** and pick **Local Test Server / Practice…** (or click **Local Test Server…** on the **LAN** tab) to spin up your own isolated DayZ server with your active mod list, chosen map, time of day, and optional auto-join—without touching your Steam server files or saved presets. It checks your mods for load-order or dependency issues before starting and reads server crash logs if anything goes wrong.
- **Back up keybinds, HUD, and video settings in one click.** Open **Game Config…** on the **Parameters** page (or in **Options**) to save and restore named snapshots of your DayZ controls and settings before major patches or experiments. Logs and character saves are skipped automatically.
- **Safe FPS and graphics tweaker with automatic backup.** Tune view distance, object distance, scene detail, shadows, field of view (with live widescreen readout), head bob, mouse smoothing, VSync, PostFX, and FXAA with sliders or **Competitive FPS**, **Balanced**, and **High Quality** presets. Every change backs up your original and previous settings first while leaving your resolution and player name untouched.
- **Import official `.html` mod lists and drag-and-drop anywhere.** Drop a `.html`, `.preset2`, or `.txt` mod list right onto the launcher window to load it into **Mods**—or straight into the server Join screen if it's open—preserving the exact mod order.
- **Compact Pro server rows and optional accent themes.** Switch on **Compact Pro server table** under **Options → Appearance & Layout** to fit roughly 40% more servers on screen at once, or swap between **DayZ Red**, **Tactical Olive**, **Frostline Cyan**, and **Amber Night**.
- **Organize favorites into collections, track playtime, and count down wipes.** Expand any server to assign it to a collection (filterable right from the **Favorites** bar or with `group:` / `col:` search tokens), jot down a wipe date (`YYYY-MM-DD`) for an automatic countdown badge, and see your total local playtime, session count, and crash history (`played` search token).
- **Compare two servers side by side.** Click **Compare** on two expanded servers to see ping, players, in-game time, playtime, wipe schedule, shared mods, unique extra mods, and missing mods side by side—with one-click **Join A / Join B**.
- **One-click Rejoin after a crash or kick.** When the crash helper pops up after DayZ exits unexpectedly, click **Rejoin Server** to jump straight back into your last server without hunting for it again.
- **Recent Workshop mod updates feed with Update All.** Click **Updates** on the **Mods** page to see outdated mods pinned at the top alongside your most recently updated Workshop mods, and click **Update All** to queue every pending update in Steam at once.
- **Know download size and free disk space before joining.** Opening a modded server's Join screen estimates how many MB or GB are missing, lists each missing mod's size, and warns you in amber or red if your Workshop drive is low or out of space.
- **Test connection stability before committing.** Expand any server and click **Ping test** to run a quick 5-packet ping, jitter, and packet-loss check with color-coded stability bars—handy for spotting laggy servers before you gear up.
- **Real-world sunrise and sunset countdown.** Hover over any server's sun or moon icon—or expand the row—to see the exact in-game time and roughly how many real minutes remain until sunrise or sunset based on that server's day/night speed.
- **Finds DayZ on any Steam drive automatically.** Whether DayZ lives on `C:`, `D:`, `E:`, `F:`, or `G:`, the launcher checks all of your Steam library folders automatically.
- **No duplicate launcher windows.** If the launcher is already open, launching it again—or clicking a `dayz://` join link—brings the existing window to the front and opens the server's Join screen right away.
- **Automatic, verified updates and one-click support.** New releases are checked automatically in the background, verified with SHA-256 before installing, and applied when you are idle (with a cancelable countdown) or the next time you close the launcher. You can toggle automatic updates, run **Check for updates**, click **Open data folder**, or **Copy diagnostics** anytime under **Options → Updates & Support**.
- **Local mods and self-hosted servers work right out of the gate.** Local mod folders (`DayZ\@*` and your existing DayZ Launcher local mods, including unpacked dev mods) are detected automatically, local servers running on your PC appear in the **LAN** tab, Direct Connect checks common query ports automatically, unpublished local mods match right in the Join screen (with a quick **Pick folder…** button if needed), and **JOIN WITH CURRENT MODS** is always available when you want to jump straight in.
- **See what changed in a server’s mods before you join.** When you return to a server you joined before, the Join screen flags newly added, updated, and removed mods (plus load-order changes) so you know why Steam is downloading before DayZ opens.
- **Save launch profiles and one-click performance tweaks.** Switch between custom launch profiles right on the **Parameters** page—each can also link to a mod preset—or choose a built-in tweak (**High FPS**, **Fast Borderless**, **Creator / Modding**) to set CPU core count, skip intros, and borderless window mode without editing command-line flags by hand.
- **Verified server info cards from server owners.** When a server owner includes an optional server card with their mod list, you get an **Owner Info** button on the server row and a verified card in the Join screen showing the server’s Discord invite, website, wipe schedule, and rules.
- **Reclaim wasted disk space with the Workshop Disk Cleaner (opt-in).** Open **Mods → Disk Cleaner** to see exact GB used by every installed mod, spot leftover folders from unsubscribed mods and mods not used by any preset or saved server, and safely clean them up with explicit confirmation.
- **Catch missing mod dependencies and conflicts before launching.** Click **Deps OK / Issues** on the **Mods** page to see missing dependencies (with one-click **Enable Provider** when already installed), load-order problems (with one-click **Fix Order** / **Fix All Order Issues**), and conflicting mods before DayZ crashes.
- **Share a full mod list in a single Discord message.** Click **Preset → Copy Pack Code** to copy a compact `DZPACK1:...` code preserving your exact mod order, and paste it into **Preset → Import** (or a `.txt` file) to load the exact same list on another PC.
- **Live Workshop download speed and ETA.** Watch real-time download progress bars, MB/s speed, and estimated time remaining directly inside the **Mods** page and footer while mods download or update.
- **See where your Steam friends are playing.** Friends currently on a DayZ server appear as badges right on server rows and in the **Friends** tab so you can spot them and click **Join**. Nothing about your friends is saved to disk.
- **Smarter, faster server search.** Type quick filters right into the search box—like `map:sakhal ping:<80 1pp modded unlocked nonfull friend`—or short abbreviations like `skhl` or `wwpve` across nearly 10,000 servers with zero lag.
- **Personal server notes and player-count history.** Expand any server to write private notes (wipe day, rules, base grid) and view a local player-count chart that builds automatically as you refresh.
- **Post-crash and kick helper.** If DayZ crashes or BattlEye blocks a file, the launcher reads your latest local DayZ log and explains what happened in plain English—with a one-click **Verify & Repair Mod** button when a Workshop mod is involved. You can also click **Analyze Last Crash / Kick** anytime on the **BattlEye** page.
- **Watch full servers for an open slot (opt-in).** Expand a server and click **Watch for open slot** to check it every few seconds and play a chime/flash the taskbar as soon as a slot opens—with an optional **Auto-Join when open** toggle (off by default).
- **Direct `dayz://` join links (opt-in).** Turn on **Register `dayz://` join links** under **Options → Desktop Integration** (no admin prompt required) so clicking a `dayz://connect/IP:PORT` link opens straight into the launcher's safe Join Review.
- **Much faster live server browsing.** Official and Community servers load together and fill in almost immediately, with a tunable **Server refresh speed** option under **Options → Performance & Network**. You can also search and sort your saved list while fresh player counts and ping come in.
- **Instant search and sorting across ~10,000 servers.** Typing in the search bar or sorting by ping, map, or players feels instant with zero stutter.
- **Even faster modded server joining and startup.** Under **Options → One-click join**, **Fast server handshake** (on by default) quietly gets DayZ's core game files and your server's mod configs, scripts, and signatures ready in RAM while you browse and while BattlEye starts—remembering where those files live inside each pack so repeat launches skip re-scanning—and automatically skips DayZ's splash screens, intro, and empty main-menu world while using your PC's CPU cores (your own launch options always win). Server-side login countdowns and queues are still controlled by the server itself.
- **Even faster mod checks and server lookups on Join.** Clicking a server checks its info and mod list at the same time with fast automatic retries, checks Steam for updates in parallel with your installed files, keeps unchanged file checks ready in memory, and starts DayZ immediately while saving your settings in the background.
- **Bring a long mod list.** Save Workshop links in a text file and choose **Mods → Preset → Import**. The launcher keeps the order, skips duplicates and has no fixed mod count. DayZ and individual servers can still have limits.
- **Get help with missing mods.** If a server sends only part of its list, the launcher can look for a match in a setup you used before. You can review suggested mods or import a list from the server owner.
- **Choose what Steam downloads.** The launcher asks before subscribing to new mods by default. You can turn on automatic subscriptions under **Options → One-click join**. This applies to every server and can start large downloads.
- **Optional live Performance HUD.** Press **Ctrl+Shift+P** (or turn it on in **Options → Performance & Network**) to see frame rate, memory usage, and refresh activity while using the launcher. It stays hidden by default.

## How to play

You need 64-bit Windows, Steam and a copy of DayZ. You can keep the official launcher installed.

1. Sign in to Steam and make sure DayZ is installed and up to date.
2. [Download DayZLauncher-Rust-Setup.exe](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust-Setup.exe) and run it. Click **Next → Install → Finish** — no admin prompt and no ZIP extraction needed. (It automatically detects Steam and DayZ, creates Desktop and Start Menu shortcuts, safely updates older installs without losing your settings or presets, and uninstalls cleanly from Windows Settings.)
   - *Prefer no installer?* Grab the [Portable ZIP](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust.zip), right-click it, choose **Extract All**, and keep the files together in one folder.
3. Open **DayZ Rust Launcher** from your Desktop or Start Menu. Go to **Servers** and search for a server by name or address.
4. Click **Join** or double-click the server. Enter the server password or approve missing mods if asked. The launcher waits for Steam to finish before starting DayZ.

Windows may show an “Unknown publisher” warning because I haven’t digitally signed the app. [How to check your download](docs/technical-guide.md#check-the-windows-download)

Want to play without mods? Click the arrow beside **Play** and choose **Play without mods**.

## Screenshots

[![Official server browser showing maps, in-game time, player counts and ping](docs/screenshots/official.png)](docs/screenshots/official.png)

| Server filters | Workshop mods | Game settings | DLC |
| :---: | :---: | :---: | :---: |
| [![Filter by map, ping, player count and mods](docs/screenshots/filters.png)](docs/screenshots/filters.png) | [![Workshop mod details and installation status](docs/screenshots/mod-detail.png)](docs/screenshots/mod-detail.png) | [![DayZ launch settings](docs/screenshots/parameters-all.png)](docs/screenshots/parameters-all.png) | [![Browse Livonia, Frostline and Badlands](docs/screenshots/dlc.png)](docs/screenshots/dlc.png) |

Click any screenshot to see it full size.

## Vanilla vs. DayZ Rust Launcher

| What you want to do | Official DayZ launcher (vanilla) | DayZ Rust Launcher |
|---|---|---|
| Join a modded server | Choose whether to set up the server’s mods or keep your current selection. | Click **Join**. If everything checks out, DayZ starts with that server’s mods. Your saved selection stays intact. |
| Use a list a friend sent you | Import the file your friend exported from the official launcher (`.html`). | Import `.html`, `.preset2`, or `.txt` Workshop links—or just drag and drop the file straight onto the window. |
| Deal with a server that can’t send its whole mod list | The launcher warns that required mods may be missing. | Review the mods the server did send, check a previous setup or import the owner’s list. |
| Finding servers & friends | Basic text search and dropdown filters. | Type quick tags (`map:sakhal ping:<80 1pp friend`) or abbreviations (`skhl`, `wwpve`), see live friend badges right on rows, keep private notes and view local player-count charts. |
| Full servers & crashes | Refresh manually and read raw crash logs yourself. | Opt-in open-slot watcher with chime/taskbar alert (and optional auto-join), plus a plain-English crash/kick helper with one-click mod repair. |
| Sharing a mod list & checking dependencies | Export/import `.html` files and find broken load orders by launching and crashing. | One-message copy-paste pack codes plus automatic missing-dependency, load-order and conflict checking right on the **Mods** page. |
| Managing mod disk space & downloads | Clean folders manually and switch to Steam to check download progress. | Built-in **Disk Cleaner** showing GB per mod (with safe confirmation) plus live MB/s progress bars and ETA inside the launcher. |
| Launch profiles & performance tweaks | Toggle individual checkboxes and edit command-line options by hand every time. | Save switchable launch profiles (optionally linked to a mod preset) and apply one-click **High FPS**, **Fast Borderless**, or **Creator** presets right on the **Parameters** page. |
| Test mods offline or practice solo | Set up dedicated server config files, ports, and batch scripts manually. | Pick **Play → Local Test Server / Practice…**, choose your map and time, and launch an isolated local server using your active mods—with automatic readiness detection, optional auto-join, and crash-log analysis. |
| Knowing when a server updates its mods or wipes | Discover mod updates after clicking play and hunt Discord for wipe dates and rules. | See added, updated, and removed mods right in the Join screen, plus an optional verified **Owner Info** card with Discord, website, wipe dates, and rules. |

**What happened on a real server?** On one heavily modded server, the vanilla launcher showed the warning and an empty list. In a separate test on the same server, my launcher found all **79 mods** the server listed. All 79 were already installed. DayZ loaded them in order and connected successfully.

The warning can appear even when every mod is listed. If a server leaves a mod out entirely, the launcher needs another source, such as a list from the server owner, to identify it.

## Benchmarks

**How long until you have 1,000 live Community servers to browse?** On my PC, the official DayZ launcher took **15.02 seconds**, v0.1.0 took **4.47 seconds**, and **v0.2.0 took 1.61 seconds on average** (fastest run: **1.28 seconds**). That’s about **13.4 seconds less waiting** than vanilla.

| What I timed | Vanilla | Rust v0.1.0 | Rust v0.2.0 |
|---|---:|---:|---:|
| First 100 Official servers | 4.51 s | 2.51 s | **1.68 s** (best 1.11 s) |
| First 250 Official servers | 6.51 s | 4.35 s | **1.99 s** (best 1.44 s) |
| First 100 Community servers | 2.51 s | 1.69 s | **0.92 s** (best 0.68 s) |
| First 1,000 Community servers | 15.02 s | 4.47 s | **1.61 s** (best 1.28 s) |
| Full ~9,600 Community refresh | — | 26.82 s | **7.73 s** (best 6.92 s) |
| Opening the launcher (responding window) | 0.90 s | 0.46 s | **0.47 s** (0.44 s)* |
| Checking 80 installed mods (unchanged) | — | 0.25 s | **0.20 s** (**0.03 s** after preview) |
| Full disk scan of installed Workshop mods | — | 15.72 s (31 GB) | **12.94 s (54 GB)** |

*I ran two fresh side-by-side live server refreshes for v0.2.0 and averaged them above; both completed cleanly (~9,565 and ~9,605 live Community servers, 288 and 290 verified Official servers). Vanilla and v0.1.0 numbers are from the earlier paired tests on the same PC. Because Steam can vary from minute to minute, see every individual run in the [full results](docs/technical-guide.md#benchmark-details).*

- **Searching and sorting nearly 10,000 servers** takes about **0.2–0.3 milliseconds** when your filters change (and essentially zero while idle). **v1.0.0 keeps the v0.2.0 speed baseline** (`~0.19–0.29 ms` search/filter/sort across `9,513` servers, `11 ns` cached frames).
- **Opening the launcher** is roughly **twice as fast as vanilla** (~0.47 s vs ~0.98 s in the latest paired runs; the remaining time is mostly Windows and graphics-driver setup).
- **Checking mods** reads unchanged files in **~0.001 seconds** on this PC. Checking Steam for fresh updates takes about **0.20 seconds** on a cold click, or **0.03 seconds** when you click **Join** after previewing the server’s mod list. Downloads and loading into DayZ take extra time.

\*In the v0.2.0 paired startup runs on this PC, vanilla averaged **0.98 s** and Rust v0.2.0 averaged **0.47 s** (`0.44 s` in the preceding run).

[See every run and how I tested](docs/technical-guide.md#benchmark-details).

## Common questions

**Will joining a server change my saved mods?** Joining a server uses a temporary list. Both launchers share your saved lists (called presets), so deleting one here also removes it from the official launcher.

**What if a mod won’t download?** Check Steam’s Downloads page and your free space. If a Workshop file fails its check, the launcher asks Steam to repair it once. If Steam can’t find a required mod, ask the server owner for an updated list.

**Do I need DZSA or a separate account?** No. The launcher checks the server directly and uses Steam for Workshop downloads. Sharing mod lists with other players is off by default. If you turn it on, other players may see your IP address. [How sharing works](docs/technical-guide.md#optional-peer-discovery)

**Do server owners need to install anything?** No. If players keep getting an incomplete list—or if owners want to show a verified Discord invite, wipe schedule, and rules card—they can [share a complete mod list](SERVER-MANIFEST.md) using the optional [server tools](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-ServerTools.zip).

## Help and project links

[Report a problem](https://github.com/Smith2912/dayz-rust-launcher/issues/new) · [Changelog](CHANGELOG.md) · [Check your download](docs/technical-guide.md#check-the-windows-download) · [Detailed guide](docs/technical-guide.md) · [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md)

This is an independent community project. Bohemia Interactive, Valve and BattlEye are not affiliated with it. The launcher’s original code is available under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE). Game content, Workshop mods and other included software keep their own licenses.
