//! Saves of the Goldberg Steam emulator and its maintained fork, gbe_fork.
//!
//! The emulator keeps each game's Steam Cloud files, achievements and stats
//! in one folder per Steam app ID under `%APPDATA%\Goldberg SteamEmu Saves`
//! (gbe_fork: `%APPDATA%\GSE Saves`), next to its own `settings` folder.
//! Ludusavi's game list doesn't include those paths, so NGplus copies them
//! itself into `<backup>\goldberg` and back after the reset. They sit under
//! `%APPDATA%`, so a new Windows user name needs no redirect.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use globset::GlobSet;
use serde::Deserialize;

use crate::backup_dir::{BackupDir, plural};
use crate::error::Result;
use crate::folders::{
    self, Conflict, CopyJob, FolderScan, FoldersRestore, SavedFolder, SavedFolders,
};
use crate::job::StepContext;
use crate::paths::format_bytes;
use crate::saves::{Change, GameSave};
use crate::verify::Damaged;

const TOOLS_DATA: &str = include_str!("../../../data/tools.toml");

/// A folder the emulator keeps its saves in (`data/tools.toml`).
#[derive(Debug, Clone, Deserialize)]
pub struct GoldbergRoot {
    /// Short name that tells the folders apart in lists.
    pub label: String,
    /// With `%VAR%`s.
    pub path: String,
}

pub fn roots() -> Vec<GoldbergRoot> {
    #[derive(Deserialize)]
    struct Tools {
        goldberg: Goldberg,
    }
    #[derive(Deserialize)]
    struct Goldberg {
        folders: Vec<GoldbergRoot>,
    }
    toml::from_str::<Tools>(TOOLS_DATA)
        .expect("data/tools.toml is valid")
        .goldberg
        .folders
}

/// One folder of Goldberg saves: a game's, or the emulator's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldbergSave {
    /// Shown in lists, and how the user leaves it out; unique.
    pub name: String,
    pub app_id: Option<u32>,
    /// Where it is, with `%VAR%`s.
    pub path: String,
    /// Where the copy goes inside `<backup>\goldberg`.
    pub dir: String,
    pub scan: FolderScan,
}

impl GoldbergSave {
    pub fn bytes(&self) -> u64 {
        self.scan.bytes()
    }

    pub fn source(&self) -> PathBuf {
        PathBuf::from(crate::paths::expand_env(&self.path))
    }

    /// As a row in the game saves list.
    pub fn to_game(&self) -> GameSave {
        GameSave {
            name: self.name.clone(),
            bytes: self.bytes(),
            files: self.scan.files.len(),
            registry: 0,
            change: Change::New,
            ignored: false,
            errors: Vec::new(),
        }
    }
}

/// Finds the Goldberg save folders that hold files. `names` gives game names
/// for Steam app IDs; IDs it doesn't know show as "Steam app 480".
pub fn find(
    roots: &[GoldbergRoot],
    names: impl FnOnce(&BTreeSet<u32>) -> BTreeMap<u32, String>,
) -> Vec<GoldbergSave> {
    struct Found {
        root_index: usize,
        label: String,
        root: PathBuf,
        sub: String,
        app_id: Option<u32>,
        scan: FolderScan,
    }
    let mut found = Vec::new();
    for (root_index, root) in roots.iter().enumerate() {
        let base = PathBuf::from(crate::paths::expand_env(&root.path));
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        let mut subs: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        subs.sort_by_key(|s| s.to_lowercase());
        for sub in subs {
            let scan = folders::scan(&base.join(&sub), &GlobSet::empty());
            if scan.files.is_empty() {
                continue;
            }
            let app_id = sub
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| sub.parse().ok())
                .flatten();
            found.push(Found {
                root_index,
                label: root.label.clone(),
                root: base.clone(),
                sub,
                app_id,
                scan,
            });
        }
    }
    let ids: BTreeSet<u32> = found.iter().filter_map(|f| f.app_id).collect();
    let names = if ids.is_empty() {
        BTreeMap::new()
    } else {
        names(&ids)
    };

    let mut taken = BTreeSet::new();
    let mut saves: Vec<(usize, GoldbergSave)> = found
        .into_iter()
        .map(|f| {
            let base = match f.app_id {
                Some(id) => format!(
                    "{} ({})",
                    names
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| format!("Steam app {id}")),
                    f.label
                ),
                None if f.sub.eq_ignore_ascii_case("settings") => format!("{} settings", f.label),
                None => format!("{} {}", f.label, f.sub),
            };
            // Two IDs with the same name (a demo and the full game).
            let name = if taken.insert(base.to_lowercase()) {
                base
            } else {
                format!("{base} · {}", f.sub)
            };
            let root_name = f
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.label.clone());
            let save = GoldbergSave {
                name,
                app_id: f.app_id,
                path: crate::paths::contract_env(&f.root.join(&f.sub).to_string_lossy()),
                dir: format!(r"{root_name}\{}", f.sub),
                scan: f.scan,
            };
            (f.root_index, save)
        })
        .collect();
    // Per folder: games by name, then the emulator's settings.
    saves.sort_by_key(|(root, g)| (*root, g.app_id.is_none(), g.name.to_lowercase()));
    saves.into_iter().map(|(_, g)| g).collect()
}

/// Game names for Steam app IDs, from Ludusavi's game list when it's on this
/// PC (it lists the Steam ID of most games).
pub fn names_from_ludusavi(ids: &BTreeSet<u32>) -> BTreeMap<u32, String> {
    crate::saves::manifest_paths()
        .into_iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|text| names_from_manifest(&text, ids))
        .unwrap_or_default()
}

/// Reads `steam: id:` under each game in Ludusavi's `manifest.yaml`:
///
/// ```yaml
/// Spacewar:
///   steam:
///     id: 480
/// ```
pub fn names_from_manifest(text: &str, ids: &BTreeSet<u32>) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    let mut game: Option<String> = None;
    let mut in_steam = false;
    for line in text.lines() {
        if out.len() == ids.len() {
            break;
        }
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            game = top_level_key(line);
            in_steam = false;
        } else if line == "  steam:" {
            in_steam = true;
        } else if in_steam {
            if let Some(rest) = line.strip_prefix("    id: ")
                && let Ok(id) = rest.trim().parse::<u32>()
                && ids.contains(&id)
                && let Some(name) = &game
            {
                out.entry(id).or_insert_with(|| name.clone());
            }
            if !line.starts_with("    ") {
                in_steam = false;
            }
        }
    }
    out
}

/// `Name:`, `"Name: Subtitle":` or `'It''s':` → the name.
fn top_level_key(line: &str) -> Option<String> {
    let key = line.strip_suffix(':')?;
    if let Some(inner) = key.strip_prefix('"').and_then(|k| k.strip_suffix('"')) {
        return Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    if let Some(inner) = key.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')) {
        return Some(inner.replace("''", "'"));
    }
    (!key.is_empty()).then(|| key.to_string())
}

fn list_file(base: &Path) -> PathBuf {
    base.join("goldberg.toml")
}

/// Bytes a backup into `base` writes: files unchanged since the last backup
/// take no new room.
pub(crate) fn bytes_to_copy(base: &Path, saves: &[&GoldbergSave]) -> u64 {
    let damaged = &Damaged::read(base.parent().unwrap_or(base));
    saves
        .iter()
        .flat_map(|g| {
            let dir = base.join(&g.dir);
            g.scan
                .files
                .iter()
                .filter(move |f| !damaged.is_good_copy(&dir.join(&f.rel), f))
        })
        .map(|f| f.size)
        .sum()
}

/// What a backup copied.
#[derive(Debug, Default)]
pub(crate) struct Copied {
    pub copied: usize,
    pub unchanged: usize,
    pub errors: Vec<String>,
}

/// Copies the chosen saves into `base` (`<backup>\goldberg`) and writes the
/// list restoring reads. Files unchanged since the last backup are skipped.
pub(crate) fn back_up(
    ctx: &StepContext,
    base: &Path,
    saves: &[&GoldbergSave],
    span: (f32, f32),
) -> Result<Copied> {
    if saves.is_empty() && !base.exists() {
        return Ok(Copied::default());
    }
    let mut out = Copied::default();
    let mut jobs = Vec::new();
    let damaged = Damaged::read(base.parent().unwrap_or(base));
    for g in saves {
        let (from, to) = (g.source(), base.join(&g.dir));
        for f in &g.scan.files {
            if damaged.is_good_copy(&to.join(&f.rel), f) {
                out.unchanged += 1;
            } else {
                jobs.push(CopyJob::new(from.join(&f.rel), to.join(&f.rel), f.clone()));
            }
        }
    }
    if !saves.is_empty() {
        ctx.log(format!(
            "copying {} of Goldberg emulator saves to {} ({} unchanged since the last backup)",
            plural(jobs.len(), "file"),
            base.display(),
            out.unchanged
        ));
    }
    let (copied, _, errors) =
        folders::copy_all(ctx, &jobs, "Copying Goldberg emulator saves", span)?;
    if errors.is_empty() {
        damaged.copied(jobs.iter().map(CopyJob::to))?;
    }
    out.copied = copied;
    out.errors = errors;
    // Only what was chosen this time is restored, even if an older backup
    // left more folders here.
    crate::error::write_toml(
        list_file(base),
        &SavedFolders {
            folders: saves
                .iter()
                .map(|g| SavedFolder {
                    name: g.name.clone(),
                    path: g.path.clone(),
                    dir: g.dir.clone(),
                    files: g.scan.files.len(),
                    bytes: g.bytes(),
                    exclude: Vec::new(),
                })
                .collect(),
        },
    )?;
    Ok(out)
}

/// The Goldberg save folders in a backup.
pub fn saved(backup: &BackupDir) -> Vec<SavedFolder> {
    let file = list_file(&backup.goldberg_dir());
    if !file.is_file() {
        return Vec::new();
    }
    crate::error::read_toml::<SavedFolders>(file)
        .map(|s| s.folders)
        .unwrap_or_default()
}

/// Restores the backup's Goldberg saves. A different file already on this PC
/// is kept under a new name ("… (before NGplus)") before the backup copy
/// goes in its place, so nothing is lost.
pub(crate) fn restore_step(backup: &BackupDir, span: (f32, f32)) -> Option<FoldersRestore> {
    let folders = saved(backup);
    (!folders.is_empty()).then(|| {
        FoldersRestore::from_dir(backup.goldberg_dir(), folders, Conflict::KeepBoth)
            .progress_as("Restoring Goldberg emulator saves", span)
    })
}

/// "3 Goldberg emulator saves · 12 MB"
pub(crate) fn describe(count: usize, bytes: u64) -> String {
    format!(
        "{} · {}",
        plural(count, "Goldberg emulator save"),
        format_bytes(bytes)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Step;
    use std::fs;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn ctx_do<T>(f: impl FnOnce(&StepContext) -> T) -> T {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        f(&StepContext::new(0, &tx, &cancel, &log))
    }

    #[test]
    fn tools_data_lists_both_emulators() {
        let roots = roots();
        let paths: Vec<&str> = roots.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [r"%APPDATA%\Goldberg SteamEmu Saves", r"%APPDATA%\GSE Saves"]
        );
    }

    #[test]
    fn names_come_from_the_manifest() {
        let manifest = "\
Example Quest:
  files:
    \"<base>/save\":
      tags:
        - save
  steam:
    id: 1234
\"Quest: Director's Cut\":
  installDir:
    Quest: {}
  steam:
    id: 99
'It''s Spacewar':
  steam:
    id: 480
Spacewar Demo:
  steam:
    id: 480
Other:
  steamExtra:
    - 5
";
        let ids: BTreeSet<u32> = [99, 480, 1234, 5].into();
        let names = names_from_manifest(manifest, &ids);
        assert_eq!(names[&1234], "Example Quest");
        assert_eq!(names[&99], "Quest: Director's Cut");
        assert_eq!(names[&480], "It's Spacewar", "the first game with the ID");
        assert!(
            !names.contains_key(&5),
            "steamExtra isn't the game's own ID"
        );
    }

    #[test]
    fn finds_games_and_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("Goldberg SteamEmu Saves");
        let new = tmp.path().join("GSE Saves");
        write(&old.join(r"480\remote\save.dat"), "old save");
        write(&old.join(r"settings\account_name.txt"), "player");
        write(&new.join(r"480\remote\save.dat"), "new save");
        write(&new.join(r"777\achievements.json"), "{}");
        fs::create_dir_all(new.join("12345")).unwrap(); // empty: skipped
        write(&new.join("stray.txt"), "x"); // loose file: not a save folder
        let roots = [
            GoldbergRoot {
                label: "Goldberg".into(),
                path: old.display().to_string(),
            },
            GoldbergRoot {
                label: "GSE".into(),
                path: new.display().to_string(),
            },
        ];
        let found = find(&roots, |ids| {
            assert_eq!(ids, &BTreeSet::from([480, 777]));
            BTreeMap::from([(480, "Spacewar".to_string())])
        });
        let names: Vec<&str> = found.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Spacewar (Goldberg)",
                "Goldberg settings",
                "Spacewar (GSE)",
                "Steam app 777 (GSE)"
            ],
            "games by name, settings last"
        );
        assert_eq!(found[0].dir, r"Goldberg SteamEmu Saves\480");
        assert_eq!(found[0].source(), old.join("480"));
        assert_eq!(found[3].to_game().files, 1);
    }

    #[test]
    fn backup_then_restore_keeps_the_newer_file() {
        let tmp = tempfile::tempdir().unwrap();
        let saves = tmp.path().join("GSE Saves");
        write(&saves.join(r"480\remote\slot1.sav"), "from before");
        write(&saves.join(r"480\stats\kills"), "12");
        let roots = [GoldbergRoot {
            label: "GSE".into(),
            path: saves.display().to_string(),
        }];
        let found = find(&roots, |_| BTreeMap::new());
        let backup = BackupDir::new(tmp.path().join("NewGamePlus"));
        let chosen: Vec<&GoldbergSave> = found.iter().collect();
        assert_eq!(bytes_to_copy(&backup.goldberg_dir(), &chosen), 13);

        let copied =
            ctx_do(|ctx| back_up(ctx, &backup.goldberg_dir(), &chosen, (0.0, 1.0))).unwrap();
        assert_eq!((copied.copied, copied.unchanged), (2, 0));
        assert!(copied.errors.is_empty());
        assert_eq!(bytes_to_copy(&backup.goldberg_dir(), &chosen), 0);
        let again =
            ctx_do(|ctx| back_up(ctx, &backup.goldberg_dir(), &chosen, (0.0, 1.0))).unwrap();
        assert_eq!((again.copied, again.unchanged), (0, 2));

        // "Reset": stats gone, and the game made a fresh slot1 on first start.
        fs::remove_dir_all(saves.join(r"480\stats")).unwrap();
        write(&saves.join(r"480\remote\slot1.sav"), "fresh");
        assert_eq!(saved(&backup).len(), 1);
        let mut step = restore_step(&backup, (0.0, 1.0)).unwrap();
        let preview = step.preview().unwrap();
        assert!(
            preview
                .items
                .iter()
                .any(|i| i.kind == crate::job::ItemKind::Change),
            "{:?}",
            preview.items
        );
        let report = ctx_do(|ctx| step.run(ctx)).unwrap();
        assert!(
            report.summary.starts_with("2 files restored"),
            "{}",
            report.summary
        );
        assert_eq!(
            fs::read_to_string(saves.join(r"480\stats\kills")).unwrap(),
            "12"
        );
        assert_eq!(
            fs::read_to_string(saves.join(r"480\remote\slot1.sav")).unwrap(),
            "from before"
        );
        assert_eq!(
            fs::read_to_string(saves.join(r"480\remote\slot1 (before NGplus).sav")).unwrap(),
            "fresh",
            "the file on this PC is kept"
        );
    }

    #[test]
    fn left_out_folders_are_not_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let saves = tmp.path().join("GSE Saves");
        write(&saves.join(r"480\a.sav"), "a");
        write(&saves.join(r"777\b.sav"), "b");
        let roots = [GoldbergRoot {
            label: "GSE".into(),
            path: saves.display().to_string(),
        }];
        let found = find(&roots, |_| BTreeMap::new());
        let backup = BackupDir::new(tmp.path().join("NewGamePlus"));
        let all: Vec<&GoldbergSave> = found.iter().collect();
        ctx_do(|ctx| back_up(ctx, &backup.goldberg_dir(), &all, (0.0, 1.0))).unwrap();
        // The next backup leaves 777 out.
        ctx_do(|ctx| back_up(ctx, &backup.goldberg_dir(), &all[..1], (0.0, 1.0))).unwrap();
        let names: Vec<String> = saved(&backup).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Steam app 480 (GSE)"]);
        // Nothing found and nothing backed up before: no folder is made.
        let empty = BackupDir::new(tmp.path().join("Other"));
        ctx_do(|ctx| back_up(ctx, &empty.goldberg_dir(), &[], (0.0, 1.0))).unwrap();
        assert!(!empty.goldberg_dir().exists());
        assert!(restore_step(&empty, (0.0, 1.0)).is_none());
    }
}
