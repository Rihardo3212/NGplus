//! "Check backup": reads every file of a backup back from the drive and
//! compares it with the original, before a reset wipes the originals. It only
//! reads the files, and leaves a list of the damaged ones ([`Damaged`]) in the
//! backup.

use std::collections::{BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use globset::GlobSet;

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::folders::{self, FileEntry, SavedFolder};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::paths::format_bytes;

/// The damaged copies the last check found, in `<backup>\damaged.txt`. Their
/// size and date still look right, so a backup would skip them as unchanged;
/// with this list it copies them again.
pub(crate) struct Damaged {
    root: PathBuf,
    /// Paths in the backup, in lower case.
    files: BTreeSet<String>,
}

impl Damaged {
    pub(crate) fn read(root: &Path) -> Self {
        let files = std::fs::read_to_string(root.join("damaged.txt"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        Damaged {
            root: root.to_path_buf(),
            files,
        }
    }

    fn key(&self, copy: &Path) -> Option<String> {
        let rel = copy.strip_prefix(&self.root).ok()?;
        Some(rel.to_string_lossy().replace('/', "\\").to_lowercase())
    }

    /// Whether `copy` is an undamaged copy of `entry`.
    pub(crate) fn is_good_copy(&self, copy: &Path, entry: &FileEntry) -> bool {
        folders::same_file(copy, entry)
            && (self.files.is_empty() || !self.key(copy).is_some_and(|k| self.files.contains(&k)))
    }

    /// Takes files off the list that were copied again.
    pub(crate) fn copied<'a>(mut self, copies: impl Iterator<Item = &'a Path>) -> Result<()> {
        let before = self.files.len();
        for key in copies.filter_map(|c| self.key(c)).collect::<Vec<_>>() {
            self.files.remove(&key);
        }
        if self.files.len() == before {
            return Ok(());
        }
        self.write()
    }

    fn write(&self) -> Result<()> {
        let file = self.root.join("damaged.txt");
        if self.files.is_empty() && !file.exists() {
            return Ok(());
        }
        let lines: Vec<&str> = self.files.iter().map(String::as_str).collect();
        crate::error::write_string(file, &lines.join("\n"))
    }
}

/// A file in the backup and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pair {
    copy: PathBuf,
    /// `None`: nothing on this PC to compare with; only read back.
    original: Option<PathBuf>,
    size: u64,
}

/// What a kind of backup data holds.
#[derive(Debug, Clone, Default)]
struct Group {
    name: String,
    pairs: Vec<Pair>,
    /// Files on this PC that aren't in the backup.
    added: Vec<PathBuf>,
}

impl Group {
    fn bytes(&self) -> u64 {
        self.pairs.iter().map(|p| p.size).sum()
    }
}

/// One copied folder: its files, and what was added on the PC since.
fn folder_group(base: &Path, lists: Option<&Path>, folder: &SavedFolder) -> Group {
    let dir = base.join(&folder.dir);
    let target = folder.target();
    let files: Vec<FileEntry> = lists
        .and_then(|l| crate::file_list::read(l, &folder.dir))
        .map(|l| l.files)
        .unwrap_or_else(|| folders::scan(&dir, &GlobSet::empty()).files);
    let known: HashSet<String> = files
        .iter()
        .map(|f| crate::file_list::key(&f.rel))
        .collect();
    let added = match folders::exclude_set(&folder.exclude) {
        Ok(exclude) if target.is_dir() => folders::scan_source(&target, &exclude)
            .files
            .into_iter()
            .filter(|f| !known.contains(&crate::file_list::key(&f.rel)))
            .map(|f| target.join(f.rel))
            .collect(),
        _ => Vec::new(),
    };
    Group {
        name: folder.name.clone(),
        pairs: files
            .into_iter()
            .map(|f| Pair {
                copy: dir.join(&f.rel),
                original: Some(target.join(&f.rel)),
                size: f.size,
            })
            .collect(),
        added,
    }
}

/// The text of a YAML scalar as Ludusavi writes it.
fn unquote(text: &str) -> String {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) else {
        return text.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let digits = match chars.next() {
            Some('x') => 2,
            Some('u') => 4,
            Some('U') => 8,
            Some(other) => {
                out.push(other);
                continue;
            }
            None => break,
        };
        let code: String = chars.by_ref().take(digits).collect();
        out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
    }
    out
}

fn is_drive_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

/// The files a Ludusavi `mapping.yaml` lists. `game` is the folder it is in.
fn mapping_pairs(game: &Path, text: &str) -> Vec<Pair> {
    // `drive-C: "C:"`: the folder each drive's files are in.
    let mut drives: Vec<(String, String)> = Vec::new();
    // (backup's folder, path, size)
    let mut files: Vec<(String, String, u64)> = Vec::new();
    let mut backups: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some((key, value)) = line.split_once(": ")
            && key.starts_with("drive-")
        {
            drives.push((key.to_string(), unquote(value)));
            continue;
        }
        if let Some(name) = line.strip_prefix("- name:") {
            backups.push(unquote(name));
            continue;
        }
        let line = line.strip_prefix(": ").unwrap_or(line);
        if let Some(size) = line.strip_prefix("size:") {
            if let (Some(file), Ok(size)) = (files.last_mut(), size.trim().parse()) {
                file.2 = size;
            }
            continue;
        }
        // A file: a YAML key, or after `? ` when it's long.
        let path = match line.strip_prefix("? ") {
            Some(long) => unquote(long),
            None => match line.strip_suffix(':') {
                Some(key) => unquote(key),
                None => continue,
            },
        };
        if is_drive_path(&path)
            && let Some(backup) = backups.last()
        {
            files.push((backup.clone(), path, 0));
        }
    }
    let newest = backups.last().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for zip in backups.iter().filter(|b| b.ends_with(".zip")) {
        let copy = game.join(zip);
        let size = std::fs::metadata(&copy).map(|m| m.len()).unwrap_or(0);
        out.push(Pair {
            copy,
            original: None,
            size,
        });
    }
    for (backup, path, size) in files {
        if backup.ends_with(".zip") {
            continue;
        }
        let (drive, rest) = path.split_at(2);
        let folder = drives
            .iter()
            .find(|(_, d)| d.eq_ignore_ascii_case(drive))
            .map(|(f, _)| f.clone())
            .unwrap_or_else(|| format!("drive-{}", &drive[..1]));
        let mut copy = game.to_path_buf();
        if backup != "." {
            copy.push(&backup);
        }
        copy.push(folder);
        copy.extend(rest.split('/').filter(|p| !p.is_empty()));
        out.push(Pair {
            copy,
            original: (backup == newest).then(|| PathBuf::from(path.replace('/', "\\"))),
            size,
        });
    }
    out
}

fn saves_group(backup: &BackupDir) -> Group {
    let mut pairs = Vec::new();
    for game in std::fs::read_dir(backup.saves_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        if let Ok(text) = std::fs::read_to_string(game.path().join("mapping.yaml")) {
            pairs.extend(mapping_pairs(&game.path(), &text));
        }
    }
    Group {
        name: "Game saves".into(),
        pairs,
        added: Vec::new(),
    }
}

/// Everything in the backup that can be compared.
fn groups(backup: &BackupDir) -> Vec<Group> {
    let mut out = vec![saves_group(backup)];
    out.extend(
        crate::goldberg::saved(backup)
            .iter()
            .map(|f| folder_group(&backup.goldberg_dir(), None, f)),
    );
    if let Ok(saved) = folders::read_saved(backup) {
        let lists = backup.folder_lists_dir();
        out.extend(
            saved
                .folders
                .iter()
                .map(|f| folder_group(&backup.folders_dir(), Some(&lists), f)),
        );
    }
    let lists = backup.extra_lists_dir();
    out.extend(
        crate::extras::saved(backup)
            .iter()
            .map(|e| folder_group(&backup.extras_dir(), Some(&lists), &e.folder)),
    );
    out.retain(|g| !g.pairs.is_empty() || !g.added.is_empty());
    out
}

// ---------------------------------------------------------------------------
// Reading

/// Reads a file in big pieces.
struct Pieces {
    file: File,
    buffer: Vec<u8>,
    /// Where the aligned part of `buffer` starts.
    start: usize,
    done: bool,
}

const PIECE: usize = 1024 * 1024;
/// Every drive's sector size divides this.
const ALIGN: usize = 4096;

impl Pieces {
    fn new(file: File) -> Self {
        let buffer = vec![0; PIECE + ALIGN];
        let start = buffer.as_ptr().align_offset(ALIGN).min(ALIGN);
        Pieces {
            file,
            buffer,
            start,
            done: false,
        }
    }

    fn open(path: &Path) -> std::io::Result<Self> {
        File::open(path).map(Pieces::new)
    }

    /// Straight from the drive. Windows still has a file that was just
    /// written in memory, and reading that says nothing about the drive.
    #[cfg(windows)]
    fn open_from_drive(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(path)
            .map(Pieces::new)
            // Some network drives don't know the flag.
            .or_else(|_| Pieces::open(path))
    }

    #[cfg(not(windows))]
    fn open_from_drive(path: &Path) -> std::io::Result<Self> {
        OpenOptions::new().read(true).open(path).map(Pieces::new)
    }

    /// The next piece; empty at the end.
    fn next(&mut self) -> std::io::Result<&[u8]> {
        if self.done {
            return Ok(&[]);
        }
        let room = &mut self.buffer[self.start..self.start + PIECE];
        // Without Windows' cache every read has to start at a whole sector,
        // so a short one (only the last is) ends the file.
        let read = self.file.read(room)?;
        self.done = read < PIECE;
        Ok(&self.buffer[self.start..self.start + read])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// The copy and the original are the same.
    Same,
    /// The original is gone, in use or was changed since; the copy reads
    /// fine.
    Readable {
        changed: bool,
    },
    Missing,
    /// Same size and date as the original, but not the same content, or not
    /// the size it should have.
    Different,
    Unreadable(String),
}

/// Reads one copy back. `tick` gets the bytes read so far.
fn check(pair: &Pair, ctx: &StepContext, mut tick: impl FnMut(u64)) -> Result<Found> {
    let Ok(meta) = std::fs::metadata(&pair.copy) else {
        return Ok(Found::Missing);
    };
    let mut copy = match Pieces::open_from_drive(&pair.copy) {
        Ok(c) => c,
        Err(e) => return Ok(Found::Unreadable(e.to_string())),
    };
    let entry = FileEntry {
        rel: PathBuf::new(),
        size: meta.len(),
        modified: meta.modified().ok(),
    };
    let original = pair.original.as_deref();
    let unchanged = original.is_some_and(|o| folders::same_file(o, &entry));
    let changed = original.is_some_and(|o| o.exists()) && !unchanged;
    // A file that is open in a program can't always be read; then the copy
    // is only read back.
    let mut other = original
        .filter(|_| unchanged)
        .and_then(|o| Pieces::open(o).ok());
    // The index of a database's log changes while the database is open,
    // without a new date. SQLite makes it again when it is needed.
    if pair.copy.to_string_lossy().ends_with("-shm") {
        other = None;
    }
    if !unchanged && meta.len() != pair.size {
        return Ok(Found::Different);
    }
    let mut read = 0;
    loop {
        ctx.check_cancelled()?;
        let piece = match copy.next() {
            Ok(p) => p,
            Err(e) => return Ok(Found::Unreadable(e.to_string())),
        };
        let mut lost = false;
        if let Some(o) = &mut other {
            match o.next() {
                Ok(original) if original != piece => return Ok(Found::Different),
                Ok(_) => {}
                Err(_) => lost = true,
            }
        }
        if lost {
            other = None;
        }
        read += piece.len() as u64;
        tick(read);
        if piece.is_empty() {
            break;
        }
    }
    if read != meta.len() {
        return Ok(Found::Unreadable("it ends too early".into()));
    }
    Ok(if other.is_some() {
        Found::Same
    } else {
        Found::Readable { changed }
    })
}

// ---------------------------------------------------------------------------
// The step

/// Reads a backup back and compares it with this PC.
pub struct CheckBackup {
    backup: BackupDir,
    groups: Option<Vec<Group>>,
}

impl CheckBackup {
    pub fn new(backup: BackupDir) -> Self {
        CheckBackup {
            backup,
            groups: None,
        }
    }

    fn look(&mut self) -> &[Group] {
        let backup = &self.backup;
        self.groups.get_or_insert_with(|| groups(backup))
    }

    /// The small files restoring starts from, when they can't be read.
    fn lists_problems(&self) -> Vec<String> {
        let b = &self.backup;
        let mut out = Vec::new();
        let mut test = |what: &str, file: PathBuf, result: std::result::Result<(), Error>| {
            if file.exists()
                && let Err(e) = result
            {
                out.push(format!("{what} can't be read: {e}"));
            }
        };
        test(
            "The list of apps",
            b.apps_dir().join("apps.toml"),
            crate::apps::read_saved(b).map(|_| ()),
        );
        test(
            "The list of folders",
            b.folders_dir().join("folders.toml"),
            folders::read_saved(b).map(|_| ()),
        );
        test(
            "The profile",
            b.profile(),
            crate::profile::Profile::load(&b.profile()).map(|_| ()),
        );
        test(
            "The list of settings",
            b.tweaks_wanted(),
            crate::error::read_toml::<toml::Table>(b.tweaks_wanted()).map(|_| ()),
        );
        out
    }
}

/// "a.txt, b.txt and 3 more"
fn some_names(files: &[PathBuf]) -> String {
    const SHOWN: usize = 3;
    let names: Vec<String> = files
        .iter()
        .take(SHOWN)
        .map(|f| f.display().to_string())
        .collect();
    let mut text = names.join(", ");
    if files.len() > SHOWN {
        text.push_str(&format!(" and {} more", files.len() - SHOWN));
    }
    text
}

impl Step for CheckBackup {
    fn title(&self) -> String {
        "Check the backup".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        self.backup.read_manifest()?;
        let groups = self.look();
        let files: usize = groups.iter().map(|g| g.pairs.len()).sum();
        let bytes: u64 = groups.iter().map(|g| g.bytes()).sum();
        let mut items: Vec<PreviewItem> = groups
            .iter()
            .map(|g| {
                PreviewItem::new(
                    ItemKind::Info,
                    &g.name,
                    format!(
                        "{} · {}",
                        plural(g.pairs.len(), "file"),
                        format_bytes(g.bytes())
                    ),
                )
            })
            .collect();
        items.push(PreviewItem::new(
            ItemKind::Info,
            "None of your files are changed",
            "every file is read back from the backup drive and compared with the one on this PC",
        ));
        Ok(Preview {
            summary: format!("Reads {} · {}", plural(files, "file"), format_bytes(bytes)),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        self.backup.read_manifest()?;
        let mut bad = self.lists_problems();
        let mut damaged = Damaged {
            root: self.backup.root().to_path_buf(),
            files: BTreeSet::new(),
        };
        let saves_dir = self.backup.saves_dir();
        let mut bad_saves = BTreeSet::new();
        let groups = self.look();
        let total: u64 = groups.iter().map(Group::bytes).sum::<u64>().max(1);
        let (mut done, mut files, mut same) = (0u64, 0usize, 0usize);
        let mut newer: Vec<PathBuf> = Vec::new();
        let mut last = SystemTime::UNIX_EPOCH;
        for group in groups {
            for pair in &group.pairs {
                let found = check(pair, ctx, |read| {
                    let due = last.elapsed().is_ok_and(|e| e.as_millis() > 200);
                    if due {
                        last = SystemTime::now();
                        ctx.progress(
                            (done + read) as f32 / total as f32,
                            format!(
                                "{} · {} of {}",
                                group.name,
                                format_bytes(done + read),
                                format_bytes(total)
                            ),
                        );
                    }
                })?;
                files += 1;
                done += pair.size;
                let copy = pair.copy.display();
                if matches!(found, Found::Different | Found::Unreadable(_)) {
                    damaged.files.extend(damaged.key(&pair.copy));
                    // Ludusavi makes these copies, and skips them by its own list.
                    if let Ok(rel) = pair.copy.strip_prefix(&saves_dir) {
                        bad_saves.extend(rel.iter().next().map(|game| saves_dir.join(game)));
                    }
                }
                let problem = match found {
                    Found::Same => {
                        same += 1;
                        None
                    }
                    Found::Readable { changed } => {
                        if changed {
                            newer.extend(pair.original.clone());
                        }
                        None
                    }
                    Found::Missing => Some(format!("{copy} is missing from the backup")),
                    Found::Different => Some(format!(
                        "{copy} isn't the same as the file it was made from"
                    )),
                    Found::Unreadable(e) => Some(format!("{copy} can't be read: {e}")),
                };
                if let Some(problem) = problem {
                    ctx.log(&problem);
                    bad.push(problem);
                }
            }
            newer.extend(group.added.iter().cloned());
        }
        damaged.write()?;
        for file in &newer {
            ctx.log(format!("newer than the backup: {}", file.display()));
        }
        ctx.progress(1.0, "Done");
        let mut summary = format!("{} read back", plural(files, "file"));
        summary.push_str(&match (bad.len(), files - same) {
            (0, 0) => " · all the same as on this PC".to_string(),
            (0, rest) => format!(" · no damage · {same} the same, {rest} only read"),
            (n, _) => format!(" · {}", plural(n, "problem")),
        });
        let mut report = StepReport::new(summary);
        let count = bad.len();
        report.warnings = bad.into_iter().take(5).collect();
        if count > 5 {
            report.warnings.push(format!(
                "…and {} more damaged or missing files, in the log",
                count - 5
            ));
        }
        if count > 0 {
            report.warnings.push(
                "Back up again before you reset; the damaged files are copied again. If it happens again, use another drive".into(),
            );
            report.warnings.extend(bad_saves.iter().map(|game| {
                format!(
                    "Delete {} first, so the backup makes new copies of these saves",
                    game.display()
                )
            }));
        }
        if !newer.is_empty() {
            report.warnings.push(format!(
                "{} changed or added since the backup: {}. Back up again to include {}",
                if newer.len() == 1 {
                    "1 file was".to_string()
                } else {
                    format!("{} files were", newer.len())
                },
                some_names(&newer),
                if newer.len() == 1 { "it" } else { "them" }
            ));
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::{FoldersBackup, FoldersRestore};
    use crate::profile::FolderSpec;
    use std::fs;

    fn run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.run(&StepContext::new(0, &tx, &cancel, &log)).unwrap()
    }

    struct Setup {
        _dir: tempfile::TempDir,
        source: PathBuf,
        backup: BackupDir,
        spec: FolderSpec,
    }

    /// A folder with a big and a small file, backed up.
    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Docs");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("small.txt"), "hello").unwrap();
        fs::write(source.join(r"sub\big.bin"), vec![7u8; 2 * PIECE + 11]).unwrap();
        fs::write(source.join(r"sub\exact.bin"), vec![9u8; PIECE]).unwrap();
        fs::write(source.join("empty.txt"), "").unwrap();
        fs::write(source.join("skip.tmp"), "left out").unwrap();
        let backup = BackupDir::new(dir.path().join("backup"));
        let spec = FolderSpec {
            name: "Docs".into(),
            path: source.display().to_string(),
            exclude: vec!["*.tmp".into()],
        };
        run(&mut FoldersBackup::new(backup.clone(), vec![spec.clone()]));
        Setup {
            _dir: dir,
            source,
            backup,
            spec,
        }
    }

    #[test]
    fn a_good_backup_has_no_problems() {
        let s = setup();
        let mut step = CheckBackup::new(s.backup);
        assert!(step.preview().unwrap().summary.starts_with("Reads 4 files"));
        let report = run(&mut step);
        assert_eq!(report.warnings, Vec::<String>::new());
        assert!(report.summary.contains("4 files read back · all the same"));
    }

    #[test]
    fn damaged_and_missing_copies_are_found() {
        let s = setup();
        let copy = s.backup.folders_dir().join("Docs");
        // One flipped byte, with the date kept: only reading finds it.
        let big = copy.join(r"sub\big.bin");
        let time = fs::metadata(&big).unwrap().modified().unwrap();
        let mut bytes = fs::read(&big).unwrap();
        bytes[2 * PIECE + 3] = 8;
        fs::write(&big, bytes).unwrap();
        let file = OpenOptions::new().write(true).open(&big).unwrap();
        file.set_modified(time).unwrap();
        fs::remove_file(copy.join("small.txt")).unwrap();
        let report = run(&mut CheckBackup::new(s.backup.clone()));
        assert!(report.summary.contains("2 problems"), "{}", report.summary);
        let text = report.warnings.join("\n");
        assert!(text.contains("small.txt is missing"), "{text}");
        assert!(text.contains("big.bin isn't the same"), "{text}");
        assert!(text.contains("Back up again before"), "{text}");

        // The next backup repairs both, though the size and date of the
        // damaged one look unchanged.
        let list = s.backup.root().join("damaged.txt");
        assert_eq!(
            fs::read_to_string(&list).unwrap(),
            r"folders\docs\sub\big.bin"
        );
        let again = run(&mut FoldersBackup::new(s.backup.clone(), vec![s.spec]));
        assert!(
            again.summary.contains("2 files copied"),
            "{}",
            again.summary
        );
        assert_eq!(fs::read_to_string(&list).unwrap(), "");
        let report = run(&mut CheckBackup::new(s.backup));
        assert_eq!(report.warnings, Vec::<String>::new());
    }

    #[test]
    fn newer_files_on_the_pc_are_named() {
        let s = setup();
        fs::write(s.source.join("small.txt"), "changed since").unwrap();
        fs::write(s.source.join("new.txt"), "x").unwrap();
        fs::write(s.source.join("other.tmp"), "still left out").unwrap();
        fs::remove_file(s.source.join("empty.txt")).unwrap();
        let report = run(&mut CheckBackup::new(s.backup));
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(report.warnings[0].starts_with("2 files were changed or added"));
        assert!(report.summary.contains("no damage"));
    }

    #[test]
    fn reads_ludusavi_mappings() {
        let text = "---\nname: \"It's a Game\"\ndrives:\n  drive-C: \"C:\"\n  drive-D: \"D:\"\nbackups:\n  - name: \".\"\n    when: \"2026-12-29T10:00:00Z\"\n    os: windows\n    files:\n      \"C:/Users/A/save \\\"1\\\".dat\":\n        hash: abc\n        size: 5\n      D:/Games/x.sav:\n        hash: def\n        size: 12\n      ? \"C:/a/very/long/\\u017E.sav\"\n      : hash: abc\n        size: 3\n    registry:\n      hash: ~\n    children: []\n";
        let game = Path::new(r"E:\saves\Game");
        let pairs = mapping_pairs(game, text);
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[0].copy, game.join("drive-C/Users/A/save \"1\".dat"));
        assert_eq!(
            pairs[0].original.as_deref(),
            Some(Path::new("C:\\Users\\A\\save \"1\".dat"))
        );
        assert_eq!((pairs[0].size, pairs[1].size, pairs[2].size), (5, 12, 3));
        assert_eq!(pairs[1].copy, game.join("drive-D/Games/x.sav"));
        assert_eq!(pairs[2].copy, game.join("drive-C/a/very/long/ž.sav"));
    }

    #[test]
    fn restoring_after_the_check_still_works() {
        let s = setup();
        fs::remove_dir_all(&s.source).unwrap();
        let report = run(&mut CheckBackup::new(s.backup.clone()));
        assert!(report.warnings.is_empty(), "originals gone is fine");
        let saved = folders::read_saved(&s.backup).unwrap().folders;
        run(&mut FoldersRestore::new(
            s.backup,
            saved,
            Default::default(),
        ));
        assert!(s.source.join(r"sub\exact.bin").exists());
        assert!(!s.source.join("skip.tmp").exists());
    }
}
