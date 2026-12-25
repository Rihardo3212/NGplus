//! "Reinstall from an ISO": the Prepare USB answer file (see [`crate::usb`])
//! for Windows setup started from a mounted ISO inside Windows, so that
//! install also skips the Microsoft account and privacy screens and opens
//! NGplus at the first sign-in.
//!
//! NGplus writes the answer file to `%WINDIR%\Panther\Unattend\Unattend.xml`
//! (admin rights), copies itself to a drive that survives the reinstall (the
//! backup drive), and starts `setup.exe /Unattend:<that file>`.
//!
//! The answer file has to be on the command line. Microsoft's docs list
//! `%WINDIR%\Panther\Unattend` in the implicit search order "only on
//! downlevel installations", but the setup of Windows 11 24H2 and later
//! (SetupHost 10.0.26100.9445, tested in a Hyper-V VM and on a real PC)
//! never looks there: started with no options it shows its normal pages and
//! the Microsoft account comes back. Started with `/Unattend:<path>` its log
//! says "UnattendFindAnswerFile: ... meets criteria for an explicitly
//! provided unattend file", and the specialize and oobeSystem passes run in
//! the new Windows. ("SetupHost: Automation information not found" is logged
//! either way.)
//!
//! With the answer file setup runs as a clean install rather than an
//! in-place one: language, keyboard, product key, edition, then "Select
//! location to install Windows 11", where the user picks the partition
//! Windows is on now (setup won't let it be deleted while it's in use). No
//! "Change what to keep" page. Setup moves the user folders into
//! `C:\Windows.old\Users`; other folders in the root of `C:` stay where they
//! are. NGplus never picks the disk: the answer file has no
//! `DiskConfiguration` or `InstallTo`.
//!
//! Nothing is deleted: an answer file that is already there and not ours is
//! renamed first, and "remove" only removes NGplus's own files and puts the
//! renamed one back.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::system::{Drive, DriveKind};
use crate::usb::{self, SETUP_DIR};

/// Setup reads this name (or [`OTHER_NAME`]) from [`answer_dir`].
pub const ANSWER_NAME: &str = "Unattend.xml";
/// Also read from [`answer_dir`]; NGplus never writes it.
pub const OTHER_NAME: &str = "Autounattend.xml";
/// An answer file that was already there is renamed to this.
pub const KEPT_NAME: &str = "Unattend (before NGplus).xml";
/// What versions called NewGame+ (before 0.20.0) renamed it to.
const LEGACY_KEPT_NAME: &str = "Unattend (before NewGame+).xml";

/// In NGplus's answer file when NGplus paused BitLocker for it, so removing
/// the file knows to end the pause (and leaves one the user made alone).
const PAUSED_MARK: &str = "BitLocker was paused by NGplus for this reset.";

fn kept_in(dir: &Path) -> PathBuf {
    usb::kept_file(dir, KEPT_NAME, LEGACY_KEPT_NAME)
}

const README: &str = "This folder was added by NGplus (Reinstall from an ISO).\r\n\
\r\n\
Windows setup copies ngplus.exe from here to the desktop of the new account\r\n\
and opens it at the first sign-in. You can delete this folder once NGplus\r\n\
is on the desktop.\r\n";

/// `%WINDIR%\Panther\Unattend`: where setup started from Windows looks for
/// an answer file.
pub fn answer_dir() -> PathBuf {
    let windir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    windir.join("Panther").join("Unattend")
}

/// A drive with Windows setup on it: a mounted ISO, a DVD or a setup USB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupMedia {
    /// "E:"
    pub letter: String,
    pub label: String,
    /// Mounted ISOs and DVDs (rather than a USB stick or a folder on a disk).
    pub disc: bool,
}

impl SetupMedia {
    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}\\", self.letter))
    }
}

/// Setup media among `drives`, mounted ISOs first. Never the Windows drive
/// or network drives. Mounted ISOs are only in
/// [`crate::system::list_drives_and_discs`].
pub fn find_setup_media(drives: &[Drive]) -> Vec<SetupMedia> {
    find_setup_media_with(drives, |d| PathBuf::from(format!("{}\\", d.letter)))
}

fn find_setup_media_with(drives: &[Drive], root_of: impl Fn(&Drive) -> PathBuf) -> Vec<SetupMedia> {
    let mut found: Vec<SetupMedia> = drives
        .iter()
        .filter(|d| !d.is_windows && d.kind != DriveKind::Network)
        .filter(|d| usb::is_windows_setup(&root_of(d)))
        .map(|d| SetupMedia {
            letter: d.letter.clone(),
            label: d.label.clone(),
            disc: d.kind == DriveKind::Other,
        })
        .collect();
    // Stable: keeps drive-letter order within each group.
    found.sort_by_key(|m| !m.disc);
    found
}

/// What NGplus finds in [`answer_dir`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerState {
    /// `Unattend.xml` is NGplus's.
    pub ours: bool,
    /// An `Unattend.xml` from someone else is there.
    pub other: bool,
    /// An earlier answer file NGplus renamed is there.
    pub kept: bool,
    /// An `Autounattend.xml` is there (setup would read it too).
    pub other_auto: bool,
    /// NGplus paused BitLocker when it wrote the file.
    pub paused_bitlocker: bool,
}

impl AnswerState {
    pub fn read(dir: &Path) -> AnswerState {
        let answer = dir.join(ANSWER_NAME);
        let text = std::fs::read_to_string(&answer).ok();
        let ours = text.as_deref().map(usb::is_marked);
        AnswerState {
            paused_bitlocker: ours == Some(true) && text.is_some_and(|t| t.contains(PAUSED_MARK)),
            ours: ours == Some(true),
            other: answer.is_file() && ours != Some(true),
            kept: kept_in(dir).is_file(),
            other_auto: dir.join(OTHER_NAME).is_file(),
        }
    }

    /// Why NGplus can't write its answer file here, if it can't.
    fn blocked(&self, dir: &Path) -> Option<String> {
        if self.other_auto {
            return Some(format!(
                "{} already has {OTHER_NAME}, which Windows setup would read too. Move it away first.",
                dir.display()
            ));
        }
        if self.other && self.kept {
            return Some(format!(
                "{} already has {ANSWER_NAME} and {KEPT_NAME}. Move one of them away first.",
                dir.display()
            ));
        }
        None
    }
}

/// Whether the answer file in `dir` is NGplus's and a reset already used it.
/// Windows setup carries the file over into the new Windows, where it is
/// older than the account that setup made (`account_created`).
pub fn already_used(
    dir: &Path,
    account_created: Option<chrono::DateTime<chrono::FixedOffset>>,
) -> bool {
    let written = std::fs::metadata(dir.join(ANSWER_NAME)).and_then(|m| m.modified());
    match (written, account_created) {
        (Ok(w), Some(c)) => {
            AnswerState::read(dir).ours && chrono::DateTime::<chrono::Local>::from(w) < c
        }
        _ => false,
    }
}

fn io<'a>(action: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |e| Error::io(action, path, e)
}

/// Writes the answer file for `account` into `dir`, renaming one that is
/// already there and not ours. `paused_bitlocker` notes in the file that
/// NGplus pauses BitLocker for it. Returns what it did.
pub fn write_answer(dir: &Path, account: &str, paused_bitlocker: bool) -> Result<String> {
    let account = usb::check_account_name(account).map_err(Error::Message)?;
    let state = AnswerState::read(dir);
    if let Some(why) = state.blocked(dir) {
        return Err(Error::Message(why));
    }
    std::fs::create_dir_all(dir).map_err(io("create", dir))?;
    let answer = dir.join(ANSWER_NAME);
    let mut text = usb::answer_file(&account);
    // Written a second time: the first pause may still be on.
    if paused_bitlocker || state.paused_bitlocker {
        text = text.replacen(usb::MARKER, &format!("{PAUSED_MARK}\n  {}", usb::MARKER), 1);
    }
    usb::place_answer(dir, ANSWER_NAME, state.other, KEPT_NAME, &text)?;
    let mut done = String::new();
    if state.other {
        done.push_str(&format!(
            "renamed the earlier answer file to \"{KEPT_NAME}\"; "
        ));
    }
    done.push_str(&format!(
        "wrote {} (local account \"{account}\")",
        answer.display()
    ));
    Ok(done)
}

/// Removes NGplus's answer file from `dir` and puts back one it renamed.
/// Returns what it did.
pub fn remove_answer(dir: &Path) -> Result<String> {
    let state = AnswerState::read(dir);
    let mut done = Vec::new();
    if state.ours {
        let answer = dir.join(ANSWER_NAME);
        std::fs::remove_file(&answer).map_err(io("remove", &answer))?;
        done.push(format!("removed {}", answer.display()));
    }
    if state.kept && (state.ours || !state.other) {
        let kept = kept_in(dir);
        let answer = dir.join(ANSWER_NAME);
        std::fs::rename(&kept, &answer).map_err(io("rename", &kept))?;
        done.push(format!("put back {}", answer.display()));
    }
    // Only goes if empty; Windows doesn't make this folder itself.
    let _ = std::fs::remove_dir(dir);
    Ok(if done.is_empty() {
        "no answer file from NGplus was there".into()
    } else {
        done.join("; ")
    })
}

/// What the admin helper does for this page: writes the answer file and
/// pauses BitLocker if asked, or (`None`) removes the file and ends a pause
/// NGplus made. Returns what it did.
pub(crate) fn apply_as_admin(account: Option<&str>, pause_bitlocker: bool) -> Result<String> {
    let dir = answer_dir();
    let drive = crate::paths::windows_drive();
    let Some(account) = account else {
        let paused = AnswerState::read(&dir).paused_bitlocker;
        let mut done = remove_answer(&dir)?;
        if paused && crate::system::bitlocker_paused() {
            done.push_str(&match crate::system::pause_bitlocker(false) {
                Ok(()) => format!("; turned BitLocker on {drive} on again"),
                Err(e) => format!("; BitLocker on {drive} is still paused: {e}"),
            });
        }
        return Ok(done);
    };
    let mut done = write_answer(&dir, account, pause_bitlocker)?;
    if pause_bitlocker {
        crate::system::pause_bitlocker(true).map_err(|e| {
            Error::Message(format!(
                "BitLocker on {drive} couldn't be paused, so setup wasn't started: {e}. \
                 The answer file is in place; use Remove the answer file to take it away."
            ))
        })?;
        done.push_str(&format!("; paused BitLocker on {drive}"));
    }
    Ok(done)
}

/// Mounted ISOs with Windows setup on them. Windows refuses to end a
/// BitLocker pause while such a disc is in.
fn mounted_setup_isos() -> Vec<SetupMedia> {
    let mut found = find_setup_media(&crate::system::list_drives_and_discs().unwrap_or_default());
    found.retain(|m| m.disc);
    found
}

/// Ejects a mounted ISO; the file itself stays. Fails for a real DVD.
fn eject(iso: &SetupMedia) -> Result<()> {
    let letter = iso.letter.trim_end_matches(':');
    let out = crate::process::powershell(&format!(
        "$ErrorActionPreference = 'Stop'
         Get-Volume -DriveLetter {} | Get-DiskImage | Dismount-DiskImage | Out-Null",
        crate::process::ps_quote(letter)
    ))?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::msg(
            crate::process::first_line(&out.stderr).unwrap_or("could not eject it"),
        ))
    }
}

/// How the answer file gets written.
#[derive(Debug, Clone)]
enum Writer {
    /// Through the admin helper, into [`answer_dir`] (or directly when this
    /// process already has admin rights).
    Admin,
    /// Straight into this folder (tests).
    Direct(PathBuf),
}

impl Writer {
    fn dir(&self) -> PathBuf {
        match self {
            Writer::Admin => answer_dir(),
            Writer::Direct(d) => d.clone(),
        }
    }

    /// `Some(account)` writes the answer file (and pauses BitLocker if
    /// asked), `None` removes it.
    fn apply(&self, account: Option<&str>, pause_bitlocker: bool) -> Result<String> {
        match self {
            Writer::Direct(dir) => match account {
                Some(a) => write_answer(dir, a, pause_bitlocker),
                None => remove_answer(dir),
            },
            Writer::Admin if crate::elevate::is_elevated() => {
                apply_as_admin(account, pause_bitlocker)
            }
            Writer::Admin => {
                let journal = crate::tweaks::Journal::default_path()?;
                let action = crate::elevate::Action::SetupAnswerFile {
                    account: account.map(str::to_string),
                    pause_bitlocker,
                };
                let result = crate::elevate::run_elevated(vec![action], &journal)?;
                let r = result
                    .results
                    .into_iter()
                    .next()
                    .ok_or_else(|| Error::msg("the admin step returned nothing"))?;
                if r.ok {
                    Ok(r.message)
                } else {
                    Err(Error::Message(r.message))
                }
            }
        }
    }
}

/// NGplus's files in `<root>\NewGamePlus-setup`.
fn copied_files(root: &Path) -> Vec<PathBuf> {
    let dir = root.join(SETUP_DIR);
    ["ngplus.exe", "README.txt"]
        .iter()
        .map(|f| dir.join(f))
        .filter(|p| p.is_file())
        .collect()
}

/// The options setup.exe is started with: just the answer file.
pub fn setup_args(answer: &Path) -> String {
    let path = answer.to_string_lossy();
    if path.contains(char::is_whitespace) {
        format!("\"/Unattend:{path}\"")
    } else {
        format!("/Unattend:{path}")
    }
}

/// Starts `setup.exe /Unattend:<answer>`; setup asks for admin rights itself.
pub fn start_setup(setup: &Path, answer: &Path) -> Result<()> {
    let script = format!(
        "Start-Process -FilePath {} -ArgumentList {}",
        crate::process::ps_quote(&setup.to_string_lossy()),
        crate::process::ps_quote(&setup_args(answer))
    );
    let out = crate::process::powershell(&script)?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::Command {
            program: "setup.exe".into(),
            message: crate::process::first_line(&out.stderr)
                .unwrap_or("could not start setup")
                .into(),
        })
    }
}

/// Writes the answer file, puts NGplus where setup copies it from, and
/// starts Windows setup from the mounted ISO.
pub struct IsoSetupStep {
    media: PathBuf,
    exe: PathBuf,
    copy_to: Option<PathBuf>,
    account: String,
    pause_bitlocker: bool,
    writer: Writer,
    /// Starts setup.exe (first) with the answer file (second).
    launch: fn(&Path, &Path) -> Result<()>,
}

impl IsoSetupStep {
    /// `media` is the mounted ISO ("E:\"), `exe` the ngplus.exe to copy,
    /// `copy_to` the root of a drive that survives the reinstall (the backup
    /// drive; `None` when there is none), `account` the name of the local
    /// account setup makes.
    pub fn new(
        media: impl Into<PathBuf>,
        exe: impl Into<PathBuf>,
        copy_to: Option<PathBuf>,
        account: &str,
    ) -> Self {
        IsoSetupStep {
            media: media.into(),
            exe: exe.into(),
            copy_to,
            account: account.trim().to_string(),
            pause_bitlocker: false,
            writer: Writer::Admin,
            launch: start_setup,
        }
    }

    /// Also pause BitLocker on the Windows drive when it is on there (the
    /// user's choice; off by default).
    pub fn pause_bitlocker(mut self, pause: bool) -> Self {
        self.pause_bitlocker = pause;
        self
    }

    /// Writes into `dir` instead of [`answer_dir`] and starts `launch`
    /// instead of setup (tests).
    pub fn for_test(
        mut self,
        dir: impl Into<PathBuf>,
        launch: fn(&Path, &Path) -> Result<()>,
    ) -> Self {
        self.writer = Writer::Direct(dir.into());
        self.launch = launch;
        self
    }

    fn setup_exe(&self) -> PathBuf {
        self.media.join("setup.exe")
    }

    fn answer(&self) -> PathBuf {
        self.writer.dir().join(ANSWER_NAME)
    }

    /// The partition to pick in setup, when it can be found (not in tests).
    fn windows_partition(&self) -> Option<crate::reset_guide::WindowsPartition> {
        match self.writer {
            Writer::Admin => crate::reset_guide::windows_partition()
                .inspect_err(|e| tracing::warn!(%e, "Windows partition"))
                .ok(),
            Writer::Direct(_) => None,
        }
    }

    /// The new Windows can't open a BitLocker drive until the user unlocks
    /// it, so setup won't find NGplus there (not looked up in tests).
    fn copy_is_locked(&self) -> bool {
        match (&self.writer, &self.copy_to) {
            (Writer::Admin, Some(root)) => crate::system::bitlocker_on(root) == Some(true),
            _ => false,
        }
    }

    /// Setup refuses the partition Windows is on while BitLocker is active
    /// there (not looked up in tests).
    fn bitlocker_in_the_way(&self) -> bool {
        matches!(self.writer, Writer::Admin) && crate::system::bitlocker_blocks_setup()
    }

    fn check(&self) -> Result<AnswerState> {
        usb::check_account_name(&self.account).map_err(Error::Message)?;
        if !usb::is_windows_setup(&self.media) {
            return Err(Error::Message(format!(
                "{} is not Windows setup (no setup.exe and sources\\install.wim). \
                 Mount a Windows 11 ISO first.",
                self.media.display()
            )));
        }
        if let Some(why) = usb::wrong_processor(&self.media) {
            return Err(Error::Message(why));
        }
        if !self.exe.is_file() {
            return Err(Error::Message(format!(
                "{} was not found",
                self.exe.display()
            )));
        }
        if let Some(root) = &self.copy_to
            && !root.is_dir()
        {
            return Err(Error::Message(format!(
                "{} isn't there. Plug the backup drive in again.",
                root.display()
            )));
        }
        let dir = self.writer.dir();
        let state = AnswerState::read(&dir);
        if let Some(why) = state.blocked(&dir) {
            return Err(Error::Message(why));
        }
        Ok(state)
    }
}

/// What happens to (or is needed for) an active BitLocker on the Windows
/// drive. NGplus only pauses it when asked: that lowers the PC's protection.
fn bitlocker_item(drive: &str, pause: bool) -> PreviewItem {
    if pause {
        return PreviewItem::new(
            ItemKind::Change,
            format!("BitLocker on {drive} is paused"),
            "setup can't install there while it is on. Nothing is decrypted, but the drive \
             isn't protected until the next restart or until you use Remove the answer file. \
             Check in the new Windows that it is on again",
        )
        .admin(true);
    }
    PreviewItem::new(
        ItemKind::Warning,
        format!("Pause BitLocker on {drive} first"),
        format!(
            "it is encrypted, and setup can't install there while BitLocker is on. NGplus \
             can do it: go back and tick Pause BitLocker (--pause-bitlocker). Or right-click Start, open Terminal (Admin) and run \
             \"manage-bde -protectors -disable {drive}\". Nothing is decrypted, and it turns \
             on again at the next restart if you don't reinstall"
        ),
    )
}

impl Step for IsoSetupStep {
    fn title(&self) -> String {
        "Reinstall from an ISO".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let state = self.check()?;
        let answer = self.answer();
        let mut items = Vec::new();
        if state.other {
            items.push(
                PreviewItem::new(
                    ItemKind::Change,
                    format!("{} that is already there", answer.display()),
                    format!("renamed to \"{KEPT_NAME}\"; Remove the answer file puts it back"),
                )
                .admin(true),
            );
        }
        items.push(
            PreviewItem::new(
                ItemKind::Add,
                answer.display().to_string(),
                if state.ours {
                    "updated; the new Windows skips the Microsoft account, license and privacy screens"
                } else {
                    "the new Windows skips the Microsoft account, license and privacy screens"
                },
            )
            .admin(true),
        );
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!("Local account \"{}\"", self.account),
            "made by setup with no password and signed in to once by itself; add a \
             password afterwards in Settings → Accounts → Sign-in options",
        ));
        let locked = self.copy_is_locked();
        match &self.copy_to {
            Some(root) if locked => items.push(PreviewItem::new(
                ItemKind::Warning,
                "NGplus won't be put on the desktop",
                format!(
                    "{} is encrypted with BitLocker and stays locked during setup. Unlock it \
                     with its recovery key or password in the new Windows, then open NGplus \
                     from your backup",
                    root.display()
                ),
            )),
            Some(root) => items.push(PreviewItem::new(
                ItemKind::Add,
                root.join(SETUP_DIR).join("ngplus.exe").display().to_string(),
                "copied to the new desktop during setup; opens Restore at the first sign-in",
            )),
            None => items.push(PreviewItem::new(
                ItemKind::Warning,
                "NGplus won't be put on the desktop",
                "there is no other drive to keep a copy on; open it from your backup after the reset",
            )),
        }
        items.push(PreviewItem::new(
            ItemKind::Add,
            format!(
                "Start {} {}",
                self.setup_exe().display(),
                setup_args(&answer)
            ),
            "setup only reads the answer file when it is started this way; \
             it then installs Windows fresh instead of upgrading. Setup asks for \
             admin permission itself",
        ));
        let drive = crate::paths::windows_drive();
        if self.bitlocker_in_the_way() {
            items.push(bitlocker_item(&drive, self.pause_bitlocker));
        }
        let edition = crate::system::windows_version().name;
        items.push(PreviewItem::new(
            ItemKind::Manual,
            "In setup: language and keyboard, then \"I don't have a product key\"",
            if edition.is_empty() {
                "if it asks for the edition, pick the one this PC has now: \
                 Windows normally activates again by itself"
                    .to_string()
            } else {
                format!(
                    "if it asks for the edition, pick {edition} (what this PC has now): \
                     Windows normally activates again by itself"
                )
            },
        ));
        let partition = self.windows_partition();
        items.push(PreviewItem::new(
            ItemKind::Manual,
            match &partition {
                Some(p) => format!(
                    "Where to install: pick {}, where Windows is now ({drive})",
                    p.describe()
                ),
                None => format!("Where to install: pick the partition Windows is on now ({drive})"),
            },
            format!(
                "don't delete or format anything. Your user folders are moved to \
                 {drive}\\Windows.old\\Users, not deleted; other folders in {drive}\\ stay where \
                 they are. Restore can remove Windows.old once everything is back"
            ),
        ));
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Still up to you in setup",
            "language, keyboard, edition and where to install, then region and keyboard",
        ));
        if let Some(root) = &self.copy_to
            && !locked
        {
            items.push(PreviewItem::new(
                ItemKind::Warning,
                format!("Keep {} plugged in", root.display()),
                "until the desktop shows, so NGplus can be copied over",
            ));
        }
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Changed your mind?",
            "close setup, then use Remove the answer file",
        ));
        Ok(Preview {
            summary: format!(
                "Reinstall Windows from {} without the Microsoft account",
                self.media.display()
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let state = self.check()?;
        let pause = self.pause_bitlocker && self.bitlocker_in_the_way();
        if let Some(root) = &self.copy_to {
            ctx.progress(0.1, "Copying NGplus…");
            let target = usb::copy_exe(&self.exe, &root.join(SETUP_DIR), README)?;
            ctx.log(format!("copied NGplus to {}", target.display()));
        }
        ctx.progress(0.5, "Writing the answer file…");
        let done = self.writer.apply(Some(&self.account), pause)?;
        ctx.log(&done);
        ctx.progress(0.9, "Starting Windows setup…");
        let answer = self.answer();
        (self.launch)(&self.setup_exe(), &answer).map_err(|e| {
            Error::Message(format!(
                "{e}. The answer file is in place: start {} {} yourself, \
                 or use Remove the answer file.",
                self.setup_exe().display(),
                setup_args(&answer)
            ))
        })?;
        ctx.log(format!(
            "started {} {}",
            self.setup_exe().display(),
            setup_args(&answer)
        ));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(
            "Windows setup started. Where to install, pick the partition Windows is on now",
        );
        if state.other {
            report.warnings.push(format!(
                "The earlier answer file is kept as \"{KEPT_NAME}\"."
            ));
        }
        Ok(report)
    }
}

/// Takes the answer file away again (before setup has restarted the PC) and
/// removes NGplus's copy from the backup drive.
pub struct RemoveIsoSetupStep {
    copy_to: Option<PathBuf>,
    writer: Writer,
}

impl RemoveIsoSetupStep {
    pub fn new(copy_to: Option<PathBuf>) -> Self {
        RemoveIsoSetupStep {
            copy_to,
            writer: Writer::Admin,
        }
    }

    /// Works in `dir` instead of [`answer_dir`] (tests).
    pub fn for_test(mut self, dir: impl Into<PathBuf>) -> Self {
        self.writer = Writer::Direct(dir.into());
        self
    }
}

impl RemoveIsoSetupStep {
    /// Not looked up in tests.
    fn bitlocker_paused(&self) -> bool {
        matches!(self.writer, Writer::Admin) && crate::system::bitlocker_paused()
    }
}

impl Step for RemoveIsoSetupStep {
    fn title(&self) -> String {
        "Remove the answer file".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let dir = self.writer.dir();
        let state = AnswerState::read(&dir);
        let mut items = Vec::new();
        if state.ours {
            items.push(
                PreviewItem::new(
                    ItemKind::Remove,
                    dir.join(ANSWER_NAME).display().to_string(),
                    "added by NGplus",
                )
                .admin(true),
            );
        }
        if state.kept && (state.ours || !state.other) {
            items.push(
                PreviewItem::new(
                    ItemKind::Change,
                    kept_in(&dir).display().to_string(),
                    format!("renamed back to {ANSWER_NAME}"),
                )
                .admin(true),
            );
        }
        if state.paused_bitlocker && self.bitlocker_paused() {
            for iso in mounted_setup_isos() {
                items.push(PreviewItem::new(
                    ItemKind::Change,
                    format!("Windows ISO in {}", iso.letter),
                    "ejected (the file stays): BitLocker can't be turned on while it is mounted",
                ));
            }
            items.push(
                PreviewItem::new(
                    ItemKind::Change,
                    format!("BitLocker on {}", crate::paths::windows_drive()),
                    "paused by NGplus; turned on again",
                )
                .admin(true),
            );
        }
        if let Some(root) = &self.copy_to {
            for f in copied_files(root) {
                items.push(PreviewItem::new(
                    ItemKind::Remove,
                    f.display().to_string(),
                    "added by NGplus",
                ));
            }
        }
        let summary = if items.is_empty() {
            "Nothing from NGplus to remove".to_string()
        } else {
            "Let Windows setup run the normal way again".to_string()
        };
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let state = AnswerState::read(&self.writer.dir());
        let mut summary = Vec::new();
        let mut still_paused = false;
        if state.ours || (state.kept && !state.other) {
            if state.paused_bitlocker && self.bitlocker_paused() {
                for iso in mounted_setup_isos() {
                    match eject(&iso) {
                        Ok(()) => ctx.log(format!("ejected the ISO in {}", iso.letter)),
                        Err(e) => ctx.log(format!("couldn't eject {}: {e}", iso.letter)),
                    }
                }
            }
            let done = self.writer.apply(None, false)?;
            ctx.log(&done);
            summary.push("Removed the answer file");
            still_paused = state.paused_bitlocker && self.bitlocker_paused();
        }
        if let Some(root) = &self.copy_to {
            let files = copied_files(root);
            for f in &files {
                std::fs::remove_file(f).map_err(io("remove", f))?;
                ctx.log(format!("removed {}", f.display()));
            }
            // Only goes if empty, so the user's own files in it stay.
            let _ = std::fs::remove_dir(root.join(SETUP_DIR));
            if !files.is_empty() {
                summary.push("removed NGplus's copy from the backup drive");
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(if summary.is_empty() {
            "Nothing from NGplus was there".to_string()
        } else {
            summary.join(" and ")
        });
        if still_paused {
            report.warnings.push(format!(
                "BitLocker on {} is still paused; it turns on again when you restart the PC.",
                crate::paths::windows_drive()
            ));
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_file_remembers_that_ngplus_paused_bitlocker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write_answer(dir, "Alex", false).unwrap();
        assert!(!AnswerState::read(dir).paused_bitlocker);
        write_answer(dir, "Alex", true).unwrap();
        // Still known after writing it again while BitLocker is paused.
        write_answer(dir, "Tom & Jerry", false).unwrap();
        let state = AnswerState::read(dir);
        assert!(state.ours && state.paused_bitlocker);
        let text = std::fs::read_to_string(dir.join(ANSWER_NAME)).unwrap();
        assert_eq!(text.matches(PAUSED_MARK).count(), 1);
        roxmltree::Document::parse(&text).expect("well-formed XML");
        remove_answer(dir).unwrap();
        assert!(!AnswerState::read(dir).paused_bitlocker);
    }

    #[test]
    fn bitlocker_is_only_paused_when_asked() {
        let warn = bitlocker_item("C:", false);
        assert!(warn.kind == ItemKind::Warning && !warn.needs_admin);
        assert!(warn.detail.contains("manage-bde -protectors -disable C:"));
        let pause = bitlocker_item("C:", true);
        assert!(pause.kind == ItemKind::Change && pause.needs_admin);
    }
    use crate::job::StepContext;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture {
        _dir: tempfile::TempDir,
        media: PathBuf,
        exe: PathBuf,
        backup: PathBuf,
        answers: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("iso");
        std::fs::create_dir_all(media.join("sources")).unwrap();
        std::fs::write(media.join("setup.exe"), "setup").unwrap();
        std::fs::write(media.join("sources").join("install.wim"), "image").unwrap();
        let exe = dir.path().join("ngplus.exe");
        std::fs::write(&exe, "exe").unwrap();
        let backup = dir.path().join("backup-drive");
        std::fs::create_dir_all(&backup).unwrap();
        let answers = dir.path().join("Windows").join("Panther").join("Unattend");
        Fixture {
            media,
            exe,
            backup,
            answers,
            _dir: dir,
        }
    }

    fn ctx_run(step: &mut dyn Step) -> Result<StepReport> {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.run(&StepContext::new(0, &tx, &cancel, &log))
    }

    fn no_launch(_: &Path, _: &Path) -> Result<()> {
        Ok(())
    }

    fn drive(letter: &str, kind: DriveKind, is_windows: bool) -> Drive {
        Drive {
            letter: letter.into(),
            label: String::new(),
            kind,
            size: 1,
            free: 1,
            file_system: "NTFS".into(),
            is_windows,
        }
    }

    #[test]
    fn answer_dir_is_in_panther() {
        let dir = answer_dir();
        assert!(dir.ends_with(r"Panther\Unattend"), "{}", dir.display());
    }

    #[test]
    fn finds_mounted_isos_first_and_never_the_windows_drive() {
        let f = fixture();
        let not_setup = f.backup.clone();
        let drives = vec![
            drive("C:", DriveKind::Local, true),
            drive("D:", DriveKind::Local, false),
            drive("E:", DriveKind::Removable, false),
            drive("F:", DriveKind::Other, false),
            drive("G:", DriveKind::Network, false),
            drive("H:", DriveKind::Other, false),
        ];
        let media = f.media.clone();
        let found = find_setup_media_with(&drives, |d| match d.letter.as_str() {
            "D:" | "H:" => not_setup.clone(),
            // Setup everywhere else, even C: and the network drive.
            _ => media.clone(),
        });
        let letters: Vec<&str> = found.iter().map(|m| m.letter.as_str()).collect();
        assert_eq!(letters, ["F:", "E:"]);
        assert!(found[0].disc);
        assert!(!found[1].disc);
        assert_eq!(found[0].root(), PathBuf::from(r"F:\"));
    }

    #[test]
    fn writes_the_prepare_usb_answer_file() {
        let f = fixture();
        static LAUNCHED: AtomicUsize = AtomicUsize::new(0);
        fn launch(setup: &Path, answer: &Path) -> Result<()> {
            assert!(setup.ends_with("setup.exe"));
            // Setup only reads the answer file it is given.
            assert!(answer.ends_with(ANSWER_NAME));
            assert!(answer.is_file());
            LAUNCHED.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        let mut step = IsoSetupStep::new(&f.media, &f.exe, Some(f.backup.clone()), " Alex ")
            .for_test(&f.answers, launch);
        let preview = step.preview().unwrap();
        // The preview changes nothing.
        assert!(!f.answers.exists());
        assert!(!f.backup.join(SETUP_DIR).exists());
        assert_eq!(LAUNCHED.load(Ordering::SeqCst), 0);
        // It says the user picks where to install, what happens to their
        // files, that setup gets the answer file, and that the answer file
        // needs admin rights.
        assert!(preview.items.iter().any(|i| i.kind == ItemKind::Manual
            && i.label.contains("Where to install")
            && i.detail.contains(r"Windows.old\Users")));
        assert!(preview.items.iter().any(|i| i.label.contains("/Unattend:")));
        assert!(
            !preview
                .items
                .iter()
                .any(|i| i.label.contains("what to keep"))
        );
        assert!(preview.items.iter().any(|i| i.needs_admin));

        ctx_run(&mut step).unwrap();
        assert_eq!(LAUNCHED.load(Ordering::SeqCst), 1);
        let written = std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap();
        assert_eq!(written, usb::answer_file("Alex"));
        assert!(AnswerState::read(&f.answers).ours);
        // Where the answer file's specialize command looks for NGplus.
        assert_eq!(
            std::fs::read_to_string(f.backup.join(SETUP_DIR).join("ngplus.exe")).unwrap(),
            "exe"
        );
        assert!(written.contains(&format!(r"%d:\{SETUP_DIR}\ngplus.exe")));

        // Undo leaves both places as they were.
        run_remove(&f);
        assert!(!f.answers.exists());
        assert!(!f.backup.join(SETUP_DIR).exists());
        assert!(f.backup.is_dir());
    }

    fn run_remove(f: &Fixture) {
        let mut undo = RemoveIsoSetupStep::new(Some(f.backup.clone())).for_test(&f.answers);
        undo.preview().unwrap();
        ctx_run(&mut undo).unwrap();
    }

    #[test]
    fn the_generated_file_skips_the_account_screens_and_never_picks_a_disk() {
        let f = fixture();
        write_answer(&f.answers, "Gamer & Co", false).unwrap();
        let text = std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap();
        let doc = roxmltree::Document::parse(&text).expect("well-formed XML");
        let passes: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("settings"))
            .filter_map(|n| n.attribute("pass"))
            .collect();
        assert!(passes.contains(&"specialize"));
        assert!(passes.contains(&"oobeSystem"));
        let names: Vec<&str> = doc
            .descendants()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        for needed in [
            "HideOnlineAccountScreens",
            "HideLocalAccountScreen",
            "LocalAccount",
            "FirstLogonCommands",
        ] {
            assert!(names.contains(&needed), "{needed}");
        }
        // Setup decides nothing about disks, editions or what to keep.
        for never in [
            "DiskConfiguration",
            "InstallTo",
            "ProductKey",
            "UpgradeData",
            "ImageInstall",
        ] {
            assert!(!names.contains(&never), "{never}");
        }
        assert!(text.contains("<Name>Gamer &amp; Co</Name>"));
        assert!(text.contains(r"/v AutoAdminLogon /t REG_SZ /d 0 /f"));
        assert!(text.contains(r#""%USERPROFILE%\Desktop\NGplus.exe""#));
        // The empty folder goes even when there was no copy to move: in
        // "if exist ... & rmdir" the rmdir would be part of the if.
        assert!(text.contains(
            r#"<CommandLine>cmd.exe /c rmdir "%ProgramData%\NewGamePlus-setup"</CommandLine>"#
        ));
        assert!(!text.contains("&amp; rmdir"));
    }

    #[test]
    fn setup_gets_the_answer_file_on_its_command_line() {
        assert_eq!(
            setup_args(Path::new(r"C:\Windows\Panther\Unattend\Unattend.xml")),
            r"/Unattend:C:\Windows\Panther\Unattend\Unattend.xml"
        );
        assert_eq!(
            setup_args(Path::new(r"D:\My Windows\Panther\Unattend\Unattend.xml")),
            r#""/Unattend:D:\My Windows\Panther\Unattend\Unattend.xml""#
        );
    }

    #[test]
    fn an_existing_answer_file_is_kept_and_put_back() {
        let f = fixture();
        std::fs::create_dir_all(&f.answers).unwrap();
        std::fs::write(f.answers.join(ANSWER_NAME), "<unattend>mine</unattend>").unwrap();
        let mut step =
            IsoSetupStep::new(&f.media, &f.exe, None, "Alex").for_test(&f.answers, no_launch);
        let preview = step.preview().unwrap();
        assert!(preview.items.iter().any(|i| i.kind == ItemKind::Change));
        // No backup drive to copy to: it says so instead.
        assert!(
            preview
                .items
                .iter()
                .any(|i| i.kind == ItemKind::Warning && i.label.contains("desktop"))
        );
        let report = ctx_run(&mut step).unwrap();
        assert!(!report.warnings.is_empty());
        assert_eq!(
            std::fs::read_to_string(f.answers.join(KEPT_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        // Again: just updates ours, the kept one stays.
        ctx_run(
            &mut IsoSetupStep::new(&f.media, &f.exe, None, "Alex").for_test(&f.answers, no_launch),
        )
        .unwrap();
        assert!(f.answers.join(KEPT_NAME).is_file());

        // A file the user added to the copy folder stays, and so does the folder.
        std::fs::create_dir_all(f.backup.join(SETUP_DIR)).unwrap();
        std::fs::write(f.backup.join(SETUP_DIR).join("ngplus.exe"), "exe").unwrap();
        std::fs::write(f.backup.join(SETUP_DIR).join("notes.txt"), "mine").unwrap();
        run_remove(&f);
        assert_eq!(
            std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap(),
            "<unattend>mine</unattend>"
        );
        assert!(!f.answers.join(KEPT_NAME).exists());
        assert!(f.backup.join(SETUP_DIR).join("notes.txt").is_file());
        assert!(!f.backup.join(SETUP_DIR).join("ngplus.exe").exists());
    }

    #[test]
    fn a_file_older_than_the_account_was_already_used() {
        let f = fixture();
        let now = chrono::Local::now().fixed_offset();
        let hour = chrono::Duration::hours(1);
        assert!(!already_used(&f.answers, Some(now)), "no file");
        write_answer(&f.answers, "Alex", false).unwrap();
        assert!(!already_used(&f.answers, Some(now - hour)), "before setup");
        assert!(already_used(&f.answers, Some(now + hour)), "after setup");
        assert!(!already_used(&f.answers, None));
        // Someone else's file is never called ours.
        std::fs::write(f.answers.join(ANSWER_NAME), "<unattend/>").unwrap();
        assert!(!already_used(&f.answers, Some(now + hour)));
    }

    #[test]
    fn an_answer_file_from_the_old_name_is_removed() {
        let f = fixture();
        std::fs::create_dir_all(&f.answers).unwrap();
        std::fs::write(
            f.answers.join(ANSWER_NAME),
            "<!-- Made by NewGame+ --><unattend/>",
        )
        .unwrap();
        std::fs::write(f.answers.join(LEGACY_KEPT_NAME), "mine").unwrap();
        let state = AnswerState::read(&f.answers);
        assert!(state.ours && state.kept);
        remove_answer(&f.answers).unwrap();
        assert_eq!(
            std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap(),
            "mine"
        );
        assert!(!f.answers.join(LEGACY_KEPT_NAME).exists());
    }

    #[test]
    fn refuses_when_it_would_have_to_overwrite_or_could_be_overruled() {
        let f = fixture();
        std::fs::create_dir_all(&f.answers).unwrap();
        std::fs::write(f.answers.join(ANSWER_NAME), "a").unwrap();
        std::fs::write(f.answers.join(KEPT_NAME), "b").unwrap();
        let step =
            || IsoSetupStep::new(&f.media, &f.exe, None, "Alex").for_test(&f.answers, no_launch);
        assert!(step().preview().is_err());
        assert!(write_answer(&f.answers, "Alex", false).is_err());
        assert_eq!(
            std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap(),
            "a"
        );

        std::fs::remove_file(f.answers.join(KEPT_NAME)).unwrap();
        std::fs::write(f.answers.join(OTHER_NAME), "c").unwrap();
        assert!(step().preview().is_err());
        assert_eq!(
            std::fs::read_to_string(f.answers.join(ANSWER_NAME)).unwrap(),
            "a"
        );

        // Remove leaves files that aren't ours alone.
        assert!(
            remove_answer(&f.answers)
                .unwrap()
                .contains("no answer file")
        );
        assert!(f.answers.join(ANSWER_NAME).is_file());
        assert!(f.answers.join(OTHER_NAME).is_file());
    }

    #[test]
    fn refuses_bad_input_before_anything_is_written() {
        let f = fixture();
        // Not setup media.
        assert!(
            IsoSetupStep::new(&f.backup, &f.exe, None, "Alex")
                .for_test(&f.answers, no_launch)
                .preview()
                .is_err()
        );
        // A name Windows would refuse.
        assert!(
            IsoSetupStep::new(&f.media, &f.exe, None, "Guest")
                .for_test(&f.answers, no_launch)
                .preview()
                .is_err()
        );
        assert!(write_answer(&f.answers, "a/b", false).is_err());
        // A backup drive that is gone.
        assert!(
            IsoSetupStep::new(&f.media, &f.exe, Some(f.backup.join("gone")), "Alex")
                .for_test(&f.answers, no_launch)
                .preview()
                .is_err()
        );
        assert!(!f.answers.exists());
    }

    #[test]
    fn a_failed_launch_says_the_answer_file_is_there() {
        let f = fixture();
        fn fail(_: &Path, _: &Path) -> Result<()> {
            Err(Error::msg("could not start setup"))
        }
        let mut step = IsoSetupStep::new(&f.media, &f.exe, None, "Alex").for_test(&f.answers, fail);
        step.preview().unwrap();
        let err = ctx_run(&mut step).unwrap_err().to_string();
        assert!(err.contains("Remove the answer file"), "{err}");
        assert!(err.contains("/Unattend:"), "{err}");
        assert!(AnswerState::read(&f.answers).ours);
    }
}
