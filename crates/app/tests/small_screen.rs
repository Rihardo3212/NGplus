//! Checks that no screen is wider than the window on small screens, down to
//! 1024×768 (README, phase 11), using Slint's headless testing backend.
//!
//! A screen whose minimum width is more than the room next to the sidebar
//! runs past the window's right edge instead of wrapping (found in a Hyper-V
//! VM at 1024 px on the Back up page).

use std::time::Duration;

use slint::{ComponentHandle, LogicalSize, ModelRc, SharedString, VecModel};

slint::include_modules!();

mod demo;

/// The longest texts the app really shows in places that used to stay on one line.
fn long_texts(ui: &AppWindow) {
    let before = ui.global::<BeforeState>();
    before.set_target(r"Saved to E:\NewGamePlus · updates the backup from 2 days ago".into());
    before.set_backup_path(r"E:\NewGamePlus".into());
    before.set_drive_names(ModelRc::new(VecModel::from(vec![SharedString::from(
        "E: Games Library (USB) · 1.8 TB · 812 GB free",
    )])));
    let after = ui.global::<AfterState>();
    after.set_backups(ModelRc::new(VecModel::from(vec![BackupRow {
        path: r"D:\Backups\Old gaming PC before the reset\NewGamePlus".into(),
        summary: "34 apps, 12 games, 3 folders, 4 settings · 21.6 GB".into(),
        when: "Backed up 2 days ago".into(),
        pc: "from DESKTOP-GAMING-2024".into(),
    }])));
}

#[test]
fn every_screen_fits_small_windows() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    demo::fill(&ui);
    long_texts(&ui);
    ui.global::<AppState>().set_update_version("v0.99.0".into());

    // 1024 px is the smallest supported; the rest check each layout switch.
    let mut too_wide = Vec::new();
    for width in [1024.0, 1079.0, 1080.0, 1199.0, 1200.0, 1240.0, 1440.0] {
        ui.window().set_size(LogicalSize::new(width, 768.0));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
        for (screen, stage, name) in demo::SCREENS {
            // With and without the update notice on Home and Settings.
            for update in [false, true] {
                ui.global::<AppState>().set_update_available(update);
                demo::show(&ui, screen, stage);
                // `changed` handlers run on the next event-loop tick.
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(16));
                let (min, room) = (ui.get_page_min_width(), ui.get_page_width());
                if min > room {
                    too_wide.push(format!(
                        "{name} at {width} px: needs {min} px, has {room} px"
                    ));
                }
            }
        }
    }
    assert!(
        too_wide.is_empty(),
        "screens wider than the window:\n{}",
        too_wide.join("\n")
    );
}
