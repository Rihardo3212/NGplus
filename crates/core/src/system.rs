//! Facts about the running Windows: version, build, drives.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::process;

/// Windows version info read from the registry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsVersion {
    /// "Windows 11 Pro"
    pub name: String,
    /// "25H2"
    pub display_version: String,
    /// 26200
    pub build: u32,
    /// Update build revision, e.g. 7171
    pub ubr: u32,
    /// "Professional", "Core" (Home), "Enterprise" ...
    pub edition: String,
}

impl WindowsVersion {
    /// "Windows 11 Pro 25H2 (build 26200.7171)"
    pub fn describe(&self) -> String {
        format!(
            "{} {} (build {}.{})",
            self.name, self.display_version, self.build, self.ubr
        )
        .replace("  ", " ")
    }

    /// Home editions can't turn telemetry below "Required" with policies
    /// and have no Group Policy.
    pub fn is_home(&self) -> bool {
        self.edition.eq_ignore_ascii_case("Core") || self.name.contains("Home")
    }
}

/// Reads the Windows version. Never fails: unknown fields stay empty.
pub fn windows_version() -> WindowsVersion {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        else {
            return WindowsVersion::default();
        };
        let build: u32 = key
            .get_value::<String, _>("CurrentBuildNumber")
            .ok()
            .and_then(|b| b.parse().ok())
            .unwrap_or(0);
        let mut name: String = key.get_value("ProductName").unwrap_or_default();
        // ProductName still says "Windows 10" on Windows 11.
        if build >= 22000 {
            name = name.replace("Windows 10", "Windows 11");
        }
        WindowsVersion {
            name,
            display_version: key.get_value("DisplayVersion").unwrap_or_default(),
            build,
            ubr: key.get_value::<u32, _>("UBR").unwrap_or(0),
            edition: key.get_value("EditionID").unwrap_or_default(),
        }
    }
    #[cfg(not(windows))]
    {
        WindowsVersion::default()
    }
}

/// When the signed-in user's Windows account folder (`%USERPROFILE%`) was
/// made. A clean reset or a new install makes a new one; Windows updates,
/// even big feature updates, keep it.
pub fn account_created() -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let home = std::env::var_os("USERPROFILE").filter(|h| !h.is_empty())?;
    let created = std::fs::metadata(home).ok()?.created().ok()?;
    Some(chrono::DateTime::<chrono::Local>::from(created).fixed_offset())
}

/// This PC's name.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

/// A drive letter and what's on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    /// "D:"
    pub letter: String,
    pub label: String,
    pub kind: DriveKind,
    pub size: u64,
    pub free: u64,
    pub file_system: String,
    /// True for the drive Windows is installed on.
    pub is_windows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveKind {
    Local,
    Removable,
    Network,
    Other,
}

impl Drive {
    /// "D: Games · 1.8 TB · 1.2 TB free"
    pub fn describe(&self) -> String {
        let kind = match self.kind {
            DriveKind::Local => "",
            DriveKind::Removable => " (USB)",
            DriveKind::Network => " (network)",
            DriveKind::Other => "",
        };
        let label = if self.label.is_empty() {
            String::new()
        } else {
            format!(" {}", self.label)
        };
        format!(
            "{}{label}{kind} · {} · {} free",
            self.letter,
            crate::paths::format_bytes(self.size),
            crate::paths::format_bytes(self.free)
        )
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawDisk {
    #[serde(rename = "DeviceID")]
    device_id: Option<String>,
    drive_type: Option<u32>,
    size: Option<u64>,
    free_space: Option<u64>,
    volume_name: Option<String>,
    file_system: Option<String>,
}

/// Lists drives that have a file system and can be written to (skips empty
/// card readers and every CD/DVD drive, even one with a disc in it).
pub fn list_drives() -> Result<Vec<Drive>> {
    read_drives(false)
}

/// [`list_drives`] plus the discs in CD/DVD drives, which is what a mounted
/// ISO is.
pub fn list_drives_and_discs() -> Result<Vec<Drive>> {
    read_drives(true)
}

fn read_drives(discs: bool) -> Result<Vec<Drive>> {
    let raw: Vec<RawDisk> = process::powershell_json(
        "Get-CimInstance Win32_LogicalDisk | Select-Object DeviceID,DriveType,Size,FreeSpace,VolumeName,FileSystem",
    )?;
    Ok(drives_from_raw(raw, &crate::paths::windows_drive(), discs))
}

fn drives_from_raw(raw: Vec<RawDisk>, windows_drive: &str, discs: bool) -> Vec<Drive> {
    let mut drives: Vec<Drive> = raw
        .into_iter()
        .filter_map(|d| {
            let letter = d.device_id?.to_ascii_uppercase();
            let size = d.size.unwrap_or(0);
            // 5 = CD/DVD: a Windows install disc has a size too, but a
            // backup can't go there.
            if size == 0 || (d.drive_type == Some(5) && !discs) {
                return None;
            }
            let kind = match d.drive_type.unwrap_or(0) {
                2 => DriveKind::Removable,
                3 => DriveKind::Local,
                4 => DriveKind::Network,
                _ => DriveKind::Other,
            };
            Some(Drive {
                is_windows: letter == windows_drive,
                letter,
                label: d.volume_name.unwrap_or_default(),
                kind,
                size,
                free: d.free_space.unwrap_or(0),
                file_system: d.file_system.unwrap_or_default(),
            })
        })
        .collect();
    drives.sort_by(|a, b| a.letter.cmp(&b.letter));
    drives
}

/// Whether BitLocker protects the drive holding `path`, as File Explorer
/// shows it (no admin rights needed). `None`: couldn't tell.
///
/// A backup on an encrypted drive can only be opened after the reset with
/// that drive's recovery key (or its password, for a USB drive).
pub fn bitlocker_on(path: &Path) -> Option<bool> {
    bitlocker_from_shell(&bitlocker_value(path)?)
}

/// Whether Windows setup refuses to install over the Windows on this PC
/// because BitLocker is active there. Paused (suspended) is fine.
pub fn bitlocker_blocks_setup() -> bool {
    let windows = format!("{}\\", crate::paths::windows_drive());
    bitlocker_value(Path::new(&windows)).is_some_and(|v| blocks_setup(&v))
}

/// Whether BitLocker is paused (suspended) on the Windows drive.
pub fn bitlocker_paused() -> bool {
    let windows = format!("{}\\", crate::paths::windows_drive());
    bitlocker_value(Path::new(&windows)).is_some_and(|v| v.trim() == "5")
}

/// Pauses BitLocker on the Windows drive or turns it on again. Needs admin
/// rights. Nothing is decrypted, and Windows ends a pause by itself at the
/// next restart. manage-bde is in every edition, Home too.
pub(crate) fn pause_bitlocker(pause: bool) -> Result<()> {
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = Path::new(&windir).join("System32").join("manage-bde.exe");
    let mut cmd = process::command(&exe.to_string_lossy());
    cmd.args(["-protectors", if pause { "-disable" } else { "-enable" }])
        .arg(crate::paths::windows_drive());
    let out = process::run(cmd)?;
    if out.success() {
        return Ok(());
    }
    // It writes its errors to stdout, after two lines about itself.
    let text = format!("{}\n{}", out.stdout, out.stderr);
    Err(Error::Command {
        program: "manage-bde".into(),
        message: text
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("no message")
            .into(),
    })
}

fn bitlocker_value(path: &Path) -> Option<String> {
    let drive = crate::paths::drive_of(path)?;
    let out = process::powershell(&format!(
        "(New-Object -ComObject Shell.Application).NameSpace('{drive}\\').Self.ExtendedProperty('System.Volume.BitLockerProtection')"
    ))
    .ok()?;
    Some(out.stdout)
}

/// From a value as described at [`bitlocker_from_shell`]. In a test
/// reinstall setup refused 1 and took 5.
fn blocks_setup(value: &str) -> bool {
    matches!(value.trim(), "1" | "3")
}

/// Explorer's `System.Volume.BitLockerProtection` value. Microsoft doesn't
/// document it; the values seen in use are 1 on, 2 off, 3 encrypting,
/// 4 decrypting, 5 suspended, 6 on and locked, 8 waiting to be turned on
/// (encrypted with a key anyone can use), 0 or empty: can't be encrypted.
fn bitlocker_from_shell(value: &str) -> Option<bool> {
    match value.trim().parse::<u32>().ok()? {
        1 | 3 | 4 | 5 | 6 => Some(true),
        0 | 2 | 8 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitlocker_values() {
        assert_eq!(bitlocker_from_shell("1\r\n"), Some(true));
        assert_eq!(bitlocker_from_shell("6"), Some(true));
        assert_eq!(bitlocker_from_shell("2"), Some(false));
        assert_eq!(bitlocker_from_shell("8"), Some(false));
        assert_eq!(bitlocker_from_shell(""), None);
        assert_eq!(bitlocker_from_shell("42"), None);
    }

    #[test]
    fn setup_takes_a_paused_bitlocker_drive() {
        assert!(blocks_setup("1\r\n"));
        for fine in ["5\r\n", "2", "8", "0", ""] {
            assert!(!blocks_setup(fine), "{fine:?}");
        }
    }

    #[test]
    fn bitlocker_reads_a_real_drive() {
        // Read-only: asks Explorer about the Windows drive.
        let windows = crate::paths::windows_drive();
        assert!(bitlocker_on(Path::new(&format!("{windows}\\"))).is_some());
    }

    #[test]
    fn parses_cim_disks() {
        let raw: Vec<RawDisk> = serde_json::from_str(
            r#"[{"DeviceID":"C:","DriveType":3,"Size":250000000000,"FreeSpace":60000000000,"VolumeName":"","FileSystem":"NTFS"},
                {"DeviceID":"E:","DriveType":5,"Size":null,"FreeSpace":null,"VolumeName":null,"FileSystem":null},
                {"DeviceID":"F:","DriveType":5,"Size":6000000000,"FreeSpace":0,"VolumeName":"CCCOMA_X64FRE","FileSystem":"UDF"},
                {"DeviceID":"D:","DriveType":3,"Size":2000000000000,"FreeSpace":1200000000000,"VolumeName":"Games","FileSystem":"NTFS"}]"#,
        )
        .unwrap();
        // A mounted ISO is a disc, so finding setup media needs them.
        let with_discs = drives_from_raw(raw.clone(), "C:", true);
        assert_eq!(
            with_discs
                .iter()
                .map(|d| (d.letter.as_str(), d.kind))
                .collect::<Vec<_>>(),
            [
                ("C:", DriveKind::Local),
                ("D:", DriveKind::Local),
                ("F:", DriveKind::Other)
            ]
        );
        let drives = drives_from_raw(raw, "C:", false);
        assert_eq!(drives.len(), 2);
        assert!(drives[0].is_windows);
        assert_eq!(drives[1].letter, "D:");
        assert_eq!(drives[1].describe(), "D: Games · 1.8 TB · 1.1 TB free");
    }

    #[test]
    fn home_edition_detection() {
        let v = WindowsVersion {
            edition: "Core".into(),
            ..Default::default()
        };
        assert!(v.is_home());
    }
}
