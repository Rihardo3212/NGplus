//! Wi-Fi networks and their passwords, saved with Windows' own `netsh wlan`.
//!
//! The exported files hold the passwords as readable text, so this is only
//! done when the user ticks it. Exporting passwords and adding networks for
//! all users needs admin rights ([`crate::elevate::Action`]).

use std::path::{Path, PathBuf};

use crate::backup_dir::{BackupDir, plural};
use crate::elevate::Action;
use crate::error::{Error, Result};
use crate::job::{ItemKind, ManualItem, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;

/// Runs `netsh wlan` with these arguments; tests use a fake.
pub type Netsh<'a> = dyn Fn(&[String]) -> Result<process::Output> + 'a;

pub fn netsh(args: &[String]) -> Result<process::Output> {
    let mut cmd = process::command("netsh");
    cmd.arg("wlan").args(args);
    process::run(cmd)
}

/// The names in `netsh wlan show profiles`. The words around them are in
/// Windows' language, so only the shape counts: `    … : name`.
fn parse_names(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with(' '))
        .filter_map(|l| l.split_once(" : "))
        .map(|(_, name)| name.trim().to_string())
        .filter(|n| !n.is_empty() && !(n.starts_with('<') && n.ends_with('>')))
        .collect()
}

/// The Wi-Fi networks this PC knows. Empty without Wi-Fi.
pub fn known_networks() -> Vec<String> {
    known_with(&netsh)
}

fn known_with(netsh: &Netsh) -> Vec<String> {
    netsh(&["show".into(), "profiles".into()])
        .ok()
        .filter(|o| o.success())
        .map(|o| parse_names(&o.stdout))
        .unwrap_or_default()
}

/// The exported networks in a backup.
pub fn saved_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")))
        .collect();
    out.sort();
    out
}

/// The network's name in an exported profile.
fn profile_name(xml: &str) -> Option<String> {
    let start = xml.find("<name>")? + "<name>".len();
    let end = start + xml[start..].find("</name>")?;
    Some(
        xml[start..end]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// The elevated helper only works in the `wifi` folder of a backup.
fn check_dir(dir: &Path) -> Result<()> {
    let ok = dir.is_absolute()
        && dir.file_name().is_some_and(|n| n == "wifi")
        && dir
            .parent()
            .is_some_and(|p| p.join("manifest.toml").is_file());
    if ok {
        Ok(())
    } else {
        Err(Error::msg(format!("{} isn't in a backup", dir.display())))
    }
}

/// `netsh` prints its errors to stdout, in Windows' language.
fn why(out: &process::Output) -> String {
    process::first_line(&out.stdout)
        .or_else(|| process::first_line(&out.stderr))
        .unwrap_or("netsh didn't say why")
        .to_string()
}

/// Writes every network with its password into `dir`. Needs admin rights.
/// Returns how many files are there.
pub fn export(dir: &Path) -> Result<usize> {
    export_with(&netsh, dir)
}

fn export_with(netsh: &Netsh, dir: &Path) -> Result<usize> {
    check_dir(dir)?;
    // netsh says "no wireless interface" with exit code 0.
    if known_with(netsh).is_empty() {
        return Err(Error::msg("this PC has no saved Wi-Fi networks"));
    }
    crate::error::create_dir_all(dir)?;
    let out = netsh(&[
        "export".into(),
        "profile".into(),
        "key=clear".into(),
        format!("folder={}", dir.display()),
    ])?;
    let files = saved_files(dir).len();
    if !out.success() || files == 0 {
        return Err(Error::msg(why(&out)));
    }
    Ok(files)
}

/// What [`import`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Imported {
    pub added: usize,
    /// Windows knew these already; their password isn't touched.
    pub known: usize,
    pub failed: Vec<String>,
}

/// Adds the networks in `dir` that Windows doesn't know. Needs admin rights.
pub fn import(dir: &Path) -> Result<Imported> {
    import_with(&netsh, dir)
}

fn import_with(netsh: &Netsh, dir: &Path) -> Result<Imported> {
    check_dir(dir)?;
    let known = known_with(netsh);
    let mut out = Imported::default();
    let mut tried = Vec::new();
    for file in saved_files(dir) {
        let bytes = std::fs::read(&file).map_err(|e| Error::io("could not read", &file, e))?;
        let name = profile_name(&String::from_utf8_lossy(&bytes));
        if name.as_ref().is_some_and(|n| known.contains(n)) {
            out.known += 1;
            continue;
        }
        let result = netsh(&[
            "add".into(),
            "profile".into(),
            format!("filename={}", file.display()),
            "user=all".into(),
        ])?;
        let name = name.unwrap_or_else(|| file.display().to_string());
        tried.push((name, why(&result)));
    }
    // Ask Windows instead of trusting netsh's exit code.
    let known = known_with(netsh);
    for (name, why) in tried {
        if known.contains(&name) {
            out.added += 1;
        } else {
            out.failed.push(format!("{name}: {why}"));
        }
    }
    Ok(out)
}

/// Runs one of the two admin actions, itself or through the helper.
fn as_admin(action: Action) -> Result<String> {
    let journal = crate::tweaks::Journal::default_path()?;
    crate::elevate::run_elevated(vec![action], &journal)?
        .results
        .into_iter()
        .next()
        .ok_or_else(|| Error::msg("the admin step returned nothing"))
        .and_then(|r| {
            if r.ok {
                Ok(r.message)
            } else {
                Err(Error::Message(r.message))
            }
        })
}

/// Saves the networks into the backup (asks for admin rights).
pub(crate) fn back_up(backup: &BackupDir) -> Result<usize> {
    let dir = absolute(&backup.wifi_dir())?;
    if crate::elevate::is_elevated() {
        return export(&dir);
    }
    as_admin(Action::ExportWifi { dir }).map(|n| n.parse().unwrap_or(0))
}

fn absolute(dir: &Path) -> Result<PathBuf> {
    std::path::absolute(dir).map_err(|e| Error::io("could not find", dir, e))
}

/// After reset: gives Windows the saved networks back. Runs before
/// everything that needs the internet.
pub struct WifiRestore {
    dir: PathBuf,
}

impl WifiRestore {
    /// `None` when the backup has no networks.
    pub fn new(backup: &BackupDir) -> Option<Self> {
        let dir = absolute(&backup.wifi_dir()).ok()?;
        (!saved_files(&dir).is_empty()).then_some(WifiRestore { dir })
    }
}

impl Step for WifiRestore {
    fn title(&self) -> String {
        "Restore Wi-Fi networks".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let count = saved_files(&self.dir).len();
        Ok(Preview {
            summary: plural(count, "network"),
            items: vec![
                PreviewItem::new(
                    ItemKind::Add,
                    plural(count, "Wi-Fi network"),
                    "added with their passwords, so this PC connects by itself. Networks Windows knows already stay as they are",
                )
                .admin(true),
            ],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        ctx.progress(0.1, "Adding Wi-Fi networks…");
        let done: Imported = if crate::elevate::is_elevated() {
            import(&self.dir)?
        } else {
            let text = as_admin(Action::ImportWifi {
                dir: self.dir.clone(),
            })?;
            serde_json::from_str(&text).map_err(|e| Error::msg(e.to_string()))?
        };
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} added · {} already known",
            plural(done.added, "network"),
            done.known
        ));
        report.warnings = done.failed;
        report.manual.push(ManualItem {
            name: "Wi-Fi passwords in the backup".into(),
            detail: format!(
                "Anyone with the backup drive can read them. Delete {} when you don't need it anymore",
                self.dir.display()
            ),
            url: Some(self.dir.display().to_string()),
        });
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const SHOW: &str = "\r\nProfiles on interface Wi-Fi:\r\n\r\nGroup policy profiles (read only)\r\n---------------------------------\r\n    <None>\r\n\r\nUser profiles\r\n-------------\r\n    All User Profile     : Home & Garden\r\n    All User Profile     : Cafe : 2\r\n";

    fn ok(stdout: &str) -> Result<process::Output> {
        Ok(process::Output {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    fn backup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manifest.toml"), "").unwrap();
        let wifi = dir.path().join("wifi");
        (dir, wifi)
    }

    #[test]
    fn names_are_read_in_any_language() {
        assert_eq!(parse_names(SHOW), ["Home & Garden", "Cafe : 2"]);
        let german = "Profile auf Schnittstelle WLAN:\n\nBenutzerprofile\n---------------\n    Profil für alle Benutzer : Heimnetz\n";
        assert_eq!(parse_names(german), ["Heimnetz"]);
        assert!(parse_names("There is no wireless interface on the system.").is_empty());
    }

    #[test]
    fn exports_only_into_a_backup() {
        let (dir, wifi) = backup();
        let target = wifi.clone();
        let fake = move |args: &[String]| {
            if args[0] == "show" {
                return ok(SHOW);
            }
            assert!(args.contains(&"key=clear".to_string()));
            std::fs::write(target.join("Wi-Fi-Home.xml"), "<name>Home</name>").unwrap();
            ok("")
        };
        assert_eq!(export_with(&fake, &wifi).unwrap(), 1);
        assert!(
            export_with(&fake, dir.path()).is_err(),
            "not the wifi folder"
        );
        let other = tempfile::tempdir().unwrap();
        assert!(export_with(&fake, &other.path().join("wifi")).is_err());
        assert!(export_with(&fake, Path::new("wifi")).is_err());
    }

    #[test]
    fn no_wifi_card_is_an_error_not_an_empty_backup() {
        let (_dir, wifi) = backup();
        std::fs::create_dir_all(&wifi).unwrap();
        std::fs::write(wifi.join("old.xml"), "<name>Old</name>").unwrap();
        // What netsh really does on a PC without Wi-Fi: exit code 0.
        let fake = |_: &[String]| ok("There is no wireless interface on the system.\r\n");
        assert!(export_with(&fake, &wifi).is_err());
        let done = import_with(&fake, &wifi).unwrap();
        assert_eq!(done.added, 0);
        assert!(done.failed[0].starts_with("Old: There is no wireless"));
    }

    #[test]
    fn known_networks_keep_their_password() {
        let (_dir, wifi) = backup();
        std::fs::create_dir_all(&wifi).unwrap();
        let write = |file: &str, name: &str| {
            let xml = format!("<?xml version=\"1.0\"?>\n<WLANProfile>\n<name>{name}</name>");
            std::fs::write(wifi.join(file), xml).unwrap();
        };
        write("a.xml", "Home &amp; Garden");
        write("b.xml", "New");
        write("c.xml", "Broken");
        std::fs::write(wifi.join("notes.txt"), "not a network").unwrap();
        let added = Mutex::new(Vec::new());
        let fake = |args: &[String]| {
            if args[0] == "show" {
                let more = if added.lock().unwrap().is_empty() {
                    ""
                } else {
                    "    All User Profile     : New\n"
                };
                return ok(&format!("{SHOW}{more}"));
            }
            added.lock().unwrap().push(args[2].clone());
            if args[2].ends_with("c.xml") {
                return Ok(process::Output {
                    code: Some(1),
                    stdout: "Profile format error.".into(),
                    stderr: String::new(),
                });
            }
            ok("")
        };
        let done = import_with(&fake, &wifi).unwrap();
        assert_eq!((done.added, done.known), (1, 1));
        assert_eq!(done.failed, ["Broken: Profile format error."]);
        assert_eq!(added.lock().unwrap().len(), 2, "Home wasn't touched");
    }
}
