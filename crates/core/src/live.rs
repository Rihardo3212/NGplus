//! Telling running Windows that a setting changed (see [`Refresh`]), so mouse
//! acceleration, Sticky Keys and dark mode switch over without signing out.
//! The registry values are written first by the tweak itself; these calls
//! only hand the same values to Windows, the way the Settings app does.

#![allow(unsafe_code)]

use crate::host::{LiveSettings, Refresh};
use crate::registry::{Hive, RegData, Registry};

/// The real one.
#[derive(Debug, Default)]
pub struct WinLive;

const MOUSE_KEY: &str = r"Control Panel\Mouse";
const STICKY_KEY: &str = r"Control Panel\Accessibility\StickyKeys";

/// A REG_SZ (or DWORD) number from the user's profile.
fn number(reg: &dyn Registry, key: &str, name: &str) -> Option<u32> {
    match reg.get(Hive::CurrentUser, key, name).ok()?? {
        RegData::String(s) => s.trim().parse().ok(),
        RegData::Dword(d) => Some(d),
        _ => None,
    }
}

/// `[threshold1, threshold2, acceleration]` as SPI_SETMOUSE takes them.
pub fn mouse_params(reg: &dyn Registry) -> Option<[i32; 3]> {
    Some([
        number(reg, MOUSE_KEY, "MouseThreshold1")? as i32,
        number(reg, MOUSE_KEY, "MouseThreshold2")? as i32,
        number(reg, MOUSE_KEY, "MouseSpeed")? as i32,
    ])
}

pub fn sticky_flags(reg: &dyn Registry) -> Option<u32> {
    number(reg, STICKY_KEY, "Flags")
}

impl LiveSettings for WinLive {
    fn refresh(&mut self, what: Refresh, reg: &dyn Registry) -> bool {
        let ok = match what {
            Refresh::None => true,
            Refresh::Mouse => mouse_params(reg).is_some_and(set_mouse),
            Refresh::StickyKeys => sticky_flags(reg).is_some_and(set_sticky_keys),
            Refresh::Theme => {
                // On the first message a running program may only refresh the
                // colors it remembers and still answer with the old ones (this
                // app does), so it follows on the second.
                let first = broadcast("ImmersiveColorSet");
                std::thread::sleep(std::time::Duration::from_millis(300));
                broadcast("ImmersiveColorSet") && first
            }
        };
        if !ok {
            tracing::warn!(?what, "couldn't tell Windows about the change");
        }
        ok
    }
}

#[cfg(windows)]
const SPIF: u32 = windows_sys::Win32::UI::WindowsAndMessaging::SPIF_UPDATEINIFILE
    | windows_sys::Win32::UI::WindowsAndMessaging::SPIF_SENDCHANGE;

#[cfg(windows)]
fn set_mouse(mut params: [i32; 3]) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_SETMOUSE, SystemParametersInfoW};
    // SAFETY: SPI_SETMOUSE reads an array of three ints from the pointer,
    // which lives during the call.
    unsafe { SystemParametersInfoW(SPI_SETMOUSE, 0, params.as_mut_ptr().cast(), SPIF) != 0 }
}

/// STICKYKEYS from winuser.h.
#[cfg(windows)]
#[repr(C)]
struct StickyKeys {
    cb_size: u32,
    dw_flags: u32,
}

#[cfg(windows)]
fn set_sticky_keys(flags: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_SETSTICKYKEYS, SystemParametersInfoW};
    let size = std::mem::size_of::<StickyKeys>() as u32;
    let mut sk = StickyKeys {
        cb_size: size,
        dw_flags: flags,
    };
    // SAFETY: SPI_SETSTICKYKEYS reads a STICKYKEYS of `size` bytes from the
    // pointer, which lives during the call.
    unsafe {
        SystemParametersInfoW(
            SPI_SETSTICKYKEYS,
            size,
            (&mut sk as *mut StickyKeys).cast(),
            SPIF,
        ) != 0
    }
}

/// Sends WM_SETTINGCHANGE with `area` to every top-level window. Windows
/// that hang are skipped after a second.
#[cfg(windows)]
fn broadcast(area: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    let wide: Vec<u16> = area.encode_utf16().chain(std::iter::once(0)).collect();
    let mut result = 0usize;
    // SAFETY: `wide` is a NUL-terminated string that outlives the call;
    // the result pointer is valid.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        ) != 0
    }
}

#[cfg(not(windows))]
fn set_mouse(_: [i32; 3]) -> bool {
    false
}
#[cfg(not(windows))]
fn set_sticky_keys(_: u32) -> bool {
    false
}
#[cfg(not(windows))]
fn broadcast(_: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::FakeRegistry;

    #[test]
    fn reads_the_values_windows_saved() {
        let mut reg = FakeRegistry::new();
        for (name, v) in [
            ("MouseSpeed", "0"),
            ("MouseThreshold1", "0"),
            ("MouseThreshold2", "10"),
        ] {
            reg.set(
                Hive::CurrentUser,
                MOUSE_KEY,
                name,
                &RegData::String(v.into()),
            )
            .unwrap();
        }
        assert_eq!(mouse_params(&reg), Some([0, 10, 0]));
        assert_eq!(sticky_flags(&reg), None);
        reg.set(
            Hive::CurrentUser,
            STICKY_KEY,
            "Flags",
            &RegData::String("506".into()),
        )
        .unwrap();
        assert_eq!(sticky_flags(&reg), Some(506));
        // A missing value: nothing is sent.
        reg.delete(Hive::CurrentUser, MOUSE_KEY, "MouseSpeed")
            .unwrap();
        assert_eq!(mouse_params(&reg), None);
    }
}
