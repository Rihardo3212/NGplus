//! Well-known locations used by NGplus, and `%VAR%` expansion.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Folder name used under `%LOCALAPPDATA%` and on backup drives.
pub const DATA_FOLDER: &str = "NewGamePlus";

/// Errors from resolving app paths.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    /// `%LOCALAPPDATA%` is not set or empty.
    #[error("the LOCALAPPDATA environment variable is not set")]
    NoLocalAppData,
}

/// Per-user data folder: `%LOCALAPPDATA%\NewGamePlus`.
pub fn local_data_dir() -> Result<PathBuf, PathError> {
    data_dir_from(std::env::var_os("LOCALAPPDATA"))
}

/// Folder for the app's own log files: `%LOCALAPPDATA%\NewGamePlus\logs`.
pub fn log_dir() -> Result<PathBuf, PathError> {
    Ok(local_data_dir()?.join("logs"))
}

fn data_dir_from(local_app_data: Option<OsString>) -> Result<PathBuf, PathError> {
    match local_app_data {
        Some(base) if !base.is_empty() => Ok(PathBuf::from(base).join(DATA_FOLDER)),
        _ => Err(PathError::NoLocalAppData),
    }
}

/// Folder that holds the running `ngplus.exe`.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// The drive Windows is installed on, like `C:`.
pub fn windows_drive() -> String {
    std::env::var("SystemDrive")
        .ok()
        .filter(|d| d.len() == 2 && d.ends_with(':'))
        .unwrap_or_else(|| "C:".to_string())
        .to_ascii_uppercase()
}

/// The drive part (`D:`) of a path, upper-cased, if it has one.
pub fn drive_of(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => {
            Some(format!("{}:", letter.to_ascii_uppercase()))
        }
        _ => None,
    }
}

/// True if `path` is on the drive Windows is installed on.
pub fn is_on_windows_drive(path: &Path) -> bool {
    drive_of(path).is_some_and(|d| d == windows_drive())
}

/// Expands `%NAME%` environment variables, like `%USERPROFILE%\Documents`.
/// Unknown variables are left as they are.
pub fn expand_env(input: &str) -> String {
    expand_with(input, |name| std::env::var(name).ok())
}

/// [`expand_env`] with a custom lookup (used by tests).
pub fn expand_with(input: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 && !after[..end].contains(['\\', '/', ' ']) => {
                let name = &after[..end];
                match lookup(name) {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// User folders Windows can move (OneDrive folder backup, or the folder's
/// Location tab): default name under the user folder, and its value under
/// `User Shell Folders`.
const KNOWN_FOLDERS: &[(&str, &str)] = &[
    ("Desktop", "Desktop"),
    ("Documents", "Personal"),
    ("Pictures", "My Pictures"),
    ("Music", "My Music"),
    ("Videos", "My Video"),
    ("Downloads", "{374DE290-123F-4565-9164-39C4925E467B}"),
];

const USER_SHELL_FOLDERS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";

/// Desktop, Documents, Pictures, Music, Videos, Downloads.
pub fn known_folder_names() -> impl Iterator<Item = &'static str> {
    KNOWN_FOLDERS.iter().map(|(name, _)| *name)
}

/// Like [`expand_env`], and a user folder such as `%USERPROFILE%\Documents`
/// goes where Windows really keeps it now, e.g. `...\OneDrive\Documents`
/// when OneDrive backs it up, or `D:\Documents` when it was moved.
pub fn expand_folder(input: &str) -> String {
    use crate::registry::{Hive, Registry, WinRegistry};
    let expanded = expand_env(input);
    let home = std::env::var("USERPROFILE").ok();
    resolve_known_folder(&expanded, home.as_deref(), |value| {
        match WinRegistry.get(Hive::CurrentUser, USER_SHELL_FOLDERS, value) {
            Ok(Some(d)) if d.text().is_some_and(|s| !s.trim().is_empty()) => {
                d.text().map(expand_env)
            }
            _ => None,
        }
    })
}

/// [`expand_folder`]'s second half with a custom lookup (used by tests).
pub fn resolve_known_folder(
    path: &str,
    home: Option<&str>,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let Some(rest) = home.and_then(|h| strip_dir_prefix(path, h)) else {
        return path.to_string();
    };
    let rest = rest.trim_start_matches(['\\', '/']);
    let (first, tail) = match rest.find(['\\', '/']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    KNOWN_FOLDERS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(first))
        .and_then(|(_, value)| lookup(value))
        .map(|real| format!("{}{tail}", real.trim_end_matches(['\\', '/'])))
        .unwrap_or_else(|| path.to_string())
}

/// Turns an absolute path back into `%VAR%` form where possible, so a profile
/// written on one PC works for any user name.
pub fn contract_env(path: &str) -> String {
    let vars = ["LOCALAPPDATA", "APPDATA", "USERPROFILE"];
    for var in vars {
        if let Ok(value) = std::env::var(var)
            && let Some(rest) = strip_dir_prefix(path, &value)
        {
            return format!("%{var}%{rest}");
        }
    }
    path.to_string()
}

/// `path` without the folder `prefix` (case-insensitive), when `path` is that
/// folder or inside it. Safe for non-ASCII names.
fn strip_dir_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return None;
    }
    let head = path.get(..prefix.len())?;
    let rest = &path[prefix.len()..];
    (head.eq_ignore_ascii_case(prefix) && rest.chars().next().is_none_or(|c| c == '\\' || c == '/'))
        .then_some(rest)
}

/// Human-readable byte size: "3.4 GB", "512 KB".
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_folders_follow_onedrive_and_moves() {
        let home = Some(r"C:\Users\Alex");
        let onedrive = |v: &str| match v {
            "Personal" => Some(r"C:\Users\Alex\OneDrive\Documents".to_string()),
            "My Pictures" => Some(r"D:\Pics\".to_string()),
            _ => None,
        };
        assert_eq!(
            resolve_known_folder(r"C:\Users\Alex\Documents", home, onedrive),
            r"C:\Users\Alex\OneDrive\Documents"
        );
        assert_eq!(
            resolve_known_folder(r"c:\users\alex\documents\My Games", home, onedrive),
            r"C:\Users\Alex\OneDrive\Documents\My Games"
        );
        assert_eq!(
            resolve_known_folder(r"C:\Users\Alex\Pictures", home, onedrive),
            r"D:\Pics"
        );
        // Not moved, not a known folder, or somewhere else: unchanged.
        for same in [
            r"C:\Users\Alex\Music",
            r"C:\Users\Alex\Projects",
            r"C:\Users\Alex",
            r"E:\Documents",
            r"C:\Users\Alexander\Documents",
        ] {
            assert_eq!(resolve_known_folder(same, home, onedrive), same);
        }
        assert_eq!(
            resolve_known_folder(r"C:\Users\Alex\Documents", None, onedrive),
            r"C:\Users\Alex\Documents"
        );
    }

    #[test]
    fn strip_dir_prefix_handles_non_ascii_and_folder_edges() {
        let home = r"C:\Users\Anna";
        assert_eq!(
            strip_dir_prefix(r"c:\users\anna\Docs", home),
            Some(r"\Docs")
        );
        assert_eq!(strip_dir_prefix(home, home), Some(""));
        assert_eq!(strip_dir_prefix(r"C:\Users\Annabel", home), None);
        // "Ann" + 'ä' puts a char boundary in the middle of the prefix length.
        assert_eq!(strip_dir_prefix(r"C:\Users\Annä\Docs", home), None);
        assert_eq!(strip_dir_prefix(r"C:\Us", home), None);
        assert_eq!(strip_dir_prefix(r"C:\x", ""), None);
    }

    #[test]
    fn data_dir_is_under_local_app_data() {
        let dir = data_dir_from(Some(OsString::from(r"C:\Users\test\AppData\Local"))).unwrap();
        assert_eq!(
            dir,
            PathBuf::from(r"C:\Users\test\AppData\Local\NewGamePlus")
        );
    }

    #[test]
    fn missing_local_app_data_is_an_error() {
        assert!(matches!(
            data_dir_from(None),
            Err(PathError::NoLocalAppData)
        ));
        assert!(matches!(
            data_dir_from(Some(OsString::new())),
            Err(PathError::NoLocalAppData)
        ));
    }

    fn lookup(name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "USERPROFILE" => Some(r"C:\Users\test".into()),
            "APPDATA" => Some(r"C:\Users\test\AppData\Roaming".into()),
            _ => None,
        }
    }

    #[test]
    fn expands_known_variables() {
        assert_eq!(
            expand_with(r"%USERPROFILE%\Documents", lookup),
            r"C:\Users\test\Documents"
        );
        assert_eq!(
            expand_with(r"%APPDATA%\x\%USERPROFILE%", lookup),
            r"C:\Users\test\AppData\Roaming\x\C:\Users\test"
        );
    }

    #[test]
    fn leaves_unknown_and_stray_percent_signs() {
        assert_eq!(expand_with(r"%NOPE%\a", lookup), r"%NOPE%\a");
        assert_eq!(expand_with("100% done", lookup), "100% done");
        assert_eq!(expand_with("a %% b", lookup), "a %% b");
    }

    #[test]
    fn drive_detection() {
        assert_eq!(drive_of(Path::new(r"d:\NewGamePlus")), Some("D:".into()));
        assert_eq!(drive_of(Path::new(r"\\?\E:\x")), Some("E:".into()));
        assert_eq!(drive_of(Path::new(r"\\server\share")), None);
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(3_650_722_201), "3.4 GB");
        assert_eq!(format_bytes(200 * 1024 * 1024 * 1024), "200 GB");
    }
}
