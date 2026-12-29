//! Folders: copy chosen folders into the backup and back again.
//!
//! Paths are stored with `%USERPROFILE%`-style variables, so they land in the
//! right place even if the user name changes. Restoring never overwrites a
//! file silently: files that differ are left alone, or (when the user picks
//! it) the existing file is kept under a new name first.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, SpaceNeed, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::profile::FolderSpec;
use crate::verify::Damaged;

/// One file to copy, relative to its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub rel: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// The files of one folder, after excludes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderScan {
    pub files: Vec<FileEntry>,
    /// Folders with nothing to copy in them. Kept, because some programs
    /// need them (Git wants `.git\refs` even when it's empty).
    pub empty_dirs: Vec<PathBuf>,
    pub excluded: usize,
    /// What was excluded: file or folder name → how often.
    pub excluded_names: BTreeMap<String, usize>,
    /// Cloud-only files (OneDrive "online-only") that would trigger a download.
    pub cloud_only: usize,
    pub unreadable: usize,
}

impl FolderScan {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// " · 3 excluded (.git, node_modules)", or nothing.
    fn excluded_text(&self) -> String {
        if self.excluded == 0 {
            return String::new();
        }
        const SHOWN: usize = 3;
        let mut names: Vec<(&String, &usize)> = self.excluded_names.iter().collect();
        names.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let more = if names.len() > SHOWN { ", …" } else { "" };
        let names: Vec<&str> = names.iter().take(SHOWN).map(|(n, _)| n.as_str()).collect();
        format!(" · {} excluded ({}{more})", self.excluded, names.join(", "))
    }

    /// How many `.git` folders the exclude list leaves out.
    fn excluded_git(&self) -> usize {
        self.excluded_names
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(".git"))
            .map(|(_, count)| count)
            .sum()
    }

    /// "Documents: 2 files or folders couldn't be read", when there are any.
    fn unreadable_text(&self, name: &str) -> Option<String> {
        (self.unreadable > 0).then(|| {
            format!(
                "{name}: {} couldn't be read",
                if self.unreadable == 1 {
                    "1 file or folder".to_string()
                } else {
                    format!("{} files or folders", self.unreadable)
                }
            )
        })
    }
}

/// `folders\folders.toml` in a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFolders {
    #[serde(default)]
    pub folders: Vec<SavedFolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFolder {
    pub name: String,
    /// Where it came from, with `%VAR%`s.
    pub path: String,
    /// Subfolder of `folders\` holding the copy.
    pub dir: String,
    pub files: usize,
    pub bytes: u64,
    /// What was left out, so *Check backup* doesn't call it missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

impl SavedFolder {
    pub fn target(&self) -> PathBuf {
        PathBuf::from(crate::paths::expand_folder(&self.path))
    }
}

pub fn read_saved(backup: &BackupDir) -> Result<SavedFolders> {
    crate::error::read_toml(backup.folders_dir().join("folders.toml"))
}

/// Builds the exclude matcher. Patterns use `\` or `/`; both work.
pub fn exclude_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for p in patterns {
        let p = p.replace('\\', "/");
        let glob = GlobBuilder::new(&p)
            .case_insensitive(true)
            .literal_separator(true)
            .build()
            .map_err(|e| Error::msg(format!("bad exclude pattern {p}: {e}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|e| Error::msg(format!("bad exclude patterns: {e}")))
}

fn slash(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

#[cfg(windows)]
pub(crate) fn is_cloud_only(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const RECALL_ON_OPEN: u32 = 0x0004_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    const OFFLINE: u32 = 0x0000_1000;
    meta.file_attributes() & (RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS | OFFLINE) != 0
}

#[cfg(not(windows))]
pub(crate) fn is_cloud_only(_: &std::fs::Metadata) -> bool {
    false
}

/// Files Windows makes in every folder by itself (folder icon and name,
/// thumbnail cache). A fresh install has its own, so they are not copied.
pub(crate) fn is_windows_made(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.eq_ignore_ascii_case("desktop.ini") || name.eq_ignore_ascii_case("thumbs.db")
}

/// Whether a program marked `dir` as a cache that can be made again (Rust's
/// `target`, for example): <https://bford.info/cachedir/>.
pub(crate) fn is_marked_cache(dir: &Path) -> bool {
    use std::io::Read;
    const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    let mut start = [0; SIGNATURE.len()];
    std::fs::File::open(dir.join("CACHEDIR.TAG"))
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok_and(|_| start == SIGNATURE)
}

/// [`scan`] for a folder on this PC: also skips folders their program marked
/// as a cache. They can hold many GB and nobody misses them.
pub fn scan_source(root: &Path, exclude: &GlobSet) -> FolderScan {
    scan_with(root, exclude, true)
}

/// Lists the files under `root`, skipping excluded paths (a matching folder
/// skips everything in it), cloud-only files and Windows' own folder files.
pub fn scan(root: &Path, exclude: &GlobSet) -> FolderScan {
    scan_with(root, exclude, false)
}

fn scan_with(root: &Path, exclude: &GlobSet, skip_caches: bool) -> FolderScan {
    let mut out = FolderScan::default();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut walker = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                out.unreadable += 1;
                continue;
            }
        };
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if exclude.is_match(slash(rel))
            || (skip_caches && entry.file_type().is_dir() && is_marked_cache(entry.path()))
        {
            out.excluded += 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            *out.excluded_names.entry(name).or_default() += 1;
            if entry.file_type().is_dir() {
                walker.skip_current_dir();
            }
            continue;
        }
        if entry.file_type().is_dir() {
            dirs.push(rel.to_path_buf());
        }
        if !entry.file_type().is_file() || is_windows_made(entry.file_name()) {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if is_cloud_only(&meta) => out.cloud_only += 1,
            Ok(meta) => out.files.push(FileEntry {
                rel: rel.to_path_buf(),
                size: meta.len(),
                modified: meta.modified().ok(),
            }),
            Err(_) => out.unreadable += 1,
        }
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let parents: HashSet<&Path> = out
        .files
        .iter()
        .map(|f| f.rel.as_path())
        .chain(dirs.iter().map(|d| d.as_path()))
        .filter_map(|p| p.parent())
        .collect();
    let mut empty: Vec<PathBuf> = dirs
        .iter()
        .filter(|d| !parents.contains(d.as_path()))
        .cloned()
        .collect();
    empty.sort();
    out.empty_dirs = empty;
    out
}

/// Whether `target` already holds the same file (same size and time).
pub(crate) fn same_file(target: &Path, entry: &FileEntry) -> bool {
    match std::fs::metadata(target) {
        Ok(m) => {
            m.len() == entry.size
                && match (m.modified().ok(), entry.modified) {
                    (Some(a), Some(b)) => {
                        let diff = if a > b {
                            a.duration_since(b)
                        } else {
                            b.duration_since(a)
                        };
                        // FAT/exFAT drives store times in 2-second steps.
                        diff.map(|d| d.as_secs() <= 2).unwrap_or(false)
                    }
                    _ => true,
                }
        }
        Err(_) => false,
    }
}

/// Copies a file and keeps its modified time and read-only flag.
fn copy_file(from: &Path, to: &Path, modified: Option<SystemTime>) -> Result<()> {
    if let Some(parent) = to.parent() {
        crate::error::create_dir_all(parent)?;
    }
    // An older copy of a read-only file can't be overwritten until the flag
    // is off (only ever our own copy in the backup, or a temp file).
    set_readonly(to, false);
    std::fs::copy(from, to).map_err(|e| Error::io("could not copy", from, e))?;
    if let Some(time) = modified {
        // Windows copies the read-only flag too, and a read-only file can't
        // be opened to set its time: lift the flag for a moment.
        let readonly = is_readonly(to);
        if readonly {
            set_readonly(to, false);
        }
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(to) {
            let _ = file.set_modified(time);
        }
        if readonly {
            set_readonly(to, true);
        }
    }
    Ok(())
}

fn is_readonly(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
}

/// Sets or clears the read-only flag; nothing happens if the file is missing.
fn set_readonly(path: &Path, on: bool) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() != on {
            // Windows only: this is the read-only attribute, not Unix modes.
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(on);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

/// Restores `from` over an existing `to` while keeping the existing file as
/// `… (before NGplus)`: the backup copy is written next to it first, so
/// the user's file is only renamed once its replacement is ready. Returns
/// the name the existing file got.
fn replace_keeping(from: &Path, to: &Path, modified: Option<SystemTime>) -> Result<PathBuf> {
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = to.with_file_name(format!("{name}.ngplus-restoring"));
    copy_file(from, &temp, modified)?;
    let aside = keep_name(to);
    if let Err(e) = std::fs::rename(to, &aside) {
        let _ = remove_temp(&temp);
        return Err(Error::io("could not rename", to, e));
    }
    if let Err(e) = std::fs::rename(&temp, to) {
        // Put the user's file back where it was.
        let _ = std::fs::rename(&aside, to);
        let _ = remove_temp(&temp);
        return Err(Error::io("could not move into place", to, e));
    }
    Ok(aside)
}

/// Removes a temp file NGplus made itself (never a user file).
fn remove_temp(temp: &Path) -> std::io::Result<()> {
    set_readonly(temp, false);
    std::fs::remove_file(temp)
}

/// A folder name that is safe as a directory name and unique in `taken`.
pub(crate) fn backup_dir_name(name: &str, taken: &mut BTreeSet<String>) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = base.trim().trim_end_matches('.').to_string();
    let base = if base.is_empty() {
        "Folder".into()
    } else {
        base
    };
    let mut name = base.clone();
    let mut n = 2;
    while !taken.insert(name.to_lowercase()) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

/// One file to copy. `keep_existing`: a different file is already at `to`
/// and is kept under a new name (see [`replace_keeping`]).
pub(crate) struct CopyJob {
    from: PathBuf,
    to: PathBuf,
    entry: FileEntry,
    keep_existing: bool,
    /// Files on this PC that belong to the file being replaced (the
    /// `-wal` of a database) and would damage its replacement.
    set_aside: Vec<PathBuf>,
}

impl CopyJob {
    pub(crate) fn to(&self) -> &Path {
        &self.to
    }

    pub(crate) fn new(from: PathBuf, to: PathBuf, entry: FileEntry) -> Self {
        CopyJob {
            from,
            to,
            entry,
            keep_existing: false,
            set_aside: Vec::new(),
        }
    }
}

/// The write-ahead log and friends SQLite keeps next to `db`, when it is a
/// database. They only fit the database they were made with.
fn database_companions(db: &Path) -> Vec<PathBuf> {
    let is_db = db.extension().is_some_and(|e| {
        ["sqlite", "sqlite3", "db"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    });
    if !is_db {
        return Vec::new();
    }
    ["-wal", "-shm", "-journal"]
        .iter()
        .map(|end| {
            let mut name = db.as_os_str().to_owned();
            name.push(end);
            PathBuf::from(name)
        })
        .collect()
}

/// Renames the job's [`CopyJob::set_aside`] files to their "(before NGplus)"
/// names.
fn put_aside(ctx: &StepContext, files: &[PathBuf]) -> Result<()> {
    for file in files.iter().filter(|f| f.exists()) {
        let aside = keep_name(file);
        std::fs::rename(file, &aside).map_err(|e| Error::io("could not rename", file, e))?;
        ctx.log(format!("kept {} as {}", file.display(), aside.display()));
    }
    Ok(())
}

/// One folder to copy into a backup.
pub(crate) struct CopySet {
    /// As it's written to the backup's list of folders.
    pub saved: SavedFolder,
    pub root: PathBuf,
    pub scan: FolderScan,
}

#[derive(Debug, Default)]
pub(crate) struct Copied {
    pub copied: usize,
    pub unchanged: usize,
    pub errors: Vec<String>,
}

/// Copies the folders into `base` (one subfolder each) and writes their file
/// lists into `lists`. Files unchanged since the last backup are skipped.
pub(crate) fn copy_sets(
    ctx: &StepContext,
    base: &Path,
    lists: &Path,
    sets: &[CopySet],
    label: &str,
    span: (f32, f32),
) -> Result<Copied> {
    let mut out = Copied::default();
    let mut jobs = Vec::new();
    let damaged = Damaged::read(base.parent().unwrap_or(base));
    for set in sets {
        let to_dir = base.join(&set.saved.dir);
        for f in &set.scan.files {
            let to = to_dir.join(&f.rel);
            if damaged.is_good_copy(&to, f) {
                out.unchanged += 1;
            } else {
                jobs.push(CopyJob::new(set.root.join(&f.rel), to, f.clone()));
            }
        }
    }
    ctx.log(format!(
        "copying {} ({} unchanged since the last backup)",
        plural(jobs.len(), "file"),
        out.unchanged
    ));
    let (copied, _, errors) = copy_all(ctx, &jobs, label, span)?;
    if errors.is_empty() {
        damaged.copied(jobs.iter().map(CopyJob::to))?;
    }
    out.copied = copied;
    out.errors = errors;
    for set in sets {
        crate::file_list::write(lists, &set.saved.dir, &set.scan)?;
    }
    Ok(out)
}

/// Bytes [`copy_sets`] would write.
pub(crate) fn bytes_to_copy(base: &Path, sets: &[CopySet]) -> u64 {
    let damaged = &Damaged::read(base.parent().unwrap_or(base));
    sets.iter()
        .flat_map(|set| {
            let dir = base.join(&set.saved.dir);
            set.scan
                .files
                .iter()
                .filter(move |f| !damaged.is_good_copy(&dir.join(&f.rel), f))
        })
        .map(|f| f.size)
        .sum()
}

/// Copies the files; returns how many were copied, how many existing files
/// were kept under a new name, and the errors. Progress runs across `span`
/// of the step's bar.
pub(crate) fn copy_all(
    ctx: &StepContext,
    jobs: &[CopyJob],
    label: &str,
    span: (f32, f32),
) -> Result<(usize, usize, Vec<String>)> {
    let total: u64 = jobs.iter().map(|j| j.entry.size).sum::<u64>().max(1);
    let mut done_bytes = 0u64;
    let mut copied = 0;
    let mut kept = 0;
    let mut errors = Vec::new();
    for (i, job) in jobs.iter().enumerate() {
        let (from, to, entry) = (&job.from, &job.to, &job.entry);
        ctx.check_cancelled()?;
        if i % 25 == 0 {
            ctx.progress(
                span.0 + (span.1 - span.0) * (done_bytes as f32 / total as f32),
                format!(
                    "{label} · {} of {}",
                    format_bytes(done_bytes),
                    format_bytes(total)
                ),
            );
        }
        let result = put_aside(ctx, &job.set_aside).and_then(|_| {
            if job.keep_existing {
                replace_keeping(from, to, entry.modified).map(|aside| {
                    ctx.log(format!("kept {} as {}", to.display(), aside.display()));
                    kept += 1;
                })
            } else {
                copy_file(from, to, entry.modified)
            }
        });
        match result {
            Ok(()) => copied += 1,
            Err(e) => {
                ctx.log(e.to_string());
                errors.push(e.to_string());
            }
        }
        done_bytes += entry.size;
    }
    Ok((copied, kept, errors))
}

pub(crate) fn error_summary(errors: &[String]) -> Vec<String> {
    let mut out: Vec<String> = errors.iter().take(5).cloned().collect();
    if errors.len() > 5 {
        out.push(format!(
            "…and {} more files couldn't be copied",
            errors.len() - 5
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: copies folders into `<backup>\folders`.
pub struct FoldersBackup {
    backup: BackupDir,
    specs: Vec<FolderSpec>,
    scans: Option<Vec<Option<FolderScan>>>,
}

impl FoldersBackup {
    pub fn new(backup: BackupDir, specs: Vec<FolderSpec>) -> Self {
        FoldersBackup {
            backup,
            specs,
            scans: None,
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// (name, file count, bytes) per folder that exists, after a preview.
    pub fn summary(&self) -> Vec<(String, usize, u64)> {
        self.specs
            .iter()
            .zip(self.scans.iter().flatten())
            .filter_map(|(spec, scan)| {
                scan.as_ref()
                    .map(|s| (spec.name.clone(), s.files.len(), s.bytes()))
            })
            .collect()
    }

    fn do_scan(&mut self) -> Result<&[Option<FolderScan>]> {
        if self.scans.is_none() {
            let mut scans = Vec::new();
            for spec in &self.specs {
                let root = spec.expanded_path();
                scans.push(if root.is_dir() {
                    Some(scan_source(&root, &exclude_set(&spec.exclude)?))
                } else {
                    None
                });
            }
            self.scans = Some(scans);
        }
        Ok(self.scans.as_deref().unwrap_or_default())
    }

    /// The folders that exist, ready to copy.
    fn sets(&self) -> Vec<CopySet> {
        let mut taken = BTreeSet::new();
        self.specs
            .iter()
            .zip(self.scans.iter().flatten())
            .filter_map(|(spec, scan)| {
                let scan = scan.clone()?;
                Some(CopySet {
                    saved: SavedFolder {
                        name: spec.name.clone(),
                        path: spec.portable_path(),
                        dir: backup_dir_name(&spec.name, &mut taken),
                        files: scan.files.len(),
                        bytes: scan.bytes(),
                        exclude: spec.exclude.clone(),
                    },
                    root: spec.expanded_path(),
                    scan,
                })
            })
            .collect()
    }
}

impl Step for FoldersBackup {
    fn title(&self) -> String {
        "Copy folders".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        if self.scans.is_none() {
            return Vec::new();
        }
        // Files unchanged since the last backup take no new room.
        let base = self.backup.folders_dir();
        let bytes = bytes_to_copy(&base, &self.sets());
        vec![SpaceNeed { path: base, bytes }]
    }

    fn preview(&mut self) -> Result<Preview> {
        let specs = self.specs.clone();
        let scans = self.do_scan()?.to_vec();
        let mut items = Vec::new();
        let mut total = 0;
        let mut count = 0;
        for (spec, scan) in specs.iter().zip(&scans) {
            match scan {
                None => items.push(PreviewItem::new(
                    ItemKind::Warning,
                    &spec.name,
                    format!("{} doesn't exist; skipped", spec.expanded_path().display()),
                )),
                Some(s) => {
                    count += 1;
                    total += s.bytes();
                    let mut detail = format!(
                        "{} · {} · {}",
                        plural(s.files.len(), "file"),
                        format_bytes(s.bytes()),
                        spec.path
                    );
                    detail.push_str(&s.excluded_text());
                    items.push(PreviewItem::new(ItemKind::Add, &spec.name, detail));
                    if s.excluded_git() > 0 {
                        items.push(PreviewItem::new(
                            ItemKind::Warning,
                            format!("{}: {} left out", spec.name, plural(s.excluded_git(), ".git folder")),
                            "your profile excludes them. The reset wipes those projects' history and every commit you haven't pushed",
                        ));
                    }
                    if s.cloud_only > 0 {
                        items.push(PreviewItem::new(
                            ItemKind::Info,
                            format!(
                                "{}: {} online-only",
                                spec.name,
                                plural(s.cloud_only, "file")
                            ),
                            "left out; they're already safe in the cloud",
                        ));
                    }
                    if let Some(text) = s.unreadable_text(&spec.name) {
                        items.push(PreviewItem::new(
                            ItemKind::Warning,
                            text,
                            "not in the backup; Windows doesn't let NGplus open them",
                        ));
                    }
                }
            }
        }
        if specs.is_empty() {
            items.push(PreviewItem::new(ItemKind::Info, "No folders chosen", ""));
        }
        Ok(Preview {
            summary: format!("{} · {}", plural(count, "folder"), format_bytes(total)),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let specs = self.specs.clone();
        let scans = self.do_scan()?.to_vec();
        let base = self.backup.folders_dir();
        crate::error::create_dir_all(&base)?;
        let sets = self.sets();
        let Copied {
            copied,
            unchanged,
            errors,
        } = copy_sets(
            ctx,
            &base,
            &self.backup.folder_lists_dir(),
            &sets,
            "Copying folders",
            (0.0, 1.0),
        )?;
        let saved: Vec<SavedFolder> = sets.into_iter().map(|s| s.saved).collect();
        crate::error::write_toml(
            base.join("folders.toml"),
            &SavedFolders {
                folders: saved.clone(),
            },
        )?;
        let bytes: u64 = saved.iter().map(|f| f.bytes).sum();
        let mut manifest = self.backup.manifest_or_new();
        manifest.folders = saved.iter().map(|f| f.name.clone()).collect();
        manifest.folders_bytes = Some(bytes);
        manifest.touch();
        self.backup.write_manifest(&manifest)?;

        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} · {} copied · {} unchanged",
            plural(saved.len(), "folder"),
            plural(copied, "file"),
            unchanged
        ));
        report.warnings = error_summary(&errors);
        // Said out loud: these are gone after the reset.
        report
            .warnings
            .extend(specs.iter().zip(&scans).filter_map(|(spec, scan)| {
                let text = scan.as_ref()?.unreadable_text(&spec.name)?;
                Some(format!("{text}, so it isn't in the backup"))
            }));
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// What to do when a file already exists and differs from the backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Conflict {
    /// Leave the existing file alone (default).
    #[default]
    Skip,
    /// Rename the existing file to `name (before NGplus).ext`, then copy.
    KeepBoth,
}

/// `report.pdf` → `report (before NGplus).pdf`, unique in its folder.
pub fn keep_name(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            " (before NGplus)".to_string()
        } else {
            format!(" (before NGplus {n})")
        };
        let candidate = path.with_file_name(format!("{stem}{suffix}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

#[derive(Debug, Clone, Default)]
struct RestorePlan {
    new: Vec<(PathBuf, PathBuf, FileEntry)>,
    differ: Vec<(PathBuf, PathBuf, FileEntry)>,
    same: usize,
    /// Empty folders that aren't there yet.
    dirs: Vec<PathBuf>,
    /// "Documents: 1 file or folder couldn't be read" (a bad backup drive),
    /// or files the backup should hold but doesn't.
    unreadable: Vec<String>,
}

/// After reset: copies folders back to where they came from.
pub struct FoldersRestore {
    /// The folder holding the copies (`<backup>\folders`).
    source: PathBuf,
    /// Where the copies' file lists are (see [`crate::file_list`]).
    lists: Option<PathBuf>,
    folders: Vec<SavedFolder>,
    conflict: Conflict,
    /// What the last preview found would be written, per folder.
    planned: Vec<SpaceNeed>,
    /// Progress text and the part of the step's bar the copying uses.
    label: String,
    span: (f32, f32),
}

impl FoldersRestore {
    pub fn new(backup: BackupDir, folders: Vec<SavedFolder>, conflict: Conflict) -> Self {
        Self::from_dir(backup.folders_dir(), folders, conflict)
            .with_lists(backup.folder_lists_dir())
    }

    /// Restores copies kept in `source` instead of `<backup>\folders`.
    pub fn from_dir(source: PathBuf, folders: Vec<SavedFolder>, conflict: Conflict) -> Self {
        FoldersRestore {
            source,
            lists: None,
            folders,
            conflict,
            planned: Vec::new(),
            label: "Restoring folders".into(),
            span: (0.0, 1.0),
        }
    }

    /// Restores only the files on the copies' lists.
    pub(crate) fn with_lists(mut self, lists: PathBuf) -> Self {
        self.lists = Some(lists);
        self
    }

    /// Progress text and range, when this runs as part of another step.
    pub(crate) fn progress_as(mut self, label: &str, span: (f32, f32)) -> Self {
        self.label = label.into();
        self.span = span;
        self
    }

    pub(crate) fn folders(&self) -> &[SavedFolder] {
        &self.folders
    }

    fn plan(&self, folder: &SavedFolder) -> RestorePlan {
        let source = self.source.join(&folder.dir);
        let target = folder.target();
        let mut plan = RestorePlan::default();
        let mut found = scan(&source, &GlobSet::empty());
        plan.unreadable.extend(found.unreadable_text(&folder.name));
        let list = self
            .lists
            .as_deref()
            .and_then(|l| crate::file_list::read(l, &folder.dir));
        let mut dirs = std::mem::take(&mut found.empty_dirs);
        if let Some(list) = list {
            // Files deleted before the last backup are still in the copy;
            // they stay there and don't come back.
            let mut wanted = list.keys();
            found
                .files
                .retain(|f| wanted.remove(&crate::file_list::key(&f.rel)));
            if !wanted.is_empty() {
                plan.unreadable.push(format!(
                    "{}: {} missing from the backup",
                    folder.name,
                    if wanted.len() == 1 {
                        "1 file is".to_string()
                    } else {
                        format!("{} files are", wanted.len())
                    }
                ));
            }
            dirs = list.dirs;
        }
        plan.dirs = dirs
            .into_iter()
            .map(|d| target.join(d))
            .filter(|d| !d.exists())
            .collect();
        for f in found.files {
            let to = target.join(&f.rel);
            let from = source.join(&f.rel);
            if !to.exists() {
                plan.new.push((from, to, f));
            } else if same_file(&to, &f) {
                plan.same += 1;
            } else {
                plan.differ.push((from, to, f));
            }
        }
        plan
    }
}

impl Step for FoldersRestore {
    fn title(&self) -> String {
        "Restore folders".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        self.planned.clone()
    }

    fn preview(&mut self) -> Result<Preview> {
        let mut items = Vec::new();
        let mut differ_total = 0;
        let mut planned = Vec::new();
        for folder in &self.folders {
            let plan = self.plan(folder);
            differ_total += plan.differ.len();
            let bytes: u64 = plan.new.iter().map(|(_, _, f)| f.size).sum();
            // Kept both: the backup copy is written next to the renamed file.
            let written = match self.conflict {
                Conflict::Skip => bytes,
                Conflict::KeepBoth => {
                    bytes + plan.differ.iter().map(|(_, _, f)| f.size).sum::<u64>()
                }
            };
            planned.push(SpaceNeed {
                path: folder.target(),
                bytes: written,
            });
            let mut detail = format!(
                "→ {} · {} new ({})",
                folder.target().display(),
                plan.new.len(),
                format_bytes(bytes)
            );
            if plan.same > 0 {
                detail.push_str(&format!(" · {} already there", plan.same));
            }
            items.push(PreviewItem::new(ItemKind::Add, &folder.name, detail));
            for text in &plan.unreadable {
                items.push(PreviewItem::new(
                    ItemKind::Warning,
                    text,
                    "these can't be restored from this backup",
                ));
            }
            if !plan.differ.is_empty() {
                items.push(match self.conflict {
                    Conflict::Skip => PreviewItem::new(
                        ItemKind::Warning,
                        format!("{}: {} {}", folder.name, plural(plan.differ.len(), "file"), if plan.differ.len() == 1 { "differs" } else { "differ" }),
                        "the files on this PC are kept; the backup copies are not restored",
                    ),
                    Conflict::KeepBoth => PreviewItem::new(
                        ItemKind::Change,
                        format!("{}: {} {}", folder.name, plural(plan.differ.len(), "file"), if plan.differ.len() == 1 { "differs" } else { "differ" }),
                        "the files on this PC are renamed to \"… (before NGplus)\", then the backup copies are restored",
                    ),
                });
            }
        }
        self.planned = planned;
        if self.folders.is_empty() {
            items.push(PreviewItem::new(ItemKind::Info, "No folders chosen", ""));
        }
        Ok(Preview {
            summary: format!(
                "{} · {} conflicting",
                plural(self.folders.len(), "folder"),
                plural(differ_total, "file")
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let mut jobs = Vec::new();
        let mut same = 0;
        let mut skipped = 0;
        let mut unreadable = Vec::new();
        let mut dirs = Vec::new();
        for folder in &self.folders {
            let plan = self.plan(folder);
            same += plan.same;
            unreadable.extend(plan.unreadable);
            dirs.extend(plan.dirs);
            jobs.extend(
                plan.new
                    .into_iter()
                    .map(|(from, to, f)| CopyJob::new(from, to, f)),
            );
            for (from, to, f) in plan.differ {
                match self.conflict {
                    Conflict::Skip => skipped += 1,
                    // Renamed one at a time as each replacement is ready,
                    // so a cancel never leaves a file renamed with nothing
                    // in its place.
                    Conflict::KeepBoth => jobs.push(CopyJob {
                        keep_existing: true,
                        ..CopyJob::new(from, to, f)
                    }),
                }
            }
        }
        if self.conflict == Conflict::KeepBoth {
            // A database's log that isn't replaced too must not stay next to
            // the database from the backup.
            let coming: HashSet<PathBuf> = jobs.iter().map(|j| j.to.clone()).collect();
            for job in &mut jobs {
                job.set_aside = database_companions(&job.to)
                    .into_iter()
                    .filter(|c| !coming.contains(c) && c.exists())
                    .collect();
            }
        }
        let (copied, kept_aside, errors) = copy_all(ctx, &jobs, &self.label, self.span)?;
        for dir in dirs {
            if let Err(e) = crate::error::create_dir_all(&dir) {
                ctx.log(e.to_string());
            }
        }
        if self.span.1 >= 1.0 {
            ctx.progress(1.0, "Done");
        }
        let mut summary = format!(
            "{} restored · {} already there · {} left as they were",
            plural(copied, "file"),
            same,
            skipped
        );
        // What the user asked for with "keep both", so not a problem.
        if kept_aside > 0 {
            summary.push_str(&format!(
                " · {} on this PC kept with \"(before NGplus)\" in the name",
                plural(kept_aside, "file")
            ));
        }
        let mut report = StepReport::new(summary);
        report.warnings = error_summary(&errors);
        report.warnings.extend(unreadable);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        step.run(&ctx).unwrap()
    }

    #[test]
    fn excludes_skip_whole_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a.txt"), "a");
        write(&root.join("proj/node_modules/x/y.js"), "y");
        write(&root.join("proj/src/main.rs"), "m");
        write(&root.join("My Games/Foo/Cache/c.bin"), "c");
        write(&root.join("desktop.ini"), "[.ShellClassInfo]");
        write(&root.join("proj/src/Thumbs.db"), "t");
        let ex = exclude_set(&[
            r"**\node_modules".to_string(),
            r"My Games\**\Cache".to_string(),
        ])
        .unwrap();
        let s = scan(root, &ex);
        let names: Vec<String> = s.files.iter().map(|f| slash(&f.rel)).collect();
        assert_eq!(names, ["a.txt", "proj/src/main.rs"]);
        assert_eq!(s.excluded, 2);
    }

    #[test]
    fn caches_marked_by_their_program_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("app/target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# made by cargo",
        );
        write(&root.join("app/target/debug/app.exe"), "x");
        write(&root.join("app/src/main.rs"), "m");
        write(
            &root.join("photos/target/CACHEDIR.TAG"),
            "not the signature",
        );
        let s = scan_source(root, &GlobSet::empty());
        assert_eq!((s.files.len(), s.excluded), (2, 1));
        assert_eq!(s.excluded_text(), " · 1 excluded (target)");
        assert_eq!(scan(root, &GlobSet::empty()).files.len(), 4);
    }

    #[test]
    fn git_repositories_come_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("Docs");
        let git = docs.join("app/.git");
        write(&git.join("HEAD"), "ref: refs/heads/main");
        write(&git.join("refs/heads/main"), "commit 1");
        fs::create_dir_all(git.join("refs/tags")).unwrap();
        let backup = BackupDir::new(dir.path().join("backup"));
        let spec = |exclude: &[&str]| FolderSpec {
            name: "Docs".into(),
            path: docs.display().to_string(),
            exclude: exclude.iter().map(|e| e.to_string()).collect(),
        };
        ctx_run(&mut FoldersBackup::new(backup.clone(), vec![spec(&[])]));
        // Git packs the branch away, then the backup is updated.
        fs::remove_file(git.join("refs/heads/main")).unwrap();
        write(&git.join("packed-refs"), "commit 2 main");
        ctx_run(&mut FoldersBackup::new(backup.clone(), vec![spec(&[])]));
        fs::remove_dir_all(&docs).unwrap();

        let saved = read_saved(&backup).unwrap().folders;
        let mut restore = FoldersRestore::new(backup.clone(), saved.clone(), Conflict::Skip);
        let report = ctx_run(&mut restore);
        assert_eq!(report.warnings, Vec::<String>::new());
        assert!(git.join("packed-refs").exists());
        assert!(
            !git.join("refs/heads/main").exists(),
            "the old commit must not come back"
        );
        assert!(git.join("refs/heads").is_dir() && git.join("refs/tags").is_dir());

        // A file that is gone from the backup is said out loud.
        fs::remove_dir_all(&docs).unwrap();
        fs::remove_file(backup.folders_dir().join("Docs/app/.git/HEAD")).unwrap();
        let mut restore = FoldersRestore::new(backup.clone(), saved, Conflict::Skip);
        assert_eq!(
            ctx_run(&mut restore).warnings,
            ["Docs: 1 file is missing from the backup"]
        );

        // A profile that still leaves them out is warned about.
        write(&git.join("HEAD"), "x");
        let mut step = FoldersBackup::new(backup, vec![spec(&["**/.git"])]);
        let items = step.preview().unwrap().items;
        assert!(items[0].detail.ends_with("1 excluded (.git)"));
        assert_eq!(items[1].kind, ItemKind::Warning);
        assert_eq!(items[1].label, "Docs: 1 .git folder left out");
    }

    #[test]
    fn dir_names_are_safe_and_unique() {
        let mut taken = BTreeSet::new();
        assert_eq!(backup_dir_name("Documents", &mut taken), "Documents");
        assert_eq!(backup_dir_name("documents", &mut taken), "documents (2)");
        assert_eq!(backup_dir_name(r"a:b\c", &mut taken), "a_b_c");
        assert_eq!(backup_dir_name("...", &mut taken), "Folder");
    }

    #[test]
    fn keep_name_never_collides() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("report.pdf");
        assert_eq!(
            keep_name(&f).file_name().unwrap(),
            "report (before NGplus).pdf"
        );
        write(&dir.path().join("report (before NGplus).pdf"), "x");
        assert_eq!(
            keep_name(&f).file_name().unwrap(),
            "report (before NGplus 2).pdf"
        );
    }

    #[test]
    fn backup_then_restore_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write(&src.join("notes.txt"), "hello");
        write(&src.join("sub/deep.txt"), "deep");
        write(&src.join("skip.tmp"), "x");
        let backup = BackupDir::new(tmp.path().join("NewGamePlus"));
        let spec = FolderSpec {
            name: "Stuff".into(),
            path: src.to_string_lossy().into(),
            exclude: vec!["*.tmp".into()],
        };

        let mut step = FoldersBackup::new(backup.clone(), vec![spec.clone()]);
        let p = step.preview().unwrap();
        assert_eq!(p.summary, "1 folder · 9 B");
        let report = ctx_run(&mut step);
        assert!(
            report.summary.contains("2 files copied"),
            "{}",
            report.summary
        );
        assert!(backup.folders_dir().join("Stuff/sub/deep.txt").is_file());

        // A second backup copies nothing new.
        let mut again = FoldersBackup::new(backup.clone(), vec![spec]);
        assert!(ctx_run(&mut again).summary.contains("0 files copied"));

        // "Reset": one file gone, one changed by the user.
        fs::remove_file(src.join("sub/deep.txt")).unwrap();
        write(&src.join("notes.txt"), "changed here");
        let saved = read_saved(&backup).unwrap().folders;
        assert_eq!(saved[0].files, 2);

        let mut restore = FoldersRestore::new(backup.clone(), saved.clone(), Conflict::Skip);
        let preview = restore.preview().unwrap();
        assert!(preview.summary.ends_with("1 file conflicting"));
        let report = ctx_run(&mut restore);
        assert!(
            report.summary.starts_with("1 file restored"),
            "{}",
            report.summary
        );
        assert_eq!(
            fs::read_to_string(src.join("sub/deep.txt")).unwrap(),
            "deep"
        );
        assert_eq!(
            fs::read_to_string(src.join("notes.txt")).unwrap(),
            "changed here",
            "never overwritten by default"
        );

        let mut keep = FoldersRestore::new(backup, saved, Conflict::KeepBoth);
        ctx_run(&mut keep);
        assert_eq!(fs::read_to_string(src.join("notes.txt")).unwrap(), "hello");
        assert_eq!(
            fs::read_to_string(src.join("notes (before NGplus).txt")).unwrap(),
            "changed here",
            "the user's version is kept"
        );
        let leftovers: Vec<_> = fs::read_dir(&src)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("ngplus-restoring"))
            .collect();
        assert!(leftovers.is_empty(), "no temp files left behind");
    }

    #[test]
    fn read_only_files_back_up_twice_and_keep_their_flag() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let file = src.join("locked.txt");
        write(&file, "v1");
        set_readonly(&file, true);
        let spec = FolderSpec {
            name: "Stuff".into(),
            path: src.display().to_string(),
            exclude: vec![],
        };
        let backup = BackupDir::new(dir.path().join("backup"));
        ctx_run(&mut FoldersBackup::new(backup.clone(), vec![spec.clone()]));
        let copy = backup.folders_dir().join("Stuff/locked.txt");
        assert!(is_readonly(&copy));
        let original = fs::metadata(&file).unwrap().modified().unwrap();
        let copied = fs::metadata(&copy).unwrap().modified().unwrap();
        assert!(
            original
                .duration_since(copied)
                .unwrap_or_default()
                .as_secs()
                <= 2,
            "modified time kept"
        );

        // The user changes it: the next backup must replace the read-only copy.
        set_readonly(&file, false);
        write(&file, "version two");
        set_readonly(&file, true);
        let report = ctx_run(&mut FoldersBackup::new(backup.clone(), vec![spec]));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(fs::read_to_string(&copy).unwrap(), "version two");
        set_readonly(&file, false);
        set_readonly(&copy, false);
    }

    #[test]
    fn keeping_both_is_not_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mine");
        write(&target.join("a.txt"), "changed here");
        let backup = BackupDir::new(dir.path().join("backup"));
        write(&backup.folders_dir().join("Stuff/a.txt"), "backup");
        let folder = SavedFolder {
            name: "Stuff".into(),
            path: target.display().to_string(),
            dir: "Stuff".into(),
            files: 1,
            bytes: 6,
            exclude: Vec::new(),
        };
        let mut step = FoldersRestore::new(backup, vec![folder], Conflict::KeepBoth);
        let report = ctx_run(&mut step);
        // A warning here would show under Problems and stop later steps.
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert!(
            report.summary.contains("1 file on this PC kept"),
            "{}",
            report.summary
        );
        assert!(target.join("a (before NGplus).txt").is_file());
    }

    #[test]
    fn unreadable_files_are_reported() {
        let mut scan = FolderScan::default();
        assert_eq!(scan.unreadable_text("Documents"), None);
        scan.unreadable = 1;
        assert_eq!(
            scan.unreadable_text("Documents").unwrap(),
            "Documents: 1 file or folder couldn't be read"
        );
        scan.unreadable = 3;
        assert_eq!(
            scan.unreadable_text("Documents").unwrap(),
            "Documents: 3 files or folders couldn't be read"
        );
    }

    #[test]
    fn cancel_during_keep_both_renames_nothing_unreplaced() {
        let dir = tempfile::tempdir().unwrap();
        let backup_files = dir.path().join("b");
        let target = dir.path().join("t");
        for name in ["a.txt", "b.txt", "c.txt"] {
            write(&backup_files.join(name), "backup");
            write(&target.join(name), "mine");
        }
        let jobs: Vec<CopyJob> = ["a.txt", "b.txt", "c.txt"]
            .iter()
            .map(|n| CopyJob {
                keep_existing: true,
                ..CopyJob::new(
                    backup_files.join(n),
                    target.join(n),
                    FileEntry {
                        rel: PathBuf::from(n),
                        size: 6,
                        modified: None,
                    },
                )
            })
            .collect();
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        assert!(copy_all(&ctx, &jobs, "x", (0.0, 1.0)).is_err(), "cancelled");
        for name in ["a.txt", "b.txt", "c.txt"] {
            assert_eq!(fs::read_to_string(target.join(name)).unwrap(), "mine");
        }
        assert_eq!(fs::read_dir(&target).unwrap().count(), 3, "nothing renamed");
    }
}
