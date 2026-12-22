//! Renders the pages of the real app window to PNG files, for the README
//! and for checking the design.
//!
//! ```text
//! cargo run -p ngplus --example screenshots [output-dir] [WIDTHxHEIGHT] [dark|light] [all]
//! ```
//!
//! The defaults are `docs/screenshots`, 1200×820 and dark, with one picture
//! of each page. `all` adds the previews, running jobs and other states.
//! Pass `1024x768` to check the smallest screen NGplus supports.

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;

slint::include_modules!();

// The made-up data is shared with the tests (tests/small_screen.rs).
#[path = "../tests/demo/mod.rs"]
mod demo;

/// The pictures the README uses.
const README: [&str; 9] = [
    "home",
    "back-up",
    "reset-windows",
    "restore",
    "restore-choose",
    "debloat-optimize",
    "drivers",
    "pc-health",
    "settings",
];

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out_dir = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("docs/screenshots"));
    std::fs::create_dir_all(&out_dir)?;
    let (width, height) = match args.get(1) {
        Some(size) => size
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
            .ok_or_else(|| anyhow::anyhow!("window size {size:?} isn't WIDTHxHEIGHT"))?,
        None => (1200.0, 820.0),
    };
    let light = args.iter().any(|a| a == "light");
    let all = args.iter().any(|a| a == "all");
    let screens: Vec<_> = demo::SCREENS
        .into_iter()
        .filter(|(_, _, name)| all || README.contains(name))
        .collect();

    let ui = AppWindow::new()?;
    let theme = ui.global::<Theme>();
    theme.set_appearance(if light { 1 } else { 2 });
    theme.invoke_apply();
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
            // Each tick: save the page shown on the previous tick, then show the next one.
            if index > 0 {
                let (_, _, name) = screens[index - 1];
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
            if index == screens.len() {
                let _ = slint::quit_event_loop();
                return;
            }
            let (screen, stage, _) = screens[index];
            // Show the update button in Settings, but no notice on Home.
            let app = ui.global::<AppState>();
            app.set_update_available(screen == Screen::Settings);
            app.set_update_version("v0.99.0".into());
            demo::show(&ui, screen, stage);
            index += 1;
        },
    );

    slint::run_event_loop()?;
    Ok(())
}
