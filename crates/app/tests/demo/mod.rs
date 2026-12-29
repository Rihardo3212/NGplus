//! Made-up example data for every screen, used by the screenshots example
//! and by the tests. None of it comes from the PC running them.

use slint::ComponentHandle;

use super::*;

/// Every page in every state worth looking at: (screen, stage, file name).
/// For Reset Windows the "stage" is the way: 0 ISO, 1 Reset this PC, 2 USB;
/// then the ISO with the answer file: 3 its preview, 4 in place; then the
/// check of the backup: 5 its preview, 6 done.
pub const SCREENS: [(Screen, i32, &str); 24] = [
    (Screen::Home, 0, "home"),
    (Screen::BeforeReset, 0, "back-up"),
    (Screen::BeforeReset, 1, "back-up-preview"),
    (Screen::BeforeReset, 2, "back-up-running"),
    (Screen::Ready, 0, "reset-windows"),
    (Screen::Ready, 1, "reset-this-pc"),
    (Screen::Ready, 2, "reset-usb"),
    (Screen::Ready, 3, "reset-iso-preview"),
    (Screen::Ready, 4, "reset-iso-ready"),
    (Screen::Ready, 5, "reset-check-preview"),
    (Screen::Ready, 6, "reset-check-done"),
    (Screen::AfterReset, 0, "restore"),
    (Screen::AfterReset, 1, "restore-choose"),
    (Screen::AfterReset, 2, "restore-preview"),
    (Screen::AfterReset, 3, "restore-done"),
    (Screen::Debloat, 0, "debloat-optimize"),
    // Not a stage: the first page with Talon chosen.
    (Screen::Debloat, TALON, "debloat-talon"),
    (Screen::Debloat, 1, "debloat-preview"),
    (Screen::Debloat, 2, "debloat-running"),
    (Screen::Drivers, 0, "drivers"),
    (Screen::Health, 0, "pc-health"),
    (Screen::Health, 1, "pc-health-preview"),
    (Screen::Health, 2, "pc-health-done"),
    (Screen::Settings, 0, "settings"),
];

/// Debloat & Optimize with Talon chosen (see [`SCREENS`]).
const TALON: i32 = 9;

/// Opens a page at a stage of [`SCREENS`], with a job that fits.
pub fn show(ui: &AppWindow, screen: Screen, stage: i32) {
    // Switch away first, so the page is rebuilt for the new stage.
    ui.set_current_screen(if screen == Screen::Home {
        Screen::Settings
    } else {
        Screen::Home
    });
    let stage_of = |s: Screen| if screen == s { stage } else { 0 };
    ui.global::<BeforeState>()
        .set_stage(stage_of(Screen::BeforeReset));
    let ready = ui.global::<ReadyState>();
    let way = stage_of(Screen::Ready);
    ready.set_way(if way < 3 { way } else { 0 });
    ready.set_answer_stage(if way == 3 { 1 } else { 0 });
    ready.set_answer_present(way == 4);
    ready.set_check_stage((way - 4).max(0));
    ui.global::<AfterState>()
        .set_stage(stage_of(Screen::AfterReset));
    let talon = stage_of(Screen::Debloat) == TALON;
    ui.global::<DebloatState>().set_tool(talon.into());
    ui.global::<DebloatState>()
        .set_stage(if talon { 0 } else { stage_of(Screen::Debloat) });
    ui.global::<HealthState>()
        .set_stage(stage_of(Screen::Health));
    match (screen, stage) {
        (Screen::BeforeReset, 2) => job(ui, "before", "Backing up", true),
        (Screen::Ready, 6) => job(ui, "ready", "Checking the backup", false),
        (Screen::Debloat, 2) => job(ui, "debloat", "Optimizing", true),
        (Screen::AfterReset, 3) => job(ui, "after", "Restoring", false),
        (Screen::Health, 2) => job(ui, "health", "Clean up", false),
        _ => ui.global::<JobState>().set_running(false),
    }
    ui.set_current_screen(screen);
}

/// A made-up job, halfway or finished.
fn job(ui: &AppWindow, owner: &str, title: &str, running: bool) {
    let model = |rows: Vec<StepRow>| slint::ModelRc::new(slint::VecModel::from(rows));
    let text = |rows: &[&str]| {
        slint::ModelRc::new(slint::VecModel::from(
            rows.iter()
                .map(|r| slint::SharedString::from(*r))
                .collect::<Vec<_>>(),
        ))
    };
    let step = |title: &str, status: &str, detail: &str, progress: f32| StepRow {
        title: title.into(),
        status: status.into(),
        detail: detail.into(),
        progress,
    };
    let job = ui.global::<JobState>();
    job.set_owner(owner.into());
    job.set_title(title.into());
    job.set_running(running);
    job.set_finished(!running);
    job.set_steps(model(if running {
        vec![
            step("Save the app list", "done", "34 apps", 1.0),
            step(
                "Save game saves",
                "running",
                "Hades II · 1.9 GB of 3.4 GB",
                0.56,
            ),
            step("Copy folders", "pending", "", 0.0),
            step("Save settings", "pending", "", 0.0),
        ]
    } else {
        vec![
            step("Reinstall apps", "done", "31 installed, 1 failed", 1.0),
            step("Restore game saves", "done", "12 games", 1.0),
            step("Restore folders", "done", "9412 files", 1.0),
            step("Apply settings", "skipped", "", 0.0),
        ]
    }));
    job.set_overall(if running { 0.42 } else { 1.0 });
    job.set_eta(if running {
        "about 6 min left".into()
    } else {
        "Took 18 min 4 s".into()
    });
    job.set_summary(if running {
        "".into()
    } else {
        "Finished, with one problem.".into()
    });
    job.set_log(text(&[
        "20:14:02  Save the app list: 34 apps",
        "20:14:03  Elden Ring: 28 files",
        "20:14:09  Celeste: 6 files",
        "20:14:10  Hades II: 212 files",
    ]));
    job.set_warnings(text(if running {
        &[]
    } else {
        &["Example App: the installer stopped with code 1603."]
    }));
    job.set_manual(slint::ModelRc::new(slint::VecModel::from(if running {
        Vec::new()
    } else {
        vec![
            ManualRow {
                name: "Example Studio 16".into(),
                detail: "Not in winget. Download it from the maker.".into(),
                url: "https://example.com".into(),
            },
            ManualRow {
                name: "NVIDIA app".into(),
                detail: "Graphics driver for the GeForce RTX 4070".into(),
                url: "https://example.com".into(),
            },
        ]
    })));
    job.set_reboot_needed(!running);
}

/// Fills the screens with made-up example data, so the screenshots show
/// something useful.
pub fn fill(ui: &AppWindow) {
    use slint::{ModelRc, SharedString, VecModel};
    fn m<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
        ModelRc::new(VecModel::from(v))
    }
    fn s(v: &[&str]) -> ModelRc<SharedString> {
        m(v.iter().map(|x| SharedString::from(*x)).collect())
    }
    fn card(key: &str, title: &str, available: bool) -> CategoryCard {
        CategoryCard {
            key: key.into(),
            title: title.into(),
            available,
            checked: true,
            ..Default::default()
        }
    }

    let app = ui.global::<AppState>();
    app.set_last_backup(r"E:\NewGamePlus · 2 days ago".into());
    app.set_reset_step(2);
    app.set_step_notes(s(&["Done 2 days ago", "Next", "After the reset"]));
    app.set_backup_path(r"E:\NewGamePlus".into());
    app.set_backup_when("2 days ago".into());
    app.set_backup_apps("34".into());
    app.set_backup_games("12".into());
    app.set_backup_folders("3".into());
    app.set_backup_settings("4".into());
    app.set_backup_size("21.6 GB backup · 812 GB free on E:".into());
    app.set_backup_drive_used(0.56);
    app.set_has_snapshot(true);
    app.set_health_count(6);
    let finding = |label: &str, detail: &str, action: &str, group, row| HomeItem {
        label: label.into(),
        detail: detail.into(),
        action: action.into(),
        group,
        row,
        opens: false,
    };
    app.set_new_items(m(vec![
        finding(
            "Example Launcher",
            "HKCU Run · starts with Windows",
            "Disable",
            0,
            0,
        ),
        finding(
            "Example Updater Service",
            "Automatic · running",
            "Set to Manual",
            1,
            0,
        ),
        finding(
            "ExampleUpdateTask",
            "Scheduled task · \\ExampleUpdateTask",
            "Disable",
            2,
            0,
        ),
        finding(
            "Example Chat",
            "Example Corp · 2.4.1",
            "Open uninstaller",
            3,
            0,
        ),
    ]));
    let info = |label: &str, value: &str| InfoRow {
        label: label.into(),
        value: value.into(),
    };
    app.set_pc_rows(m(vec![
        info("Windows", "11 Pro 25H2"),
        info("Graphics", "NVIDIA GeForce RTX 4070"),
        info("Processor", "Intel Core i5-14600K"),
        info("Motherboard", "MSI PRO Z790-A"),
    ]));
    app.set_disk_text("C: 612 GB free of 931 GB".into());
    app.set_disk_used(0.34);

    let before = ui.global::<BeforeState>();
    before.set_drive_names(s(&["E: · Games · 812 GB free of 1.8 TB"]));
    before.set_drive_index(0);
    before.set_drive_used(0.56);
    before.set_can_run(true);
    before.set_target(r"Saved to E:\NewGamePlus".into());
    let mut apps = card("apps", "Apps", true);
    apps.count = "34 found".into();
    apps.chips = s(&["Steam", "Discord", "Firefox"]);
    apps.more = "+31".into();
    apps.note = "32 via winget".into();
    apps.warn = "2 need a manual install".into();
    let mut saves = card("saves", "Game saves", true);
    saves.count = "12 found".into();
    saves.chips = s(&["Elden Ring", "Hades II", "Celeste"]);
    saves.more = "+9".into();
    saves.note = "3.4 GB · found by Ludusavi".into();
    let mut folders = card("folders", "Folders", true);
    folders.count = "3 chosen".into();
    folders.note = "18.2 GB · 9412 files".into();
    let mut settings = card("settings", "Settings", true);
    settings.count = "4 found".into();
    settings.chips = s(&["Dark mode", "File extensions"]);
    settings.more = "+2".into();
    settings.note = "Turned on again after the reset, plus 1 from your profile".into();
    let mut extras = card("app-settings", "App settings", true);
    extras.count = "4 found".into();
    extras.chips = s(&["Sticky Notes", "OBS Studio", "Notepad++"]);
    extras.more = "+1".into();
    extras.can_open = true;
    extras.note =
        "Notes and settings of apps. Wi-Fi passwords are not saved unless you tick them in the list."
            .into();
    before.set_categories(m(vec![apps, saves, folders, settings, extras]));
    let lost = |label: &str, detail: &str, note: &str, can_add: bool| LostRow {
        label: label.into(),
        detail: detail.into(),
        note: note.into(),
        name: label.into(),
        can_add,
    };
    let not_saved = vec![
        lost("Videos", "38.2 GB · 214 files", "", true),
        lost("Downloads", "9.6 GB · 341 files", "", true),
        lost(
            "Saved Games",
            "7.8 MB · 15 files",
            "Saves Ludusavi knows are already under Game saves",
            true,
        ),
        lost(r"Files in C:\", "2.1 MB · 3 files", "", false),
    ];
    before.set_lost(m(not_saved.clone()));
    before.set_lost_summary("47.8 GB · 573 files".into());
    let row = |label: &str, detail: &str| CheckRow {
        id: label.into(),
        label: label.into(),
        detail: detail.into(),
        checked: true,
        enabled: true,
        warn: false,
    };
    before.set_folders(m(vec![
        row("Documents", "4.1 GB · 3210 files"),
        row("Pictures", "12.6 GB · 5980 files"),
        row("Projects", "1.5 GB · 222 files"),
    ]));
    before.set_total(r"Everything goes to E:\NewGamePlus".into());
    before.set_can_continue(true);
    let pv = |label: &str, detail: &str, kind: &str, admin: bool| PreviewRow {
        label: label.into(),
        detail: detail.into(),
        kind: kind.into(),
        admin,
    };
    let section = |title: &str, summary: &str, rows: Vec<PreviewRow>| PreviewSection {
        title: title.into(),
        summary: summary.into(),
        rows: m(rows),
        error: SharedString::new(),
    };
    before.set_preview(m(vec![
        section(
            "Backup drive",
            "Check before you back up",
            vec![pv(
                "E: is encrypted",
                "Save its BitLocker recovery key somewhere else, or the backup can't be opened after the reset.",
                "warning",
                false,
            )],
        ),
        section(
            "Apps",
            "Saves a list of 34 apps",
            vec![
                pv("Steam", "Valve.Steam", "add", false),
                pv("Discord", "Discord.Discord", "add", false),
                pv("Firefox", "Mozilla.Firefox", "add", false),
                pv("Example Studio 16", "Not in winget: install it yourself later", "manual", false),
            ],
        ),
        section(
            "Game saves",
            "12 games, 3.4 GB",
            vec![
                pv("Elden Ring", "28 files · 412 MB", "add", false),
                pv("Hades II", "212 files · 38 MB", "add", false),
            ],
        ),
    ]));

    let ready = ui.global::<ReadyState>();
    ready.set_has_backup(true);
    ready.set_summary(
        r"34 apps, 12 games, 3 folders, 4 settings (21.6 GB), saved to E:\NewGamePlus.".into(),
    );
    ready.set_backup_drive("E:".into());
    ready.set_lost(m(not_saved));
    ready.set_lost_summary("47.8 GB · 573 files".into());
    ready.set_check_can_run(true);
    ready.set_check_preview(m(vec![section(
        "Check the backup",
        "Reads 9830 files · 21.6 GB",
        vec![
            pv("Documents", "3210 files · 4.1 GB", "info", false),
            pv("Pictures", "5980 files · 12.6 GB", "info", false),
            pv("Game saves", "412 files · 3.4 GB", "info", false),
            pv(
                "None of your files are changed",
                "every file is read back from the backup drive and compared with the one on this PC",
                "info",
                false,
            ),
        ],
    )]));
    ready.set_exe_path(r"E:\NewGamePlus\ngplus.exe".into());
    ready.set_iso_path(r"E:\ISO\Win11_24H2_English_x64.iso".into());
    ready.set_iso_detail("5.4 GB".into());
    ready.set_disk("C: · Example NVMe SSD · 954 GB".into());
    ready.set_usb_drive("F: ESD-USB · 28.9 GB".into());
    ready.set_usb_account("Alex".into());
    // As IsoSetupStep words it.
    ready.set_answer_preview(s(&[
        r"Reinstall Windows from D:\ without the Microsoft account:",
        r"+ C:\WINDOWS\Panther\Unattend\Unattend.xml — the new Windows skips the Microsoft account, license and privacy screens",
        r#"+ Local account "Alex" — made by setup with no password and signed in to once by itself; add a password afterwards in Settings → Accounts → Sign-in options"#,
        r"+ E:\NewGamePlus-setup\ngplus.exe — copied to the new desktop during setup; opens Restore at the first sign-in",
        r"+ Start D:\setup.exe /Unattend:C:\WINDOWS\Panther\Unattend\Unattend.xml — setup only reads the answer file when it is started this way; it then installs Windows fresh instead of upgrading. Setup asks for admin permission itself",
        r#"! In setup: language and keyboard, then "I don't have a product key" — if it asks for the edition, pick Windows 11 Pro (what this PC has now): Windows normally activates again by itself"#,
        r"! Where to install: pick Disk 0 Partition 3 (930.6 GB), where Windows is now (C:) — don't delete or format anything. Your user folders are moved to C:\Windows.old\Users, not deleted",
    ]));

    let after = ui.global::<AfterState>();
    after.set_can_run(true);
    after.set_retry_count(1);
    after.set_preview(m(vec![section(
        "Reinstall apps",
        "Installs 2 apps with winget",
        vec![
            pv("Steam", "Valve.Steam", "add", true),
            pv("Discord", "Discord.Discord", "add", false),
        ],
    )]));
    after.set_backups(m(vec![BackupRow {
        path: r"E:\NewGamePlus".into(),
        summary: "34 apps (2 manual) · 12 games (3.4 GB)".into(),
        when: "2 days ago".into(),
        pc: "GAMING-PC · Windows 11 24H2".into(),
    }]));
    after.set_backup_index(0);
    after.set_source(r"From E:\NewGamePlus · backed up 2 days ago".into());
    let after_card = |key: &str, title: &str, count: &str, note: &str| {
        let mut c = card(key, title, true);
        c.count = count.into();
        c.note = note.into();
        c
    };
    after.set_categories(m(vec![
        after_card(
            "apps",
            "Reinstall apps",
            "32 of 34",
            "Untick apps on the right to skip them.",
        ),
        after_card(
            "saves",
            "Restore game saves",
            "12 games",
            "3.4 GB · put back where each game expects them, by Ludusavi",
        ),
        after_card(
            "folders",
            "Restore folders",
            "3 of 3",
            "18.2 GB · put back where they were; files already there are left alone",
        ),
        after_card(
            "settings",
            "Apply settings",
            "5 settings",
            "Only the ones not on yet are changed. Each one can be undone.",
        ),
        after_card(
            "app-settings",
            "Restore app settings",
            "4 apps",
            "Sticky Notes, OBS Studio, Notepad++, Windows Terminal. A file that is already there is kept, renamed.",
        ),
        after_card(
            "drivers",
            "Driver suggestions",
            "",
            "Links to the right driver pages for this PC, listed at the end. Nothing is installed.",
        ),
        after_card(
            "debloat",
            "Debloat & optimize",
            "19 changes",
            "8 settings and 11 apps to remove. A restore point is made first; everything can be undone from Debloat & Optimize.",
        ),
    ]));
    after.set_folders(m(vec![
        row("Documents", "4.1 GB · 3210 files"),
        row("Pictures", "12.6 GB · 5980 files"),
        row("Projects", "1.5 GB · 222 files"),
    ]));
    let apps = ["Steam", "Discord", "Firefox", "7-Zip", "VLC media player"];
    after.set_apps(m(apps.iter().map(|a| row(a, "")).collect()));
    after.set_presets(s(&["Light", "Recommended", "Like Talon", "Custom"]));

    let opt = |label: &str, detail: &str, checked: bool, admin: bool| OptRow {
        id: label.into(),
        label: label.into(),
        detail: detail.into(),
        checked,
        enabled: !detail.starts_with("already") && !detail.starts_with("left"),
        admin,
        warn: SharedString::new(),
    };
    let group = |title: &str, count: &str, note: &str, rows: Vec<OptRow>| OptGroup {
        title: title.into(),
        count: count.into(),
        note: note.into(),
        rows: m(rows),
    };
    let debloat = ui.global::<DebloatState>();
    debloat.set_can_run(true);
    debloat.set_preview(m(vec![
        section(
            "Restore point",
            "Made first, so Windows can go back to now",
            vec![pv("System restore point", "\"Before NGplus\"", "add", true)],
        ),
        section(
            "Remove apps",
            "Removes 2 apps",
            vec![
                pv("Microsoft News", "Microsoft.BingNews", "remove", false),
                pv("Clipchamp", "Clipchamp.Clipchamp", "remove", false),
            ],
        ),
        section(
            "Change settings",
            "Changes 1 setting",
            vec![pv(
                "Turn off the advertising ID",
                "DisabledByGroupPolicy not set → 1",
                "change",
                true,
            )],
        ),
    ]));
    debloat.set_groups(m(vec![
        group(
            "Remove apps",
            "6 of 7 ticked",
            "Store, App Installer, Windows Security and the Xbox parts games need are protected.",
            vec![
                opt("Microsoft News", "", true, false),
                OptRow {
                    warn: "Not in the Store any more; undo can't bring it back.".into(),
                    ..opt("Solitaire Collection", "", true, false)
                },
                opt("Clipchamp", "", true, false),
                opt("Feedback Hub", "", true, false),
                opt("Copilot", "", true, false),
                opt("Microsoft To Do", "", true, false),
                opt("Outlook (new)", "", false, false),
            ],
        ),
        group(
            "Privacy & ads",
            "4 of 5 ticked",
            "On Home and Pro the lowest diagnostic data level is Required; Windows doesn't allow less.",
            vec![
                opt("Turn off the advertising ID", "DisabledByGroupPolicy not set → 1", true, true),
                opt("No tailored experiences", "already on", false, false),
                opt("No web results in Search", "ConnectedSearchUseWeb not set → 0", true, true),
                opt("Required diagnostic data only", "AllowTelemetry not set → 1", true, true),
                opt("Turn off the telemetry service", "DiagTrack: Automatic → Disabled", false, true),
                opt("No tips and suggestions", "SubscribedContent-338389Enabled 1 → 0", false, false),
            ],
        ),
        group(
            "AI features",
            "1 of 4 ticked",
            "The Copilot app is in the list of apps.",
            vec![
                opt("Turn off Recall snapshots", "DisableAIDataAnalysis not set → 1", true, false),
                opt("No Click to Do", "DisableClickToDo not set → 1", false, true),
                opt("No AI in Notepad", "DisableAIFeatures not set → 1", false, true),
                opt("AI service only when needed", "WSAIFabricSvc: Automatic → Manual", false, true),
            ],
        ),
        group(
            "Performance",
            "1 of 2 ticked",
            "The power plan is left alone on laptops, to save battery.",
            vec![
                opt("High performance power plan", "Balanced → High performance", true, false),
                opt("No apps in the background", "LetAppsRunInBackground not set → 2", false, true),
            ],
        ),
    ]));
    debloat.set_change_count(11);
    debloat.set_talon_found(true);
    debloat.set_talon_status(
        "Talon 2026.9.26.18 · C:\\Users\\you\\Downloads\\Talon\\Talon.exe".into(),
    );
    debloat.set_talon_update(
        "Talon 2026.12.20.19 is out. To use it, download it again and unzip it.".into(),
    );
    debloat.set_talon_new_steps("Remove Clippy".into());

    let drivers = ui.global::<DriversState>();
    let hw = |label: &str, value: &str| HwRow {
        label: label.into(),
        value: value.into(),
    };
    drivers.set_hardware(m(vec![
        hw(
            "Graphics",
            "NVIDIA GeForce RTX 4070 · driver from 2026-10-01",
        ),
        hw("Processor", "Intel Core i5-14600K"),
        hw("Motherboard", "MSI PRO Z790-A"),
    ]));
    let sug = |component: &str, title: &str, device: &str, detail: &str, urgent: bool| DriverRow {
        component: component.into(),
        title: title.into(),
        device: device.into(),
        detail: detail.into(),
        url: SharedString::new(),
        urgent,
        app: match title {
            "NVIDIA app" => "XP8CLZL93F5Z4P".into(),
            "Intel Driver & Support Assistant" => "Intel.IntelDriverAndSupportAssistant".into(),
            _ => SharedString::new(),
        },
    };
    drivers.set_suggestions(m(vec![
        sug(
            "First",
            "Windows Update",
            "",
            "Run it first and install everything, including optional driver updates. It handles most drivers on its own.",
            false,
        ),
        sug(
            "Graphics",
            "NVIDIA app",
            "NVIDIA GeForce RTX 4070",
            "Installs the latest GeForce driver and keeps it up to date.",
            false,
        ),
        sug(
            "Chipset",
            "Intel Driver & Support Assistant",
            "Intel Core i5-14600K",
            "Checks Intel chipset, Wi-Fi and Bluetooth drivers.",
            false,
        ),
        sug(
            "Motherboard",
            "MSI support",
            "MSI PRO Z790-A",
            "Search for \"PRO Z790-A\" for audio, network and Wi-Fi drivers.",
            false,
        ),
    ]));
    debloat.set_can_undo(true);

    let app = ui.global::<AppState>();
    app.set_fresh_install("Snapshot 23 days ago".into());
    app.set_health("6 new things".into());
    app.set_health_warn(true);

    let health = ui.global::<HealthState>();
    health.set_can_run(true);
    health.set_action_title("Clean up".into());
    health.set_action_subtitle(
        "Only files are deleted, never the folders. Files in use are skipped.".into(),
    );
    health.set_done_title("Cleaned up".into());
    health.set_preview(m(vec![section(
        "Clean up",
        "Frees 4.3 GB",
        vec![
            pv("Temp files", "3.1 GB · 4210 files", "remove", false),
            pv(
                "DirectX shader cache",
                "640 MB · 188 files",
                "remove",
                false,
            ),
        ],
    )]));
    let hr = |label: &str, detail: &str, action: &str| HealthRow {
        label: label.into(),
        detail: detail.into(),
        action: action.into(),
    };
    let hg = |title: &str, rows: Vec<HealthRow>| HealthGroup {
        title: title.into(),
        count: rows.len().to_string().into(),
        rows: m(rows),
    };
    health.set_has_baseline(true);
    health.set_weekly_on(true);
    health.set_weekly_status("On · checked 2 days ago, 6 findings".into());
    health.set_title("6 new things since your snapshot".into());
    health.set_subtitle("Compared with the snapshot from 2026-11-06, 23 days ago".into());
    health.set_groups(m(vec![
        hg(
            "New startup apps",
            vec![
                hr(
                    "Example Game Launcher",
                    "HKCU Run · starts with Windows",
                    "Disable",
                ),
                hr("Example Chat", "HKCU Run · starts with Windows", "Disable"),
            ],
        ),
        hg(
            "New background services",
            vec![hr(
                "Example Updater Service",
                "Automatic · running",
                "Set to Manual",
            )],
        ),
        hg(
            "New scheduled tasks",
            vec![hr(
                "ExampleUpdateTaskMachineUA",
                r"Scheduled task · \ExampleUpdateTaskMachineUA",
                "Disable",
            )],
        ),
        hg(
            "New programs",
            vec![hr(
                "Example Game Launcher",
                "Example Inc. · 18.2.0",
                "Open uninstaller",
            )],
        ),
    ]));
    health.set_apps_back("Windows Update brought back 1 removed app".into());
    health.set_apps_back_detail("Microsoft News was reinstalled".into());
    health.set_disk_free("61 GB".into());
    health.set_disk_total("free of 234 GB".into());
    health.set_disk_used(0.74);
    let cr = |label: &str, size: &str, checked: bool| CleanRow {
        label: label.into(),
        size: size.into(),
        checked,
        enabled: true,
    };
    health.set_cleanup(m(vec![
        cr("Temp files", "3.1 GB", true),
        cr("DirectX shader cache", "640 MB", true),
        cr("NVIDIA shader cache", "520 MB", true),
    ]));
    health.set_clean_label("Free 4.3 GB".into());
    health.set_clean_enabled(true);
    health.set_history(m(vec![HistoryRow {
        what: "Example Toolbar won't start with Windows".into(),
        when: "5 days ago".into(),
    }]));

    let settings = ui.global::<SettingsState>();
    settings.set_prereleases(true);
    settings.set_update_status("v0.99.0 is available.".into());
    settings.set_notes_title("What's new".into());
    settings.set_notes("Added: the weekly PC Health check.".into());
    let pr = |name: &str, place: &str, active: bool| ProfileRow {
        name: name.into(),
        place: place.into(),
        active,
    };
    settings.set_profiles(m(vec![
        pr("Default", "Built in", true),
        pr("Gaming", "Built in", false),
    ]));
    let cr = |name: &str, what: &str| CreditRow {
        name: name.into(),
        what: what.into(),
        url: SharedString::new(),
    };
    settings.set_credits(m(vec![
        cr("Slint", "The user interface toolkit (royalty-free license)"),
        cr(
            "Ludusavi",
            "Finds and backs up game saves, by mtkennerly (MIT)",
        ),
        cr(
            "Windows Package Manager",
            "winget, which reinstalls your apps (Microsoft, MIT)",
        ),
        cr(
            "Rust",
            "The language, and the open-source crates listed in Cargo.lock",
        ),
    ]));
}
