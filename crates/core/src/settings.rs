//! App settings: `ngplus-settings.toml` next to the exe (portable), falling
//! back to `%LOCALAPPDATA%\NewGamePlus` when that folder isn't writable.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;

pub const FILE_NAME: &str = "ngplus-settings.toml";

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Check GitHub for a newer version at startup (at most once a day).
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// Also offer pre-releases. `None` = automatic (yes while on a 0.x version).
    pub include_prereleases: Option<bool>,
    /// RFC 3339 time of the last update check.
    pub last_update_check: Option<String>,
    /// Path of the selected profile; `None` = built-in default.
    pub profile_path: Option<String>,
    /// Name of a built-in profile to use when `profile_path` is not set.
    pub profile_builtin: Option<String>,
    /// Last backup folder used.
    pub last_backup: Option<String>,
    /// RFC 3339 time a restore (After reset) last finished, for Home.
    pub last_restore: Option<String>,
    /// Folders added with "Add folder", backed up on top of the profile's.
    pub extra_folders: Vec<crate::profile::FolderSpec>,
    /// What the user unticked in Before reset, so it stays unticked.
    pub left_out: LeftOut,
    /// Talon, the optional outside debloater (see [`crate::talon`]).
    pub talon: TalonSettings,
    /// Light or dark, or whatever Windows uses.
    pub appearance: Appearance,
}

/// How the window looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
    /// Like Windows. Also for a name a newer version wrote.
    #[default]
    #[serde(other)]
    System,
}

/// Where Talon is and what it should do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TalonSettings {
    /// `Talon.exe` the user picked; when unset (or gone) it's looked for.
    pub path: Option<String>,
    pub options: crate::talon::TalonOptions,
    /// Debloat & Optimize opens on Talon instead of NGplus's own presets.
    pub preferred: bool,
    /// The newest Talon version found, and when it was looked up.
    pub latest: Option<String>,
    pub last_check: Option<String>,
}

impl Settings {
    /// The folders a backup copies: the profile's, then the ones added with
    /// "Add folder" that the profile doesn't have.
    pub fn folders_to_back_up(
        &self,
        profile: &crate::profile::Profile,
    ) -> Vec<crate::profile::FolderSpec> {
        let mut seen = std::collections::HashSet::new();
        profile
            .folders
            .iter()
            .chain(&self.extra_folders)
            .filter(|f| seen.insert(f.key()))
            .cloned()
            .collect()
    }
}

impl TalonSettings {
    /// The newest Talon version. Asks GitHub at most once a day and not at
    /// all when checking for updates is off; `None` if it isn't known.
    /// Call it on a worker thread.
    pub fn newest() -> Option<String> {
        let settings = Settings::load();
        let now = chrono::Local::now().fixed_offset();
        if !settings.check_for_updates
            || !crate::update::due(settings.talon.last_check.as_deref(), now)
        {
            return settings.talon.latest;
        }
        let found = crate::talon::latest_version();
        if let Err(e) = &found {
            tracing::info!(%e, "couldn't look up the newest Talon");
        }
        // Loaded again: something else may have been saved meanwhile.
        let mut settings = Settings::load();
        let Ok(found) = found else {
            return settings.talon.latest;
        };
        settings.talon.latest = Some(found.clone());
        settings.talon.last_check = Some(now.to_rfc3339());
        if let Err(e) = settings.save() {
            tracing::warn!(%e, "could not save the newest Talon version");
        }
        Some(found)
    }

    /// The picked `Talon.exe` if it's still a Talon folder, otherwise the
    /// newest one in the backup folder, Downloads or the Desktop. Only
    /// looks at files.
    pub fn locate(&self, backup: Option<&Path>) -> Option<PathBuf> {
        self.path
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| crate::talon::check_folder(p).is_ok())
            .or_else(|| crate::talon::find(&crate::talon::search_places(backup)))
    }

    /// When [`locate`](Self::locate) finds nothing: says so if a Talon folder
    /// is there but Windows Security took `Talon.exe` out of it.
    pub fn removed(&self, backup: Option<&Path>) -> Option<String> {
        let mut places = crate::talon::search_places(backup);
        if let Some(dir) = self.path.as_deref().and_then(|p| Path::new(p).parent()) {
            places.insert(0, (dir.to_path_buf(), 0));
        }
        crate::talon::removed(&places)
    }
}

/// Items left out of the backup on purpose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftOut {
    /// winget IDs.
    pub apps: Vec<String>,
    /// Game names as Ludusavi shows them.
    pub saves: Vec<String>,
    /// Setting IDs from data/tweaks.toml.
    pub settings: Vec<String>,
    /// App settings: IDs from data/extras.toml.
    pub extras: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            check_for_updates: true,
            include_prereleases: None,
            last_update_check: None,
            profile_path: None,
            profile_builtin: None,
            last_backup: None,
            last_restore: None,
            extra_folders: Vec::new(),
            left_out: LeftOut::default(),
            talon: TalonSettings::default(),
            appearance: Appearance::default(),
        }
    }
}

impl Settings {
    /// Where settings are read from and written to.
    pub fn path() -> PathBuf {
        let exe = crate::paths::exe_dir();
        let local = crate::paths::local_data_dir()
            .ok()
            .map(|d| d.join(FILE_NAME));
        choose_path(
            exe.as_deref(),
            local.as_deref(),
            &desktop_dirs(),
            dir_is_writable,
        )
    }

    /// Loads settings; a missing or broken file gives defaults.
    pub fn load() -> Settings {
        let path = Settings::path();
        match crate::error::read_toml(&path) {
            Ok(s) => s,
            Err(e) => {
                if path.exists() {
                    tracing::warn!(%e, "settings file unreadable, using defaults");
                }
                Settings::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        crate::error::write_toml(Settings::path(), self)
    }

    /// Whether pre-releases should be offered by the updater.
    pub fn wants_prereleases(&self) -> bool {
        self.include_prereleases
            .unwrap_or_else(|| semver::Version::parse(crate::VERSION).is_ok_and(|v| v.major == 0))
    }

    /// Makes `entry` the profile in use.
    pub fn select_profile(&mut self, entry: &crate::profile::ProfileEntry) {
        match &entry.path {
            Some(path) => {
                self.profile_path = Some(path.display().to_string());
                self.profile_builtin = None;
            }
            None => {
                self.profile_path = None;
                self.profile_builtin = crate::profile::BUILT_IN
                    .iter()
                    .find(|(_, text)| {
                        crate::profile::Profile::from_toml(text)
                            .is_ok_and(|p| p.name == entry.profile.name)
                    })
                    .map(|(key, _)| key.to_string());
            }
        }
    }

    /// The selected profile, falling back to the built-in default.
    pub fn load_profile(&self) -> crate::profile::Profile {
        if let Some(path) = &self.profile_path {
            match crate::profile::Profile::load(std::path::Path::new(path)) {
                Ok(p) => return p,
                Err(e) => tracing::warn!(%e, "selected profile unreadable, using default"),
            }
        }
        if let Some(name) = &self.profile_builtin
            && let Some((_, text)) = crate::profile::BUILT_IN.iter().find(|(n, _)| n == name)
            && let Ok(p) = crate::profile::Profile::from_toml(text)
        {
            return p;
        }
        crate::profile::Profile::built_in_default()
    }

    /// The profile for restoring `backup`: one picked on this PC wins;
    /// otherwise the profile the backup was made with (a fresh Windows has
    /// no settings yet), otherwise the built-in default. The flag is true
    /// when the backup's profile is used.
    pub fn restore_profile(
        &self,
        backup: &crate::backup_dir::BackupDir,
    ) -> (crate::profile::Profile, bool) {
        if self.profile_path.is_none() && self.profile_builtin.is_none() {
            match crate::profile::Profile::load(&backup.profile()) {
                Ok(p) => return (p, true),
                Err(e) if backup.profile().exists() => {
                    tracing::warn!(%e, "backup's profile unreadable, using default")
                }
                Err(_) => {}
            }
        }
        (self.load_profile(), false)
    }
}

/// Next to the exe (portable), unless the exe is on a desktop: there the
/// file would show up as an icon, so it goes to `local` instead. Prepare USB
/// puts the exe on the desktop; 0.13.4 to 0.13.6 left the file there, and it
/// is moved once (never when `local` already exists).
fn choose_path(
    exe: Option<&Path>,
    local: Option<&Path>,
    desktops: &[PathBuf],
    writable: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(exe) = exe {
        let portable = exe.join(FILE_NAME);
        if desktops.iter().any(|d| same_dir(d, exe)) {
            if let Some(local) = local {
                if portable.is_file() && !local.exists() && !move_file(&portable, local) {
                    return portable;
                }
                return local.to_path_buf();
            }
        } else if portable.is_file() || writable(exe) {
            return portable;
        }
    }
    local
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(FILE_NAME))
}

/// This user's desktop (where Windows keeps it now) and the shared one.
fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from(crate::paths::expand_folder(
        r"%USERPROFILE%\Desktop",
    ))];
    for var in ["USERPROFILE", "PUBLIC"] {
        if let Some(base) = std::env::var_os(var) {
            dirs.push(PathBuf::from(base).join("Desktop"));
        }
    }
    dirs
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn move_file(from: &Path, to: &Path) -> bool {
    if let Some(parent) = to.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let moved = std::fs::rename(from, to).is_ok()
        || (std::fs::copy(from, to).is_ok() && std::fs::remove_file(from).is_ok());
    if moved {
        tracing::info!(from = %from.display(), to = %to.display(), "moved settings off the desktop");
    }
    moved
}

fn dir_is_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".ngplus-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_folders_are_backed_up_with_the_profiles() {
        let spec = |path: &str| crate::profile::FolderSpec {
            name: path.into(),
            path: path.into(),
            exclude: Vec::new(),
        };
        let profile = crate::profile::Profile {
            folders: vec![spec(r"D:\Work")],
            ..Default::default()
        };
        let settings = Settings {
            extra_folders: vec![spec(r"d:\work\"), spec(r"D:\Music")],
            ..Default::default()
        };
        let names: Vec<String> = settings
            .folders_to_back_up(&profile)
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, [r"D:\Work", r"D:\Music"]);
    }

    #[test]
    fn defaults_and_partial_files() {
        let s: Settings = toml::from_str(r"last_backup = 'D:\NewGamePlus'").unwrap();
        assert!(s.check_for_updates);
        assert_eq!(s.last_backup.as_deref(), Some(r"D:\NewGamePlus"));
        assert_eq!(s.appearance, Appearance::System);
    }

    #[test]
    fn appearance_survives_and_unknown_ones_follow_windows() {
        let s = Settings {
            appearance: Appearance::Dark,
            ..Default::default()
        };
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("appearance = \"dark\""), "{text}");
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        // One bad value must not throw away the rest of the settings.
        let s: Settings = toml::from_str("last_backup = 'D:/x'\nappearance = \"sepia\"").unwrap();
        assert_eq!(s.appearance, Appearance::System);
        assert_eq!(s.last_backup.as_deref(), Some("D:/x"));
    }

    #[test]
    fn settings_stay_off_the_desktop() {
        let root = tempfile::tempdir().unwrap();
        let desktop = root.path().join("Desktop");
        let usb = root.path().join("USB");
        let local = root.path().join("Local").join(FILE_NAME);
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::create_dir_all(&usb).unwrap();
        let desktops = vec![desktop.clone()];
        let yes = |_: &Path| true;

        // Anywhere else: portable, next to the exe.
        assert_eq!(
            choose_path(Some(&usb), Some(&local), &desktops, yes),
            usb.join(FILE_NAME)
        );
        // On the desktop: the local data folder, even though it's writable.
        let upper = PathBuf::from(desktop.to_string_lossy().to_uppercase() + "\\");
        assert_eq!(
            choose_path(Some(&upper), Some(&local), &desktops, yes),
            local
        );

        // A file left there by 0.13.4-0.13.6 moves once, keeping its content.
        std::fs::write(desktop.join(FILE_NAME), "last_backup = 'D:\\x'").unwrap();
        assert_eq!(
            choose_path(Some(&desktop), Some(&local), &desktops, yes),
            local
        );
        assert!(!desktop.join(FILE_NAME).exists());
        assert!(std::fs::read_to_string(&local).unwrap().contains("D:"));

        // When both exist, the desktop copy is left alone.
        std::fs::write(desktop.join(FILE_NAME), "other").unwrap();
        assert_eq!(
            choose_path(Some(&desktop), Some(&local), &desktops, yes),
            local
        );
        assert!(desktop.join(FILE_NAME).exists());
    }

    #[test]
    fn prerelease_choice() {
        let mut s = Settings {
            include_prereleases: Some(false),
            ..Settings::default()
        };
        assert!(!s.wants_prereleases());
        s.include_prereleases = Some(true);
        assert!(s.wants_prereleases());
    }

    #[test]
    fn restore_uses_the_backups_profile_on_a_fresh_pc() {
        use crate::backup_dir::BackupDir;
        use crate::profile::{BUILT_IN, Profile};
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let gaming = Profile::from_toml(BUILT_IN[1].1).unwrap();
        assert_ne!(gaming.name, Profile::built_in_default().name);

        // No profile.toml in the backup: the default.
        let fresh = Settings::default();
        let (p, from_backup) = fresh.restore_profile(&backup);
        assert_eq!(p.name, Profile::built_in_default().name);
        assert!(!from_backup);

        gaming.save(&backup.profile()).unwrap();
        let (p, from_backup) = fresh.restore_profile(&backup);
        assert_eq!(p.name, gaming.name);
        assert!(from_backup);

        // A profile picked on this PC wins.
        let picked = Settings {
            profile_builtin: Some("default".into()),
            ..Settings::default()
        };
        let (p, from_backup) = picked.restore_profile(&backup);
        assert_eq!(p.name, Profile::built_in_default().name);
        assert!(!from_backup);
    }
}
