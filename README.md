<p align="center">
  <img src="assets/icon.png" alt="DayZ Rust Launcher icon" width="128" />
</p>

# DayZ Rust Launcher

I rebuilt the DayZ launcher for Windows to make it easier to switch between modded servers. Pick a server and click **Join**. The launcher works out which mods you need, gets them through Steam and starts DayZ with them in the right order. Your usual mod list stays intact.

**[Download for Windows](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust.zip)** · [How to play](#how-to-play) · [Vanilla comparison](#vanilla-vs-dayz-rust-launcher) · [Benchmarks](#benchmarks) · [Screenshots](#screenshots) · [Release notes](https://github.com/Smith2912/dayz-rust-launcher/releases/latest)

## New features and improvements

- **Start browsing sooner.** Official and Community servers refresh together. You can search the last list while fresh player counts and ping come in.
- **Spend less time checking mods.** The launcher checks Steam for updates every time you play. It remembers which files passed last time, so it can skip rereading unchanged files.
- **Bring a long mod list.** Save Workshop links in a text file and choose **Mods → Preset → Import**. The launcher keeps the order, skips duplicates and has no fixed mod count. DayZ and individual servers can still have limits.
- **Get help with missing mods.** If a server sends only part of its list, the launcher can look for a match in a setup you used before. You can review suggested mods or import a list from the server owner.
- **Choose what Steam downloads.** The launcher asks before subscribing to new mods by default. You can turn on automatic subscriptions under **Options → One-click join**. This applies to every server and can start large downloads.

## How to play

You need 64-bit Windows, Steam and a copy of DayZ. You can keep the official launcher installed.

1. Sign in to Steam and make sure DayZ is installed and up to date.
2. [Download DayZLauncher-Rust.zip](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-Rust.zip). Right-click it, choose **Extract All** and keep the files together in their own folder.
3. Open **dayz-launcher-rs.exe**. Go to **Servers** and search for a server by name or address.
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
| Use a list a friend sent you | Import the file your friend exported from the official launcher (`.html`). | Import a saved DayZ mod list (`.preset2`) or a text file of Workshop links. |
| Deal with a server that can’t send its whole mod list | The launcher warns that required mods may be missing. | Review the mods the server did send, check a previous setup or import the owner’s list. |

**What happened on a real server?** On one heavily modded server, the vanilla launcher showed the warning and an empty list. In a separate test on the same server, my launcher found all **79 mods** the server listed. All 79 were already installed. DayZ loaded them in order and connected successfully.

The warning can appear even when every mod is listed. If a server leaves a mod out entirely, the launcher needs another source, such as a list from the server owner, to identify it.

## Benchmarks

**How long until you have 1,000 live Community servers to browse?** On my PC, vanilla took **15.02 seconds** and DayZ Rust Launcher took **4.47 seconds**. That’s about 10.5 seconds less waiting.

| What I timed | Vanilla | DayZ Rust Launcher |
|---|---:|---:|
| First 100 Official servers | 4.51 s | **2.51 s** |
| First 250 Official servers | 6.51 s | **4.35 s** |
| First 100 Community servers | 2.51 s | **1.69 s** |
| First 1,000 Community servers | 15.02 s | **4.47 s** |

I refreshed both tabs together on the same PC and connection. I timed how long it took to get fresh server names, before drawing them on screen. Vanilla asks for more details up front. My launcher can show a name before checking which mods you need.

These are the median times from four of six side-by-side tests. In the other two, vanilla got no Official names and Rust got no Community names. I left those attempts out of the times above and included them in the [full results](docs/technical-guide.md#individual-runs).

**Opening the launcher** took **0.90 seconds** for vanilla and **0.46 seconds** for Rust across four tests each. That’s when the window first responded, while server names could still be loading.

**Checking installed mods in DayZ Rust Launcher** took **15.72 seconds** for the first full check of 80 mods (31 GB) and **0.25 seconds** on a typical repeat with nothing changed. I don’t have a matching vanilla mod check. Downloads and loading into DayZ take extra time.

[See every run and how I tested](docs/technical-guide.md#benchmark-details).

## Common questions

**Will joining a server change my saved mods?** Joining a server uses a temporary list. Both launchers share your saved lists (called presets), so deleting one here also removes it from the official launcher.

**What if a mod won’t download?** Check Steam’s Downloads page and your free space. If a Workshop file fails its check, the launcher asks Steam to repair it once. If Steam can’t find a required mod, ask the server owner for an updated list.

**Do I need DZSA or a separate account?** No. The launcher checks the server directly and uses Steam for Workshop downloads. Sharing mod lists with other players is off by default. If you turn it on, other players may see your IP address. [How sharing works](docs/technical-guide.md#optional-peer-discovery)

**Do server owners need to install anything?** No. If players keep getting an incomplete list, owners can [share a complete mod list](SERVER-MANIFEST.md) using the optional [server tools](https://github.com/Smith2912/dayz-rust-launcher/releases/latest/download/DayZLauncher-ServerTools.zip).

## Help and project links

[Report a problem](https://github.com/Smith2912/dayz-rust-launcher/issues/new) · [Check your download](docs/technical-guide.md#check-the-windows-download) · [Detailed guide](docs/technical-guide.md) · [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md)

This is an independent community project. Bohemia Interactive, Valve and BattlEye are not affiliated with it. The launcher’s original code is available under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE). Game content, Workshop mods and other included software keep their own licenses.
