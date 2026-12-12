//! A small registry interface, so tweak logic can be tested against an
//! in-memory fake instead of the real Windows registry.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Registry root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Hive {
    #[serde(rename = "HKCU")]
    CurrentUser,
    #[serde(rename = "HKLM")]
    LocalMachine,
}

impl Hive {
    /// Writing here needs admin rights.
    pub fn needs_admin(self) -> bool {
        self == Hive::LocalMachine
    }
}

/// Writing this key needs admin rights: all of HKLM, and the user's own
/// `Software\Policies`, which Windows only lets admins write (a normal,
/// non-elevated process gets "Access is denied" there).
pub fn key_needs_admin(hive: Hive, key: &str) -> bool {
    hive.needs_admin()
        || key
            .trim_start_matches('\\')
            .to_ascii_lowercase()
            .strip_prefix(r"software\policies")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

impl fmt::Display for Hive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Hive::CurrentUser => "HKCU",
            Hive::LocalMachine => "HKLM",
        })
    }
}

/// A registry value. NewGame+ writes `Dword` and `String`; the other two
/// keep a value that was already there exactly as it was, so an undo puts
/// back the same type (in a journal: `{ expand = "..." }` or
/// `{ reg_type = 3, hex = "..." }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RegData {
    Dword(u32),
    String(String),
    /// REG_EXPAND_SZ: text with `%VARIABLES%`, expanded when read.
    Expand {
        expand: String,
    },
    /// Any other type, as its raw bytes in hex.
    Raw {
        reg_type: u32,
        hex: String,
    },
}

impl RegData {
    /// The text of a REG_SZ or REG_EXPAND_SZ value.
    pub fn text(&self) -> Option<&str> {
        match self {
            RegData::String(s) | RegData::Expand { expand: s } => Some(s),
            _ => None,
        }
    }

    /// Same value for a tweak's purposes: REG_SZ and REG_EXPAND_SZ with the
    /// same text count as equal.
    pub fn matches(&self, other: &RegData) -> bool {
        match (self.text(), other.text()) {
            (Some(a), Some(b)) => a == b,
            _ => self == other,
        }
    }
}

impl fmt::Display for RegData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegData::Dword(n) => write!(f, "{n}"),
            RegData::String(s) | RegData::Expand { expand: s } if s.is_empty() => {
                f.write_str("\"\"")
            }
            RegData::String(s) | RegData::Expand { expand: s } => write!(f, "\"{s}\""),
            RegData::Raw { reg_type, .. } => write!(f, "<type {reg_type}>"),
        }
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Read and write registry values. `name` "" is the key's default value.
pub trait Registry {
    /// `None` when the key or value doesn't exist.
    fn get(&self, hive: Hive, key: &str, name: &str) -> Result<Option<RegData>>;
    /// Creates the key if needed.
    fn set(&mut self, hive: Hive, key: &str, name: &str, data: &RegData) -> Result<()>;
    /// Removes a value. Missing values and keys are fine.
    fn delete(&mut self, hive: Hive, key: &str, name: &str) -> Result<()>;
    /// Whether the key exists.
    fn key_exists(&self, hive: Hive, key: &str) -> Result<bool>;
    /// Removes the key, but only if it has no values and no subkeys.
    fn delete_key_if_empty(&mut self, hive: Hive, key: &str) -> Result<()>;
    /// Lets tests look at a fake after it was used through the trait.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

fn reg_error(action: &str, hive: Hive, key: &str, e: impl fmt::Display) -> Error {
    Error::msg(format!(r"could not {action} {hive}\{key}: {e}"))
}

// ---------------------------------------------------------------------------
// The real registry

/// The Windows registry, through `winreg`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinRegistry;

#[cfg(windows)]
mod win {
    use std::io::ErrorKind;

    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, RegType};
    use winreg::types::FromRegValue;

    use super::*;

    fn reg_type_from(n: u32) -> Option<RegType> {
        use RegType::*;
        [
            REG_NONE,
            REG_SZ,
            REG_EXPAND_SZ,
            REG_BINARY,
            REG_DWORD,
            REG_DWORD_BIG_ENDIAN,
            REG_LINK,
            REG_MULTI_SZ,
            REG_RESOURCE_LIST,
            REG_FULL_RESOURCE_DESCRIPTOR,
            REG_RESOURCE_REQUIREMENTS_LIST,
            REG_QWORD,
        ]
        .into_iter()
        .find(|t| t.clone() as u32 == n)
    }

    fn root(hive: Hive) -> RegKey {
        RegKey::predef(match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        })
    }

    impl Registry for WinRegistry {
        fn get(&self, hive: Hive, key: &str, name: &str) -> Result<Option<RegData>> {
            let k = match root(hive).open_subkey_with_flags(key, KEY_READ) {
                Ok(k) => k,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(reg_error("open", hive, key, e)),
            };
            let raw = match k.get_raw_value(name) {
                Ok(v) => v,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(reg_error("read", hive, key, e)),
            };
            let as_raw = |raw: &winreg::RegValue| RegData::Raw {
                reg_type: raw.vtype.clone() as u32,
                hex: to_hex(&raw.bytes),
            };
            Ok(Some(match raw.vtype {
                RegType::REG_DWORD => u32::from_reg_value(&raw)
                    .map(RegData::Dword)
                    .unwrap_or_else(|_| as_raw(&raw)),
                RegType::REG_SZ => String::from_reg_value(&raw)
                    .map(RegData::String)
                    .unwrap_or_else(|_| as_raw(&raw)),
                RegType::REG_EXPAND_SZ => String::from_reg_value(&raw)
                    .map(|expand| RegData::Expand { expand })
                    .unwrap_or_else(|_| as_raw(&raw)),
                // Kept byte for byte, so undo can put it back as it was.
                _ => as_raw(&raw),
            }))
        }

        fn set(&mut self, hive: Hive, key: &str, name: &str, data: &RegData) -> Result<()> {
            let (k, _) = root(hive)
                .create_subkey(key)
                .map_err(|e| reg_error("create", hive, key, e))?;
            match data {
                RegData::Dword(n) => k.set_value(name, n),
                RegData::String(s) => k.set_value(name, s),
                RegData::Expand { expand } => {
                    let bytes: Vec<u8> = expand
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes)
                        .collect();
                    k.set_raw_value(
                        name,
                        &winreg::RegValue {
                            bytes: bytes.into(),
                            vtype: RegType::REG_EXPAND_SZ,
                        },
                    )
                }
                RegData::Raw { reg_type, hex } => {
                    let (Some(vtype), Some(bytes)) = (reg_type_from(*reg_type), from_hex(hex))
                    else {
                        return Err(reg_error("write", hive, key, "unknown value type"));
                    };
                    k.set_raw_value(
                        name,
                        &winreg::RegValue {
                            bytes: bytes.into(),
                            vtype,
                        },
                    )
                }
            }
            .map_err(|e| reg_error("write", hive, key, e))
        }

        fn delete(&mut self, hive: Hive, key: &str, name: &str) -> Result<()> {
            let k = match root(hive).open_subkey_with_flags(key, KEY_WRITE) {
                Ok(k) => k,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(reg_error("open", hive, key, e)),
            };
            match k.delete_value(name) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    Err(reg_error("delete a value in", hive, key, e))
                }
                _ => Ok(()),
            }
        }

        fn key_exists(&self, hive: Hive, key: &str) -> Result<bool> {
            match root(hive).open_subkey_with_flags(key, KEY_READ) {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
                Err(e) => Err(reg_error("open", hive, key, e)),
            }
        }

        fn delete_key_if_empty(&mut self, hive: Hive, key: &str) -> Result<()> {
            let k = match root(hive).open_subkey_with_flags(key, KEY_READ) {
                Ok(k) => k,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(reg_error("open", hive, key, e)),
            };
            if k.enum_keys().next().is_some() || k.enum_values().next().is_some() {
                return Ok(());
            }
            drop(k);
            match root(hive).delete_subkey(key) {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(reg_error("delete", hive, key, e)),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(not(windows))]
impl Registry for WinRegistry {
    fn get(&self, _: Hive, _: &str, _: &str) -> Result<Option<RegData>> {
        Ok(None)
    }
    fn set(&mut self, hive: Hive, key: &str, _: &str, _: &RegData) -> Result<()> {
        Err(reg_error("write", hive, key, "not on Windows"))
    }
    fn delete(&mut self, _: Hive, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    fn key_exists(&self, _: Hive, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn delete_key_if_empty(&mut self, _: Hive, _: &str) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The fake

/// An in-memory registry for tests. Key and value names are case-insensitive,
/// like the real one.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FakeRegistry {
    values: BTreeMap<(Hive, String, String), RegData>,
    keys: BTreeSet<(Hive, String)>,
}

impl FakeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn norm(key: &str) -> String {
        key.trim_matches('\\').to_lowercase()
    }

    /// Builder for test setup.
    pub fn with(mut self, hive: Hive, key: &str, name: &str, data: RegData) -> Self {
        self.set(hive, key, name, &data).expect("fake never fails");
        self
    }

    pub fn value_count(&self) -> usize {
        self.values.len()
    }
}

impl Registry for FakeRegistry {
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn key_exists(&self, hive: Hive, key: &str) -> Result<bool> {
        Ok(self.keys.contains(&(hive, Self::norm(key))))
    }

    fn get(&self, hive: Hive, key: &str, name: &str) -> Result<Option<RegData>> {
        Ok(self
            .values
            .get(&(hive, Self::norm(key), name.to_lowercase()))
            .cloned())
    }

    fn set(&mut self, hive: Hive, key: &str, name: &str, data: &RegData) -> Result<()> {
        let key = Self::norm(key);
        // Creating a key creates its parents.
        let mut path = String::new();
        for part in key.split('\\') {
            if !path.is_empty() {
                path.push('\\');
            }
            path.push_str(part);
            self.keys.insert((hive, path.clone()));
        }
        self.values
            .insert((hive, key, name.to_lowercase()), data.clone());
        Ok(())
    }

    fn delete(&mut self, hive: Hive, key: &str, name: &str) -> Result<()> {
        self.values
            .remove(&(hive, Self::norm(key), name.to_lowercase()));
        Ok(())
    }

    fn delete_key_if_empty(&mut self, hive: Hive, key: &str) -> Result<()> {
        let key = Self::norm(key);
        let prefix = format!("{key}\\");
        let has_values = self.values.keys().any(|(h, k, _)| *h == hive && *k == key);
        let has_subkeys = self
            .keys
            .iter()
            .any(|(h, k)| *h == hive && k.starts_with(&prefix));
        if !has_values && !has_subkeys {
            self.keys.remove(&(hive, key));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_values_keep_their_type_through_a_journal() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Entry {
            data: RegData,
        }
        for data in [
            RegData::Dword(1),
            RegData::String("plain".into()),
            RegData::Expand {
                expand: r"%USERPROFILE%\Documents".into(),
            },
            RegData::Raw {
                reg_type: 3,
                hex: "00ff10".into(),
            },
        ] {
            let text = toml::to_string(&Entry { data: data.clone() }).unwrap();
            let back: Entry = toml::from_str(&text).unwrap();
            assert_eq!(back.data, data, "{text}");
        }
        assert_eq!(from_hex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(from_hex("0"), None);
        assert_eq!(to_hex(&[0, 255, 16]), "00ff10");
    }

    #[test]
    fn old_journal_placeholders_are_not_written_back() {
        let mut reg = FakeRegistry::new();
        let prev = crate::tweaks::PreviousValue {
            hive: Hive::CurrentUser,
            key: r"Software\Test".into(),
            name: "Blob".into(),
            data: Some(RegData::String("<REG_BINARY>".into())),
        };
        assert!(crate::tweaks::restore_value_for_test(&mut reg, &prev).is_err());
        assert_eq!(
            reg.get(Hive::CurrentUser, r"Software\Test", "Blob")
                .unwrap(),
            None
        );
    }

    #[test]
    fn expand_and_plain_text_match_for_tweaks() {
        let plain = RegData::String("x".into());
        let expand = RegData::Expand { expand: "x".into() };
        assert!(plain.matches(&expand) && expand.matches(&plain));
        assert!(!plain.matches(&RegData::String("y".into())));
        assert!(!RegData::Dword(1).matches(&RegData::String("1".into())));
    }

    #[cfg(windows)]
    #[test]
    fn real_expand_values_are_read_as_expand() {
        // Read-only: Documents' location is a REG_EXPAND_SZ on every PC.
        let value = WinRegistry
            .get(
                Hive::CurrentUser,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
                "Personal",
            )
            .unwrap();
        assert!(matches!(value, Some(RegData::Expand { .. })), "{value:?}");
    }

    #[test]
    fn user_policies_need_admin() {
        assert!(key_needs_admin(Hive::LocalMachine, r"Software\Example"));
        assert!(key_needs_admin(
            Hive::CurrentUser,
            r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI"
        ));
        assert!(key_needs_admin(Hive::CurrentUser, r"\Software\Policies\X"));
        assert!(!key_needs_admin(
            Hive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        ));
        assert!(!key_needs_admin(Hive::CurrentUser, r"Software\PoliciesX"));
    }

    #[test]
    fn fake_is_case_insensitive() {
        let mut r = FakeRegistry::new();
        r.set(
            Hive::CurrentUser,
            r"Software\A",
            "Value",
            &RegData::Dword(1),
        )
        .unwrap();
        assert_eq!(
            r.get(Hive::CurrentUser, r"software\a", "VALUE").unwrap(),
            Some(RegData::Dword(1))
        );
        assert_eq!(
            r.get(Hive::LocalMachine, r"Software\A", "Value").unwrap(),
            None
        );
    }

    #[test]
    fn fake_deletes_only_empty_keys() {
        let mut r = FakeRegistry::new().with(Hive::CurrentUser, r"A\B", "x", RegData::Dword(1));
        r.delete_key_if_empty(Hive::CurrentUser, "A").unwrap();
        assert!(
            r.key_exists(Hive::CurrentUser, "A").unwrap(),
            "has a subkey"
        );
        r.delete(Hive::CurrentUser, r"A\B", "x").unwrap();
        r.delete_key_if_empty(Hive::CurrentUser, r"A\B").unwrap();
        assert!(!r.key_exists(Hive::CurrentUser, r"A\B").unwrap());
    }

    #[test]
    fn reg_data_from_toml() {
        #[derive(Deserialize)]
        struct T {
            a: RegData,
            b: RegData,
        }
        let t: T = toml::from_str("a = 1\nb = \"\"").unwrap();
        assert_eq!(t.a, RegData::Dword(1));
        assert_eq!(t.b, RegData::String(String::new()));
    }

    #[cfg(windows)]
    #[test]
    fn real_registry_reads_a_value_every_pc_has() {
        let r = WinRegistry;
        let build = r
            .get(
                Hive::LocalMachine,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
                "CurrentBuildNumber",
            )
            .unwrap();
        assert!(matches!(build, Some(RegData::String(s)) if !s.is_empty()));
        assert_eq!(
            r.get(Hive::CurrentUser, r"Software\NewGamePlus\DoesNotExist", "x")
                .unwrap(),
            None
        );
    }
}
