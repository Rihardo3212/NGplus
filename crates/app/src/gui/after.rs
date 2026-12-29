//! "Restore": find the backup, choose what to restore, preview, restore.

use std::cell::RefCell;
use std::path::PathBuf;

use ngplus_core::apps::{ManualApp, SavedApps};
use ngplus_core::backup_dir::{BackupDir, FoundBackup, Manifest, ago, find_backups, plural};
use ngplus_core::folders::{Conflict, SavedFolder};
use ngplus_core::job::{JobLog, StepResult};
use ngplus_core::optimize::OptimizeChoice;
use ngplus_core::paths::format_bytes;
use ngplus_core::plan::{self, Part, RestoreOptions};
use ngplus_core::profile::Profile;
use ngplus_core::saves::SavesRestore;
use ngplus_core::settings::Settings;
use ngplus_core::tweaks::{Preset, SettingsRestore};
use slint::{ComponentHandle, SharedString};

use super::pending::{self, Pending};
use super::util::{card, model, strings, sync_model};
use super::{jobrun, refresh_home};
use crate::{AfterState, AppWindow, BackupRow, CheckRow, Screen};

const CARDS: [(Part, &str); 9] = [
    (Part::Apps, "Reinstall apps"),
    (Part::Saves, "Restore game saves"),
    (Part::Folders, "Restore folders"),
    (Part::Settings, "Apply settings"),
    (Part::Extras, "Restore app settings"),
    (Part::Drivers, "Driver suggestions"),
    (Part::Debloat, "Debloat & optimize"),
    (Part::Snapshot, "Take a health snapshot"),
    // Last, so hiding it (no Windows.old) leaves the other indexes alone.
    (Part::OldWindows, "Remove the old Windows"),
];

/// The profile picked in Settings: (file, built-in name).
type ProfileChoice = (Option<String>, Option<String>);

fn profile_choice(settings: &Settings) -> ProfileChoice {
    (
        settings.profile_path.clone(),
        settings.profile_builtin.clone(),
    )
}

/// What the picked backup holds, read once. Every tick draws the page
/// again, and the backup may be on a USB drive that has to wake up.
#[derive(Default)]
struct Contents {
    saves: bool,
    /// Games installed on other drives; `None` when nothing was remembered.
    library_games: Option<usize>,
    /// How many settings the backup and the profile turn on.
    settings: usize,
    /// Apps whose own settings it holds.
    extras: Vec<String>,
    /// How many Wi-Fi networks it holds.
    networks: usize,
}

struct After {
    backups: Vec<FoundBackup>,
    selected: Option<usize>,
    contents: Contents,
    /// Bumped on every pick, so a slower, older one is ignored.
    pick_gen: u32,
    /// The profile picked in Settings when the backup was read.
    profile_choice: ProfileChoice,
    saved: Option<Result<SavedApps, String>>,
    app_checked: Vec<bool>,
    checked: [bool; CARDS.len()],
    /// `C:\Windows.old`, when it holds an old Windows.
    windows_old: Option<std::path::PathBuf>,
    profile: Profile,
    steps: Pending,
    searching: bool,
    folders: Vec<SavedFolder>,
    folder_checked: Vec<bool>,
    keep_both: bool,
    /// winget IDs that failed in the last restore.
    retry: Vec<String>,
    /// `Talon.exe`, once found and checked.
    talon: Option<PathBuf>,
    /// "Use Talon instead" (never ticked by itself).
    talon_on: bool,
}

thread_local! {
    static STATE: RefCell<After> = RefCell::new(After {
        backups: Vec::new(),
        selected: None,
        contents: Contents::default(),
        pick_gen: 0,
        profile_choice: (None, None),
        saved: None,
        app_checked: Vec::new(),
        // Removing the old Windows is never ticked by itself.
        checked: [true, true, true, true, true, true, true, true, false],
        windows_old: None,
        profile: Profile::built_in_default(),
        steps: Pending::default(),
        searching: false,
        folders: Vec::new(),
        folder_checked: Vec::new(),
        keep_both: false,
        retry: Vec::new(),
        talon: None,
        talon_on: false,
    });
}

fn with<R>(f: impl FnOnce(&mut After) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<AfterState>();
    state.set_presets(strings(["Light", "Recommended", "Like Talon", "Custom"]));

    let weak = ui.as_weak();
    state.on_retry(move || {
        if let Some(ui) = weak.upgrade() {
            retry_preview(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_search(move || {
        if let Some(ui) = weak.upgrade() {
            search(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_browse(move || {
        if let Some(ui) = weak.upgrade() {
            browse(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_pick(move |i| {
        if let Some(ui) = weak.upgrade() {
            pick(&ui, i as usize);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_category(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.checked.get_mut(i as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_app(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.app_checked.get_mut(i as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_set_all_apps(move |on| {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.app_checked.iter_mut().for_each(|c| *c = on));
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_set_preset(move |i| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<AfterState>().set_preset_index(i);
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_folder(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.folder_checked.get_mut(i as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_keep_both(move || {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.keep_both = !s.keep_both);
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_talon(move || {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.talon_on = !s.talon_on && s.talon.is_some());
            ui.global::<AfterState>().set_talon_on(with(|s| s.talon_on));
            render(&ui);
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_browse_talon(move || {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let Some(file) = rfd::FileDialog::new()
                .set_title("Find Talon.exe in the folder you unzipped Talon to")
                .add_filter("Talon", &["exe"])
                .pick_file()
            else {
                return;
            };
            check_talon(weak, Some(file), None);
        });
    });

    let storage = ngplus_core::reset_guide::links().storage_settings;
    state.on_open_storage(move || super::open_url(&storage));

    state.on_open_manual_list(move || {
        let path = with(|s| {
            s.selected
                .and_then(|i| s.backups.get(i))
                .map(|f| f.dir.manual_txt())
        });
        if let Some(path) = path.filter(|p| p.is_file()) {
            super::open_url(&path.to_string_lossy());
        }
    });

    let weak = ui.as_weak();
    state.on_make_preview(move || {
        if let Some(ui) = weak.upgrade() {
            make_preview(&ui);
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
            ui.global::<AfterState>().set_stage(0);
            ui.set_current_screen(Screen::Home);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if ui.global::<AfterState>().get_stage() != 0 {
        return;
    }
    // Coming back keeps the picked backup with its profile and ticks, unless
    // another profile was picked in Settings meanwhile.
    let settings = Settings::load();
    match with(|s| s.selected.map(|i| (i, s.profile_choice.clone()))) {
        Some((i, choice)) if choice != profile_choice(&settings) => pick(ui, i),
        Some(_) => {}
        None => {
            let profile = settings.load_profile();
            let preset = ngplus_core::optimize::profile_preset(&profile.optimize);
            with(|s| s.profile = profile);
            ui.global::<AfterState>()
                .set_preset_index(preset_index(preset));
        }
    }
    let old = ngplus_core::old_windows::find();
    ui.global::<AfterState>().set_windows_old(
        old.as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
            .into(),
    );
    with(|s| s.windows_old = old);
    search(ui);
}

fn backup_row(found: &FoundBackup) -> BackupRow {
    let m: &Manifest = &found.manifest;
    BackupRow {
        path: found.dir.root().display().to_string().into(),
        summary: format!(
            "{} · {}",
            m.contents_summary(),
            ngplus_core::paths::format_bytes(m.total_bytes())
        )
        .into(),
        when: m
            .updated_at()
            .map(|w| format!("Backed up {}", ago(w)))
            .unwrap_or_default()
            .into(),
        pc: format!("from {}", m.pc_name).into(),
    }
}

fn search(ui: &AppWindow) {
    if with(|s| std::mem::replace(&mut s.searching, true)) {
        return;
    }
    let state = ui.global::<AfterState>();
    state.set_searching(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let found = find_backups();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<AfterState>();
            state.set_searching(false);
            let keep = with(|s| {
                s.searching = false;
                // Keep a folder the user browsed to, even if it's not at a drive root.
                let mut list = found;
                for old in &s.backups {
                    if !list.iter().any(|f| f.dir == old.dir) {
                        list.push(old.clone());
                    }
                }
                s.backups = list;
                s.backups.iter().map(backup_row).collect::<Vec<_>>()
            });
            state.set_backups(model(keep));
            let count = with(|s| s.backups.len());
            if count > 0 && state.get_backup_index() < 0 {
                pick(&ui, 0);
            }
        });
    });
}

fn browse(ui: &AppWindow) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose your NewGamePlus backup folder")
            .pick_folder()
        else {
            return;
        };
        let candidates = [folder.clone(), folder.join(ngplus_core::backup_dir::FOLDER)];
        let found = candidates.into_iter().find_map(|root| {
            let dir = BackupDir::new(root);
            dir.read_manifest()
                .ok()
                .map(|manifest| FoundBackup { dir, manifest })
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<AfterState>();
            match found {
                Some(f) => {
                    let index = with(|s| {
                        if let Some(i) = s.backups.iter().position(|b| b.dir == f.dir) {
                            i
                        } else {
                            s.backups.push(f);
                            s.backups.len() - 1
                        }
                    });
                    let rows = with(|s| s.backups.iter().map(backup_row).collect::<Vec<_>>());
                    state.set_backups(model(rows));
                    state.set_error(SharedString::new());
                    pick(&ui, index);
                }
                None => state.set_error(
                    format!(
                        "{} is not a NGplus backup (there's no manifest.toml in it).",
                        folder.display()
                    )
                    .into(),
                ),
            }
        });
    });
}

/// Selects a backup and reads what's in it on a worker thread.
fn pick(ui: &AppWindow, index: usize) {
    let Some((found, gen_)) = with(|s| {
        let found = s.backups.get(index).cloned()?;
        s.pick_gen += 1;
        Some((found, s.pick_gen))
    }) else {
        return;
    };
    let state = ui.global::<AfterState>();
    state.set_backup_index(index as i32);
    state.set_opening(true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let settings = Settings::load();
        // A fresh Windows has no profile picked yet: use the backup's.
        let (profile, from_backup) = settings.restore_profile(&found.dir);
        let mut ids = SettingsRestore::wanted_ids(&found.dir, &profile.tweaks.enable);
        ids.iter_mut().for_each(|id| *id = id.to_lowercase());
        ids.sort();
        ids.dedup();
        let picked = Picked {
            index,
            choice: profile_choice(&settings),
            profile,
            from_backup,
            saved: ngplus_core::apps::read_saved(&found.dir).map_err(|e| e.to_string()),
            folders: ngplus_core::folders::read_saved(&found.dir)
                .map(|f| f.folders)
                .unwrap_or_default(),
            contents: Contents {
                saves: SavesRestore::has_saves(&found.dir),
                library_games: ngplus_core::launchers::read_saved(&found.dir)
                    .ok()
                    .filter(|l| !l.is_empty())
                    .map(|l| l.game_count()),
                settings: ids.len(),
                extras: ngplus_core::extras::saved(&found.dir)
                    .into_iter()
                    .map(|e| e.folder.name)
                    .collect(),
                networks: ngplus_core::wifi::saved_files(&found.dir.wifi_dir()).len(),
            },
            found,
        };
        let root = picked.found.dir.root().to_path_buf();
        let talon_weak = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if with(|s| s.pick_gen) == gen_ {
                show_picked(&ui, picked);
            }
        });
        check_talon(talon_weak, None, Some(root));
    });
}

/// What [`pick`] read.
struct Picked {
    index: usize,
    choice: ProfileChoice,
    profile: Profile,
    from_backup: bool,
    saved: Result<SavedApps, String>,
    folders: Vec<SavedFolder>,
    contents: Contents,
    found: FoundBackup,
}

fn show_picked(ui: &AppWindow, picked: Picked) {
    let Picked {
        index,
        choice,
        profile,
        from_backup,
        saved,
        folders,
        contents,
        found,
    } = picked;
    let state = ui.global::<AfterState>();
    state.set_opening(false);
    let when = found
        .manifest
        .updated_at()
        .map(|w| format!(" · backed up {}", ago(w)))
        .unwrap_or_default();
    let profile_note = if from_backup {
        format!(" · {} profile from the backup", profile.name)
    } else {
        String::new()
    };
    let preset = ngplus_core::optimize::profile_preset(&profile.optimize);
    with(|s| {
        s.profile = profile;
        s.profile_choice = choice;
        s.contents = contents;
    });
    state.set_preset_index(preset_index(preset));
    state.set_source(format!("From {}{when}{profile_note}", found.dir.root().display()).into());
    with(|s| {
        s.app_checked = match &saved {
            Ok(apps) => {
                let skip: Vec<String> = s
                    .profile
                    .apps
                    .skip
                    .iter()
                    .map(|x| x.to_lowercase())
                    .collect();
                apps.apps
                    .iter()
                    .map(|a| !skip.contains(&a.id.to_lowercase()))
                    .collect()
            }
            Err(_) => Vec::new(),
        };
        s.saved = Some(saved);
        s.selected = Some(index);
        s.folders = folders;
        s.folder_checked = vec![true; s.folders.len()];
    });
    render(ui);
}

/// Finds Talon (the picked file, the one remembered, or one in the backup
/// folder, Downloads or the Desktop) on a worker thread and shows it.
fn check_talon(weak: slint::Weak<AppWindow>, picked: Option<PathBuf>, backup: Option<PathBuf>) {
    let remember = picked.is_some();
    let exe = picked.or_else(|| Settings::load().talon.locate(backup.as_deref()));
    let result = match exe {
        Some(exe) => Some(ngplus_core::talon::check(&exe).map_err(|e| e.to_string())),
        None => Settings::load().talon.removed(backup.as_deref()).map(Err),
    };
    if let Some(Ok(t)) = &result
        && remember
    {
        let mut settings = Settings::load();
        settings.talon.path = Some(t.exe.display().to_string());
        if let Err(e) = settings.save() {
            tracing::warn!(%e, "could not save where Talon is");
        }
    }
    let _ = weak.upgrade_in_event_loop(move |ui| {
        let state = ui.global::<AfterState>();
        let status = match result {
            Some(Ok(t)) => {
                let text = format!(
                    "{} in {}. It takes the place of NGplus's own preset and runs first, so the apps and settings from your backup have the last word. Its options are on the Debloat & Optimize page.",
                    t.describe(),
                    t.dir().display()
                );
                with(|s| s.talon = Some(t.exe));
                text
            }
            Some(Err(why)) => {
                with(|s| s.talon = None);
                why
            }
            None => {
                with(|s| s.talon = None);
                "Talon is an outside debloater NGplus can run here. To use it, unzip it into Downloads or the backup folder, or find Talon.exe.".into()
            }
        };
        with(|s| s.talon_on &= s.talon.is_some());
        state.set_talon_found(with(|s| s.talon.is_some()));
        state.set_talon_on(with(|s| s.talon_on));
        state.set_talon_status(status.into());
    });
}

/// "Resident Evil 4", "Spotifast · 0.17.1" (see [`ManualApp::shown_version`]).
fn manual_label(app: &ManualApp) -> SharedString {
    match app.shown_version() {
        Some(v) => format!("{} · {v}", app.name).into(),
        None => app.name.as_str().into(),
    }
}

fn render(ui: &AppWindow) {
    let state = ui.global::<AfterState>();
    let preset = preset_at(state.get_preset_index());
    let (cards, apps, manual, folders, keep_both) = with(|s| {
        let mut cards = Vec::new();
        for (i, (part, title)) in CARDS.iter().enumerate() {
            if *part == Part::OldWindows && s.windows_old.is_none() {
                continue;
            }
            let mut c = card(part.key(), title, part.available(), s.checked[i]);
            c.note = SharedString::new();
            if *part == Part::OldWindows
                && let Some(old) = &s.windows_old
            {
                c.note = format!(
                    "{} · your previous Windows. Removed with Windows' Disk Cleanup after everything else is back, and only if nothing failed.",
                    old.display()
                )
                .into();
                if s.checked[i] {
                    c.warn = "Can't be undone. Leave it unticked to keep it a while longer; Windows removes it by itself after 10 days.".into();
                }
            }
            if *part == Part::Apps {
                match &s.saved {
                    Some(Ok(saved)) => {
                        let chosen = s.app_checked.iter().filter(|c| **c).count();
                        c.count = format!("{chosen} of {}", saved.apps.len()).into();
                        let extra = s.profile.apps.extra.len();
                        c.note = if extra > 0 {
                            format!("Plus {extra} from your profile. Untick apps on the right to skip them.")
                        } else {
                            "Untick apps on the right to skip them.".to_string()
                        }
                        .into();
                        if !saved.manual.is_empty() {
                            c.warn = format!(
                                "{} can't be installed automatically; they're listed under Apps, to install yourself.",
                                saved.manual.len()
                            )
                            .into();
                        }
                    }
                    Some(Err(_)) => {
                        c.error = "This backup has no app list.".into();
                        c.checked = false;
                    }
                    None => {}
                }
            }
            if *part == Part::Saves
                && let Some(found) = s.selected.and_then(|i| s.backups.get(i))
            {
                let saves = s.contents.saves;
                if saves {
                    let games = found.manifest.games.unwrap_or(0);
                    c.count = plural(games, "game").into();
                    c.note = format!(
                        "{} · put back where each game expects them, by Ludusavi",
                        format_bytes(found.manifest.saves_bytes.unwrap_or(0))
                    )
                    .into();
                }
                if let Some(count) = s.contents.library_games {
                    let text = format!(
                        "{} installed on other drives: Epic re-linked, steps for Steam and GOG",
                        plural(count, "game")
                    );
                    c.note = if saves {
                        format!("{} · {text}", c.note).into()
                    } else {
                        text.into()
                    };
                }
                if !saves && s.contents.library_games.is_none() {
                    c.error = "This backup has no game saves.".into();
                    c.checked = false;
                }
            }
            if s.selected.is_some() {
                if *part == Part::Folders {
                    folders_card(&mut c, s);
                }
                if *part == Part::Settings {
                    settings_card(&mut c, s);
                }
                if *part == Part::Extras {
                    extras_card(&mut c, s);
                }
                if *part == Part::Drivers {
                    c.note = "Installs the NVIDIA app or Intel Driver & Support Assistant when they fit this PC, and lists the right driver pages at the end.".into();
                }
                if *part == Part::Debloat {
                    debloat_card(&mut c, s, preset);
                }
            }
            cards.push(c);
        }
        let apps: Vec<CheckRow> = match &s.saved {
            Some(Ok(saved)) => saved
                .apps
                .iter()
                .zip(&s.app_checked)
                .map(|(a, checked)| CheckRow {
                    id: a.id.as_str().into(),
                    label: a.name.as_str().into(),
                    detail: a.id.as_str().into(),
                    checked: *checked,
                    enabled: true,
                    warn: false,
                })
                .collect(),
            _ => Vec::new(),
        };
        let manual: Vec<SharedString> = match &s.saved {
            Some(Ok(saved)) => saved.manual.iter().map(manual_label).collect(),
            _ => Vec::new(),
        };
        let folders: Vec<CheckRow> = s
            .folders
            .iter()
            .zip(&s.folder_checked)
            .map(|(f, checked)| CheckRow {
                id: f.name.as_str().into(),
                label: f.name.as_str().into(),
                detail: format!("{} · {}", format_bytes(f.bytes), plural(f.files, "file")).into(),
                checked: *checked,
                enabled: true,
                warn: false,
            })
            .collect();
        (cards, apps, manual, folders, s.keep_both)
    });
    // Update in place, so ticking an app doesn't scroll the page back up.
    sync_model(state.get_categories(), cards, |m| state.set_categories(m));
    sync_model(state.get_apps(), apps, |m| state.set_apps(m));
    sync_model(state.get_manual_apps(), manual, |m| {
        state.set_manual_apps(m)
    });
    sync_model(state.get_folders(), folders, |m| state.set_folders(m));
    state.set_keep_both(keep_both);
}

fn folders_card(c: &mut crate::CategoryCard, s: &After) {
    if s.folders.is_empty() {
        c.error = "This backup has no folders.".into();
        c.checked = false;
        return;
    }
    let chosen: Vec<&SavedFolder> = s
        .folders
        .iter()
        .zip(&s.folder_checked)
        .filter(|(_, c)| **c)
        .map(|(f, _)| f)
        .collect();
    c.count = format!("{} of {}", chosen.len(), s.folders.len()).into();
    let bytes: u64 = chosen.iter().map(|f| f.bytes).sum();
    let what = if s.keep_both {
        "files already there and different are kept, renamed"
    } else {
        "files already there are left alone"
    };
    c.note = format!("{} · put back where they were; {what}", format_bytes(bytes)).into();
}

fn settings_card(c: &mut crate::CategoryCard, s: &After) {
    if s.contents.settings == 0 {
        c.error = "No settings to apply from this backup or your profile.".into();
        c.checked = false;
        return;
    }
    c.count = plural(s.contents.settings, "setting").into();
    c.note = "Only the ones not on yet are changed. Each one can be undone.".into();
}

fn extras_card(c: &mut crate::CategoryCard, s: &After) {
    let (apps, networks) = (&s.contents.extras, s.contents.networks);
    if apps.is_empty() && networks == 0 {
        c.error = "This backup has no app settings.".into();
        c.checked = false;
        return;
    }
    let mut parts = Vec::new();
    if !apps.is_empty() {
        c.count = plural(apps.len(), "app").into();
        parts.push(format!(
            "{}. A file that is already there is kept, renamed.",
            apps.join(", ")
        ));
    }
    if networks > 0 {
        parts.push(format!(
            "{} added first, so this PC is online.",
            plural(networks, "Wi-Fi network")
        ));
    }
    c.note = parts.join(" ").into();
}

/// Preset picker position (Light, Recommended, Like Talon, Custom) to a preset.
pub fn preset_at(index: i32) -> Preset {
    match index {
        0 => Preset::Light,
        2 => Preset::Talon,
        3 => Preset::Custom,
        _ => Preset::Recommended,
    }
}

pub fn preset_index(preset: Preset) -> i32 {
    match preset {
        Preset::Light => 0,
        Preset::Recommended => 1,
        Preset::Talon => 2,
        Preset::Custom => 3,
    }
}

fn debloat_card(c: &mut crate::CategoryCard, s: &After, preset: Preset) {
    if s.talon_on {
        c.count = "Talon".into();
        c.note = "Talon does this part. A restore point is made first; that is the only way back."
            .into();
        return;
    }
    let choice = OptimizeChoice::from_preset(preset, &s.profile.optimize);
    c.count = plural(choice.tweaks.len() + choice.apps.len(), "change").into();
    c.note = format!(
        "{} and {} to remove. A restore point is made first; everything can be undone from Debloat & Optimize.",
        plural(choice.tweaks.len(), "setting"),
        plural(choice.apps.len(), "app")
    )
    .into();
    if preset == Preset::Custom {
        c.warn = "Custom here uses Recommended plus your profile. To pick one by one, use Debloat & Optimize from Home.".into();
    }
}

fn options(s: &After, preset: Preset) -> Option<RestoreOptions> {
    let found = s.backups.get(s.selected?)?;
    let parts: Vec<Part> = CARDS
        .iter()
        .enumerate()
        .filter(|(i, (part, _))| part.available() && s.checked[*i])
        .map(|(_, (part, _))| *part)
        .filter(|p| *p != Part::Apps || matches!(s.saved, Some(Ok(_))))
        .filter(|p| *p != Part::Saves || s.contents.saves || s.contents.library_games.is_some())
        .filter(|p| *p != Part::Folders || s.folder_checked.iter().any(|c| *c))
        .filter(|p| *p != Part::Extras || !s.contents.extras.is_empty() || s.contents.networks > 0)
        .filter(|p| *p != Part::OldWindows || s.windows_old.is_some())
        .collect();
    let skip_apps = match &s.saved {
        Some(Ok(saved)) => saved
            .apps
            .iter()
            .zip(&s.app_checked)
            .filter(|(_, c)| !**c)
            .map(|(a, _)| a.id.clone())
            .collect(),
        _ => Vec::new(),
    };
    let mut opts = RestoreOptions::new(found.dir.clone(), s.profile.clone(), parts);
    opts.skip_apps = skip_apps;
    opts.skip_folders = s
        .folders
        .iter()
        .zip(&s.folder_checked)
        .filter(|(_, c)| !**c)
        .map(|(f, _)| f.name.clone())
        .collect();
    opts.conflict = if s.keep_both {
        Conflict::KeepBoth
    } else {
        Conflict::Skip
    };
    opts.optimize = Some(OptimizeChoice::from_preset(preset, &s.profile.optimize));
    if s.talon_on
        && let Some(exe) = &s.talon
    {
        opts.talon = Some((exe.clone(), Settings::load().talon.options));
    }
    Some(opts)
}

fn make_preview(ui: &AppWindow) {
    let preset = preset_at(ui.global::<AfterState>().get_preset_index());
    let Some(opts) = with(|s| options(s, preset)) else {
        return;
    };
    prepare(ui, "Restore", move || plan::restore_steps(&opts));
}

/// Builds the steps on a worker thread and shows their previews.
fn prepare(
    ui: &AppWindow,
    name: &'static str,
    steps: impl FnOnce() -> ngplus_core::Result<Vec<Box<dyn ngplus_core::job::Step>>> + Send + 'static,
) {
    let pending = with(|s| s.steps.clone());
    let ticket = pending.begin();
    let state = ui.global::<AfterState>();
    state.set_stage(2);
    state.set_preparing(true);
    state.set_can_run(false);
    state.set_preview(model(Vec::new()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let shown = pending::build(&pending, ticket, name, steps);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if !pending.is_newest(ticket) {
                return;
            }
            let state = ui.global::<AfterState>();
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
    let Some((steps, backup)) = with(|s| {
        let backup = s.backups.get(s.selected?)?.dir.clone();
        Some((s.steps.take(), backup))
    }) else {
        return;
    };
    if steps.is_empty() {
        return;
    }
    let log = JobLog::none();
    if let Err(e) = log.add_file(&backup.new_log_file("restore")) {
        tracing::warn!(%e, "no restore log file in backup");
    }
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join("restore.log"));
    }
    ui.global::<AfterState>().set_stage(3);
    ui.global::<AfterState>().set_retry_count(0);
    jobrun::start(ui, "after", "Restoring", steps, log, |ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "restore finished"
        );
        // For Home's "Your reset": a restore that ran to the end (some apps
        // may still need a retry) finishes the reset.
        if !outcome.cancelled {
            let mut settings = Settings::load();
            settings.last_restore = Some(chrono::Local::now().to_rfc3339());
            if let Err(e) = settings.save() {
                tracing::warn!(%e, "could not save when the restore finished");
            }
        }
        let retry: Vec<String> = outcome
            .results
            .iter()
            .flatten()
            .filter_map(|r| match r {
                StepResult::Done(report) => Some(report.retry.iter().cloned()),
                _ => None,
            })
            .flatten()
            .collect();
        ui.global::<AfterState>()
            .set_retry_count(i32::try_from(retry.len()).unwrap_or(i32::MAX));
        with(|s| s.retry = retry);
        refresh_home(ui);
    });
}

/// "Retry failed apps": a preview of installing just those apps again. The
/// usual "Start restore" button then runs it.
fn retry_preview(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((backup, profile, ids)) = with(|s| {
        let backup = s.backups.get(s.selected?)?.dir.clone();
        (!s.retry.is_empty()).then(|| (backup, s.profile.clone(), s.retry.clone()))
    }) else {
        return;
    };
    prepare(ui, "Retry failed apps", move || {
        let step = plan::retry_apps_step(&backup, &profile, &ids)?;
        Ok(vec![Box::new(step) as Box<dyn ngplus_core::job::Step>])
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_labels_leave_out_unknown_versions() {
        let app = |name: &str, version: &str| ManualApp {
            name: name.into(),
            version: version.into(),
        };
        assert_eq!(
            manual_label(&app("Spotifast", "0.17.1")),
            "Spotifast · 0.17.1"
        );
        assert_eq!(
            manual_label(&app("Resident Evil 4", "Unknown")),
            "Resident Evil 4"
        );
        assert_eq!(
            manual_label(&app("SimLab VR Studio 16 16.0.9", "16.0.9")),
            "SimLab VR Studio 16 16.0.9"
        );
        assert_eq!(manual_label(&app("Thing", "")), "Thing");
    }
}
