# Testing in a Hyper-V virtual machine

Windows Sandbox ([tools/sandbox](../sandbox/README.md)) covers almost
everything, but it has no Microsoft Store apps, so **removing preinstalled
apps** in Debloat & Optimize can only be tested on a normal Windows install.
A Hyper-V VM is the easiest way.

## One-time setup

1. Hyper-V needs Windows 11 Pro, Enterprise or Education. Turn it on in an
   admin PowerShell and restart:

   ```powershell
   Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V -All
   ```

2. Download a Windows 11 ISO from
   [Microsoft](https://www.microsoft.com/software-download/windows11)
   ("Download Windows 11 Disk Image (ISO)").
3. Create the VM (admin PowerShell, in this repo):

   ```powershell
   .\tools\vm\New-NGplusVM.ps1 -Iso "$HOME\Downloads\Win11_English_x64.iso"
   ```

   It makes a Generation 2 VM with Secure Boot and a virtual TPM, 4 GB of
   memory and a disk that grows up to 64 GB (about 20 GB after install).
4. Start it in Hyper-V Manager, install Windows, and make a checkpoint named
   **fresh** once the desktop shows. Revert to it before each test.

## Test app removal

1. Get `ngplus.exe` into the VM (Releases page, or paste it in an Enhanced
   session).
2. Check which apps are there: `Get-AppxPackage | Select Name` and
   `Get-AppxProvisionedPackage -Online | Select DisplayName`.
3. Open **Debloat & Optimize**, pick **Recommended**, **Preview**, then
   apply. The removable apps that are installed (News, Weather, Solitaire,
   Clipchamp ...) are listed. Windows asks for admin permission once for
   the whole job (restore point, removing the apps for new users, and the
   settings).
4. Check that they are gone for this user and for new users (run both
   commands from step 2 again), and that the Store, App Installer and
   Windows Security are still there.
5. **Undo all**: the removed apps come back from the Store with winget.
   This needs the network and can take a few minutes (the first app took
   about 8 minutes on a fresh install). Right after setup, winget can be
   missing for a while; the undo preview then says so.
6. Revert to the **fresh** checkpoint.

The command line does the same:

```powershell
.\ngplus.exe optimize --preset recommended --preview
.\ngplus.exe optimize --preset recommended
.\ngplus.exe optimize --undo-all
```

## Test Talon

Talon changes a lot and NewGame+ can't undo it, so test it only in the VM.

1. In the VM, get Talon's zip from <https://raventechnologiesgroup.com/talon>
   and unzip all of it into `Downloads` (keep the `presets` folder next to
   `Talon.exe`). The free edition is offered as a one-line install script
   (`irm ... | iex`); **don't run it**: it adds a Windows Security exclusion
   for its folder. Use the zip it downloads, and check its SHA-256 against
   the one in the script. If Windows Security quarantines Talon, NewGame+
   must say that Windows Security blocked it, and not change anything; don't
   add an exclusion.
2. Open **Debloat & Optimize**. The Talon card must show "Talon
   <version> · ...\Talon.exe". Leave the options as they are (look
   changes off, Xbox app and Game Bar kept, Edge kept).
3. **Preview Talon**: the preview starts with "Outside tool: NewGame+ can't
   undo it", lists the restore point, and says Windows Update settings are
   left alone. **Run Talon now**: one admin prompt. The progress line and the
   job log show Talon's own messages ("Talon: ..."). It took about 3 minutes
   in the VM (2026.9.26.18); the preview allows for 10 to 30.
4. Check that:
   - a restore point "NewGame+ before optimizing" is there
     (`Get-ComputerRestorePoint`),
   - OneDrive is gone, the Xbox app (`Get-AppxPackage *GamingApp*`) and
     Game Bar (`Get-AppxPackage *XboxGamingOverlay*`) are still there, and
     Edge is still there,
   - nothing changed under
     `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate` (Talon's
     update step was off),
   - the right-click menu and taskbar alignment are as before (no look
     changes; the taskbar pins are cleared, as the preview says),
   - `HKLM\Software\RavenTechnologiesGroup\Talon` has `Version` and
     `DebloatRanUtc` (Talon finished), and `talon.log` next to `Talon.exe`
     has no errors.
5. Revert to **fresh**. With a backup on a second disk, run **After
   reset** with "Also run Talon" ticked under Debloat & optimize: "Run
   Talon" must be the first step, before Reinstall apps, under the same
   one admin prompt.
6. Revert to **fresh**.

The command line does the same:

```powershell
.\ngplus.exe talon --preview
.\ngplus.exe talon
.\ngplus.exe restore --talon --preview
```

## Test Prepare USB

Hyper-V can't pass a USB stick to a VM, but Windows setup also reads
`Autounattend.xml` from a CD/DVD, so the answer file can be tested with a
second DVD drive:

1. Build the ISO (no admin needed). It holds the same files **Prepare USB**
   writes to a stick:

   ```powershell
   .\tools\vm\New-AnswerIso.ps1
   ```

2. Make a new VM (or one without Windows yet) with `New-NGplusVM.ps1`, then
   in an admin PowerShell add the ISO as a second DVD drive:

   ```powershell
   Add-VMDvdDrive -VMName NewGamePlus-Test -Path "$env:TEMP\NewGamePlus-answer.iso"
   ```

3. Install Windows. Check that:
   - setup still asks for the language, edition and **the disk** (nothing is
     wiped by itself), and after the restarts for the region and keyboard,
   - there is no license page, no Microsoft account sign-in, no account
     page and no privacy ("Express settings") page; setup signs in to the
     local account from the ISO (`tester` by default, `-Account` changes it)
     without a password,
   - `NewGame+.exe` is on the desktop and NewGame+ opens on **After reset**
     right after the first sign-in,
   - it opens only once (not again after a restart).

   If none of this happens, look in `C:\Windows\Panther\setupact.log` for
   `UnattendSearch`. Setup only keeps an answer file it finds on the stick
   when the file has a `windowsPE` pass; without one it logs "does not meet
   criteria" and the later passes never run. If the license page shows,
   check that the answer ISO is really in: Shift+F10 in setup, then
   `diskpart` and `list volume` should show `NGPLUS`. After rebuilding the
   ISO, Hyper-V can list its path while the drive says "No Media"; set the
   drive's path again.

## Test Reinstall from an ISO

This is the route where Windows setup runs from a mounted ISO *inside*
Windows (the "From an ISO" card on **Ready to reset**). NewGame+ puts the
answer file in `C:\Windows\Panther\Unattend\Unattend.xml`, copies itself
to the backup drive and starts `setup.exe /Unattend:` with that file.
Run it inside the VM only; never on your own PC.

Setup started with no options never reads that folder (Windows 11 24H2 and
later; found on a real reinstall and confirmed in this VM on 2026-12-14
with SetupHost 10.0.26100.9445), so the `/Unattend:` option is what makes
it work. With it setup runs as a clean install: there is no "Change what
to keep" page.

1. Start from the **fresh** checkpoint, with the VM off. In an admin
   PowerShell on the host, make a second disk to act as the backup drive,
   with the Windows ISO *file* and `ngplus.exe` on it (the ISO card works
   with an `.iso` file, which it mounts itself), then give it to the VM:

   ```powershell
   $vhd = "$env:PUBLIC\Documents\NGplus-backup.vhdx"
   New-VHD -Path $vhd -SizeBytes 20GB -Dynamic | Out-Null
   $disk = Mount-VHD -Path $vhd -Passthru | Initialize-Disk -PartitionStyle GPT -PassThru
   $vol = $disk | New-Partition -UseMaximumSize -AssignDriveLetter | Format-Volume -FileSystem NTFS -NewFileSystemLabel Backup
   Copy-Item "$HOME\Downloads\Win11_English_x64.iso", .\target\release\ngplus.exe "$($vol.DriveLetter):\"
   Dismount-VHD -Path $vhd
   Add-VMHardDiskDrive -VMName NewGamePlus-Test -Path $vhd
   ```

   In the VM the disk shows up as `D:` (if not, give it that letter in
   Disk Management).
2. Run `D:\ngplus.exe` and a small **Before reset** backup to `D:` (one
   folder is enough) so it ends on **Ready to reset**. The ISO card finds
   the ISO on `D:`.
3. Type an account name (e.g. `tester`) and click **Reinstall from an
   ISO…**. Check the preview: it lists
   `C:\Windows\Panther\Unattend\Unattend.xml` (admin),
   `D:\NewGamePlus-setup\ngplus.exe`, starting
   `setup.exe /Unattend:C:\Windows\Panther\Unattend\Unattend.xml`, and
   which partition to pick in setup (e.g. "Disk 0 Partition 3", the one
   `C:` is on). Nothing is written yet
   (`Test-Path C:\Windows\Panther\Unattend` is `False`).
4. **Start setup**: Windows asks for admin permission twice (NewGame+,
   then setup.exe), then setup
   opens. Optional first: close setup, check **Remove the answer file**
   takes the file and `D:\NewGamePlus-setup` away again, then start over.
5. In setup: language, keyboard, **I don't have a product key**, the
   edition, then on **Select location to install Windows 11** the
   partition `C:` is on (it can't be deleted while in use; don't delete or
   format anything). There is no license page and no "Change what to keep"
   page.
6. **Offline run** (the user's real reset hit "Oops, you've lost internet
   connection"): before setup restarts the VM, disconnect its network
   (Hyper-V Manager > Settings > Network Adapter > Virtual switch: Not
   connected, or `Disconnect-VMNetworkAdapter -VMName NewGamePlus-Test`).
   Do the test once offline and once online (revert to **fresh** between).
7. Check that:
   - OOBE shows no network page, no Microsoft account sign-in, no account
     page and no privacy ("Express settings") page, offline as well as
     online,
   - Windows signs in to `tester` by itself without a password, only once,
   - `NewGame+.exe` is on the desktop and NewGame+ opens on **After
     reset**,
   - `C:\Windows.old\Users` holds the old user folders (the old Windows
     itself isn't kept), folders in the root of `C:` stayed where they
     were, and `D:` still has the backup,
   - `C:\ProgramData\NewGamePlus-setup` is gone (also when NewGame+ was run
     from `C:`, so there was no copy to move).

   If OOBE still asks for an account, look in
   `C:\$WINDOWS.~BT\Sources\Panther\setupact.log` (if still there) and
   `C:\Windows\Panther\setupact.log` for `CmdLine` (it must list
   `/Unattend:`), `UnattendFindAnswerFile` and `UnattendSearchExplicitPath`,
   and check whether the new `C:\Windows\Panther\unattend.xml` is
   NewGame+'s. These logs keep older installs' lines at the top, so look at
   the last matches. "SetupHost: Automation information not found" shows up
   even when the answer file was used.
8. **Remove the old Windows.** On **After reset** the choice shows up last,
   unticked. First make the restore fail on purpose: tick it, and make a
   step fail (for example, Hyper-V Manager > Settings > Network Adapter >
   Not connected, so the app installs fail). The last step must say it was
   skipped, and `C:\Windows.old` must still be there. Then connect the
   network and run the restore again with it ticked: it runs last, under
   the job's one admin prompt. Afterwards `C:\Windows.old` is gone, and
   `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches\Previous Installations`
   has no `StateFlags6578` value left.

The command line does the same:

```powershell
.\ngplus.exe iso-setup --account tester --copy-to D: --preview
.\ngplus.exe iso-setup --account tester --copy-to D:
.\ngplus.exe iso-setup --remove --copy-to D:
```
