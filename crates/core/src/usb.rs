//! "Prepare USB": adds an answer file (`Autounattend.xml`) and a copy of
//! NGplus to a Windows install USB stick, so setup skips the Microsoft
//! account and privacy screens and NGplus opens at the first sign-in.
//!
//! Setup still asks for the disk to install to, so nothing is wiped
//! automatically. The local account is made by the answer file with the name
//! the user picks and no password (newer setup builds stop when the account
//! screens are hidden and no account is given). The answer file template
//! lives in `data/autounattend.xml`.
//!
//! Nothing on the stick is deleted: an answer file that is already there and
//! not ours is renamed first, and "remove" only removes NGplus's own files
//! and puts the renamed one back.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::system::{Drive, DriveKind};

/// The answer file template; [`answer_file`] fills in the account name.
pub const ANSWER_TEMPLATE: &str = include_str!("../../../data/autounattend.xml");
/// Replaced by the account name in the template.
const ACCOUNT_SLOT: &str = "{{ACCOUNT}}";
/// Longest local account name Windows allows.
const MAX_ACCOUNT_LEN: usize = 20;
/// Names Windows keeps for itself (built-in accounts and groups). Tried one
/// by one on build 26300: Windows refuses to make an account with them, which
/// would stop setup.
const RESERVED_NAMES: &[&str] = &[
    "administrator",
    "administrators",
    "guest",
    "guests",
    "user",
    "users",
    "defaultaccount",
    "defaultuser0",
    "wdagutilityaccount",
    "system",
    "everyone",
    "none",
    "network",
    "service",
    "interactive",
    "batch",
    "anonymous logon",
    "network service",
    "local service",
    "local",
    "self",
    "builtin",
    "creator owner",
    "authenticated users",
    "power users",
    "backup operators",
    "remote desktop users",
    "event log readers",
    "device owners",
    "replicator",
    "iis_iusrs",
];
/// Found in every answer file NGplus writes.
pub const MARKER: &str = "Made by NGplus";
/// Setup only looks for this name, at the root of the drive.
pub const ANSWER_NAME: &str = "Autounattend.xml";
/// An answer file that was already on the stick is renamed to this.
pub const KEPT_NAME: &str = "Autounattend (before NGplus).xml";
/// Folder on the stick with the copy of NGplus (the answer file looks for it).
pub const SETUP_DIR: &str = "NewGamePlus-setup";
/// What versions before 0.20.0 (then called NewGame+) wrote instead.
const LEGACY_MARKER: &str = "Made by NewGame+";
const LEGACY_KEPT_NAME: &str = "Autounattend (before NewGame+).xml";

/// Is this answer file one that NGplus (or NewGame+) wrote?
pub fn is_marked(text: &str) -> bool {
    text.contains(MARKER) || text.contains(LEGACY_MARKER)
}

/// The kept answer file in `dir`: `name`, or `legacy` (the name versions
/// called NewGame+ used) when only that one is there.
pub(crate) fn kept_file(dir: &Path, name: &str, legacy: &str) -> PathBuf {
    let new = dir.join(name);
    let old = dir.join(legacy);
    if !new.is_file() && old.is_file() {
        old
    } else {
        new
    }
}

fn kept_on(root: &Path) -> PathBuf {
    kept_file(root, KEPT_NAME, LEGACY_KEPT_NAME)
}

const README: &str = "This folder was added by NGplus (Prepare USB).\r\n\
\r\n\
Windows setup copies ngplus.exe from here to the desktop and opens it at the\r\n\
first sign-in. Autounattend.xml at the root of the stick makes setup skip the\r\n\
Microsoft account and privacy screens.\r\n\
\r\n\
To install Windows the normal way, use \"Remove from USB\" in NGplus, or\r\n\
delete Autounattend.xml and this folder.\r\n";

/// A drive that holds Windows setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallUsb {
    /// "E:"
    pub letter: String,
    pub label: String,
    pub size: u64,
    pub state: UsbState,
}

impl InstallUsb {
    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}\\", self.letter))
    }

    /// "E: ESD-USB · 32.0 GB"
    pub fn describe(&self) -> String {
        let label = if self.label.is_empty() {
            String::new()
        } else {
            format!(" {}", self.label)
        };
        format!(
            "{}{label} · {}",
            self.letter,
            crate::paths::format_bytes(self.size)
        )
    }
}

/// What NGplus finds on a setup stick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbState {
    /// `Autounattend.xml` is NGplus's, so setup will use it (even when the
    /// copy of NGplus is gone).
    pub prepared: bool,
    /// An `Autounattend.xml` from someone else is at the root.
    pub other_answer_file: bool,
    /// An earlier answer file NGplus renamed is there.
    pub kept_answer_file: bool,
}

impl UsbState {
    pub fn read(root: &Path) -> UsbState {
        let answer = root.join(ANSWER_NAME);
        let ours = std::fs::read_to_string(&answer).map(|t| is_marked(&t)).ok();
        UsbState {
            prepared: ours == Some(true),
            other_answer_file: answer.is_file() && ours != Some(true),
            kept_answer_file: kept_on(root).is_file(),
        }
    }
}

/// Windows setup media: `setup.exe` and `sources\install.wim/esd/swm`.
pub fn is_windows_setup(root: &Path) -> bool {
    root.join("setup.exe").is_file()
        && ["install.wim", "install.esd", "install.swm"]
            .iter()
            .any(|f| root.join("sources").join(f).is_file())
}

/// Setup sticks among `drives` (never the Windows drive or network drives).
/// USB drives come first: a folder with setup files on an internal drive also
/// counts, but is rarely what is meant.
pub fn find_install_usbs(drives: &[Drive]) -> Vec<InstallUsb> {
    find_install_usbs_with(drives, |d| PathBuf::from(format!("{}\\", d.letter)))
}

fn find_install_usbs_with(
    drives: &[Drive],
    root_of: impl Fn(&Drive) -> PathBuf,
) -> Vec<InstallUsb> {
    let mut candidates: Vec<&Drive> = drives.iter().collect();
    // Stable: keeps drive-letter order within each group.
    candidates.sort_by_key(|d| d.kind != DriveKind::Removable);
    candidates
        .into_iter()
        .filter(|d| !d.is_windows && matches!(d.kind, DriveKind::Removable | DriveKind::Local))
        .filter_map(|d| {
            let root = root_of(d);
            is_windows_setup(&root).then(|| InstallUsb {
                letter: d.letter.clone(),
                label: d.label.clone(),
                size: d.size,
                state: UsbState::read(&root),
            })
        })
        .collect()
}

/// Checks a local account name the way Windows does and returns it trimmed,
/// or says what is wrong with it.
pub fn check_account_name(name: &str) -> std::result::Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name for the Windows account.".into());
    }
    // Windows counts UTF-16 units: an emoji is two.
    if name.encode_utf16().count() > MAX_ACCOUNT_LEN {
        return Err(format!(
            "The account name can be at most {MAX_ACCOUNT_LEN} characters."
        ));
    }
    const NOT_ALLOWED: &str = "\"/\\[]:;|=,+*?<>@%";
    if let Some(c) = name
        .chars()
        .find(|c| NOT_ALLOWED.contains(*c) || c.is_control())
    {
        return Err(format!("The account name can't contain {c}"));
    }
    if name.chars().all(|c| c == '.' || c == ' ') {
        return Err("The account name needs a letter or number.".into());
    }
    if name.ends_with('.') {
        return Err("The account name can't end with a period.".into());
    }
    let lower = name.to_lowercase();
    if RESERVED_NAMES.contains(&lower.as_str()) || is_dos_device_name(&lower) {
        return Err(format!(
            "\"{name}\" is reserved by Windows; pick another name."
        ));
    }
    Ok(name.to_string())
}

/// CON, PRN, AUX, NUL, COM1-9 and LPT1-9 can't be folder names, so Windows
/// can't make a user folder for them.
fn is_dos_device_name(lower: &str) -> bool {
    matches!(lower, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|p| {
            lower
                .strip_prefix(p)
                .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
        })
}

/// The current Windows user name, when it would also work as the new
/// account's name (a suggestion for the name field).
pub fn suggested_account_name() -> Option<String> {
    std::env::var("USERNAME")
        .ok()
        .and_then(|n| check_account_name(&n).ok())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The answer file for a local account called `account` (already checked
/// with [`check_account_name`]).
pub fn answer_file(account: &str) -> String {
    ANSWER_TEMPLATE.replace(ACCOUNT_SLOT, &xml_escape(account))
}

fn io<'a>(action: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |e| Error::io(action, path, e)
}

/// Copies NGplus and `readme` into `dir`, where the answer file's specialize
/// command looks for it. The copy only gets its name once it is complete, so
/// a full or unplugged drive never leaves half an exe for setup to copy.
pub(crate) fn copy_exe(exe: &Path, dir: &Path, readme: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).map_err(io("create", dir))?;
    let target = dir.join("ngplus.exe");
    // Running from that very copy: nothing to do.
    let same = matches!(
        (std::fs::canonicalize(exe), std::fs::canonicalize(&target)),
        (Ok(a), Ok(b)) if a == b
    );
    if !same {
        let temp = dir.join("ngplus.exe.ngplus-tmp");
        let copied = std::fs::copy(exe, &temp).and_then(|_| std::fs::rename(&temp, &target));
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&temp);
            return Err(Error::io("copy to", &target, e));
        }
    }
    crate::error::write_string(dir.join("README.txt"), readme)?;
    Ok(target)
}

/// Writes the answer file `name` into `dir`. One from someone else
/// (`other`) is renamed to `kept` first, and gets its name back when the
/// new one can't be written.
pub(crate) fn place_answer(
    dir: &Path,
    name: &str,
    other: bool,
    kept: &str,
    text: &str,
) -> Result<()> {
    let answer = dir.join(name);
    let kept = dir.join(kept);
    if other {
        std::fs::rename(&answer, &kept).map_err(io("rename", &answer))?;
    }
    crate::error::write_string(&answer, text).inspect_err(|_| {
        if other {
            let _ = std::fs::rename(&kept, &answer);
        }
    })
}

/// Why the answer file can't be used with the Windows in `root`, if it
/// can't: it is written for Intel and AMD PCs, and setup skips the parts for
/// another processor without a word.
pub(crate) fn wrong_processor(root: &Path) -> Option<String> {
    let arch = ["install.wim", "install.esd", "install.swm"]
        .iter()
        .find_map(|f| crate::wim::image_arch(&root.join("sources").join(f)))?;
    (arch != crate::wim::ARCH_AMD64).then(|| {
        format!(
            "{} is Windows for ARM or 32-bit PCs. Skipping the Microsoft account only works \
             with Windows for Intel and AMD PCs (x64).",
            root.display()
        )
    })
}

/// Adds the answer file and NGplus to a setup stick.
pub struct PrepareUsbStep {
    root: PathBuf,
    exe: PathBuf,
    account: String,
}

impl PrepareUsbStep {
    /// `root` is the stick ("E:\"), `exe` the ngplus.exe to copy, `account`
    /// the name of the local account setup makes.
    pub fn new(root: impl Into<PathBuf>, exe: impl Into<PathBuf>, account: &str) -> Self {
        PrepareUsbStep {
            root: root.into(),
            exe: exe.into(),
            account: account.trim().to_string(),
        }
    }

    fn check(&self) -> Result<UsbState> {
        check_account_name(&self.account).map_err(Error::Message)?;
        if !is_windows_setup(&self.root) {
            return Err(Error::Message(format!(
                "{} is not a Windows setup USB (no setup.exe and sources\\install.wim). \
                 Make one with Microsoft's Media Creation Tool first.",
                self.root.display()
            )));
        }
        if let Some(why) = wrong_processor(&self.root) {
            return Err(Error::Message(why));
        }
        if !self.exe.is_file() {
            return Err(Error::Message(format!(
                "{} was not found",
                self.exe.display()
            )));
        }
        let state = UsbState::read(&self.root);
        if state.other_answer_file && state.kept_answer_file {
            return Err(Error::Message(format!(
                "{} already has {ANSWER_NAME} and {KEPT_NAME}. Move one of them off the stick first.",
                self.root.display()
            )));
        }
        Ok(state)
    }
}

impl Step for PrepareUsbStep {
    fn title(&self) -> String {
        "Prepare USB".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let state = self.check()?;
        let mut items = Vec::new();
        if state.other_answer_file {
            items.push(PreviewItem::new(
                ItemKind::Change,
                format!("{ANSWER_NAME} that is already there"),
                format!("renamed to \"{KEPT_NAME}\"; Remove from USB puts it back"),
            ));
        }
        items.push(PreviewItem::new(
            ItemKind::Add,
            ANSWER_NAME,
            if state.prepared {
                "updated; skips the Microsoft account, license and privacy screens"
            } else {
                "skips the Microsoft account, license and privacy screens"
            },
        ));
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!("Local account \"{}\"", self.account),
            "made by setup with no password and signed in to once by itself; add a \
             password afterwards in Settings → Accounts → Sign-in options",
        ));
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!("{SETUP_DIR}\\ngplus.exe"),
            "copied to the desktop during setup; opens Restore at the first sign-in",
        ));
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Still up to you in setup",
            "language, edition, the disk to install to, then region and keyboard",
        ));
        items.push(PreviewItem::new(
            ItemKind::Warning,
            "Keep the stick in",
            "until the desktop shows, so NGplus can be copied over",
        ));
        Ok(Preview {
            summary: format!("Prepare the setup USB on {}", self.root.display()),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let state = self.check()?;
        ctx.progress(0.2, "Copying NGplus…");
        let target = copy_exe(&self.exe, &self.root.join(SETUP_DIR), README)?;
        ctx.log(format!("copied NGplus to {}", target.display()));
        // Last, so a stick that is full or pulled out stays as it was.
        ctx.progress(0.9, "Writing the answer file…");
        let answer = self.root.join(ANSWER_NAME);
        place_answer(
            &self.root,
            ANSWER_NAME,
            state.other_answer_file,
            KEPT_NAME,
            &answer_file(&self.account),
        )?;
        if state.other_answer_file {
            ctx.log(format!("renamed the earlier answer file to {KEPT_NAME}"));
        }
        ctx.log(format!(
            "wrote {} (local account \"{}\")",
            answer.display(),
            self.account
        ));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} is ready: boot from it to reinstall Windows",
            self.root.display()
        ));
        if state.other_answer_file {
            report.warnings.push(format!(
                "The earlier answer file is kept as \"{KEPT_NAME}\"."
            ));
        }
        Ok(report)
    }
}

/// Takes NGplus's files off a setup stick and puts back an answer file it
/// renamed.
pub struct UnprepareUsbStep {
    root: PathBuf,
}

impl UnprepareUsbStep {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        UnprepareUsbStep { root: root.into() }
    }

    fn ours(&self) -> Vec<PathBuf> {
        let dir = self.root.join(SETUP_DIR);
        let mut out = Vec::new();
        let answer = self.root.join(ANSWER_NAME);
        if std::fs::read_to_string(&answer).is_ok_and(|t| is_marked(&t)) {
            out.push(answer);
        }
        for f in ["ngplus.exe", "README.txt"] {
            let p = dir.join(f);
            if p.is_file() {
                out.push(p);
            }
        }
        out
    }
}

impl Step for UnprepareUsbStep {
    fn title(&self) -> String {
        "Remove from USB".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let mut items: Vec<PreviewItem> = self
            .ours()
            .iter()
            .map(|p| {
                PreviewItem::new(
                    ItemKind::Remove,
                    p.strip_prefix(&self.root)
                        .unwrap_or(p)
                        .display()
                        .to_string(),
                    "added by NGplus",
                )
            })
            .collect();
        let state = UsbState::read(&self.root);
        if state.kept_answer_file && !state.other_answer_file {
            items.push(PreviewItem::new(
                ItemKind::Change,
                kept_on(&self.root)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| KEPT_NAME.into()),
                format!("renamed back to {ANSWER_NAME}"),
            ));
        }
        let summary = if items.is_empty() {
            "Nothing from NGplus on this stick".to_string()
        } else {
            format!("Make {} a normal setup USB again", self.root.display())
        };
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let files = self.ours();
        for f in &files {
            std::fs::remove_file(f).map_err(io("remove", f))?;
            ctx.log(format!("removed {}", f.display()));
        }
        // Only goes if empty, so the user's own files in it stay.
        let _ = std::fs::remove_dir(self.root.join(SETUP_DIR));
        let state = UsbState::read(&self.root);
        let mut restored = false;
        if state.kept_answer_file && !state.other_answer_file {
            let kept = kept_on(&self.root);
            let answer = self.root.join(ANSWER_NAME);
            std::fs::rename(&kept, &answer).map_err(io("rename", &kept))?;
            ctx.log(format!("put back {}", answer.display()));
            restored = true;
        }
        ctx.progress(1.0, "Done");
        Ok(StepReport::new(format!(
            "Removed {} file{}{}",
            files.len(),
            if files.len() == 1 { "" } else { "s" },
            if restored {
                " and put the earlier answer file back"
            } else {
                ""
            }
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::StepContext;

    fn stick() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("usb");
        std::fs::create_dir_all(root.join("sources")).unwrap();
        std::fs::write(root.join("setup.exe"), "setup").unwrap();
        std::fs::write(root.join("sources").join("install.esd"), "image").unwrap();
        let exe = dir.path().join("ngplus.exe");
        std::fs::write(&exe, "exe").unwrap();
        (dir, root, exe)
    }

    fn ctx_run(step: &mut dyn Step) -> Result<StepReport> {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.run(&StepContext::new(0, &tx, &cancel, &log))
    }

    fn run(step: &mut dyn Step) -> StepReport {
        step.preview().unwrap();
        ctx_run(step).unwrap()
    }

    #[test]
    fn answer_file_is_valid_and_safe() {
        assert!(ANSWER_TEMPLATE.contains(MARKER));
        let text = answer_file("Gamer & Co");
        assert!(!text.contains(ACCOUNT_SLOT));
        let doc = roxmltree::Document::parse(&text).expect("well-formed XML");
        let account: Vec<&str> = doc
            .descendants()
            .filter(|n| {
                n.has_tag_name("Name")
                    || n.has_tag_name("DisplayName")
                    || n.has_tag_name("Username")
            })
            .filter_map(|n| n.text())
            .collect();
        assert_eq!(account, ["Gamer & Co", "Gamer & Co", "Gamer & Co"]);
        // Passwords are there only to say "none".
        let passwords: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("Password"))
            .map(|p| {
                p.children()
                    .find(|n| n.has_tag_name("Value"))
                    .and_then(|v| v.text())
                    .unwrap_or("")
            })
            .collect();
        assert_eq!(passwords, ["", ""]);
        // It signs in by itself only once.
        let count = doc
            .descendants()
            .find(|n| n.has_tag_name("LogonCount"))
            .and_then(|n| n.text());
        assert_eq!(count, Some("1"));
        // ...and turns it off afterwards: Windows leaves AutoAdminLogon on.
        assert!(text.contains(r"/v AutoAdminLogon /t REG_SZ /d 0 /f"));
        let names: Vec<&str> = doc
            .descendants()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        // Setup ignores an answer file on the stick that has no windowsPE
        // pass, so specialize and oobeSystem would never run.
        let passes: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("settings"))
            .filter_map(|n| n.attribute("pass"))
            .collect();
        assert_eq!(passes, ["windowsPE", "specialize", "oobeSystem"]);
        for needed in [
            "AcceptEula",
            "HideOnlineAccountScreens",
            "HideLocalAccountScreen",
            "LocalAccount",
            "AutoLogon",
            "HideEULAPage",
            "ProtectYourPC",
            "FirstLogonCommands",
            "RunSynchronous",
        ] {
            assert!(names.contains(&needed), "{needed}");
        }
        // Never wipe a disk or carry a key.
        for never in ["DiskConfiguration", "InstallTo", "ProductKey"] {
            assert!(!names.contains(&never), "{never}");
        }
        // The copy command and the answer file agree on the folder name.
        assert!(text.contains(&format!("{SETUP_DIR}\\ngplus.exe")));
        assert!(text.contains("--open after-reset"));
        // The exe ends up on the user's own desktop, where it can replace
        // itself when updating (the Public desktop needs admin rights).
        assert!(!text.contains("%PUBLIC%"));
        assert!(text.contains(r#""%USERPROFILE%\Desktop\NGplus.exe""#));
        // Explorer waits for RunOnce entries before the desktop counts as
        // ready; NGplus stays open, so it must be started, not run.
        assert!(text.contains(r#"/d "cmd.exe /c start \"\" "#));
    }

    /// The command with this `<Order>` in a pass, as setup runs it.
    fn command(text: &str, tag: &str, order: &str) -> String {
        let doc = roxmltree::Document::parse(text).unwrap();
        let value = |n: roxmltree::Node, name: &str| {
            n.children()
                .find(|c| c.has_tag_name(name))
                .and_then(|c| c.text())
                .map(str::to_string)
        };
        doc.descendants()
            .filter(|n| n.has_tag_name(tag))
            .find(|n| value(*n, "Order").as_deref() == Some(order))
            .and_then(|n| value(n, "Path").or_else(|| value(n, "CommandLine")))
            .unwrap()
    }

    /// Runs a "cmd.exe ..." line from the answer file with one environment
    /// variable changed.
    fn run_cmd(line: &str, var: &str, value: &Path) -> std::process::Output {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd.exe")
            .raw_arg(line.strip_prefix("cmd.exe ").unwrap())
            .env(var, value)
            .output()
            .unwrap()
    }

    #[test]
    fn opens_ngplus_for_account_names_that_mean_something_to_cmd() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Alex", "Tom & Jerry", "A^B", "Hi!", "a (b) 'c'"] {
            let home = dir.path().join(check_account_name(name).unwrap());
            std::fs::create_dir_all(home.join("Desktop")).unwrap();
            std::fs::write(home.join("Desktop").join("NGplus.exe"), "exe").unwrap();
            // Says what would go into the registry instead of doing it.
            let line = command(&answer_file(name), "SynchronousCommand", "3");
            assert!(line.contains(" reg add "));
            let out = run_cmd(&line.replace(" reg add ", " echo "), "USERPROFILE", &home);
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            let exe = home.join("Desktop").join("NGplus.exe");
            assert!(
                said.contains(&format!(
                    r#"/d "cmd.exe /c start \"\" \"{}\" --open after-reset" /f"#,
                    exe.display()
                )),
                "{name}: {said}"
            );
        }
    }

    #[test]
    fn setup_takes_the_newest_copy_of_ngplus() {
        let dir = tempfile::tempdir().unwrap();
        let line = command(&answer_file("Alex"), "RunSynchronousCommand", "1");
        // The longest command setup accepts there.
        assert!(line.len() <= 259, "{}", line.len());
        // Folders stand in for the drives.
        let line = line.replace(r"%d:\", &format!(r"{}\%d\", dir.path().display()));
        let age = |days: u64| {
            std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 3600)
        };
        let put = |drive: &str, text: &str, days: u64| {
            let setup = dir.path().join(drive).join(SETUP_DIR);
            std::fs::create_dir_all(&setup).unwrap();
            let exe = setup.join("ngplus.exe");
            std::fs::write(&exe, text).unwrap();
            let file = std::fs::File::options().write(true).open(&exe).unwrap();
            file.set_modified(age(days)).unwrap();
        };
        let data = dir.path().join("ProgramData");
        let copy = data.join(SETUP_DIR).join("NGplus.exe");

        // No copy anywhere: nothing is made, and setup sees no error.
        assert!(run_cmd(&line, "ProgramData", &data).status.success());
        assert!(!copy.exists());
        for (e, f, expected) in [(1, 9, "stick"), (9, 1, "backup")] {
            put("E", "stick", e);
            put("F", "backup", f);
            assert!(run_cmd(&line, "ProgramData", &data).status.success());
            assert_eq!(std::fs::read_to_string(&copy).unwrap(), expected);
            std::fs::remove_dir_all(&data).unwrap();
        }
    }

    #[test]
    fn account_names_follow_windows_rules() {
        assert_eq!(check_account_name("  Alex ").unwrap(), "Alex");
        assert_eq!(check_account_name("Gamer & Co").unwrap(), "Gamer & Co");
        assert!(check_account_name("ÄŗņēŠ").is_ok());
        assert!(check_account_name("Com10").is_ok());
        assert!(check_account_name("Lpt").is_ok());
        assert!(check_account_name("A.lex").is_ok());
        for bad in [
            "Alex.",
            "CON",
            "nul",
            "Com1",
            "LPT9",
            "",
            "   ",
            "...",
            "a/b",
            "a\\b",
            "x@y",
            "a\"b",
            "abcdefghijklmnopqrstu",
            "Administrator",
            "user",
            "Guest",
            "Network",
            "Power Users",
            // 11 characters, but Windows counts 22.
            "😀😀😀😀😀😀😀😀😀😀😀",
        ] {
            assert!(check_account_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn finds_only_setup_media() {
        let (_d, root, _exe) = stick();
        assert!(is_windows_setup(&root));
        assert!(!is_windows_setup(root.join("sources").as_path()));
    }

    #[test]
    fn usb_drives_come_before_internal_ones() {
        let (_d, root, _exe) = stick();
        let drive = |letter: &str, kind| Drive {
            letter: letter.into(),
            label: String::new(),
            kind,
            size: 1,
            free: 1,
            file_system: "NTFS".into(),
            is_windows: letter == "C:",
        };
        let drives = [
            drive("C:", DriveKind::Local),
            drive("D:", DriveKind::Local),
            drive("E:", DriveKind::Removable),
            drive("F:", DriveKind::Network),
        ];
        let found = find_install_usbs_with(&drives, |_| root.clone());
        let letters: Vec<&str> = found.iter().map(|u| u.letter.as_str()).collect();
        assert_eq!(letters, ["E:", "D:"]);
    }

    #[test]
    fn a_failed_copy_leaves_the_stick_as_it_was() {
        let (_d, root, exe) = stick();
        std::fs::write(root.join(ANSWER_NAME), "mine").unwrap();
        // A file where the folder should go makes the copy fail.
        std::fs::write(root.join(SETUP_DIR), "in the way").unwrap();
        let mut step = PrepareUsbStep::new(&root, &exe, "Alex");
        step.preview().unwrap();
        ctx_run(&mut step).unwrap_err();
        assert_eq!(
            std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap(),
            "mine"
        );
        assert!(!root.join(KEPT_NAME).exists());
    }

    #[test]
    fn works_when_started_from_the_stick_itself() {
        let (_d, root, exe) = stick();
        run(&mut PrepareUsbStep::new(&root, &exe, "Alex"));
        let own = root.join(SETUP_DIR).join("ngplus.exe");
        run(&mut PrepareUsbStep::new(&root, &own, "Sam"));
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "exe");
        assert!(
            std::fs::read_to_string(root.join(ANSWER_NAME))
                .unwrap()
                .contains("<Name>Sam</Name>")
        );
        // The answer file alone is still NGplus's, so it can be removed.
        std::fs::remove_file(&own).unwrap();
        assert!(UsbState::read(&root).prepared);
    }

    #[test]
    fn refuses_windows_for_another_processor() {
        let (_d, root, exe) = stick();
        std::fs::remove_file(root.join("sources").join("install.esd")).unwrap();
        let wim = root.join("sources").join("install.wim");
        std::fs::write(&wim, crate::wim::fake_for_arch(12)).unwrap();
        let err = PrepareUsbStep::new(&root, &exe, "Alex")
            .preview()
            .unwrap_err()
            .to_string();
        assert!(err.contains("ARM"), "{err}");
        std::fs::write(&wim, crate::wim::fake_for_arch(9)).unwrap();
        PrepareUsbStep::new(&root, &exe, "Alex").preview().unwrap();
    }

    #[test]
    fn prepare_then_remove_leaves_the_stick_as_it_was() {
        let (_d, root, exe) = stick();
        // A name Windows would refuse stops it before anything is written.
        assert!(PrepareUsbStep::new(&root, &exe, "Guest").preview().is_err());
        assert!(!root.join(ANSWER_NAME).exists());
        let mut prep = PrepareUsbStep::new(&root, &exe, "Alex");
        run(&mut prep);
        let state = UsbState::read(&root);
        assert!(state.prepared);
        let written = std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap();
        assert!(written.contains("<Name>Alex</Name>"));
        assert_eq!(
            std::fs::read_to_string(root.join(SETUP_DIR).join("ngplus.exe")).unwrap(),
            "exe"
        );
        // Preparing again just updates it.
        run(&mut PrepareUsbStep::new(&root, &exe, "Alex"));
        assert!(!root.join(KEPT_NAME).exists());

        run(&mut UnprepareUsbStep::new(&root));
        assert!(!root.join(ANSWER_NAME).exists());
        assert!(!root.join(SETUP_DIR).exists());
        assert!(root.join("setup.exe").is_file());
    }

    #[test]
    fn an_existing_answer_file_is_kept_and_put_back() {
        let (_d, root, exe) = stick();
        std::fs::write(root.join(ANSWER_NAME), "<unattend>mine</unattend>").unwrap();
        let mut prep = PrepareUsbStep::new(&root, &exe, "Alex");
        let preview = prep.preview().unwrap();
        assert!(preview.items.iter().any(|i| i.kind == ItemKind::Change));
        ctx_run(&mut prep).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(KEPT_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(UsbState::read(&root).prepared);

        // A file the user added to our folder stays, and so does the folder.
        std::fs::write(root.join(SETUP_DIR).join("notes.txt"), "mine").unwrap();
        run(&mut UnprepareUsbStep::new(&root));
        assert_eq!(
            std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(!root.join(KEPT_NAME).exists());
        assert!(root.join(SETUP_DIR).join("notes.txt").is_file());
    }

    #[test]
    fn a_stick_prepared_under_the_old_name_is_undone() {
        let (_d, root, exe) = stick();
        run(&mut PrepareUsbStep::new(&root, &exe, "Alex"));
        // What NewGame+ (before 0.20.0) left: its marker and kept name.
        let answer = root.join(ANSWER_NAME);
        let text = std::fs::read_to_string(&answer).unwrap();
        std::fs::write(&answer, text.replace(MARKER, LEGACY_MARKER)).unwrap();
        std::fs::write(root.join(LEGACY_KEPT_NAME), "<unattend>mine</unattend>").unwrap();
        let state = UsbState::read(&root);
        assert!(state.prepared && state.kept_answer_file);

        run(&mut UnprepareUsbStep::new(&root));
        assert_eq!(
            std::fs::read_to_string(&answer).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(!root.join(LEGACY_KEPT_NAME).exists());
    }

    #[test]
    fn refuses_when_it_would_have_to_overwrite() {
        let (_d, root, exe) = stick();
        std::fs::write(root.join(ANSWER_NAME), "a").unwrap();
        std::fs::write(root.join(KEPT_NAME), "b").unwrap();
        assert!(PrepareUsbStep::new(&root, &exe, "Alex").preview().is_err());
        assert_eq!(
            std::fs::read_to_string(root.join(ANSWER_NAME)).unwrap(),
            "a"
        );
    }

    #[test]
    fn refuses_a_stick_without_setup() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("ngplus.exe");
        std::fs::write(&exe, "exe").unwrap();
        assert!(
            PrepareUsbStep::new(dir.path(), &exe, "Alex")
                .preview()
                .is_err()
        );
    }
}
