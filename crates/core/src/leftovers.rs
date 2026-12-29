//! "Not in your backup": folders with the user's files that no chosen folder
//! covers, so a reset would wipe them. Only looks; never changes anything.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use crate::backup_dir::{BackupDir, plural};
use crate::paths::format_bytes;
use crate::profile::FolderSpec;

const DATA: &str = include_str!("../../../data/leftovers.toml");

#[derive(Debug, Deserialize)]
struct UserRules {
    skip: Vec<String>,
    dot_folders: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct SkipRules {
    skip: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Note {
    name: String,
    text: String,
}

/// `data/leftovers.toml`
#[derive(Debug, Deserialize)]
struct Rules {
    user: UserRules,
    drive: SkipRules,
    public: SkipRules,
    accounts: SkipRules,
    #[serde(default)]
    note: Vec<Note>,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| toml::from_str(DATA).expect("data/leftovers.toml is valid"))
}

/// Case-insensitive; a pattern may end in `*`.
fn listed(list: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    list.iter().any(|p| {
        let p = p.to_lowercase();
        match p.strip_suffix('*') {
            Some(start) => name.starts_with(start),
            None => name == p,
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A folder that can be added to the backup.
    Folder,
    /// Files lying directly in the user folder. NGplus backs up folders.
    Loose,
    /// Another Windows account's folder, which this one can't read.
    Account,
}

/// What a folder added from this list leaves out, like Documents does:
/// packages that `npm install` gets again.
const ADDED_EXCLUDE: [&str; 1] = [r"**\node_modules"];

/// Something the reset would wipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leftover {
    pub kind: Kind,
    /// "Downloads", or the whole path outside the user folder.
    pub name: String,
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub note: String,
    /// Path for a backup: with `%VAR%`s, so it fits another user name.
    portable: String,
}

impl Leftover {
    /// "1.5 GB · 222 files"
    pub fn describe(&self) -> String {
        match self.kind {
            Kind::Account => "another account".into(),
            _ => format!(
                "{} · {}",
                format_bytes(self.bytes),
                plural(self.files, "file")
            ),
        }
    }

    /// The folder to back up; `None` when it can't just be added.
    pub fn spec(&self) -> Option<FolderSpec> {
        (self.kind == Kind::Folder).then(|| FolderSpec {
            name: self
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.name.clone()),
            path: self.portable.clone(),
            exclude: ADDED_EXCLUDE.iter().map(|e| e.to_string()).collect(),
        })
    }
}

/// Where to look.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// `C:\`
    pub drive: PathBuf,
    /// `C:\Users\Alex`
    pub home: PathBuf,
    /// Desktop, Documents, … as (name, where Windows keeps it now).
    pub known: Vec<(String, PathBuf)>,
    /// Folders to leave out wherever they are: installed games, OneDrive.
    pub ignore: Vec<PathBuf>,
}

impl Places {
    pub fn this_pc() -> Option<Places> {
        let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
        let known = crate::paths::known_folder_names()
            .map(|name| {
                let path = crate::paths::expand_folder(&format!(r"%USERPROFILE%\{name}"));
                (name.to_string(), PathBuf::from(path))
            })
            .collect();
        let mut ignore: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        let games = crate::launchers::LaunchersBackup::new(BackupDir::new(".")).found();
        ignore.extend(games.steam.iter().map(|l| PathBuf::from(&l.path)));
        ignore.extend(
            games
                .epic
                .iter()
                .map(|g| PathBuf::from(&g.install_location)),
        );
        ignore.extend(games.gog.iter().map(|g| PathBuf::from(&g.path)));
        ignore.retain(|p| !p.as_os_str().is_empty());
        Some(Places {
            drive: PathBuf::from(format!(r"{}\", crate::paths::windows_drive())),
            home,
            known,
            ignore,
        })
    }
}

/// Lower case, without a slash at the end: for comparing.
fn norm(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// `path` is `folder` or inside it (both from [`norm`]).
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

#[cfg(windows)]
fn is_hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    meta.file_attributes() & HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_: &std::fs::Metadata) -> bool {
    false
}

fn is_shortcut(name: &std::ffi::OsStr) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
}

/// A file worth telling about: not a shortcut (its program is gone after the
/// reset anyway), not made by Windows, not online-only.
fn counts(name: &std::ffi::OsStr, meta: &std::fs::Metadata) -> bool {
    !is_shortcut(name)
        && !crate::folders::is_windows_made(name)
        && !crate::folders::is_cloud_only(meta)
}

/// Files and bytes under `root`, without the folders in `skip` and what a
/// backup of the folder leaves out.
fn measure(root: &Path, skip: &HashSet<String>, cancel: &AtomicBool) -> (usize, u64) {
    let (mut files, mut bytes) = (0, 0);
    let mut walker = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_dir() {
            if skip.contains(&norm(entry.path()))
                || entry.file_name() == "node_modules"
                || crate::folders::is_marked_cache(entry.path())
            {
                walker.skip_current_dir();
            }
            continue;
        }
        if entry.file_type().is_file()
            && let Ok(meta) = entry.metadata()
            && counts(entry.file_name(), &meta)
        {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}

/// The visible folders directly in `dir`: (name, path).
fn subfolders(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        // `file_type` doesn't follow links: Windows' old "My Documents" and
        // other junctions aren't folders here.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| e.metadata().is_ok_and(|m| !is_hidden(&m)))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    out.sort_by_key(|(name, _)| name.to_lowercase());
    out
}

/// Folders on the Windows drive that `kept` doesn't cover, biggest first.
pub fn find(places: &Places, kept: &[PathBuf], cancel: &AtomicBool) -> Vec<Leftover> {
    let rules = rules();
    let drive = norm(&places.drive);
    let home = norm(&places.home);
    let kept: Vec<String> = kept.iter().map(|p| norm(p)).collect();
    let ignore: Vec<String> = places.ignore.iter().map(|p| norm(p)).collect();
    let covered = |p: &str| kept.iter().chain(&ignore).any(|k| within(p, k));

    let mut candidates: Vec<(String, PathBuf, String)> = Vec::new();
    for (name, path) in &places.known {
        candidates.push((name.clone(), path.clone(), format!(r"%USERPROFILE%\{name}")));
    }
    let is_known = |p: &str| places.known.iter().any(|(_, k)| norm(k) == p);
    for (name, path) in subfolders(&places.home) {
        let wanted = if name.starts_with('.') {
            listed(&rules.user.dot_folders, &name)
        } else {
            !listed(&rules.user.skip, &name)
        };
        if wanted && !is_known(&norm(&path)) {
            let portable = crate::paths::contract_env(&path.to_string_lossy());
            candidates.push((name, path, portable));
        }
    }
    for (name, path) in subfolders(&places.drive) {
        if !listed(&rules.drive.skip, &name) && !is_known(&norm(&path)) {
            let full = path.to_string_lossy().into_owned();
            candidates.push((full.clone(), path, full));
        }
    }
    let users = places.home.parent().map(Path::to_path_buf);
    let public = users.as_ref().map(|u| u.join("Public"));
    if let Some(public) = public.filter(|p| p.is_dir()) {
        let full = public.to_string_lossy().into_owned();
        candidates.push((full.clone(), public, full));
    }

    let mut out = Vec::new();
    for (name, path, portable) in candidates {
        let own = norm(&path);
        // Another drive isn't touched by the reset.
        if cancel.load(Ordering::Relaxed) || !within(&own, &drive) || covered(&own) {
            continue;
        }
        // Counted on their own, or already safe.
        let mut skip: HashSet<String> = kept.iter().chain(&ignore).cloned().collect();
        skip.extend(places.known.iter().map(|(_, p)| norm(p)));
        skip.extend(
            rules
                .public
                .skip
                .iter()
                .map(|n| norm(&users.clone().unwrap_or_default().join("Public").join(n))),
        );
        skip.remove(&own);
        let (files, bytes) = measure(&path, &skip, cancel);
        if files == 0 {
            continue;
        }
        let note = rules
            .note
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&name))
            .map(|n| n.text.clone())
            .unwrap_or_default();
        out.push(Leftover {
            kind: Kind::Folder,
            name,
            path,
            files,
            bytes,
            note,
            portable,
        });
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.bytes));
    if !covered(&home) {
        out.extend(loose_files(&places.home));
    }
    if let Some(users) = users {
        out.extend(other_accounts(&users, &home, rules));
    }
    out
}

/// Files directly in the user folder.
fn loose_files(home: &Path) -> Option<Leftover> {
    let (mut files, mut bytes) = (0, 0);
    for entry in std::fs::read_dir(home).ok()?.flatten() {
        let name = entry.file_name();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file()
            && !is_hidden(&meta)
            && counts(&name, &meta)
            && !name.to_string_lossy().starts_with('.')
            && !name.to_string_lossy().to_lowercase().starts_with("ntuser")
        {
            files += 1;
            bytes += meta.len();
        }
    }
    (files > 0).then(|| Leftover {
        kind: Kind::Loose,
        name: "Files right in your user folder".into(),
        path: home.to_path_buf(),
        files,
        bytes,
        note: "Move them into a folder that is backed up".into(),
        portable: String::new(),
    })
}

fn other_accounts(users: &Path, home: &str, rules: &Rules) -> Vec<Leftover> {
    subfolders(users)
        .into_iter()
        .filter(|(name, path)| !listed(&rules.accounts.skip, name) && norm(path) != home)
        // A folder this account can read without a user registry in it is
        // left from something else.
        .filter(|(_, path)| std::fs::read_dir(path).is_err() || path.join("NTUSER.DAT").exists())
        .map(|(name, path)| Leftover {
            kind: Kind::Account,
            name: format!("Files of {name}"),
            path,
            files: 0,
            bytes: 0,
            note: "Sign in to that account and back up there too".into(),
            portable: String::new(),
        })
        .collect()
}

/// The folders `backup` holds, for [`find`].
pub fn kept_by(backup: &BackupDir) -> Vec<PathBuf> {
    crate::folders::read_saved(backup)
        .map(|s| s.folders.iter().map(|f| f.target()).collect())
        .unwrap_or_default()
}

/// Files and bytes of the folders in the list.
pub fn total(list: &[Leftover]) -> (usize, u64) {
    list.iter()
        .fold((0, 0), |(f, b), l| (f + l.files, b + l.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn places(root: &Path) -> Places {
        let home = root.join("Users").join("Alex");
        Places {
            drive: root.to_path_buf(),
            known: ["Desktop", "Documents", "Downloads"]
                .iter()
                .map(|n| (n.to_string(), home.join(n)))
                .collect(),
            home,
            ignore: vec![root.join("Stuff").join("Games")],
        }
    }

    fn names(list: &[Leftover]) -> Vec<&str> {
        list.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn lists_what_no_chosen_folder_covers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let home = root.join(r"Users\Alex");
        write(&home.join(r"Documents\a.txt"), "kept");
        write(&home.join(r"Downloads\setup.zip"), "123456789");
        write(&home.join(r"Desktop\Game.lnk"), "only a shortcut");
        write(&home.join(r"Projects\app\main.rs"), "12345");
        write(&home.join(r"Projects\kept\x.txt"), "kept elsewhere");
        write(&home.join(r"AppData\Local\x.bin"), "program data");
        write(&home.join(r".cache\x"), "cache");
        write(&home.join(r".ssh\id"), "key");
        write(&home.join("notes.txt"), "loose");
        write(&root.join(r"Windows\x.dll"), "windows");
        write(&root.join(r"Program Files (x86)\x.exe"), "program");
        write(&root.join(r"Stuff\Games\big.pak"), "a game");
        write(&root.join(r"Stuff\my.txt"), "12");
        write(&root.join(r"Users\Anna\NTUSER.DAT"), "registry");
        write(&root.join(r"Users\Public\Documents\p.txt"), "1");
        write(&root.join(r"Users\Public\Libraries\r.ms"), "1");

        let kept = [home.join("Documents"), home.join(r"projects\KEPT")];
        let list = find(&places(root), &kept, &AtomicBool::new(false));
        let stuff = root.join("Stuff").display().to_string();
        let public = root.join(r"Users\Public").display().to_string();
        assert_eq!(
            names(&list),
            [
                "Downloads",
                "Projects",
                ".ssh",
                &stuff,
                &public,
                "Files right in your user folder",
                "Files of Anna"
            ]
        );
        assert_eq!((list[1].files, list[1].bytes), (1, 5), "the rest is kept");
        assert_eq!((list[3].files, list[3].bytes), (1, 2), "not the game");
        assert_eq!(list[4].files, 1);
        assert!(!list[2].note.is_empty());
        assert_eq!(list[0].spec().unwrap().path, r"%USERPROFILE%\Downloads");
        assert!(list[5].spec().is_none() && list[6].spec().is_none());
        assert_eq!(total(&list[..2]), (2, 14));
    }

    #[test]
    fn a_folder_moved_to_another_drive_is_safe() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        write(&other.path().join(r"Downloads\a.zip"), "1");
        write(&dir.path().join(r"Users\Alex\Desktop\a.txt"), "1");
        let mut p = places(dir.path());
        p.known[2].1 = other.path().join("Downloads");
        let list = find(&p, &[], &AtomicBool::new(false));
        assert_eq!(names(&list), ["Desktop"]);
        // Everything in the user folder is chosen: nothing to say.
        let all = [p.home.clone()];
        assert!(find(&p, &all, &AtomicBool::new(false)).is_empty());
    }

    #[test]
    fn names_match_whole_or_with_a_star() {
        let list = ["OneDrive*".to_string(), "Links".to_string()];
        assert!(listed(&list, "onedrive - Example"));
        assert!(listed(&list, "links"));
        assert!(!listed(&list, "Links2"));
        assert!(within(r"c:\a\b", r"c:\a") && !within(r"c:\ab", r"c:\a"));
    }
}
