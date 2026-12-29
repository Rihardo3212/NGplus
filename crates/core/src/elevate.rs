//! Running admin-only actions. NGplus runs as the normal user; the first
//! time a job needs admin rights it starts itself once more, elevated
//! (`ngplus.exe elevated-session <pipe> <pid>`), and Windows shows its usual
//! UAC prompt. That helper stays for the rest of the job and does the admin
//! parts of every step, so one job asks once. That includes app installs:
//! winget runs in the helper, so installers get admin rights from it instead
//! of each showing their own prompt. It talks to the app over a private
//! named pipe (see [`crate::elevate_pipe`]) and exits when the job ends.
//!
//! The protocol is one JSON request per line, answered by one JSON line.
//! While a request runs, the app may send [`CANCEL`] to stop it.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::host::Host;
use crate::tweaks::{self, Journal};

/// Something to do with admin rights.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    ApplyTweak {
        id: String,
    },
    UndoTweak {
        id: String,
    },
    /// Turns System Restore on for the Windows drive if needed, then makes a
    /// restore point.
    CreateRestorePoint {
        description: String,
    },
    /// Writes (`Some(account)`) or removes (`None`) the Windows setup answer
    /// file in `%WINDIR%\Panther\Unattend` (see [`crate::iso_setup`]). Only
    /// ever that folder, and the account name is checked again here.
    /// `pause_bitlocker` also pauses BitLocker on the Windows drive;
    /// removing the file ends a pause NGplus made.
    SetupAnswerFile {
        account: Option<String>,
        #[serde(default)]
        pause_bitlocker: bool,
    },
    /// Removes `C:\Windows.old` with Disk Cleanup (see
    /// [`crate::old_windows`]). Takes no path: it's always that folder.
    RemoveOldWindows,
    /// Removes the provisioned copy of an app (see [`crate::debloat`]).
    RemoveProvisionedApp {
        id: String,
    },
    /// A PC Health fix (see [`crate::health`]). The message is the undo
    /// record, as JSON.
    HealthFix {
        fix: crate::health::Fix,
    },
    HealthUndo {
        undo: crate::health::Undo,
    },
    /// `winget install` (see [`crate::apps::install_package`]). The answer's
    /// message is the [`crate::apps::InstallOutcome`], as JSON.
    InstallApp {
        id: String,
        #[serde(default)]
        source: String,
    },
    /// Runs Talon unattended (see [`crate::talon::run`]). The helper checks
    /// the file again and builds Talon's command line itself from the
    /// options; nothing free-form is passed.
    RunTalon {
        exe: PathBuf,
        options: crate::talon::TalonOptions,
    },
    /// Saves the Wi-Fi networks with their passwords into the `wifi` folder
    /// of a backup (see [`crate::wifi`]); no other folder is accepted.
    ExportWifi {
        dir: PathBuf,
    },
    /// Adds the networks saved in that folder. The answer's message is the
    /// [`crate::wifi::Imported`], as JSON.
    ImportWifi {
        dir: PathBuf,
    },
}

/// The line that stops the request the helper is working on.
pub const CANCEL: &str = "cancel";

impl Action {
    pub fn describe(&self) -> String {
        match self {
            Action::ApplyTweak { id } => format!("apply {id}"),
            Action::UndoTweak { id } => format!("undo {id}"),
            Action::CreateRestorePoint { .. } => "create a restore point".into(),
            Action::SetupAnswerFile {
                account: Some(_),
                pause_bitlocker,
            } => if *pause_bitlocker {
                "write the Windows setup answer file and pause BitLocker"
            } else {
                "write the Windows setup answer file"
            }
            .into(),
            Action::SetupAnswerFile { account: None, .. } => {
                "remove the Windows setup answer file".into()
            }
            Action::RemoveOldWindows => "remove the old Windows".into(),
            Action::RemoveProvisionedApp { id } => format!("remove {id} for new users"),
            Action::HealthFix { fix } => fix.describe(),
            Action::HealthUndo { .. } => "undo a PC Health change".into(),
            Action::InstallApp { id, .. } => format!("install {id}"),
            Action::RunTalon { .. } => "run Talon".into(),
            Action::ExportWifi { .. } => "save the Wi-Fi networks".into(),
            Action::ImportWifi { .. } => "add the Wi-Fi networks".into(),
        }
    }
}

/// One request to the elevated helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedJob {
    /// Undo journal of the user who started the job.
    pub journal: PathBuf,
    pub actions: Vec<Action>,
    /// SID of the user who started the job. If Windows elevates a different
    /// account (a standard user typing an admin's password), HKCU in the
    /// elevated process is that admin's, so settings for the user's own
    /// account are refused instead of landing in the wrong account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_sid: Option<String>,
}

const OTHER_ACCOUNT: &str = "Windows gave admin rights to a different account, so this setting \
     for your account wasn't changed. Run NGplus from an account that is an administrator.";

const OTHER_ACCOUNT_TALON: &str = "Windows gave admin rights to a different account, so Talon \
     wasn't run: it would change that account's settings instead of yours. Run NGplus from an \
     account that is an administrator.";

/// The SID of the account this process runs as.
pub fn current_user_sid() -> Option<String> {
    let mut cmd = crate::process::command("whoami");
    cmd.args(["/user", "/fo", "csv", "/nh"]);
    let out = crate::process::run(cmd).ok()?;
    parse_whoami_sid(&out.stdout)
}

fn parse_whoami_sid(csv: &str) -> Option<String> {
    // "desktop\\name","S-1-5-21-..."
    let sid = csv.trim().rsplit(',').next()?.trim().trim_matches('"');
    sid.starts_with("S-1-").then(|| sid.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionResult {
    pub action: String,
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedResult {
    pub results: Vec<ActionResult>,
}

/// Whether this process has admin rights (high integrity level).
pub fn is_elevated() -> bool {
    let mut cmd = crate::process::command("whoami");
    cmd.arg("/groups");
    crate::process::run(cmd)
        .map(|o| o.stdout.contains("S-1-16-12288") || o.stdout.contains("S-1-16-16384"))
        .unwrap_or(false)
}

/// Does the actions. Used by the elevated process, and by tests with a fake
/// registry.
pub fn perform(host: &mut Host, job: &ElevatedJob) -> Result<ElevatedResult> {
    let other_account = match &job.user_sid {
        Some(sid) => current_user_sid().is_some_and(|me| !me.eq_ignore_ascii_case(sid)),
        None => false,
    };
    perform_as(host, job, other_account, &AtomicBool::new(false))
}

/// [`perform`], told whether the elevated account differs from the user's.
/// `cancel` stops an app install.
fn perform_as(
    host: &mut Host,
    job: &ElevatedJob,
    other_account: bool,
    cancel: &AtomicBool,
) -> Result<ElevatedResult> {
    let mut journal = Journal::load(&job.journal)?;
    let mut out = ElevatedResult::default();
    for action in &job.actions {
        let result: Result<String> = match action {
            Action::ApplyTweak { id } => match tweaks::find(id) {
                Some(t) if other_account && t.touches_current_user() => {
                    Err(Error::msg(OTHER_ACCOUNT))
                }
                Some(t) => tweaks::apply(host, &mut journal, t).map(|_| String::new()),
                None => Err(Error::msg(format!("unknown setting {id}"))),
            },
            Action::UndoTweak { id }
                if other_account
                    && journal
                        .applied
                        .iter()
                        .any(|a| &a.id == id && a.touches_current_user()) =>
            {
                Err(Error::msg(OTHER_ACCOUNT))
            }
            Action::UndoTweak { id } => tweaks::undo(host, &mut journal, id).and_then(|found| {
                if found.is_some() {
                    Ok(String::new())
                } else {
                    Err(Error::msg(format!("{id} isn't in the undo list")))
                }
            }),
            Action::CreateRestorePoint { description } => {
                crate::restore_point::create(description).map(|c| c.describe())
            }
            Action::SetupAnswerFile {
                account,
                pause_bitlocker,
            } => crate::iso_setup::apply_as_admin(account.as_deref(), *pause_bitlocker),
            Action::RemoveOldWindows => {
                let old = PathBuf::from(format!(r"{}\Windows.old", crate::paths::windows_drive()));
                crate::old_windows::remove(
                    host.reg.as_mut(),
                    &old,
                    crate::old_windows::run_cleanmgr,
                )
            }
            Action::RemoveProvisionedApp { id } => {
                if crate::debloat::catalog().is_protected(id) {
                    Err(Error::msg(format!("{id} is protected")))
                } else {
                    host.appx.remove_provisioned(id).map(|found| {
                        if found {
                            "removed".into()
                        } else {
                            "no provisioned copy".into()
                        }
                    })
                }
            }
            // `apply` checks the input again here, with admin rights.
            Action::HealthFix { fix } => fix.apply(host.health.as_mut()).and_then(|undo| {
                serde_json::to_string(&undo).map_err(|e| Error::msg(e.to_string()))
            }),
            Action::HealthUndo { undo } => undo.apply(host.health.as_mut()).map(|_| String::new()),
            Action::InstallApp { id, source } => crate::apps::install_package(id, source, cancel)
                .and_then(|o| serde_json::to_string(&o).map_err(|e| Error::msg(e.to_string()))),
            // Talon changes the account's own settings too.
            Action::RunTalon { .. } if other_account => Err(Error::msg(OTHER_ACCOUNT_TALON)),
            Action::RunTalon { exe, options } => {
                crate::talon::run(exe, options, cancel, |line| tracing::info!("talon: {line}"))
            }
            Action::ExportWifi { dir } => crate::wifi::export(dir).map(|n| n.to_string()),
            Action::ImportWifi { dir } => crate::wifi::import(dir)
                .and_then(|o| serde_json::to_string(&o).map_err(|e| Error::msg(e.to_string()))),
        };
        // Save after every action, so undo information is never lost.
        if !matches!(action, Action::InstallApp { .. } | Action::RunTalon { .. }) {
            journal.save(&job.journal)?;
        }
        out.results.push(ActionResult {
            action: action.describe(),
            ok: result.is_ok(),
            message: match result {
                Ok(m) => m,
                Err(e) => e.to_string(),
            },
        });
    }
    Ok(out)
}

/// The helper's loop: one JSON request per line in, one JSON result per
/// line out, until the app closes the pipe. A thread reads the separate
/// cancel pipe, so a [`CANCEL`] line (or the app going away) stops the
/// running request.
///
/// The cancel lines need their own pipe: Windows runs I/O on one
/// synchronous pipe handle one call at a time, so a thread waiting to read
/// the request pipe would block the answer written to it (a deadlock).
pub fn serve(
    mut reader: impl BufRead,
    mut writer: impl Write,
    cancel_reader: impl BufRead + Send + 'static,
    host: &mut Host,
    other_account: impl Fn(&ElevatedJob) -> bool,
) -> Result<()> {
    use std::sync::Arc;
    let io = |e: std::io::Error| Error::msg(format!("admin helper pipe: {e}"));
    let cancel = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    {
        let (cancel, closed) = (cancel.clone(), closed.clone());
        let mut cancel_reader = cancel_reader;
        std::thread::spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match cancel_reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if line.trim() == CANCEL {
                            cancel.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
            // The app is gone: stop whatever runs.
            closed.store(true, Ordering::SeqCst);
            cancel.store(true, Ordering::SeqCst);
        });
    }
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(io)? == 0 {
            return Ok(());
        }
        let result = match serde_json::from_str::<ElevatedJob>(line.trim()) {
            Ok(job) => perform_as(host, &job, other_account(&job), &cancel).unwrap_or_else(|e| {
                ElevatedResult {
                    results: vec![ActionResult {
                        action: "admin job".into(),
                        ok: false,
                        message: e.to_string(),
                    }],
                }
            }),
            Err(e) => ElevatedResult {
                results: vec![ActionResult {
                    action: "admin job".into(),
                    ok: false,
                    message: format!("unreadable request: {e}"),
                }],
            },
        };
        // A cancel that came in during (or just after) this request was for
        // it; the next one starts fresh unless the app is gone.
        if !closed.load(Ordering::SeqCst) {
            cancel.store(false, Ordering::SeqCst);
        }
        let text = serde_json::to_string(&result).map_err(|e| Error::msg(e.to_string()))?;
        writeln!(writer, "{text}").map_err(io)?;
        writer.flush().map_err(io)?;
    }
}

/// Entry point of `ngplus.exe elevated-session <pipe> <pid>`.
pub fn run_session(pipe: &str, parent_pid: u32) -> Result<()> {
    let (reader, writer, cancel_reader) = crate::elevate_pipe::connect(pipe, parent_pid)?;
    let me = current_user_sid();
    serve(
        reader,
        writer,
        cancel_reader,
        &mut Host::real(),
        |job| match (&job.user_sid, &me) {
            (Some(theirs), Some(me)) => !theirs.eq_ignore_ascii_case(me),
            _ => false,
        },
    )
}

fn stopped(e: std::io::Error) -> Error {
    Error::msg(format!("the admin helper stopped ({e})"))
}

/// The app's side of one request: sends it and reads the answer.
#[cfg(test)]
fn exchange(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    job: &ElevatedJob,
) -> Result<ElevatedResult> {
    send(writer, job)?;
    receive(reader)
}

fn send(writer: &mut impl Write, job: &ElevatedJob) -> Result<()> {
    let text = serde_json::to_string(job).map_err(|e| Error::msg(e.to_string()))?;
    // One write, so a cancel line from another thread can't land inside it.
    writer
        .write_all(format!("{text}\n").as_bytes())
        .map_err(stopped)?;
    writer.flush().map_err(stopped)
}

fn receive(reader: &mut impl BufRead) -> Result<ElevatedResult> {
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(stopped)? == 0 {
        return Err(Error::msg("the admin helper stopped"));
    }
    serde_json::from_str(line.trim()).map_err(|e| Error::parse("admin helper answer", e))
}

#[derive(Default)]
struct Session {
    helper: Option<crate::elevate_pipe::Helper>,
    /// The prompt was declined during this job: don't ask again.
    declined: bool,
}

static SESSION: Mutex<Session> = Mutex::new(Session {
    helper: None,
    declined: false,
});

/// Ends the job's admin helper (it exits when the pipe closes). The next
/// job asks again. Called when a job finishes.
pub fn end_session() {
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    s.helper = None;
    s.declined = false;
}

/// Does the actions with admin rights and returns what happened. The first
/// call in a job asks Windows for permission (UAC); later calls in the same
/// job reuse the helper. Fails if the prompt is declined.
pub fn run_elevated(actions: Vec<Action>, journal: &std::path::Path) -> Result<ElevatedResult> {
    run_elevated_with(actions, journal, None)
}

/// [`run_elevated`]; when `cancel` becomes true while the helper works, it
/// is told to stop.
pub fn run_elevated_with(
    actions: Vec<Action>,
    journal: &std::path::Path,
    cancel: Option<&AtomicBool>,
) -> Result<ElevatedResult> {
    let job = ElevatedJob {
        journal: journal.to_path_buf(),
        actions,
        user_sid: current_user_sid(),
    };
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if s.declined {
        return Err(Error::msg(crate::elevate_pipe::DECLINED));
    }
    if s.helper.is_none() {
        let exe = std::env::current_exe().map_err(|e| Error::msg(e.to_string()))?;
        match crate::elevate_pipe::start(&exe) {
            Ok(h) => s.helper = Some(h),
            Err(crate::elevate_pipe::StartError::Declined) => {
                s.declined = true;
                return Err(Error::msg(crate::elevate_pipe::DECLINED));
            }
            Err(crate::elevate_pipe::StartError::Other(e)) => return Err(e),
        }
    }
    let Some(helper) = s.helper.as_mut() else {
        return Err(Error::msg("the admin helper isn't running"));
    };
    let result = match cancel {
        None => send(&mut helper.writer, &job).and_then(|()| receive(&mut helper.reader)),
        Some(cancel) => {
            // The cancel line goes over its own pipe: a write to the request
            // pipe would wait behind the read below (see [`serve`]).
            let cancel_pipe = &mut helper.cancel;
            send(&mut helper.writer, &job).and_then(|()| {
                let done = AtomicBool::new(false);
                std::thread::scope(|s| {
                    s.spawn(|| {
                        while !done.load(Ordering::SeqCst) {
                            if cancel.load(Ordering::SeqCst) {
                                let _ = cancel_pipe.write_all(format!("{CANCEL}\n").as_bytes());
                                let _ = cancel_pipe.flush();
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(200));
                        }
                    });
                    let answer = receive(&mut helper.reader);
                    done.store(true, Ordering::SeqCst);
                    answer
                })
            })
        }
    };
    if result.is_err() {
        // It's gone; the next call starts a new one.
        s.helper = None;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Hive, RegData, Registry};

    #[test]
    fn job_file_roundtrip() {
        let job = ElevatedJob {
            journal: PathBuf::from(r"C:\j.toml"),
            user_sid: None,
            actions: vec![
                Action::ApplyTweak { id: "a".into() },
                Action::UndoTweak { id: "b".into() },
                Action::InstallApp {
                    id: "Valve.Steam".into(),
                    source: "winget".into(),
                },
            ],
        };
        let text = toml::to_string(&job).unwrap();
        assert!(text.contains("kind = \"apply_tweak\""));
        assert!(text.contains("kind = \"install_app\""));
        assert_eq!(toml::from_str::<ElevatedJob>(&text).unwrap(), job);
    }

    #[test]
    fn perform_applies_undoes_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            user_sid: None,
            actions: vec![
                Action::ApplyTweak {
                    id: "taskbar_left".into(),
                },
                Action::ApplyTweak { id: "nope".into() },
                Action::UndoTweak {
                    id: "taskbar_left".into(),
                },
                Action::UndoTweak {
                    id: "taskbar_left".into(),
                },
            ],
        };
        let mut host = Host::fake();
        let result = perform(&mut host, &job).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [true, false, true, false]);
        assert_eq!(
            host.fake_reg()
                .get(
                    Hive::CurrentUser,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "TaskbarAl"
                )
                .unwrap(),
            None::<RegData>
        );
        assert!(Journal::load(&job.journal).unwrap().applied.is_empty());
    }

    #[test]
    fn helper_answers_each_request_over_a_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let (req_r, mut req_w) = std::io::pipe().unwrap();
        let (mut ans_r, ans_w) = std::io::pipe().unwrap();
        let (cancel_r, mut cancel_w) = std::io::pipe().unwrap();
        let helper = std::thread::spawn(move || {
            let mut host = Host::fake();
            serve(
                std::io::BufReader::new(req_r),
                ans_w,
                std::io::BufReader::new(cancel_r),
                &mut host,
                |_| false,
            )
            .unwrap();
        });
        let mut reader = std::io::BufReader::new(&mut ans_r);
        let job = |id: &str| ElevatedJob {
            journal: dir.path().join("j.toml"),
            user_sid: None,
            actions: vec![Action::ApplyTweak { id: id.into() }],
        };
        // Two requests on one helper: one prompt per job.
        let first = exchange(&mut reader, &mut req_w, &job("taskbar_left")).unwrap();
        assert!(first.results[0].ok, "{first:?}");
        // A late cancel gets no answer of its own and doesn't stop the next
        // request.
        writeln!(cancel_w, "{CANCEL}").unwrap();
        let second = exchange(&mut reader, &mut req_w, &job("nope")).unwrap();
        assert!(!second.results[0].ok);
        // A broken request gets an answer, not a dead helper.
        writeln!(req_w, "not json").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("unreadable request"), "{line}");
        // Closing the pipe ends the helper.
        drop(req_w);
        helper.join().unwrap();
        assert_eq!(
            Journal::load(&dir.path().join("j.toml"))
                .unwrap()
                .applied
                .len(),
            1
        );
    }

    /// Over real Windows pipes, where one synchronous handle does one I/O
    /// call at a time: the answer must arrive while the helper's cancel
    /// thread waits to read, and a cancel line must go out while the app
    /// waits for an answer. With one shared pipe both deadlocked.
    #[cfg(windows)]
    #[test]
    fn real_pipes_answer_while_cancel_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app_r, mut app_w, mut app_cancel, helper_r, helper_w, helper_cancel) =
            crate::elevate_pipe::test_pair();
        std::thread::spawn(move || {
            let mut host = Host::fake();
            let _ = serve(helper_r, helper_w, helper_cancel, &mut host, |_| false);
        });
        let journal = dir.path().join("j.toml");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let job = |id: &str| ElevatedJob {
                journal: journal.clone(),
                user_sid: None,
                actions: vec![Action::ApplyTweak { id: id.into() }],
            };
            send(&mut app_w, &job("taskbar_left")).unwrap();
            let first = receive(&mut app_r);
            // A cancel line while the next answer is awaited.
            send(&mut app_w, &job("nope")).unwrap();
            app_cancel
                .write_all(format!("{CANCEL}\n").as_bytes())
                .unwrap();
            let second = receive(&mut app_r);
            tx.send((first, second)).unwrap();
        });
        let (first, second) = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("no answer: the pipes deadlocked");
        assert!(first.unwrap().results[0].ok);
        assert!(!second.unwrap().results[0].ok);
    }

    #[test]
    fn whoami_sid_is_parsed() {
        assert_eq!(
            parse_whoami_sid("\"desktop-1\\\\tester\",\"S-1-5-21-1-2-3-1001\"\r\n").as_deref(),
            Some("S-1-5-21-1-2-3-1001")
        );
        assert_eq!(parse_whoami_sid(""), None);
        assert_eq!(parse_whoami_sid("ERROR: something"), None);
    }

    #[test]
    fn another_admin_account_gets_no_settings_for_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            user_sid: Some("S-1-5-21-1-2-3-1001".into()),
            actions: vec![
                // HKCU policy: the user's own account.
                Action::ApplyTweak {
                    id: "tailored_experiences_off".into(),
                },
                // HKLM: the same for every account.
                Action::ApplyTweak {
                    id: "telemetry_required".into(),
                },
            ],
        };
        let mut host = Host::fake();
        let result = perform_as(&mut host, &job, true, &AtomicBool::new(false)).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [false, true], "{result:?}");
        assert!(result.results[0].message.contains("different account"));
        assert_eq!(
            host.fake_reg()
                .get(
                    Hive::CurrentUser,
                    r"Software\Policies\Microsoft\Windows\CloudContent",
                    "DisableTailoredExperiencesWithDiagnosticData"
                )
                .unwrap(),
            None::<RegData>
        );

        // The same account: applied, and undone the same way.
        let result = perform_as(&mut host, &job, false, &AtomicBool::new(false)).unwrap();
        assert!(result.results[0].ok, "{result:?}");
        let undo = ElevatedJob {
            actions: vec![Action::UndoTweak {
                id: "tailored_experiences_off".into(),
            }],
            ..job.clone()
        };
        let result = perform_as(&mut host, &undo, true, &AtomicBool::new(false)).unwrap();
        assert!(!result.results[0].ok, "{result:?}");
        let result = perform_as(&mut host, &undo, false, &AtomicBool::new(false)).unwrap();
        assert!(result.results[0].ok, "{result:?}");
    }

    #[test]
    fn health_actions_check_input_and_return_undo() {
        use crate::health::{FakeHealthSys, Fix, Undo};
        use crate::host::StartMode;
        let dir = tempfile::tempdir().unwrap();
        let mut sys = FakeHealthSys::default();
        sys.services
            .insert("examplesvc".into(), StartMode::Automatic);
        sys.services.insert("wuauserv".into(), StartMode::Manual);
        let mut host = Host::fake();
        host.health = Box::new(sys);
        let job = ElevatedJob {
            journal: dir.path().join("j.toml"),
            user_sid: None,
            actions: vec![
                Action::HealthFix {
                    fix: Fix::ServiceManual {
                        name: "ExampleSvc".into(),
                    },
                },
                Action::HealthFix {
                    fix: Fix::ServiceManual {
                        name: "wuauserv".into(),
                    },
                },
                Action::HealthUndo {
                    undo: Undo::RunValue {
                        location: "HKLM Run".into(),
                        name: "Example".into(),
                        value: crate::health::RawValue {
                            kind: 1,
                            data: "41".into(),
                        },
                    },
                },
            ],
        };
        // A request survives serialising.
        let text = toml::to_string(&job).unwrap();
        assert_eq!(toml::from_str::<ElevatedJob>(&text).unwrap(), job);

        let result = perform(&mut host, &job).unwrap();
        let ok: Vec<bool> = result.results.iter().map(|r| r.ok).collect();
        assert_eq!(ok, [true, false, true], "{result:?}");
        let undo: Undo = serde_json::from_str(&result.results[0].message).unwrap();
        assert_eq!(
            undo,
            Undo::Service {
                name: "ExampleSvc".into(),
                start: StartMode::Automatic
            }
        );
    }
}
