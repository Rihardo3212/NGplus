//! Apps: back up the list of installed apps with winget, and reinstall them
//! after the reset. Apps winget can't install go into `manual.txt`.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, ManualItem, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;

const APPS_DATA: &str = include_str!("../../../data/apps.toml");

#[derive(Deserialize)]
struct AppsData {
    manual_ignore: Vec<String>,
    #[serde(default)]
    driver_ignore: Vec<String>,
    #[serde(default)]
    id_ignore: Vec<String>,
    #[serde(default)]
    known: Vec<KnownApp>,
}

#[derive(Deserialize)]
struct KnownApp {
    name: String,
    id: String,
}

/// Name patterns from `data/apps.toml`, built once.
struct Rules {
    ignore: globset::GlobSet,
    id_ignore: globset::GlobSet,
    known: Vec<(globset::GlobMatcher, String)>,
}

fn glob(pattern: &str) -> Option<globset::Glob> {
    globset::GlobBuilder::new(pattern)
        .case_insensitive(true)
        .literal_separator(false)
        .build()
        .ok()
}

fn rules() -> &'static Rules {
    static RULES: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();
    RULES.get_or_init(|| {
        let data: AppsData = toml::from_str(APPS_DATA).expect("data/apps.toml is valid");
        let mut builder = globset::GlobSetBuilder::new();
        for pattern in data.manual_ignore.iter().chain(&data.driver_ignore) {
            if let Some(g) = glob(pattern) {
                builder.add(g);
            }
        }
        let mut ids = globset::GlobSetBuilder::new();
        for pattern in &data.id_ignore {
            if let Some(g) = glob(pattern) {
                ids.add(g);
            }
        }
        Rules {
            ignore: builder.build().expect("ignore patterns build"),
            id_ignore: ids.build().expect("id_ignore patterns build"),
            known: data
                .known
                .iter()
                .filter_map(|k| glob(&k.name).map(|g| (g.compile_matcher(), k.id.clone())))
                .collect(),
        }
    })
}

/// Windows parts and frameworks (`id_ignore` in `data/apps.toml`) that are
/// never saved for reinstalling.
pub fn is_system_package(id: &str) -> bool {
    rules().id_ignore.is_match(id)
}

/// The winget ID for a program winget didn't match, if it is a known app.
pub fn known_id(name: &str) -> Option<&'static str> {
    rules()
        .known
        .iter()
        .find(|(m, _)| m.is_match(name))
        .map(|(_, id)| id.as_str())
}

/// One row of `winget list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedApp {
    pub name: String,
    pub id: String,
    pub version: String,
    /// "winget", "msstore", or empty when no source can install it.
    pub source: String,
}

impl ListedApp {
    /// Installed outside winget (an Add/Remove Programs entry no source knows).
    pub fn is_manual(&self) -> bool {
        self.source.is_empty() && self.id.starts_with(r"ARP\")
    }
}

/// An app saved in the backup (`apps\apps.toml`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SavedApp {
    pub id: String,
    pub name: String,
    pub source: String,
}

/// `apps\apps.toml`: what the backup holds, with display names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedApps {
    pub apps: Vec<SavedApp>,
    pub manual: Vec<ManualApp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualApp {
    pub name: String,
    pub version: String,
}

impl ManualApp {
    /// The version worth showing next to the name: none when Windows says
    /// "Unknown" or the name already ends with it ("SimLab VR Studio 16 16.0.9").
    pub fn shown_version(&self) -> Option<&str> {
        let version = self.version.trim();
        let useless = version.is_empty()
            || version.eq_ignore_ascii_case("unknown")
            || self.name.contains(version);
        (!useless).then_some(version)
    }
}

/// Checks that winget is installed and returns its version.
///
/// Right after a fresh install, winget only appears once the Store has
/// registered App Installer in the background, which can take a while. If
/// it's missing, ask Windows to register it now (the command Microsoft's
/// winget docs give for this) and check again.
pub fn winget_version() -> Result<String> {
    match winget_version_once() {
        Err(Error::NotInstalled(_)) => {
            let registered = process::powershell(
                "Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe",
            );
            if registered.as_ref().is_ok_and(|o| o.success())
                && let Ok(v) = winget_version_once()
            {
                return Ok(v);
            }
            Err(Error::msg(
                "winget is missing or too old. Update \"App Installer\" from the Microsoft Store \
                 (https://apps.microsoft.com/detail/9NBLGGH4NNS1), then try again.",
            ))
        }
        other => other,
    }
}

/// A [`Command`](std::process::Command) for winget that also works when PATH
/// can't find it.
///
/// winget is an app execution alias in `%LOCALAPPDATA%\Microsoft\WindowsApps`.
/// If the user PATH is saved as a plain string instead of an expandable one
/// (some installers do this), its `%USERPROFILE%\...\WindowsApps` entry is
/// never expanded and Windows can't find winget, so use the alias directly.
pub fn winget_command() -> std::process::Command {
    process::command(&winget_program(
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
        // symlink_metadata: an app execution alias is a reparse point that
        // can't be opened as a normal file.
        |p| std::fs::symlink_metadata(p).is_ok(),
    ))
}

/// `winget` when a PATH folder has `winget.exe`, else the WindowsApps alias
/// when it exists, else `winget` (which then reports "not installed").
fn winget_program(
    path_var: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
    exists: impl Fn(&Path) -> bool,
) -> String {
    let on_path = path_var
        .is_some_and(|p| std::env::split_paths(p).any(|dir| exists(&dir.join("winget.exe"))));
    if !on_path && let Some(base) = local_app_data.filter(|b| !b.is_empty()) {
        let alias = Path::new(base).join(r"Microsoft\WindowsApps\winget.exe");
        if exists(&alias) {
            return alias.to_string_lossy().into_owned();
        }
    }
    "winget".into()
}

fn winget_version_once() -> Result<String> {
    let mut cmd = winget_command();
    cmd.arg("--version");
    match process::run(cmd) {
        Ok(out) if out.success() => Ok(out.stdout.trim().to_string()),
        Ok(out) => Err(Error::Command {
            program: "winget".into(),
            message: process::first_line(&out.stderr)
                .unwrap_or("unknown error")
                .into(),
        }),
        Err(e) => Err(e),
    }
}

/// Runs `winget list` and parses the table.
pub fn winget_list() -> Result<Vec<ListedApp>> {
    let mut cmd = winget_command();
    cmd.args([
        "list",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]);
    let out = process::run(cmd)?;
    let apps = parse_list(&out.stdout);
    if apps.is_empty() && !out.success() {
        return Err(Error::Command {
            program: "winget list".into(),
            message: process::first_line(&out.stdout)
                .or(process::first_line(&out.stderr))
                .unwrap_or("no output")
                .into(),
        });
    }
    Ok(apps)
}

/// Removes spinner frames: keeps the text after the last `\r` on each line.
fn clean_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.rsplit('\r').next().unwrap_or("").trim_end().to_string())
        .collect()
}

/// A table line as console cells. winget pads its columns to what they take
/// up on screen, where Chinese, Japanese and Korean letters are two cells
/// wide, so counting letters would cut the row in the wrong places. The
/// second cell of a wide letter is `None`.
fn screen_cells(line: &str) -> Vec<Option<char>> {
    use unicode_width::UnicodeWidthChar;
    let mut cells = Vec::with_capacity(line.len());
    for c in line.chars() {
        match c.width() {
            Some(2) => cells.extend([Some(c), None]),
            // Combining marks and the like take no room of their own.
            Some(0) => {}
            _ => cells.push(Some(c)),
        }
    }
    cells
}

fn blank(cell: &Option<char>) -> bool {
    cell.is_some_and(char::is_whitespace)
}

/// Parses the fixed-width table printed by `winget list`. Works for any UI
/// language, because columns are found from the header layout.
pub fn parse_list(text: &str) -> Vec<ListedApp> {
    let lines = clean_lines(text);
    let Some(dash_index) = lines
        .iter()
        .position(|l| l.len() > 10 && l.chars().all(|c| c == '-'))
    else {
        return Vec::new();
    };
    if dash_index == 0 {
        return Vec::new();
    }
    let header = screen_cells(&lines[dash_index - 1]);
    let mut starts = Vec::new();
    for (i, c) in header.iter().enumerate() {
        if !blank(c) && (i == 0 || blank(&header[i - 1])) {
            starts.push(i);
        }
    }
    if starts.len() < 3 {
        return Vec::new();
    }
    let rows: Vec<Vec<Option<char>>> = lines[dash_index + 1..]
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| screen_cells(l))
        .collect();
    let cell = |row: &[Option<char>], col: usize| -> String {
        let start = starts[col].min(row.len());
        let end = starts
            .get(col + 1)
            .copied()
            .unwrap_or(row.len())
            .min(row.len());
        row[start..end]
            .iter()
            .flatten()
            .collect::<String>()
            .trim()
            .to_string()
    };
    // Column 3 may be "Available" (versions) or "Source"; the last column is
    // "Source" when there are 5.
    let source_col = match starts.len() {
        3 => None,
        4 => {
            let looks_like_versions = rows.iter().any(|r| {
                cell(r, 3)
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit() || c == '<')
            });
            if looks_like_versions { None } else { Some(3) }
        }
        n => Some(n - 1),
    };
    rows.iter()
        .filter(|r| r.len() > starts[1])
        .map(|r| ListedApp {
            name: cell(r, 0),
            id: cell(r, 1),
            version: cell(r, 2),
            source: source_col.map(|c| cell(r, c)).unwrap_or_default(),
        })
        .filter(|a| !a.id.is_empty())
        .collect()
}

/// Package IDs and their source from a `winget export` JSON file.
pub fn parse_export(json: &str) -> Result<Vec<(String, String)>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Export {
        #[serde(default)]
        sources: Vec<Source>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Source {
        #[serde(default)]
        packages: Vec<Package>,
        source_details: Option<SourceDetails>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Package {
        package_identifier: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct SourceDetails {
        name: String,
    }
    let export: Export = serde_json::from_str(json).map_err(|e| Error::parse("winget.json", e))?;
    Ok(export
        .sources
        .into_iter()
        .flat_map(|s| {
            let source = s
                .source_details
                .map(|d| d.name)
                .unwrap_or_else(|| "winget".into());
            s.packages
                .into_iter()
                .map(move |p| (p.package_identifier, source.clone()))
        })
        .collect())
}

/// Programs winget didn't match but that are known apps, with their winget ID.
/// Leaves out IDs that are already in `listed`.
pub fn known_apps(listed: &[ListedApp]) -> Vec<SavedApp> {
    let mut out: Vec<SavedApp> = Vec::new();
    for app in listed.iter().filter(|a| a.is_manual()) {
        let Some(id) = known_id(&app.name) else {
            continue;
        };
        let taken = listed.iter().any(|a| a.id.eq_ignore_ascii_case(id))
            || out.iter().any(|a| a.id.eq_ignore_ascii_case(id));
        if !taken {
            out.push(SavedApp {
                id: id.to_string(),
                name: app.name.clone(),
                source: "winget".into(),
            });
        }
    }
    out
}

/// Apps that must be installed by hand, without runtimes, drivers, known
/// apps and other noise.
pub fn manual_apps(listed: &[ListedApp]) -> Vec<ManualApp> {
    let rules = rules();
    let mut seen = BTreeSet::new();
    let mut out: Vec<ManualApp> = listed
        .iter()
        .filter(|a| a.is_manual() && !rules.ignore.is_match(&a.name) && known_id(&a.name).is_none())
        .filter(|a| seen.insert(a.name.to_lowercase()))
        .map(|a| ManualApp {
            name: a.name.clone(),
            version: a.version.clone(),
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Turns the backup's app list plus the profile into the final install list:
/// adds `extra`, drops `skip`. Order: by name.
pub fn plan_install(saved: &[SavedApp], extra: &[String], skip: &[String]) -> Vec<SavedApp> {
    let skip: BTreeSet<String> = skip.iter().map(|s| s.to_lowercase()).collect();
    let mut out: Vec<SavedApp> = saved
        .iter()
        .filter(|a| !skip.contains(&a.id.to_lowercase()))
        .cloned()
        .collect();
    for id in extra {
        if !skip.contains(&id.to_lowercase()) && !out.iter().any(|a| a.id.eq_ignore_ascii_case(id))
        {
            out.push(SavedApp {
                id: id.clone(),
                name: id.clone(),
                source: "winget".into(),
            });
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn write_manual_txt(path: &Path, manual: &[ManualApp]) -> Result<()> {
    let mut text =
        String::from("# Apps winget can't reinstall. Install these yourself after the reset.\n\n");
    for app in manual {
        match app.shown_version() {
            Some(v) => text.push_str(&format!("{}  ({v})\n", app.name)),
            None => text.push_str(&format!("{}\n", app.name)),
        }
    }
    crate::error::write_string(path, &text)
}

/// Reads `apps\apps.toml` from a backup.
pub fn read_saved(backup: &BackupDir) -> Result<SavedApps> {
    let mut saved: SavedApps = crate::error::read_toml(backup.apps_dir().join("apps.toml"))?;
    // Backups made by older versions may hold Windows parts the current
    // rules leave out; drop them here too.
    saved.apps.retain(|a| !is_system_package(&a.id));
    saved.manual.retain(|m| !rules().ignore.is_match(&m.name));
    Ok(saved)
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: saves the app list.
pub struct AppsBackup {
    backup: BackupDir,
    skip: Vec<String>,
    /// IDs the user unticked (on top of the profile's skip list).
    left_out: Vec<String>,
    listed: Option<Vec<ListedApp>>,
}

impl AppsBackup {
    pub fn new(backup: BackupDir, skip: Vec<String>) -> Self {
        AppsBackup {
            backup,
            skip,
            left_out: Vec::new(),
            listed: None,
        }
    }

    /// Changes where the app list is written (keeps the scan).
    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// Leaves these winget IDs out of the backup (keeps the scan).
    pub fn set_left_out(&mut self, ids: Vec<String>) {
        self.left_out = ids;
    }

    /// Every app that would be saved before anything is left out, as
    /// (winget ID, name), sorted by name. Empty until scanned.
    pub fn choices(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .candidates()
            .into_iter()
            .map(|a| (a.id, a.name))
            .collect();
        out.sort_by_key(|(_, name)| name.to_lowercase());
        out
    }

    fn skipped(&self) -> BTreeSet<String> {
        self.skip
            .iter()
            .chain(&self.left_out)
            .map(|s| s.to_lowercase())
            .collect()
    }

    /// Installable and known apps, minus the profile's skip list only.
    fn candidates(&self) -> Vec<SavedApp> {
        let skip: BTreeSet<String> = self.skip.iter().map(|s| s.to_lowercase()).collect();
        let listed = self.listed.as_deref().unwrap_or_default();
        let mut out: Vec<SavedApp> = listed
            .iter()
            .filter(|a| {
                !a.source.is_empty()
                    && !skip.contains(&a.id.to_lowercase())
                    && !is_system_package(&a.id)
            })
            .map(|a| SavedApp {
                id: a.id.clone(),
                name: a.name.clone(),
                source: a.source.clone(),
            })
            .collect();
        out.extend(
            known_apps(listed)
                .into_iter()
                .filter(|a| !skip.contains(&a.id.to_lowercase())),
        );
        // `winget list` is sorted by name, so the same ID (an app installed
        // for all users and for this one) isn't always next to itself.
        let mut seen = BTreeSet::new();
        out.retain(|a| seen.insert(a.id.to_lowercase()));
        out
    }

    /// Scans installed apps (cached for the preview and the run).
    pub fn scan(&mut self) -> Result<&[ListedApp]> {
        if self.listed.is_none() {
            winget_version()?;
            self.listed = Some(winget_list()?);
        }
        Ok(self.listed.as_deref().unwrap_or_default())
    }

    fn installable(&self) -> Vec<&ListedApp> {
        let skip = self.skipped();
        let mut seen = BTreeSet::new();
        self.listed
            .iter()
            .flatten()
            .filter(|a| {
                !a.source.is_empty()
                    && !skip.contains(&a.id.to_lowercase())
                    && !is_system_package(&a.id)
            })
            .filter(|a| seen.insert(a.id.to_lowercase()))
            .collect()
    }

    /// Known apps winget didn't match, minus the skip and left-out lists.
    fn known(&self) -> Vec<SavedApp> {
        let skip = self.skipped();
        known_apps(self.listed.as_deref().unwrap_or_default())
            .into_iter()
            .filter(|a| !skip.contains(&a.id.to_lowercase()))
            .collect()
    }
}

impl Step for AppsBackup {
    fn title(&self) -> String {
        "Save app list".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        self.scan()?;
        let installable = self.installable();
        let known = self.known();
        let manual = manual_apps(self.listed.as_deref().unwrap_or_default());
        let mut items: Vec<PreviewItem> = installable
            .iter()
            .map(|a| PreviewItem::new(ItemKind::Add, &a.name, &a.id))
            .collect();
        items.extend(
            known
                .iter()
                .map(|a| PreviewItem::new(ItemKind::Add, &a.name, &a.id)),
        );
        items.extend(manual.iter().map(|a| {
            PreviewItem::new(ItemKind::Manual, &a.name, "install by hand after the reset")
        }));
        let left_out: BTreeSet<String> = self.left_out.iter().map(|s| s.to_lowercase()).collect();
        let dropped: Vec<SavedApp> = self
            .candidates()
            .into_iter()
            .filter(|a| left_out.contains(&a.id.to_lowercase()))
            .collect();
        items.extend(dropped.iter().map(|a| {
            PreviewItem::new(
                ItemKind::Warning,
                &a.name,
                "left out; it won't be reinstalled after the reset",
            )
        }));
        let mut summary = format!(
            "{} via winget · {} to install by hand",
            plural(installable.len() + known.len(), "app"),
            manual.len()
        );
        if !dropped.is_empty() {
            summary.push_str(&format!(" · {} left out", dropped.len()));
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        ctx.progress(0.05, "Listing installed apps…");
        self.scan()?;
        ctx.check_cancelled()?;
        crate::error::create_dir_all(self.backup.apps_dir())?;

        ctx.progress(0.3, "Exporting with winget…");
        let json_path = self.backup.winget_json();
        // Exported next to the old list first: if winget fails, the list
        // from an earlier backup must not pass for today's.
        let fresh = json_path.with_file_name("winget-new.json");
        let _ = std::fs::remove_file(&fresh);
        let mut cmd = winget_command();
        cmd.arg("export")
            .arg("-o")
            .arg(&fresh)
            .args(["--accept-source-agreements", "--disable-interactivity"]);
        let out = process::run(cmd)?;
        if !fresh.is_file() {
            return Err(Error::Command {
                program: "winget export".into(),
                message: process::first_line(&out.stdout)
                    .or(process::first_line(&out.stderr))
                    .unwrap_or("no file was written")
                    .into(),
            });
        }
        std::fs::rename(&fresh, &json_path)
            .map_err(|e| Error::io("could not write", &json_path, e))?;
        ctx.log(format!("winget export written to {}", json_path.display()));
        ctx.progress(0.8, "Writing app list…");

        let exported = parse_export(&crate::error::read_to_string(&json_path)?)?;
        let listed = self.listed.as_deref().unwrap_or_default();
        let skip = self.skipped();
        if !self.left_out.is_empty() {
            ctx.log(format!("left out by choice: {}", self.left_out.join(", ")));
        }
        let mut apps: Vec<SavedApp> = exported
            .into_iter()
            .filter(|(id, _)| !skip.contains(&id.to_lowercase()) && !is_system_package(id))
            .map(|(id, source)| {
                let name = listed
                    .iter()
                    .find(|a| a.id.eq_ignore_ascii_case(&id))
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| id.clone());
                SavedApp { id, name, source }
            })
            .collect();
        apps.extend(self.known());
        apps.sort();
        apps.dedup_by(|a, b| a.id.eq_ignore_ascii_case(&b.id));
        let manual = manual_apps(listed);

        write_manual_txt(&self.backup.manual_txt(), &manual)?;
        let saved = SavedApps {
            apps: apps.clone(),
            manual: manual.clone(),
        };
        crate::error::write_toml(self.backup.apps_dir().join("apps.toml"), &saved)?;

        let mut manifest = self.backup.manifest_or_new();
        manifest.apps = Some(apps.len());
        manifest.manual_apps = Some(manual.len());
        manifest.touch();
        self.backup.write_manifest(&manifest)?;

        ctx.log(format!(
            "saved {} and {} to install by hand",
            plural(apps.len(), "app"),
            manual.len()
        ));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} saved · {} to install by hand",
            plural(apps.len(), "app"),
            manual.len()
        ));
        report.manual = manual
            .into_iter()
            .map(|m| ManualItem {
                name: m.name,
                detail: "Not available through winget".into(),
                url: None,
            })
            .collect();
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// winget exit codes that mean "it's already there".
pub(crate) const ALREADY_INSTALLED: [i32; 2] = [
    0x8A15_002B_u32 as i32, // UPDATE_NOT_APPLICABLE
    0x8A15_0061_u32 as i32, // PACKAGE_ALREADY_INSTALLED
];

/// Exit codes that mean "installed; restart Windows to finish": winget's
/// INSTALL_REBOOT_REQUIRED_TO_FINISH and INSTALL_REBOOT_INITIATED, and an
/// installer's own 3010 / 1641 in case one comes through as is.
pub(crate) const INSTALLED_NEEDS_RESTART: [i32; 4] =
    [0x8A15_0109_u32 as i32, 0x8A15_010B_u32 as i32, 3010, 1641];

/// An install that shows no progress this long is stopped (an installer
/// waiting on a hidden window). Big installers can sit on one line for a
/// while, so this is generous.
const INSTALL_IDLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(45 * 60);

/// winget refuses to run the installer with admin rights: the package's
/// manifest says so (INSTALLER_PROHIBITS_ELEVATION), or it is a user-scope
/// package admin may not touch (ADMIN_CONTEXT_ACTION_PROHIBITED).
pub(crate) const NOT_AS_ADMIN: [i32; 2] = [0x8A15_0056_u32 as i32, 0x8A15_007D_u32 as i32];

/// SOURCE_DATA_MISSING: winget's package list isn't there yet (seen right
/// after the first sign-in on a fresh Windows, while App Installer is still
/// setting itself up). `winget source update` fixes it.
const SOURCE_DATA_MISSING: i32 = 0x8A15_000F_u32 as i32;

/// How one app install ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallOutcome {
    Installed,
    /// Installed, but Windows needs a restart to finish it.
    InstalledNeedsRestart,
    AlreadyInstalled,
    /// The package must not be installed with admin rights; install it
    /// without them.
    NotAsAdmin,
    Failed(String),
}

fn outcome_for(code: Option<i32>, last_line: &str) -> InstallOutcome {
    match code {
        Some(0) => InstallOutcome::Installed,
        Some(code) if INSTALLED_NEEDS_RESTART.contains(&code) => {
            InstallOutcome::InstalledNeedsRestart
        }
        Some(code) if ALREADY_INSTALLED.contains(&code) => InstallOutcome::AlreadyInstalled,
        Some(code) if NOT_AS_ADMIN.contains(&code) => InstallOutcome::NotAsAdmin,
        Some(code) => InstallOutcome::Failed(if last_line.is_empty() {
            format!("winget exit code 0x{:08X}", code as u32)
        } else {
            last_line.to_string()
        }),
        None => InstallOutcome::Failed("winget stopped unexpectedly".into()),
    }
}

/// After reset: reinstalls the chosen apps one by one.
pub struct AppsRestore {
    apps: Vec<SavedApp>,
    manual: Vec<ManualApp>,
    installed_ids: Option<BTreeSet<String>>,
}

impl AppsRestore {
    /// `apps` is the final list (see [`plan_install`]) after the user's ticks.
    pub fn new(apps: Vec<SavedApp>, manual: Vec<ManualApp>) -> Self {
        AppsRestore {
            apps,
            manual,
            installed_ids: None,
        }
    }

    /// winget IDs this step installs, in order.
    pub fn ids(&self) -> Vec<&str> {
        self.apps.iter().map(|a| a.id.as_str()).collect()
    }

    fn installed(&mut self) -> &BTreeSet<String> {
        self.installed_ids.get_or_insert_with(|| {
            winget_list()
                .map(|l| l.into_iter().map(|a| a.id.to_lowercase()).collect())
                .unwrap_or_default()
        })
    }

    /// Installs through the job's admin helper, so installers that need
    /// admin rights don't each ask for them. Errors when the helper isn't
    /// available (prompt declined, or winget fails there); the caller then
    /// installs without it.
    fn install_as_admin(app: &SavedApp, ctx: &StepContext) -> Result<InstallOutcome> {
        let journal = crate::tweaks::Journal::default_path()?;
        let action = crate::elevate::Action::InstallApp {
            id: app.id.clone(),
            source: app.source.clone(),
        };
        let result =
            crate::elevate::run_elevated_with(vec![action], &journal, Some(ctx.cancel_flag()))?;
        ctx.check_cancelled()?;
        let r = result
            .results
            .into_iter()
            .next()
            .ok_or_else(|| Error::msg("the admin helper gave no answer"))?;
        if !r.ok {
            return Err(Error::msg(r.message));
        }
        serde_json::from_str(&r.message).map_err(|e| Error::parse("admin install result", e))
    }
}

/// Installs one package with winget, with this process's rights. Tries once
/// more after `winget source update` when winget's package list is missing.
pub fn install_package(id: &str, source: &str, cancel: &AtomicBool) -> Result<InstallOutcome> {
    let mut retried = false;
    loop {
        let (code, last) = match winget_install(id, source, cancel) {
            Ok(r) => r,
            // A stalled install fails on its own; the next app still runs.
            Err(Error::Command { message, .. }) => return Ok(InstallOutcome::Failed(message)),
            Err(e) => return Err(e),
        };
        if code == Some(SOURCE_DATA_MISSING) && !retried {
            retried = true;
            let mut cmd = winget_command();
            cmd.args(["source", "update"]);
            let _ = process::run_streaming(cmd, cancel, |_| {});
            continue;
        }
        return Ok(outcome_for(code, &last));
    }
}

/// `winget install`: its exit code and last line of text.
fn winget_install(id: &str, source: &str, cancel: &AtomicBool) -> Result<(Option<i32>, String)> {
    let mut cmd = winget_command();
    cmd.args(["install", "--id", id, "--exact"]);
    if !source.is_empty() {
        cmd.args(["--source", source]);
    }
    cmd.args([
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
        "--silent",
    ]);
    let mut last = String::new();
    let out = process::run_streaming_idle(cmd, cancel, INSTALL_IDLE_LIMIT, |line| {
        // Skip spinner and progress-bar frames.
        if line.chars().any(|c| c.is_alphabetic()) && !line.contains('█') && !line.contains('▒')
        {
            last = line.to_string();
        }
    })?;
    Ok((out.code, last))
}

impl Step for AppsRestore {
    fn title(&self) -> String {
        "Reinstall apps".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        winget_version()?;
        let installed = self.installed().clone();
        let mut items: Vec<PreviewItem> = self
            .apps
            .iter()
            .map(|a| {
                if installed.contains(&a.id.to_lowercase()) {
                    PreviewItem::new(ItemKind::Info, &a.name, "already installed")
                } else {
                    // Installed with admin rights (one prompt for the job).
                    PreviewItem::new(ItemKind::Add, &a.name, format!("winget install {}", a.id))
                        .admin(true)
                }
            })
            .collect();
        items.extend(
            self.manual
                .iter()
                .map(|m| PreviewItem::new(ItemKind::Manual, &m.name, "install this yourself")),
        );
        let to_install = self
            .apps
            .iter()
            .filter(|a| !installed.contains(&a.id.to_lowercase()))
            .count();
        Ok(Preview {
            summary: format!(
                "Install {} · {} already installed",
                plural(to_install, "app"),
                self.apps.len() - to_install
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        winget_version()?;
        // Ask winget again: a step before this one (Talon) can remove apps
        // that were installed when the preview was made.
        self.installed_ids = None;
        let installed = self.installed().clone();
        let total = self.apps.len().max(1);
        let (mut ok, mut skipped) = (0, 0);
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut retry: Vec<String> = Vec::new();
        let mut needs_restart: Vec<String> = Vec::new();
        // Through the admin helper until that isn't possible; NGplus run
        // as admin installs directly.
        let mut as_admin = !crate::elevate::is_elevated();
        for (i, app) in self.apps.iter().enumerate() {
            ctx.check_cancelled()?;
            ctx.progress(
                i as f32 / total as f32,
                format!("{} of {} · Installing {}…", i + 1, total, app.name),
            );
            if installed.contains(&app.id.to_lowercase()) {
                ctx.log(format!("{} already installed", app.id));
                skipped += 1;
                continue;
            }
            let cancel = ctx.cancel_flag();
            let outcome = if as_admin {
                match Self::install_as_admin(app, ctx) {
                    Ok(InstallOutcome::NotAsAdmin) => {
                        ctx.log(format!(
                            "{} can't be installed as admin; installing it normally",
                            app.id
                        ));
                        install_package(&app.id, &app.source, cancel)?
                    }
                    Ok(o) => o,
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => {
                        ctx.check_cancelled()?;
                        ctx.log(format!(
                            "installing without the admin helper ({e}); installers may ask for admin rights themselves"
                        ));
                        as_admin = false;
                        install_package(&app.id, &app.source, cancel)?
                    }
                }
            } else {
                install_package(&app.id, &app.source, cancel)?
            };
            match outcome {
                InstallOutcome::Installed => {
                    ctx.log(format!("{} installed", app.id));
                    ok += 1;
                }
                InstallOutcome::InstalledNeedsRestart => {
                    ctx.log(format!("{} installed; restart Windows to finish", app.id));
                    ok += 1;
                    needs_restart.push(app.name.clone());
                }
                InstallOutcome::AlreadyInstalled => {
                    ctx.log(format!("{} already installed", app.id));
                    skipped += 1;
                }
                InstallOutcome::NotAsAdmin => {
                    let why = "winget won't install it with admin rights, and NGplus has them"
                        .to_string();
                    ctx.log(format!("{} failed: {why}", app.id));
                    failed.push((app.name.clone(), why));
                    retry.push(app.id.clone());
                }
                InstallOutcome::Failed(why) => {
                    ctx.log(format!("{} failed: {why}", app.id));
                    failed.push((app.name.clone(), why));
                    retry.push(app.id.clone());
                }
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} installed · {} already there · {} failed",
            ok,
            skipped,
            failed.len()
        ));
        if !needs_restart.is_empty() {
            report.reboot_needed = true;
            report.warnings.push(format!(
                "Restart Windows to finish installing {}",
                needs_restart.join(", ")
            ));
        }
        report.manual = self
            .manual
            .iter()
            .map(|m| ManualItem {
                name: m.name.clone(),
                detail: "Not available through winget".into(),
                url: None,
            })
            .collect();
        report.retry = retry;
        for (name, why) in failed {
            report.warnings.push(format!("{name}: {why}"));
            report.manual.push(ManualItem {
                name,
                detail: "winget could not install it; try again or install it yourself".into(),
                url: None,
            });
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn restart_codes_count_as_installed() {
        assert_eq!(outcome_for(Some(0), ""), InstallOutcome::Installed);
        for code in [0x8A15_0109_u32 as i32, 0x8A15_010B_u32 as i32, 3010, 1641] {
            assert_eq!(
                outcome_for(Some(code), "Restart your PC to finish installation."),
                InstallOutcome::InstalledNeedsRestart,
                "{code:#x}"
            );
        }
        // "Restart, then try again" is a failure.
        assert!(matches!(
            outcome_for(Some(0x8A15_010A_u32 as i32), ""),
            InstallOutcome::Failed(_)
        ));
        assert_eq!(
            outcome_for(Some(0x8A15_0061_u32 as i32), ""),
            InstallOutcome::AlreadyInstalled
        );
        assert_eq!(
            outcome_for(Some(1), ""),
            InstallOutcome::Failed("winget exit code 0x00000001".into())
        );
    }

    #[test]
    fn winget_program_uses_path_when_it_finds_winget() {
        let program = winget_program(
            Some(OsStr::new(
                r"C:\Windows;C:\Users\u\AppData\Local\Microsoft\WindowsApps",
            )),
            Some(OsStr::new(r"C:\Users\u\AppData\Local")),
            |p| p == Path::new(r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\winget.exe"),
        );
        assert_eq!(program, "winget");
    }

    #[test]
    fn winget_program_falls_back_to_the_alias_when_path_is_not_expanded() {
        let program = winget_program(
            Some(OsStr::new(
                r"C:\Windows;%USERPROFILE%\AppData\Local\Microsoft\WindowsApps",
            )),
            Some(OsStr::new(r"C:\Users\u\AppData\Local")),
            |p| p == Path::new(r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\winget.exe"),
        );
        assert_eq!(
            program,
            r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\winget.exe"
        );
    }

    #[test]
    fn winget_program_is_plain_winget_when_nothing_is_found() {
        let program = winget_program(
            Some(OsStr::new(r"C:\Windows")),
            Some(OsStr::new(r"C:\Users\u\AppData\Local")),
            |_| false,
        );
        assert_eq!(program, "winget");
        assert_eq!(winget_program(None, None, |_| false), "winget");
    }

    #[test]
    fn system_packages_are_not_saved() {
        for id in [
            "Microsoft.AppInstaller",
            "Microsoft.VCLibs.Desktop.14",
            "microsoft.vclibs.14",
            "Microsoft.WindowsAppRuntime.1.8",
            "Microsoft.UI.Xaml.2.8",
            // Seen in a backup of a fresh Windows 11 26300.
            "Microsoft.DotNet.Native.Runtime",
            "Microsoft.Edge",
            "Microsoft.OneDrive",
        ] {
            assert!(is_system_package(id), "{id}");
        }
        for id in [
            "7zip.7zip",
            "Microsoft.VisualStudioCode",
            "Microsoft.VCRedist.2015+.x64",
            "Microsoft.EdgeDriver",
        ] {
            assert!(!is_system_package(id), "{id}");
        }
    }

    const LIST: &str = "   - \r   \\ \r\
Name                       Id                                         Version     Available Source
----------------------------------------------------------------------------------------------------
7-Zip 26.03 (x64)          7zip.7zip                                  26.03       26.04     winget
Example Driver Suite       ARP\\Machine\\X64\\{AAAA-BBBB}                 1.2.3
Example Store App          MSIX\\Example.App_1.0.0.0_x64__abc          1.0.0.0
Microsoft Visual C++ 2015  ARP\\Machine\\X64\\{CCCC}                      14.40
Notepad++ (64-bit x64)     Notepad++.Notepad++                        8.7                   winget
Example Game Launcher      ARP\\User\\X64\\ExampleLauncher                 2.0
";

    #[test]
    fn wide_letters_dont_shift_the_columns() {
        // As winget prints it: each of these letters takes two cells.
        let text = "\
Name                 Id                   Version Source
---------------------------------------------------------
微信                 Tencent.WeChat       4.0.1   winget
網易雲音樂 3.1       NetEase.CloudMusic   3.1     winget
Steam                Valve.Steam          2.10    winget
";
        let apps = parse_list(text);
        let ids: Vec<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["Tencent.WeChat", "NetEase.CloudMusic", "Valve.Steam"]);
        assert_eq!(apps[0].name, "微信");
        assert_eq!(apps[1].version, "3.1");
        assert!(apps.iter().all(|a| a.source == "winget"));
    }

    #[test]
    fn an_app_listed_twice_is_counted_once() {
        let listed = |name: &str, id: &str| ListedApp {
            name: name.into(),
            id: id.into(),
            version: "1".into(),
            source: "winget".into(),
        };
        let mut step = AppsBackup::new(BackupDir::new("."), Vec::new());
        // For all users and for this one, with another app in between.
        step.listed = Some(vec![
            listed("Example", "Example.App"),
            listed("Middle", "Middle.App"),
            listed("Example (User)", "example.app"),
        ]);
        assert_eq!(step.candidates().len(), 2);
        assert_eq!(step.installable().len(), 2);
    }

    #[test]
    fn parses_list_table_with_spinner() {
        let apps = parse_list(LIST);
        assert_eq!(apps.len(), 6);
        assert_eq!(apps[0].name, "7-Zip 26.03 (x64)");
        assert_eq!(apps[0].id, "7zip.7zip");
        assert_eq!(apps[0].version, "26.03");
        assert_eq!(apps[0].source, "winget");
        assert_eq!(apps[1].source, "");
        assert!(apps[1].is_manual());
        assert!(!apps[2].is_manual(), "MSIX apps are not manual");
        assert_eq!(apps[4].source, "winget");
    }

    #[test]
    fn parses_list_without_available_column() {
        let text = "\
Name            Id                 Version  Source
--------------------------------------------------
Git             Git.Git            2.50.0   winget
Some Tool       ARP\\Machine\\X64\\x  1.0
";
        let apps = parse_list(text);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].source, "winget");
        assert_eq!(apps[1].source, "");
    }

    #[test]
    fn empty_or_garbage_list_is_empty() {
        assert!(parse_list("No installed package found matching input criteria.").is_empty());
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn manual_list_skips_runtimes_and_duplicates() {
        let mut apps = parse_list(LIST);
        apps.push(apps[1].clone());
        let manual = manual_apps(&apps);
        let names: Vec<&str> = manual.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Example Driver Suite", "Example Game Launcher"]);
    }

    fn arp(name: &str) -> ListedApp {
        ListedApp {
            name: name.into(),
            id: format!(r"ARP\Machine\X64\{name}"),
            version: "1.0".into(),
            source: String::new(),
        }
    }

    #[test]
    fn known_apps_get_their_winget_id() {
        let listed = vec![
            arp("Discord"),
            arp("Python 3.12.10"),
            arp("Some Indie Game"),
            arp("NVIDIA Graphics Driver 999.99"),
        ];
        let known = known_apps(&listed);
        let ids: Vec<&str> = known.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["Discord.Discord", "Python.Python.3.12"]);
        let manual: Vec<String> = manual_apps(&listed).into_iter().map(|m| m.name).collect();
        assert_eq!(
            manual,
            ["Some Indie Game"],
            "drivers and known apps are not manual"
        );
    }

    #[test]
    fn known_app_already_matched_by_winget_is_not_added_twice() {
        let mut listed = vec![arp("Steam")];
        listed.push(ListedApp {
            name: "Steam".into(),
            id: "Valve.Steam".into(),
            version: "2.10".into(),
            source: "winget".into(),
        });
        assert!(known_apps(&listed).is_empty());
    }

    #[test]
    fn parses_winget_export() {
        let json = r#"{
            "$schema": "https://aka.ms/winget-packages.schema.2.0.json",
            "Sources": [
              { "Packages": [ {"PackageIdentifier": "7zip.7zip"}, {"PackageIdentifier": "Git.Git"} ],
                "SourceDetails": {"Name": "winget", "Identifier": "Microsoft.Winget.Source_8wekyb3d8bbwe"} },
              { "Packages": [ {"PackageIdentifier": "9NKSQGP7F2NH"} ],
                "SourceDetails": {"Name": "msstore"} }
            ]}"#;
        let ids = parse_export(json).unwrap();
        assert_eq!(
            ids,
            [
                ("7zip.7zip".to_string(), "winget".to_string()),
                ("Git.Git".to_string(), "winget".to_string()),
                ("9NKSQGP7F2NH".to_string(), "msstore".to_string()),
            ]
        );
    }

    #[test]
    fn install_plan_applies_extra_and_skip() {
        let saved = vec![
            SavedApp {
                id: "Git.Git".into(),
                name: "Git".into(),
                source: "winget".into(),
            },
            SavedApp {
                id: "7zip.7zip".into(),
                name: "7-Zip".into(),
                source: "winget".into(),
            },
        ];
        let plan = plan_install(
            &saved,
            &["Valve.Steam".into(), "git.git".into()],
            &["7ZIP.7ZIP".into()],
        );
        let ids: Vec<&str> = plan.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["Git.Git", "Valve.Steam"]);
    }

    #[test]
    fn apps_can_be_left_out() {
        let app = |name: &str, id: &str| ListedApp {
            name: name.into(),
            id: id.into(),
            version: "1".into(),
            source: "winget".into(),
        };
        let mut step = AppsBackup::new(BackupDir::new("."), vec!["Skip.Me".into()]);
        step.listed = Some(vec![
            app("VLC", "VideoLAN.VLC"),
            app("7-Zip", "7zip.7zip"),
            app("Skipped", "Skip.Me"),
        ]);
        let ids: Vec<String> = step.choices().into_iter().map(|(id, _)| id).collect();
        assert_eq!(
            ids,
            ["7zip.7zip", "VideoLAN.VLC"],
            "profile skips stay hidden"
        );

        step.set_left_out(vec!["videolan.vlc".into()]);
        let p = step.preview().unwrap();
        let add: Vec<&str> = p
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Add)
            .map(|i| i.label.as_str())
            .collect();
        assert_eq!(add, ["7-Zip"]);
        assert!(
            p.items
                .iter()
                .any(|i| i.kind == ItemKind::Warning && i.label == "VLC")
        );
        assert!(p.summary.ends_with("1 left out"), "{}", p.summary);
        assert_eq!(step.choices().len(), 2, "left-out apps can be ticked again");
    }

    #[test]
    fn old_backups_drop_windows_parts() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let saved = SavedApps {
            apps: vec![
                SavedApp {
                    id: "Microsoft.Edge".into(),
                    name: "Microsoft Edge".into(),
                    source: "winget".into(),
                },
                SavedApp {
                    id: "7zip.7zip".into(),
                    name: "7-Zip".into(),
                    source: "winget".into(),
                },
            ],
            manual: vec![
                ManualApp {
                    name: "Microsoft Windows Application Compatibi…".into(),
                    version: "1".into(),
                },
                ManualApp {
                    name: "Old Tool".into(),
                    version: "2".into(),
                },
            ],
        };
        crate::error::write_toml(backup.apps_dir().join("apps.toml"), &saved).unwrap();
        let read = read_saved(&backup).unwrap();
        assert_eq!(read.apps.len(), 1);
        assert_eq!(read.apps[0].id, "7zip.7zip");
        assert_eq!(read.manual.len(), 1);
        assert_eq!(read.manual[0].name, "Old Tool");
    }

    #[test]
    fn manual_txt_lists_apps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual.txt");
        write_manual_txt(
            &path,
            &[
                ManualApp {
                    name: "Thing".into(),
                    version: "1.0".into(),
                },
                ManualApp {
                    name: "Some Game".into(),
                    version: "Unknown".into(),
                },
                ManualApp {
                    name: "VR Studio 16 16.0.9".into(),
                    version: "16.0.9".into(),
                },
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("Thing  (1.0)"));
        assert!(text.contains("\nSome Game\n"));
        assert!(!text.contains("Unknown"));
        assert!(text.contains("\nVR Studio 16 16.0.9\n"));
    }
}
