//! The Slint window and the glue between it and `ngplus-core`.
//!
//! Rule: anything slow runs on a worker thread and posts results back with
//! `upgrade_in_event_loop`. The Slint event loop is never blocked.

mod after;
mod before;
mod debloat;
mod drivers;
mod health;
mod jobrun;
mod pending;
mod ready;
mod settings;
mod util;

use std::process::ExitCode;

use std::cell::RefCell;

use ngplus_core::backup_dir::{BackupDir, Manifest, ResetStep, ago, find_backups, reset_step};
use ngplus_core::paths::format_bytes;
use ngplus_core::settings::Settings;
use slint::{ComponentHandle, SharedString};

use crate::{AppState, AppWindow, InfoRow, Screen};

thread_local! {
    /// The newest backup found on the drives, when the settings don't name
    /// one (after a reset, run from a fresh download). `None`: not looked yet.
    static FOUND: RefCell<Option<Option<BackupDir>>> = const { RefCell::new(None) };
    /// The backup Home shows; Reset Windows is about the same one.
    static HOME_BACKUP: RefCell<Option<BackupDir>> = const { RefCell::new(None) };
}

pub fn run(open: Option<&str>) -> anyhow::Result<ExitCode> {
    // One copy at a time: two copies running jobs could clash. `--open`
    // comes from an update restart (the old copy is still closing), the
    // first sign-in or the weekly check, so wait a bit longer for it.
    let wait = if open.is_some() {
        std::time::Duration::from_secs(15)
    } else {
        std::time::Duration::from_secs(1)
    };
    let Some(_lock) = ngplus_core::os::acquire(ngplus_core::os::APP_LOCK, wait) else {
        let shown = ngplus_core::os::focus_window(ngplus_core::APP_NAME);
        tracing::info!(shown, "already open; showing that window instead");
        return Ok(ExitCode::SUCCESS);
    };
    let ui = AppWindow::new()?;
    let app = ui.global::<AppState>();
    app.set_version(format!("v{}", ngplus_core::VERSION).into());
    app.on_open_url(|url| open_url(&url));
    app.on_open_path(|path| open_url(&path));
    settings::apply_appearance(&ui, Settings::load().appearance);

    jobrun::init(&ui);
    before::init(&ui);
    after::init(&ui);
    ready::init(&ui);
    debloat::init(&ui);
    drivers::init(&ui);
    health::init(&ui);
    settings::init(&ui);
    refresh_home(&ui);
    // Home's cards that need a look at the PC; each runs on a worker thread.
    find_backup(&ui);
    health::scan_for_home(&ui);
    drivers::on_enter(&ui);

    let weak = ui.as_weak();
    ui.on_screen_changed(move |screen| {
        tracing::info!(?screen, "navigate");
        let Some(ui) = weak.upgrade() else { return };
        match screen {
            Screen::Home => refresh_home(&ui),
            Screen::BeforeReset => before::on_enter(&ui),
            Screen::Ready => ready::on_enter(&ui, home_backup()),
            Screen::AfterReset => after::on_enter(&ui),
            Screen::Debloat => debloat::on_enter(&ui),
            Screen::Drivers => drivers::on_enter(&ui),
            Screen::Health => health::on_enter(&ui),
            Screen::Settings => settings::on_enter(&ui),
        }
    });

    if let Some(screen) = open.and_then(settings::screen_from_key) {
        ui.set_current_screen(screen);
    }
    // Never blocks: runs on a worker thread and stays quiet when offline.
    settings::check_at_startup(&ui);

    // The window only exists once the event loop runs, so fit it from there.
    // On a busy PC Windows may size the window a moment later, so look a few
    // times; once it fits, a check does nothing.
    for ms in [50, 400, 1500] {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
            if let Some(ui) = weak.upgrade() {
                fit_to_screen(&ui);
            }
        });
    }
    ui.run()?;
    tracing::info!("exiting");
    Ok(ExitCode::SUCCESS)
}

/// The backup Home shows, for Reset Windows.
fn home_backup() -> Option<BackupDir> {
    HOME_BACKUP.with_borrow(Clone::clone)
}

/// The window asks for more room than a small screen (1024x768, or a laptop
/// with large scaling) has; there it is made as big as the free part of the
/// screen (without the taskbar) and placed in it.
fn fit_to_screen(ui: &AppWindow) {
    let Some((x, y, w, h)) = work_area() else {
        return;
    };
    let window = ui.window();
    if window.is_maximized() || window.is_fullscreen() {
        return;
    }
    let scale = window.scale_factor();
    let size = window.size(); // physical pixels
    // Room for the title bar and frame, which the size doesn't include.
    let frame_w = (16.0 * scale) as i32;
    let frame_h = (40.0 * scale) as i32;
    let max_w = (w - frame_w).max(1) as u32;
    let max_h = (h - frame_h).max(1) as u32;
    tracing::debug!(work = ?(w, h), window = ?(size.width, size.height), scale, "screen");
    if size.width <= max_w && size.height <= max_h {
        return;
    }
    let new = slint::PhysicalSize::new(size.width.min(max_w), size.height.min(max_h));
    tracing::info!(
        from = ?(size.width, size.height),
        to = ?(new.width, new.height),
        "window made to fit the screen"
    );
    window.set_size(new);
    window.set_position(slint::PhysicalPosition::new(x + frame_w / 2, y));
}

/// The free part of the main screen (without the taskbar), in pixels.
#[cfg(windows)]
fn work_area() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: SPI_GETWORKAREA writes one RECT to the pointer it is given.
    #[allow(unsafe_code)]
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) };
    (ok != 0 && r.right > r.left && r.bottom > r.top)
        .then(|| (r.left, r.top, r.right - r.left, r.bottom - r.top))
}

#[cfg(not(windows))]
fn work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

/// Fills Home from the settings, the last backup and this PC.
pub fn refresh_home(ui: &AppWindow) {
    let settings = Settings::load();
    let app = ui.global::<AppState>();
    let profile = settings.load_profile().name;
    app.set_profile_name(profile.as_str().into());
    let last = settings
        .last_backup
        .as_deref()
        .map(BackupDir::new)
        .or_else(|| FOUND.with_borrow(|f| f.clone().flatten()))
        .and_then(|dir| dir.read_manifest().ok().map(|m| (dir, m)));
    let text = match &last {
        Some((dir, manifest)) => match manifest.updated_at() {
            Some(when) => format!("{} · {}", dir.root().display(), ago(when)),
            None => dir.root().display().to_string(),
        },
        None => "No backup yet".to_string(),
    };
    app.set_last_backup(text.into());
    fill_backup(&app, last.as_ref());

    let backed_up = last.as_ref().and_then(|(_, m)| m.updated_at());
    let restored = settings
        .last_restore
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
    let step = reset_step(backed_up, ngplus_core::system::account_created(), restored);
    let notes = [
        match backed_up {
            Some(when) => format!("Done {}", ago(when)),
            None if last.is_some() => "Done".to_string(),
            None => "Start here".to_string(),
        },
        match step {
            ResetStep::BackUp => "After the backup".to_string(),
            ResetStep::Reset => "Next".to_string(),
            ResetStep::Restore | ResetStep::Done => "Done".to_string(),
        },
        match step {
            ResetStep::Done => restored
                .map(|when| format!("Done {}", ago(when)))
                .unwrap_or_else(|| "Done".to_string()),
            ResetStep::Restore => "Next".to_string(),
            _ => "After the reset".to_string(),
        },
    ];
    app.set_reset_step(match step {
        ResetStep::BackUp => 1,
        ResetStep::Reset => 2,
        ResetStep::Restore => 3,
        ResetStep::Done => 4,
    });
    app.set_step_notes(util::strings(notes.to_vec()));
    HOME_BACKUP.with_borrow_mut(|b| *b = last.map(|(dir, _)| dir));
    fill_pc(ui);
    health::fill_home(ui);
}

/// The backup in Home's save slot.
fn fill_backup(app: &AppState, last: Option<&(BackupDir, Manifest)>) {
    let count = |n: Option<usize>| n.map_or("–".to_string(), |n| n.to_string()).into();
    let Some((dir, m)) = last else {
        app.set_backup_path(SharedString::new());
        app.set_backup_when(SharedString::new());
        for set in [
            AppState::set_backup_apps,
            AppState::set_backup_games,
            AppState::set_backup_folders,
            AppState::set_backup_settings,
        ] {
            set(app, count(None));
        }
        return;
    };
    app.set_backup_path(dir.root().display().to_string().into());
    app.set_backup_when(m.updated_at().map(ago).unwrap_or_default().into());
    app.set_backup_apps(count(m.apps));
    app.set_backup_games(count(m.games));
    app.set_backup_folders(count(Some(m.folders.len())));
    app.set_backup_settings(count(m.settings));
    let drive = ngplus_core::paths::drive_of(dir.root()).unwrap_or_default();
    let space = ngplus_core::os::disk_space(dir.root());
    let mut parts = Vec::new();
    if m.total_bytes() > 0 {
        parts.push(format!("{} backup", format_bytes(m.total_bytes())));
    }
    if let Some((free, _)) = space {
        parts.push(format!("{} free on {drive}", format_bytes(free)));
    }
    if parts.is_empty() {
        parts.push(dir.root().display().to_string());
    }
    app.set_backup_size(parts.join(" · ").into());
    app.set_backup_drive_used(used(space));
}

/// How full a drive is (0..1), or -1 when unknown.
fn used(space: Option<(u64, u64)>) -> f32 {
    match space {
        Some((free, total)) if total > 0 => 1.0 - free as f32 / total as f32,
        _ => -1.0,
    }
}

/// Home's This PC card: Windows, the hardware once it's detected, the
/// profile and the Windows drive.
pub fn fill_pc(ui: &AppWindow) {
    let app = ui.global::<AppState>();
    let row = |label: &str, value: String| InfoRow {
        label: label.into(),
        value: value.into(),
    };
    let mut rows = Vec::new();
    let windows = ngplus_core::system::windows_version();
    let name = windows.name.trim_start_matches("Windows ").trim();
    if !name.is_empty() {
        rows.push(row(
            "Windows",
            format!("{name} {}", windows.display_version)
                .trim()
                .to_string(),
        ));
    }
    if let Some(hw) = drivers::hardware() {
        if let Some(gpu) = hw.gpus.first() {
            rows.push(row("Graphics", gpu.name.clone()));
        }
        if !hw.cpu.is_empty() {
            rows.push(row("Processor", tidy_cpu(&hw.cpu)));
        }
    }
    rows.push(row("Profile", app.get_profile_name().to_string()));
    app.set_pc_rows(util::model(rows));

    let drive = ngplus_core::paths::windows_drive();
    let space = ngplus_core::os::disk_space(std::path::Path::new(&format!("{drive}\\")));
    app.set_disk_text(match space {
        Some((free, total)) => format!(
            "{drive} {} free of {}",
            format_bytes(free),
            format_bytes(total)
        )
        .into(),
        None => SharedString::new(),
    });
    app.set_disk_used(used(space));
}

/// "AMD Ryzen 7 7800X3D 8-Core Processor" without the (R) and (TM) marks
/// and doubled spaces Windows reports.
fn tidy_cpu(name: &str) -> String {
    name.replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Looks for a backup on the drives when the settings don't name one, then
/// fills Home again. Runs once, on a worker thread.
fn find_backup(ui: &AppWindow) {
    if Settings::load().last_backup.is_some() || FOUND.with_borrow(Option::is_some) {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let newest = find_backups().into_iter().next().map(|f| f.dir);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            FOUND.with_borrow_mut(|f| *f = Some(newest));
            refresh_home(&ui);
            // Reset Windows said "no backup" until now.
            if ui.get_current_screen() == Screen::Ready {
                ready::on_enter(&ui, home_backup());
            }
        });
    });
}

/// Opens a web link or a folder with the default program.
pub fn open_url(target: &str) {
    if target.is_empty() {
        return;
    }
    tracing::info!(target, "open");
    if let Err(e) = open::that_detached(target) {
        tracing::warn!(%e, target, "could not open");
    }
}
