//! Weekly PC Health check (opt-in). A scheduled task in the user's own Task
//! Scheduler runs `ngplus health --scheduled` once a week, or at the next
//! sign-in when the PC was off. It only reads: when something new shows up,
//! it opens NGplus on PC Health, once for each new finding.
//!
//! [`ScheduleCheckStep`] creates the task and [`UnscheduleCheckStep`] removes
//! it; nothing else is touched.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::health::HealthReport;
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;

/// The task's name in Task Scheduler (root folder, this user).
pub const TASK_NAME: &str = "NGplus weekly health check";
/// The argument the task passes.
pub const SCHEDULED_ARG: &str = "--scheduled";
const MARKER: &str = "Made by NGplus";
/// The name versions before 0.20.0 (then called NewGame+) gave the task.
const LEGACY_TASK_NAME: &str = "NewGame+ weekly health check";

/// Is this our task (a path from `schtasks /query`)?
pub fn is_our_task(path: &str) -> bool {
    let name = path.trim_start_matches('\\');
    name.eq_ignore_ascii_case(TASK_NAME) || name.eq_ignore_ascii_case(LEGACY_TASK_NAME)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Task Scheduler XML: every Sunday at 12:00 from `start`, catching up at
/// the next chance when the PC was off, as the signed-in user without admin
/// rights.
pub fn task_xml(exe: &Path, start: chrono::NaiveDate) -> String {
    let exe = xml_escape(&exe.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{MARKER}. Checks PC Health once a week and opens NGplus only when something new shows up. Turn it off in NGplus (PC Health).</Description>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>{start}T12:00:00</StartBoundary>
      <Enabled>true</Enabled>
      <ScheduleByWeek>
        <DaysOfWeek><Sunday /></DaysOfWeek>
        <WeeksInterval>1</WeeksInterval>
      </ScheduleByWeek>
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT30M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>health {SCHEDULED_ARG}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        start = start.format("%Y-%m-%d"),
    )
}

/// The next Sunday after `today` (the first run).
pub fn next_sunday(today: chrono::NaiveDate) -> chrono::NaiveDate {
    use chrono::Datelike;
    let days = 7 - today.weekday().num_days_from_sunday();
    today + chrono::Days::new(u64::from(days))
}

fn task_exists(name: &str) -> bool {
    let mut cmd = process::command("schtasks");
    cmd.args(["/Query", "/TN", name]);
    process::run(cmd).map(|o| o.success()).unwrap_or(false)
}

/// Our task's names that exist in Task Scheduler.
fn found_tasks() -> Vec<&'static str> {
    [TASK_NAME, LEGACY_TASK_NAME]
        .into_iter()
        .filter(|n| task_exists(n))
        .collect()
}

/// Is the weekly check turned on (under either name)?
pub fn is_enabled() -> bool {
    task_exists(TASK_NAME) || task_exists(LEGACY_TASK_NAME)
}

fn schtasks(args: &[&str], what: &str) -> Result<()> {
    let mut cmd = process::command("schtasks");
    cmd.args(args);
    let out = process::run(cmd)?;
    if out.success() {
        Ok(())
    } else {
        Err(Error::Command {
            program: "schtasks".into(),
            message: process::first_line(&out.stderr)
                .or(process::first_line(&out.stdout))
                .unwrap_or(what)
                .into(),
        })
    }
}

fn data_file(name: &str) -> Result<PathBuf> {
    crate::paths::local_data_dir()
        .map(|d| d.join(name))
        .map_err(|e| Error::msg(e.to_string()))
}

/// Turns the weekly check on (or points it at this exe again).
pub struct ScheduleCheckStep {
    exe: PathBuf,
    found: Option<Vec<&'static str>>,
}

impl ScheduleCheckStep {
    pub fn new(exe: PathBuf) -> Self {
        ScheduleCheckStep { exe, found: None }
    }

    fn found(&mut self) -> &[&'static str] {
        self.found.get_or_insert_with(found_tasks)
    }

    fn enabled(&mut self) -> bool {
        !self.found().is_empty()
    }

    /// The task is there under its old name (to be replaced).
    fn legacy(&mut self) -> bool {
        self.found().contains(&LEGACY_TASK_NAME)
    }
}

impl Step for ScheduleCheckStep {
    fn title(&self) -> String {
        "Turn on the weekly health check".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let already = self.enabled();
        let mut items = vec![PreviewItem::new(
            if self.found().contains(&TASK_NAME) {
                ItemKind::Change
            } else {
                ItemKind::Add
            },
            format!("Scheduled task \"{TASK_NAME}\""),
            format!(
                "Sundays at 12:00, or at the next sign-in if the PC was off. Runs {} health {SCHEDULED_ARG}",
                self.exe.display()
            ),
        )];
        if self.legacy() {
            items.push(PreviewItem::new(
                ItemKind::Remove,
                format!("Scheduled task \"{LEGACY_TASK_NAME}\""),
                "the same check under the app's old name; the task above replaces it",
            ));
        }
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Only reads",
            "Opens NGplus on PC Health only when something new shows up. Turn it off here any time.",
        ));
        if !crate::paths::is_on_windows_drive(&self.exe) {
            items.push(PreviewItem::new(
                ItemKind::Warning,
                "NGplus runs from another drive",
                "The check only works while that drive is connected. Copy ngplus.exe to the PC first for a lasting check.",
            ));
        }
        if crate::health::snapshots_dir()
            .ok()
            .and_then(|d| crate::health::oldest(&d))
            .is_none()
        {
            items.push(PreviewItem::new(
                ItemKind::Warning,
                "No snapshot yet",
                "Take a snapshot first; the check compares with it.",
            ));
        }
        Ok(Preview {
            summary: if already {
                "The weekly check is on; it will use this copy of NGplus".into()
            } else {
                "Check PC Health once a week".into()
            },
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let xml = task_xml(&self.exe, next_sunday(chrono::Local::now().date_naive()));
        // schtasks reads the XML as UTF-16 with a byte order mark.
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        let path = data_file("health-check-task.xml")?;
        if let Some(dir) = path.parent() {
            crate::error::create_dir_all(dir)?;
        }
        std::fs::write(&path, bytes).map_err(|e| Error::io("could not write", &path, e))?;
        let xml_path = path.display().to_string();
        let mut args = vec!["/Create", "/TN", TASK_NAME, "/XML", xml_path.as_str()];
        if self.found().contains(&TASK_NAME) {
            // Our own task, shown as a change in the preview.
            args.push("/F");
        }
        let result = schtasks(&args, "could not create the task");
        let _ = std::fs::remove_file(&path);
        result?;
        ctx.log(format!(
            "created scheduled task \"{TASK_NAME}\" for {}",
            self.exe.display()
        ));
        if self.legacy() {
            schtasks(
                &["/Delete", "/TN", LEGACY_TASK_NAME, "/F"],
                "could not remove the task with the old name",
            )?;
            ctx.log(format!("removed scheduled task \"{LEGACY_TASK_NAME}\""));
        }
        Ok(StepReport::new("Weekly health check is on"))
    }
}

/// Turns the weekly check off: removes our task, nothing else.
#[derive(Default)]
pub struct UnscheduleCheckStep {
    found: Option<Vec<&'static str>>,
}

impl UnscheduleCheckStep {
    pub fn new() -> Self {
        Self::default()
    }

    fn found(&mut self) -> Vec<&'static str> {
        self.found.get_or_insert_with(found_tasks).clone()
    }
}

impl Step for UnscheduleCheckStep {
    fn title(&self) -> String {
        "Turn off the weekly health check".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let found = self.found();
        Ok(Preview {
            summary: if found.is_empty() {
                "The weekly check is already off".into()
            } else {
                "Stop checking PC Health every week".into()
            },
            items: found
                .iter()
                .map(|name| {
                    PreviewItem::new(
                        ItemKind::Remove,
                        format!("Scheduled task \"{name}\""),
                        "made by NGplus",
                    )
                })
                .collect(),
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let found = self.found();
        if found.is_empty() {
            return Ok(StepReport::new("The weekly check was already off"));
        }
        for name in found {
            schtasks(&["/Delete", "/TN", name, "/F"], "could not remove the task")?;
            ctx.log(format!("removed scheduled task \"{name}\""));
        }
        if let Ok(path) = LastCheck::default_path() {
            let _ = std::fs::remove_file(path);
        }
        Ok(StepReport::new("Weekly health check is off"))
    }
}

/// `%LOCALAPPDATA%\NewGamePlus\health-check.toml`: the last weekly check.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCheck {
    pub checked_at: String,
    pub issues: usize,
    /// Every finding already shown, so each one opens NGplus only once.
    #[serde(default)]
    pub seen: Vec<String>,
}

impl LastCheck {
    pub fn default_path() -> Result<PathBuf> {
        data_file("health-check.toml")
    }

    pub fn load(path: &Path) -> LastCheck {
        crate::error::read_toml(path).unwrap_or_default()
    }

    pub fn checked(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        chrono::DateTime::parse_from_rfc3339(&self.checked_at).ok()
    }
}

/// One key per finding in the report.
pub fn finding_keys(report: &HealthReport) -> Vec<String> {
    let d = &report.drift;
    let mut keys: Vec<String> = d
        .startup
        .iter()
        .map(|s| format!("startup:{}", s.key()))
        .chain(d.services.iter().map(|s| format!("service:{}", s.name)))
        .chain(d.tasks.iter().map(|t| format!("task:{}", t.path)))
        .chain(
            d.programs
                .iter()
                .map(|p| format!("program:{}|{}", p.name, p.publisher)),
        )
        .chain(report.apps_back.iter().map(|a| format!("app:{}", a.id)))
        .chain(
            report
                .tweaks_reset
                .iter()
                .map(|(id, _)| format!("tweak:{id}")),
        )
        .map(|k| k.to_lowercase())
        .collect();
    if report.now.low_disk() {
        keys.push("disk:low".into());
    }
    keys.sort();
    keys.dedup();
    keys
}

/// Records a weekly check and says whether to open NGplus: only when a
/// finding wasn't there last time. Findings that went away are forgotten,
/// so they count as new if they come back.
pub fn record_check(path: &Path, report: &HealthReport, now: &str) -> Result<bool> {
    let last = LastCheck::load(path);
    let keys = finding_keys(report);
    let open = keys.iter().any(|k| !last.seen.contains(k));
    let next = LastCheck {
        checked_at: now.to_string(),
        issues: report.issue_count(),
        seen: keys,
    };
    if let Some(dir) = path.parent() {
        crate::error::create_dir_all(dir)?;
    }
    crate::error::write_toml(path, &next)?;
    Ok(open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::{Drift, Snapshot, StartupItem};

    fn report(startup: &[&str]) -> HealthReport {
        HealthReport {
            now: Snapshot {
                disk_free: 400_000_000_000,
                disk_total: 1_000_000_000_000,
                ..Default::default()
            },
            baseline_taken: Some("2026-11-01T00:00:00Z".into()),
            drift: Drift {
                startup: startup
                    .iter()
                    .map(|n| StartupItem {
                        location: "HKCU Run".into(),
                        name: (*n).into(),
                        command: String::new(),
                    })
                    .collect(),
                ..Default::default()
            },
            apps_back: Vec::new(),
            tweaks_reset: Vec::new(),
            changes: Vec::new(),
        }
    }

    #[test]
    fn xml_is_valid_and_escapes_the_path() {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let xml = task_xml(Path::new(r"D:\Tools & Co\ngplus.exe"), start);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let text = |tag: &str| {
            doc.descendants()
                .find(|n| n.has_tag_name(tag))
                .and_then(|n| n.text())
                .unwrap()
                .to_string()
        };
        assert_eq!(text("Command"), r"D:\Tools & Co\ngplus.exe");
        assert_eq!(text("Arguments"), "health --scheduled");
        assert_eq!(text("StartBoundary"), "2026-12-06T12:00:00");
        assert_eq!(text("RunLevel"), "LeastPrivilege");
        assert_eq!(text("StartWhenAvailable"), "true");
        assert!(text("Description").starts_with(MARKER));
    }

    #[test]
    fn first_run_is_the_next_sunday() {
        let d = |m, day| chrono::NaiveDate::from_ymd_opt(2026, m, day).unwrap();
        assert_eq!(next_sunday(d(11, 30)), d(12, 6), "Monday");
        assert_eq!(next_sunday(d(12, 5)), d(12, 6), "Saturday");
        assert_eq!(next_sunday(d(12, 6)), d(12, 13), "a Sunday waits a week");
    }

    #[test]
    fn our_task_is_recognised() {
        assert!(is_our_task(r"\NGplus weekly health check"));
        assert!(is_our_task(r"\NGplus weekly health check"));
        assert!(!is_our_task(r"\Other task"));
    }

    #[test]
    fn opens_only_for_new_findings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("health-check.toml");
        assert!(
            !record_check(&path, &report(&[]), "t1").unwrap(),
            "nothing found"
        );
        assert!(
            record_check(&path, &report(&["A"]), "t2").unwrap(),
            "A is new"
        );
        assert!(
            !record_check(&path, &report(&["A"]), "t3").unwrap(),
            "A again"
        );
        assert!(
            record_check(&path, &report(&["A", "B"]), "t4").unwrap(),
            "B is new"
        );
        assert!(
            !record_check(&path, &report(&["B"]), "t5").unwrap(),
            "A went away"
        );
        assert!(
            record_check(&path, &report(&["A", "B"]), "t6").unwrap(),
            "A came back"
        );
        let last = LastCheck::load(&path);
        assert_eq!(last.checked_at, "t6");
        assert_eq!(last.issues, 2);
    }
}
