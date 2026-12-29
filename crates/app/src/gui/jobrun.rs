//! Runs a job on worker threads and mirrors its progress into `JobState`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ngplus_core::job::{self, Event, JobLog, ManualItem, Step, StepResult};
use slint::{CloseRequestResponse, ComponentHandle, SharedString};

use super::util::{model, soft_breaks, strings};
use crate::{
    AfterState, AppWindow, BeforeState, DebloatState, HealthState, JobState, ManualRow, ReadyState,
    StepRow,
};

static CANCEL: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// "Stop, then close" was chosen: close the window once the job has ended.
static CLOSE_AFTER: AtomicBool = AtomicBool::new(false);

const LOG_LINES: usize = 10;

/// How a job ended, handed to the `on_done` callback.
pub struct Outcome {
    pub results: Vec<Option<StepResult>>,
    pub cancelled: bool,
}

impl Outcome {
    pub fn all_ok(&self) -> bool {
        !self.cancelled
            && self
                .results
                .iter()
                .all(|r| matches!(r, Some(StepResult::Done(_))))
    }

    /// A step failed and none finished.
    pub fn nothing_worked(&self) -> bool {
        !self.cancelled
            && self
                .results
                .iter()
                .any(|r| matches!(r, Some(StepResult::Failed(_))))
            && !self
                .results
                .iter()
                .any(|r| matches!(r, Some(StepResult::Done(_))))
    }

    /// Everything that isn't done: steps that failed, never ran or were
    /// stopped, and what finished steps couldn't do (a file in use).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.cancelled {
            out.push("It was stopped before it finished.".to_string());
        }
        for result in self.results.iter().flatten() {
            match result {
                StepResult::Done(report) => out.extend(report.warnings.iter().cloned()),
                StepResult::Failed(why) => out.push(why.clone()),
                StepResult::Skipped(_) => {}
            }
        }
        out
    }
}

/// Hooks up Cancel, links and closing the window. Call once at startup.
pub fn init(ui: &AppWindow) {
    let state = ui.global::<JobState>();
    let weak = ui.as_weak();
    state.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            cancel(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_stop_and_close(move || {
        if let Some(ui) = weak.upgrade() {
            CLOSE_AFTER.store(true, Ordering::Relaxed);
            ui.global::<JobState>().set_close_asked(false);
            cancel(&ui);
        }
    });
    state.on_open_url(|url| super::open_url(&url));

    // Closing the window ends the program, which would cut a copy or an
    // install off in the middle. Ask first.
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        let Some(ui) = weak.upgrade() else {
            return CloseRequestResponse::HideWindow;
        };
        let state = ui.global::<JobState>();
        if !state.get_locked() {
            return CloseRequestResponse::HideWindow;
        }
        tracing::info!("asked to close while something runs");
        state.set_close_asked(true);
        CloseRequestResponse::KeepWindowShown
    });
}

fn cancel(ui: &AppWindow) {
    if let Some(flag) = CANCEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        flag.store(true, Ordering::Relaxed);
    }
    ui.global::<JobState>().set_cancel_requested(true);
}

/// A job, or a single step such as writing the setup USB, is running.
pub fn is_running(ui: &AppWindow) -> bool {
    ui.global::<JobState>().get_locked()
}

/// Marks a single step without its own progress page as running (`what` is
/// shown in the sidebar), so nothing else starts and the window asks before
/// it closes. Pair it with [`end_busy`].
pub fn begin_busy(ui: &AppWindow, what: &str) {
    ui.global::<JobState>().set_busy(what.into());
}

pub fn end_busy(ui: &AppWindow) {
    let state = ui.global::<JobState>();
    state.set_busy(SharedString::new());
    state.set_close_asked(false);
}

/// The job pages all show the same [`JobState`]. One still showing the end
/// of an earlier job goes back to its start, or it would show this one.
fn leave_finished_pages(ui: &AppWindow, owner: &str) {
    let before = ui.global::<BeforeState>();
    if owner != "before" && before.get_stage() == 2 {
        before.set_stage(0);
    }
    let ready = ui.global::<ReadyState>();
    if owner != "ready" && ready.get_check_stage() == 2 {
        ready.set_check_stage(0);
    }
    let after = ui.global::<AfterState>();
    if owner != "after" && after.get_stage() == 3 {
        after.set_stage(0);
    }
    let debloat = ui.global::<DebloatState>();
    if owner != "debloat" && debloat.get_stage() == 2 {
        debloat.set_stage(0);
    }
    let health = ui.global::<HealthState>();
    if owner != "health" && health.get_stage() == 2 {
        health.set_stage(0);
    }
}

#[derive(Clone)]
struct Snapshot {
    steps: Vec<(String, &'static str, String, f32)>,
    log: Vec<String>,
    overall: f32,
    eta: String,
    manual: Vec<ManualItem>,
    warnings: Vec<String>,
    reboot: bool,
    sign_out: bool,
}

fn apply(ui: &AppWindow, s: Snapshot) {
    let state = ui.global::<JobState>();
    state.set_steps(model(
        s.steps
            .iter()
            .map(|(title, status, detail, progress)| StepRow {
                title: title.as_str().into(),
                status: (*status).into(),
                detail: soft_breaks(detail).into(),
                progress: *progress,
            })
            .collect(),
    ));
    state.set_log(strings(&s.log));
    state.set_overall(s.overall);
    state.set_eta(s.eta.into());
    state.set_manual(model(
        s.manual
            .iter()
            .map(|m| ManualRow {
                name: m.name.as_str().into(),
                detail: soft_breaks(&m.detail).into(),
                url: m.url.clone().unwrap_or_default().into(),
            })
            .collect(),
    ));
    state.set_warnings(strings(&s.warnings));
    state.set_reboot_needed(s.reboot);
    state.set_sign_out_needed(s.sign_out);
}

fn eta_text(start: Instant, overall: f32) -> String {
    left_text(start.elapsed().as_secs_f32(), overall)
}

/// A guess from the time so far; none while it would be a wild one.
fn left_text(elapsed: f32, overall: f32) -> String {
    if overall < 0.05 || (elapsed < 10.0 && overall < 0.5) {
        return "Working…".into();
    }
    let left = elapsed * (1.0 - overall) / overall;
    match left as u64 {
        0..45 if overall >= 0.8 => "Almost done".into(),
        0..45 => "Less than a minute left".into(),
        45..90 => "About 1 min left".into(),
        s => format!("About {} min left", (s + 30) / 60),
    }
}

/// "Took 5 s", "Took 3 min 20 s", "Took 1 h 12 min".
fn took_text(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("Took {s} s"),
        (0, m, s) => format!("Took {m} min {s} s"),
        (h, m, _) => format!("Took {h} h {m} min"),
    }
}

/// The line on top of a finished job.
fn summary_text(cancelled: bool, failed: bool, problems: usize) -> &'static str {
    match (cancelled, problems) {
        (true, _) => "Stopped. Steps that already finished were kept.",
        _ if failed => "It stopped before it was finished. The reason is under Problems.",
        (_, 0) => "Everything finished.",
        (_, 1) => "Finished, with one problem.",
        _ => "Finished, with some problems.",
    }
}

/// Starts a job. `name` is what the sidebar calls it ("Backing up"), `owner`
/// the page it belongs to. `on_done` runs on the UI thread when it ends.
pub fn start(
    ui: &AppWindow,
    owner: &str,
    name: &str,
    steps: Vec<Box<dyn Step>>,
    log: JobLog,
    on_done: impl FnOnce(&AppWindow, Outcome) + Send + 'static,
) {
    let titles: Vec<String> = steps.iter().map(|s| s.title()).collect();
    let cancel = Arc::new(AtomicBool::new(false));
    *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel.clone());

    leave_finished_pages(ui, owner);
    let state = ui.global::<JobState>();
    state.set_owner(owner.into());
    state.set_title(name.into());
    state.set_running(true);
    state.set_finished(false);
    state.set_cancelled(false);
    state.set_failed(false);
    state.set_cancel_requested(false);
    state.set_summary(SharedString::new());

    let mut snap = Snapshot {
        steps: titles
            .iter()
            .map(|t| (t.clone(), "pending", String::new(), 0.0))
            .collect(),
        log: Vec::new(),
        overall: 0.0,
        eta: "Starting…".into(),
        manual: Vec::new(),
        warnings: Vec::new(),
        reboot: false,
        sign_out: false,
    };
    apply(ui, snap.clone());

    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let worker_cancel = cancel.clone();
    std::thread::spawn(move || job::run_job(steps, tx, worker_cancel, log));

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let start = Instant::now();
        let n = titles.len().max(1) as f32;
        let mut fractions = vec![0.0f32; titles.len()];
        let mut results: Vec<Option<StepResult>> = vec![None; titles.len()];
        let mut log_lines: VecDeque<String> = VecDeque::new();
        let mut cancelled = false;
        for event in rx {
            match event {
                Event::StepStarted { index } => {
                    snap.steps[index].1 = "running";
                }
                Event::Progress {
                    index,
                    fraction,
                    message,
                } => {
                    fractions[index] = fraction;
                    snap.steps[index].2 = message;
                    snap.steps[index].3 = fraction;
                }
                Event::Log { line } => {
                    let stamp = chrono_like_time();
                    log_lines.push_back(format!("{stamp} {line}"));
                    while log_lines.len() > LOG_LINES {
                        log_lines.pop_front();
                    }
                    snap.log = log_lines.iter().cloned().collect();
                }
                Event::StepFinished { index, result } => {
                    // A failed step stays where it got to.
                    if !matches!(result, StepResult::Failed(_)) {
                        fractions[index] = 1.0;
                    }
                    let (status, detail) = match &result {
                        StepResult::Done(report) => {
                            snap.manual.extend(report.manual.iter().cloned());
                            snap.warnings.extend(report.warnings.iter().cloned());
                            snap.reboot |= report.reboot_needed;
                            snap.sign_out |= report.sign_out_needed;
                            ("done", report.summary.clone())
                        }
                        StepResult::Failed(e) => {
                            snap.warnings.push(format!("{}: {e}", titles[index]));
                            ("failed", e.clone())
                        }
                        StepResult::Skipped(why) => ("skipped", why.clone()),
                    };
                    snap.steps[index].1 = status;
                    snap.steps[index].2 = detail;
                    results[index] = Some(result);
                }
                Event::JobFinished { cancelled: c } => {
                    cancelled = c;
                }
            }
            snap.overall = fractions.iter().sum::<f32>() / n;
            snap.eta = eta_text(start, snap.overall);
            let s = snap.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| apply(&ui, s));
        }

        // Everything in the Problems list: failed steps and the problems
        // finished steps reported (an app that didn't install).
        let problems = snap.warnings.len();
        let elapsed = start.elapsed().as_secs();
        let outcome = Outcome { results, cancelled };
        let failed = outcome.nothing_worked();
        let summary = summary_text(cancelled, failed, problems);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let state = ui.global::<JobState>();
            state.set_running(false);
            state.set_finished(true);
            state.set_cancelled(cancelled);
            state.set_failed(failed);
            state.set_cancel_requested(false);
            state.set_overall(if cancelled || failed {
                state.get_overall()
            } else {
                1.0
            });
            state.set_close_asked(false);
            state.set_eta(took_text(elapsed).into());
            state.set_summary(summary.into());
            on_done(&ui, outcome);
            if CLOSE_AFTER.swap(false, Ordering::Relaxed) {
                tracing::info!("job stopped; closing");
                let _ = slint::quit_event_loop();
            }
        });
    });
}

fn chrono_like_time() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngplus_core::job::StepReport;

    #[test]
    fn time_left_makes_no_wild_guesses() {
        assert_eq!(left_text(1.0, 0.05), "Working…");
        assert_eq!(left_text(20.0, 0.4), "Less than a minute left");
        assert_eq!(left_text(60.0, 0.9), "Almost done");
        assert_eq!(left_text(60.0, 0.1), "About 9 min left");
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!(took_text(5), "Took 5 s");
        assert_eq!(took_text(200), "Took 3 min 20 s");
        assert_eq!(took_text(4320), "Took 1 h 12 min");
    }

    #[test]
    fn problems_of_finished_steps_are_counted() {
        let mut report = StepReport::new("12 files");
        report.warnings.push("a.txt: in use".into());
        let outcome = Outcome {
            results: vec![Some(StepResult::Done(report))],
            cancelled: false,
        };
        assert!(outcome.all_ok(), "the step itself finished");
        assert!(!outcome.nothing_worked());
        let failed = Outcome {
            results: vec![Some(StepResult::Failed("in use".into()))],
            cancelled: false,
        };
        assert!(failed.nothing_worked());
        assert_eq!(outcome.problems(), ["a.txt: in use"]);

        let stopped = Outcome {
            results: vec![Some(StepResult::Failed("drive is gone".into())), None],
            cancelled: true,
        };
        assert!(!stopped.all_ok());
        assert_eq!(
            stopped.problems(),
            ["It was stopped before it finished.", "drive is gone"]
        );
    }
}
