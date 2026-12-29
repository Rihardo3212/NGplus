//! Checks that the sidebar and the Home action cards switch screens,
//! using Slint's headless testing backend (no window is opened).

use i_slint_backend_testing::ElementHandle;

slint::include_modules!();

/// Only what is inside the window can be found, so pages that scroll need a
/// taller one.
fn show_tall(ui: &AppWindow) {
    ui.window()
        .set_size(slint::LogicalSize::new(1200.0, 2000.0));
    ui.show().unwrap();
}

fn press(ui: &AppWindow, label: &str) {
    let element = ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"));
    element.invoke_accessible_default_action();
    // `changed` handlers run on the next event-loop tick; advance the mock clock to run them.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
}

#[test]
fn sidebar_and_home_cards_navigate() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    assert_eq!(ui.get_current_screen(), Screen::Home);

    let sidebar = [
        ("Back up", Screen::BeforeReset),
        ("Reset Windows", Screen::Ready),
        ("Restore", Screen::AfterReset),
        ("Debloat & Optimize", Screen::Debloat),
        ("Drivers", Screen::Drivers),
        ("PC Health", Screen::Health),
        ("Settings", Screen::Settings),
        ("Home", Screen::Home),
    ];
    for (label, screen) in sidebar {
        press(&ui, label);
        assert_eq!(ui.get_current_screen(), screen, "sidebar item {label:?}");
    }
}

#[test]
fn health_buttons_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let state = ui.global::<HealthState>();
    state.set_has_baseline(true);
    state.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![
        HealthGroup {
            title: "New startup apps".into(),
            count: "1".into(),
            rows: slint::ModelRc::new(slint::VecModel::from(vec![HealthRow {
                label: "Example Launcher".into(),
                detail: "HKCU Run".into(),
                action: "Disable".into(),
            }])),
        },
    ])));
    state.set_cleanup(slint::ModelRc::new(slint::VecModel::from(vec![CleanRow {
        label: "Temp files".into(),
        size: "1 GB".into(),
        checked: true,
        enabled: true,
    }])));
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    state.on_act(move |g, r| sink.borrow_mut().push(format!("act {g} {r}")));
    let sink = calls.clone();
    state.on_snapshot(move || sink.borrow_mut().push("snapshot".into()));
    let sink = calls.clone();
    state.on_toggle_clean(move |i| sink.borrow_mut().push(format!("clean {i}")));

    press(&ui, "PC Health");
    press(&ui, "Disable Example Launcher");
    press(&ui, "Take new snapshot");
    press(&ui, "Temp files");
    assert_eq!(*calls.borrow(), ["act 0 0", "snapshot", "clean 0"]);
}

#[test]
fn a_running_job_can_be_found_again_and_guards_the_window() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let job = ui.global::<JobState>();
    let stops = std::rc::Rc::new(std::cell::Cell::new(0));
    let sink = stops.clone();
    job.on_stop_and_close(move || sink.set(sink.get() + 1));
    show_tall(&ui);
    let tick = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));

    job.set_owner("before".into());
    job.set_title("Backing up".into());
    job.set_running(true);
    tick();
    press(&ui, "Show the running job");
    assert_eq!(ui.get_current_screen(), Screen::BeforeReset);

    // Closing asks first; "Keep it running" only closes the question.
    job.set_close_asked(true);
    tick();
    press(&ui, "Keep it running");
    assert!(!job.get_close_asked());
    assert_eq!(stops.get(), 0);
    job.set_close_asked(true);
    tick();
    press(&ui, "Stop, then close");
    assert_eq!(stops.get(), 1);
}

#[test]
fn screen_changes_are_reported() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    ui.on_screen_changed(move |screen| sink.borrow_mut().push(screen));

    press(&ui, "PC Health");
    press(&ui, "Home");
    assert_eq!(*seen.borrow(), vec![Screen::Health, Screen::Home]);
}

#[test]
fn debloat_presets_and_rows_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let state = ui.global::<DebloatState>();
    let row = OptRow {
        id: "a".into(),
        label: "Example tweak".into(),
        detail: "x → y".into(),
        checked: false,
        enabled: true,
        admin: false,
        warn: "".into(),
    };
    state.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![OptGroup {
        title: "Group".into(),
        count: "0 of 1".into(),
        note: "".into(),
        rows: slint::ModelRc::new(slint::VecModel::from(vec![row])),
    }])));
    let presets = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = presets.clone();
    state.on_set_preset(move |i| sink.borrow_mut().push(i));
    let toggles = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = toggles.clone();
    state.on_toggle(move |g, r| sink.borrow_mut().push((g, r)));

    press(&ui, "Debloat & Optimize");
    press(&ui, "Light");
    press(&ui, "Custom");
    press(&ui, "Example tweak");
    press(&ui, "Like Talon");
    assert_eq!(*presets.borrow(), vec![0, 3, 2]);
    assert_eq!(*toggles.borrow(), vec![(0, 0)]);
}

#[test]
fn talon_is_a_choice_of_its_own() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let state = ui.global::<DebloatState>();
    let weak = ui.as_weak();
    state.on_set_tool(move |i| weak.unwrap().global::<DebloatState>().set_tool(i));
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = calls.clone();
    state.on_talon_option(move |i| sink.borrow_mut().push(i));
    let sink = calls.clone();
    state.on_talon_preview(move || sink.borrow_mut().push(100));
    let shown = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .is_some()
    };

    press(&ui, "Debloat & Optimize");
    assert!(shown("Light") && !shown("Preview Talon"));
    press(&ui, "Talon");
    assert!(!shown("Light") && shown("Preview Talon"));
    // Nothing to choose until Talon is found.
    assert!(!shown("Remove Microsoft Edge"));
    state.set_talon_found(true);
    let new_steps = "Also run this Talon's new steps: Remove Clippy";
    assert!(!shown(new_steps));
    state.set_talon_new_steps("Remove Clippy".into());
    press(&ui, new_steps);
    press(&ui, "Preview Talon");
    assert_eq!(*calls.borrow(), vec![3, 100]);
    press(&ui, "NGplus's own");
    assert!(shown("Light"));
}

#[test]
fn prepare_usb_buttons_call_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let ready = ui.global::<ReadyState>();
    ready.set_usb_drive("F: ESD-USB · 28.9 GB".into());
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    ready.on_usb_prepare(move || sink.borrow_mut().push("prepare".into()));
    let sink = calls.clone();
    ready.on_usb_confirm(move || sink.borrow_mut().push("confirm".into()));

    ready.set_has_backup(true);
    ready.set_way(2);
    // Nested `if`s are only built once the window is shown.
    show_tall(&ui);
    press(&ui, "Reset Windows");
    // The account name typed in the field reaches the state.
    let field = ElementHandle::find_by_accessible_label(&ui, "Windows account name")
        .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::TextInput))
        .expect("account name field");
    field.set_accessible_value("Alex");
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert_eq!(ready.get_usb_account(), "Alex");
    press(&ui, "Prepare USB");
    // The confirm button only shows with a preview.
    ready.set_usb_stage(1);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Confirm the USB change");
    assert_eq!(*calls.borrow(), ["prepare", "confirm"]);

    // After taking the files off, the name is there to prepare it again.
    let has_name = || {
        ElementHandle::find_by_accessible_label(&ui, "Windows account name")
            .next()
            .is_some()
    };
    ready.set_usb_removing(true);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(!has_name());
    ready.set_usb_stage(0);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(has_name());
}

#[test]
fn driver_app_install_needs_a_confirm() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let drivers = ui.global::<DriversState>();
    drivers.set_suggestions(
        std::rc::Rc::new(slint::VecModel::from(vec![
            DriverRow {
                component: "Graphics".into(),
                title: "NVIDIA app".into(),
                app: "XP8CLZL93F5Z4P".into(),
                ..Default::default()
            },
            DriverRow {
                component: "Motherboard".into(),
                title: "MSI support".into(),
                ..Default::default()
            },
        ]))
        .into(),
    );
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = calls.clone();
    drivers.on_install(move |id| sink.borrow_mut().push(id.to_string()));
    let sink = calls.clone();
    drivers.on_confirm_install(move || sink.borrow_mut().push("confirm".into()));

    show_tall(&ui);
    press(&ui, "Drivers");
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Install MSI support")
            .next()
            .is_none(),
        "a page without an app has no Install button"
    );
    press(&ui, "Install NVIDIA app");
    drivers.set_install_stage(2);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Confirm install");
    assert_eq!(*calls.borrow(), ["XP8CLZL93F5Z4P", "confirm"]);
}

#[test]
fn home_follows_the_reset_and_lists_findings() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let app = ui.global::<AppState>();
    let acts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = acts.clone();
    ui.global::<HealthState>()
        .on_act(move |g, r| sink.borrow_mut().push((g, r)));
    show_tall(&ui);

    // Step 1: nothing backed up yet.
    press(&ui, "Back up now");
    assert_eq!(ui.get_current_screen(), Screen::BeforeReset);
    press(&ui, "Home");

    // Step 2: backed up, Windows not reset yet.
    app.set_reset_step(2);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Get ready to reset");
    assert_eq!(ui.get_current_screen(), Screen::Ready);
    press(&ui, "Home");

    // Step 3: reset since the backup.
    app.set_reset_step(3);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Restore now");
    assert_eq!(ui.get_current_screen(), Screen::AfterReset);
    press(&ui, "Home");

    // A PC Health finding: its button acts on that row and opens PC Health.
    app.set_has_snapshot(true);
    app.set_health_count(1);
    app.set_new_items(slint::ModelRc::new(slint::VecModel::from(vec![HomeItem {
        label: "Example Launcher".into(),
        detail: "HKCU Run".into(),
        action: "Disable".into(),
        group: 0,
        row: 2,
        opens: false,
    }])));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Disable Example Launcher");
    assert_eq!(*acts.borrow(), [(0, 2)]);
    assert_eq!(ui.get_current_screen(), Screen::Health);
}

/// Pausing BitLocker is only offered when it is on, and never ticked before
/// the user does it.
#[test]
fn pausing_bitlocker_is_the_users_choice() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let ready = ui.global::<ReadyState>();
    ready.set_has_backup(true);
    ready.set_iso_path(r"E:\Win11.iso".into());
    ui.set_current_screen(Screen::Ready);
    show_tall(&ui);

    let offered = || {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &ui,
            "Pause BitLocker when setup starts",
        )
        .count()
            > 0
    };
    assert!(!offered());
    ready.set_windows_encrypted(true);
    assert!(offered());
    assert!(!ready.get_pause_bitlocker());
    press(&ui, "Pause BitLocker when setup starts");
    assert!(ready.get_pause_bitlocker());
}

/// Setup must be started with the answer file once it is in place; the plain
/// start would ignore it and ask for a Microsoft account.
#[test]
fn setup_starts_with_the_answer_file_once_it_is_there() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let ready = ui.global::<ReadyState>();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = calls.clone();
    ready.on_mount_or_start(move || sink.borrow_mut().push("plain"));
    let sink = calls.clone();
    ready.on_answer_prepare(move || sink.borrow_mut().push("preview"));
    let sink = calls.clone();
    ready.on_answer_confirm(move || sink.borrow_mut().push("confirm"));
    ready.set_has_backup(true);
    ready.set_iso_path(r"E:\Win11.iso".into());
    ui.set_current_screen(Screen::Ready);
    show_tall(&ui);

    press(&ui, "Mount & start setup");
    press(&ui, "Reinstall from an ISO without the Microsoft account");
    ready.set_answer_stage(1);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Confirm and start setup");
    ready.set_answer_stage(0);
    ready.set_answer_present(true);
    ready.set_iso_mounted(true);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    press(&ui, "Preview setup");
    assert_eq!(*calls.borrow(), ["plain", "preview", "confirm", "preview"]);
}

fn lost_rows() -> slint::ModelRc<LostRow> {
    slint::ModelRc::new(slint::VecModel::from(vec![
        LostRow {
            label: "Videos".into(),
            name: "Videos".into(),
            detail: "38 GB · 214 files".into(),
            can_add: true,
            ..Default::default()
        },
        LostRow {
            label: "Files in C:".into(),
            name: "Files in C:".into(),
            can_add: false,
            ..Default::default()
        },
    ]))
}

/// "Not in your backup": every row opens, only folders can be added.
#[test]
fn folders_that_are_not_in_the_backup_can_be_added() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let before = ui.global::<BeforeState>();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = calls.clone();
    before.on_add_lost(move |i| sink.borrow_mut().push(("add", i)));
    let sink = calls.clone();
    before.on_open_lost(move |i| sink.borrow_mut().push(("open", i)));
    before.set_lost(lost_rows());
    ui.set_current_screen(Screen::BeforeReset);
    show_tall(&ui);

    press(&ui, "Back up Videos too");
    press(&ui, "Open Files in C:");
    assert_eq!(*calls.borrow(), [("add", 0), ("open", 1)]);
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Back up Files in C: too")
            .next()
            .is_none()
    );
}

/// The check shows its preview first, then runs; the checklist only counts.
#[test]
fn the_backup_is_checked_before_the_reset() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let tick = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    let ready = ui.global::<ReadyState>();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = calls.clone();
    ready.on_check_backup(move || sink.borrow_mut().push("preview"));
    let sink = calls.clone();
    ready.on_check_run(move || sink.borrow_mut().push("run"));
    let sink = calls.clone();
    ready.on_check_done(move || sink.borrow_mut().push("done"));
    ready.set_has_backup(true);
    ready.set_lost(lost_rows());
    ui.set_current_screen(Screen::Ready);
    show_tall(&ui);

    press(&ui, "Check backup");
    ready.set_check_stage(1);
    ready.set_check_can_run(true);
    tick();
    press(&ui, "Start check");
    ready.set_check_stage(2);
    ui.global::<JobState>().set_finished(true);
    tick();
    press(&ui, "Continue");
    assert_eq!(*calls.borrow(), ["preview", "run", "done"]);
    ready.set_check_stage(0);
    tick();

    // Without BitLocker on the backup drive its key isn't asked for.
    assert_eq!(ready.get_checklist_open(), 3);
    press(&ui, "My browser is synced");
    press(&ui, "I can sign in without this PC");
    assert_eq!(ready.get_checklist_open(), 1);
    ready.set_wifi_saved(true);
    assert_eq!(ready.get_checklist_open(), 0);
    ready.set_backup_encrypted(true);
    tick();
    assert_eq!(ready.get_checklist_open(), 1);
    press(&ui, "My BitLocker key is saved elsewhere");
    assert_eq!(ready.get_checklist_open(), 0);

    press(&ui, "Add them on the Back up page");
    assert_eq!(ui.get_current_screen(), Screen::BeforeReset);
}
