//! "Ready to reset": shown after a backup. Helps reinstall Windows (ISO,
//! Reset this PC or USB) without doing it for the user.

use std::cell::RefCell;
use std::path::PathBuf;

use ngplus_core::backup_dir::BackupDir;
use ngplus_core::iso_setup::{self, AnswerState, IsoSetupStep, RemoveIsoSetupStep};
use ngplus_core::job::{ItemKind, JobLog, Preview, Step, StepContext};
use ngplus_core::paths::format_bytes;
use ngplus_core::reset_guide::{self, IsoFile, MountedIso};
use ngplus_core::system::DriveKind;
use ngplus_core::usb::{self, InstallUsb, PrepareUsbStep, UnprepareUsbStep};
use slint::{ComponentHandle, SharedString};

use super::open_url;
use super::util::strings;
use crate::{AppWindow, ReadyState};

#[derive(Default)]
struct Ready {
    backup: Option<BackupDir>,
    iso: Option<PathBuf>,
    mounted: Option<MountedIso>,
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

/// The root of the backup drive, where setup can find NewGame+ after the
/// reinstall; `None` when the backup is on the Windows drive.
fn copy_target() -> Option<PathBuf> {
    let backup = with(|s| s.backup.clone())?;
    let drive = ngplus_core::paths::drive_of(backup.root())?;
    (!drive.eq_ignore_ascii_case(&ngplus_core::paths::windows_drive()))
        .then(|| PathBuf::from(format!("{drive}\\")))
}

fn set_answer_present(ui: &AppWindow) {
    ui.global::<ReadyState>()
        .set_answer_present(AnswerState::read(&iso_setup::answer_dir()).ours);
}

/// Mounts the ISO if needed (read-only), builds the step and shows its
/// preview in the card. Nothing else changes yet.
fn answer_preview(ui: &AppWindow, remove: bool) {
    let state = ui.global::<ReadyState>();
    state.set_answer_removing(remove);
    state.set_answer_error(false);
    state.set_answer_message(SharedString::new());
    let copy_to = copy_target();
    if remove {
        let mut step = RemoveIsoSetupStep::new(copy_to);
        show_answer_preview(ui, step.preview().map(|p| (p, Box::new(step) as _)));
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
    let (iso, mounted) = with(|s| (s.iso.clone(), s.mounted.clone()));
    let Some(iso) = iso else { return };
    state.set_iso_busy(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mounted = match mounted {
            Some(m) => Ok(m),
            None => reset_guide::mount_iso(&iso),
        };
        let result = mounted.and_then(|m| {
            if m.build.is_some_and(|b| b < 22000) {
                return Err(ngplus_core::error::Error::msg(
                    "This ISO is an older Windows. Download Windows 11 instead.",
                ));
            }
            let media = PathBuf::from(format!("{}\\", m.drive));
            let mut step = IsoSetupStep::new(media, exe, copy_to, &account);
            let preview = step.preview()?;
            Ok((m, preview, step))
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<ReadyState>();
            state.set_iso_busy(false);
            let result = result.map(|(m, preview, step)| {
                state.set_iso_mounted(true);
                state.set_iso_detail(format!("{} · mounted as {}", m.describe(), m.drive).into());
                with(|s| s.mounted = Some(m));
                (preview, Box::new(step) as Box<dyn Step + Send>)
            });
            show_answer_preview(&ui, result);
        });
    });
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
    let Some(mut step) = with(|s| s.answer_step.take()) else {
        return;
    };
    let state = ui.global::<ReadyState>();
    state.set_answer_stage(2);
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
    let mut step: Box<dyn Step + Send> = if remove {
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
    match step.preview() {
        Ok(preview) => {
            state.set_usb_preview(strings(preview_lines(&preview)));
            state.set_usb_stage(1);
            with(|s| s.usb_step = Some(step));
        }
        Err(e) => {
            state.set_usb_error(true);
            state.set_usb_message(e.to_string().into());
        }
    }
}

fn usb_run(ui: &AppWindow) {
    let Some(mut step) = with(|s| s.usb_step.take()) else {
        return;
    };
    let state = ui.global::<ReadyState>();
    state.set_usb_stage(2);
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

/// Fills the screen for a finished backup and looks for ISOs and the
/// Windows disk in the background.
pub fn enter(ui: &AppWindow, backup: BackupDir) {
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
    state.set_iso_error(SharedString::new());
    state.set_iso_busy(false);
    state.set_disk("Finding the Windows drive…".into());
    with(|s| {
        s.backup = Some(backup.clone());
        s.iso = None;
        s.mounted = None;
    });
    set_iso(ui, None);
    state.set_searching(true);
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
            with(|s| {
                s.iso = Some(iso.path);
                s.mounted = None;
            });
        }
        None => {
            state.set_iso_path(SharedString::new());
            state.set_iso_detail(SharedString::new());
            with(|s| {
                s.iso = None;
                s.mounted = None;
            });
        }
    }
}

/// First click: mounts the ISO (read-only), checks it is Windows 11 setup,
/// then starts setup. Later clicks start setup again.
fn mount_or_start(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let (iso, mounted) = with(|s| (s.iso.clone(), s.mounted.clone()));
    let Some(iso) = iso else { return };
    state.set_iso_busy(true);
    state.set_iso_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| {
            let mounted = match mounted {
                Some(m) => m,
                None => reset_guide::mount_iso(&iso)?,
            };
            tracing::info!(iso = %iso.display(), drive = mounted.drive, setup = mounted.version, build = ?mounted.build, "ISO mounted");
            if mounted.build.is_some_and(|b| b < 22000) {
                return Ok((mounted, false));
            }
            reset_guide::start_setup(&mounted)?;
            tracing::info!("Windows setup started");
            Ok::<_, ngplus_core::error::Error>((mounted, true))
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<ReadyState>();
            state.set_iso_busy(false);
            match result {
                Ok((mounted, started)) => {
                    state.set_iso_mounted(true);
                    state.set_iso_detail(
                        format!("{} · mounted as {}", mounted.describe(), mounted.drive).into(),
                    );
                    if !started {
                        state.set_iso_error(
                            "This ISO is an older Windows. Download Windows 11 instead.".into(),
                        );
                    }
                    with(|s| s.mounted = Some(mounted));
                }
                Err(e) => {
                    tracing::warn!(%e, "ISO");
                    state.set_iso_error(e.to_string().into());
                }
            }
        });
    });
}
