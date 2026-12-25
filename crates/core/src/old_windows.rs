//! "Remove the old Windows": deletes `C:\Windows.old` at the end of a
//! restore, when the user ticks it.
//!
//! Windows setup started from inside Windows can't wipe the drive it runs
//! from, so even "Keep nothing" moves the old Windows (and the old user
//! folders) into `C:\Windows.old`. Reinstall from an ISO (a clean install
//! onto the same partition) leaves only the old user folders there, in
//! `C:\Windows.old\Users`. Windows deletes it by itself after 10
//! days ("Delete your previous version of Windows", support.microsoft.com).
//! Only a clean install from a USB stick after deleting the partition starts
//! without one.
//!
//! The folder belongs to TrustedInstaller and holds the old system, so
//! NGplus doesn't delete it file by file: it runs Windows' own Disk Cleanup
//! handler for "Previous Windows installation(s)" (`cleanmgr /sagerun`, with
//! only that handler ticked under its own `StateFlags` number, removed again
//! afterwards). It runs last in the job, and only if every step before it
//! worked (see [`Step::needs_earlier_success`]): until then the old Windows
//! is the safety net for anything the backup missed. It can't be undone,
//! and the preview says so.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::registry::{Hive, RegData, Registry};

/// Disk Cleanup's handler for previous Windows installations.
pub const HANDLER: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches\Previous Installations";
/// NGplus's `cleanmgr /sagerun:n` number. Disk Cleanup runs every handler
/// that has a `StateFlags<n>` value of 2; only [`HANDLER`] gets this one.
pub const SAGE_NUMBER: u32 = 6578;
/// Where to do it by hand if Disk Cleanup can't.
pub const BY_HAND: &str =
    "Settings → System → Storage → Temporary files → Previous Windows installation(s)";

fn flag_name() -> String {
    format!("StateFlags{SAGE_NUMBER:04}")
}

/// `C:\Windows.old`, when it holds an old Windows.
pub fn find() -> Option<PathBuf> {
    crate::reset_guide::windows_old()
}

/// Below this an incomplete count says nothing: a real Windows is far bigger,
/// so nearly all of it was in folders this app can't read.
const TELLING_SIZE: u64 = 1 << 30;

/// "4.2 GB · " for the preview, or nothing when the size isn't known.
fn size_text(bytes: u64, complete: bool) -> String {
    match (bytes, complete) {
        (0, _) => String::new(),
        (_, true) => format!("{} · ", format_bytes(bytes)),
        (_, false) if bytes >= TELLING_SIZE => format!("at least {} · ", format_bytes(bytes)),
        _ => String::new(),
    }
}

/// ", about 12 GB freed" from the free space before and after.
fn freed_text(before: Option<u64>, after: Option<u64>) -> String {
    match before.zip(after).map(|(b, a)| a.saturating_sub(b)) {
        Some(freed) if freed > 0 => format!(", about {} freed", format_bytes(freed)),
        _ => String::new(),
    }
}

/// Adds up the sizes of the files it can read, for at most `budget`.
/// Returns the bytes and whether it saw everything.
pub fn measure(path: &Path, budget: Duration) -> (u64, bool) {
    let start = Instant::now();
    let mut bytes = 0;
    let mut complete = true;
    for entry in walkdir::WalkDir::new(path).follow_links(false) {
        if start.elapsed() > budget {
            return (bytes, false);
        }
        match entry {
            Ok(e) if e.file_type().is_file() => {
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
            Ok(_) => {}
            // Folders of the old accounts aren't readable without admin.
            Err(_) => complete = false,
        }
    }
    (bytes, complete)
}

/// With admin rights: ticks only the "Previous Installations" handler under
/// NGplus's number, runs Disk Cleanup with `run`, unticks it again, and
/// checks that `old` is gone.
pub fn remove(
    reg: &mut dyn Registry,
    old: &Path,
    run: impl FnOnce() -> Result<()>,
) -> Result<String> {
    if !crate::reset_guide::holds_old_windows(old) {
        return Ok(format!("{} isn't there any more", old.display()));
    }
    if !reg.key_exists(Hive::LocalMachine, HANDLER)? {
        return Err(Error::Message(format!(
            "Disk Cleanup has no \"Previous Windows installation(s)\" option on this PC. Remove it in {BY_HAND}."
        )));
    }
    let flag = flag_name();
    reg.set(Hive::LocalMachine, HANDLER, &flag, &RegData::Dword(2))?;
    let ran = run();
    // Always untick it again, so later Disk Cleanup runs aren't affected.
    let unticked = reg.delete(Hive::LocalMachine, HANDLER, &flag);
    ran?;
    unticked?;
    if crate::reset_guide::holds_old_windows(old) {
        return Err(Error::Message(format!(
            "Disk Cleanup ran, but {} is still there. Remove it in {BY_HAND}.",
            old.display()
        )));
    }
    Ok(format!("removed {}", old.display()))
}

/// Runs Disk Cleanup with NGplus's handler selection and waits for it.
pub fn run_cleanmgr() -> Result<()> {
    let mut cmd = crate::process::command("cleanmgr.exe");
    cmd.arg(format!("/sagerun:{SAGE_NUMBER}"));
    let out = crate::process::run(cmd)?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::Command {
            program: "cleanmgr".into(),
            message: crate::process::first_line(&out.stderr)
                .unwrap_or("Disk Cleanup stopped with an error")
                .into(),
        })
    }
}

/// The admin part: the real registry, Disk Cleanup and `C:\Windows.old`.
pub fn remove_now() -> Result<String> {
    let old = PathBuf::from(format!(r"{}\Windows.old", crate::paths::windows_drive()));
    remove(&mut crate::registry::WinRegistry, &old, run_cleanmgr)
}

/// Deletes `C:\Windows.old` at the end of a restore.
pub struct RemoveOldWindows {
    path: PathBuf,
    size: Option<(u64, bool)>,
}

impl RemoveOldWindows {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        RemoveOldWindows {
            path: path.into(),
            size: None,
        }
    }
}

impl Step for RemoveOldWindows {
    fn title(&self) -> String {
        "Remove the old Windows".into()
    }

    fn needs_earlier_success(&self) -> bool {
        true
    }

    fn preview(&mut self) -> Result<Preview> {
        if !crate::reset_guide::holds_old_windows(&self.path) {
            return Ok(Preview {
                summary: "No old Windows to remove".into(),
                items: Vec::new(),
            });
        }
        let (bytes, complete) = *self
            .size
            .get_or_insert_with(|| measure(&self.path, Duration::from_secs(15)));
        let size = size_text(bytes, complete);
        Ok(Preview {
            summary: format!("Free the space {} takes", self.path.display()),
            items: vec![
                PreviewItem::new(
                    ItemKind::Remove,
                    self.path.display().to_string(),
                    format!("{size}the previous Windows and anything still in its user folders"),
                )
                .admin(true),
                PreviewItem::new(
                    ItemKind::Warning,
                    "Can't be undone",
                    "you can't go back to the previous Windows, and files you didn't bring back \
                     are gone. Windows would remove it by itself after 10 days",
                ),
                PreviewItem::new(
                    ItemKind::Info,
                    "Only if everything else worked",
                    "runs after the rest; if a step before it fails or has warnings (an app \
                     that didn't install, a file that didn't copy), the old Windows stays",
                ),
                PreviewItem::new(
                    ItemKind::Info,
                    "How",
                    "Windows' own Disk Cleanup, \"Previous Windows installation(s)\". \
                     Its window shows for a moment; let it finish (Cancel keeps the old Windows)",
                ),
            ],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        if !crate::reset_guide::holds_old_windows(&self.path) {
            ctx.progress(1.0, "Done");
            return Ok(StepReport::new("No old Windows was there"));
        }
        ctx.progress(
            0.1,
            "Removing the old Windows (this can take a few minutes)…",
        );
        let before = crate::os::free_space(&self.path);
        let done = if crate::elevate::is_elevated() {
            remove_now()?
        } else {
            let journal = crate::tweaks::Journal::default_path()?;
            let result = crate::elevate::run_elevated(
                vec![crate::elevate::Action::RemoveOldWindows],
                &journal,
            )?;
            let r = result
                .results
                .into_iter()
                .next()
                .ok_or_else(|| Error::msg("the admin step returned nothing"))?;
            if !r.ok {
                return Err(Error::Message(r.message));
            }
            r.message
        };
        ctx.log(&done);
        ctx.progress(1.0, "Done");
        let freed = freed_text(before, crate::os::free_space(&self.path));
        Ok(StepReport::new(format!("Removed the old Windows{freed}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::FakeRegistry;

    fn old_windows() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Windows.old");
        std::fs::create_dir_all(old.join("Windows").join("System32")).unwrap();
        std::fs::create_dir_all(old.join("Users").join("Alex")).unwrap();
        std::fs::write(old.join("Users").join("Alex").join("notes.txt"), "12345").unwrap();
        (dir, old)
    }

    fn with_handler() -> FakeRegistry {
        let mut reg = FakeRegistry::new();
        reg.set(
            Hive::LocalMachine,
            HANDLER,
            "Name",
            &RegData::String("Previous Installations".into()),
        )
        .unwrap();
        reg
    }

    #[test]
    fn ticks_only_its_own_number_and_unticks_it_again() {
        let (_d, old) = old_windows();
        let mut reg = with_handler();
        let seen = std::cell::Cell::new(false);
        let done = remove(&mut reg, &old, || {
            // Stands in for Disk Cleanup.
            seen.set(true);
            std::fs::remove_dir_all(&old).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(seen.get());
        // The flag went on to the handler only (nothing else was touched)...
        assert!(reg.key_exists(Hive::LocalMachine, HANDLER).unwrap());
        assert!(done.starts_with("removed"));
        assert_eq!(
            reg.get(Hive::LocalMachine, HANDLER, "StateFlags6578")
                .unwrap(),
            None
        );
    }

    #[test]
    fn unticks_even_when_cleanup_fails() {
        let (_d, old) = old_windows();
        let mut reg = with_handler();
        remove(&mut reg, &old, || Err(Error::msg("cleanmgr failed"))).unwrap_err();
        assert_eq!(
            reg.get(Hive::LocalMachine, HANDLER, "StateFlags6578")
                .unwrap(),
            None
        );
        // And the old Windows is still there.
        assert!(crate::reset_guide::holds_old_windows(&old));
    }

    #[test]
    fn says_so_when_the_folder_survives_or_there_is_no_handler() {
        let (_d, old) = old_windows();
        let err = remove(&mut with_handler(), &old, || Ok(()))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("still there") && err.contains("Temporary files"),
            "{err}"
        );

        let err = remove(&mut FakeRegistry::new(), &old, || panic!("must not run"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Temporary files"), "{err}");
    }

    #[test]
    fn nothing_to_do_without_an_old_windows() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("Windows.old");
        std::fs::create_dir(&empty).unwrap();
        let done = remove(&mut with_handler(), &empty, || panic!("must not run")).unwrap();
        assert!(done.contains("isn't there"));
        let mut step = RemoveOldWindows::new(&empty);
        assert!(step.preview().unwrap().items.is_empty());
    }

    #[test]
    fn sizes_are_only_said_when_they_mean_something() {
        assert_eq!(size_text(5 << 30, true), "5.0 GB · ");
        assert_eq!(size_text(5 << 30, false), "at least 5.0 GB · ");
        // Without admin only a few files of the old Windows are readable.
        assert_eq!(size_text(2_500_000, false), "");
        assert_eq!(size_text(0, true), "");
        assert_eq!(
            freed_text(Some(10 << 30), Some(22 << 30)),
            ", about 12.0 GB freed"
        );
        assert_eq!(freed_text(Some(10), Some(5)), "");
        assert_eq!(freed_text(None, Some(5)), "");
    }

    #[test]
    fn preview_warns_and_needs_a_clean_run() {
        let (_d, old) = old_windows();
        let mut step = RemoveOldWindows::new(&old);
        assert!(step.needs_earlier_success());
        let preview = step.preview().unwrap();
        assert!(preview.items[0].needs_admin);
        assert!(preview.items[0].detail.starts_with("5 B"));
        assert!(
            preview
                .items
                .iter()
                .any(|i| i.kind == ItemKind::Warning && i.label == "Can't be undone")
        );
        // The preview changes nothing.
        assert!(old.join("Users").join("Alex").join("notes.txt").is_file());
    }

    #[test]
    fn measures_within_a_budget() {
        let (_d, old) = old_windows();
        assert_eq!(measure(&old, Duration::from_secs(5)), (5, true));
        assert!(!measure(&old, Duration::ZERO).1);
    }
}
