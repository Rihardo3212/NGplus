//! Talon, an outside debloater by Raven Technologies Group, as an optional
//! extra for Debloat & Optimize.
//!
//! NGplus never downloads Talon: the user gets it from Talon's own page
//! (it isn't signed, and its only checksum is inside Talon's install
//! script, which also adds a Windows Security exclusion; NGplus runs
//! neither). NGplus finds the folder the user unzipped, checks that
//! `Talon.exe` says it is Talon, and runs it unattended (`headless=true`) in
//! the admin helper, so there is no second admin prompt.
//!
//! What Talon does is decided here, with a plan file that lists every step
//! (Talon skips steps a plan leaves out), and never
//! includes the steps that go against NGplus's own rules: Windows Update
//! settings (Talon would delay feature updates for a year and leave out
//! drivers), the wallpaper, browser and program installs, and Group Policy.
//! The rest follows Talon's own presets, read from Talon's folder, so they
//! match the Talon version the user has:
//!
//! - "standard-no-visual-changes" by default: the look stays as it is (After
//!   reset puts the user's own settings back anyway);
//! - "standard" with [`TalonOptions::look`]: Talon's look changes too.
//!
//! Talon's presets remove the Xbox app and Game Bar; for a gaming PC they're
//! kept unless the user says otherwise ([`TalonOptions::keep_xbox`]). Edge
//! is only removed when asked ([`TalonOptions::remove_edge`]).
//!
//! Talon is updated often. The plan and the preview are read from the
//! user's own copy, so a new version needs no new NGplus. Steps NGplus
//! doesn't know are shown but left off ([`TalonOptions::new_steps`]).
//!
//! NGplus can't undo Talon. A restore point is made right before it, and
//! Talon doesn't run if that fails.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;

/// Where the user downloads Talon's zip (linked from Talon's README). The
/// product page only shows a PowerShell command for the free edition.
pub const PAGE: &str = "https://raventechnologiesgroup.com/download/?product=talon";

/// The program's file name inside Talon's folder.
pub const EXE: &str = "Talon.exe";

/// Talon writes its log next to `Talon.exe`.
pub const LOG: &str = "talon.log";

/// Win11Debloat options in Talon's presets that remove the Xbox app and
/// Game Bar, or switch Game Bar off.
const GAMING_ARGS: [&str; 2] = ["-RemoveGamingApps", "-DisableGameBarIntegration"];

/// The choices the user has. Everything else is fixed (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TalonOptions {
    /// Talon's look changes too: taskbar on the left, older right-click
    /// menu, Explorer opens This PC, Start pins cleared, dark mode ...
    pub look: bool,
    /// Keep the Xbox app and Game Bar (Talon's presets remove them).
    pub keep_xbox: bool,
    /// Remove Microsoft Edge. Can't be undone.
    pub remove_edge: bool,
    /// Also run steps of a newer Talon that this NGplus doesn't know. The
    /// preview names them in Talon's words.
    pub new_steps: bool,
}

impl Default for TalonOptions {
    fn default() -> Self {
        TalonOptions {
            look: false,
            keep_xbox: true,
            remove_edge: false,
            new_steps: false,
        }
    }
}

impl TalonOptions {
    /// The Talon preset the choices are based on.
    pub fn preset(&self) -> &'static str {
        if self.look {
            "standard"
        } else {
            "standard-no-visual-changes"
        }
    }
}

/// `Talon.exe`'s version information.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct VersionInfo {
    #[serde(rename = "ProductName", default)]
    pub product: Option<String>,
    #[serde(rename = "CompanyName", default)]
    pub company: Option<String>,
    #[serde(rename = "ProductVersion", default)]
    pub version: Option<String>,
}

impl VersionInfo {
    /// The version, if the file says it is Talon by Raven Technologies Group.
    pub fn talon_version(&self) -> Result<String> {
        let product = self.product.as_deref().unwrap_or("").trim();
        let company = self.company.as_deref().unwrap_or("").trim();
        if !product.eq_ignore_ascii_case("Talon") || !company.to_lowercase().contains("raven") {
            return Err(Error::msg(format!(
                "This Talon.exe doesn't say it's Talon by Raven Technologies Group (it says \"{}\" by \"{}\"). Download Talon from {PAGE}.",
                if product.is_empty() {
                    "nothing"
                } else {
                    product
                },
                if company.is_empty() {
                    "nobody"
                } else {
                    company
                },
            )));
        }
        let version = self.version.as_deref().unwrap_or("").trim();
        Ok(if version.is_empty() {
            "(version unknown)".into()
        } else {
            version.to_string()
        })
    }
}

/// A copy of Talon that passed [`check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Talon {
    pub exe: PathBuf,
    pub version: String,
}

impl Talon {
    /// Talon's folder.
    pub fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or(Path::new("."))
    }

    /// "Talon 2026.9.26.18"
    pub fn describe(&self) -> String {
        format!("Talon {}", self.version)
    }
}

/// Checks the parts of a Talon folder NGplus relies on: the file name and
/// the presets next to it. No program is run.
pub fn check_folder(exe: &Path) -> Result<()> {
    let named_right = exe
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(EXE));
    if !named_right {
        return Err(Error::msg(format!(
            "Pick {EXE} inside the folder you unzipped Talon to."
        )));
    }
    if !exe.is_file() {
        return Err(Error::msg(format!("{} isn't there.", exe.display())));
    }
    let dir = exe.parent().unwrap_or(Path::new("."));
    for preset in ["standard", "standard-no-visual-changes"] {
        if !preset_path(dir, preset).is_file() {
            return Err(Error::msg(format!(
                "{} is missing Talon's presets folder. Unzip all of Talon, not just {EXE}.",
                dir.display()
            )));
        }
    }
    Ok(())
}

/// Checks that `exe` is Talon and reads its version. Reads the file's
/// version information; Talon isn't started.
pub fn check(exe: &Path) -> Result<Talon> {
    check_folder(exe)?;
    // Windows Security may refuse to open the file before it removes it.
    if let Err(e) = std::fs::File::open(exe)
        && is_blocked(&e.to_string())
    {
        return Err(Error::msg(removed_message(
            exe.parent().unwrap_or(Path::new(".")),
        )));
    }
    // `powershell_json` always answers with a list.
    let infos: Vec<VersionInfo> = process::powershell_json(&format!(
        "(Get-Item -LiteralPath {}).VersionInfo | Select-Object ProductName, CompanyName, ProductVersion",
        process::ps_quote(&exe.to_string_lossy())
    ))?;
    let info = infos.into_iter().next().unwrap_or_default();
    Ok(Talon {
        exe: exe.to_path_buf(),
        version: info.talon_version()?,
    })
}

/// Folders Talon is looked for in, with how deep to look: the backup
/// folder, Downloads and the Desktop.
pub fn search_places(backup: Option<&Path>) -> Vec<(PathBuf, usize)> {
    let mut places = Vec::new();
    if let Some(b) = backup {
        places.push((b.to_path_buf(), 2));
    }
    for folder in [r"%USERPROFILE%\Downloads", r"%USERPROFILE%\Desktop"] {
        let path = crate::paths::expand_folder(folder);
        if !path.contains('%') {
            places.push((PathBuf::from(path), 3));
        }
    }
    places
}

/// Most folders looked into by [`find`], so a huge Downloads folder can't
/// hold the app up.
const SEARCH_LIMIT: usize = 4000;

/// The newest `Talon.exe` (with its presets next to it) in `places`.
pub fn find(places: &[(PathBuf, usize)]) -> Option<PathBuf> {
    search(places).0
}

/// What to say when Talon was unzipped but `Talon.exe` is gone: Windows
/// Security tends to remove it. `None` when there is no Talon folder at all.
pub fn removed(places: &[(PathBuf, usize)]) -> Option<String> {
    search(places).1.map(|dir| removed_message(&dir))
}

fn removed_message(dir: &Path) -> String {
    format!(
        "Windows Security blocks or removed {EXE} in {}. Windows Security > Protection history shows why. NGplus doesn't add exceptions to Windows Security; the preset \"Like Talon\" does much of the same without it.",
        dir.display()
    )
}

/// The newest `Talon.exe`, and a Talon folder without one.
fn search(places: &[(PathBuf, usize)]) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut without = None;
    let mut found: Vec<(PathBuf, Option<std::time::SystemTime>)> = Vec::new();
    let mut visited = 0;
    for (root, depth) in places {
        let mut queue = VecDeque::from([(root.clone(), 0usize)]);
        while let Some((dir, level)) = queue.pop_front() {
            visited += 1;
            if visited > SEARCH_LIMIT {
                break;
            }
            let presets = ["standard", "standard-no-visual-changes"];
            if without.is_none()
                && !dir.join(EXE).exists()
                && presets.iter().all(|p| preset_path(&dir, p).is_file())
            {
                without = Some(dir.clone());
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if kind.is_dir() && level < *depth {
                    queue.push_back((path, level + 1));
                } else if kind.is_file()
                    && entry
                        .file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(EXE)
                    && check_folder(&path).is_ok()
                {
                    let modified = entry.metadata().and_then(|m| m.modified()).ok();
                    found.push((path, modified));
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.1));
    (found.into_iter().next().map(|(p, _)| p), without)
}

fn preset_path(dir: &Path, preset: &str) -> PathBuf {
    dir.join("presets").join(format!("{preset}.json"))
}

/// What NGplus does with one of Talon's steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Goes against NGplus's own rules, or isn't wanted here.
    Never,
    /// Talon's debloat: as the preset has it.
    Debloat,
    /// Only with [`TalonOptions::look`].
    Look,
    /// Only with [`TalonOptions::remove_edge`].
    Edge,
    /// A step this NGplus doesn't know: only with
    /// [`TalonOptions::new_steps`], and shown in Talon's own words.
    New,
}

fn rule(key: &str) -> Rule {
    match key {
        "configure-updates"
        | "apply-background"
        | "browser-installation"
        | "program-installation"
        | "group-policy"
        | "developer-mode" => Rule::Never,
        "debloat-windows-phase-one"
        | "debloat-windows-phase-two"
        // One step until Talon 2026.12.20.19, two since.
        | OLD_UNINSTALL_STEP
        | "uninstall-outlook"
        | "uninstall-onedrive"
        | "remove-whatsapp"
        | "remove-linkedin" => Rule::Debloat,
        "registry-tweaks" | "unpin-microsoft-store" => Rule::Look,
        "remove-edge-permanently" => Rule::Edge,
        // A newer Talon may split or rename what must stay off.
        k if off_limits(k) => Rule::Never,
        _ => Rule::New,
    }
}

const OLD_UNINSTALL_STEP: &str = "uninstall-outlook-onedrive";

/// Words in the names of steps and options that change what NGplus never
/// changes (PLAN.md 5.5).
const OFF_LIMITS: [&str; 6] = [
    "update",
    "defender",
    "smartscreen",
    "firewall",
    "uac",
    "mitigation",
];

fn off_limits(name: &str) -> bool {
    let name = name.to_lowercase();
    OFF_LIMITS.iter().any(|w| name.contains(w))
}

/// One step or option in Talon's preset.
#[derive(Debug, Default, Deserialize)]
struct PresetItem {
    key: String,
    #[serde(default)]
    enabled: bool,
}

/// The parts of a Talon preset NGplus uses.
#[derive(Debug, Deserialize)]
struct PresetFile {
    #[serde(default)]
    items: Vec<PresetItem>,
    winutil_config: serde_json::Value,
    win11debloat_args: String,
    #[serde(default)]
    registry_changes: serde_json::Value,
}

/// What Talon gets to do, made from one of its own presets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The steps that run.
    pub steps: Vec<String>,
    /// WinUtil's tweaks (phase one).
    pub winutil: Vec<String>,
    /// Win11Debloat's options (phase two), without `-Silent`.
    pub debloat: Vec<String>,
    /// Steps of Talon's preset this NGplus doesn't know and left off.
    pub new_steps: Vec<String>,
    /// The options NGplus took out because they are off limits.
    pub taken_out: Vec<String>,
    /// OneDrive isn't installed, so its step is left out.
    pub onedrive_gone: bool,
    /// The install plan file Talon gets.
    json: String,
}

impl Plan {
    pub fn runs(&self, step: &str) -> bool {
        self.steps.iter().any(|s| s == step)
    }

    fn has_option(&self, option: &str) -> bool {
        self.debloat.iter().any(|o| o.eq_ignore_ascii_case(option))
    }
}

/// Makes the plan from a preset's text. It lists every step of the preset,
/// on or off. Talon leaves out steps a plan doesn't list, so nothing runs
/// that isn't in the preview, whatever a newer Talon adds.
///
/// `onedrive`: whether OneDrive is installed. Talon 2026.12 runs its
/// uninstaller either way, and stops for good when that says there is nothing
/// to remove.
pub fn plan(preset_text: &str, opts: &TalonOptions, onedrive: bool) -> Result<Plan> {
    let preset: PresetFile = serde_json::from_str(preset_text.trim_start_matches('\u{feff}'))
        .map_err(|e| Error::parse("Talon preset", e))?;
    let mut plan = Plan::default();
    let mut items = Vec::new();
    for item in &preset.items {
        let key = item.key.trim();
        let on = match rule(key) {
            Rule::Never => false,
            Rule::Debloat if key == "uninstall-onedrive" && item.enabled && !onedrive => {
                plan.onedrive_gone = true;
                false
            }
            Rule::Debloat => item.enabled,
            Rule::Look => opts.look && item.enabled,
            Rule::Edge => opts.remove_edge,
            Rule::New => {
                if item.enabled && !opts.new_steps {
                    plan.new_steps.push(key.to_string());
                }
                item.enabled && opts.new_steps
            }
        };
        if on {
            plan.steps.push(key.to_string());
        }
        items.push(serde_json::json!({ "key": key, "enabled": on }));
    }
    if plan.steps.is_empty() {
        return Err(Error::msg("Talon's preset has no steps"));
    }

    // Win11Debloat's options. A value ("Default" in "-Apps Default") goes
    // with the option before it.
    let mut args: Vec<&str> = Vec::new();
    let mut keep = true;
    for arg in preset.win11debloat_args.split_whitespace() {
        if arg.starts_with('-') {
            let gaming = GAMING_ARGS.iter().any(|g| g.eq_ignore_ascii_case(arg));
            let blocked = off_limits(arg);
            if blocked {
                plan.taken_out.push(arg.to_string());
            }
            keep = !(blocked || gaming && opts.keep_xbox);
            if keep && !arg.eq_ignore_ascii_case("-Silent") {
                plan.debloat.push(arg.to_string());
            }
        }
        if keep {
            args.push(arg);
        }
    }
    if plan.runs("debloat-windows-phase-two") && plan.debloat.is_empty() {
        return Err(Error::msg("Talon's preset has no Win11Debloat options"));
    }

    // WinUtil's tweaks: {"WPFTweaks": ["WPFTweaksActivity", ...]}.
    let mut winutil = preset.winutil_config.clone();
    if let Some(groups) = winutil.as_object_mut() {
        for list in groups.values_mut().filter_map(|v| v.as_array_mut()) {
            list.retain(|v| {
                let Some(name) = v.as_str() else { return true };
                if plan.onedrive_gone && name == "WPFTweaksRemoveOneDrive" {
                    return false;
                }
                let blocked = off_limits(name);
                let to = if blocked {
                    &mut plan.taken_out
                } else {
                    &mut plan.winutil
                };
                to.push(name.to_string());
                !blocked
            });
        }
    }
    if plan.runs("debloat-windows-phase-one") && plan.winutil.is_empty() {
        return Err(Error::msg("Talon's preset has no WinUtil tweaks"));
    }

    let mut json = serde_json::json!({
        "version": 1,
        "selected_preset_key": "custom",
        "items": items,
        "winutil_config": winutil,
        "win11debloat_args": args.join(" "),
    });
    // Left out, Talon uses its own list.
    if !preset.registry_changes.is_null() {
        json["registry_changes"] = preset.registry_changes;
    }
    plan.json = serde_json::to_string_pretty(&json).map_err(|e| Error::msg(e.to_string()))?;
    Ok(plan)
}

/// The plan for the Talon in `dir`, from its own preset.
fn read_plan(dir: &Path, opts: &TalonOptions) -> Result<Plan> {
    let preset = preset_path(dir, opts.preset());
    let text = std::fs::read_to_string(&preset).map_err(|e| Error::io("read", &preset, e))?;
    plan(&text, opts, onedrive_installed())
}

/// Whether OneDrive is installed, for this user or for everyone. Looks where
/// Talon looks.
fn onedrive_installed() -> bool {
    use crate::registry::{Hive, Registry, WinRegistry};
    let folders = [
        ("LOCALAPPDATA", r"Microsoft\OneDrive"),
        ("ProgramW6432", "Microsoft OneDrive"),
        ("ProgramFiles", "Microsoft OneDrive"),
        ("ProgramFiles(x86)", "Microsoft OneDrive"),
    ];
    let program = folders.iter().any(|(var, dir)| {
        std::env::var_os(var)
            .is_some_and(|root| Path::new(&root).join(dir).join("OneDrive.exe").is_file())
    });
    let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OneDriveSetup.exe";
    program
        || [Hive::CurrentUser, Hive::LocalMachine]
            .into_iter()
            .any(|hive| WinRegistry.key_exists(hive, key).unwrap_or(true))
}

/// Talon's command line.
pub fn args(plan_file: &Path) -> Vec<String> {
    vec![
        "headless=true".into(),
        format!("config={}", plan_file.display()),
    ]
}

/// Names and descriptions from Talon's own folder, so the preview matches
/// the version the user has. Whatever is missing falls back to its ID.
#[derive(Debug, Default)]
pub struct Texts {
    /// "remove_whatsapp" → ("Remove WhatsApp", "Removes the WhatsApp app ...")
    steps: HashMap<String, (String, String)>,
    /// "disablebing" → "Disable Bing web search ..." (Win11Debloat)
    options: HashMap<String, String>,
    /// "WPFTweaksActivity" → ("Activity History - Disable", "Stops Windows
    /// from ...") (WinUtil)
    tweaks: HashMap<String, (String, String)>,
    /// The apps on Win11Debloat's default list: (package name, app name).
    apps: Vec<(String, String)>,
    /// Win11Debloat's telemetry option also changes Windows Security's
    /// sample submission.
    pub stops_samples: bool,
}

impl Texts {
    pub fn read(dir: &Path) -> Texts {
        let mut texts = Texts::default();
        if let Some(v) = read_json(&dir.join("locales").join("en.json")) {
            texts.add_steps(&v);
        }
        let scripts = dir.join("external_scripts");
        if let Ok(bytes) = std::fs::read(scripts.join("winutil.ps1")) {
            texts.add_tweaks(&String::from_utf8_lossy(&bytes));
        }
        let debloat = std::fs::read_dir(&scripts)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().contains("Win11Debloat"))
            });
        if let Some(debloat) = debloat {
            let config = debloat.join("Config");
            let english = config.join("Languages").join("en-US");
            if let Some(v) = read_json(&config.join("Apps.json")) {
                texts.add_apps(&v, read_json(&english.join("Apps.json")).as_ref());
            }
            let translated = english.join("Features.json");
            for file in [config.join("Features.json"), translated] {
                if let Some(v) = read_json(&file) {
                    texts.add_options(&v);
                }
            }
            let telemetry = debloat.join("Regfiles").join("Disable_Telemetry.reg");
            if let Ok(bytes) = std::fs::read(telemetry) {
                // UTF-16 or UTF-8: without the zeros the names read the same.
                let text: Vec<u8> = bytes.into_iter().filter(|b| *b != 0).collect();
                texts.stops_samples =
                    String::from_utf8_lossy(&text).contains("SubmitSamplesConsent");
            }
        }
        texts
    }

    fn add_steps(&mut self, v: &serde_json::Value) {
        for (key, step) in v["steps"].as_object().into_iter().flatten() {
            if let Some(text) = step["text"].as_str() {
                let tip = step["tooltip"].as_str().unwrap_or("");
                self.steps
                    .insert(key.clone(), (text.to_string(), tip.to_string()));
            }
        }
    }

    /// `Apps` is a list; an app can have more than one ID. The names are in
    /// the translations, by ID.
    fn add_apps(&mut self, v: &serde_json::Value, names: Option<&serde_json::Value>) {
        for app in v["Apps"].as_array().into_iter().flatten() {
            if app["SelectedByDefault"] != true {
                continue;
            }
            let ids: Vec<&str> = match &app["AppId"] {
                serde_json::Value::Array(ids) => ids.iter().filter_map(|i| i.as_str()).collect(),
                id => id.as_str().into_iter().collect(),
            };
            let name = ids
                .iter()
                .find_map(|id| names?.get(*id)?["FriendlyName"].as_str())
                .or(app["FriendlyName"].as_str());
            for id in ids.iter().filter(|id| !id.is_empty()) {
                self.apps
                    .push((id.to_string(), name.unwrap_or(id).to_string()));
            }
        }
    }

    /// The apps on the default list that are installed: (package, app name).
    /// Win11Debloat takes every package with the ID in its name.
    fn apps_to_remove(&self, installed: &[String]) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        for (id, name) in &self.apps {
            let id = id.to_lowercase();
            if let Some(p) = installed.iter().find(|p| p.to_lowercase().contains(&id))
                && !found.iter().any(|(_, n)| n == name)
            {
                found.push((p.clone(), name.clone()));
            }
        }
        found.sort_by_key(|(_, name)| name.to_lowercase());
        found
    }

    /// `Features` is a list with IDs, or (translations) names by ID.
    fn add_options(&mut self, v: &serde_json::Value) {
        let mut add = |id: &str, label: &serde_json::Value| {
            if let Some(label) = label.as_str().filter(|l| !l.is_empty()) {
                self.options.insert(id.to_lowercase(), label.to_string());
            }
        };
        match &v["Features"] {
            serde_json::Value::Array(list) => {
                for f in list {
                    if let Some(id) = f["FeatureId"].as_str() {
                        add(id, &f["Label"]);
                    }
                }
            }
            serde_json::Value::Object(map) => {
                for (id, f) in map {
                    add(id, &f["Label"]);
                }
            }
            _ => {}
        }
    }

    /// WinUtil is one script with its catalogs inside:
    /// `$sync.configs.tweaks = @'` JSON `'@`.
    fn add_tweaks(&mut self, script: &str) {
        // Functions above the catalog mention the same name without " = @'".
        const NAME: &str = "$sync.configs.tweaks";
        let json = script
            .match_indices(NAME)
            .find_map(|(i, _)| {
                let rest = script[i + NAME.len()..].trim_start().strip_prefix('=')?;
                rest.trim_start().strip_prefix("@'")
            })
            .and_then(|r| r.find("\n'@").map(|end| &r[..end]));
        let Some(Ok(v)) = json.map(serde_json::from_str::<serde_json::Value>) else {
            return;
        };
        for (id, t) in v.as_object().into_iter().flatten() {
            let name = t["Content"].as_str().or(t["content"].as_str());
            if let Some(name) = name {
                let about = t["Description"].as_str().unwrap_or("").trim();
                self.tweaks
                    .insert(id.clone(), (name.trim().to_string(), about.to_string()));
            }
        }
    }

    /// A step's name and description.
    pub fn step(&self, key: &str) -> (String, String) {
        self.steps
            .get(&key.replace('-', "_"))
            .cloned()
            .unwrap_or_else(|| {
                let words = key.replace(['-', '_'], " ");
                let mut chars = words.chars();
                let name = match chars.next() {
                    Some(c) => c.to_uppercase().chain(chars).collect(),
                    None => words,
                };
                (name, String::new())
            })
    }

    fn option(&self, arg: &str) -> String {
        let id = arg.trim_start_matches('-');
        self.options
            .get(&id.to_lowercase())
            .cloned()
            .unwrap_or_else(|| spaced(id))
    }

    /// The name and description of one of WinUtil's tweaks.
    fn tweak(&self, id: &str) -> (String, String) {
        self.tweaks
            .get(id)
            .cloned()
            .unwrap_or_else(|| (spaced(id.trim_start_matches("WPFTweaks")), String::new()))
    }
}

/// "DisableEdgeAds" → "Disable Edge Ads"
fn spaced(id: &str) -> String {
    let mut out = String::new();
    let mut last_lower = false;
    for c in id.chars() {
        if c.is_uppercase() && last_lower {
            out.push(' ');
        }
        last_lower = c.is_lowercase() || c.is_ascii_digit();
        out.push(c);
    }
    out
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Names of the steps in this Talon that NGplus doesn't know yet.
pub fn new_steps(talon: &Talon, opts: &TalonOptions) -> Vec<String> {
    let off = TalonOptions {
        new_steps: false,
        ..*opts
    };
    let Ok(plan) = read_plan(talon.dir(), &off) else {
        return Vec::new();
    };
    if plan.new_steps.is_empty() {
        return Vec::new();
    }
    let texts = Texts::read(talon.dir());
    plan.new_steps.iter().map(|k| texts.step(k).0).collect()
}

/// `owner/name` of Talon's GitHub repository. Only its version number is
/// read; the download is on [`PAGE`].
const REPO: &str = "ravendevteam/talon";

/// The newest Talon version, from its GitHub releases.
pub fn latest_version() -> Result<String> {
    let tag = crate::update::latest_tag(REPO)?;
    Ok(tag.trim_start_matches(['v', 'V']).to_string())
}

/// Whether version `latest` ("2026.12.20.19") is newer than `have`. `false`
/// when either isn't a version.
pub fn is_newer(latest: &str, have: &str) -> bool {
    fn numbers(v: &str) -> Option<Vec<u32>> {
        let v = v.trim().trim_start_matches(['v', 'V']);
        v.split('-')
            .next()?
            .split('.')
            .map(|p| p.parse().ok())
            .collect()
    }
    matches!((numbers(latest), numbers(have)), (Some(l), Some(h)) if l > h)
}

/// The message of one line of Talon's log:
/// "2026-12-17 10:00:00 [INFO] root module.func:12 [pid:1 ...]: Message".
/// `None` for debug lines and lines that aren't log lines.
pub fn log_message(line: &str) -> Option<(&str, &str)> {
    let start = line.find(" [")?;
    let rest = &line[start + 2..];
    let mut level = &rest[..rest.find(']')?];
    if !matches!(level, "INFO" | "WARNING" | "ERROR" | "CRITICAL") {
        return None;
    }
    let mut message = rest[rest.find("]: ")? + 3..].trim();
    // Output of the scripts Talon runs: "PCOMMAND STDOUT: [2026-12-25
    // 18:26:34.707] [INFO] [Tweaks] Apply tweak ...".
    if let Some((_, said)) = message.split_once(" STDOUT:") {
        message = said.trim();
        while let Some(rest) = message.strip_prefix('[') {
            let Some((tag, rest)) = rest.split_once("] ") else {
                break;
            };
            if tag == "ERROR" {
                level = tag;
            }
            message = rest.trim();
        }
    }
    (!message.is_empty()).then_some((level, message))
}

/// What to show when Talon stops with an error: its last error message that
/// says more than "stopped" or "step failed", or the last thing it printed.
pub fn error_line(lines: &[String]) -> Option<String> {
    let errors = || {
        lines.iter().rev().filter_map(|l| match log_message(l) {
            Some(("ERROR" | "CRITICAL", m)) => Some(m.to_string()),
            _ => None,
        })
    };
    errors()
        .find(|m| {
            ![
                "Installation stopped",
                "Debloat step ",
                "Failed to execute ",
            ]
            .iter()
            .any(|p| m.starts_with(p))
        })
        .or_else(|| errors().next())
        .or_else(|| {
            lines
                .iter()
                .rev()
                .find(|l| log_message(l).is_none() && l.chars().any(char::is_alphabetic))
                .cloned()
        })
}

/// Runs Talon and waits for it. Needs admin rights: called in the admin
/// helper (or when NGplus itself runs as admin). Checks `exe` again here.
pub fn run(
    exe: &Path,
    opts: &TalonOptions,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> Result<String> {
    let talon = check(exe)?;
    // One failed step (a OneDrive file in use, winget not starting) makes
    // Talon give up on everything after it. Most of these work the second
    // time, and the new plan leaves OneDrive out if it's gone by now. So
    // every step gets a second try, but not a third.
    let mut tried: Vec<String> = Vec::new();
    loop {
        let plan = read_plan(talon.dir(), opts)?;
        let mut failed = None;
        let result = run_plan(&talon, &plan, cancel, &mut |line| {
            if let Some(step) = failed_step(line) {
                failed = Some(step.to_string());
            }
            on_line(line);
        });
        match failed {
            Some(step)
                if result.is_err() && !tried.contains(&step) && !cancel.load(Ordering::SeqCst) =>
            {
                tracing::info!("Talon's step {step} failed; running Talon again");
                tried.push(step);
            }
            _ => return result,
        }
    }
}

/// The step that failed, when this line says so.
fn failed_step(line: &str) -> Option<&str> {
    match log_message(line)? {
        ("ERROR", m) => m.strip_prefix("Debloat step ")?.strip_suffix(" failed"),
        _ => None,
    }
}

/// Runs Talon once with a plan.
fn run_plan(
    talon: &Talon,
    plan: &Plan,
    cancel: &AtomicBool,
    on_line: &mut impl FnMut(&str),
) -> Result<String> {
    let dir = talon.dir().to_path_buf();
    let config = std::env::temp_dir().join("ngplus-talon-plan.json");
    std::fs::write(&config, &plan.json).map_err(|e| Error::io("write", &config, e))?;

    let mut cmd = process::command(&talon.exe.to_string_lossy());
    cmd.args(args(&config)).current_dir(&dir);
    let mut tail: VecDeque<String> = VecDeque::new();
    let result = process::run_streaming(cmd, cancel, |line| {
        if tail.len() == 200 {
            tail.pop_front();
        }
        tail.push_back(line.to_string());
        on_line(line);
    });
    let _ = std::fs::remove_file(&config);
    let out = result.map_err(|e| match e {
        Error::Command { message, .. } if is_blocked(&message) => Error::msg(format!(
            "Windows Security blocked Talon ({message}). NGplus doesn't add exceptions to Windows Security; nothing was changed by Talon."
        )),
        Error::Cancelled => Error::msg(
            "Talon was stopped part way. Some of its changes may be done; the restore point made before it can take them back.",
        ),
        e => e,
    })?;
    if out.success() {
        return Ok(format!("{} finished", talon.describe()));
    }
    let lines: Vec<String> = tail.into_iter().collect();
    let why = error_line(&lines).unwrap_or_else(|| "no message".into());
    Err(Error::msg(format!(
        "Talon stopped part way: {}. What it did before that stays. Restart and run Talon again, or go back with the restore point made before it. Its log is {}.",
        // Without PowerShell's "At line:8 char:7".
        why.split("At line:")
            .next()
            .unwrap_or(&why)
            .trim_end_matches(['.', ':', ' ']),
        dir.join(LOG).display()
    )))
}

/// Windows refused to start the file because Windows Security flagged it.
fn is_blocked(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("os error 225") || m.contains("virus") || m.contains("potentially unwanted")
}

/// Reads lines added to Talon's log since the last call.
struct LogTail {
    path: PathBuf,
    offset: u64,
    partial: String,
}

impl LogTail {
    fn new(path: PathBuf) -> Self {
        let offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        LogTail {
            path,
            offset,
            partial: String::new(),
        }
    }

    fn read(&mut self) -> Vec<String> {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Talon started a new log file.
            self.offset = 0;
            self.partial.clear();
        }
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(self.offset)).is_err() || file.read_to_end(&mut bytes).is_err()
        {
            return Vec::new();
        }
        self.offset += bytes.len() as u64;
        self.partial.push_str(&String::from_utf8_lossy(&bytes));
        let mut lines = Vec::new();
        while let Some(pos) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=pos).collect();
            let line = line.trim();
            if !line.is_empty() {
                lines.push(line.to_string());
            }
        }
        lines
    }
}

/// "Run Talon": a restore point, then Talon. Not undoable by NGplus, which
/// the preview says first.
pub struct TalonStep {
    exe: PathBuf,
    opts: TalonOptions,
}

impl TalonStep {
    pub fn new(exe: PathBuf, opts: TalonOptions) -> Self {
        TalonStep { exe, opts }
    }
}

/// What Talon will change, for the preview: Talon's own names for its steps
/// and options, plus what NGplus knows about them.
pub fn preview_items(
    talon: &Talon,
    opts: &TalonOptions,
    plan: &Plan,
    texts: &Texts,
    installed: &[String],
) -> Vec<PreviewItem> {
    let item = |kind, label: &str, detail: &str| PreviewItem::new(kind, label, detail);
    let mut items = vec![
        item(
            ItemKind::Warning,
            "Outside tool: NGplus can't undo it",
            "Talon is made by Raven Technologies Group, not NGplus. Undo all in Debloat & Optimize doesn't cover it; the restore point does.",
        ),
        PreviewItem::new(
            ItemKind::Info,
            talon.describe(),
            talon.exe.display().to_string(),
        ),
        item(
            ItemKind::Add,
            "Restore point",
            "made first; Talon doesn't run without it",
        )
        .admin(true),
    ];
    if plan.runs("debloat-windows-phase-two") && plan.has_option("-RemoveApps") {
        let apps = texts.apps_to_remove(installed);
        let detail = if apps.is_empty() {
            "the ones on Win11Debloat's default list; they can be installed again from the Store"
                .to_string()
        } else {
            let names: Vec<&str> = apps.iter().map(|(_, n)| n.as_str()).collect();
            format!(
                "{}. They can be installed again from the Store",
                names.join(", ")
            )
        };
        items.push(
            PreviewItem::new(ItemKind::Remove, "Preinstalled Store apps", detail).admin(true),
        );
        if apps.iter().any(|(p, _)| p.contains("MicrosoftStickyNotes")) {
            items.push(item(
                ItemKind::Warning,
                "Sticky Notes goes with its notes",
                "notes that aren't synced with a Microsoft account are deleted. Copy the ones you need first",
            ));
        }
    }
    for key in &plan.steps {
        // The two debloat phases are listed option by option below.
        if key.starts_with("debloat-windows-phase") {
            continue;
        }
        let (name, tip) = texts.step(key);
        let (kind, detail) = match key.as_str() {
            "remove-edge-permanently" => (
                ItemKind::Remove,
                "removed for good. Your Edge profile and WebView2 (which other apps use) stay. Have another browser ready".to_string(),
            ),
            "uninstall-onedrive" => (
                ItemKind::Remove,
                "files in your OneDrive folder stay on this PC; files only in the cloud stay online".into(),
            ),
            OLD_UNINSTALL_STEP => (
                ItemKind::Remove,
                "files in your OneDrive folder stay on this PC; files only in the cloud stay online. This Talon also clears the taskbar pins and hides the Task View button here".into(),
            ),
            k if k.starts_with("remove") || k.starts_with("uninstall") => (ItemKind::Remove, tip),
            _ => (ItemKind::Change, tip),
        };
        items.push(PreviewItem::new(kind, name, detail).admin(true));
    }
    if plan.onedrive_gone {
        items.push(item(
            ItemKind::Info,
            "OneDrive",
            "already removed, so Talon's step for it is left out. Talon would stop there",
        ));
    }
    if plan.runs("debloat-windows-phase-two") {
        for arg in &plan.debloat {
            if ["-RemoveApps", "-Apps"]
                .iter()
                .any(|a| a.eq_ignore_ascii_case(arg))
            {
                continue;
            }
            let kind = if arg.to_lowercase().starts_with("-remove") {
                ItemKind::Remove
            } else {
                ItemKind::Change
            };
            let detail = if arg.eq_ignore_ascii_case(GAMING_ARGS[0]) {
                "some Game Pass and Xbox games need them"
            } else {
                ""
            };
            items.push(PreviewItem::new(kind, texts.option(arg), detail).admin(true));
        }
        if texts.stops_samples && plan.has_option("-DisableTelemetry") {
            items.push(item(
                ItemKind::Warning,
                "Windows Security stops sending file samples",
                "part of Talon's telemetry option, which also turns off Windows Error Reporting. Virus protection itself stays on",
            ));
        }
    }
    if plan.runs("debloat-windows-phase-one") {
        for id in &plan.winutil {
            let (name, about) = texts.tweak(id);
            let about = if about.is_empty() {
                "by WinUtil, which Talon uses".to_string()
            } else {
                format!("{about} (WinUtil)")
            };
            items.push(PreviewItem::new(ItemKind::Change, name, about).admin(true));
        }
    }
    if opts.keep_xbox {
        items.push(item(
            ItemKind::Info,
            "Xbox app and Game Bar",
            "kept (Talon's presets remove them)",
        ));
    }
    if !opts.remove_edge {
        items.push(item(ItemKind::Info, "Microsoft Edge", "kept"));
    }
    if !opts.look {
        items.push(item(
            ItemKind::Info,
            "Look",
            "left as it is (Talon's \"no visual changes\" preset)",
        ));
    }
    for key in &plan.new_steps {
        let (name, tip) = texts.step(key);
        items.push(PreviewItem::new(
            ItemKind::Info,
            format!("New in Talon, left off: {name}"),
            tip,
        ));
    }
    if !plan.taken_out.is_empty() {
        items.push(PreviewItem::new(
            ItemKind::Info,
            "Taken out of Talon's preset",
            format!(
                "{}: NGplus never changes Windows Update or Windows Security",
                plan.taken_out.join(", ")
            ),
        ));
    }
    items.push(item(
        ItemKind::Info,
        "Left alone",
        "Windows Update settings and your wallpaper; no browser or other programs are installed",
    ));
    items.push(PreviewItem::new(
        ItemKind::Info,
        "Takes a while",
        format!(
            "from a few minutes to half an hour. Talon's log is {}",
            talon.dir().join(LOG).display()
        ),
    ));
    items
}

impl Step for TalonStep {
    fn title(&self) -> String {
        "Run Talon".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let talon = check(&self.exe)?;
        Ok(Preview {
            summary: format!(
                "{}: an outside debloater, after a restore point",
                talon.describe()
            ),
            items: preview_items(
                &talon,
                &self.opts,
                &read_plan(talon.dir(), &self.opts)?,
                &Texts::read(talon.dir()),
                // Without the list the preview is less exact, not wrong.
                &crate::debloat::Appx::installed(&crate::debloat::WinAppx)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| p.name)
                    .collect::<Vec<_>>(),
            ),
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let talon = check(&self.exe)?;
        ctx.progress(0.02, "Creating a restore point (this can take a minute)…");
        let restore_point = if crate::elevate::is_elevated() {
            crate::restore_point::create(crate::restore_point::DESCRIPTION)?.describe()
        } else {
            let journal = crate::tweaks::Journal::default_path()?;
            let action = crate::elevate::Action::CreateRestorePoint {
                description: crate::restore_point::DESCRIPTION.into(),
            };
            let r = first_result(crate::elevate::run_elevated(vec![action], &journal)?)?;
            if !r.ok {
                return Err(Error::msg(format!(
                    "No restore point: {}. Talon wasn't run.",
                    r.message
                )));
            }
            r.message
        };
        ctx.log(&restore_point);
        ctx.check_cancelled()?;

        ctx.progress(
            0.05,
            format!("Running {} (up to half an hour)…", talon.describe()),
        );
        let mut watch = Watch::default();
        let summary = if crate::elevate::is_elevated() {
            run(&talon.exe, &self.opts, ctx.cancel_flag(), |line| {
                if let Some((_, m)) = log_message(line) {
                    ctx.log(format!("Talon: {m}"));
                    ctx.progress(watch.see(m), short(m));
                }
            })?
        } else {
            self.run_in_helper(&talon, ctx, &mut watch)?
        };
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(summary);
        report.reboot_needed = true;
        report.warnings = watch.failed;
        Ok(report)
    }
}

const ONEDRIVE_FILES: &str =
    "OneDrive is removed, but some of its files were in use and are still there";

/// Follows Talon's messages: how far along it is, and what it couldn't do.
struct Watch {
    shown: f32,
    /// Where the phase that runs now ends.
    until: f32,
    /// Win11Debloat's change that runs now.
    change: String,
    failed: Vec<String>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            shown: 0.05,
            until: 0.25,
            change: String::new(),
            failed: Vec::new(),
        }
    }
}

impl Watch {
    /// Takes in a message and gives the progress, 0 to 1.
    fn see(&mut self, message: &str) -> f32 {
        // Talon doesn't say how far along it is, so each of its phases has a
        // part of the bar, and every message goes a bit further into it.
        if message.starts_with("Debloating Windows phase one") {
            (self.shown, self.until) = (0.25, 0.6);
        } else if message.starts_with("Debloating Windows phase two") {
            (self.shown, self.until) = (0.6, 0.95);
        } else {
            self.shown += (self.until - self.shown) * 0.02;
        }
        if let Some(change) = message.strip_prefix("> ") {
            self.change = change.trim_end_matches(['.', '…']).to_string();
        } else if message.starts_with("WARNING: Failed") && !self.change.is_empty() {
            self.add(format!("Talon couldn't do this: {}", self.change));
        } else if message.contains("feature change(s) failed") && self.failed.is_empty() {
            self.add("Talon couldn't make all of its changes".into());
        } else if message.starts_with("Could not completely remove OneDrive") {
            self.add(ONEDRIVE_FILES.into());
        } else if message.starts_with("OneDrive removal completed") {
            self.failed.retain(|f| f != ONEDRIVE_FILES);
        }
        self.shown
    }

    fn add(&mut self, problem: String) {
        if !self.failed.contains(&problem) {
            self.failed.push(problem);
        }
    }
}

impl TalonStep {
    /// Runs Talon in the admin helper and shows its log as it goes.
    fn run_in_helper(&self, talon: &Talon, ctx: &StepContext, watch: &mut Watch) -> Result<String> {
        let journal = crate::tweaks::Journal::default_path()?;
        let action = crate::elevate::Action::RunTalon {
            exe: talon.exe.clone(),
            options: self.opts,
        };
        let cancel = ctx.cancel_flag();
        let done = AtomicBool::new(false);
        let mut tail = LogTail::new(talon.dir().join(LOG));
        let mut show = |lines: Vec<String>| {
            for line in lines {
                if let Some((_, m)) = log_message(&line) {
                    ctx.log(format!("Talon: {m}"));
                    ctx.progress(watch.see(m), short(m));
                }
            }
        };
        let answer = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let r = crate::elevate::run_elevated_with(vec![action], &journal, Some(cancel));
                done.store(true, Ordering::SeqCst);
                r
            });
            while !done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(500));
                show(tail.read());
            }
            show(tail.read());
            worker
                .join()
                .unwrap_or_else(|_| Err(Error::msg("the admin helper stopped")))
        })?;
        ctx.check_cancelled()?;
        let r = first_result(answer)?;
        if r.ok {
            Ok(r.message)
        } else {
            Err(Error::msg(r.message))
        }
    }
}

fn first_result(result: crate::elevate::ElevatedResult) -> Result<crate::elevate::ActionResult> {
    result
        .results
        .into_iter()
        .next()
        .ok_or_else(|| Error::msg("the admin helper gave no answer"))
}

/// A log message cut to fit the progress line.
fn short(message: &str) -> String {
    const MAX: usize = 90;
    if message.chars().count() <= MAX {
        message.to_string()
    } else {
        let cut: String = message.chars().take(MAX).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like Talon 2026.12.20.19's preset, shortened, with a made-up new step.
    const STANDARD: &str = r#"{
        "preset_key": "standard",
        "version": 1,
        "items": [
            {"key": "remove-edge-permanently", "enabled": true},
            {"key": "uninstall-outlook", "enabled": true},
            {"key": "uninstall-onedrive", "enabled": true},
            {"key": "remove-whatsapp", "enabled": true},
            {"key": "browser-installation", "enabled": true},
            {"key": "program-installation", "enabled": false},
            {"key": "debloat-windows-phase-one", "enabled": true},
            {"key": "debloat-windows-phase-two", "enabled": true},
            {"key": "unpin-microsoft-store", "enabled": true},
            {"key": "registry-tweaks", "enabled": true},
            {"key": "configure-updates", "enabled": true},
            {"key": "group-policy", "enabled": false},
            {"key": "apply-background", "enabled": true},
            {"key": "remove-clippy", "enabled": true},
            {"key": "pause-updates-forever", "enabled": true}
        ],
        "winutil_config": {"WPFTweaks": ["WPFTweaksActivity", "WPFTweaksRemoveOneDrive", "WPFTweaksDisableUpdates"]},
        "win11debloat_args": "-Silent -RemoveApps -Apps Default -RemoveGamingApps -DisableGameBarIntegration -DisableTelemetry -DisableUpdateASAP",
        "registry_changes": null
    }"#;

    fn planned(opts: TalonOptions) -> (Plan, serde_json::Value) {
        let plan = plan(STANDARD, &opts, true).unwrap();
        let json = serde_json::from_str(&plan.json).unwrap();
        (plan, json)
    }

    #[test]
    fn plan_lists_every_step_and_never_touches_updates() {
        let all = TalonOptions {
            look: true,
            keep_xbox: false,
            remove_edge: true,
            new_steps: true,
        };
        for opts in [TalonOptions::default(), all] {
            let (plan, json) = planned(opts);
            let items = json["items"].as_array().unwrap();
            assert_eq!(items.len(), 15, "steps left out of the plan stay off too");
            for key in [
                "configure-updates",
                "apply-background",
                "browser-installation",
                "program-installation",
                "group-policy",
                "pause-updates-forever",
            ] {
                assert!(!plan.runs(key), "{key}");
                let item = items.iter().find(|i| i["key"] == key).unwrap();
                assert_eq!(item["enabled"], false, "{key}");
            }
            assert!(!plan.json.contains("-DisableUpdateASAP"));
            assert!(!plan.json.contains("WPFTweaksDisableUpdates"));
            assert_eq!(
                plan.taken_out,
                ["-DisableUpdateASAP", "WPFTweaksDisableUpdates"]
            );
            assert!(plan.runs("uninstall-onedrive") && plan.runs("remove-whatsapp"));
            assert_eq!(plan.runs("registry-tweaks"), opts.look);
            assert_eq!(plan.runs("unpin-microsoft-store"), opts.look);
            assert_eq!(plan.runs("remove-edge-permanently"), opts.remove_edge);
            // Talon falls back to its own list; `null` is what presets have.
            assert!(json.get("registry_changes").is_none());
        }
        let args = args(Path::new(r"C:\Temp dir\plan.json"));
        assert_eq!(args, ["headless=true", r"config=C:\Temp dir\plan.json"]);
    }

    #[test]
    fn steps_ngplus_doesnt_know_wait_for_the_user() {
        let (plan, _) = planned(TalonOptions::default());
        assert!(!plan.runs("remove-clippy"));
        assert_eq!(plan.new_steps, ["remove-clippy"]);
        let (plan, _) = planned(TalonOptions {
            new_steps: true,
            ..Default::default()
        });
        assert!(plan.runs("remove-clippy"));
        assert!(plan.new_steps.is_empty());
    }

    #[test]
    fn options_pick_the_preset() {
        assert_eq!(
            TalonOptions::default().preset(),
            "standard-no-visual-changes"
        );
        let look = TalonOptions {
            look: true,
            ..Default::default()
        };
        assert_eq!(look.preset(), "standard");
    }

    #[test]
    fn plan_keeps_xbox_unless_asked() {
        let (plan, json) = planned(TalonOptions::default());
        assert_eq!(
            json["win11debloat_args"],
            "-Silent -RemoveApps -Apps Default -DisableTelemetry"
        );
        assert_eq!(plan.debloat, ["-RemoveApps", "-Apps", "-DisableTelemetry"]);
        assert_eq!(
            json["winutil_config"]["WPFTweaks"][1],
            "WPFTweaksRemoveOneDrive"
        );
        let (plan, _) = planned(TalonOptions {
            keep_xbox: false,
            ..Default::default()
        });
        assert!(plan.has_option("-RemoveGamingApps"));
        assert!(plan.has_option("-DisableGameBarIntegration"));
    }

    #[test]
    fn plan_needs_a_real_preset() {
        let bad = |text: &str| plan(text, &TalonOptions::default(), true).is_err();
        assert!(bad("{}"));
        assert!(bad("not json"));
        assert!(bad(
            r#"{"items": [], "winutil_config": {}, "win11debloat_args": "-X"}"#
        ));
        assert!(bad(
            r#"{"items": [{"key": "debloat-windows-phase-two", "enabled": true}],
                "winutil_config": {"WPFTweaks": []}, "win11debloat_args": " -Silent "}"#
        ));
    }

    #[test]
    fn watch_follows_the_phases_and_notes_failures() {
        let mut watch = Watch::default();
        for _ in 0..200 {
            assert!(watch.see("Removing something") < 0.25);
        }
        assert_eq!(watch.see("Debloating Windows phase one (WinUtil)..."), 0.25);
        assert!(watch.see("Apply tweak: WPFTweaksServices") < 0.6);
        assert_eq!(
            watch.see("Debloating Windows phase two (Win11Debloat)..."),
            0.6
        );
        watch.see("> Disabling Microsoft Store search suggestions for user tester...");
        watch.see("WARNING: Failed to restrict ACL for store database");
        watch.see("> Disabling Windows Recall...");
        watch.see("WARNING: 1 feature change(s) failed. See output above for details.");
        assert_eq!(
            watch.failed,
            [
                "Talon couldn't do this: Disabling Microsoft Store search suggestions for user tester"
            ]
        );
        for _ in 0..500 {
            assert!(watch.see("Removing something") <= 0.95);
        }
    }

    #[test]
    fn onedrive_step_only_runs_with_onedrive() {
        let opts = TalonOptions::default();
        let there = plan(STANDARD, &opts, true).unwrap();
        assert!(there.runs("uninstall-onedrive") && !there.onedrive_gone);
        let gone = plan(STANDARD, &opts, false).unwrap();
        assert!(!gone.runs("uninstall-onedrive") && gone.onedrive_gone);
        assert!(gone.runs("uninstall-outlook") && gone.runs("debloat-windows-phase-two"));
        assert!(!gone.json.contains("WPFTweaksRemoveOneDrive"));
        let json: serde_json::Value = serde_json::from_str(&gone.json).unwrap();
        let step = json["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["key"] == "uninstall-onedrive")
            .unwrap();
        assert_eq!(step["enabled"], false, "listed, but off");
    }

    #[test]
    fn talon_versions_compare_by_number() {
        assert!(is_newer("2026.12.20.19", "2026.9.26.18"));
        assert!(is_newer("v2026.4.2.16-HOTFIX", "2026.4.2.15"));
        assert!(!is_newer("2026.9.26.18", "2026.9.26.18"));
        assert!(!is_newer("2026.9.26.18", "2026.12.20.19"));
        assert!(!is_newer("2026.9.26.18", "(version unknown)"));
        assert!(!is_newer("nightly", "2026.9.26.18"));
    }

    #[test]
    fn names_come_from_talons_folder() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "locales/en.json",
            r#"{"steps": {"remove_clippy": {"text": "Remove Clippy", "tooltip": "It looks like you're debloating."}}}"#,
        );
        let debloat = "external_scripts/Raphire-Win11Debloat-abc";
        write(
            &format!("{debloat}/Config/Features.json"),
            r#"{"Features": [{"FeatureId": "DisableBing", "Label": "No Bing"}, {"FeatureId": "Old", "Label": "Kept"}]}"#,
        );
        write(
            &format!("{debloat}/Config/Languages/en-US/Features.json"),
            "\u{feff}{\"Features\": {\"DisableBing\": {\"Label\": \"Disable Bing\"}}}",
        );
        let reg: Vec<u8> = "\"SubmitSamplesConsent\"=dword:00000002"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let regfile = dir
            .path()
            .join(debloat)
            .join("Regfiles/Disable_Telemetry.reg");
        std::fs::create_dir_all(regfile.parent().unwrap()).unwrap();
        std::fs::write(regfile, reg).unwrap();
        write(
            "external_scripts/winutil.ps1",
            "$x = $sync.configs.tweaks.$name.registry\r\n$y = @'\r\n{}\r\n'@\r\n$sync.configs.tweaks = @'\r\n{\"WPFTweaksActivity\": {\"Content\": \"Activity History - Disable\", \"Description\": \"Stops uploads.\"}}\r\n'@\r\n",
        );

        let t = Texts::read(dir.path());
        assert_eq!(t.step("remove-clippy").0, "Remove Clippy");
        assert_eq!(t.step("remove-something-else").0, "Remove something else");
        assert_eq!(t.option("-DisableBing"), "Disable Bing");
        assert_eq!(t.option("-Old"), "Kept");
        assert_eq!(t.option("-DisableEdgeAds"), "Disable Edge Ads");
        assert_eq!(
            t.tweak("WPFTweaksActivity"),
            ("Activity History - Disable".into(), "Stops uploads.".into())
        );
        assert_eq!(
            t.tweak("WPFTweaksDisableStoreSearch").0,
            "Disable Store Search"
        );
        assert!(t.stops_samples);
        // An empty folder: names made from the IDs.
        let none = Texts::read(&dir.path().join("nothing"));
        assert_eq!(none.step("remove-clippy").0, "Remove clippy");
        assert!(!none.stops_samples);
    }

    #[test]
    fn version_info_must_say_talon() {
        let talon = VersionInfo {
            product: Some("Talon".into()),
            company: Some("Raven Technologies Group LLC".into()),
            version: Some("2026.9.26.18".into()),
        };
        assert_eq!(talon.talon_version().unwrap(), "2026.9.26.18");
        let other = VersionInfo {
            product: Some("Something".into()),
            company: Some("Raven Technologies Group LLC".into()),
            version: None,
        };
        assert!(other.talon_version().is_err());
        let unnamed = VersionInfo::default();
        let err = unnamed.talon_version().unwrap_err().to_string();
        assert!(err.contains("nothing"), "{err}");
        let no_version = VersionInfo {
            version: None,
            ..talon
        };
        assert_eq!(no_version.talon_version().unwrap(), "(version unknown)");
    }

    #[test]
    fn version_info_reads_powershells_list() {
        // What `powershell_json` gets back on Windows for Talon.exe.
        let text = r#"[{"ProductName":"Talon","CompanyName":"Raven Technologies Group LLC","ProductVersion":"2026.9.26.18"}]"#;
        let infos: Vec<VersionInfo> = serde_json::from_str(text).unwrap();
        assert_eq!(infos[0].talon_version().unwrap(), "2026.9.26.18");
        // Read as one struct, the list fills the fields in order and fails.
        assert!(serde_json::from_str::<VersionInfo>(text).is_err());
    }

    #[test]
    fn reads_talon_log_lines() {
        let line = "2026-12-17 10:00:00 [INFO] root talon.main:12 [pid:1 tid:2 threadName:MainThread]: Executing ChrisTitusTech WinUtil";
        assert_eq!(
            log_message(line),
            Some(("INFO", "Executing ChrisTitusTech WinUtil"))
        );
        let script = "2026-12-25 18:26:34 [INFO] root util.run:9 [pid:1]: PCOMMAND STDOUT: [2026-12-25 18:26:34.711] [INFO] [Tweaks] Apply tweak: WPFTweaksWindowsAI";
        assert_eq!(
            log_message(script),
            Some(("INFO", "Apply tweak: WPFTweaksWindowsAI"))
        );
        let debug = "2026-12-17 10:00:00 [DEBUG] root a.b:1 [pid:1]: detail";
        assert_eq!(log_message(debug), None);
        assert_eq!(log_message("Hello, World!"), None);

        let lines: Vec<String> = [
            "2026-12-17 10:00:00 [INFO] root a.b:1 [pid:1]: Started",
            "2026-12-17 10:00:01 [ERROR] root a.b:2 [pid:1]: Windows 11 is required",
            "Traceback (most recent call last):",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            error_line(&lines).as_deref(),
            Some("Windows 11 is required")
        );
        // As Talon 2026.12.20.19 wrote it when a OneDrive file was in use.
        let onedrive: Vec<String> = [
            "2026-12-25 18:07:54 [ERROR] root a.b:30 [pid:1]: OneDrive removal failed",
            "2026-12-25 18:07:54 [ERROR] root a.b:197 [pid:1]: Could not completely remove OneDrive.",
            "RuntimeError: Some OneDrive removal operations failed:",
            "2026-12-25 18:07:54 [ERROR] root a.b:587 [pid:1]: Debloat step uninstall-onedrive failed",
            "2026-12-25 18:07:54 [ERROR] root a.b:617 [pid:1]: Installation stopped with exit code 1",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            error_line(&onedrive).as_deref(),
            Some("Could not completely remove OneDrive.")
        );
        let failed: Vec<&str> = onedrive.iter().filter_map(|l| failed_step(l)).collect();
        assert_eq!(failed, ["uninstall-onedrive"]);
        // WinUtil's own error says more than Talon's.
        let winutil: Vec<String> = [
            "2026-12-25 18:57:23 [INFO] root a.b:44 [pid:1]: PCOMMAND STDOUT: [2026-12-25 18:57:23.797] [ERROR] [Script] Program 'winget.exe' failed to run",
            "2026-12-25 18:57:24 [INFO] root a.b:44 [pid:1]: PCOMMAND STDOUT:",
            "2026-12-25 18:57:25 [ERROR] root a.b:9 [pid:1]: Failed to execute ChrisTitusTech WinUtil:",
            "2026-12-25 18:57:25 [ERROR] root a.b:587 [pid:1]: Debloat step debloat-windows-phase-one failed",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(log_message(&winutil[1]), None);
        assert_eq!(
            error_line(&winutil).as_deref(),
            Some("Program 'winget.exe' failed to run")
        );
        assert_eq!(
            error_line(&onedrive[3..]).as_deref(),
            Some("Installation stopped with exit code 1")
        );
        let plain = vec!["Invalid argument 'x'".to_string(), "---".to_string()];
        assert_eq!(error_line(&plain).as_deref(), Some("Invalid argument 'x'"));
    }

    #[test]
    fn finds_talon_with_its_presets() {
        let root = std::env::temp_dir().join(format!("ngplus-talon-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A bare Talon.exe without presets doesn't count.
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::write(bare.join(EXE), b"x").unwrap();
        assert_eq!(find(&[(root.clone(), 3)]), None);

        let dir = root.join("Talon").join("talon.dist");
        std::fs::create_dir_all(dir.join("presets")).unwrap();
        std::fs::write(dir.join(EXE), b"x").unwrap();
        for p in ["standard", "standard-no-visual-changes"] {
            std::fs::write(preset_path(&dir, p), STANDARD).unwrap();
        }
        assert_eq!(find(&[(root.clone(), 3)]), Some(dir.join(EXE)));
        // Windows Security took the exe: say so instead of "not there".
        std::fs::remove_file(dir.join(EXE)).unwrap();
        assert_eq!(find(&[(root.clone(), 3)]), None);
        let why = removed(&[(root.clone(), 3)]).unwrap();
        assert!(why.contains("Windows Security") && why.contains("talon.dist"));
        assert_eq!(removed(&[(bare.clone(), 3)]), None);
        std::fs::write(dir.join(EXE), b"x").unwrap();
        // Too deep for the limit.
        assert_eq!(find(&[(root.clone(), 1)]), None);
        assert!(check_folder(&dir.join(EXE)).is_ok());
        assert!(check_folder(&dir.join("presets").join("standard.json")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn log_tail_reads_only_new_lines() {
        let path =
            std::env::temp_dir().join(format!("ngplus-talon-log-{}.log", std::process::id()));
        std::fs::write(&path, "old line\n").unwrap();
        let mut tail = LogTail::new(path.clone());
        assert!(tail.read().is_empty());
        std::fs::write(&path, "old line\nnew one\nhalf").unwrap();
        assert_eq!(tail.read(), ["new one"]);
        std::fs::write(&path, "old line\nnew one\nhalf done\n").unwrap();
        assert_eq!(tail.read(), ["half done"]);
        // A new, shorter file starts over.
        std::fs::write(&path, "fresh\n").unwrap();
        assert_eq!(tail.read(), ["fresh"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn preview_says_what_stays_and_what_cant_be_undone() {
        let talon = Talon {
            exe: PathBuf::from(r"D:\Talon\Talon.exe"),
            version: "2026.12.20.19".into(),
        };
        let mut texts = Texts {
            stops_samples: true,
            ..Default::default()
        };
        // As Win11Debloat in Talon 2026.12.20.19 has it.
        let apps = serde_json::json!({"Apps": [
            {"AppId": "Microsoft.MicrosoftStickyNotes", "SelectedByDefault": true},
            {"AppId": ["Microsoft.PCManager", "Microsoft.MicrosoftPCManager"], "SelectedByDefault": true},
            {"AppId": "Microsoft.WindowsCalculator", "SelectedByDefault": false},
        ]});
        let names = serde_json::json!({
            "Microsoft.MicrosoftStickyNotes": {"FriendlyName": "Sticky Notes"},
            "Microsoft.PCManager": {"FriendlyName": "PC Manager"},
        });
        texts.add_apps(&apps, Some(&names));
        let installed = [
            "Microsoft.WindowsCalculator",
            "Microsoft.MicrosoftStickyNotes",
            "Microsoft.MicrosoftPCManager",
        ]
        .map(String::from);
        let found: Vec<String> = texts
            .apps_to_remove(&installed)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(found, ["PC Manager", "Sticky Notes"]);
        let show = |opts: TalonOptions| {
            let plan = plan(STANDARD, &opts, true).unwrap();
            let installed = ["Microsoft.MicrosoftStickyNotes".to_string()];
            preview_items(&talon, &opts, &plan, &texts, &installed)
        };
        let items = show(TalonOptions::default());
        assert_eq!(items[0].kind, ItemKind::Warning);
        let find = |label: &str| {
            items
                .iter()
                .find(|i| i.label == label)
                .unwrap_or_else(|| panic!("{label}"))
        };
        assert_eq!(find("Xbox app and Game Bar").kind, ItemKind::Info);
        assert_eq!(find("Microsoft Edge").kind, ItemKind::Info);
        assert_eq!(find("Remove whatsapp").kind, ItemKind::Remove);
        assert_eq!(
            find("New in Talon, left off: Remove clippy").kind,
            ItemKind::Info
        );
        assert_eq!(
            find("Windows Security stops sending file samples").kind,
            ItemKind::Warning
        );
        assert!(find("Left alone").detail.contains("Windows Update"));
        let store_apps = find("Preinstalled Store apps");
        assert!(store_apps.detail.starts_with("Sticky Notes. "));
        assert_eq!(
            find("Sticky Notes goes with its notes").kind,
            ItemKind::Warning
        );
        assert!(
            find("Taken out of Talon's preset")
                .detail
                .contains("-DisableUpdateASAP")
        );

        let all = show(TalonOptions {
            look: true,
            keep_xbox: false,
            remove_edge: true,
            new_steps: true,
        });
        let find = |label: &str| all.iter().find(|i| i.label == label).unwrap();
        assert_eq!(find("Remove Gaming Apps").kind, ItemKind::Remove);
        assert_eq!(find("Remove edge permanently").kind, ItemKind::Remove);
        assert_eq!(find("Remove clippy").kind, ItemKind::Remove);
        assert_eq!(find("Registry tweaks").kind, ItemKind::Change);
        assert!(!all.iter().any(|i| i.label == "Look"));
    }

    #[test]
    fn blocked_by_windows_security() {
        assert!(is_blocked(
            "Operation did not complete successfully because the file contains a virus or potentially unwanted software. (os error 225)"
        ));
        assert!(!is_blocked(
            "The system cannot find the file specified. (os error 2)"
        ));
    }
}
