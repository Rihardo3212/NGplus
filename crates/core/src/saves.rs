//! Game saves, backed up and restored by [Ludusavi](https://github.com/mtkennerly/ludusavi).
//!
//! Ludusavi isn't bundled. It is found next to `ngplus.exe`, in the backup's
//! `tools\` folder, on PATH or in winget's folders, and downloaded with winget
//! when it is missing. NGplus runs it with `--api` and reads the JSON.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::folders::FoldersRestore;
use crate::goldberg::GoldbergSave;
use crate::job::{ItemKind, Preview, PreviewItem, SpaceNeed, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::process;

const TOOLS_DATA: &str = include_str!("../../../data/tools.toml");

/// Where Ludusavi comes from (`data/tools.toml`).
#[derive(Debug, Clone, Deserialize)]
pub struct LudusaviInfo {
    pub winget_id: String,
    pub exe: String,
    pub homepage: String,
}

pub fn ludusavi_info() -> LudusaviInfo {
    #[derive(Deserialize)]
    struct Tools {
        ludusavi: LudusaviInfo,
    }
    toml::from_str::<Tools>(TOOLS_DATA)
        .expect("data/tools.toml is valid")
        .ludusavi
}

// ---------------------------------------------------------------------------
// Finding and installing Ludusavi

/// Looks for `ludusavi.exe`: next to `ngplus.exe`, in the backup's `tools\`,
/// on PATH, then in winget's folders.
pub fn find_ludusavi(backup: Option<&BackupDir>) -> Option<PathBuf> {
    let exe = ludusavi_info().exe;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = crate::paths::exe_dir() {
        candidates.push(dir.join(&exe));
    }
    if let Some(b) = backup {
        candidates.push(b.tools_dir().join(&exe));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let winget = PathBuf::from(local).join("Microsoft").join("WinGet");
        candidates.push(winget.join("Links").join(&exe));
        candidates.extend(winget_package_dirs(&winget.join("Packages")).map(|d| d.join(&exe)));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// `...\WinGet\Packages\mtkennerly.ludusavi_*` folders.
fn winget_package_dirs(packages: &Path) -> impl Iterator<Item = PathBuf> {
    let prefix = format!("{}_", ludusavi_info().winget_id.to_lowercase());
    std::fs::read_dir(packages)
        .into_iter()
        .flatten()
        .flatten()
        .filter(move |e| {
            e.file_name()
                .to_string_lossy()
                .to_lowercase()
                .starts_with(&prefix)
        })
        .map(|e| e.path())
}

/// Downloads Ludusavi with winget and returns where it ended up.
pub fn install_ludusavi(cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> Result<PathBuf> {
    crate::apps::winget_version()?;
    let info = ludusavi_info();
    let mut cmd = crate::apps::winget_command();
    cmd.args([
        "install",
        "--id",
        &info.winget_id,
        "--exact",
        "--source",
        "winget",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
        "--silent",
    ]);
    let out = process::run_streaming(cmd, cancel, |line| on_line(line))?;
    find_ludusavi(None).ok_or_else(|| Error::Command {
        program: "winget install ludusavi".into(),
        message: match out.code {
            Some(0) => "installed, but ludusavi.exe was not found".into(),
            Some(code) => format!("exit code 0x{:08X}", code as u32),
            None => "stopped unexpectedly".into(),
        },
    })
}

// ---------------------------------------------------------------------------
// Ludusavi's `--api` output

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiOutput {
    #[serde(default)]
    games: BTreeMap<String, ApiGame>,
    #[serde(default)]
    errors: Option<ApiErrors>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiGame {
    #[serde(default)]
    decision: String,
    #[serde(default)]
    change: String,
    #[serde(default)]
    files: BTreeMap<String, ApiEntry>,
    #[serde(default)]
    registry: BTreeMap<String, ApiEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiEntry {
    #[serde(default)]
    change: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    ignored: bool,
    #[serde(default)]
    error: Option<ApiMessage>,
}

#[derive(Debug, Default, Deserialize)]
struct ApiMessage {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiErrors {
    #[serde(default)]
    some_games_failed: Option<bool>,
    #[serde(default)]
    cloud_sync_failed: Option<serde_json::Value>,
    #[serde(default)]
    cloud_conflict: Option<serde_json::Value>,
}

/// How a game's saves compare (backup vs. this PC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    New,
    Different,
    Same,
    Removed,
    Unknown,
}

impl Change {
    fn parse(s: &str) -> Change {
        match s {
            "New" => Change::New,
            "Different" => Change::Different,
            "Same" => Change::Same,
            "Removed" => Change::Removed,
            _ => Change::Unknown,
        }
    }
}

/// A game's change, worked out from its files: Ludusavi calls a game
/// "Different" when a file is merely missing, which is really "New".
fn game_change(g: &ApiGame) -> Change {
    let entries: Vec<Change> = g
        .files
        .values()
        .chain(g.registry.values())
        .filter(|e| !e.ignored)
        .map(|e| Change::parse(&e.change))
        .collect();
    if entries.is_empty() {
        Change::parse(&g.change)
    } else if entries.contains(&Change::Different) {
        Change::Different
    } else if entries.iter().all(|c| *c == Change::Same) {
        Change::Same
    } else {
        Change::New
    }
}

/// One game in a Ludusavi result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSave {
    pub name: String,
    pub bytes: u64,
    pub files: usize,
    pub registry: usize,
    pub change: Change,
    /// Ludusavi skipped it (disabled in its settings).
    pub ignored: bool,
    /// Error messages for files that failed.
    pub errors: Vec<String>,
}

impl GameSave {
    pub fn describe(&self) -> String {
        let mut parts = vec![format_bytes(self.bytes)];
        if self.files > 0 {
            parts.push(plural(self.files, "file"));
        }
        if self.registry > 0 {
            parts.push(plural(self.registry, "registry key"));
        }
        parts.join(" · ")
    }
}

/// A parsed Ludusavi run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavesScan {
    pub games: Vec<GameSave>,
    pub warnings: Vec<String>,
}

impl SavesScan {
    /// Games that will actually be processed.
    pub fn active(&self) -> impl Iterator<Item = &GameSave> {
        self.games.iter().filter(|g| !g.ignored)
    }
    pub fn total_bytes(&self) -> u64 {
        self.active().map(|g| g.bytes).sum()
    }
    pub fn count(&self) -> usize {
        self.active().count()
    }
    pub fn failed(&self) -> Vec<&GameSave> {
        self.games.iter().filter(|g| !g.errors.is_empty()).collect()
    }
    /// Game names, for the UI.
    pub fn names(&self) -> Vec<String> {
        self.active().map(|g| g.name.clone()).collect()
    }
}

/// Parses the JSON that `ludusavi backup|restore --api` prints.
pub fn parse_api(json: &str) -> Result<SavesScan> {
    let out: ApiOutput =
        serde_json::from_str(json).map_err(|e| Error::parse("Ludusavi output", e))?;
    let mut games: Vec<GameSave> = out
        .games
        .into_iter()
        .map(|(name, g)| {
            let active_files = g.files.values().filter(|f| !f.ignored);
            let errors: Vec<String> = g
                .files
                .iter()
                .chain(g.registry.iter())
                .filter(|(_, e)| e.failed)
                .map(|(path, e)| match &e.error {
                    Some(m) if !m.message.is_empty() => format!("{path}: {}", m.message),
                    _ => format!("{path}: failed"),
                })
                .collect();
            GameSave {
                bytes: active_files.clone().map(|f| f.bytes).sum(),
                files: active_files.count(),
                registry: g.registry.values().filter(|r| !r.ignored).count(),
                change: game_change(&g),
                ignored: g.decision == "Ignored",
                errors,
                name,
            }
        })
        .collect();
    games.sort_by_key(|g| g.name.to_lowercase());

    let mut warnings = Vec::new();
    if let Some(errors) = out.errors {
        if errors.cloud_sync_failed.is_some() || errors.cloud_conflict.is_some() {
            warnings.push("Ludusavi's cloud sync didn't run. Local saves are fine.".into());
        }
        if errors.some_games_failed == Some(true) && !games.iter().any(|g| !g.errors.is_empty()) {
            warnings.push("Ludusavi reported that some games failed.".into());
        }
    }
    Ok(SavesScan { games, warnings })
}

// ---------------------------------------------------------------------------
// Running Ludusavi

/// Which Ludusavi settings folder to use. People who already use Ludusavi
/// keep their own settings (custom games, extra folders). Everyone else gets
/// a private one in NGplus's data folder, so nothing is added to their
/// profile. `NGPLUS_LUDUSAVI_CONFIG` overrides both (for tests).
fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NGPLUS_LUDUSAVI_CONFIG") {
        return Some(PathBuf::from(dir));
    }
    let own = std::env::var_os("APPDATA")
        .map(|d| PathBuf::from(d).join("ludusavi").join("config.yaml"))
        .is_some_and(|p| p.is_file());
    if own {
        return None;
    }
    crate::paths::local_data_dir()
        .ok()
        .map(|d| d.join("ludusavi"))
}

/// Where Ludusavi's game list (`manifest.yaml`) may be: the settings folder
/// NGplus runs it with, then Ludusavi's own.
pub(crate) fn manifest_paths() -> Vec<PathBuf> {
    let own = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ludusavi"));
    config_dir()
        .into_iter()
        .chain(own)
        .map(|d| d.join("manifest.yaml"))
        .collect()
}

/// `backup` or `restore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Backup,
    Restore,
}

fn ludusavi_command(
    exe: &Path,
    mode: Mode,
    saves_dir: &Path,
    preview: bool,
) -> std::process::Command {
    ludusavi_command_with(exe, mode, saves_dir, preview, config_dir())
}

fn ludusavi_command_with(
    exe: &Path,
    mode: Mode,
    saves_dir: &Path,
    preview: bool,
    config: Option<PathBuf>,
) -> std::process::Command {
    let mut cmd = process::command(&exe.to_string_lossy());
    if let Some(dir) = config {
        cmd.arg("--config").arg(dir);
    }
    // Don't fail when offline (right after a reset); use the cached manifest.
    cmd.arg("--try-manifest-update");
    cmd.arg(match mode {
        Mode::Backup => "backup",
        Mode::Restore => "restore",
    });
    if preview {
        cmd.arg("--preview");
    } else {
        cmd.arg("--force");
    }
    cmd.arg("--path").arg(saves_dir);
    cmd.args(["--api", "--no-cloud-sync"]);
    if mode == Mode::Backup && !preview {
        // One plain-folder copy per game, replaced on each backup.
        cmd.args([
            "--format",
            "simple",
            "--full-limit",
            "1",
            "--differential-limit",
            "0",
        ]);
    }
    cmd
}

// ---------------------------------------------------------------------------
// A different Windows user folder after the reset
//
// Ludusavi keeps the literal paths it backed up (`C:/Users/Old/...`) and
// restores to them unless its config has a redirect; it has no command-line
// option for one. So when the user folder changed (a Microsoft account
// folder `alexo` before, a local account `Alex` now), restoring uses a copy
// of the Ludusavi settings with restore redirects added. The user's own
// Ludusavi settings are never changed.
//
// A backup can hold saves of several user folders: a backup updated under a
// new user name keeps the saves of games that weren't played since.

/// Old user folders whose saves go to the one of now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct UserRedirect {
    /// Like `C:/Users/Alex`; empty when nothing needs moving.
    old: Vec<String>,
    new: String,
}

impl UserRedirect {
    fn find(backup: &BackupDir) -> Self {
        let new = std::env::var("USERPROFILE").unwrap_or_default();
        Self::to(&new.replace('\\', "/"), backed_up_user_folders(backup))
    }

    fn to(new: &str, mut old: Vec<String>) -> Self {
        old.retain(|o| !new.is_empty() && !same_folder_name(o, new));
        UserRedirect {
            old,
            new: new.into(),
        }
    }
}

/// Windows ignores the case of folder names, also outside ASCII.
fn same_folder_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Every user folder the backup has saves from, like `C:/Users/Alex`: the
/// manifest has the one of the last backup, Ludusavi's mapping files the one
/// of each game.
fn backed_up_user_folders(backup: &BackupDir) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |folder: String| {
        if !found.iter().any(|f| same_folder_name(f, &folder)) {
            found.push(folder);
        }
    };
    let mut games: Vec<PathBuf> = std::fs::read_dir(backup.saves_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("mapping.yaml"))
        .collect();
    games.sort();
    for file in games {
        match std::fs::read_to_string(&file) {
            Ok(text) => user_folders_in_mapping(&text).for_each(&mut add),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(%e, "could not read {}", file.display()),
        }
    }
    // Last, so a folder keeps the spelling Ludusavi looks for.
    if let Some(home) = backup.read_manifest().ok().and_then(|m| m.user_folder) {
        add(home);
    }
    found
}

/// The `X:/Users/<name>` of each file in a Ludusavi `mapping.yaml`, without
/// the folders Windows shares between users.
fn user_folders_in_mapping(text: &str) -> impl Iterator<Item = String> {
    text.lines().filter_map(|line| {
        // A file is a YAML key: plain, quoted, or after `? ` when it's long.
        let key = line.trim();
        let key = key.strip_prefix("? ").unwrap_or(key);
        let path = match key.strip_prefix('\'') {
            Some(quoted) => quoted.replace("''", "'"),
            None => key.trim_start_matches('"').to_string(),
        };
        if !path.starts_with(|c: char| c.is_ascii_alphabetic())
            || !path.get(1..9)?.eq_ignore_ascii_case(":/Users/")
        {
            return None;
        }
        let name = &path[9..9 + path[9..].find('/')?];
        let shared = ["Public", "Default", "Default User", "All Users"];
        (!name.is_empty() && !shared.iter().any(|s| s.eq_ignore_ascii_case(name)))
            .then(|| path[..9 + name.len()].to_string())
    })
}

/// Ludusavi's `config.yaml` text with a restore redirect for each old user
/// folder added before the ones it has.
fn add_restore_redirects(config: &str, redirect: &UserRedirect) -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let entry = |indent: &str| {
        let target = quote(&redirect.new);
        redirect
            .old
            .iter()
            .map(|old| {
                format!(
                    "{indent}- kind: restore\n{indent}  source: {}\n{indent}  target: {target}\n",
                    quote(old)
                )
            })
            .collect::<String>()
    };
    let lines: Vec<&str> = config.lines().collect();
    let mut out = String::with_capacity(config.len() + 128);
    let mut done = false;
    for (i, line) in lines.iter().enumerate() {
        if !done && line.trim_end() == "redirects: []" {
            out.push_str("redirects:\n");
            out.push_str(&entry("  "));
            done = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if !done && line.trim_end() == "redirects:" {
            // Match the indentation of the list that follows.
            let next = lines.get(i + 1).copied().unwrap_or("");
            let indent = next
                .find("- ")
                .filter(|&n| next[..n].chars().all(|c| c == ' '))
                .map_or("  ", |n| &next[..n]);
            out.push_str(&entry(indent));
            done = true;
        }
    }
    if !done {
        out.push_str("redirects:\n");
        out.push_str(&entry("  "));
    }
    out
}

/// A Ludusavi settings folder for this restore with the redirects added,
/// made fresh in NGplus's data folder from the settings Ludusavi uses.
fn redirect_config_dir(redirect: &UserRedirect) -> Result<PathBuf> {
    let from = config_dir()
        .or_else(|| std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ludusavi")));
    let dir = redirect_dir()?;
    make_redirect_config(from.as_deref(), &dir, redirect)?;
    Ok(dir)
}

/// NGplus's own temporary Ludusavi config for a new user folder. Only
/// copies live there (config, game list, cache), so it is removed after use.
fn redirect_dir() -> Result<PathBuf> {
    Ok(crate::paths::local_data_dir()
        .map_err(|e| Error::msg(e.to_string()))?
        .join("ludusavi-restore"))
}

/// Removes [`redirect_dir`] when dropped: after the preview, and after the
/// restore whether it worked, failed or was cancelled.
struct RedirectDir(Option<PathBuf>);

impl Drop for RedirectDir {
    fn drop(&mut self) {
        let Some(dir) = &self.0 else { return };
        match std::fs::remove_dir_all(dir) {
            Ok(()) => tracing::info!("removed {}", dir.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(%e, "could not remove {}", dir.display()),
        }
    }
}

fn make_redirect_config(from: Option<&Path>, dir: &Path, redirect: &UserRedirect) -> Result<()> {
    crate::error::create_dir_all(dir)?;
    let mut config = String::new();
    if let Some(from) = from {
        // The game list too, so restoring works offline right after a reset.
        for name in ["manifest.yaml", "cache.yaml"] {
            let file = from.join(name);
            if file.is_file() {
                std::fs::copy(&file, dir.join(name))
                    .map_err(|e| Error::io("could not copy", &file, e))?;
            }
        }
        config = std::fs::read_to_string(from.join("config.yaml")).unwrap_or_default();
    }
    crate::error::write_string(
        dir.join("config.yaml"),
        &add_restore_redirects(&config, redirect),
    )
}

fn run_ludusavi(cmd: std::process::Command, cancel: &AtomicBool) -> Result<SavesScan> {
    let out = process::run_streaming(cmd, cancel, |_| {})?;
    // The JSON is on stdout; run_streaming also returns everything it read.
    match parse_api(&out.stdout) {
        Ok(scan) => Ok(scan),
        Err(e) if out.success() => Err(e),
        Err(_) => Err(Error::Command {
            program: "ludusavi".into(),
            message: process::first_line(&out.stderr)
                .or(process::first_line(&out.stdout))
                .unwrap_or("failed without a message")
                .into(),
        }),
    }
}

/// Size of everything under `dir` (0 if missing).
pub fn dir_size(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Runs Ludusavi for real and reports progress by watching `watch_dir` grow
/// towards `expected` bytes.
fn run_with_progress(
    cmd: std::process::Command,
    ctx: &StepContext,
    watch_dir: Option<&Path>,
    expected: u64,
    verb: &str,
) -> Result<SavesScan> {
    let done = AtomicBool::new(false);
    let cancel = ctx.cancel_flag();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let result = run_ludusavi(cmd, cancel);
            done.store(true, Ordering::Relaxed);
            result
        });
        let start = watch_dir.map(dir_size).unwrap_or(0);
        while !done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            match watch_dir {
                Some(dir) if expected > 0 => {
                    // Ludusavi's own mapping files count too; never show
                    // more than the saves themselves.
                    let now = dir_size(dir).saturating_sub(start).min(expected);
                    let fraction = (now as f32 / expected as f32).min(0.95);
                    ctx.progress(
                        0.1 + fraction * 0.85,
                        format!(
                            "{verb} game saves… {} of {}",
                            format_bytes(now),
                            format_bytes(expected)
                        ),
                    );
                }
                _ => ctx.progress(0.5, format!("{verb} game saves…")),
            }
        }
        worker
            .join()
            .unwrap_or_else(|_| Err(Error::msg("Ludusavi crashed")))
    })
}

fn ensure_ludusavi(exe: &mut Option<PathBuf>, ctx: &StepContext) -> Result<PathBuf> {
    if let Some(path) = exe.as_ref().filter(|p| p.is_file()) {
        return Ok(path.clone());
    }
    ctx.progress(0.02, "Downloading Ludusavi with winget…");
    ctx.log("Ludusavi not found, installing it with winget");
    let path = install_ludusavi(ctx.cancel_flag(), |_| {})?;
    ctx.log(format!("Ludusavi ready at {}", path.display()));
    *exe = Some(path.clone());
    Ok(path)
}

fn ludusavi_missing_items() -> Vec<PreviewItem> {
    let info = ludusavi_info();
    vec![
        PreviewItem::new(
            ItemKind::Add,
            "Ludusavi",
            format!(
                "free game save tool, downloaded with winget ({})",
                info.winget_id
            ),
        ),
        PreviewItem::new(
            ItemKind::Info,
            "Games",
            "found when the backup starts, after Ludusavi is downloaded",
        ),
    ]
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: backs up game saves to `<backup>\saves`, and Goldberg
/// emulator saves (which Ludusavi doesn't know) to `<backup>\goldberg`.
pub struct SavesBackup {
    backup: BackupDir,
    exe: Option<PathBuf>,
    scan: Option<SavesScan>,
    goldberg: Option<Vec<GoldbergSave>>,
    /// Game names the user unticked.
    left_out: Vec<String>,
}

impl SavesBackup {
    pub fn new(backup: BackupDir) -> Self {
        let exe = find_ludusavi(Some(&backup));
        SavesBackup {
            backup,
            exe,
            scan: None,
            goldberg: None,
            left_out: Vec::new(),
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// Leaves these games out of the backup (keeps the scan).
    pub fn set_left_out(&mut self, names: Vec<String>) {
        self.left_out = names;
    }

    fn is_left_out(&self, name: &str) -> bool {
        self.left_out.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// The scanned games that are still ticked. `None` = all of them (or
    /// nothing was scanned), so Ludusavi backs up everything it finds.
    fn chosen_games(&self) -> Option<Vec<String>> {
        let scan = self.scan.as_ref()?;
        if !scan.active().any(|g| self.is_left_out(&g.name)) {
            return None;
        }
        Some(
            scan.active()
                .filter(|g| !self.is_left_out(&g.name))
                .map(|g| g.name.clone())
                .collect(),
        )
    }

    /// Goldberg emulator save folders, looked for once.
    fn goldberg_saves(&mut self) -> &[GoldbergSave] {
        self.goldberg.get_or_insert_with(|| {
            crate::goldberg::find(
                &crate::goldberg::roots(),
                crate::goldberg::names_from_ludusavi,
            )
        })
    }

    /// The Goldberg folders that are still ticked.
    fn chosen_goldberg(&self) -> Vec<&GoldbergSave> {
        self.goldberg
            .iter()
            .flatten()
            .filter(|g| !self.is_left_out(&g.name))
            .collect()
    }

    /// Whether Ludusavi is already on this PC.
    pub fn has_ludusavi(&self) -> bool {
        self.exe.is_some()
    }

    /// What Ludusavi found in the last preview.
    pub fn scan(&self) -> Option<&SavesScan> {
        self.scan.as_ref()
    }

    /// Every game save the last preview found, ticked or not: Ludusavi's,
    /// then the Goldberg emulator's.
    pub fn games(&self) -> Vec<GameSave> {
        self.scan
            .iter()
            .flat_map(|s| s.active().cloned())
            .chain(self.goldberg.iter().flatten().map(GoldbergSave::to_game))
            .collect()
    }

    /// How many of [`Self::games`] are Goldberg emulator saves.
    pub fn goldberg_count(&self) -> usize {
        self.goldberg.as_ref().map_or(0, Vec::len)
    }
}

impl Step for SavesBackup {
    fn title(&self) -> String {
        "Back up game saves".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        let mut needs = Vec::new();
        if let Some(scan) = &self.scan {
            // The scan compares with the backup already there: games that
            // are the same take no new room.
            let bytes = scan
                .active()
                .filter(|g| !self.is_left_out(&g.name) && g.change != Change::Same)
                .map(|g| g.bytes)
                .sum();
            needs.push(SpaceNeed {
                path: self.backup.saves_dir(),
                bytes,
            });
        }
        let goldberg = self.chosen_goldberg();
        if !goldberg.is_empty() {
            let base = self.backup.goldberg_dir();
            needs.push(SpaceNeed {
                bytes: crate::goldberg::bytes_to_copy(&base, &goldberg),
                path: base,
            });
        }
        needs
    }

    fn preview(&mut self) -> Result<Preview> {
        self.goldberg_saves();
        let mut items = Vec::new();
        let (mut chosen, mut bytes, mut dropped) = (0, 0, 0);
        let mut missing = false;
        let mut found_by_ludusavi = 0;
        match self.exe.clone() {
            None => {
                missing = true;
                items.extend(ludusavi_missing_items());
            }
            Some(exe) => {
                if self.scan.is_none() {
                    let cmd = ludusavi_command(&exe, Mode::Backup, &self.backup.saves_dir(), true);
                    self.scan = Some(run_ludusavi(cmd, &AtomicBool::new(false))?);
                }
                let scan = self.scan.as_ref().expect("just set");
                found_by_ludusavi = scan.count();
                for g in scan.active() {
                    if self.is_left_out(&g.name) {
                        dropped += 1;
                    } else {
                        chosen += 1;
                        bytes += g.bytes;
                        items.push(PreviewItem::new(ItemKind::Add, &g.name, g.describe()));
                    }
                }
                items.extend(
                    scan.warnings
                        .iter()
                        .map(|w| PreviewItem::new(ItemKind::Warning, "Ludusavi", w)),
                );
            }
        }
        for g in self.goldberg.iter().flatten() {
            if self.is_left_out(&g.name) {
                dropped += 1;
            } else {
                chosen += 1;
                bytes += g.bytes();
                items.push(PreviewItem::new(
                    ItemKind::Add,
                    &g.name,
                    format!("{} · Goldberg emulator", g.to_game().describe()),
                ));
            }
        }
        // Left out last, Ludusavi's and Goldberg's alike.
        let left_out = self
            .games()
            .into_iter()
            .filter(|g| self.is_left_out(&g.name))
            .map(|g| {
                PreviewItem::new(
                    ItemKind::Warning,
                    &g.name,
                    "left out; this save is lost in the reset unless the game keeps it online",
                )
            });
        items.extend(left_out);
        if !missing && found_by_ludusavi == 0 && self.goldberg_count() == 0 {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "No game saves found",
                "Ludusavi didn't find saves for any installed game",
            ));
        }
        let mut summary = if missing {
            let mut s = String::from("Ludusavi is needed to find game saves");
            if chosen > 0 {
                s.push_str(&format!(" · {}", crate::goldberg::describe(chosen, bytes)));
            }
            s
        } else {
            format!("{} · {}", plural(chosen, "game"), format_bytes(bytes))
        };
        if dropped > 0 {
            summary.push_str(&format!(" · {dropped} left out"));
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        // Goldberg saves first: plain copies that need no download.
        self.goldberg_saves();
        let goldberg: Vec<GoldbergSave> = self.chosen_goldberg().into_iter().cloned().collect();
        let goldberg_refs: Vec<&GoldbergSave> = goldberg.iter().collect();
        let copied =
            crate::goldberg::back_up(ctx, &self.backup.goldberg_dir(), &goldberg_refs, (0.0, 0.1))?;
        let goldberg_bytes: u64 = goldberg.iter().map(GoldbergSave::bytes).sum();
        ctx.check_cancelled()?;

        let exe = ensure_ludusavi(&mut self.exe, ctx)?;
        ctx.check_cancelled()?;

        // Keep a copy in the backup, so restoring works before winget is ready.
        let tools = self.backup.tools_dir();
        crate::error::create_dir_all(&tools)?;
        let cached = tools.join(ludusavi_info().exe);
        if !same_file(&exe, &cached) {
            std::fs::copy(&exe, &cached)
                .map_err(|e| Error::io("could not copy Ludusavi", &cached, e))?;
            ctx.log(format!("copied Ludusavi to {}", cached.display()));
        }

        let saves = self.backup.saves_dir();
        crate::error::create_dir_all(&saves)?;
        let chosen = self.chosen_games();
        let expected = match (&self.scan, &chosen) {
            (Some(scan), Some(names)) => scan
                .active()
                .filter(|g| names.contains(&g.name))
                .map(|g| g.bytes)
                .sum(),
            (Some(scan), None) => scan.total_bytes(),
            _ => 0,
        };
        let result = if chosen.as_ref().is_some_and(|n| n.is_empty()) {
            ctx.log("every game Ludusavi found was left out");
            SavesScan::default()
        } else {
            ctx.progress(0.1, "Backing up game saves…");
            ctx.log(format!("ludusavi backup → {}", saves.display()));
            let mut cmd = ludusavi_command(&exe, Mode::Backup, &saves, false);
            if let Some(names) = &chosen {
                ctx.log(format!("left out by choice: {}", self.left_out.join(", ")));
                // Positional game names: only these are backed up.
                cmd.arg("--").args(names);
            }
            run_with_progress(cmd, ctx, Some(&saves), expected, "Backing up")?
        };

        let games = result.count() + goldberg.len();
        let total = result.total_bytes() + goldberg_bytes;
        let mut manifest = self.backup.manifest_or_new();
        manifest.games = Some(games);
        manifest.saves_bytes = Some(total);
        manifest.touch();
        self.backup.write_manifest(&manifest)?;
        write_games_txt(&self.backup, &result, &goldberg)?;

        ctx.log(format!(
            "saved {} ({})",
            plural(games, "game"),
            format_bytes(total)
        ));
        ctx.progress(1.0, "Done");
        let mut report = if games == 0 && chosen.as_ref().is_some_and(|n| n.is_empty()) {
            StepReport::new("No game saves chosen")
        } else {
            StepReport::new(format!(
                "{} saved · {}",
                plural(games, "game"),
                format_bytes(total)
            ))
        };
        report.warnings = result.warnings.clone();
        for game in result.failed() {
            report.warnings.push(format!(
                "{}: {}",
                game.name,
                game.errors.first().map(String::as_str).unwrap_or("failed")
            ));
        }
        report
            .warnings
            .extend(crate::folders::error_summary(&copied.errors));
        Ok(report)
    }
}

/// `saves\games.txt`: a readable list of what's in the backup.
fn write_games_txt(backup: &BackupDir, scan: &SavesScan, goldberg: &[GoldbergSave]) -> Result<()> {
    let mut text = String::from("# Games with saves in this backup (made by Ludusavi).\n\n");
    for g in scan.active() {
        text.push_str(&format!("{}  ({})\n", g.name, format_bytes(g.bytes)));
    }
    if !goldberg.is_empty() {
        text.push_str("\n# Goldberg Steam emulator saves (copied by NGplus to ..\\goldberg).\n\n");
        for g in goldberg {
            text.push_str(&format!("{}  ({})\n", g.name, format_bytes(g.bytes())));
        }
    }
    crate::error::write_string(backup.saves_dir().join("games.txt"), &text)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// After reset: puts game saves back where the games expect them.
pub struct SavesRestore {
    backup: BackupDir,
    exe: Option<PathBuf>,
    scan: Option<SavesScan>,
    /// For when the user name changed.
    redirect: UserRedirect,
    /// Goldberg emulator saves, restored by NGplus itself.
    goldberg: Option<FoldersRestore>,
}

impl SavesRestore {
    pub fn new(backup: BackupDir) -> Self {
        let exe = find_ludusavi(Some(&backup));
        let redirect = UserRedirect::find(&backup);
        // Goldberg first; it gets the whole bar when Ludusavi has nothing.
        let span = if Self::has_ludusavi_saves(&backup) {
            (0.0, 0.1)
        } else {
            (0.0, 1.0)
        };
        let goldberg = crate::goldberg::restore_step(&backup, span);
        SavesRestore {
            backup,
            exe,
            scan: None,
            redirect,
            goldberg,
        }
    }

    /// The Ludusavi command, and the temporary config to drop once it ran.
    fn command(&self, exe: &Path, preview: bool) -> Result<(std::process::Command, RedirectDir)> {
        let (config, temp) = if self.redirect.old.is_empty() {
            (config_dir(), RedirectDir(None))
        } else {
            let dir = redirect_config_dir(&self.redirect)?;
            (Some(dir.clone()), RedirectDir(Some(dir)))
        };
        let cmd = ludusavi_command_with(
            exe,
            Mode::Restore,
            &self.backup.saves_dir(),
            preview,
            config,
        );
        Ok((cmd, temp))
    }

    /// Whether the backup holds game saves (Ludusavi's or Goldberg's).
    pub fn has_saves(backup: &BackupDir) -> bool {
        Self::has_ludusavi_saves(backup) || !crate::goldberg::saved(backup).is_empty()
    }

    fn has_ludusavi_saves(backup: &BackupDir) -> bool {
        backup.saves_dir().is_dir()
    }

    fn goldberg_count(&self) -> usize {
        self.goldberg.as_ref().map_or(0, |g| g.folders().len())
    }
}

impl Step for SavesRestore {
    fn title(&self) -> String {
        "Restore game saves".into()
    }

    fn space_needed(&self) -> Vec<SpaceNeed> {
        let mut needs = self
            .goldberg
            .as_ref()
            .map(|g| g.space_needed())
            .unwrap_or_default();
        if let (Some(scan), Some(home)) = (&self.scan, std::env::var_os("USERPROFILE")) {
            let bytes = scan
                .active()
                .filter(|g| g.change != Change::Same)
                .map(|g| g.bytes)
                .sum();
            needs.push(SpaceNeed {
                path: PathBuf::from(home),
                bytes,
            });
        }
        needs
    }

    fn preview(&mut self) -> Result<Preview> {
        if !Self::has_saves(&self.backup) {
            return Err(Error::msg("This backup has no game saves."));
        }
        let goldberg = match &mut self.goldberg {
            Some(step) => Some(step.preview()?),
            None => None,
        };
        let goldberg_note = (self.goldberg_count() > 0).then(|| {
            let bytes = self
                .goldberg
                .iter()
                .flat_map(|g| g.folders())
                .map(|f| f.bytes)
                .sum();
            crate::goldberg::describe(self.goldberg_count(), bytes)
        });
        let mut items = Vec::new();
        let mut summary = if !Self::has_ludusavi_saves(&self.backup) {
            format!("Restore {}", goldberg_note.clone().unwrap_or_default())
        } else if let Some(exe) = self.exe.clone() {
            self.ludusavi_preview(&exe, &mut items)?
        } else {
            items.extend(ludusavi_missing_items());
            "Ludusavi is needed to restore game saves".into()
        };
        if Self::has_ludusavi_saves(&self.backup)
            && let Some(note) = goldberg_note
        {
            summary.push_str(&format!(" · {note}"));
        }
        if let Some(p) = goldberg {
            items.extend(p.items);
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        if !Self::has_saves(&self.backup) {
            return Err(Error::msg("This backup has no game saves."));
        }
        // Goldberg first: plain copies that need no download.
        let mut warnings = Vec::new();
        if let Some(step) = &mut self.goldberg {
            ctx.log(format!(
                "restoring Goldberg emulator saves from {}",
                self.backup.goldberg_dir().display()
            ));
            let report = step.run(ctx)?;
            ctx.log(format!("Goldberg emulator saves: {}", report.summary));
            warnings = report.warnings;
            ctx.check_cancelled()?;
        }
        let goldberg_bytes: u64 = self
            .goldberg
            .iter()
            .flat_map(|g| g.folders())
            .map(|f| f.bytes)
            .sum();

        let result = if Self::has_ludusavi_saves(&self.backup) {
            let exe = ensure_ludusavi(&mut self.exe, ctx)?;
            ctx.check_cancelled()?;
            ctx.progress(0.1, "Restoring game saves…");
            ctx.log(format!(
                "ludusavi restore ← {}",
                self.backup.saves_dir().display()
            ));
            let new = &self.redirect.new;
            for old in &self.redirect.old {
                ctx.log(format!("saves from {old} go to {new} (new user folder)"));
            }
            let (cmd, temp) = self.command(&exe, false)?;
            let result = run_with_progress(cmd, ctx, None, 0, "Restoring");
            drop(temp);
            result?
        } else {
            SavesScan::default()
        };
        let games = result.count() + self.goldberg_count();
        ctx.log(format!("restored {}", plural(games, "game")));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} restored · {}",
            plural(games, "game"),
            format_bytes(result.total_bytes() + goldberg_bytes)
        ));
        report.warnings = result.warnings.clone();
        for game in result.failed() {
            report.warnings.push(format!(
                "{}: {}",
                game.name,
                game.errors.first().map(String::as_str).unwrap_or("failed")
            ));
        }
        report.warnings.extend(warnings);
        Ok(report)
    }
}

impl SavesRestore {
    /// Ludusavi's half of the preview, into an empty `items`; returns the
    /// summary.
    fn ludusavi_preview(&mut self, exe: &Path, items: &mut Vec<PreviewItem>) -> Result<String> {
        if self.scan.is_none() {
            let (cmd, _temp) = self.command(exe, true)?;
            self.scan = Some(run_ludusavi(cmd, &AtomicBool::new(false))?);
        }
        let scan = self.scan.as_ref().expect("just set");
        let new = &self.redirect.new;
        for old in &self.redirect.old {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "New user folder",
                format!(
                    "saves from {} go to {}",
                    old.replace('/', "\\"),
                    new.replace('/', "\\")
                ),
            ));
        }
        let (mut add, mut replace, mut same) = (0, 0, 0);
        for g in scan.active() {
            match g.change {
                Change::Same => {
                    same += 1;
                    items.push(PreviewItem::new(
                        ItemKind::Info,
                        &g.name,
                        "already up to date",
                    ));
                }
                Change::Different => {
                    replace += 1;
                    items.push(PreviewItem::new(
                        ItemKind::Change,
                        &g.name,
                        format!("replaces the saves on this PC · {}", g.describe()),
                    ));
                }
                _ => {
                    add += 1;
                    items.push(PreviewItem::new(ItemKind::Add, &g.name, g.describe()));
                }
            }
        }
        if replace > 0 {
            items.insert(
                0,
                PreviewItem::new(
                    ItemKind::Warning,
                    "Some saves already exist",
                    format!(
                        "{} on this PC will be replaced by the backup",
                        plural(replace, "game")
                    ),
                ),
            );
        }
        Ok(format!(
            "Restore {} · {} replaced · {} up to date",
            plural(add, "game"),
            replace,
            same
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_restore_config_is_removed_after_use() {
        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("ludusavi-restore");
        let redirect = UserRedirect::to("C:/Users/new", vec!["C:/Users/old".into()]);
        make_redirect_config(None, &dir, &redirect).unwrap();
        std::fs::write(dir.join("cache.yaml"), "x").unwrap();
        drop(RedirectDir(Some(dir.clone())));
        assert!(!dir.exists());
        assert!(parent.path().exists());
        // Already gone, or never made: nothing to do.
        drop(RedirectDir(Some(dir)));
        drop(RedirectDir(None));
    }

    // Shape of real `ludusavi backup --preview --api` output (v0.31), with
    // made-up games. Fields with default values are left out, as Ludusavi does.
    #[test]
    fn user_folders_are_found_in_mapping_files() {
        let folders = |text: &str| user_folders_in_mapping(text).collect::<Vec<_>>();
        let mapping = "name: TestGame\ndrives:\n  drive-C: \"C:\"\nbackups:\n  - name: \".\"\n    files:\n      \"C:/Users/OldName/AppData/Local/G/save.txt\":\n        size: 5\n";
        assert_eq!(folders(mapping), ["C:/Users/OldName"]);
        assert!(folders("\"D:/Games/x/save\":").is_empty());
        assert!(folders("\"C:/Users/\":").is_empty());
        assert!(folders("\"C:/Users/Public/Documents/G/save\":").is_empty());
        // Plain, single-quoted and long keys, and names outside ASCII.
        assert_eq!(folders("C:/Users/Jānis/a.sav:"), ["C:/Users/Jānis"]);
        assert_eq!(folders("'C:/Users/O''Neil/a.sav':"), ["C:/Users/O'Neil"]);
        assert_eq!(folders("? \"d:/users/Al/a.sav\""), ["d:/users/Al"]);
        assert!(folders("name: 日本\na日本語日本語:\nC:/Us日本語:").is_empty());
    }

    #[test]
    fn every_old_user_folder_is_redirected() {
        // Backed up as Old1, then as Old2, then by the user of now, who
        // hasn't played those games since.
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        for (game, user) in [("A", "Old1"), ("B", "Old2"), ("C", "Now"), ("D", "OLD1")] {
            let game = backup.saves_dir().join(game);
            std::fs::create_dir_all(&game).unwrap();
            std::fs::write(
                game.join("mapping.yaml"),
                format!("files:\n  \"C:/Users/{user}/save.txt\":\n    size: 5\n"),
            )
            .unwrap();
        }
        let manifest = crate::backup_dir::Manifest {
            user_folder: Some("C:/Users/Now".into()),
            ..Default::default()
        };
        backup.write_manifest(&manifest).unwrap();
        let redirect = UserRedirect::to("C:/Users/now", backed_up_user_folders(&backup));
        assert_eq!(redirect.old, ["C:/Users/Old1", "C:/Users/Old2"]);
        assert_eq!(
            add_restore_redirects("", &redirect),
            "redirects:\n  - kind: restore\n    source: \"C:/Users/Old1\"\n    target: \"C:/Users/now\"\n  - kind: restore\n    source: \"C:/Users/Old2\"\n    target: \"C:/Users/now\"\n"
        );
        // Same user as before: nothing to move.
        let same = UserRedirect::to("C:/Users/Now", vec!["C:/Users/now".into()]);
        assert!(same.old.is_empty());
    }

    #[test]
    fn redirect_is_added_to_any_config_shape() {
        let redirect = UserRedirect::to("C:/Users/New", vec!["C:/Users/Old".into()]);
        let entry = "- kind: restore\n  source: \"C:/Users/Old\"\n  target: \"C:/Users/New\"\n";
        let indented = |n: usize| {
            entry
                .lines()
                .map(|l| format!("{}{l}\n", " ".repeat(n)))
                .collect::<String>()
        };
        // Empty list, as Ludusavi writes it.
        let out =
            add_restore_redirects("roots: []\nredirects: []\nbackup:\n  path: x\n", &redirect);
        assert_eq!(
            out,
            format!("roots: []\nredirects:\n{}backup:\n  path: x\n", indented(2))
        );
        // Existing list without indentation keeps that style.
        let out = add_restore_redirects(
            "redirects:\n- kind: backup\n  source: a\n  target: b\n",
            &redirect,
        );
        assert_eq!(
            out,
            format!(
                "redirects:\n{}- kind: backup\n  source: a\n  target: b\n",
                indented(0)
            )
        );
        // No config at all.
        assert_eq!(
            add_restore_redirects("", &redirect),
            format!("redirects:\n{}", indented(2))
        );
    }

    #[cfg(windows)]
    #[test]
    fn ludusavi_restores_into_the_new_user_folder() {
        // Read-only: a restore *preview* of a made-up backup in a temp folder.
        let Some(exe) = find_ludusavi(None) else {
            eprintln!("ludusavi not installed; skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("saves").join("NgTestGame");
        let file = game.join(r"drive-C\Users\NgOldName\AppData\Local\NgTestGame\save.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "hello").unwrap();
        std::fs::write(
            game.join("mapping.yaml"),
            "name: NgTestGame\ndrives:\n  drive-C: \"C:\"\nbackups:\n  - name: \".\"\n    when: \"2026-12-01T10:00:00Z\"\n    files:\n      \"C:/Users/NgOldName/AppData/Local/NgTestGame/save.txt\":\n        hash: aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d\n        size: 5\n    children: []\n",
        )
        .unwrap();
        let backup = BackupDir::new(dir.path());
        assert_eq!(backed_up_user_folders(&backup), ["C:/Users/NgOldName"]);
        // Another old user first: Ludusavi must go through all of them.
        let redirect = UserRedirect::to(
            "C:/Users/NgNewName",
            vec!["C:/Users/NgOther".into(), "C:/Users/NgOldName".into()],
        );
        let cfg = dir.path().join("cfg");
        make_redirect_config(config_dir().as_deref(), &cfg, &redirect).unwrap();
        let cmd = ludusavi_command_with(&exe, Mode::Restore, &backup.saves_dir(), true, Some(cfg));
        let out = process::run(cmd).unwrap();
        assert!(
            out.stdout
                .contains("C:/Users/NgNewName/AppData/Local/NgTestGame/save.txt"),
            "{}",
            out.stdout
        );
    }

    const BACKUP_PREVIEW: &str = r#"{
      "overall": {"totalGames": 3, "totalBytes": 3500, "processedGames": 3, "processedBytes": 3500,
                  "changedGames": {"new": 3, "different": 0, "same": 0}},
      "games": {
        "Example Quest": {
          "decision": "Processed", "change": "New",
          "files": {
            "C:/Users/someone/Documents/My Games/Example Quest/save1.sav": {"change": "New", "bytes": 1000},
            "C:/Users/someone/Documents/My Games/Example Quest/options.ini": {"change": "New", "bytes": 500}
          },
          "registry": {}
        },
        "another game": {
          "decision": "Processed", "change": "New",
          "files": {"C:/Users/someone/AppData/Roaming/Another/s.dat": {"change": "New", "bytes": 2000}},
          "registry": {"HKEY_CURRENT_USER/Software/Another": {"change": "New", "values": {}}}
        },
        "Disabled Game": {
          "decision": "Ignored", "change": "New",
          "files": {"C:/x/y.sav": {"change": "New", "bytes": 99, "ignored": true}},
          "registry": {}
        }
      }
    }"#;

    #[test]
    fn parses_backup_preview() {
        let scan = parse_api(BACKUP_PREVIEW).unwrap();
        assert_eq!(scan.games.len(), 3);
        assert_eq!(scan.count(), 2, "ignored games don't count");
        assert_eq!(scan.total_bytes(), 3500);
        assert_eq!(scan.names(), ["another game", "Example Quest"]);
        let quest = &scan.games[2];
        assert_eq!(quest.files, 2);
        assert_eq!(quest.change, Change::New);
        assert_eq!(quest.describe(), "1.5 KB · 2 files");
        assert_eq!(scan.games[0].registry, 1);
        assert!(scan.failed().is_empty());
    }

    #[test]
    fn saves_can_be_left_out() {
        let mut step = SavesBackup {
            backup: BackupDir::new("."),
            exe: Some(PathBuf::from("ludusavi.exe")),
            scan: Some(parse_api(BACKUP_PREVIEW).unwrap()),
            goldberg: Some(Vec::new()),
            left_out: Vec::new(),
        };
        assert_eq!(step.chosen_games(), None, "nothing left out: back up all");

        step.set_left_out(vec!["EXAMPLE QUEST".into()]);
        assert_eq!(step.chosen_games(), Some(vec!["another game".to_string()]));
        let p = step.preview().unwrap();
        assert!(p.summary.ends_with("1 left out"), "{}", p.summary);
        assert!(
            p.items
                .iter()
                .any(|i| i.kind == ItemKind::Warning && i.label == "Example Quest")
        );

        step.set_left_out(vec!["another game".into(), "Example Quest".into()]);
        assert_eq!(step.chosen_games(), Some(Vec::new()));
    }

    #[test]
    fn parses_failures_and_restore_changes() {
        let json = r#"{
          "errors": {"someGamesFailed": true, "cloudSyncFailed": {}},
          "games": {
            "Broken": {"decision": "Processed", "change": "Different",
              "files": {"C:/a.sav": {"change": "Different", "bytes": 10, "failed": true,
                                     "error": {"message": "Access is denied."}}},
              "registry": {}},
            "Fine": {"decision": "Processed", "change": "Same",
              "files": {"C:/b.sav": {"change": "Same", "bytes": 5}}, "registry": {}}
          }
        }"#;
        let scan = parse_api(json).unwrap();
        let failed = scan.failed();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].errors, ["C:/a.sav: Access is denied."]);
        assert_eq!(failed[0].change, Change::Different);
        assert_eq!(scan.games[1].change, Change::Same);
        assert_eq!(
            scan.warnings.len(),
            1,
            "cloud warning only; failure is per game"
        );
    }

    #[test]
    fn missing_save_is_new_not_different() {
        // What Ludusavi prints for a restore when the save file is gone.
        let json = r#"{"games": {"Gone": {"decision": "Processed", "change": "Different",
            "files": {"C:/g/slot1.sav": {"change": "New", "bytes": 20}}, "registry": {}}}}"#;
        assert_eq!(parse_api(json).unwrap().games[0].change, Change::New);
    }

    #[test]
    fn empty_and_bad_output() {
        assert_eq!(parse_api(r#"{"games": {}}"#).unwrap().count(), 0);
        assert!(parse_api("Error: something").is_err());
    }

    #[test]
    fn command_line_is_safe() {
        let cmd = ludusavi_command(
            Path::new("ludusavi.exe"),
            Mode::Backup,
            Path::new(r"E:\NewGamePlus\saves"),
            true,
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into()).collect();
        let sub = args.iter().position(|a| a == "backup").unwrap();
        assert_eq!(
            args[sub - 1..sub + 2],
            ["--try-manifest-update", "backup", "--preview"]
        );
        assert!(args.contains(&"--no-cloud-sync".to_string()));
        assert!(
            !args.contains(&"--force".to_string()),
            "preview never forces"
        );

        let cmd = ludusavi_command(
            Path::new("ludusavi.exe"),
            Mode::Restore,
            Path::new(r"E:\NewGamePlus\saves"),
            false,
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into()).collect();
        assert!(args.contains(&"--force".to_string()));
        assert!(
            !args.contains(&"--format".to_string()),
            "format is for backups only"
        );
    }

    #[test]
    fn tools_data_is_valid() {
        let info = ludusavi_info();
        assert_eq!(info.exe, "ludusavi.exe");
        assert!(!info.winget_id.is_empty());
    }

    #[test]
    fn dir_size_counts_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), [0u8; 10]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("b"), [0u8; 5]).unwrap();
        assert_eq!(dir_size(dir.path()), 15);
        assert_eq!(dir_size(&dir.path().join("missing")), 0);
    }
}
