# Changelog

All notable changes to NGplus (called NewGame+ before 0.20.0) are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).
Versions below 1.0 are pre-releases for testing.

## [Unreleased]

## [0.24.0] - 2026-12-29

Nothing forgotten before a reset.

### Added
- **Not in your backup**: Back up lists the folders with your files on the Windows
  drive that no ticked folder covers, with their size. *Add* backs one up too, *Open*
  shows it. Reset Windows shows the list again for the backup you made. In a terminal:
  `ngplus missing`.
- **Check backup** on Reset Windows reads every file back from the backup drive and
  compares it with the one on this PC. It names damaged and missing files, and files
  that changed since the backup. The next backup copies damaged ones
  again. In a terminal: `ngplus check`.
- **App settings** in Back up and Restore: Sticky Notes, OBS Studio, Visual Studio
  Code, Windows Terminal, Notepad++, PowerToys, Thunderbird, Outlook signatures, VLC
  and Audacity (`data/extras.toml`). Only apps found on this PC are listed, and each can
  be unticked. Restore keeps a file that is already there, renamed, and doesn't
  touch an app that is open.
- **Wi-Fi networks and passwords** can be saved with the app settings. This is off
  every time until you tick it, because anyone who gets the backup drive can read them.
  Restore adds them first, so the PC is online for the apps.
- **Before you start** on Reset Windows: a short list of what NGplus can't check for
  you (browser sync, sign-ins without this PC, the Wi-Fi password, the BitLocker key).

### Changed
- New icon: a plus made of the app's blocks, on blue. The old one was hard to see on a
  light taskbar and blurry when small.
- `.git` folders in Documents are backed up now, so repositories come back with their
  history. A profile that still leaves them out gets a warning in the preview.
- Empty folders are backed up and restored too. Git needs them.
- Folders their program marked as a cache (`CACHEDIR.TAG`, such as Rust's `target`)
  are left out of the backup.
- Restore only puts back the files of the last backup. A file you deleted between two
  backups to the same drive no longer returns, and files missing from the backup are
  named.

### Fixed
- `ngplus backup` in a terminal left out the folders added on the Back up page, and took
  them off the list of a backup made in the app, so Restore skipped them.

## [0.23.2] - 2026-12-25

Found by running the real Talon in the test VM.

### Fixed
- One failed step (a OneDrive file in use, winget not starting) makes Talon give up
  on everything after it. NGplus now runs Talon again, with one more try for each
  step that failed, and leaves out the OneDrive step once OneDrive is gone.
- The Talon preview names the Store apps it removes from this PC. It and NGplus's
  own "Like Talon" preset warn that Sticky Notes loses notes that aren't synced.
- Debloat & Optimize and Talon always get a new restore point. Windows makes only one
  a day by itself, so a second run on the same day relied on an older one.
- Changes Talon couldn't make are listed under Problems, and the progress bar
  follows Talon's phases instead of going to 95% right away.
- When Talon stops part way, NGplus gives the real reason (for example that it
  couldn't remove OneDrive) and says what to do next. The page said "Leaner and
  faster, 100%" over a failed run; jobs where nothing worked now say so.
- The Talon preview shows the names and descriptions of the settings changed by
  WinUtil, which Talon uses, instead of short internal names.
- Long file and package names no longer push a running step out of its card.

## [0.23.1] - 2026-12-25

Found by trying the real Talon in the test VM.

### Fixed
- When Windows Security removes or blocks `Talon.exe`, NGplus says so. It used to
  say that Talon isn't in Downloads.
- Get Talon starts Talon's download again. Talon's product page now only shows a
  PowerShell command for the free edition.

## [0.23.0] - 2026-12-25

### Added
- Debloat & Optimize has a new preset, **Like Talon**: Recommended plus what the
  outside debloater Talon does, as far as NGplus can undo it. It turns off AI in
  Edge, Paint and Notepad, Click to Do, offers and tips in Windows and
  Edge, activity history, app launch tracking, typing history, background apps,
  the telemetry service and game recording, and removes six more apps (`ngplus
  optimize --preset like-talon`).
- AI features have their own group.
- A choice at the top of Debloat & Optimize: NGplus's own presets or Talon.
  NGplus remembers it.
- NGplus says when a newer Talon is out (looked up at most once a day, and not
  when checking for updates is off).

### Changed
- NGplus reads what Talon does from your copy of Talon, so new Talon versions
  work without a new NGplus. Steps NGplus doesn't know are off until you tick
  them (`--new-steps`), and are named in the preview.
- Restore: Talon now takes the place of NGplus's preset instead of running
  before it.

### Fixed
- With Talon 2026.12 or later, NGplus would have let Talon remove WhatsApp and
  LinkedIn without showing it in the preview.
- The Talon preview said Windows Security was left alone. Talon's telemetry step
  stops it from sending samples to Microsoft; the preview now says so.

## [0.22.0] - 2026-12-25

### Added
- Reinstall from an ISO: when BitLocker is on for the Windows drive, NGplus can
  pause it when setup starts (off unless you tick it; `--pause-bitlocker` on the
  command line). It uses the same admin prompt. Remove the answer file ejects the
  ISO and turns BitLocker on again; Windows also does that itself at the next
  restart.

## [0.21.3] - 2026-12-25

Found by reviewing the USB stick and ISO setup code.

### Fixed
- NGplus opens by itself after the reset for account names with `&` or `^` too,
  such as "Tom & Jerry".
- Account names that Windows refuses, such as "Network" or "Local", are caught
  before the reset. Setup would have stopped on them.
- When both the USB stick and the backup drive have a copy of NGplus, the new
  Windows gets the newest one. It could get an old one from an earlier reset.
- Choosing another ISO while one is being mounted or previewed no longer starts
  setup from the first one, and an ISO that was ejected is mounted again.
- If the USB stick is full or pulled out while it is prepared, your own answer file
  keeps its name and no half copy of NGplus is left on it.
- A prepared stick whose copy of NGplus is gone can be cleaned up again, and
  preparing works when NGplus itself runs from the stick.
- The account name is shown again after taking the files off a stick.
- `ngplus iso-setup` finds the mounted ISO by itself again.

### Added
- The ISO preview says to pause BitLocker first when it is on for the Windows drive,
  and how. Windows setup refuses to install there until it is paused.
- The ISO preview says when NGplus can't be put on the new desktop because the
  backup drive is locked with BitLocker.
- Windows for ARM PCs is refused for skipping the Microsoft account, which would
  have had no effect there.

## [0.21.2] - 2026-12-25

Found by a full reset in a virtual machine (update, back up, reinstall, restore).

### Changed
- **Reset Windows → From an ISO:** the preview of a reinstall without the Microsoft
  account uses the whole width of the page, with its **Start setup** button in the
  bar at the bottom. It was a long, narrow column with the button out of sight.
- With the answer file in place, the steps on that page are the ones setup really
  shows. They said "Change what to keep", which setup doesn't ask then.

### Fixed
- With the answer file in place, the button at the bottom started setup without it.
- ISO files that are too small to be Windows, such as a download that didn't
  finish, are no longer offered.
- Updating a backup also updates the PC name and Windows version it says it is from.
- After a reset, the page no longer says the answer file is in place for the next one.
  That was the file the reset had already used; you can remove it there.
- The preview for removing the answer file no longer holds up the window.
- When a restore turns on dark mode, NGplus itself switches to dark right away too.
  It stayed light until it was opened again.
- Removing the old Windows says how much space it really freed. It said "about
  2.5 MB" for several GB, because most of that folder can't be read without admin.

## [0.21.1] - 2026-12-22

### Fixed
- **Saves from an earlier Windows user name are restored again.** A backup that was
  updated under a new user name still has the older saves of games you haven't
  played since. Those went to the old user's folder and failed with "Access is
  denied". Now the saves of every earlier name go to your current user folder,
  and the preview lists each one.

## [0.21.0] - 2026-12-22

### Added
- **A new design, built around the reset.** The sidebar shows your reset as three
  steps, **Back up → Reset Windows → Restore**, with what is done and what is next
  ("Before reset" and "After reset" were the old names). **Reset Windows** has its
  own page, so you no longer have to go through a backup to reach it. Below it,
  *Keep it fresh* has Debloat & Optimize, Drivers and PC Health.
- **Home** shows your backup like a save slot, with the one thing to do next.
- **Light and dark**, following Windows. Pick one yourself in **Settings → Appearance**.
- The buttons of a page stay at the bottom of the window instead of scrolling away.
- A running job shows in the sidebar on every page; press it to get back to it.
- Every button works with the keyboard and shows where the focus is.

### Changed
- Closing the window during a job asks first. "Stop, then close" ends after the
  current file or app. Before, closing cut the job off in the middle.
- Files the backup couldn't copy, and a backup that failed or was stopped, are listed
  on **Reset Windows**, before you wipe the originals. It used to say "Your
  progress is saved" even when files were missing.
- Your ticks on Debloat & Optimize and Restore stay when you visit another page.
- Only one thing runs at a time: writing the setup USB, a driver app install and an
  update now also hold back other jobs.
- Picking a backup on a slow drive no longer freezes the window.
- The app uses fonts that come with Windows 11 instead of bundling its own.

### Fixed
- Going back and starting another preview while one was still loading could show, and
  run, the older one. A preview that failed could leave an earlier one's steps
  behind its Run button. **Run** now only does what is on the screen.
- After a job, another page could show that job's result as its own.
- Installing a driver app left the admin helper running afterwards.
- Apps with Chinese, Japanese or Korean names were cut in the wrong place in winget's
  list, so their IDs could be wrong. The same app is no longer listed twice.
- A failed winget export no longer replaces the app list of the last backup.
- Epic games whose record starts with a byte order mark are found.
- Files that can't be read are named in the folder backup instead of left out silently,
  and a restore says how many files it kept as "(before NGplus)".
- A failed copy of NGplus to the backup drive is reported.
- The update check could undo a setting changed while it ran.
- "Almost done" no longer shows at 5%.

## [0.20.0] - 2026-12-19

### Changed
- **NewGame+ is now called NGplus.** The window, messages, the scheduled
  task ("NGplus weekly health check"), answer files and the exe that
  Prepare USB and Reinstall from an ISO put on the desktop (`NGplus.exe`)
  use the new name. The GitHub repository moved to
  [Rihardo3212/NGplus](https://github.com/Rihardo3212/NGplus); the old
  address redirects, so older versions still find updates.
- Nothing on disk moves: backups stay in `NewGamePlus` on the backup drive,
  and settings, logs and undo records stay in
  `%LOCALAPPDATA%\NewGamePlus`.
- Things the old name made are still recognised: turning the weekly check
  on replaces the "NewGame+ weekly health check" task, turning it off
  removes either, and *Remove from USB* / *Remove the answer file* undo
  sticks and answer files prepared by NewGame+.

## [0.19.1] - 2026-12-18

### Fixed
- The Talon card on **Debloat & Optimize** and "Also run Talon" in **After reset** said
  "could not read PowerShell output" instead of finding Talon. They now show
  "Talon <version> · ...\Talon.exe" (tested in a VM with Talon 2026.9.26.18).
- **After reset** with **Debloat & optimize** no longer removes apps the backup just put
  back: "Outlook for Windows", "Microsoft 365 Copilot" and "Microsoft Teams" from the backup
  stay, and Recommended leaves out "Outlook (new)", the Office hub and Teams (personal) then.
- **Reinstall apps** checks what's installed again when it starts, so an app that Talon
  removed after the preview is installed again, not counted as "already installed".
- **PC Health** and `ngplus health` give disk space in the same units as Home and File
  Explorer (65.5 GB free of 235 GB, not 70 GB free of 252 GB).
- **Home** at 1024 × 768: the graphics card and processor names wrap instead of being cut
  off ("AMD Radeon RX 78…"), "50 things to check" is no longer cut off, and "Set up PC
  Health" no longer runs past the bottom of its card.

## [0.19.0] - 2026-12-18

### Added
- **Talon** ([raventechnologiesgroup.com/talon](https://raventechnologiesgroup.com/talon)), an
  outside debloater that goes further than NewGame+'s presets, can now be run from NewGame+:
  the Talon card on **Debloat & Optimize**, "Also run Talon" with **Debloat & optimize** in
  **After reset**, `ngplus talon` and `ngplus restore --talon`. You download and unzip Talon
  yourself; NewGame+ finds it (Downloads, Desktop, the backup folder) or you pick `Talon.exe`,
  and it checks the file says it's Talon. It runs unattended in the admin helper (no second
  admin prompt), after a restore point it can't run without, and its log shows in the job.
  NewGame+ can't undo Talon, and the preview says so first.
- What Talon does follows its own presets, from its folder: "Standard (No Visual Changes)", or
  "Standard" with Talon's look changes ticked. Talon's Windows Update step (feature updates
  delayed a year, drivers left out), wallpaper, browser and program installs and Group Policy
  are always off. The Xbox app and Game Bar are kept unless you untick that, and Edge is only
  removed if you tick it. The preview lists everything, including that Talon clears the
  taskbar pins. In After reset Talon runs first, so the apps and settings from the backup come
  back after it.

### Changed
- **A new look: Mono.** Graphite and white instead of green, on every screen, with amber kept
  for warnings.
- **A new logo and app icon**: a loop arrow around a plus, for starting again without losing
  your progress. The exe icon is now drawn from `assets/logo.svg` (`make_icon` example), so the
  two always match.
- **Home shows where you are and what's on your PC** instead of four big buttons:
  - **Your reset**: back up → reset Windows → restore, with the next step's button. Home knows
    Windows was reset when your Windows account is newer than the backup, and that you're done
    once a restore has finished since. "Get ready to reset" opens Ready to reset for the
    backup you already have.
  - **Last backup**: apps, game saves, folders and settings in it, its size and the free space
    on its drive. After a reset it looks for the backup on your drives.
  - **New since your fresh install**: the first few things PC Health found, each with its
    button (the preview still comes first), checked in the background when you have a
    snapshot.
  - **This PC**: Windows, graphics card, processor, profile and free space on the Windows
    drive.
  - The update notice sits next to the title.
- The sidebar shows how many things PC Health found.

### Fixed
- The **From an ISO** card showed the build of setup.exe, not of Windows:
  `Windows11_Client_x64_en-gb_26300_9457.iso` showed "build 26100",
  because its setup.exe is 10.0.26100.9445. NewGame+ now reads the build
  from the image itself, in the XML that `sources\install.wim` (or
  `install.esd`) carries in its header, with no DISM and no admin rights.
  The card shows that build, and the "older Windows, download Windows 11"
  check uses it too. If the image can't be read, setup.exe's version is
  used as before.
- In a 1024 px wide window (found in a Hyper-V VM test on 2026-12-15) some
  pages ran past the right edge of the window instead of wrapping:
  - **Before reset**: "Saved to E:\NewGamePlus · updates the backup from
    2 days ago" stayed on one line next to the drive list. Below 1200 px it
    now goes on its own line under the drive list, so the drive's name
    isn't cut short either.
  - **Ready to reset**: the three ways to reinstall need 3 × 240 px side
    by side. Below 1080 px *From an ISO* stays on the left and *Reset this
    PC* and *USB stick* stack on the right.
  - **Settings and about**: below 1200 px the second column (About,
    Built with) goes under the first.
  - **After reset**: a long backup folder picked with Browse now wraps.

  Wider windows look the same as before (checked pixel by pixel at
  1200 × 820 and 1240 × 860). A new test renders every screen and stage at
  widths from 1024 px up and fails if one is wider than the window, and
  the screenshots example takes a window size (`1024x768`).

## [0.18.1] - 2026-12-15

### Fixed
- **Reinstall from an ISO** didn't skip the Microsoft account: the setup of
  Windows 11 24H2 and later never reads the answer file NewGame+ puts in
  `C:\Windows\Panther\Unattend` when it is started with no options (its
  log: "Automation information not found"). NewGame+ now starts
  `setup.exe /Unattend:` with that file. Tested in a Hyper-V VM with the
  same setup as a real reinstall (10.0.26100.9445): no network, Microsoft
  account, license or privacy pages, and Windows signs in to the local
  account by itself. Tested end to end with the button too: NewGame+ was
  on the new desktop and opened on After reset, and Remove the old Windows
  then removed the new kind of `Windows.old` (only `Users` in it).
- Setup with the answer file installs Windows fresh, so it no longer shows
  "Change what to keep". The preview now walks through its pages instead:
  "I don't have a product key", the edition this PC has, and on "Select
  location to install Windows 11" the partition Windows is on now, named
  the way setup names it ("Disk 0 Partition 3"). The old user folders end
  up in `C:\Windows.old\Users`; other folders in `C:\` stay where they are.
- The ISO card said Windows asks for admin permission once; it asks twice
  (NewGame+, then setup). Its "Change what to keep → Nothing" hint now says
  it's only for plain Start setup.
- Remove the old Windows says that a Disk Cleanup window shows for a moment
  (Cancel in it keeps the old Windows, and the step says so).
- An empty `C:\ProgramData\NewGamePlus-setup` folder was left behind when
  there was no copy of NewGame+ to put on the desktop (Prepare USB and
  Reinstall from an ISO).

## [0.18.0] - 2026-12-14

### Added
- **Remove the old Windows** on *After reset* (and `ngplus restore --only
  ...,old-windows`): when `C:\Windows.old` holds your previous Windows,
  an extra choice, never ticked by itself, removes it at the end of the
  restore with Windows' own Disk Cleanup ("Previous Windows
  installation(s)"). It runs only if every step before it worked without
  warnings (an app that didn't install counts too), so the
  old Windows stays as a safety net when something didn't come back, and
  the preview says it can't be undone. Setup started from inside Windows
  always makes `Windows.old`, even with "Keep nothing"; Windows deletes it
  by itself after 10 days.

## [0.17.0] - 2026-12-14

### Added
- **Reinstall from an ISO** on *Ready to reset* (and `ngplus iso-setup`):
  Windows setup started from a mounted ISO inside Windows now also skips
  the Microsoft account, network and privacy screens, makes a local
  account with the name you pick, and opens NewGame+ at the first sign-in,
  like Prepare USB does for a setup USB. Until now that route never used
  the answer file, so setup asked for a Microsoft account. Microsoft's
  setup docs say `/unattend` doesn't apply when setup.exe is started from
  Windows, so NewGame+ puts the same answer file in
  `C:\Windows\Panther\Unattend` (one admin prompt; an answer file already
  there is renamed and put back on remove), copies itself to the backup
  drive for setup to find, and starts setup.exe with no options. You still
  choose what to keep in setup (pick Nothing; the old Windows goes to
  `C:\Windows.old`). **Remove the answer file** takes it away again if you
  change your mind before setup restarts the PC. Covered by tests; a full
  reinstall test in a virtual machine is still to come.
- *After reset* lists the apps you have to install yourself (the ones
  winget can't install) under Apps when you open a backup, with a link to
  the same list as a text file. Before, it only showed once, at the end of
  a restore, and otherwise lived in `apps\manual.txt` in the backup.

### Changed
- The list of apps to install yourself no longer shows "(Unknown)" for
  apps Windows has no version for.

## [0.16.0] - 2026-12-14

### Added
- Debloat & Optimize: "No promoted apps from the cloud" (Recommended) turns
  on the "Turn off cloud optimized content" policy, so Windows stops
  pinning Microsoft's promoted apps (WhatsApp, LinkedIn, Adobe Express and
  the like) to Start. Pins that are already there stay until unpinned.
- WhatsApp can be removed in Custom.

### Changed
- The Recommended preset now removes Outlook (new); it was Custom only.
- After reset installs apps behind the job's single admin prompt: winget
  runs in NewGame+'s admin helper, so installers no longer each ask for
  admin rights (20+ prompts on a big app list). Apps whose winget manifest
  forbids admin installs are installed normally instead. If the prompt is
  declined, installs go on the old way.
- "No mouse acceleration" and "No Sticky Keys pop-up from Shift" take
  effect at once; no restart needed any more. Dark mode switches the
  taskbar, Start and new windows at once; windows that were already open
  still need a sign-out to look right.

### Fixed
- On a fresh Windows, every app install could fail with "Data required by
  the source is missing" while winget was still setting itself up. NewGame+
  now updates winget's sources and tries once more.

## [0.15.0] - 2026-12-13

### Added
- Game saves of the Goldberg Steam emulator (`%APPDATA%\Goldberg SteamEmu
  Saves`) and its fork gbe_fork (`%APPDATA%\GSE Saves`) are backed up and
  restored. Ludusavi's game list doesn't cover these folders, so NewGame+
  copies them itself. Each game shows up in the game saves list with its
  name (looked up by Steam app ID in Ludusavi's list) and can be left out
  like any other. The emulator's own settings folder comes along too.
  When restoring, a file that differs on the new PC is kept as
  "… (before NewGame+)" before the backup copy goes in its place.

## [0.14.1] - 2026-12-13

### Fixed
- On a drive that is too full, the "Finish backup" step now stops with the
  others instead of copying NewGame+ there and saying "Backup ready".
- The free-space message no longer reads "on D::".
- A restore where some apps didn't install no longer says "Everything
  finished."; it says how many problems there were.
- The backup preview's subtitle said "Everything goes to Saved to …".
- The backup preview's free-space estimate includes the NewGame+ copy, like
  the backup itself.

### Checked
- v0.14.0 in the VM: free-space check on a nearly full drive (app preview
  and command line), "Retry 2 failed apps" after declining both installs
  (then both installed), one copy at a time, BitLocker check on unencrypted
  drives, and Windows Defender with the release exe.

## [0.14.0] - 2026-12-13

### Added
- **Free-space check**: before a backup or restore copies anything, NewGame+
  adds up what will be written to each drive (game saves, folders) and checks
  it against the free space, with some room to spare. The preview warns, and
  steps that don't fit stop before they start instead of failing halfway.
  Files already in the backup are not counted again.
- **BitLocker warning**: if the backup drive is encrypted with BitLocker, the
  Before reset preview and the Ready to reset page say so: after the reset the
  backup opens only with that drive's recovery key (or password), so save it
  first. Read from File Explorer, no admin rights needed.
- **Retry failed apps**: when some apps don't install, the finished restore
  shows "Retry N failed apps". It previews and installs just those apps.
- **One copy at a time**: opening NewGame+ while it's already open brings the
  open window to the front instead of starting a second copy that could run
  a job at the same time. After an update the new version waits for the old
  one to close.

### Fixed
- The temporary Ludusavi config made when the user folder changed
  (`%LOCALAPPDATA%\NewGamePlus\ludusavi-restore`) is removed after the restore
  and after its preview.

## [0.13.9] - 2026-12-13

### Fixed
- **Prepare USB**: the new account signs in by itself only the first time.
  Windows used to leave automatic sign-in switched on, so after you added a
  password, every start showed "The user name or password is incorrect".
  Sticks made with an older version still have this; make the stick again
  or run `Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name AutoAdminLogon -Value 0`
  in an admin PowerShell after the reset.

## [0.13.8] - 2026-12-13

### Fixed
- "Sign out and back in to see every change" is now a note under the
  result, not a red problem. A restore where everything worked no longer
  shows a warning. The command line prints it (and "restart Windows") as a
  note too.

## [0.13.7] - 2026-12-13

Found in a full reset test in a virtual machine (Prepare USB answer file,
new account name, offline).

### Fixed
- When NewGame+ runs from the desktop (where Prepare USB puts it), its
  settings file no longer shows up there as an icon; it goes to
  %LOCALAPPDATA%\NewGamePlus. A file left on the desktop by 0.13.4 to 0.13.6
  is moved there once.
- **Before reset**: the game save progress no longer shows more than the
  total (like "945 B of 111 B") for very small saves.

### Checked
- Prepare USB in a VM: setup asks only for the language, edition, disk,
  region and keyboard; NewGame+ lands on the new account's own desktop and
  opens on After reset by itself, also without internet.
- Restoring saves after the account name changed (tester → player): saves
  go to the new user folder; read-only files keep their flag.

## [0.13.6] - 2026-12-12

### Fixed
- **Folders, keep both**: a file on this PC is renamed to "… (before
  NewGame+)" only once the backup copy is ready next to it, one file at a
  time. Cancelling halfway no longer leaves renamed files with nothing in
  their place.
- **Folders**: read-only files no longer make the next backup fail, and
  their modified time and read-only flag are kept.
- Undo records, settings and other files NewGame+ writes are saved to a
  temp file first and then swapped in, so a crash or power cut can't leave
  a cut-off undo record.
- **Cancel** stops the installer winget started too (msiexec, setup
  programs), instead of waiting for it. Output lines from a program no
  longer mix halves of normal and error output.
- **After reset, apps**: "restart to finish" from winget counts as
  installed (with a reminder to restart), not as failed. An install that
  shows no progress for 45 minutes is stopped and the next app goes on.
- **Undo** puts registry values back with the type they had (expandable
  text, binary and others), instead of plain text. Older undo records
  that saved such a value as "<REG_BINARY>" leave it alone instead of
  writing that text.
- **Debloat & Optimize**: the Light and Recommended descriptions now match
  what each preset does (web search is turned off by Recommended).

## [0.13.5] - 2026-12-12

### Fixed
- Ticking or unticking a row in a list (apps, game saves, settings,
  folders) no longer jumps the list, or the page, back to the top.
  Before reset and After reset now update the rows in place instead of
  rebuilding every list.

## [0.13.4] - 2026-12-12

### Fixed
- **Before reset**: a backup that was cancelled or failed no longer moves on
  to "Ready to reset — your progress is saved". It goes back to the start so
  it can be run again.
- **After reset** uses the profile the backup was made with (Gaming, a
  custom one) on a fresh Windows, where no profile is picked yet. A profile
  picked on the new PC still wins.
- **Game saves** go to the new user folder when the Windows user name
  changed (for example a Microsoft account folder before, a local account
  after Prepare USB). Ludusavi gets a temporary settings copy with a restore
  redirect; your own Ludusavi settings are not changed.
- **Folders**: Documents, Pictures, Desktop, Music, Videos and Downloads are
  read from where Windows keeps them now (OneDrive folder backup, or moved to
  another drive), instead of an empty folder under the user folder.
- **Debloat & Optimize** stops before changing anything when Windows made no
  restore point (it went on before).
- **Re-link games**: an Epic `LauncherInstalled.dat` that starts with a byte
  order mark, or can't be read, is no longer replaced with an empty list.
  A re-link that fails halfway keeps its undo record, and undo waits until
  the Epic Games Launcher is closed.
- **Prepare USB** puts NewGame+ on the new account's own desktop instead of
  the shared Public desktop, so it can update itself. Account names ending
  in a period, and CON, NUL, COM1 and the like, are refused (Windows can't
  make them).
- A `tweaks.toml` placed next to the exe is refused if it touches anything on
  the "Never do" list (Windows Update, Defender, UAC, the page file, CPU
  mitigations).
- A crash with user or folder names that have letters like ä or ņ, and
  PowerShell commands with curly quotes (’) in a path.

## [0.13.3] - 2026-12-11

### Fixed
- **Apps** said "winget is missing or too old" even with winget installed,
  when the user PATH was saved without `%USERPROFILE%` being expanded (some
  installers do this). NewGame+ now finds winget in
  `%LOCALAPPDATA%\Microsoft\WindowsApps` when PATH can't.

## [0.13.2] - 2026-12-01

### Changed
- **Before reset**: the apps, game saves and settings lists have **All**
  and **None** buttons, and a long list (like 80 games) scrolls inside its
  own box, so the other cards stay in view.
- Less to read at once: an unticked row just says "left out"; the card
  explains once what that means. The name chips hide while the full list is
  open, and each warning on a card gets its own line.

## [0.13.1] - 2026-12-01

### Added
- **Settings** has an **Update** button next to **Check now** when a newer
  version is found, so you don't have to go back to Home to update. The
  download progress shows there too.

## [0.13.0] - 2026-12-01

### Added
- **Before reset** lets you pick single apps, game saves and settings, not
  just whole cards. Click **Choose what to keep** on a card and untick what
  you don't want backed up. NewGame+ remembers your choice for the next
  backup.
- Unticking something shows a warning right there, so nothing is left out
  by accident: an app won't be reinstalled, a game save is lost in the
  reset (unless the game keeps it online), a setting stays off, a folder is
  wiped. The card and the preview list what was left out.

## [0.12.1] - 2026-11-30

Found in a full reset test in a virtual machine (backup, clean reinstall
from USB settings, After reset).

### Fixed
- **After reset** works when winget isn't ready yet. Right after a clean
  install, the Microsoft Store registers winget in the background, which can
  take a while; NewGame+ now asks Windows to register it straight away
  instead of saying winget is missing.
- Epic games on a second drive are re-linked even when that drive got a new
  letter after the reinstall (for example G: became D:). NewGame+ finds the
  same folder on the other drives and points Epic's records at it.
- **Before reset** no longer offers a CD/DVD drive (such as the Windows
  install disc) as the backup drive.
- Microsoft Edge, Edge WebView2, OneDrive and .NET Native frameworks are no
  longer saved as apps to reinstall; Windows 11 already has them. Backups
  made with older versions are cleaned up the same way when read.
- "Microsoft Windows Application Compatibility…" no longer shows up as an
  app to install by hand (winget cuts its name short).
- The "Your old Windows is still in C:\Windows.old" notice no longer shows
  after a clean install that left an empty `Windows.old` folder.
- `desktop.ini` and `Thumbs.db` are no longer backed up with folders, so
  restoring Documents or Pictures no longer reports them as "1 file differs".

## [0.12.0] - 2026-11-30

### Changed
- A job asks Windows for admin permission **once**. Before, Debloat &
  Optimize could ask up to three times (restore point, apps for new users,
  settings). The admin helper now stays for the whole job and talks to
  NewGame+ over a private named pipe; each side checks that the other is
  the right process, and the helper exits when the job ends. If the prompt
  is declined, the job doesn't ask again.
- The window fits small screens (1024×768, or large display scaling): it
  opens as big as the free part of the screen instead of running off it.
- **Drivers** says when looking at the hardware takes long (the first time
  after Windows is installed it can take a few minutes).

### Fixed
- Pages taller than the window scroll again. Before, the bottom of a long
  page (such as the **Preview** and **Apply** buttons in Debloat &
  Optimize on a small screen) was cut off with no way to reach it.
- Long setting names (like `DisableTailoredExperiencesWithDiagnosticData`)
  wrap instead of pushing the columns past the edge of the window, and
  names that wrap onto two lines no longer overlap the line below.
- The job log lists the settings that needed admin when they are undone,
  and no longer says "applied apply ..." when they are applied.
- Log lines in a terminal no longer show colour codes as text (`←[2m...`)
  in consoles without colour support or when saved to a file.

## [0.11.2] - 2026-11-30

### Fixed
- **Debloat & Optimize**: *No tailored experiences* and *Turn off Recall
  snapshots* (and *No search box suggestions* in Settings) failed with
  "Access is denied" on a normal account. They are policies in your own
  part of the registry, which Windows only lets admins change, so they now
  go through the admin prompt like the others. If someone else's admin
  account answers the prompt, they are refused instead of being set for
  that account. Found by testing on a fresh Windows 11 install in a VM.
- **Undo** of removed apps right after a fresh install: when winget isn't
  there yet, the preview says so and nothing is taken off the list, so a
  later undo can still put the apps back.
- **Undo** no longer waits forever when the Microsoft Store's install queue
  gets stuck: a reinstall that shows no progress for 20 minutes is stopped,
  and the app stays on the list for the next undo.
- **Drivers**: a virtual machine was shown as a Microsoft Surface and got
  the Surface driver page. Virtual machines (Hyper-V, VMware, VirtualBox,
  KVM, QEMU) now get no PC or motherboard page.

## [0.11.1] - 2026-11-30

### Fixed
- **Prepare USB** did nothing on current Windows 11 setup: the answer file
  had no `windowsPE` section, so setup ignored it and showed every screen.
  It now accepts the license in that first part, and the rest runs.
  Found by installing Windows 11 Home (build 26300) in a Hyper-V VM.
- Opening NewGame+ at the first sign-in now starts it instead of running
  it, so the desktop doesn't wait for NewGame+ to close.

### Changed
- **Prepare USB** asks for a Windows account name. The answer file makes
  that local account with no password and signs in to it once by itself,
  because setup now stops at the account step when the Microsoft account
  screens are hidden and no account is given, and gives up if nobody signs
  in after it. Add a password afterwards in
  *Settings → Accounts → Sign-in options*. The name is the only thing you
  type that goes on the stick. `ngplus usb --account NAME` (default: your
  current user name).

## [0.11.0] - 2026-11-30

### Added
- **Driver apps**: the Drivers screen has an **Install** button for the
  NVIDIA app (Microsoft Store) and Intel Driver & Support Assistant
  (winget), with a preview first; the app then installs the drivers. After
  reset installs them too when they fit the PC. AMD Software: Adrenalin
  Edition isn't in winget, so AMD stays a link. `ngplus drivers --install`.
- **Weekly health check** (opt-in, PC Health → *Weekly check*, or
  `ngplus health --weekly on|off`): a scheduled task for your user runs
  every Sunday, or at the next chance if the PC was off. It only reads, and
  opens NewGame+ on PC Health only when something new shows up, once per
  finding. Turning it off removes the task. The task itself never shows up
  as a new scheduled task.
- **Community profiles** in `profiles/community` (Streaming, Minimal), with
  rules for sharing one, and a **Community profiles** link in Settings.
- `ngplus profile check <file>` finds unknown settings, apps and presets,
  and folder paths that only fit one PC. Importing a profile mentions them.
  Every built-in and community profile is checked by the tests.
- Two settings: **No mouse acceleration** ("Enhance pointer precision" off)
  and **No Sticky Keys pop-up from Shift**. Both take effect after signing
  in again and can be undone exactly.

## [0.10.0] - 2026-11-30

### Added
- **Game folders**: games installed on other drives don't need
  downloading again after a reset. With *Game saves*, the backup remembers
  Steam library folders (and the games in them), Epic Games installs and
  GOG GALAXY games that are not on the Windows drive.
- After reset re-links Epic games by itself: their install records are put
  back, so Epic shows them as installed and only checks the files. It never
  overwrites a record that is already there, and waits if the Epic Games
  Launcher is running.
- Steam, GOG GALAXY, the EA app, Ubisoft Connect and Battle.net get exact
  steps in the *Do these yourself* list, with the folder to pick
  (`data/launchers.toml`).
- `ngplus launchers` shows what was found; `ngplus launchers --undo` makes
  Epic forget the games NewGame+ re-linked (their files stay).

## [0.9.0] - 2026-11-30

### Added
- **Prepare USB** on *Ready to reset* (and `ngplus usb`): adds an
  `Autounattend.xml` and a copy of NewGame+ to a Windows setup USB made
  with the Media Creation Tool. Setup then skips the license, Microsoft
  account and privacy screens, copies NewGame+ to the desktop and opens it
  on After reset at the first sign-in. You still choose the disk and create
  a local account; no password or anything personal is stored on the stick.
  An answer file that is already there is renamed, never overwritten, and
  **Remove from USB** puts the stick back as it was. The answer file lives
  in `data/autounattend.xml`.
- `ngplus health --fix-all` turns off everything new that PC Health can fix
  (startup entries, services to Manual, scheduled tasks), like clicking each
  Disable button. Undo with `ngplus health --undo-all`.

### Changed
- Cleanup says how many files were in use and left alone, instead of only
  showing less space freed than expected.

## [0.8.1] - 2026-11-30

### Fixed
- `ngplus.exe` didn't start on a fresh Windows ("VCRUNTIME140.dll was not
  found"). The C runtime is now built into the exe, so it needs nothing
  installed first.
- Windows' own framework packages (App Installer, VCLibs, Windows App
  Runtime, UI.Xaml) are no longer saved as apps to reinstall.
- Drivers: a nameless copy of the graphics card, shown in some virtual
  machines, no longer adds an empty name to the list.

## [0.8.0] - 2026-11-29

### Added
- **Updates from inside the app.** At startup (at most once a day, on a
  worker thread, silent when offline) NewGame+ asks GitHub for a newer
  release. A banner on Home offers it; **What's new** shows the notes.
  **Update** downloads `ngplus.exe` and its `.sha256`, checks the checksum,
  replaces the exe and restarts on the same screen. If anything fails, the
  current exe is left alone. The button is disabled while a job runs.
- **Settings and about** screen (click the profile card or *About* in the
  sidebar): update options (check at startup, include pre-releases, Check
  now), the profiles with **Use**, **Import…** and **Export…**, links to the
  source, releases, issues and log files, and credits for Slint, Ludusavi,
  winget, the Inter and Space Grotesk fonts and Rust.
- App icon in the exe, the taskbar and Explorer.
- Command line: `ngplus update [--check]` and
  `ngplus profile list|use|import|export`.

### Changed
- Importing a profile never overwrites one with the same name; the copy
  gets a number.

## [0.7.0] - 2026-11-29

### Added
- **PC Health** screen. It compares the PC with a snapshot and lists the
  startup apps, automatic services, scheduled tasks and programs that were
  added since, plus removed apps that Windows Update brought back and
  optimizations that were turned off again.
- One-click fixes, each with a preview first and an exact undo from the
  **History** card: **Disable** a startup entry (the registry value is kept
  in `%LOCALAPPDATA%\NewGamePlus\health-changes.toml` and put back exactly),
  **Set to Manual** for a service, **Disable** for a scheduled task,
  **Remove again** for apps that came back and **Re-apply** for
  optimizations. Startup folder shortcuts and programs are only opened,
  never touched. Services that keep Windows updated and safe (Windows
  Update, Defender, Firewall ...) are never offered (`data/health.toml`).
- **Cleanup** of temp files (older than a day) and the DirectX, NVIDIA, AMD
  and Intel shader caches, with sizes shown first. Only files are deleted,
  never the folders, and files in use are skipped.
- The Windows drive's free space, with a warning when it's low.
- After reset ends with **Take a health snapshot**, so PC Health measures
  from the fresh install. Snapshots are kept in
  `%LOCALAPPDATA%\NewGamePlus\snapshots`.
- The Home cards show when the first snapshot was taken and what PC Health
  found.
- `ngplus health` (read-only report), `--snapshot`, `--clean` and
  `--undo-all`.

## [0.6.0] - 2026-11-29

### Added
- **Drivers** screen (new sidebar item): shows the graphics cards,
  processor, motherboard and PC model, and the right download pages to open:
  Windows Update first, then the NVIDIA app, AMD Adrenalin or Intel Driver &
  Support Assistant, AMD or Intel chipset drivers, and the motherboard or PC
  maker's support page with the model to search for. NewGame+ only opens
  the pages; it never installs drivers itself.
- Graphics cards still on Windows' basic display driver are flagged, so the
  missing driver is the first thing to fix after a reset.
- After reset lists the driver pages at the end, in the "do these yourself"
  list, with links (the new **Driver suggestions** card).
- `ngplus drivers` prints the hardware and the pages on the command line.
- The pages live in `data/drivers.toml`, so they're easy to fix when a maker
  moves them.

## [0.5.0] - 2026-11-29

### Added
- **Debloat & Optimize** screen with three presets. **Light** turns off the
  advertising ID, tailored experiences, feedback requests and optional
  diagnostic data. **Recommended** adds web results in Search off, Recall
  snapshots off (24H2 and later), the High performance power plan on desktops
  and removing preinstalled apps such as News, Weather, Copilot, Clipchamp
  and Solitaire. **Custom** lets you tick everything yourself and also offers
  "no apps in the background", the DiagTrack telemetry service and a few more
  apps (Teams, new Outlook, Sticky Notes ...).
- Every row shows what will change on this PC (current → new). Things that
  are already on, or don't apply to this Windows build or to laptops, are
  greyed out.
- A System Restore point is made first (System Restore is turned on for C:
  if it's off). If that fails, nothing else runs.
- Apps are removed for you and for new user accounts. The Store, App
  Installer (winget), Windows Security, frameworks and the Xbox parts games
  need are protected and can never be removed (`data/debloat.toml`).
- **Undo all** puts every optimization back and reinstalls removed apps from
  the Microsoft Store with winget. Settings you carried over with After reset
  are kept. Removed apps are recorded in
  `%LOCALAPPDATA%\NewGamePlus\apps-removed.toml`.
- After reset now ends with Debloat & Optimize, with the preset picker on
  its card. The profile's `[optimize]` section (`preset`, `add`, `remove`,
  `keep_apps`) is used.
- Command line: `ngplus optimize [--preset light|recommended|custom]
  [--undo-all]` and `ngplus restore --preset ...`.
- Settings can now also switch the power plan and change a service's start
  mode, each with exact undo.

### Changed
- The restore point in After reset runs right before Debloat & Optimize, so
  if it fails only that part is skipped.

### Fixed
- When applying a setting failed, its undo record could be dropped even if
  it was recorded earlier.
- The Windows disk was not found on PCs with one disk (Ready to reset).

## [0.4.0] - 2026-11-29

### Added
- **Folders**: back up the profile's folders (Documents and Pictures by
  default) plus any you add with **Add folder**. Sizes are shown before the
  backup, exclude patterns are respected, OneDrive online-only files are
  skipped (they would be downloaded), and a second backup only copies what
  changed. Paths are saved as `%USERPROFILE%\...`, so they work for a new
  user name.
- Restoring folders never deletes anything. Files that are already there and
  different are left alone, or, with **keep both** (`--replace-existing`),
  the file on the PC is renamed to `name (before NewGame+).ext` first.
- **Settings**: dark mode, file extensions, hidden files, File Explorer opening
  This PC, the classic right-click menu, taskbar alignment, the Task view
  button and Start menu web suggestions (`data/tweaks.toml`). The backup notes
  which ones are on; After reset turns them on again, together with the
  profile's list.
- Every setting can be undone exactly: the old values (and registry keys that
  didn't exist) are recorded in `%LOCALAPPDATA%\NewGamePlus\tweaks-applied.toml`.
  `ngplus undo --all` (or `undo <ids>`) puts them back, with a preview first.
- Settings that need admin rights ask Windows once (UAC) for the whole batch.
- **Ready to reset** screen after a backup: finds Windows ISOs on your drives,
  mounts one read-only and starts Windows setup; or opens *Reset this PC*; or
  explains the USB route. It shows the drive Windows is on, so the right one
  is picked in setup, and warns about *Delete files from all drives*.
- After reset mentions `C:\Windows.old` when the old install is still there.

### Changed
- The gaming profile no longer lists a taskbar "End task" setting; there is no
  Microsoft documentation for it yet.

## [0.3.0] - 2026-11-29

### Added
- **Game saves** with [Ludusavi](https://github.com/mtkennerly/ludusavi):
  Before reset lists the games it found (with total size) and backs their
  saves up to `<backup>\saves`, with a `games.txt` list. After reset puts
  them back where each game expects them.
- Ludusavi is found next to `ngplus.exe`, in the backup's `tools\` folder, on
  PATH or in winget's folders. When it's missing, the preview says so and it
  is downloaded with winget when the job starts. A copy is kept in the backup,
  so restoring saves works before winget is ready.
- People who already use Ludusavi keep their own Ludusavi settings; everyone
  else gets a private one in `%LOCALAPPDATA%\NewGamePlus\ludusavi`.
- The restore preview warns when a game already has saves on this PC that
  would be replaced.

### Changed
- Category cards show as many app and game names as fit, instead of
  stretching the window.

## [0.2.0] - 2026-11-29

### Added
- **Before reset**: pick a backup drive (never the Windows drive), see what was
  found, preview, then back up. The backup goes to `<drive>\NewGamePlus`.
- **Apps backup** with winget: saves `winget export` output, an app list with
  names, and `manual.txt` with programs winget can't reinstall. Runtimes,
  drivers and other noise are left off that list (`data/apps.toml`).
- Common apps that winget fails to match (for example per-user installs of
  Discord or Steam) are saved with their known winget ID.
- **After reset**: finds `NewGamePlus` folders on all drives (or browse to
  one), choose which apps to reinstall, preview, then restore. Apps that are
  already installed are skipped; failures go on the "install by hand" list.
- The backup keeps a copy of `ngplus.exe`, so it can run straight from the drive.
- Progress screen with per-step status, a live log, time estimate and Cancel.
- Command line: `ngplus backup` and `ngplus restore` with `--preview`,
  `--only` and `--yes`.
- Profiles (`profiles/default.toml`, `profiles/gaming.toml`): extra apps to
  install, apps to skip, folders, tweaks and the optimize preset.
- Every job is logged to the backup's `logs\` folder and to
  `%LOCALAPPDATA%\NewGamePlus\logs`.
- Release workflow: tagged builds publish `ngplus.exe` with a SHA-256 checksum.

## [0.1.0] - 2026-11-29

Project skeleton (not released).

### Added
- Cargo workspace with `ngplus-core` (logic, no UI) and `ngplus` (Slint app).
- App window with a sidebar, the Home screen and placeholder screens for
  Before reset, After reset, Debloat & Optimize and PC Health.
- Logging to the console and to `%LOCALAPPDATA%\NewGamePlus\logs`.
- Windows manifest: runs as the normal user, per-monitor DPI aware, long paths.
- UI navigation tests using Slint's headless testing backend.
- CI on Windows: format check, clippy, tests and release build.

[Unreleased]: https://github.com/Rihardo3212/NGplus/compare/v0.24.0...HEAD
[0.24.0]: https://github.com/Rihardo3212/NGplus/compare/v0.23.2...v0.24.0
[0.23.2]: https://github.com/Rihardo3212/NGplus/compare/v0.23.1...v0.23.2
[0.23.1]: https://github.com/Rihardo3212/NGplus/compare/v0.23.0...v0.23.1
[0.23.0]: https://github.com/Rihardo3212/NGplus/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/Rihardo3212/NGplus/compare/v0.21.3...v0.22.0
[0.21.3]: https://github.com/Rihardo3212/NGplus/compare/v0.21.2...v0.21.3
[0.21.2]: https://github.com/Rihardo3212/NGplus/compare/v0.21.1...v0.21.2
[0.21.1]: https://github.com/Rihardo3212/NGplus/compare/v0.21.0...v0.21.1
[0.21.0]: https://github.com/Rihardo3212/NGplus/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/Rihardo3212/NGplus/compare/v0.19.1...v0.20.0
[0.19.1]: https://github.com/Rihardo3212/NGplus/compare/v0.19.0...v0.19.1
[0.19.0]: https://github.com/Rihardo3212/NGplus/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/Rihardo3212/NGplus/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/Rihardo3212/NGplus/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/Rihardo3212/NGplus/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/Rihardo3212/NGplus/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/Rihardo3212/NGplus/compare/v0.14.1...v0.15.0
[0.14.1]: https://github.com/Rihardo3212/NGplus/compare/v0.14.0...v0.14.1
[0.14.0]: https://github.com/Rihardo3212/NGplus/compare/v0.13.9...v0.14.0
[0.13.9]: https://github.com/Rihardo3212/NGplus/compare/v0.13.8...v0.13.9
[0.13.8]: https://github.com/Rihardo3212/NGplus/compare/v0.13.7...v0.13.8
[0.13.7]: https://github.com/Rihardo3212/NGplus/compare/v0.13.6...v0.13.7
[0.13.6]: https://github.com/Rihardo3212/NGplus/compare/v0.13.5...v0.13.6
[0.13.5]: https://github.com/Rihardo3212/NGplus/compare/v0.13.4...v0.13.5
[0.13.4]: https://github.com/Rihardo3212/NGplus/compare/v0.13.3...v0.13.4
[0.13.3]: https://github.com/Rihardo3212/NGplus/compare/v0.13.2...v0.13.3
[0.13.2]: https://github.com/Rihardo3212/NGplus/compare/v0.13.1...v0.13.2
[0.13.1]: https://github.com/Rihardo3212/NGplus/compare/v0.13.0...v0.13.1
[0.13.0]: https://github.com/Rihardo3212/NGplus/compare/v0.12.1...v0.13.0
[0.12.1]: https://github.com/Rihardo3212/NGplus/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/Rihardo3212/NGplus/compare/v0.11.2...v0.12.0
[0.11.2]: https://github.com/Rihardo3212/NGplus/compare/v0.11.1...v0.11.2
[0.11.1]: https://github.com/Rihardo3212/NGplus/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/Rihardo3212/NGplus/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/Rihardo3212/NGplus/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/Rihardo3212/NGplus/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/Rihardo3212/NGplus/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/Rihardo3212/NGplus/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/Rihardo3212/NGplus/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Rihardo3212/NGplus/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Rihardo3212/NGplus/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/Rihardo3212/NGplus/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Rihardo3212/NGplus/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Rihardo3212/NGplus/releases/tag/v0.2.0
