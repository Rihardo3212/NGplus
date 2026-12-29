<div align="center">

<img src="assets/logo.svg" width="88" alt="NGplus logo">

# NGplus

**Fresh Windows. Keep your progress.**

A free, open-source Windows 11 tool that makes reinstalling Windows painless:
back up before you reset, get everything back after, then debloat and keep your PC feeling new.

[![Latest release](https://img.shields.io/github/v/release/Rihardo3212/NGplus?include_prereleases&color=2B4FE0)](https://github.com/Rihardo3212/NGplus/releases)
[![CI](https://github.com/Rihardo3212/NGplus/actions/workflows/ci.yml/badge.svg)](https://github.com/Rihardo3212/NGplus/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-2B4FE0.svg)](LICENSE)
![Platform: Windows 11](https://img.shields.io/badge/platform-Windows%2011-0078D4.svg)
![Rust](https://img.shields.io/badge/rust-2024%20edition-B7410E.svg)

[**Download**](https://github.com/Rihardo3212/NGplus/releases) · [Features](#features) · [Command line](#command-line) · [Changelog](CHANGELOG.md)

</div>

<p align="center">
  <img src="docs/screenshots/home.png" width="820" alt="NGplus Home: your reset step by step, what the backup holds, what is new since the fresh install and this PC">
</p>

Reinstalling Windows is the best fix for a slow or messy PC, but nobody likes setting everything up again.
NGplus turns it into three steps, always in view in the sidebar:

1. **Back up**: save your apps list, game saves, folders, Windows settings and app settings to another drive.
   NGplus also lists the folders you'd lose, so nothing is forgotten.
2. **Reset Windows**: check that the backup is good, then follow the guide for an ISO, *Reset this PC* or a USB stick.
3. **Restore**: on the fresh Windows, reinstall your apps, bring back your saves, files and settings, then debloat.

<p align="center">
  <img src="docs/screenshots/back-up.png" width="410" alt="Back up: what to save, the backup drive and the folders that are not in the backup">
  <img src="docs/screenshots/reset-windows.png" width="410" alt="Reset Windows: check the backup, a short checklist, and an ISO, Reset this PC or a USB stick">
</p>
<p align="center">
  <img src="docs/screenshots/restore-choose.png" width="410" alt="Restore: choose apps, saves, folders and settings to bring back">
  <img src="docs/screenshots/debloat-optimize.png" width="410" alt="Debloat & Optimize: Light, Recommended, Like Talon or Custom, with every change shown as current → new">
</p>

<details>
<summary>More screenshots</summary>

<p align="center">
  <img src="docs/screenshots/restore.png" width="410" alt="Restore: pick your backup">
  <img src="docs/screenshots/drivers.png" width="410" alt="Drivers: the detected hardware and the right download pages">
</p>
<p align="center">
  <img src="docs/screenshots/pc-health.png" width="410" alt="PC Health: new startup apps, services, tasks and programs since the snapshot, disk space and cleanup">
  <img src="docs/screenshots/settings.png" width="410" alt="Settings: light or dark, updates, profiles and credits">
</p>

</details>

## Download

Get the latest pre-release from the [Releases](https://github.com/Rihardo3212/NGplus/releases) page.
It is a single portable `ngplus.exe`: put it on your backup drive and run it from there.
From v0.8.0 on it updates itself: when a newer version is out, Home offers it at the top, and the
download is checked against its SHA-256 checksum before the exe is replaced.

> [!NOTE]
> The exe is not code-signed, so Windows SmartScreen may show **"Windows protected your PC"** the first time.
> Click **More info → Run anyway**. Each release includes a `.sha256` checksum so you can verify the download.

**Requirements:** Windows 11 (Windows 10 support ended in October 2025).

> [!IMPORTANT]
> **NGplus is in early development.** Every version so far is a pre-release: try it in a virtual machine or
> Windows Sandbox before trusting it with a real reset.

## Features

| | Feature | How |
|---|---|---|
| 📦 | **Apps** | Everything [winget](https://learn.microsoft.com/windows/package-manager/) can reinstall, plus a list of apps you need to install by hand |
| 🎮 | **Game saves** | Save files for 10,000+ games, found and restored by [Ludusavi](https://github.com/mtkennerly/ludusavi), plus Goldberg Steam emulator saves |
| 🕹️ | **Game folders** | Games on other drives don't need downloading again: Epic installs are re-linked for you, and Steam and GOG get step-by-step instructions for each folder |
| 📁 | **Folders** | Any folders you pick, with their empty folders and `.git` history. Caches are left out, you can add exclude patterns, and paths work for any username |
| ⚙️ | **Settings** | Dark mode, file extensions, taskbar alignment, mouse acceleration, the Sticky Keys pop-up and more, re-applied after the reset |
| 🗒️ | **App settings** | Sticky Notes, OBS Studio, VS Code, Windows Terminal, Notepad++, Thunderbird and more. Wi-Fi networks with their passwords too, if you tick them |
| 🔎 | **Nothing forgotten** | Lists folders with your files that aren't in the backup, reads the whole backup back to compare it with this PC, and has a short checklist before the reset |
| ⚡ | **Debloat & Optimize** | Light / Recommended / Like Talon / Custom presets: remove preinstalled apps, turn off ads, tips, Bing search, Copilot, Recall and other AI features. Or use [Talon](https://raventechnologiesgroup.com/talon) itself instead, an outside debloater that goes further (see below) |
| 🔧 | **Drivers** | Finds your graphics card, processor and motherboard, installs the NVIDIA app or Intel Driver & Support Assistant with winget, and opens the right driver pages (after Windows Update) |
| 🩺 | **PC Health** | Shows what crept in since your fresh install (startup apps, services, tasks, programs), turns it off with one click (always undoable), clears temp files and shader caches, and can check once a week by itself |
| 🧭 | **Reset guide** | Walks you through reinstalling from an ISO, *Reset this PC* or a USB stick, with the right warnings. Afterwards *Restore* can remove the old Windows (`C:\Windows.old`) once everything is back, if you tick it |
| 💾 | **Prepare USB** | Makes a Windows setup USB skip the Microsoft account and privacy screens, make a local account with the name you pick, and open NGplus at the first sign-in (you still pick the disk). **Reinstall from an ISO** does the same for setup started from a mounted ISO inside Windows (you still pick the partition Windows is on) |

## Principles

- **Preview first.** Every step shows exactly what it will do before it does it.
- **Everything is reversible.** Each tweak stores the previous value; *Undo all* brings it back. A System Restore point is created before optimizing. The one exception is Talon, an optional outside tool: its preview says so, and only the restore point made right before it can take it back.
- **Your files are safe.** NGplus never deletes your files and asks before overwriting anything.
- **Honest optimization.** No "registry speed hacks". It never disables Windows Update, Defender, UAC, the page file or security mitigations. On modern PCs the speed-up comes from fewer background apps, not magic tweaks.
- **Portable.** A single `.exe` that runs straight from your backup drive, no install needed.
- **No telemetry.** NGplus only goes online for update checks (its own, and Talon's if you use that), winget, and Ludusavi (its download and game list).
- **Works for anyone.** Personal choices live in shareable profiles, not in the code.

## Command line

Everything the app does can also run from a terminal. Every command shows a preview first.

```powershell
ngplus backup --to E: --preview        # show what would be saved
ngplus backup --to E:                  # save to E:\NewGamePlus (asks first)
ngplus missing                         # folders with your files that aren't in the backup
ngplus check                           # read the backup back and compare it with this PC
ngplus restore --preview               # finds the backup on any drive
ngplus optimize --preset recommended --preview
ngplus undo --all --preview            # settings NGplus changed, back to before
```

The backup can't go on the Windows drive, because a reset wipes it.

<details>
<summary>All commands</summary>

```powershell
ngplus backup --to E: --preview        # show what would be saved
ngplus backup --to E:                  # save to E:\NewGamePlus (asks first)
ngplus backup --to E: --only app-settings --wifi   # Wi-Fi passwords too (readable in the backup!)
ngplus missing                         # folders with your files that aren't in the backup
ngplus check                           # read the backup back and compare it with this PC
ngplus restore --preview               # finds the backup on any drive
ngplus restore --from E:\NewGamePlus --only apps --yes
ngplus restore --only folders --replace-existing   # keep both when a file differs
ngplus undo --all --preview            # settings NGplus changed, back to before
ngplus optimize --preset recommended --preview   # Debloat & Optimize on its own
ngplus optimize --preset like-talon --preview    # what Talon does, but with undo
ngplus optimize --undo-all             # optimizations back, removed apps reinstalled
ngplus talon --preview                 # run Talon (download and unzip it first); see below
ngplus restore --talon --preview       # Talon instead of a preset, then everything else
ngplus drivers                         # your hardware and the driver pages to open
ngplus drivers --install --preview     # the NVIDIA app or Intel DSA, with winget
ngplus health                          # what's new since the last snapshot (read-only)
ngplus health --snapshot               # remember how the PC is now
ngplus health --fix-all --preview      # turn off new startup apps, services and tasks
ngplus health --clean all --preview    # temp files and shader caches
ngplus health --undo-all               # put back what PC Health turned off
ngplus health --weekly on              # check every Sunday (off: --weekly off)
ngplus profile list                    # profiles; also: use <name>, import <file>, export <file>
ngplus profile check my.toml           # before sharing it in profiles/community
ngplus launchers --preview             # games on other drives and how they come back
ngplus launchers --undo                # Epic forgets the games NGplus re-linked
ngplus usb --account Alex --preview    # prepare a Windows setup USB (finds it by itself)
ngplus usb --remove                    # make it a normal setup USB again
ngplus iso-setup --account Alex --preview  # setup from a mounted ISO without the Microsoft account
ngplus iso-setup --pause-bitlocker     # also pause BitLocker, which setup needs when it is on
ngplus iso-setup --remove              # take that answer file away again
ngplus update --check                  # is there a newer version?
ngplus update                          # download, check SHA-256, replace the exe
```

</details>

## Talon

[Talon](https://raventechnologiesgroup.com/talon) by Raven Technologies Group is a debloater
that goes further than NGplus's presets: more preinstalled apps, OneDrive and the new Outlook,
Windows AI packages, a few services. There are two ways to get what it does:

- **The preset "Like Talon"**: NGplus's own settings and apps, picked after Talon's. Every
  change can be undone, except for a few apps that are no longer in the Store (marked in the
  list). It leaves out what can't be undone or what NGplus never does: OneDrive
  and Edge stay, and Windows Update, Windows Security and bulk service changes are left alone.
  Widgets stay too, because Windows doesn't let other programs turn them off; you can do that in
  *Settings > Personalization > Taskbar*.
- **Talon itself**: choose **Talon** at the top of **Debloat & Optimize**, or tick "Use Talon
  instead" under **Debloat & optimize** in **Restore**. NGplus runs it unattended and without a
  second admin prompt.

<details>
<summary>About using Talon itself</summary>

- **You download Talon yourself** ([zip](https://raventechnologiesgroup.com/download/?product=talon),
  free for personal use) and unzip it (into Downloads, onto the Desktop or
  into the backup folder, where NGplus finds it; or pick `Talon.exe`). NGplus never downloads
  it: Talon isn't code-signed. NGplus checks that the file says
  it's Talon by Raven Technologies Group and shows its version.
- **Windows Security may block Talon.** In a test on 2026-12-25 it removed `Talon.exe` right after
  unzipping. NGplus then says so, but never adds exceptions to Windows Security. The preset
  "Like Talon" doesn't have this problem.
- **A new Talon needs no new NGplus.** NGplus reads the steps and their names from the Talon you
  have, and says when a newer one is out. Steps it doesn't know yet are off until you tick them;
  the preview lists everything that runs.
- **NGplus can't undo Talon.** A restore point is made right before it, and Talon doesn't run
  without one. Talon is never part of *Undo all*. In the test VM the restore point brought
  back everything Talon had changed, the removed apps and OneDrive included.
- **Tested with the real Talon** 2026.12.20.19 in a VM on 2026-12-25, with an exception for its
  folder in that VM's Windows Security. When one step fails (a OneDrive file in use, for
  example) Talon gives up on the steps after it; NGplus then runs Talon again.
- **What runs** follows Talon's own presets from its folder: "Standard (No Visual Changes)", or
  "Standard" if you tick Talon's look changes. NGplus always turns off Talon's Windows Update
  step (it delays feature updates by a year and leaves out drivers), its wallpaper, browser and
  program installs, and Group Policy. The Xbox app and Game Bar are kept unless you untick that;
  Edge is only removed if you tick it. Older Talon versions also clear the taskbar pins; the
  preview lists this. Talon's telemetry step also stops Windows Security from sending samples to
  Microsoft and turns off error reporting; the preview says so.
- In **Restore** Talon runs first, so your apps and settings from the backup come back after
  it and have the last word.

</details>

## Roadmap

Everything planned so far is done, and each phase was a release. What changed in each version is in the
[changelog](CHANGELOG.md), the full design in [PLAN.md](PLAN.md), and the design rules in [design/](design/).

<details>
<summary>All phases</summary>

| Phase | What | Status |
|---|---|---|
| 0 | App skeleton: window, navigation, logging, CI | ✅ Done |
| 1 | Apps backup and restore with winget | ✅ Done (v0.2.0) |
| 2 | Game saves with Ludusavi | ✅ Done (v0.3.0) |
| 3 | Folders, settings tweaks with undo, reset guide | ✅ Done (v0.4.0) |
| 4 | Debloat & Optimize presets, restore point, Undo all | ✅ Done (v0.5.0) |
| 5 | Hardware detection and driver suggestions | ✅ Done (v0.6.0) |
| 6 | PC Health snapshots and cleanup | ✅ Done (v0.7.0) |
| 7 | Icon, Settings & About, profile import/export, in-app updater | ✅ Done (v0.8.0) |
| 8 | Prepare USB: setup without the Microsoft account, NGplus opens after | ✅ Done (v0.9.0) |
| 9 | Game launchers: Steam library folders and Epic installs come back | ✅ Done (v0.10.0) |
| 10 | Driver apps via winget, scheduled health checks, community profiles, more tweaks | ✅ Done (v0.11.0) |
| 11 | One admin prompt per job, small screens (1024×768), scrolling and layout fixes | ✅ Done (v0.12.0) |
| 12 | Choose single apps, game saves and settings to leave out, with warnings | ✅ Done (v0.13.0) |
| 13 | Goldberg Steam emulator saves backed up and restored | ✅ Done (v0.15.0) |
| 14 | App installs behind the one admin prompt, mouse and dark mode apply at once | ✅ Done (v0.16.0) |
| 15 | Reinstall from an ISO without the Microsoft account (also offline); apps to install yourself listed in the app | ✅ Done (v0.17.0), fixed for Windows 11 24H2+ setup and VM tested (v0.18.1) |
| 16 | Remove the old Windows (`C:\Windows.old`) after a restore, only if everything worked | ✅ Done (v0.18.0), VM tested |
| 17 | Run Talon (an outside debloater) from Debloat & Optimize and Restore, after a restore point | ✅ Done (v0.19.0), finding Talon fixed and VM tested (v0.19.1) |
| 18 | New design around the reset (Back up → Reset Windows → Restore), light and dark, safer jobs and previews | ✅ Done (v0.21.0), VM tested |
| 19 | "Like Talon" preset with undo; NGplus or Talon as a choice, and new Talon versions work without a new NGplus | ✅ Done (v0.23.0), preset VM tested; the real Talon tested in v0.23.2 |
| 20 | Nothing forgotten: what isn't in the backup, a check of the backup, app settings and Wi-Fi, a checklist before the reset | ✅ Done (v0.24.0), VM tested |

</details>

## Building from source

You need Windows 11, [Rust](https://rustup.rs/) (stable) and the MSVC build tools
(*Desktop development with C++* in the Visual Studio installer).

```powershell
git clone https://github.com/Rihardo3212/NGplus.git
cd NGplus
cargo run -p ngplus            # debug build, opens the app
cargo build --release          # target\release\ngplus.exe
cargo test --workspace         # unit and UI navigation tests
```

Project layout:

```
crates/core   all the logic (no UI code)
crates/app    the Slint UI and ngplus.exe
design/       the design tokens and rules, and the first HTML mockups
docs/         screenshots and docs
```

Logs are written to `%LOCALAPPDATA%\NewGamePlus\logs`.

## Contributing

Bug reports, tweak ideas and profile submissions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.
To report a security problem, see [SECURITY.md](SECURITY.md).

## Works well with

NGplus debloats **after** Windows is installed, so every change is visible and reversible, and it also works with *Reset this PC*.
If you prefer a trimmed Windows ISO, [Chris Titus Tech's WinUtil](https://github.com/ChrisTitusTech/winutil) can make one, and NGplus works fine on top of it.

## Credits

- [Ludusavi](https://github.com/mtkennerly/ludusavi) by mtkennerly finds and backs up game saves. NGplus downloads it on first use; it is not bundled.
- [winget](https://github.com/microsoft/winget-cli) reinstalls apps.
- [Slint](https://slint.dev) powers the UI, used under the Slint Royalty-free License.

<a href="https://slint.dev"><img alt="Made with Slint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg" height="60"></a>

## License

NGplus is released under the [MIT License](LICENSE).
NGplus is not affiliated with Microsoft. Windows is a trademark of Microsoft Corporation.
