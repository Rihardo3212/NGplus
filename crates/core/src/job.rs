//! Jobs made of steps. Every step can show a preview of what it will do
//! before it runs, and reports progress while running.
//!
//! The UI (or the CLI) builds a list of steps, shows every preview, and only
//! then hands the steps to [`run_job`] on a worker thread. Progress comes back
//! as [`Event`]s through a channel.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// What a preview line describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    /// Something will be created, copied or installed.
    Add,
    /// A value will change from one state to another.
    Change,
    /// Something will be removed or turned off.
    Remove,
    /// Nothing changes; for information.
    Info,
    /// Needs attention.
    Warning,
    /// The user has to do this by hand.
    Manual,
}

/// One line of a preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewItem {
    pub label: String,
    pub detail: String,
    pub kind: ItemKind,
    pub needs_admin: bool,
}

impl PreviewItem {
    pub fn new(kind: ItemKind, label: impl Into<String>, detail: impl Into<String>) -> Self {
        PreviewItem {
            label: label.into(),
            detail: detail.into(),
            kind,
            needs_admin: false,
        }
    }

    pub fn admin(mut self, needs_admin: bool) -> Self {
        self.needs_admin = needs_admin;
        self
    }
}

/// What a step will do, shown before it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    /// One short line, e.g. "Install 38 apps".
    pub summary: String,
    pub items: Vec<PreviewItem>,
}

/// Something the user has to do by hand after a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualItem {
    pub name: String,
    pub detail: String,
    pub url: Option<String>,
}

/// Room a step will take on a drive, known once its preview has run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceNeed {
    /// Where the files go (the folder need not exist yet).
    pub path: PathBuf,
    pub bytes: u64,
}

/// Kept free on top of what a job writes: logs, Ludusavi's own files, and
/// room for Windows on the system drive.
pub const SPACE_MARGIN: u64 = 200 * 1024 * 1024;

/// A drive that is too full for the steps that write to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceProblem {
    /// "D:" (or the folder, for a network path).
    pub drive: String,
    /// What the steps write, plus [`SPACE_MARGIN`].
    pub needed: u64,
    pub free: u64,
    /// Indexes of the steps that write there.
    pub steps: Vec<usize>,
}

impl SpaceProblem {
    pub fn message(&self) -> String {
        format!(
            "{} doesn't have enough free space: this needs about {} and {} is free. \
             Free up some space or pick another drive.",
            self.drive,
            crate::paths::format_bytes(self.needed),
            crate::paths::format_bytes(self.free)
        )
    }
}

/// What each step will write and where, after their previews.
pub fn space_needs<'a>(
    steps: impl IntoIterator<Item = &'a (dyn Step + 'a)>,
) -> Vec<(usize, SpaceNeed)> {
    steps
        .into_iter()
        .enumerate()
        .flat_map(|(i, s)| s.space_needed().into_iter().map(move |n| (i, n)))
        .filter(|(_, n)| n.bytes > 0)
        .collect()
}

/// Drives that can't take what the steps will write. Steps writing to the
/// same drive are added up. `free` gives the free bytes for a path (`None`:
/// unknown, so that drive isn't checked).
pub fn space_problems(
    needs: &[(usize, SpaceNeed)],
    free: impl Fn(&Path) -> Option<u64>,
) -> Vec<SpaceProblem> {
    let mut drives: Vec<(String, PathBuf, u64, Vec<usize>)> = Vec::new();
    for (index, need) in needs {
        let drive =
            crate::paths::drive_of(&need.path).unwrap_or_else(|| need.path.display().to_string());
        match drives.iter_mut().find(|d| d.0 == drive) {
            Some(d) => {
                d.2 += need.bytes;
                if !d.3.contains(index) {
                    d.3.push(*index);
                }
            }
            None => drives.push((drive, need.path.clone(), need.bytes, vec![*index])),
        }
    }
    drives
        .into_iter()
        .filter_map(|(drive, path, bytes, steps)| {
            let free = free(&path)?;
            let needed = bytes.saturating_add(SPACE_MARGIN);
            (needed > free).then_some(SpaceProblem {
                drive,
                needed,
                free,
                steps,
            })
        })
        .collect()
}

/// A preview section for drives that are too full, or `None` if they all
/// have room. Shown with the other previews before anything runs.
pub fn space_preview<'a>(steps: impl IntoIterator<Item = &'a (dyn Step + 'a)>) -> Option<Preview> {
    let problems = space_problems(&space_needs(steps), crate::os::free_space);
    if problems.is_empty() {
        return None;
    }
    Some(Preview {
        summary: "Not enough free space".into(),
        items: problems
            .iter()
            .map(|p| PreviewItem::new(ItemKind::Warning, &p.drive, p.message()))
            .collect(),
    })
}

/// What a finished step did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepReport {
    pub summary: String,
    pub manual: Vec<ManualItem>,
    pub warnings: Vec<String>,
    pub reboot_needed: bool,
    /// Some changes show after signing out and back in. A reminder, not a
    /// problem: it isn't listed with the warnings.
    #[serde(default)]
    pub sign_out_needed: bool,
    /// IDs of items that failed and can be tried again (winget IDs, for
    /// app installs).
    #[serde(default)]
    pub retry: Vec<String>,
}

impl StepReport {
    pub fn new(summary: impl Into<String>) -> Self {
        StepReport {
            summary: summary.into(),
            ..Default::default()
        }
    }
}

/// How a step ended.
#[derive(Debug, Clone, PartialEq)]
pub enum StepResult {
    Done(StepReport),
    Failed(String),
    Skipped(String),
}

/// Progress events sent while a job runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    StepStarted {
        index: usize,
    },
    /// `fraction` is 0.0 to 1.0 for this step.
    Progress {
        index: usize,
        fraction: f32,
        message: String,
    },
    Log {
        line: String,
    },
    StepFinished {
        index: usize,
        result: StepResult,
    },
    JobFinished {
        cancelled: bool,
    },
}

/// A unit of work with a preview.
pub trait Step: Send {
    /// Short title shown in the step list, e.g. "Reinstall apps".
    fn title(&self) -> String;

    /// Works out what [`Step::run`] would do, without changing anything.
    fn preview(&mut self) -> Result<Preview>;

    /// Does the work. Only called after the user has seen the preview.
    fn run(&mut self, ctx: &StepContext) -> Result<StepReport>;

    /// When true and this step fails, the steps after it are skipped (for
    /// example: no restore point, no changes).
    fn stops_job_on_failure(&self) -> bool {
        false
    }

    /// When true, this step is skipped if any step before it failed or
    /// finished with warnings (for example: the old Windows is only removed
    /// once everything is back).
    fn needs_earlier_success(&self) -> bool {
        false
    }

    /// What this step will write and where, once [`Step::preview`] has run.
    /// Checked against free space before the job starts.
    fn space_needed(&self) -> Vec<SpaceNeed> {
        Vec::new()
    }
}

/// Appends timestamped lines to one or more log files.
#[derive(Default)]
pub struct JobLog {
    files: Mutex<Vec<File>>,
}

impl JobLog {
    /// A log that only goes to `tracing`.
    pub fn none() -> Self {
        JobLog::default()
    }

    /// Also appends to a file (creating it and its folder).
    pub fn add_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            crate::error::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| Error::io("could not open log", path, e))?;
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(file);
        Ok(())
    }

    pub fn write(&self, line: &str) {
        tracing::info!("{line}");
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        for f in files.iter_mut() {
            let _ = writeln!(f, "{stamp} {line}");
        }
    }
}

/// Handed to a running step for progress, logging and cancellation.
pub struct StepContext<'a> {
    index: usize,
    events: &'a Sender<Event>,
    cancel: &'a AtomicBool,
    log: &'a JobLog,
}

impl<'a> StepContext<'a> {
    pub fn new(
        index: usize,
        events: &'a Sender<Event>,
        cancel: &'a AtomicBool,
        log: &'a JobLog,
    ) -> Self {
        StepContext {
            index,
            events,
            cancel,
            log,
        }
    }

    /// Reports progress for this step (`fraction` from 0.0 to 1.0).
    pub fn progress(&self, fraction: f32, message: impl Into<String>) {
        let _ = self.events.send(Event::Progress {
            index: self.index,
            fraction: fraction.clamp(0.0, 1.0),
            message: message.into(),
        });
    }

    /// Writes a line to the job log and shows it in the UI log.
    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.log.write(&line);
        let _ = self.events.send(Event::Log { line });
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Returns [`Error::Cancelled`] if the user pressed Cancel.
    pub fn check_cancelled(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Runs steps one after another. A failed step is reported and the next one
/// still runs; cancelling stops after the current step.
pub fn run_job(
    mut steps: Vec<Box<dyn Step>>,
    events: Sender<Event>,
    cancel: Arc<AtomicBool>,
    log: JobLog,
) {
    let mut cancelled = false;
    let mut stopped: Option<String> = None;
    let mut failed = false;
    // A full drive stops its steps before they start, not halfway through.
    let too_full = space_problems(
        &space_needs(steps.iter().map(|s| s.as_ref())),
        crate::os::free_space,
    );
    for p in &too_full {
        log.write(&p.message());
    }
    for (index, step) in steps.iter_mut().enumerate() {
        if let Some(p) = too_full.iter().find(|p| p.steps.contains(&index)) {
            log.write(&format!("step not started: {}: no room", step.title()));
            failed = true;
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Failed(p.message()),
            });
            continue;
        }
        if let Some(why) = &stopped {
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Skipped(why.clone()),
            });
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Skipped("Cancelled".into()),
            });
            continue;
        }
        if failed && step.needs_earlier_success() {
            log.write(&format!(
                "step skipped: {}: an earlier step failed or had warnings",
                step.title()
            ));
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Skipped(
                    "Skipped because an earlier step failed or had warnings; nothing was \
                     removed. Check them, then run it again on its own"
                        .into(),
                ),
            });
            continue;
        }
        let _ = events.send(Event::StepStarted { index });
        log.write(&format!("step started: {}", step.title()));
        let ctx = StepContext::new(index, &events, &cancel, &log);
        let result = match step.run(&ctx) {
            Ok(report) => {
                log.write(&format!("step done: {} ({})", step.title(), report.summary));
                // A step can finish with problems (apps that didn't install,
                // files that didn't copy); a careful step counts those too.
                if !report.warnings.is_empty() {
                    failed = true;
                }
                StepResult::Done(report)
            }
            Err(Error::Cancelled) => {
                cancelled = true;
                log.write(&format!("step cancelled: {}", step.title()));
                StepResult::Skipped("Cancelled".into())
            }
            Err(e) => {
                failed = true;
                log.write(&format!("step failed: {}: {e}", step.title()));
                if step.stops_job_on_failure() {
                    stopped = Some(format!("Skipped because \"{}\" failed", step.title()));
                }
                StepResult::Failed(e.to_string())
            }
        };
        let _ = events.send(Event::StepFinished { index, result });
    }
    // The admin helper (if one was started) is for this job only.
    crate::elevate::end_session();
    log.write(if cancelled {
        "job cancelled"
    } else {
        "job finished"
    });
    let _ = events.send(Event::JobFinished { cancelled });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        name: &'static str,
        fail: bool,
    }

    impl Step for Fake {
        fn title(&self) -> String {
            self.name.into()
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
            ctx.progress(0.5, "half");
            if self.fail {
                Err(Error::msg("boom"))
            } else {
                Ok(StepReport::new("ok"))
            }
        }
    }

    #[test]
    fn failed_step_does_not_stop_the_job() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Fake {
                name: "a",
                fail: true,
            }),
            Box::new(Fake {
                name: "b",
                fail: false,
            }),
        ];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(events.contains(&Event::StepFinished {
            index: 0,
            result: StepResult::Failed("boom".into())
        }));
        assert!(events.contains(&Event::StepFinished {
            index: 1,
            result: StepResult::Done(StepReport::new("ok"))
        }));
        assert_eq!(
            events.last(),
            Some(&Event::JobFinished { cancelled: false })
        );
    }

    /// Wants every step before it to have worked.
    struct Careful;

    impl Step for Careful {
        fn title(&self) -> String {
            "careful".into()
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, _ctx: &StepContext) -> Result<StepReport> {
            Ok(StepReport::new("removed"))
        }
        fn needs_earlier_success(&self) -> bool {
            true
        }
    }

    fn careful_result(first_fails: bool) -> StepResult {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Fake {
                name: "a",
                fail: first_fails,
            }),
            Box::new(Careful),
        ];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        rx.iter()
            .find_map(|e| match e {
                Event::StepFinished { index: 1, result } => Some(result),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_careful_step_runs_only_after_a_clean_run() {
        assert_eq!(
            careful_result(false),
            StepResult::Done(StepReport::new("removed"))
        );
        assert!(matches!(careful_result(true), StepResult::Skipped(_)));
    }

    /// Finishes, but with a warning (like an app that didn't install).
    struct Warns;

    impl Step for Warns {
        fn title(&self) -> String {
            "warns".into()
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, _ctx: &StepContext) -> Result<StepReport> {
            let mut report = StepReport::new("mostly");
            report.warnings.push("Some files were not copied".into());
            Ok(report)
        }
    }

    #[test]
    fn warnings_before_a_careful_step_skip_it_too() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![Box::new(Warns), Box::new(Careful)];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let careful = rx
            .iter()
            .find_map(|e| match e {
                Event::StepFinished { index: 1, result } => Some(result),
                _ => None,
            })
            .unwrap();
        assert!(matches!(careful, StepResult::Skipped(_)), "{careful:?}");
    }

    #[test]
    fn cancel_skips_remaining_steps() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![Box::new(Fake {
            name: "a",
            fail: false,
        })];
        run_job(steps, tx, Arc::new(AtomicBool::new(true)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(matches!(
            events[0],
            Event::StepFinished {
                result: StepResult::Skipped(_),
                ..
            }
        ));
        assert_eq!(events.last(), Some(&Event::JobFinished { cancelled: true }));
    }

    struct Big(PathBuf);

    impl Step for Big {
        fn title(&self) -> String {
            "big".into()
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, _: &StepContext) -> Result<StepReport> {
            panic!("must not start on a full drive");
        }
        fn space_needed(&self) -> Vec<SpaceNeed> {
            vec![SpaceNeed {
                path: self.0.clone(),
                bytes: u64::MAX / 4,
            }]
        }
    }

    #[test]
    fn a_step_that_doesnt_fit_never_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Big(dir.path().join("saves"))),
            Box::new(Fake {
                name: "b",
                fail: false,
            }),
        ];
        let preview = space_preview(steps.iter().map(|s| s.as_ref())).unwrap();
        assert_eq!(preview.items[0].kind, ItemKind::Warning);
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(!events.contains(&Event::StepStarted { index: 0 }));
        assert!(events.iter().any(|e| matches!(e,
            Event::StepFinished { index: 0, result: StepResult::Failed(m) }
                if m.contains("doesn't have enough free space"))));
        assert!(events.contains(&Event::StepFinished {
            index: 1,
            result: StepResult::Done(StepReport::new("ok"))
        }));
    }

    #[test]
    fn needs_on_one_drive_add_up() {
        let mb = 1024 * 1024;
        let need = |p: &str, mb_: u64| SpaceNeed {
            path: PathBuf::from(p),
            bytes: mb_ * mb,
        };
        let needs = vec![
            (0, need(r"D:\NewGamePlus\saves", 600)),
            (1, need(r"d:\NewGamePlus\folders", 600)),
            (2, need(r"E:\x", 600)),
        ];
        // 1 GB free on every drive: D: needs 1.2 GB + margin, E: fits.
        let problems = space_problems(&needs, |_| Some(1024 * mb));
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].drive, "D:");
        assert_eq!(problems[0].steps, vec![0, 1]);
        assert_eq!(problems[0].needed, 1200 * mb + SPACE_MARGIN);
        // Unknown free space: not checked.
        assert!(space_problems(&needs, |_| None).is_empty());
    }

    struct Gate;

    impl Step for Gate {
        fn title(&self) -> String {
            "gate".into()
        }
        fn stops_job_on_failure(&self) -> bool {
            true
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, _: &StepContext) -> Result<StepReport> {
            Err(Error::msg("no restore point"))
        }
    }

    #[test]
    fn a_gate_step_failing_skips_the_rest() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Gate),
            Box::new(Fake {
                name: "b",
                fail: false,
            }),
        ];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(events.contains(&Event::StepFinished {
            index: 1,
            result: StepResult::Skipped("Skipped because \"gate\" failed".into())
        }));
        assert!(!events.contains(&Event::StepStarted { index: 1 }));
    }
}
