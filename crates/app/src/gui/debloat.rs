//! "Debloat & Optimize": pick a preset (or tick things one by one), preview,
//! apply; or undo everything. Or use Talon, an outside debloater, instead.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;

use ngplus_core::backup_dir::plural;
use ngplus_core::debloat::WinAppx;
use ngplus_core::host::Host;
use ngplus_core::job::{JobLog, Step};
use ngplus_core::optimize::{self, AppStatus, OptimizeChoice, Status, TweakStatus};
use ngplus_core::profile::OptimizeConfig;
use ngplus_core::settings::{Settings, TalonSettings};
use ngplus_core::talon::{self, TalonOptions, TalonStep};
use ngplus_core::tweaks::{Preset, current_build};
use slint::{ComponentHandle, SharedString};

use super::after::{preset_at, preset_index};
use super::jobrun;
use super::pending::{self, Pending};
use super::util::model;
use crate::{AppWindow, DebloatState, OptGroup, OptRow};

#[derive(Default)]
struct Debloat {
    tweaks: Vec<TweakStatus>,
    apps: Vec<AppStatus>,
    /// Lowercase tweak IDs and package names that are ticked.
    ticked: BTreeSet<String>,
    /// The user ticked rows themselves: a new scan must not undo that.
    own_ticks: bool,
    /// The profile's choices; `None` until the page is first opened.
    cfg: Option<OptimizeConfig>,
    steps: Pending,
    scanning: bool,
    /// `Talon.exe`, once found and checked.
    talon: Option<PathBuf>,
}

thread_local! {
    static STATE: RefCell<Debloat> = RefCell::new(Debloat::default());
}

fn with<R>(f: impl FnOnce(&mut Debloat) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// The groups of settings after "Remove apps": category, title, note.
const GROUPS: [(&str, &str, &str); 3] = [
    (
        "privacy",
        "Privacy & ads",
        "On Home and Pro the lowest diagnostic data level is Required; Windows doesn't allow less.",
    ),
    (
        "ai",
        "AI features",
        "The Copilot app is in the list of apps.",
    ),
    (
        "performance",
        "Performance",
        "The power plan is left alone on laptops, to save battery.",
    ),
];

pub fn init(ui: &AppWindow) {
    let state = ui.global::<DebloatState>();

    let weak = ui.as_weak();
    state.on_set_tool(move |i| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<DebloatState>().set_tool(i);
            let mut settings = Settings::load();
            settings.talon.preferred = i == 1;
            if let Err(e) = settings.save() {
                tracing::warn!(%e, "could not save the choice of tool");
            }
        }
    });

    let weak = ui.as_weak();
    state.on_set_preset(move |i| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<DebloatState>().set_preset_index(i);
            with(|s| {
                s.own_ticks = false;
                tick_preset(s, preset_at(i));
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle(move |g, r| {
        if let Some(ui) = weak.upgrade() {
            let Some(id) = row_id(g as usize, r as usize) else {
                return;
            };
            with(|s| {
                s.own_ticks = true;
                if !s.ticked.remove(&id) {
                    s.ticked.insert(id);
                }
            });
            ui.global::<DebloatState>()
                .set_preset_index(preset_index(Preset::Custom));
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_make_preview(move || {
        if let Some(ui) = weak.upgrade() {
            let choice = with(|s| chosen(s));
            ui.global::<DebloatState>().set_talon_job(false);
            prepare(&ui, false, move || choice.steps());
        }
    });

    let weak = ui.as_weak();
    state.on_undo_all(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<DebloatState>().set_talon_job(false);
            prepare(&ui, true, optimize::undo_all_steps);
        }
    });

    state.on_talon_get(|| super::open_url(talon::PAGE));

    let weak = ui.as_weak();
    state.on_talon_browse(move || {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let Some(file) = rfd::FileDialog::new()
                .set_title("Find Talon.exe in the folder you unzipped Talon to")
                .add_filter("Talon", &["exe"])
                .pick_file()
            else {
                return;
            };
            check_talon(weak, Some(file), true);
        });
    });

    let weak = ui.as_weak();
    state.on_talon_option(move |i| {
        if let Some(ui) = weak.upgrade() {
            let state = ui.global::<DebloatState>();
            match i {
                0 => state.set_talon_look(!state.get_talon_look()),
                1 => state.set_talon_keep_xbox(!state.get_talon_keep_xbox()),
                2 => state.set_talon_remove_edge(!state.get_talon_remove_edge()),
                _ => state.set_talon_new_steps_on(!state.get_talon_new_steps_on()),
            }
            let options = talon_options(&ui);
            let mut settings = Settings::load();
            settings.talon.options = options;
            if let Err(e) = settings.save() {
                tracing::warn!(%e, "could not save Talon options");
            }
            if i == 0 {
                // Another preset of Talon's: it can have other new steps.
                let weak = ui.as_weak();
                std::thread::spawn(move || check_talon(weak, None, false));
            }
        }
    });

    let weak = ui.as_weak();
    state.on_talon_preview(move || {
        if let Some(ui) = weak.upgrade() {
            let Some(exe) = with(|s| s.talon.clone()) else {
                return;
            };
            let options = talon_options(&ui);
            ui.global::<DebloatState>().set_talon_job(true);
            prepare(&ui, false, move || {
                Ok(vec![Box::new(TalonStep::new(exe, options)) as Box<dyn Step>])
            });
        }
    });

    let weak = ui.as_weak();
    state.on_run(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_finished(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<DebloatState>().set_stage(0);
            // What was ticked by hand is done now. Tick nothing rather than
            // the preset, which has things the user chose not to change.
            with(|s| {
                if s.own_ticks {
                    s.ticked.clear();
                }
            });
            scan(&ui);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if ui.global::<DebloatState>().get_stage() != 0 {
        return;
    }
    let settings = Settings::load();
    let cfg = settings.load_profile().optimize;
    let state = ui.global::<DebloatState>();
    // Coming back to the page keeps what was picked, unless another profile
    // was chosen meanwhile.
    if with(|s| s.cfg.as_ref() != Some(&cfg)) {
        state.set_preset_index(preset_index(optimize::profile_preset(&cfg)));
        with(|s| {
            s.own_ticks = false;
            s.cfg = Some(cfg);
        });
    }
    let o = settings.talon.options;
    state.set_talon_look(o.look);
    state.set_talon_keep_xbox(o.keep_xbox);
    state.set_talon_remove_edge(o.remove_edge);
    state.set_talon_new_steps_on(o.new_steps);
    state.set_tool(settings.talon.preferred.into());
    scan(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || check_talon(weak, None, false));
}

fn talon_options(ui: &AppWindow) -> TalonOptions {
    let state = ui.global::<DebloatState>();
    TalonOptions {
        look: state.get_talon_look(),
        keep_xbox: state.get_talon_keep_xbox(),
        remove_edge: state.get_talon_remove_edge(),
        // Nothing to run without new steps, and no box to untick it.
        new_steps: state.get_talon_new_steps_on() && !state.get_talon_new_steps().is_empty(),
    }
}

/// Finds Talon (or checks the file the user picked) on a worker thread and
/// shows the result, then whether there is a newer Talon. A picked file that
/// checks out is remembered.
fn check_talon(weak: slint::Weak<AppWindow>, picked: Option<PathBuf>, remember: bool) {
    let _ = weak.upgrade_in_event_loop(|ui| ui.global::<DebloatState>().set_talon_checking(true));
    let exe = picked.or_else(|| Settings::load().talon.locate(None));
    let result = match &exe {
        Some(exe) => talon::check(exe).map_err(|e| e.to_string()),
        None => Err(Settings::load().talon.removed(None).unwrap_or_else(|| {
            format!(
                "Talon isn't in Downloads or on the Desktop. Get it, unzip it, then find Talon.exe. ({})",
                talon::PAGE
            )
        })),
    };
    if let (Ok(t), true) = (&result, remember) {
        let mut settings = Settings::load();
        settings.talon.path = Some(t.exe.display().to_string());
        if let Err(e) = settings.save() {
            tracing::warn!(%e, "could not save where Talon is");
        }
    }
    let version = result.as_ref().ok().map(|t| t.version.clone());
    let new_steps = result
        .as_ref()
        .map(|t| talon::new_steps(t, &Settings::load().talon.options).join(", "))
        .unwrap_or_default();
    let _ = weak.upgrade_in_event_loop(move |ui| {
        let state = ui.global::<DebloatState>();
        state.set_talon_checking(false);
        state.set_talon_new_steps(new_steps.into());
        match result {
            Ok(t) => {
                state.set_talon_found(true);
                state.set_talon_status(format!("{} · {}", t.describe(), t.exe.display()).into());
                with(|s| s.talon = Some(t.exe));
            }
            Err(why) => {
                state.set_talon_found(false);
                state.set_talon_status(why.into());
                with(|s| s.talon = None);
            }
        }
    });
    // Asks GitHub, so after everything else.
    let update = match (version, TalonSettings::newest()) {
        (Some(have), Some(latest)) if talon::is_newer(&latest, &have) => {
            format!("Talon {latest} is out. To use it, download it again and unzip it.")
        }
        _ => String::new(),
    };
    let _ = weak.upgrade_in_event_loop(move |ui| {
        ui.global::<DebloatState>().set_talon_update(update.into());
    });
}

/// Reads this PC (registry, power plans, services, installed apps) on a
/// worker thread. Nothing is changed.
fn scan(ui: &AppWindow) {
    if with(|s| std::mem::replace(&mut s.scanning, true)) {
        return;
    }
    let state = ui.global::<DebloatState>();
    state.set_loading(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let host = Host::real();
        let tweaks = optimize::survey_tweaks(&host, current_build());
        let apps = optimize::survey_apps(&WinAppx).map_err(|e| e.to_string());
        let can_undo = optimize::anything_to_undo();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DebloatState>();
            state.set_loading(false);
            state.set_can_undo(can_undo);
            let preset = preset_at(state.get_preset_index());
            with(|s| {
                s.scanning = false;
                s.tweaks = tweaks;
                s.apps = match apps {
                    Ok(a) => a,
                    Err(e) => {
                        state.set_error(format!("Couldn't list installed apps: {e}").into());
                        Vec::new()
                    }
                };
                if !s.own_ticks {
                    tick_preset(s, preset);
                }
            });
            render(&ui);
        });
    });
}

fn tick_preset(s: &mut Debloat, preset: Preset) {
    let cfg = s.cfg.clone().unwrap_or_default();
    let choice = OptimizeChoice::from_preset(preset, &cfg);
    s.ticked = choice
        .tweaks
        .iter()
        .chain(&choice.apps)
        .map(|id| id.to_lowercase())
        .collect();
}

fn shown_apps(s: &Debloat) -> Vec<&AppStatus> {
    s.apps.iter().filter(|a| a.installed).collect()
}

fn group_tweaks<'a>(s: &'a Debloat, category: &str) -> Vec<&'a TweakStatus> {
    s.tweaks
        .iter()
        .filter(|t| t.tweak.category == category)
        .collect()
}

/// The ID behind a row, in the same order as [`render`] builds them.
fn row_id(group: usize, row: usize) -> Option<String> {
    with(|s| match group {
        0 => shown_apps(s).get(row).map(|a| a.app.id.to_lowercase()),
        g => group_tweaks(s, GROUPS.get(g - 1)?.0)
            .get(row)
            .map(|t| t.tweak.id.to_lowercase()),
    })
}

/// What's ticked and would actually change, in catalog order.
fn chosen(s: &Debloat) -> OptimizeChoice {
    OptimizeChoice {
        tweaks: s
            .tweaks
            .iter()
            .filter(|t| matches!(t.status, Status::Change(_)))
            .filter(|t| s.ticked.contains(&t.tweak.id.to_lowercase()))
            .map(|t| t.tweak.id.clone())
            .collect(),
        apps: s
            .apps
            .iter()
            .filter(|a| a.installed && s.ticked.contains(&a.app.id.to_lowercase()))
            .map(|a| a.app.id.clone())
            .collect(),
    }
}

fn tweak_row(s: &Debloat, t: &TweakStatus) -> OptRow {
    let (detail, enabled) = match &t.status {
        Status::Change(d) => (d.clone(), true),
        Status::AlreadyOn => ("already on".to_string(), false),
        Status::Unavailable(why) => (why.clone(), false),
    };
    OptRow {
        id: t.tweak.id.as_str().into(),
        label: t.tweak.name.as_str().into(),
        detail: super::util::soft_breaks(&detail).into(),
        checked: enabled && s.ticked.contains(&t.tweak.id.to_lowercase()),
        enabled,
        admin: enabled && t.tweak.needs_admin(),
        warn: t.tweak.warning.clone().unwrap_or_default().into(),
    }
}

fn group(title: &str, rows: Vec<OptRow>, note: String) -> OptGroup {
    let ticked = rows.iter().filter(|r| r.checked).count();
    let possible = rows.iter().filter(|r| r.enabled).count();
    OptGroup {
        title: title.into(),
        count: if possible == 0 {
            "Nothing to do".into()
        } else {
            format!("{ticked} of {possible} ticked").into()
        },
        note: note.into(),
        rows: model(rows),
    }
}

fn render(ui: &AppWindow) {
    let (groups, count) = with(|s| {
        let apps: Vec<OptRow> = shown_apps(s)
            .iter()
            .map(|a| OptRow {
                id: a.app.id.as_str().into(),
                label: a.app.name.as_str().into(),
                detail: SharedString::new(),
                checked: s.ticked.contains(&a.app.id.to_lowercase()),
                enabled: true,
                admin: false,
                warn: if a.app.store_id.is_some() {
                    SharedString::new()
                } else {
                    "Not in the Store any more; undo can't bring it back.".into()
                },
            })
            .collect();
        let missing = s.apps.len() - apps.len();
        let mut note =
            "Store, App Installer, Windows Security and the Xbox parts games need are protected."
                .to_string();
        if apps.is_empty() && !s.apps.is_empty() {
            note = format!(
                "None of the {} apps on the list is installed. {note}",
                s.apps.len()
            );
        } else if missing > 0 {
            note = format!(
                "{} more on the list aren't installed. {note}",
                plural(missing, "app")
            );
        }
        let mut groups = vec![group("Remove apps", apps, note)];
        for (category, title, note) in GROUPS {
            let rows = group_tweaks(s, category)
                .into_iter()
                .map(|t| tweak_row(s, t))
                .collect();
            groups.push(group(title, rows, note.into()));
        }
        let choice = chosen(s);
        (groups, choice.tweaks.len() + choice.apps.len())
    });
    let state = ui.global::<DebloatState>();
    state.set_groups(model(groups));
    state.set_change_count(count as i32);
}

/// Builds the steps on a worker thread and shows their previews.
fn prepare(
    ui: &AppWindow,
    undoing: bool,
    build: impl FnOnce() -> ngplus_core::Result<Vec<Box<dyn Step>>> + Send + 'static,
) {
    let pending = with(|s| s.steps.clone());
    let ticket = pending.begin();
    let state = ui.global::<DebloatState>();
    state.set_undoing(undoing);
    state.set_stage(1);
    state.set_preparing(true);
    state.set_can_run(false);
    state.set_preview(model(Vec::new()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let shown = pending::build(&pending, ticket, "Debloat & Optimize", build);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if !pending.is_newest(ticket) {
                return;
            }
            let state = ui.global::<DebloatState>();
            state.set_preview(shown.sections());
            state.set_can_run(shown.can_run);
            state.set_preparing(false);
        });
    });
}

fn run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let steps = with(|s| s.steps.take());
    if steps.is_empty() {
        return;
    }
    let log = JobLog::none();
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join("optimize.log"));
    }
    let state = ui.global::<DebloatState>();
    state.set_stage(2);
    let name = if state.get_undoing() {
        "Putting things back"
    } else if state.get_talon_job() {
        "Running Talon"
    } else {
        "Optimizing"
    };
    jobrun::start(ui, "debloat", name, steps, log, |_ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "optimize finished"
        );
    });
}
