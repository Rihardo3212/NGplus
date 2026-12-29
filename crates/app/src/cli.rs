//! Command line: `ngplus backup`, `ngplus restore` and friends. Every command
//! prints a preview first; `--preview` stops there, `--yes` skips the question.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use ngplus_core::backup_dir::BackupDir;
use ngplus_core::folders::Conflict;
use ngplus_core::health;
use ngplus_core::iso_setup;
use ngplus_core::job::{self, Event, JobLog, Step, StepResult};
use ngplus_core::optimize::OptimizeChoice;
use ngplus_core::plan::{self, Part};
use ngplus_core::settings::Settings;
use ngplus_core::tweaks::{self, Preset};
use ngplus_core::usb;

#[derive(Parser, Debug)]
#[command(
    name = "ngplus",
    version,
    about = "NGplus: fresh Windows, keep your progress.",
    long_about = "NGplus backs up your apps, game saves, folders and settings before a Windows \
                  reset and restores them after. Run without arguments to open the app."
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Internal: the screen to open (used when restarting after an update).
    #[arg(long, hide = true)]
    pub open: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Back up to a drive or folder.
    Backup {
        /// Drive letter (D:) or backup folder.
        #[arg(long)]
        to: String,
        /// Only these parts, comma separated: apps,saves,folders,settings,
        /// app-settings.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Also save the Wi-Fi networks with their passwords. The passwords
        /// can be read by anyone who gets the backup drive.
        #[arg(long)]
        wifi: bool,
        /// Show what would happen and stop.
        #[arg(long)]
        preview: bool,
        /// Don't ask before starting.
        #[arg(long, short)]
        yes: bool,
    },
    /// Read a backup back from its drive and compare it with the files on
    /// this PC. Read-only; do this before a reset.
    Check {
        /// Backup folder, e.g. D:\NewGamePlus. Found automatically if left out.
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Folders with your files on the Windows drive that aren't in the
    /// backup, so a reset would wipe them. Read-only.
    Missing {
        /// Backup folder. Found automatically if left out; without a backup
        /// the folders of your profile count.
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Restore from a backup folder.
    Restore {
        /// Backup folder, e.g. D:\NewGamePlus. Found automatically if left out.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Only these parts, comma separated: apps,saves,folders,settings,app-settings,
        /// drivers,debloat,snapshot. Add old-windows to remove C:\Windows.old at the end (only if
        /// everything else worked; it can't be undone).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
        /// When a restored file already exists and is different, keep both
        /// (the old one is renamed). By default such files are skipped.
        #[arg(long)]
        replace_existing: bool,
        /// Leave out these saved folders, comma separated (by name).
        #[arg(long, value_delimiter = ',')]
        skip_folders: Vec<String>,
        /// Debloat & Optimize preset: light, recommended, like-talon or custom
        /// (custom = recommended plus the profile). Default: the profile's
        /// preset.
        #[arg(long)]
        preset: Option<String>,
        /// Use Talon for debloat instead of a preset, before everything else,
        /// with the options chosen in the app. See `ngplus talon --help`.
        #[arg(long, conflicts_with = "preset")]
        talon: bool,
    },
    /// Turn settings that NGplus changed back to how they were.
    Undo {
        /// Setting IDs, comma separated. Or use --all.
        #[arg(value_delimiter = ',')]
        ids: Vec<String>,
        /// Undo every setting NGplus changed.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Debloat & Optimize on its own: restore point, remove preinstalled
    /// apps, apply optimizations.
    Optimize {
        /// light, recommended, like-talon or custom. Default: the profile's
        /// preset.
        #[arg(long)]
        preset: Option<String>,
        /// Put back every optimization and reinstall removed apps instead.
        #[arg(long)]
        undo_all: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Run Talon, an outside debloater (download and unzip it from its page
    /// first). A restore point is made first; NGplus can't undo Talon.
    /// Windows Update settings, the wallpaper and browsers are left alone.
    Talon {
        /// Talon.exe. Default: the one picked in the app, or the newest in
        /// Downloads or on the Desktop.
        #[arg(long)]
        exe: Option<PathBuf>,
        /// Also Talon's look changes (taskbar on the left, older right-click
        /// menu, dark mode, Start pins cleared).
        #[arg(long)]
        look: bool,
        /// Remove the Xbox app and Game Bar too (kept by default).
        #[arg(long)]
        remove_xbox: bool,
        /// Remove Microsoft Edge. Can't be undone.
        #[arg(long)]
        remove_edge: bool,
        /// Also run steps of a newer Talon that this NGplus doesn't know. The
        /// preview lists them.
        #[arg(long)]
        new_steps: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Show this PC's hardware and the driver pages to open.
    Drivers {
        /// Install the maker's driver app (NVIDIA app, Intel Driver &
        /// Support Assistant) with winget.
        #[arg(long)]
        install: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Game folders Steam, Epic and GOG know about (what a backup
    /// remembers). Read-only unless --undo is given.
    Launchers {
        /// Make Epic forget the games a restore re-linked (files stay).
        #[arg(long)]
        undo: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Prepare a Windows setup USB: skip the Microsoft account and privacy
    /// screens and open NGplus at the first sign-in.
    Usb {
        /// The setup USB, e.g. E:. Found automatically if there is only one.
        #[arg(long)]
        to: Option<String>,
        /// Name of the local account setup makes (no password; add one in
        /// Windows afterwards). Default: your current user name.
        #[arg(long)]
        account: Option<String>,
        /// Take NGplus's files off the USB again.
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Reinstall Windows from a mounted ISO without the Microsoft account:
    /// puts the Prepare USB answer file in C:\Windows\Panther\Unattend
    /// (admin) and starts setup.exe /Unattend with it. Setup installs fresh:
    /// you pick the partition Windows is on now.
    IsoSetup {
        /// The mounted ISO's drive, e.g. E:. Found automatically if there is
        /// only one.
        #[arg(long)]
        from: Option<String>,
        /// Name of the local account setup makes (no password; add one in
        /// Windows afterwards). Default: your current user name.
        #[arg(long)]
        account: Option<String>,
        /// A drive that survives the reinstall, e.g. D:, where setup finds
        /// NGplus to put it on the new desktop. Default: the drive
        /// ngplus.exe is on, unless that is the Windows drive.
        #[arg(long)]
        copy_to: Option<String>,
        /// Pause BitLocker on the Windows drive when setup starts, if it is
        /// on: setup can't install there otherwise. It turns on again at the
        /// next restart, or with --remove.
        #[arg(long, conflicts_with = "remove")]
        pause_bitlocker: bool,
        /// Take the answer file (and the copy of NGplus) away again.
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// PC Health: what's new since the last snapshot. Read-only unless an
    /// option below is given.
    Health {
        /// Save a new snapshot (what "new" is measured against).
        #[arg(long)]
        snapshot: bool,
        /// Clear these, comma separated: temp, shader_directx, shader_nvidia,
        /// shader_amd, shader_intel. Or "all".
        #[arg(long, value_delimiter = ',')]
        clean: Vec<String>,
        /// Turn off everything new that PC Health can fix (startup entries,
        /// services to Manual, scheduled tasks), like the Disable buttons.
        #[arg(long)]
        fix_all: bool,
        /// Put back every change PC Health made.
        #[arg(long)]
        undo_all: bool,
        /// Check PC Health every week (a scheduled task for this user):
        /// on or off.
        #[arg(long, value_parser = ["on", "off"])]
        weekly: Option<String>,
        /// Internal: the weekly check. Opens NGplus on PC Health when
        /// something new shows up.
        #[arg(long, hide = true)]
        scheduled: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Check for a newer version and install it (SHA-256 checked first).
    Update {
        /// Only say whether there is a newer version.
        #[arg(long)]
        check: bool,
        /// Download and install the newest release even if it isn't newer
        /// (for testing the updater).
        #[arg(long, hide = true)]
        reinstall: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// List, pick, import or export profiles.
    Profile {
        #[command(subcommand)]
        action: Option<ProfileAction>,
    },
    /// Internal: the admin helper a job starts with UAC; talks to the app
    /// over the named pipe it is given.
    #[command(hide = true)]
    ElevatedSession { pipe: String, parent: u32 },
}

#[derive(Subcommand, Debug)]
pub enum ProfileAction {
    /// Show the profiles (the active one is marked).
    List,
    /// Use this profile from now on (by name).
    Use { name: String },
    /// Copy a profile file into NGplus (never overwrites one).
    Import { file: PathBuf },
    /// Save the active profile to a file to share it.
    Export { file: PathBuf },
    /// Check a profile file: unknown settings, apps or presets, and folder
    /// paths that only fit one PC (for sharing in profiles/community).
    Check { file: PathBuf },
}

/// The backup in `from`, or the newest one on any drive.
fn backup_or_found(from: Option<PathBuf>) -> anyhow::Result<BackupDir> {
    let backup = match from {
        Some(path) => BackupDir::new(path),
        None => ngplus_core::backup_dir::find_backups()
            .into_iter()
            .next()
            .map(|f| f.dir)
            .context("no NewGamePlus backup found on any drive; use --from")?,
    };
    if !backup.exists() {
        bail!(
            "{} is not a NGplus backup (no manifest.toml)",
            backup.root().display()
        );
    }
    Ok(backup)
}

fn print_missing(settings: &Settings, from: Option<PathBuf>) -> anyhow::Result<()> {
    use ngplus_core::leftovers;
    let kept = match backup_or_found(from.clone()) {
        Ok(backup) => {
            println!("Compared with the backup in {}", backup.root().display());
            leftovers::kept_by(&backup)
        }
        Err(e) if from.is_some() => return Err(e),
        Err(_) => {
            println!("No backup yet; compared with the folders NGplus would back up");
            settings
                .folders_to_back_up(&settings.load_profile())
                .iter()
                .map(|f| f.expanded_path())
                .collect()
        }
    };
    let places = leftovers::Places::this_pc().context("no user folder")?;
    let list = leftovers::find(&places, &kept, &AtomicBool::new(false));
    if list.is_empty() {
        println!("Nothing of yours is left out.");
        return Ok(());
    }
    for l in &list {
        println!("  ! {}  {}", l.name, l.describe());
        if !l.note.is_empty() {
            println!("      {}", l.note);
        }
    }
    println!("A reset wipes these. Add them on the Back up page or in your profile.");
    Ok(())
}

fn talon_missing() -> String {
    let settings = ngplus_core::settings::Settings::load();
    settings.talon.removed(None).unwrap_or_else(|| {
        format!(
            "Talon not found in Downloads or on the Desktop. Get it from {}, unzip it, then use --exe <path to Talon.exe>",
            ngplus_core::talon::PAGE
        )
    })
}

fn parse_preset(name: &str) -> anyhow::Result<Preset> {
    Preset::from_name(name).with_context(|| {
        format!("unknown preset \"{name}\"; use light, recommended, like-talon or custom")
    })
}

fn parse_parts(only: &[String], default: &[Part]) -> anyhow::Result<Vec<Part>> {
    if only.is_empty() {
        return Ok(default.iter().copied().filter(|p| p.available()).collect());
    }
    let mut parts = Vec::new();
    for key in only {
        let part = Part::from_key(key).with_context(|| format!("unknown part \"{key}\""))?;
        if !part.available() {
            bail!("\"{key}\" is not available in this version yet");
        }
        parts.push(part);
    }
    Ok(parts)
}

pub fn run(command: Command) -> anyhow::Result<ExitCode> {
    let settings = Settings::load();
    let profile = settings.load_profile();
    match command {
        Command::Backup {
            to,
            only,
            wifi,
            preview,
            yes,
        } => {
            let backup = if to.len() <= 3 && to.contains(':') {
                BackupDir::on_drive(&to)
            } else {
                BackupDir::new(PathBuf::from(&to))
            };
            ngplus_core::backup_dir::check_location(&backup)?;
            let parts = parse_parts(
                &only,
                &[
                    Part::Apps,
                    Part::Saves,
                    Part::Folders,
                    Part::Settings,
                    Part::Extras,
                ],
            )?;
            if wifi && !parts.contains(&Part::Extras) {
                bail!("--wifi is saved with app-settings; add app-settings to --only");
            }
            let steps = plan::backup_steps(&plan::BackupOptions {
                backup: backup.clone(),
                folders: settings.folders_to_back_up(&profile),
                profile,
                parts,
                wifi,
            });
            run_steps(steps, preview, yes, Some(&backup), "backup")
        }
        Command::Check { from, preview, yes } => {
            let backup = backup_or_found(from)?;
            let step = ngplus_core::verify::CheckBackup::new(backup.clone());
            run_steps(vec![Box::new(step)], preview, yes, Some(&backup), "check")
        }
        Command::Missing { from } => {
            print_missing(&settings, from)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Restore {
            from,
            only,
            preview,
            yes,
            replace_existing,
            skip_folders,
            preset,
            talon,
        } => {
            let backup = backup_or_found(from)?;
            println!("Restoring from {}", backup.root().display());
            let (profile, from_backup) = settings.restore_profile(&backup);
            if from_backup {
                println!("Using the {} profile saved with the backup", profile.name);
            }
            let parts = parse_parts(
                &only,
                &[
                    Part::Apps,
                    Part::Saves,
                    Part::Folders,
                    Part::Settings,
                    Part::Extras,
                    Part::Drivers,
                    Part::Debloat,
                    Part::Snapshot,
                ],
            )?;
            let mut opts = plan::RestoreOptions::new(backup.clone(), profile, parts);
            opts.skip_folders = skip_folders;
            if replace_existing {
                opts.conflict = Conflict::KeepBoth;
            }
            if let Some(name) = preset {
                let preset = parse_preset(&name)?;
                opts.optimize = Some(OptimizeChoice::from_preset(preset, &opts.profile.optimize));
            }
            if talon {
                if !opts.parts.contains(&Part::Debloat) {
                    bail!("--talon runs with debloat; add debloat to --only");
                }
                let exe = settings
                    .talon
                    .locate(Some(backup.root()))
                    .with_context(talon_missing)?;
                opts.talon = Some((exe, settings.talon.options));
            }
            let steps = plan::restore_steps(&opts)?;
            run_steps(steps, preview, yes, Some(&backup), "restore")
        }
        Command::Undo {
            ids,
            all,
            preview,
            yes,
        } => {
            if !all && ids.is_empty() {
                bail!("name the settings to undo, or use --all");
            }
            let step = tweaks::SettingsUndo::new((!all).then_some(ids))?;
            run_steps(vec![Box::new(step)], preview, yes, None, "undo")
        }
        Command::Optimize {
            preset,
            undo_all,
            preview,
            yes,
        } => {
            let steps = if undo_all {
                ngplus_core::optimize::undo_all_steps()?
            } else {
                let preset = match preset {
                    Some(name) => parse_preset(&name)?,
                    None => ngplus_core::optimize::profile_preset(&profile.optimize),
                };
                println!("Preset: {}", preset.name());
                OptimizeChoice::from_preset(preset, &profile.optimize).steps()?
            };
            if steps.is_empty() {
                println!("Nothing to do.");
                return Ok(ExitCode::SUCCESS);
            }
            run_steps(steps, preview, yes, None, "optimize")
        }
        Command::Talon {
            exe,
            look,
            remove_xbox,
            remove_edge,
            new_steps,
            preview,
            yes,
        } => {
            let exe = match exe {
                Some(exe) => exe,
                None => settings.talon.locate(None).with_context(talon_missing)?,
            };
            let talon = ngplus_core::talon::check(&exe)?;
            println!("{} · {}", talon.describe(), talon.exe.display());
            let options = ngplus_core::talon::TalonOptions {
                look,
                keep_xbox: !remove_xbox,
                remove_edge,
                new_steps,
            };
            let step = ngplus_core::talon::TalonStep::new(talon.exe, options);
            run_steps(vec![Box::new(step)], preview, yes, None, "talon")
        }
        Command::Drivers {
            install,
            preview,
            yes,
        } => {
            eprintln!(
                "Looking at your hardware… (the first time after Windows is installed this can take a few minutes)"
            );
            let hw = ngplus_core::hardware::detect()?;
            if install {
                let apps = ngplus_core::drivers::driver_apps(&ngplus_core::drivers::suggest(&hw));
                if apps.is_empty() {
                    println!(
                        "No driver app for this hardware; open the pages from `ngplus drivers`."
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                let steps: Vec<Box<dyn Step>> =
                    vec![Box::new(ngplus_core::drivers::DriverApps::with_apps(apps))];
                return run_steps(steps, preview, yes, None, "drivers");
            }
            for gpu in &hw.gpus {
                let note = if gpu.basic_driver {
                    " (no driver yet)"
                } else {
                    ""
                };
                println!("Graphics:    {}{note}", gpu.name);
            }
            println!("Processor:   {}", hw.cpu);
            println!("Motherboard: {}", hw.board());
            println!("PC:          {} {}", hw.pc_maker, hw.pc_model);
            println!();
            for s in ngplus_core::drivers::suggest(&hw) {
                let urgent = if s.urgent { " [needed]" } else { "" };
                println!("{}: {}{urgent}", s.component.label(), s.title);
                if !s.device.is_empty() {
                    println!("  for {}", s.device);
                }
                println!("  {}", s.detail);
                println!("  {}", s.url);
                if let Some(app) = &s.app {
                    println!("  install with: ngplus drivers --install ({})", app.id);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Health {
            snapshot,
            clean,
            fix_all,
            undo_all,
            weekly,
            scheduled,
            preview,
            yes,
        } => {
            if scheduled {
                return weekly_check();
            }
            let mut steps: Vec<Box<dyn Step>> = Vec::new();
            match weekly.as_deref() {
                Some("on") => steps.push(Box::new(ngplus_core::schedule::ScheduleCheckStep::new(
                    std::env::current_exe()?,
                ))),
                Some("off") => {
                    steps.push(Box::new(ngplus_core::schedule::UnscheduleCheckStep::new()))
                }
                _ => {}
            }
            if fix_all {
                let fixes = health::report()?.drift.fixes();
                if fixes.is_empty() {
                    println!("Nothing new to turn off.");
                } else {
                    steps.push(Box::new(health::HealthFixStep::new(fixes)?));
                }
            }
            if undo_all {
                steps.push(Box::new(health::HealthUndoStep::new(None)?));
            }
            if !clean.is_empty() {
                let ids: Vec<String> = if clean.iter().any(|c| c.eq_ignore_ascii_case("all")) {
                    health::data()
                        .cleanup
                        .iter()
                        .map(|t| t.id.clone())
                        .collect()
                } else {
                    for id in &clean {
                        if !health::data()
                            .cleanup
                            .iter()
                            .any(|t| t.id.eq_ignore_ascii_case(id))
                        {
                            bail!("unknown cleanup \"{id}\"");
                        }
                    }
                    clean
                };
                steps.push(Box::new(health::CleanupStep::new(&ids)));
            }
            if snapshot {
                steps.push(Box::new(health::SnapshotStep));
            }
            if !steps.is_empty() {
                return run_steps(steps, preview, yes, None, "health");
            }
            print_health(&health::report()?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Update {
            check,
            reinstall,
            yes,
        } => run_update(check, reinstall, yes),
        Command::Launchers { undo, preview, yes } => {
            if undo {
                let step = ngplus_core::launchers::LaunchersUndo::new()?;
                return run_steps(vec![Box::new(step)], preview, yes, None, "launchers");
            }
            // A preview only reads; the backup folder is never written.
            let mut step = ngplus_core::launchers::LaunchersBackup::new(BackupDir::new(
                std::env::temp_dir().join("ngplus-launchers-preview"),
            ));
            let p = step.preview()?;
            println!("{}", p.summary);
            for item in p.items {
                println!("  {}  {}", item.label, item.detail);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Usb {
            to,
            account,
            remove,
            preview,
            yes,
        } => {
            let root = usb_root(to)?;
            let step: Box<dyn Step> = if remove {
                Box::new(usb::UnprepareUsbStep::new(root))
            } else {
                let exe = std::env::current_exe().context("finding ngplus.exe")?;
                let account = account
                    .or_else(usb::suggested_account_name)
                    .context("give the new Windows account a name with --account NAME")?;
                let account = usb::check_account_name(&account).map_err(anyhow::Error::msg)?;
                Box::new(usb::PrepareUsbStep::new(root, exe, &account))
            };
            run_steps(vec![step], preview, yes, None, "usb")
        }
        Command::IsoSetup {
            from,
            account,
            copy_to,
            pause_bitlocker,
            remove,
            preview,
            yes,
        } => {
            let exe = std::env::current_exe().context("finding ngplus.exe")?;
            let copy_to = match copy_to {
                Some(d) => Some(drive_root(&d)),
                None => ngplus_core::paths::drive_of(&exe)
                    .filter(|d| !d.eq_ignore_ascii_case(&ngplus_core::paths::windows_drive()))
                    .map(|d| PathBuf::from(format!("{d}\\"))),
            };
            let step: Box<dyn Step> = if remove {
                Box::new(iso_setup::RemoveIsoSetupStep::new(copy_to))
            } else {
                let media = setup_media_root(from)?;
                let account = account
                    .or_else(usb::suggested_account_name)
                    .context("give the new Windows account a name with --account NAME")?;
                let account = usb::check_account_name(&account).map_err(anyhow::Error::msg)?;
                Box::new(
                    iso_setup::IsoSetupStep::new(media, exe, copy_to, &account)
                        .pause_bitlocker(pause_bitlocker),
                )
            };
            run_steps(vec![step], preview, yes, None, "iso-setup")
        }
        Command::Profile { action } => run_profile(action.unwrap_or(ProfileAction::List)),
        Command::ElevatedSession { pipe, parent } => {
            ngplus_core::elevate::run_session(&pipe, parent)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_update(check_only: bool, reinstall: bool, yes: bool) -> anyhow::Result<ExitCode> {
    use ngplus_core::update;
    let mut settings = Settings::load();
    let current = update::current_version();
    let found = if reinstall {
        update::fetch_releases()?
            .into_iter()
            .filter(|r| !r.draft && r.installable())
            .filter(|r| settings.wants_prereleases() || !r.prerelease)
            .max_by_key(|r| r.version())
    } else {
        update::check(&mut settings, true)?
    };
    let Some(release) = found else {
        println!("NGplus v{current} is the newest version.");
        return Ok(ExitCode::SUCCESS);
    };
    println!("{} is available (you have v{current}).", release.tag_name);
    if !release.notes().is_empty() {
        println!(
            "
{}
",
            release.notes()
        );
    }
    if check_only {
        return Ok(ExitCode::SUCCESS);
    }
    if !yes {
        print!("Download and install it? [y/N] ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if !answer.trim().eq_ignore_ascii_case("y") {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let dir = update::download_dir()?;
    let mut last = 0;
    let exe = update::download(&release, &dir, |done, total| {
        let pct = (done * 100).checked_div(total).unwrap_or(0);
        if pct >= last + 10 {
            last = pct;
            println!("   {pct}%");
        }
    })
    .with_context(|| format!("the update failed; get it from {}", update::RELEASES_PAGE))?;
    println!("Checksum OK.");
    update::install(&exe)?;
    println!(
        "Updated to {}. Start NGplus again to use it.",
        release.tag_name
    );
    Ok(ExitCode::SUCCESS)
}

fn run_profile(action: ProfileAction) -> anyhow::Result<ExitCode> {
    use ngplus_core::profile;
    let mut settings = Settings::load();
    let active = settings.load_profile();
    match action {
        ProfileAction::List => {
            for entry in profile::list_profiles() {
                let mark = if entry.profile.name == active.name {
                    "*"
                } else {
                    " "
                };
                let place = match &entry.path {
                    Some(p) => p.display().to_string(),
                    None => "built in".into(),
                };
                println!("{mark} {}  ({place})", entry.profile.name);
            }
        }
        ProfileAction::Use { name } => {
            let entry = profile::list_profiles()
                .into_iter()
                .find(|e| e.profile.name.eq_ignore_ascii_case(&name))
                .with_context(|| {
                    format!("no profile called \"{name}\"; see `ngplus profile list`")
                })?;
            settings.select_profile(&entry);
            settings.save()?;
            println!("Using {}.", entry.profile.name);
        }
        ProfileAction::Import { file } => {
            for problem in profile::Profile::load(&file)?.check() {
                println!("Note: {problem} (skipped when it runs)");
            }
            let path = profile::import_profile(&file)?;
            println!(
                "Imported to {}. Pick it with `ngplus profile use`.",
                path.display()
            );
        }
        ProfileAction::Export { file } => {
            if file.exists() {
                bail!("{} already exists; choose another name", file.display());
            }
            profile::export_profile(&active, &file)?;
            println!("Saved {} to {}.", active.name, file.display());
        }
        ProfileAction::Check { file } => {
            let p = profile::Profile::load(&file)?;
            let problems = p.check();
            if problems.is_empty() {
                println!("{} looks good.", p.name);
            } else {
                println!(
                    "{}: {}",
                    p.name,
                    ngplus_core::backup_dir::plural(problems.len(), "problem")
                );
                for problem in problems {
                    println!("  - {problem}");
                }
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_health(r: &health::HealthReport) {
    // Same units as the app and Explorer.
    println!(
        "Windows drive: {} free of {}{}",
        ngplus_core::paths::format_bytes(r.now.disk_free),
        ngplus_core::paths::format_bytes(r.now.disk_total),
        if r.now.low_disk() { "  [low]" } else { "" }
    );
    let Some(taken) = &r.baseline_taken else {
        println!("No snapshot yet. Take one with: ngplus health --snapshot");
        return;
    };
    println!(
        "Compared with the snapshot from {taken}
"
    );
    let d = &r.drift;
    for s in &d.startup {
        println!("New startup app: {} ({})", s.name, s.location);
    }
    for s in &d.services {
        println!("New automatic service: {} ({})", s.display, s.name);
    }
    for t in &d.tasks {
        println!("New scheduled task: {}", t.path);
    }
    for p in &d.programs {
        println!("New program: {} {}", p.name, p.version);
    }
    for a in &r.apps_back {
        println!("Removed app is back: {}", a.name);
    }
    for (_, name) in &r.tweaks_reset {
        println!("Optimization turned off again: {name}");
    }
    if r.issue_count() == 0 {
        println!("Nothing new since the snapshot.");
    }
    if !r.changes.is_empty() {
        println!(
            "
{} change(s) by PC Health can be undone (--undo-all).",
            r.changes.len()
        );
    }
}

/// "e:" or "E:\" → "E:\"; anything else is taken as a path.
fn drive_root(given: &str) -> PathBuf {
    let letter = given.trim_end_matches(['\\', '/']).to_ascii_uppercase();
    if letter.len() == 2 && letter.ends_with(':') {
        PathBuf::from(format!("{letter}\\"))
    } else {
        PathBuf::from(given)
    }
}

/// The mounted Windows ISO to use: the one given, or the only one there.
fn setup_media_root(from: Option<String>) -> anyhow::Result<PathBuf> {
    if let Some(from) = from {
        return Ok(drive_root(&from));
    }
    let drives = ngplus_core::system::list_drives_and_discs()?;
    let found: Vec<_> = iso_setup::find_setup_media(&drives)
        .into_iter()
        .filter(|m| m.disc)
        .collect();
    match found.as_slice() {
        [one] => {
            println!("Using Windows setup on {}", one.letter);
            Ok(one.root())
        }
        [] => bail!(
            "No mounted Windows ISO found. Double-click the ISO to mount it, or pass --from E:"
        ),
        many => bail!(
            "More than one Windows ISO or DVD: {}. Pick one with --from",
            many.iter()
                .map(|m| m.letter.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The setup USB to use: the one given, or the only one plugged in.
fn usb_root(to: Option<String>) -> anyhow::Result<PathBuf> {
    if let Some(to) = to {
        return Ok(drive_root(&to));
    }
    let drives = ngplus_core::system::list_drives()?;
    let found = usb::find_install_usbs(&drives);
    match found.as_slice() {
        [one] => {
            println!("Using the setup USB {}", one.describe());
            Ok(one.root())
        }
        [] => bail!(
            "No Windows setup USB found. Make one with Microsoft's Media Creation Tool, or pass --to E:"
        ),
        many => bail!(
            "More than one setup USB: {}. Pick one with --to",
            many.iter()
                .map(|u| u.letter.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The scheduled weekly check: read-only. Opens the app on PC Health when
/// something new shows up.
fn weekly_check() -> anyhow::Result<ExitCode> {
    use ngplus_core::schedule;
    let report = health::report()?;
    if !report.has_baseline() {
        tracing::info!("weekly check: no snapshot yet");
        return Ok(ExitCode::SUCCESS);
    }
    let path = schedule::LastCheck::default_path()?;
    let now = chrono::Local::now().to_rfc3339();
    let open = schedule::record_check(&path, &report, &now)?;
    tracing::info!(issues = report.issue_count(), open, "weekly check");
    if open {
        std::process::Command::new(std::env::current_exe()?)
            .args(["--open", "health"])
            .spawn()?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_steps(
    mut steps: Vec<Box<dyn Step>>,
    preview_only: bool,
    yes: bool,
    backup: Option<&BackupDir>,
    job_name: &str,
) -> anyhow::Result<ExitCode> {
    let mut ok = true;
    for step in steps.iter_mut() {
        println!("\n== {} ==", step.title());
        match step.preview() {
            Ok(preview) => {
                println!("{}", preview.summary);
                for item in &preview.items {
                    let mark = match item.kind {
                        job::ItemKind::Add => "+",
                        job::ItemKind::Change => "~",
                        job::ItemKind::Remove => "-",
                        job::ItemKind::Manual => "!",
                        job::ItemKind::Warning => "!",
                        job::ItemKind::Info => " ",
                    };
                    let admin = if item.needs_admin { " [admin]" } else { "" };
                    println!("  {mark} {}  {}{admin}", item.label, item.detail);
                }
            }
            Err(e) => {
                ok = false;
                println!("  cannot run: {e}");
            }
        }
    }
    let mut checks = job::space_preview(steps.iter().map(|s| s.as_ref()))
        .map(|p| p.items)
        .unwrap_or_default();
    if job_name == "backup"
        && let Some(backup) = backup
    {
        checks.extend(ngplus_core::backup_dir::bitlocker_warning(backup));
    }
    if !checks.is_empty() {
        println!("\n== Check first ==");
        for item in &checks {
            println!("  ! {}  {}", item.label, item.detail);
        }
    }
    if preview_only {
        return Ok(ExitCode::SUCCESS);
    }
    if !ok {
        bail!("fix the problems above first");
    }
    if !yes {
        print!("\nStart? [y/N] ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if !answer.trim().eq_ignore_ascii_case("y") {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let log = JobLog::none();
    if let Some(backup) = backup
        && let Err(e) = log.add_file(&backup.new_log_file(job_name))
    {
        eprintln!("note: {e}");
    }
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join(format!("{job_name}.log")));
    }
    let titles: Vec<String> = steps.iter().map(|s| s.title()).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = std::thread::spawn(move || job::run_job(steps, tx, cancel, log));
    let mut failed = false;
    let mut manual = Vec::new();
    for event in rx {
        match event {
            Event::StepStarted { index } => println!("\n>> {}", titles[index]),
            Event::Progress { message, .. } if !message.is_empty() => println!("   {message}"),
            Event::Log { line } => println!("   {line}"),
            Event::StepFinished { index, result } => match result {
                StepResult::Done(report) => {
                    println!("   done: {}", report.summary);
                    for w in &report.warnings {
                        println!("   warning: {w}");
                    }
                    if report.reboot_needed {
                        println!("   note: restart Windows to finish some changes");
                    } else if report.sign_out_needed {
                        println!("   note: sign out and back in to see every change");
                    }
                    if !report.retry.is_empty() {
                        println!(
                            "   note: to try the failed apps again, run the same restore with --only apps \
                             (apps already installed are skipped)"
                        );
                    }
                    manual.extend(report.manual);
                }
                StepResult::Failed(e) => {
                    failed = true;
                    println!("   FAILED ({}): {e}", titles[index]);
                }
                StepResult::Skipped(why) => println!("   skipped: {why}"),
            },
            _ => {}
        }
    }
    let _ = worker.join();
    if !manual.is_empty() {
        println!("\nDo these yourself:");
        for m in manual {
            println!("  - {} ({})", m.name, m.detail);
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
