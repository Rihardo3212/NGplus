//! The list of files each backed-up folder held at the last backup
//! (`<backup>\folder-lists\<folder>.tsv`).
//!
//! NGplus never deletes from a backup, so a file that was deleted or renamed
//! on the PC stays in the copy. The list says which files really belong to
//! the last backup: restoring takes only those (an old branch file coming
//! back in a `.git` folder would undo commits), and *Check backup* knows
//! what has to be there. It also remembers empty folders, which some
//! programs need (Git doesn't accept a repository without `refs`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, Result};
use crate::folders::{FileEntry, FolderScan};

const HEADER: &str = "# NGplus file list 1";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileList {
    pub files: Vec<FileEntry>,
    /// Folders with nothing in them.
    pub dirs: Vec<PathBuf>,
}

/// How paths are compared: Windows doesn't tell upper from lower case.
pub fn key(rel: &Path) -> String {
    rel.to_string_lossy().to_lowercase()
}

pub fn path(lists: &Path, dir: &str) -> PathBuf {
    lists.join(format!("{dir}.tsv"))
}

impl FileList {
    pub fn keys(&self) -> HashSet<String> {
        self.files.iter().map(|f| key(&f.rel)).collect()
    }

    /// The text of the file; `None` when a name can't be written as text
    /// (half a Unicode character, which Windows allows).
    fn to_text(scan: &FolderScan) -> Option<String> {
        let mut out = String::from(HEADER);
        out.push('\n');
        for f in &scan.files {
            let time = f
                .modified
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_millis().to_string())
                .unwrap_or_default();
            out.push_str(&format!("F\t{}\t{time}\t{}\n", f.size, f.rel.to_str()?));
        }
        for d in &scan.empty_dirs {
            out.push_str(&format!("D\t{}\n", d.to_str()?));
        }
        Some(out)
    }

    fn parse(text: &str) -> Option<FileList> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut out = FileList::default();
        for line in lines {
            if let Some(rest) = line.strip_prefix("F\t") {
                let mut parts = rest.splitn(3, '\t');
                let size = parts.next()?.parse().ok()?;
                let modified = parts
                    .next()?
                    .parse()
                    .ok()
                    .map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
                out.files.push(FileEntry {
                    rel: safe_rel(parts.next()?)?,
                    size,
                    modified,
                });
            } else if let Some(rel) = line.strip_prefix("D\t") {
                out.dirs.push(safe_rel(rel)?);
            }
        }
        Some(out)
    }
}

/// A path that stays inside its folder; the list may have been edited.
fn safe_rel(text: &str) -> Option<PathBuf> {
    let rel = PathBuf::from(text);
    let inside = rel
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    (inside && !text.is_empty()).then_some(rel)
}

/// Writes the list for the copy in `dir`.
pub fn write(lists: &Path, dir: &str, scan: &FolderScan) -> Result<()> {
    let file = path(lists, dir);
    match FileList::to_text(scan) {
        Some(text) => crate::error::write_string(&file, &text),
        // Without a list restoring takes everything in the copy. An older
        // list would leave files out, so it goes (it's NGplus's own file).
        None if file.exists() => {
            std::fs::remove_file(&file).map_err(|e| Error::io("could not remove", &file, e))
        }
        None => Ok(()),
    }
}

/// The list for the copy in `dir`. `None` for backups made before 0.24.
pub fn read(lists: &Path, dir: &str) -> Option<FileList> {
    let file = path(lists, dir);
    let text = std::fs::read_to_string(&file).ok()?;
    let list = FileList::parse(&text);
    if list.is_none() {
        tracing::warn!(
            "{} is damaged; using every file in the copy",
            file.display()
        );
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let scan = FolderScan {
            files: vec![FileEntry {
                rel: PathBuf::from(r"a b\ž # tab.txt"),
                size: 7,
                modified: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            }],
            empty_dirs: vec![PathBuf::from(r"proj\.git\refs\heads")],
            ..Default::default()
        };
        write(dir.path(), "Documents", &scan).unwrap();
        let list = read(dir.path(), "Documents").unwrap();
        assert_eq!(list.files, scan.files);
        assert_eq!(list.dirs, scan.empty_dirs);
        assert!(read(dir.path(), "Pictures").is_none());
    }

    #[test]
    fn a_damaged_list_is_not_used() {
        assert!(FileList::parse("").is_none());
        assert!(FileList::parse("F\t1\t\ta.txt").is_none(), "no header");
        let with = |line: &str| FileList::parse(&format!("{HEADER}\n{line}\n"));
        assert!(with("F\t1\t\ta.txt").is_some());
        assert!(with("F\tx\t\ta.txt").is_none());
        assert!(
            with("F\t1\t\t..\\..\\a.txt").is_none(),
            "outside the folder"
        );
        assert!(with("D\tC:\\Windows").is_none());
    }
}
