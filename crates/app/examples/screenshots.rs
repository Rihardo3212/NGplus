//! Renders every screen of the real app window to PNG files, for the README
//! and for checking layouts against the mockups in `design/`.
//!
//! ```text
//! cargo run -p ngplus --example screenshots [output-dir] [WIDTHxHEIGHT]
//! ```
//!
//! The default output folder is `docs/screenshots`, and the default window
//! size 1200×820. Pass `1024x768` to check the smallest screen NewGame+
//! supports.

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;

slint::include_modules!();

// The made-up data is shared with the tests (tests/small_screen.rs).
#[path = "../tests/demo/mod.rs"]
mod demo;

/// (screen, file name, stage of the Before or After screen)
const SCREENS: [(Screen, &str, i32); 9] = [
    (Screen::Home, "home", 0),
    (Screen::BeforeReset, "before-reset", 0),
    (Screen::BeforeReset, "ready-to-reset", 3),
    (Screen::AfterReset, "after-reset", 0),
    (Screen::AfterReset, "after-reset-choose", 1),
    (Screen::Debloat, "debloat-optimize", 0),
    (Screen::Drivers, "drivers", 0),
    (Screen::Health, "pc-health", 0),
    (Screen::Settings, "settings", 0),
];

fn main() -> anyhow::Result<()> {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("docs/screenshots"));
    std::fs::create_dir_all(&out_dir)?;
    let (width, height) = match std::env::args().nth(2) {
        Some(size) => size
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
            .ok_or_else(|| anyhow::anyhow!("window size {size:?} isn't WIDTHxHEIGHT"))?,
        None => (1200.0, 820.0),
    };

    let ui = AppWindow::new()?;
    ui.global::<AppState>()
        .set_version(format!("v{}", ngplus_core::VERSION).into());
    demo::fill(&ui);
    ui.window().set_size(slint::LogicalSize::new(width, height));
    ui.show()?;

    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let mut index = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(600),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            // Each tick: save the screen shown on the previous tick, then show the next one.
            if index > 0 {
                let (_, name, _) = SCREENS[index - 1];
                let path = out_dir.join(format!("{name}.png"));
                match ui.window().take_snapshot() {
                    Ok(buffer) => {
                        let image = image::RgbaImage::from_raw(
                            buffer.width(),
                            buffer.height(),
                            buffer.as_bytes().to_vec(),
                        )
                        .expect("snapshot buffer has the right size");
                        image.save(&path).expect("failed to save screenshot");
                        println!("saved {}", path.display());
                    }
                    Err(e) => eprintln!("snapshot failed: {e}"),
                }
            }
            if index == SCREENS.len() {
                let _ = slint::quit_event_loop();
                return;
            }
            let (screen, _, stage) = SCREENS[index];
            // Switch away first, so the screen is rebuilt for the new stage.
            ui.set_current_screen(Screen::Home);
            let stage_of = |s: Screen| if screen == s { stage } else { 0 };
            ui.global::<BeforeState>()
                .set_stage(stage_of(Screen::BeforeReset));
            ui.global::<AfterState>()
                .set_stage(stage_of(Screen::AfterReset));
            // Show the Settings update button, but no banner on Home.
            let app = ui.global::<AppState>();
            app.set_update_available(screen == Screen::Settings);
            app.set_update_version("v0.14.0".into());
            ui.set_current_screen(screen);
            index += 1;
        },
    );

    slint::run_event_loop()?;
    Ok(())
}
