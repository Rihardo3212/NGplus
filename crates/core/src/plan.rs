//! Builds the list of steps for a backup or a restore, from the profile and
//! the user's choices. Used by both the app and the command line.

use std::path::PathBuf;

use crate::backup_dir::{BackupDir, plural};
use crate::error::Result;
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::profile::Profile;

/// What a backup or restore covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    RestorePoint,
    Apps,
    Saves,
    Folders,
    Settings,
    /// Notes and settings of apps, and Wi-Fi networks if they were saved.
    Extras,
    Drivers,
    Debloat,
    Snapshot,
    /// Remove `C:\Windows.old` at the end of a restore (off unless ticked).
    OldWindows,
}

impl Part {
    pub fn key(self) -> &'static str {
        match self {
            Part::RestorePoint => "restore-point",
            Part::Apps => "apps",
            Part::Saves => "saves",
            Part::Folders => "folders",
            Part::Settings => "settings",
            Part::Extras => "app-settings",
            Part::Drivers => "drivers",
            Part::Debloat => "debloat",
            Part::Snapshot => "snapshot",
            Part::OldWindows => "old-windows",
        }
    }

    pub fn from_key(key: &str) -> Option<Part> {
        [
            Part::RestorePoint,
            Part::Apps,
            Part::Saves,
            Part::Folders,
            Part::Settings,
            Part::Extras,
            Part::Drivers,
            Part::Debloat,
            Part::Snapshot,
            Part::OldWindows,
        ]
        .into_iter()
        .find(|p| p.key().eq_ignore_ascii_case(key.trim()))
    }

    /// Parts that exist in this version of the app.
    pub fn available(self) -> bool {
        matches!(
            self,
            Part::Apps
                | Part::Saves
                | Part::Folders
                | Part::Settings
                | Part::Extras
                | Part::Drivers
                | Part::Debloat
                | Part::Snapshot
                | Part::OldWindows
        )
    }
}

/// Last step of every backup: writes the profile and manifest, and copies
/// `ngplus.exe` into the backup so it can be started from there after the reset.
pub struct FinishBackup {
    backup: BackupDir,
    profile: Profile,
}

impl FinishBackup {
    pub fn new(backup: BackupDir, profile: Profile) -> Self {
        FinishBackup { backup, profile }
    }

    fn exe_target(&self) -> PathBuf {
        self.backup.root().join("ngplus.exe")
    }
}

impl Step for FinishBackup {
    fn title(&self) -> String {
        "Finish backup".into()
    }

    /// The exe copy: so on a full drive this step stops with the others
    /// instead of saying "Backup ready" for a backup that isn't.
    fn space_needed(&self) -> Vec<crate::job::SpaceNeed> {
        let bytes = std::env::current_exe()
            .ok()
            .filter(|exe| !same_file(exe, &self.exe_target()))
            .and_then(|exe| std::fs::metadata(exe).ok())
            .map_or(0, |m| m.len());
        vec![crate::job::SpaceNeed {
            path: self.backup.root().to_path_buf(),
            bytes,
        }]
    }

    fn preview(&mut self) -> Result<Preview> {
        Ok(Preview {
            summary: "Copy NGplus into the backup".into(),
            items: vec![
                PreviewItem::new(
                    ItemKind::Add,
                    "ngplus.exe",
                    format!("copied to {}", self.exe_target().display()),
                ),
                PreviewItem::new(
                    ItemKind::Add,
                    "Profile",
                    format!("\"{}\"", self.profile.name),
                ),
            ],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        self.profile.save(&self.backup.profile())?;
        let mut manifest = self.backup.manifest_or_new();
        manifest.touch();
        self.backup.write_manifest(&manifest)?;

        let target = self.exe_target();
        let mut warnings = Vec::new();
        match std::env::current_exe() {
            Ok(exe) if !same_file(&exe, &target) => match std::fs::copy(&exe, &target) {
                Ok(_) => ctx.log(format!("copied ngplus.exe to {}", target.display())),
                Err(e) => {
                    ctx.log(format!("could not copy ngplus.exe: {e}"));
                    // The rest of the backup is fine, but the next screen
                    // tells people to start NGplus from here.
                    warnings.push(format!(
                        "NGplus itself wasn't copied into the backup ({e}). \
                         After the reset, download it again from GitHub"
                    ));
                }
            },
            _ => {}
        }

        let mut settings = crate::settings::Settings::load();
        settings.last_backup = Some(self.backup.root().display().to_string());
        if let Err(e) = settings.save() {
            ctx.log(format!("could not save settings: {e}"));
        }
        let mut report =
            StepReport::new(format!("Backup ready in {}", self.backup.root().display()));
        report.warnings = warnings;
        Ok(report)
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Options for [`backup_steps`].
#[derive(Debug, Clone)]
pub struct BackupOptions {
    pub backup: BackupDir,
    pub profile: Profile,
    /// The folders to copy ([`crate::settings::Settings::folders_to_back_up`]).
    pub folders: Vec<crate::profile::FolderSpec>,
    pub parts: Vec<Part>,
    /// With [`Part::Extras`]: the Wi-Fi networks and their passwords too.
    pub wifi: bool,
}

/// Steps for "Before reset", in order.
pub fn backup_steps(opts: &BackupOptions) -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = Vec::new();
    if opts.parts.contains(&Part::Apps) {
        steps.push(Box::new(crate::apps::AppsBackup::new(
            opts.backup.clone(),
            opts.profile.apps.skip.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) && opts.profile.saves.enabled {
        steps.push(Box::new(crate::saves::SavesBackup::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) {
        steps.push(Box::new(crate::launchers::LaunchersBackup::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Folders) && !opts.folders.is_empty() {
        steps.push(Box::new(crate::folders::FoldersBackup::new(
            opts.backup.clone(),
            opts.folders.clone(),
        )));
    }
    if opts.parts.contains(&Part::Settings) {
        steps.push(Box::new(crate::tweaks::SettingsBackup::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Extras) {
        let mut step = crate::extras::ExtrasBackup::new(opts.backup.clone());
        step.set_wifi(opts.wifi);
        steps.push(Box::new(step));
    }
    steps.push(Box::new(FinishBackup::new(
        opts.backup.clone(),
        opts.profile.clone(),
    )));
    steps
}

/// Options for [`restore_steps`].
#[derive(Debug, Clone)]
pub struct RestoreOptions {
    pub backup: BackupDir,
    pub profile: Profile,
    pub parts: Vec<Part>,
    /// winget IDs to leave out (unticked by the user).
    pub skip_apps: Vec<String>,
    /// Folder names to leave out.
    pub skip_folders: Vec<String>,
    /// What to do with files that already exist and differ.
    pub conflict: crate::folders::Conflict,
    /// Debloat & Optimize choices; `None` uses the profile's preset.
    pub optimize: Option<crate::optimize::OptimizeChoice>,
    /// Use Talon for Debloat & optimize instead of NGplus's own preset: its
    /// `Talon.exe` and the user's choices.
    pub talon: Option<(PathBuf, crate::talon::TalonOptions)>,
}

impl RestoreOptions {
    pub fn new(backup: BackupDir, profile: Profile, parts: Vec<Part>) -> Self {
        RestoreOptions {
            backup,
            profile,
            parts,
            skip_apps: Vec::new(),
            skip_folders: Vec::new(),
            conflict: Default::default(),
            optimize: None,
            talon: None,
        }
    }
}

/// Steps for "After reset": Wi-Fi → (Talon, when chosen) → apps → saves → folders → settings →
/// app settings → driver suggestions → restore point → debloat. Wi-Fi comes first, because the
/// apps need the internet. The restore point sits right before Debloat & Optimize
/// (the only part that changes Windows itself), so if it fails only that part
/// is skipped.
pub fn restore_steps(opts: &RestoreOptions) -> Result<Vec<Box<dyn Step>>> {
    let mut steps: Vec<Box<dyn Step>> = Vec::new();
    if opts.parts.contains(&Part::Extras)
        && let Some(step) = crate::wifi::WifiRestore::new(&opts.backup)
    {
        steps.push(Box::new(step));
    }
    // Talon first: it removes apps and changes settings, so the apps and
    // settings from the backup, put back after it, have the last word.
    if opts.parts.contains(&Part::Debloat)
        && let Some((exe, options)) = &opts.talon
    {
        steps.push(Box::new(crate::talon::TalonStep::new(
            exe.clone(),
            *options,
        )));
    }
    // winget IDs the backup reinstalls; Debloat & optimize leaves those apps.
    let mut restored: Vec<String> = Vec::new();
    if opts.parts.contains(&Part::Apps) {
        let saved = crate::apps::read_saved(&opts.backup)?;
        let mut skip = opts.profile.apps.skip.clone();
        skip.extend(opts.skip_apps.iter().cloned());
        let list = crate::apps::plan_install(&saved.apps, &opts.profile.apps.extra, &skip);
        restored = list.iter().map(|a| a.id.clone()).collect();
        steps.push(Box::new(crate::apps::AppsRestore::new(list, saved.manual)));
    }
    if opts.parts.contains(&Part::Saves) && crate::saves::SavesRestore::has_saves(&opts.backup) {
        steps.push(Box::new(crate::saves::SavesRestore::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) && crate::launchers::has_data(&opts.backup) {
        steps.push(Box::new(crate::launchers::LaunchersRestore::new(
            opts.backup.clone(),
        )?));
    }
    if opts.parts.contains(&Part::Folders)
        && let Ok(saved) = crate::folders::read_saved(&opts.backup)
    {
        let folders: Vec<_> = saved
            .folders
            .into_iter()
            .filter(|f| {
                !opts
                    .skip_folders
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&f.name))
            })
            .collect();
        if !folders.is_empty() {
            steps.push(Box::new(crate::folders::FoldersRestore::new(
                opts.backup.clone(),
                folders,
                opts.conflict,
            )));
        }
    }
    if opts.parts.contains(&Part::Settings) {
        let ids =
            crate::tweaks::SettingsRestore::wanted_ids(&opts.backup, &opts.profile.tweaks.enable);
        if !ids.is_empty() {
            steps.push(Box::new(crate::tweaks::SettingsRestore::new(ids)?));
        }
    }
    // After the apps, so an installer can't replace what is put back.
    if opts.parts.contains(&Part::Extras) {
        let step = crate::extras::ExtrasRestore::new(opts.backup.clone());
        if !step.is_empty() {
            steps.push(Box::new(step));
        }
    }
    if opts.parts.contains(&Part::Drivers) {
        steps.push(Box::new(crate::drivers::DriverApps::new()));
        steps.push(Box::new(crate::drivers::DriverSuggestions::new()));
    }
    if opts.parts.contains(&Part::Debloat) && opts.talon.is_none() {
        let mut choice = match &opts.optimize {
            Some(c) => c.clone(),
            None => crate::optimize::OptimizeChoice::from_profile(&opts.profile.optimize),
        };
        // The backup has the last word here too: "Outlook (new)" isn't
        // removed when the backup just put back Outlook for Windows.
        choice.keep_apps_installed_by(&restored);
        // Nor is Sticky Notes, right after its notes came back.
        if opts.parts.contains(&Part::Extras) {
            let keep = crate::extras::apps_to_keep(&opts.backup);
            choice.apps.retain(|id| !keep.contains(id));
        }
        steps.extend(choice.steps()?);
    }
    // After everything is back, and only if it all worked (the step checks
    // that itself): the old Windows was the safety net until now.
    if opts.parts.contains(&Part::OldWindows)
        && let Some(old) = crate::old_windows::find()
    {
        steps.push(Box::new(crate::old_windows::RemoveOldWindows::new(old)));
    }
    // Last: what the PC looks like freshly set up, for PC Health.
    if opts.parts.contains(&Part::Snapshot) {
        steps.push(Box::new(crate::health::SnapshotStep));
    }
    Ok(steps)
}

/// "Retry failed apps": installs again only the apps with these winget IDs
/// (from [`StepReport::retry`](crate::job::StepReport::retry)), from the
/// backup's list and the profile's extras.
pub fn retry_apps_step(
    backup: &BackupDir,
    profile: &Profile,
    ids: &[String],
) -> Result<crate::apps::AppsRestore> {
    let saved = crate::apps::read_saved(backup)?;
    let list: Vec<_> = crate::apps::plan_install(&saved.apps, &profile.apps.extra, &[])
        .into_iter()
        .filter(|a| ids.iter().any(|id| id.eq_ignore_ascii_case(&a.id)))
        .collect();
    Ok(crate::apps::AppsRestore::new(list, Vec::new()))
}

/// Total of a set of previews, e.g. for a summary line.
pub fn describe_parts(parts: &[Part]) -> String {
    plural(parts.len(), "part")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_keys_roundtrip() {
        for p in [Part::Apps, Part::Saves, Part::Debloat, Part::RestorePoint] {
            assert_eq!(Part::from_key(p.key()), Some(p));
        }
        assert_eq!(Part::from_key(" APPS "), Some(Part::Apps));
        assert_eq!(Part::from_key("nope"), None);
    }

    #[test]
    fn backup_always_ends_with_finish_step() {
        let opts = BackupOptions {
            folders: Vec::new(),
            backup: BackupDir::on_drive("Z:"),
            profile: Profile::built_in_default(),
            parts: vec![Part::Apps],
            wifi: false,
        };
        let steps = backup_steps(&opts);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].title(), "Save app list");
        assert_eq!(steps.last().unwrap().title(), "Finish backup");
    }

    #[test]
    fn finishing_a_backup_counts_the_exe_copy() {
        let dir = tempfile::tempdir().unwrap();
        let finish = FinishBackup::new(BackupDir::new(dir.path()), Profile::built_in_default());
        let needs = finish.space_needed();
        assert_eq!(needs.len(), 1);
        assert_eq!(needs[0].path, dir.path());
        assert!(needs[0].bytes > 0);
    }

    #[test]
    fn restore_reads_saved_apps() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let saved = crate::apps::SavedApps {
            apps: vec![crate::apps::SavedApp {
                id: "Git.Git".into(),
                name: "Git".into(),
                source: "winget".into(),
            }],
            manual: vec![],
        };
        crate::error::write_toml(backup.apps_dir().join("apps.toml"), &saved).unwrap();
        let steps = restore_steps(&RestoreOptions::new(
            backup,
            Profile::built_in_default(),
            vec![Part::Apps],
        ))
        .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].title(), "Reinstall apps");
    }

    #[test]
    fn talon_runs_first_and_only_with_debloat() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let saved = crate::apps::SavedApps {
            apps: vec![crate::apps::SavedApp {
                id: "Git.Git".into(),
                name: "Git".into(),
                source: "winget".into(),
            }],
            manual: vec![],
        };
        crate::error::write_toml(backup.apps_dir().join("apps.toml"), &saved).unwrap();
        let talon = Some((
            PathBuf::from(r"D:\Talon\Talon.exe"),
            crate::talon::TalonOptions::default(),
        ));
        let mut opts = RestoreOptions::new(
            backup.clone(),
            Profile::built_in_default(),
            vec![Part::Apps, Part::Debloat],
        );
        // Talon takes the place of NGplus's own preset.
        opts.optimize = Some(crate::optimize::OptimizeChoice::from_profile(
            &opts.profile.optimize,
        ));
        opts.talon = talon.clone();
        let steps = restore_steps(&opts).unwrap();
        let titles: Vec<String> = steps.iter().map(|s| s.title()).collect();
        assert_eq!(titles, ["Run Talon", "Reinstall apps"]);

        // Without Debloat & optimize ticked, no Talon.
        let mut opts = RestoreOptions::new(backup, Profile::built_in_default(), vec![Part::Apps]);
        opts.talon = talon;
        let titles: Vec<String> = restore_steps(&opts)
            .unwrap()
            .iter()
            .map(|s| s.title())
            .collect();
        assert_eq!(titles, ["Reinstall apps"]);
    }

    #[test]
    fn retry_installs_only_the_failed_apps() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let app = |id: &str| crate::apps::SavedApp {
            id: id.into(),
            name: id.into(),
            source: "winget".into(),
        };
        let saved = crate::apps::SavedApps {
            apps: vec![app("Git.Git"), app("7zip.7zip"), app("Valve.Steam")],
            manual: vec![],
        };
        crate::error::write_toml(backup.apps_dir().join("apps.toml"), &saved).unwrap();
        let step =
            retry_apps_step(&backup, &Profile::built_in_default(), &["7ZIP.7zip".into()]).unwrap();
        assert_eq!(step.title(), "Reinstall apps");
        assert_eq!(step.ids(), ["7zip.7zip"]);
    }
}
