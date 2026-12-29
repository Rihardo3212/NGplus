//! "App settings": notes and settings of apps that are easy to forget
//! (`data/extras.toml`), and Wi-Fi networks when the user ticks them.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::Result;
use crate::folders::{self, Conflict, CopySet, FolderScan, FoldersRestore, SavedFolder};
use crate::job::{
    ItemKind, ManualItem, Preview, PreviewItem, SpaceNeed, Step, StepContext, StepReport,
};
use crate::paths::format_bytes;

const DATA: &str = include_str!("../../../data/extras.toml");

/// An app's folder worth keeping (`data/extras.toml`).
#[derive(Debug, Clone, Deserialize)]
pub struct Extra {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub store_app: bool,
    #[serde(default)]
    pub debloat: Option<String>,
    #[serde(default)]
    pub note: String,
}

pub fn catalog() -> &'static [Extra] {
    #[derive(Deserialize)]
    struct File {
        extra: Vec<Extra>,
    }
    static CATALOG: OnceLock<Vec<Extra>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        toml::from_str::<File>(DATA)
            .expect("data/extras.toml is valid")
            .extra
    })
}

fn find(id: &str) -> Option<&'static Extra> {
    catalog().iter().find(|e| e.id.eq_ignore_ascii_case(id))
}

/// `app-settings\app-settings.toml` in a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SavedExtras {
    #[serde(default)]
    extra: Vec<SavedExtra>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedExtra {
    pub id: String,
    pub folder: SavedFolder,
}

fn list_file(backup: &BackupDir) -> PathBuf {
    backup.extras_dir().join("app-settings.toml")
}

/// The app settings in a backup.
pub fn saved(backup: &BackupDir) -> Vec<SavedExtra> {
    let file = list_file(backup);
    if !file.is_file() {
        return Vec::new();
    }
    match crate::error::read_toml::<SavedExtras>(&file) {
        Ok(s) => s.extra,
        Err(e) => {
            tracing::warn!(%e, "app settings in the backup");
            Vec::new()
        }
    }
}

/// Whether there is something to restore.
pub fn has_data(backup: &BackupDir) -> bool {
    !saved(backup).is_empty() || !crate::wifi::saved_files(&backup.wifi_dir()).is_empty()
}

/// IDs in debloat.toml of apps whose data `backup` holds. Removing such an
/// app after restoring would delete its data again.
pub fn apps_to_keep(backup: &BackupDir) -> Vec<String> {
    saved(backup)
        .iter()
        .filter_map(|e| find(&e.id)?.debloat.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Backup

/// Before reset: copies the chosen apps' folders into `<backup>\app-settings`.
pub struct ExtrasBackup {
    backup: BackupDir,
    catalog: Vec<Extra>,
    left_out: Vec<String>,
    wifi: bool,
    found: Option<Vec<(Extra, FolderScan)>>,
    networks: usize,
    running: HashSet<String>,
}

impl ExtrasBackup {
    pub fn new(backup: BackupDir) -> Self {
        Self::with(backup, catalog().to_vec())
    }

    fn with(backup: BackupDir, catalog: Vec<Extra>) -> Self {
        ExtrasBackup {
            backup,
            catalog,
            left_out: Vec::new(),
            wifi: false,
            found: None,
            networks: 0,
            running: HashSet::new(),
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// IDs the user unticked.
    pub fn set_left_out(&mut self, ids: Vec<String>) {
        self.left_out = ids;
    }

    /// Save the Wi-Fi networks too. Off unless the user ticks it: their
    /// passwords are readable in the backup.
    pub fn set_wifi(&mut self, on: bool) {
        self.wifi = on;
    }

    /// How many Wi-Fi networks this PC knows, after a preview.
    pub fn networks(&self) -> usize {
        self.networks
    }

    /// (id, name, "12 files · 3.4 MB") of what was found, after a preview.
    pub fn choices(&self) -> Vec<(String, String, String)> {
        self.found
            .iter()
            .flatten()
            .map(|(e, s)| (e.id.clone(), e.name.clone(), format_bytes(s.bytes())))
            .collect()
    }

    fn is_left_out(&self, id: &str) -> bool {
        self.left_out.iter().any(|l| l.eq_ignore_ascii_case(id))
    }

    fn look(&mut self) -> Result<()> {
        if self.found.is_some() {
            return Ok(());
        }
        let mut found = Vec::new();
        for e in &self.catalog {
            let root = PathBuf::from(crate::paths::expand_env(&e.path));
            if !root.is_dir() {
                continue;
            }
            let scan = folders::scan(&root, &folders::exclude_set(&e.exclude)?);
            if !scan.files.is_empty() {
                found.push((e.clone(), scan));
            }
        }
        self.found = Some(found);
        self.networks = crate::wifi::known_networks().len();
        self.running = crate::process::running_programs();
        Ok(())
    }

    /// Whether its files may be half written. Not said of Store apps: they
    /// save right away and keep running for hours after they are closed, so
    /// the user couldn't get rid of the warning.
    fn is_open(&self, extra: &Extra) -> bool {
        !extra.store_app
            && !extra.program.is_empty()
            && self.running.contains(&extra.program.to_lowercase())
    }

    fn chosen(&self) -> impl Iterator<Item = &(Extra, FolderScan)> {
        self.found
            .iter()
            .flatten()
            .filter(|(e, _)| !self.is_left_out(&e.id))
    }

    fn sets(&self) -> Vec<CopySet> {
        self.chosen()
            .map(|(e, scan)| CopySet {
                saved: SavedFolder {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    dir: e.id.clone(),
                    files: scan.files.len(),
                    bytes: scan.bytes(),
                    exclude: e.exclude.clone(),
                },
                root: PathBuf::from(crate::paths::expand_env(&e.path)),
                scan: scan.clone(),
            })
            .collect()
    }
}

const WIFI_WARNING: &str =
    "their passwords are saved as readable text: anyone who gets the backup drive can read them";

impl Step for ExtrasBackup {
    fn title(&self) -> String {
        "Save app settings".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        let base = self.backup.extras_dir();
        let bytes = folders::bytes_to_copy(&base, &self.sets());
        vec![SpaceNeed { path: base, bytes }]
    }

    fn preview(&mut self) -> Result<Preview> {
        self.look()?;
        let mut items = Vec::new();
        for (e, scan) in self.found.iter().flatten() {
            if self.is_left_out(&e.id) {
                items.push(PreviewItem::new(
                    ItemKind::Warning,
                    &e.name,
                    "left out: its settings are wiped in the reset",
                ));
                continue;
            }
            let mut detail = format!(
                "{} · {}",
                plural(scan.files.len(), "file"),
                format_bytes(scan.bytes())
            );
            if !e.note.is_empty() {
                detail.push_str(&format!(" · {}", e.note));
            }
            items.push(PreviewItem::new(ItemKind::Add, &e.name, detail));
            if self.is_open(e) {
                items.push(PreviewItem::new(
                    ItemKind::Warning,
                    format!("{} is open", e.name),
                    "close it before you start, so its newest changes are in the backup",
                ));
            }
        }
        if self.networks > 0 && self.wifi {
            items.push(
                PreviewItem::new(
                    ItemKind::Add,
                    plural(self.networks, "Wi-Fi network"),
                    "with their passwords",
                )
                .admin(true),
            );
            items.push(PreviewItem::new(
                ItemKind::Warning,
                "Wi-Fi passwords",
                WIFI_WARNING,
            ));
        } else if self.wifi {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "No Wi-Fi networks",
                "this PC has none saved, so there is nothing to back up",
            ));
        } else if !crate::wifi::saved_files(&self.backup.wifi_dir()).is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "Wi-Fi passwords from an earlier backup",
                format!("still in {}", self.backup.wifi_dir().display()),
            ));
        }
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "Nothing found",
                "none of the apps NGplus knows has settings on this PC",
            ));
        }
        let count = self.chosen().count();
        let mut summary = plural(count, "app");
        if self.wifi && self.networks > 0 {
            summary.push_str(&format!(" · {}", plural(self.networks, "Wi-Fi network")));
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        self.look()?;
        // Asked again: the preview may be a while ago.
        self.running = crate::process::running_programs();
        let sets = self.sets();
        let done = folders::copy_sets(
            ctx,
            &self.backup.extras_dir(),
            &self.backup.extra_lists_dir(),
            &sets,
            "Saving app settings",
            (0.0, 0.9),
        )?;
        let mut report = StepReport::new(format!(
            "{} · {} copied · {} unchanged",
            plural(sets.len(), "app"),
            plural(done.copied, "file"),
            done.unchanged
        ));
        report.warnings = folders::error_summary(&done.errors);
        for (e, _) in self.chosen() {
            if self.is_open(e) {
                report.warnings.push(format!(
                    "{} was open. Close it and back up again if you changed something in it",
                    e.name
                ));
            }
        }
        crate::error::write_toml(
            list_file(&self.backup),
            &SavedExtras {
                extra: sets
                    .into_iter()
                    .map(|s| SavedExtra {
                        id: s.saved.dir.clone(),
                        folder: s.saved,
                    })
                    .collect(),
            },
        )?;
        let mut manifest = self.backup.manifest_or_new();
        manifest.app_settings = Some(self.chosen().count());
        manifest.app_settings_bytes = Some(self.chosen().map(|(_, s)| s.bytes()).sum());
        manifest.touch();
        // Before the networks: the admin helper only writes into a backup.
        self.backup.write_manifest(&manifest)?;
        if self.wifi && self.networks > 0 {
            ctx.progress(0.95, "Saving Wi-Fi networks…");
            match crate::wifi::back_up(&self.backup) {
                Ok(n) => {
                    ctx.log(format!("saved {}", plural(n, "Wi-Fi network")));
                    report
                        .summary
                        .push_str(&format!(" · {}", plural(n, "Wi-Fi network")));
                }
                Err(e) => report
                    .warnings
                    .push(format!("The Wi-Fi networks weren't saved: {e}")),
            }
        }
        ctx.progress(1.0, "Done");
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Restore

/// After reset: puts the app settings back. A different file that is already
/// there is kept as "… (before NGplus)".
pub struct ExtrasRestore {
    backup: BackupDir,
    extras: Vec<SavedExtra>,
}

/// Why an app's settings can't go back yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// The Store app never ran here, so its folder isn't there.
    NotOpened,
    Running,
}

impl ExtrasRestore {
    pub fn new(backup: BackupDir) -> Self {
        let extras = saved(&backup);
        ExtrasRestore { backup, extras }
    }

    pub fn is_empty(&self) -> bool {
        self.extras.is_empty()
    }

    fn restore(&self, extra: &SavedExtra, span: (f32, f32)) -> FoldersRestore {
        FoldersRestore::from_dir(
            self.backup.extras_dir(),
            vec![extra.folder.clone()],
            Conflict::KeepBoth,
        )
        .with_lists(self.backup.extra_lists_dir())
        .progress_as("Restoring app settings", span)
    }
}

fn wait(extra: &SavedExtra, running: &HashSet<String>) -> Option<Wait> {
    let rule = find(&extra.id)?;
    if !rule.program.is_empty() && running.contains(&rule.program.to_lowercase()) {
        return Some(Wait::Running);
    }
    // The app's own folder, one above the one with its data.
    let missing = extra.folder.target().parent().is_some_and(|p| !p.is_dir());
    (rule.store_app && missing).then_some(Wait::NotOpened)
}

fn wait_text(name: &str, wait: Wait) -> String {
    match wait {
        Wait::NotOpened => format!(
            "Open {name} once and close it, then restore again with only App settings ticked"
        ),
        Wait::Running => {
            format!(
                "{name} is running, maybe in the background. Close it (or restart the PC), then restore again with only App settings ticked"
            )
        }
    }
}

impl Step for ExtrasRestore {
    fn title(&self) -> String {
        "Restore app settings".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        self.extras
            .iter()
            .map(|e| SpaceNeed {
                path: e.folder.target(),
                bytes: e.folder.bytes,
            })
            .collect()
    }

    fn preview(&mut self) -> Result<Preview> {
        let running = crate::process::running_programs();
        let mut items = Vec::new();
        for e in &self.extras {
            if let Some(w) = wait(e, &running) {
                items.push(PreviewItem::new(
                    ItemKind::Warning,
                    &e.folder.name,
                    wait_text(&e.folder.name, w),
                ));
                continue;
            }
            items.extend(self.restore(e, (0.0, 1.0)).preview()?.items);
        }
        Ok(Preview {
            summary: plural(self.extras.len(), "app"),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let running = crate::process::running_programs();
        let mut report = StepReport::default();
        let mut done = 0;
        let count = self.extras.len().max(1) as f32;
        for (i, e) in self.extras.iter().enumerate() {
            ctx.check_cancelled()?;
            if let Some(w) = wait(e, &running) {
                report.manual.push(ManualItem {
                    name: format!("{} settings", e.folder.name),
                    detail: wait_text(&e.folder.name, w),
                    url: None,
                });
                continue;
            }
            let span = (i as f32 / count, (i + 1) as f32 / count * 0.99);
            let part = self.restore(e, span).run(ctx)?;
            ctx.log(format!("{}: {}", e.folder.name, part.summary));
            report.warnings.extend(part.warnings);
            done += 1;
        }
        ctx.progress(1.0, "Done");
        report.summary = format!("Settings of {} restored", plural(done, "app"));
        if done < self.extras.len() {
            report
                .summary
                .push_str(&format!(" · {} waiting for you", self.extras.len() - done));
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.run(&StepContext::new(0, &tx, &cancel, &log)).unwrap()
    }

    fn extra(id: &str, path: PathBuf) -> Extra {
        Extra {
            id: id.into(),
            name: format!("App {id}"),
            path: path.display().to_string(),
            exclude: vec!["logs".into()],
            program: String::new(),
            store_app: false,
            debloat: None,
            note: String::new(),
        }
    }

    #[test]
    fn the_catalog_makes_sense() {
        let mut ids = HashSet::new();
        for e in catalog() {
            assert!(ids.insert(&e.id), "{} twice", e.id);
            assert!(e.path.starts_with('%'), "{}", e.path);
            assert!(folders::exclude_set(&e.exclude).is_ok(), "{}", e.id);
            // The id is a folder name in the backup.
            assert!(e.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            assert_ne!(e.id, "lists");
            assert!(e.program.is_empty() || e.program.ends_with(".exe"));
            if let Some(id) = &e.debloat {
                assert!(crate::debloat::catalog().find(id).is_some(), "{id}");
            }
            assert_eq!(e.store_app, e.path.contains(r"\Packages\"), "{}", e.id);
        }
    }

    #[test]
    fn settings_come_back_and_the_new_ones_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        fs::create_dir_all(one.join("logs")).unwrap();
        fs::create_dir_all(&two).unwrap();
        fs::write(one.join("notes.sqlite"), "my notes").unwrap();
        fs::write(one.join(r"logs\x.txt"), "log").unwrap();
        fs::write(two.join("settings.json"), "{}").unwrap();
        let backup = BackupDir::new(dir.path().join("backup"));
        let list = vec![
            extra("one", one.clone()),
            extra("two", two.clone()),
            extra("gone", dir.path().join("gone")),
        ];
        let mut step = ExtrasBackup::with(backup.clone(), list);
        step.set_left_out(vec!["TWO".into()]);
        let preview = step.preview().unwrap();
        assert!(preview.summary.starts_with("1 app"), "{}", preview.summary);
        assert_eq!(step.choices().len(), 2);
        run(&mut step);
        assert_eq!(backup.read_manifest().unwrap().app_settings, Some(1));
        assert!(has_data(&backup));
        assert_eq!(saved(&backup).len(), 1);

        // The new Windows: the app already made an empty database, with a
        // log that belongs to that one.
        fs::remove_dir_all(&one).unwrap();
        fs::create_dir_all(&one).unwrap();
        fs::write(one.join("notes.sqlite"), "new, empty").unwrap();
        fs::write(one.join("notes.sqlite-wal"), "log of the empty one").unwrap();
        let report = run(&mut ExtrasRestore::new(backup));
        assert_eq!(report.warnings, Vec::<String>::new());
        assert_eq!(
            fs::read_to_string(one.join("notes.sqlite")).unwrap(),
            "my notes"
        );
        assert!(one.join("notes (before NGplus).sqlite").exists());
        assert!(!one.join("notes.sqlite-wal").exists());
        assert!(one.join("notes (before NGplus).sqlite-wal").exists());
        assert!(!one.join("logs").exists());
    }

    #[test]
    fn a_store_app_has_to_be_opened_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = SavedExtra {
            id: "sticky_notes".into(),
            folder: SavedFolder {
                name: "Sticky Notes".into(),
                path: dir.path().join(r"Pkg\LocalState").display().to_string(),
                dir: "sticky_notes".into(),
                files: 1,
                bytes: 1,
                exclude: Vec::new(),
            },
        };
        let none = HashSet::new();
        assert_eq!(wait(&e, &none), Some(Wait::NotOpened));
        fs::create_dir_all(dir.path().join("Pkg")).unwrap();
        assert_eq!(wait(&e, &none), None);
        let open = HashSet::from(["microsoft.notes.exe".to_string()]);
        assert_eq!(wait(&e, &open), Some(Wait::Running));
        e.id = "from a newer version".into();
        assert_eq!(wait(&e, &open), None);
    }
}
