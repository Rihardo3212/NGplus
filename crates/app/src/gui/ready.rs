//! "Reset Windows": helps reinstall Windows (ISO, Reset this PC or USB)
//! without doing it for the user. Needs a backup first.

use std::cell::RefCell;
use std::path::PathBuf;

use ngplus_core::backup_dir::BackupDir;
use ngplus_core::iso_setup::{self, AnswerState, IsoSetupStep, RemoveIsoSetupStep};
use ngplus_core::job::{ItemKind, JobLog, Preview, Step, StepContext, StepResult};
use ngplus_core::leftovers::{self, Leftover};
use ngplus_core::paths::format_bytes;
use ngplus_core::reset_guide::{self, IsoFile, MountedIso};
use ngplus_core::system::DriveKind;
use ngplus_core::usb::{self, InstallUsb, PrepareUsbStep, UnprepareUsbStep};
use ngplus_core::verify::CheckBackup;
use slint::{ComponentHandle, SharedString};

use super::before::{lost_row, lost_summary};
use super::pending::{self, Pending};
use super::util::{model, strings, sync_model};
use super::{jobrun, open_url};
use crate::{AppWindow, ReadyState};

#[derive(Default)]
struct Ready {
    backup: Option<BackupDir>,
    /// What the backup made in this session couldn't copy.
    problems: Vec<String>,
    /// The previewed check of the backup, waiting for Start.
    check: Pending,
    /// What the last check of this backup said, and what it found.
    checked: String,
    check_problems: Vec<String>,
    /// The user's folders that aren't in the backup.
    lost: Vec<Leftover>,
    /// The newest look for them; an older one that ends later is dropped.
    lost_gen: u64,
    iso: Option<PathBuf>,
    /// Goes up when the ISO or the backup changes, so a mount or preview that
    /// was started for the one before is dropped when it is done.
    round: u64,
    usb: Option<InstallUsb>,
    /// The previewed USB step, waiting for Confirm.
    usb_step: Option<Box<dyn Step + Send>>,
    /// The previewed Reinstall from an ISO step, waiting for Confirm.
    answer_step: Option<Box<dyn Step + Send>>,
}

thread_local! {
    static STATE: RefCell<Ready> = RefCell::new(Ready::default());
}

fn with<R>(f: impl FnOnce(&mut Ready) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let links = reset_guide::links();

    let download = links.windows_download.clone();
    state.on_open_download(move || open_url(&download));
    let recovery = links.recovery_settings.clone();
    state.on_open_recovery(move || open_url(&recovery));

    let weak = ui.as_weak();
    state.on_browse_iso(move || {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Choose a Windows ISO")
                .add_filter("Disk image", &["iso"])
                .pick_file();
            let Some(path) = picked else { return };
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                set_iso(
                    &ui,
                    Some(IsoFile {
                        path,
                        size,
                        modified: None,
                    }),
                );
            });
        });
    });

    let weak = ui.as_weak();
    state.on_mount_or_start(move || {
        if let Some(ui) = weak.upgrade() {
            mount_or_start(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_check_backup(move || {
        if let Some(ui) = weak.upgrade() {
            check_preview(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_check_run(move || {
        if let Some(ui) = weak.upgrade() {
            check_run(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_check_done(move || {
        if let Some(ui) = weak.upgrade() {
            // A preview still being worked out has nowhere to show anymore.
            with(|s| s.check.begin());
            ui.global::<ReadyState>().set_check_stage(0);
        }
    });
    state.on_open_lost(move |index| {
        let path = with(|s| {
            s.lost
                .get(index as usize)
                .map(|l| l.path.display().to_string())
        });
        if let Some(path) = path {
            open_url(&path);
        }
    });

    let weak = ui.as_weak();
    state.on_usb_rescan(move || {
        if let Some(ui) = weak.upgrade() {
            find_usb(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_usb_prepare(move || {
        if let Some(ui) = weak.upgrade() {
            usb_preview(&ui, false);
        }
    });
    let weak = ui.as_weak();
    state.on_usb_remove(move || {
        if let Some(ui) = weak.upgrade() {
            usb_preview(&ui, true);
        }
    });
    let weak = ui.as_weak();
    state.on_usb_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.usb_step = None);
            let state = ui.global::<ReadyState>();
            state.set_usb_stage(0);
            state.set_usb_preview(strings(Vec::<String>::new()));
        }
    });
    let weak = ui.as_weak();
    state.on_usb_confirm(move || {
        if let Some(ui) = weak.upgrade() {
            usb_run(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_answer_prepare(move || {
        if let Some(ui) = weak.upgrade() {
            answer_preview(&ui, false);
        }
    });
    let weak = ui.as_weak();
    state.on_answer_remove(move || {
        if let Some(ui) = weak.upgrade() {
            answer_preview(&ui, true);
        }
    });
    let weak = ui.as_weak();
    state.on_answer_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.answer_step = None);
            let state = ui.global::<ReadyState>();
            state.set_answer_stage(0);
            state.set_answer_preview(strings(Vec::<String>::new()));
        }
    });
    let weak = ui.as_weak();
    state.on_answer_confirm(move || {
        if let Some(ui) = weak.upgrade() {
            answer_run(&ui);
        }
    });
}

/// A preview as lines for a card: the summary, then one line per item.
fn preview_lines(preview: &Preview) -> Vec<String> {
    std::iter::once(format!("{}:", preview.summary))
        .chain(preview.items.iter().map(|i| {
            let mark = match i.kind {
                ItemKind::Add => "+",
                ItemKind::Change => "~",
                ItemKind::Remove => "−",
                ItemKind::Warning | ItemKind::Manual => "!",
                ItemKind::Info => "·",
            };
            format!("{mark} {} — {}", i.label, i.detail)
        }))
        .collect()
}

/// The root of the backup drive, where setup can find NGplus after the
/// reinstall; `None` when the backup is on the Windows drive.
fn copy_target() -> Option<PathBuf> {
    let backup = with(|s| s.backup.clone())?;
    let drive = ngplus_core::paths::drive_of(backup.root())?;
    (!drive.eq_ignore_ascii_case(&ngplus_core::paths::windows_drive()))
        .then(|| PathBuf::from(format!("{drive}\\")))
}

fn set_answer_present(ui: &AppWindow) {
    let dir = iso_setup::answer_dir();
    let ours = AnswerState::read(&dir).ours;
    let used = iso_setup::already_used(&dir, ngplus_core::system::account_created());
    let state = ui.global::<ReadyState>();
    state.set_answer_present(ours && !used);
    state.set_answer_used(used);
}

/// Mounts the ISO if needed (read-only), builds the step and shows its
/// preview in the card. Nothing else changes yet.
fn answer_preview(ui: &AppWindow, remove: bool) {
    let state = ui.global::<ReadyState>();
    state.set_answer_removing(remove);
    state.set_answer_error(false);
    state.set_answer_message(SharedString::new());
    let copy_to = copy_target();
    let round = with(|s| s.round);
    if remove {
        // Looks on the backup drive, which can be slow to wake up.
        state.set_iso_busy(true);
        let weak = ui.as_weak();
        let backup = with(|s| s.backup.clone());
        std::thread::spawn(move || {
            let mut step = RemoveIsoSetupStep::new(copy_to);
            let result = step.preview().map(|p| (p, Box::new(step) as _));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                // Not tied to the ISO: a search may find one meanwhile.
                if with(|s| s.backup != backup) {
                    return;
                }
                ui.global::<ReadyState>().set_iso_busy(false);
                show_answer_preview(&ui, result);
            });
        });
        return;
    }
    let account = match usb::check_account_name(&state.get_usb_account()) {
        Ok(name) => name,
        Err(e) => {
            state.set_answer_error(true);
            state.set_answer_message(e.into());
            return;
        }
    };
    state.set_usb_account(account.clone().into());
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            state.set_answer_error(true);
            state.set_answer_message(e.to_string().into());
            return;
        }
    };
    let Some(iso) = with(|s| s.iso.clone()) else {
        return;
    };
    let pause = state.get_windows_encrypted() && state.get_pause_bitlocker();
    state.set_iso_busy(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Looks where it is mounted every time: it may have been ejected, and
        // its letter given to another drive.
        let result = reset_guide::mount_iso(&iso).and_then(|m| {
            if m.build.is_some_and(|b| b < 22000) {
                return Err(ngplus_core::error::Error::msg(
                    "This ISO is an older Windows. Download Windows 11 instead.",
                ));
            }
            let media = PathBuf::from(format!("{}\\", m.drive));
            let mut step = IsoSetupStep::new(media, exe, copy_to, &account).pause_bitlocker(pause);
            let preview = step.preview()?;
            Ok((m, preview, step))
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if with(|s| s.round) != round {
                return;
            }
            let state = ui.global::<ReadyState>();
            state.set_iso_busy(false);
            let result = result.map(|(m, preview, step)| {
                state.set_iso_mounted(true);
                state.set_iso_detail(mounted_detail(&m).into());
                (preview, Box::new(step) as Box<dyn Step + Send>)
            });
            show_answer_preview(&ui, result);
        });
    });
}

const MOUNTED_AS: &str = " · mounted as ";

fn mounted_detail(m: &MountedIso) -> String {
    format!("{}{MOUNTED_AS}{}", m.describe(), m.drive)
}

/// Removing the answer file can eject the ISO; the page then no longer says
/// where it is mounted.
fn forget_ejected_iso(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let detail = state.get_iso_detail();
    if let Some((what, drive)) = detail.rsplit_once(MOUNTED_AS)
        && !PathBuf::from(format!("{drive}\\")).is_dir()
    {
        state.set_iso_mounted(false);
        state.set_iso_detail(what.into());
    }
}

fn show_answer_preview(
    ui: &AppWindow,
    result: ngplus_core::error::Result<(Preview, Box<dyn Step + Send>)>,
) {
    let state = ui.global::<ReadyState>();
    match result {
        Ok((preview, step)) => {
            state.set_answer_preview(strings(preview_lines(&preview)));
            state.set_answer_stage(1);
            with(|s| s.answer_step = Some(step));
        }
        Err(e) => {
            tracing::warn!(%e, "ISO answer file preview");
            state.set_answer_error(true);
            state.set_answer_message(e.to_string().into());
        }
    }
}

fn answer_run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some(mut step) = with(|s| s.answer_step.take()) else {
        return;
    };
    let state = ui.global::<ReadyState>();
    state.set_answer_stage(2);
    jobrun::begin_busy(ui, "Preparing Windows setup");
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let log = JobLog::none();
        if let Ok(dir) = ngplus_core::paths::log_dir() {
            let _ = log.add_file(&dir.join("iso-setup.log"));
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let result = step.run(&ctx);
        // The admin helper only lives for one job.
        ngplus_core::elevate::end_session();
        if let Err(e) = &result {
            tracing::warn!(%e, "ISO answer file");
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            jobrun::end_busy(&ui);
            let state = ui.global::<ReadyState>();
            state.set_answer_stage(0);
            state.set_answer_preview(strings(Vec::<String>::new()));
            match result {
                Ok(report) => {
                    state.set_answer_error(false);
                    let mut text = report.summary;
                    for w in report.warnings {
                        text.push_str(". ");
                        text.push_str(&w);
                    }
                    state.set_answer_message(text.into());
                }
                Err(e) => {
                    state.set_answer_error(true);
                    state.set_answer_message(e.to_string().into());
                }
            }
            set_answer_present(&ui);
            forget_ejected_iso(&ui);
            // Asked for each time, as it lowers the PC's protection.
            state.set_pause_bitlocker(false);
            // It may have been paused, or turned on again.
            find_windows_bitlocker(&ui);
        });
    });
}

/// Whether BitLocker is on for the Windows drive, so the page can offer to
/// pause it.
fn find_windows_bitlocker(ui: &AppWindow) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let on = ngplus_core::system::bitlocker_blocks_setup();
        tracing::info!(on, "Windows drive BitLocker");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_windows_encrypted(on);
        });
    });
}

/// Looks for a Windows setup USB in the background.
fn find_usb(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    state.set_usb_searching(true);
    state.set_usb_message(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let drives = ngplus_core::system::list_drives().unwrap_or_default();
        let found = usb::find_install_usbs(&drives).into_iter().next();
        tracing::info!(found = ?found.as_ref().map(|u| &u.letter), "setup USB search");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<ReadyState>();
            state.set_usb_searching(false);
            set_usb(&ui, found);
        });
    });
}

fn set_usb(ui: &AppWindow, found: Option<InstallUsb>) {
    let state = ui.global::<ReadyState>();
    state.set_usb_drive(
        found
            .as_ref()
            .map(|u| u.describe())
            .unwrap_or_default()
            .into(),
    );
    state.set_usb_prepared(found.as_ref().is_some_and(|u| u.state.prepared));
    with(|s| s.usb = found);
}

/// Builds the step and shows its preview in the card; nothing changes yet.
fn usb_preview(ui: &AppWindow, remove: bool) {
    let Some(stick) = with(|s| s.usb.clone()) else {
        return;
    };
    let state = ui.global::<ReadyState>();
    state.set_usb_removing(remove);
    state.set_usb_error(false);
    state.set_usb_message(SharedString::new());
    let step: Box<dyn Step + Send> = if remove {
        Box::new(UnprepareUsbStep::new(stick.root()))
    } else {
        let account = match usb::check_account_name(&state.get_usb_account()) {
            Ok(name) => name,
            Err(e) => {
                state.set_usb_error(true);
                state.set_usb_message(e.into());
                return;
            }
        };
        state.set_usb_account(account.clone().into());
        match std::env::current_exe() {
            Ok(exe) => Box::new(PrepareUsbStep::new(stick.root(), exe, &account)),
            Err(e) => {
                state.set_usb_error(true);
                state.set_usb_message(e.to_string().into());
                return;
            }
        }
    };
    // Reads the stick, which can be slow to wake up.
    state.set_usb_stage(3);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut step = step;
        let result = step.preview();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<ReadyState>();
            // Left with "Reset Windows" opened for another backup meanwhile.
            if state.get_usb_stage() != 3 {
                return;
            }
            match result {
                Ok(preview) => {
                    state.set_usb_preview(strings(preview_lines(&preview)));
                    state.set_usb_stage(1);
                    with(|s| s.usb_step = Some(step));
                }
                Err(e) => {
                    state.set_usb_stage(0);
                    state.set_usb_error(true);
                    state.set_usb_message(e.to_string().into());
                }
            }
        });
    });
}

fn usb_run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some(mut step) = with(|s| s.usb_step.take()) else {
        return;
    };
    let state = ui.global::<ReadyState>();
    state.set_usb_stage(2);
    jobrun::begin_busy(ui, "Writing to the USB");
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let log = JobLog::none();
        if let Ok(dir) = ngplus_core::paths::log_dir() {
            let _ = log.add_file(&dir.join("usb.log"));
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let result = step.run(&ctx);
        if let Err(e) = &result {
            tracing::warn!(%e, "USB");
        }
        let drives = ngplus_core::system::list_drives().unwrap_or_default();
        let found = usb::find_install_usbs(&drives).into_iter().next();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            jobrun::end_busy(&ui);
            let state = ui.global::<ReadyState>();
            state.set_usb_stage(0);
            state.set_usb_preview(strings(Vec::<String>::new()));
            match result {
                Ok(report) => {
                    state.set_usb_error(false);
                    let mut text = report.summary;
                    for w in report.warnings {
                        text.push_str(". ");
                        text.push_str(&w);
                    }
                    state.set_usb_message(text.into());
                }
                Err(e) => {
                    state.set_usb_error(true);
                    state.set_usb_message(e.to_string().into());
                }
            }
            set_usb(&ui, found);
        });
    });
}

/// Remembers what the last backup couldn't copy, to show it before the
/// reset wipes the originals. A check of the backup before it no longer
/// counts.
pub fn set_problems(problems: Vec<String>) {
    with(|s| {
        s.problems = problems;
        s.checked = String::new();
        s.check_problems = Vec::new();
    });
}

/// "Check backup": lists the files first; nothing is read until Start.
fn check_preview(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((backup, pending)) = with(|s| Some((s.backup.clone()?, s.check.clone()))) else {
        return;
    };
    let ticket = pending.begin();
    let state = ui.global::<ReadyState>();
    state.set_check_stage(1);
    state.set_check_preparing(true);
    state.set_check_can_run(false);
    state.set_check_preview(model(Vec::new()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let shown = pending::build(&pending, ticket, "Check the backup", || {
            Ok(vec![Box::new(CheckBackup::new(backup)) as Box<dyn Step>])
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if !pending.is_newest(ticket) {
                return;
            }
            let state = ui.global::<ReadyState>();
            state.set_check_preview(shown.sections());
            state.set_check_can_run(shown.can_run);
            state.set_check_preparing(false);
        });
    });
}

fn check_run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((steps, backup)) = with(|s| Some((s.check.take(), s.backup.clone()?))) else {
        return;
    };
    if steps.is_empty() {
        return;
    }
    let log = JobLog::none();
    if let Err(e) = log.add_file(&backup.new_log_file("check")) {
        tracing::warn!(%e, "no log file for the check in the backup");
    }
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join("check.log"));
    }
    ui.global::<ReadyState>().set_check_stage(2);
    let checked = backup.clone();
    jobrun::start(
        ui,
        "ready",
        "Checking the backup",
        steps,
        log,
        move |ui, outcome| {
            let problems = outcome.problems();
            tracing::info!(
                ok = outcome.all_ok(),
                problems = problems.len(),
                "backup checked"
            );
            let summary = outcome.results.iter().flatten().find_map(|r| match r {
                StepResult::Done(report) => Some(report.summary.clone()),
                _ => None,
            });
            with(|s| {
                // A check that was stopped says nothing about the backup.
                if outcome.cancelled || s.backup.as_ref() != Some(&checked) {
                    return;
                }
                s.checked = summary
                    .map(|t| format!("Checked: {t}."))
                    .unwrap_or_default();
                s.check_problems = problems;
            });
            fill_summary(ui, &checked);
        },
    );
}

/// How many folders the page lists; it has no Add button, so the Back up
/// page is the place for the whole list.
const LOST_SHOWN: usize = 5;

/// Looks for the user's folders that aren't in `backup`, in the background.
fn find_lost(ui: &AppWindow, backup: BackupDir) {
    let gen_ = with(|s| {
        s.lost_gen += 1;
        s.lost_gen
    });
    ui.global::<ReadyState>().set_lost_busy(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let list = leftovers::Places::this_pc()
            .map(|p| {
                let kept = leftovers::kept_by(&backup);
                leftovers::find(&p, &kept, &std::sync::atomic::AtomicBool::new(false))
            })
            .unwrap_or_default();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if with(|s| s.lost_gen) == gen_ {
                show_lost(&ui, list);
            }
        });
    });
}

fn show_lost(ui: &AppWindow, list: Vec<Leftover>) {
    let state = ui.global::<ReadyState>();
    state.set_lost_busy(false);
    state.set_lost_summary(lost_summary(&list.iter().collect::<Vec<_>>()).into());
    state.set_lost_more(match list.len().saturating_sub(LOST_SHOWN) {
        0 => SharedString::new(),
        more => format!("and {more} more").into(),
    });
    let rows = list.iter().take(LOST_SHOWN).map(lost_row).collect();
    sync_model(state.get_lost(), rows, |m| state.set_lost(m));
    with(|s| s.lost = list);
}

/// Opens the page for `backup`; without one it asks to back up first.
pub fn on_enter(ui: &AppWindow, backup: Option<BackupDir>) {
    let state = ui.global::<ReadyState>();
    state.set_has_backup(backup.is_some());
    let Some(backup) = backup else {
        with(|s| s.backup = None);
        if state.get_check_stage() == 1 {
            state.set_check_stage(0);
        }
        return;
    };
    let other = with(|s| s.backup.as_ref() != Some(&backup));
    if other {
        with(|s| {
            s.checked = String::new();
            s.check_problems = Vec::new();
            s.check.begin();
        });
        if state.get_check_stage() == 1 {
            state.set_check_stage(0);
        }
        show_lost(ui, Vec::new());
    }
    fill_summary(ui, &backup);
    find_lost(ui, backup.clone());
    if other {
        start_over(ui, backup);
        return;
    }
    // The same backup as before: keep the ISO, the name and any preview,
    // and look again only for what may have changed.
    set_answer_present(ui);
    if state.get_usb_stage() == 0 {
        find_usb(ui);
    }
    if with(|s| s.iso.is_none()) {
        find_isos(ui, backup);
    }
}

fn fill_summary(ui: &AppWindow, backup: &BackupDir) {
    let state = ui.global::<ReadyState>();
    let manifest = backup.read_manifest().ok();
    let contents = manifest
        .as_ref()
        .map(|m| m.contents_summary())
        .unwrap_or_default();
    let bytes = manifest.as_ref().map(|m| m.total_bytes()).unwrap_or(0);
    let size = if bytes > 0 {
        format!(" ({})", format_bytes(bytes))
    } else {
        String::new()
    };
    state.set_summary(format!("{contents}{size}, saved to {}.", backup.root().display()).into());
    state.set_backup_drive(
        ngplus_core::paths::drive_of(backup.root())
            .unwrap_or_default()
            .into(),
    );
    state.set_exe_path(
        backup
            .root()
            .join("ngplus.exe")
            .display()
            .to_string()
            .into(),
    );
    state.set_wifi_saved(!ngplus_core::wifi::saved_files(&backup.wifi_dir()).is_empty());
    let (problems, checked) = with(|s| {
        let all: Vec<String> = s
            .problems
            .iter()
            .chain(&s.check_problems)
            .cloned()
            .collect();
        (all, s.checked.clone())
    });
    state.set_check_result(checked.into());
    const SHOWN: usize = 5;
    let mut text = problems
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if problems.len() > SHOWN {
        text.push_str(&format!(
            "\nand {} more, in the log in the backup folder",
            problems.len() - SHOWN
        ));
    }
    state.set_problems(text.into());
}

/// Clears what the page showed for another backup and looks for ISOs, a
/// setup USB and the Windows disk in the background.
fn start_over(ui: &AppWindow, backup: BackupDir) {
    let state = ui.global::<ReadyState>();
    state.set_iso_error(SharedString::new());
    state.set_disk("Finding the Windows drive…".into());
    with(|s| {
        s.backup = Some(backup.clone());
    });
    set_iso(ui, None);
    state.set_usb_stage(0);
    with(|s| s.usb_step = None);
    state.set_answer_stage(0);
    state.set_answer_removing(false);
    state.set_answer_message(SharedString::new());
    with(|s| s.answer_step = None);
    set_answer_present(ui);
    if state.get_usb_account().is_empty()
        && let Some(name) = usb::suggested_account_name()
    {
        state.set_usb_account(name.into());
    }
    find_usb(ui);
    state.set_pause_bitlocker(false);
    find_windows_bitlocker(ui);

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let disk = match reset_guide::system_disk() {
            Ok(d) => d.describe(),
            Err(e) => {
                tracing::warn!(%e, "system disk");
                format!(
                    "{} (the drive Windows is on)",
                    ngplus_core::paths::windows_drive()
                )
            }
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_disk(disk.into());
        });
    });

    state.set_backup_encrypted(false);
    let weak = ui.as_weak();
    let root = backup.root().to_path_buf();
    std::thread::spawn(move || {
        let encrypted = ngplus_core::system::bitlocker_on(&root) == Some(true);
        tracing::info!(encrypted, "backup drive BitLocker");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_backup_encrypted(encrypted);
        });
    });

    find_isos(ui, backup);
}

/// Looks for Windows ISOs on this PC's own drives in the background.
fn find_isos(ui: &AppWindow, backup: BackupDir) {
    let state = ui.global::<ReadyState>();
    if state.get_searching() {
        return;
    }
    state.set_searching(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Only local and USB drives; network drives can be slow.
        let letters: Vec<String> = ngplus_core::system::list_drives()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| matches!(d.kind, DriveKind::Local | DriveKind::Removable))
            .map(|d| d.letter)
            .collect();
        let isos = reset_guide::find_isos(Some(&backup), &letters);
        tracing::info!(found = isos.len(), "ISO search");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_searching(false);
            // Keep an ISO the user picked with Browse meanwhile.
            if with(|s| s.iso.is_none()) {
                set_iso(&ui, isos.into_iter().next());
            }
        });
    });
}

fn set_iso(ui: &AppWindow, iso: Option<IsoFile>) {
    let state = ui.global::<ReadyState>();
    // Whatever was being mounted or previewed was for the ISO before.
    with(|s| s.round += 1);
    state.set_iso_busy(false);
    if state.get_answer_stage() == 1 && !state.get_answer_removing() {
        with(|s| s.answer_step = None);
        state.set_answer_stage(0);
        state.set_answer_preview(strings(Vec::<String>::new()));
    }
    state.set_iso_mounted(false);
    state.set_iso_error(SharedString::new());
    match iso {
        Some(iso) => {
            state.set_iso_path(iso.path.display().to_string().into());
            let hint = if iso.looks_like_windows() {
                ""
            } else {
                " · the name doesn't say Windows; it's checked before setup starts"
            };
            state.set_iso_detail(format!("{}{hint}", format_bytes(iso.size)).into());
            with(|s| s.iso = Some(iso.path));
        }
        None => {
            state.set_iso_path(SharedString::new());
            state.set_iso_detail(SharedString::new());
            with(|s| s.iso = None);
        }
    }
}

/// Mounts the ISO (read-only) unless it already is, checks it is Windows 11
/// setup, then starts setup.
fn mount_or_start(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let (iso, round) = with(|s| (s.iso.clone(), s.round));
    let Some(iso) = iso else { return };
    state.set_iso_busy(true);
    state.set_iso_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| {
            let mounted = reset_guide::mount_iso(&iso)?;
            tracing::info!(iso = %iso.display(), drive = mounted.drive, setup = mounted.version, build = ?mounted.build, "ISO mounted");
            if mounted.build.is_some_and(|b| b < 22000) {
                return Ok((mounted, false));
            }
            reset_guide::start_setup(&mounted)?;
            tracing::info!("Windows setup started");
            Ok::<_, ngplus_core::error::Error>((mounted, true))
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if with(|s| s.round) != round {
                return;
            }
            let state = ui.global::<ReadyState>();
            state.set_iso_busy(false);
            match result {
                Ok((mounted, started)) => {
                    state.set_iso_mounted(true);
                    state.set_iso_detail(mounted_detail(&mounted).into());
                    if !started {
                        state.set_iso_error(
                            "This ISO is an older Windows. Download Windows 11 instead.".into(),
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!(%e, "ISO");
                    state.set_iso_error(e.to_string().into());
                }
            }
        });
    });
}
