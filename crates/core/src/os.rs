//! Small Windows calls with no better home: the one-copy-at-a-time lock,
//! bringing a window to the front, and free space on a drive.

#![allow(unsafe_code)]

use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

/// Name of the lock the app window holds. `Local\` keeps it per signed-in
/// user, so each user can still have their own copy open. Every copy of the
/// exe (Desktop, backup drive, Downloads) shares it.
pub const APP_LOCK: &str = r"Local\NewGamePlus-app";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Held while this copy of the app is open; released when dropped (or when
/// the process ends). Must be dropped on the thread that took it.
pub struct InstanceLock(HANDLE);

// The handle is only a kernel object reference; the guard is not shared.
unsafe impl Send for InstanceLock {}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Takes the named lock, waiting up to `wait` for another copy that is
/// closing (an update restarts the app while the old copy is still exiting).
/// `None`: another copy is open.
pub fn acquire(name: &str, wait: Duration) -> Option<InstanceLock> {
    let name = wide(name);
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // No lock to be had (very unusual); don't keep the user out.
        tracing::warn!("could not create the app lock");
        return Some(InstanceLock(std::ptr::null_mut()));
    }
    let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    match unsafe { WaitForSingleObject(handle, ms) } {
        // A copy that crashed leaves the lock "abandoned": it's ours now.
        WAIT_OBJECT_0 | WAIT_ABANDONED => Some(InstanceLock(handle)),
        _ => {
            unsafe { CloseHandle(handle) };
            None
        }
    }
}

/// Restores and brings to the front the top-level window called `title`.
/// Returns false when there is no such window.
pub fn focus_window(title: &str) -> bool {
    let title = wide(title);
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd) != 0
    }
}

/// Bytes free for this user on the drive holding `path` (the folder itself
/// may not exist yet: the nearest existing parent is asked).
pub fn free_space(path: &Path) -> Option<u64> {
    disk_space(path).map(|(free, _)| free)
}

/// (bytes free for this user, total bytes) of the drive holding `path`.
/// The folder itself may not exist yet: the nearest existing parent is asked.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let mut dir = path;
    while !dir.exists() {
        dir = dir.parent()?;
    }
    let dir = wide(&dir.to_string_lossy());
    let mut free: u64 = 0;
    let mut total: u64 = 0;
    let ok =
        unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some((free, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_is_kept_out_until_the_first_closes() {
        let name = format!(r"Local\NewGamePlus-test-{}", std::process::id());
        let (took, rx_took) = std::sync::mpsc::channel();
        let (release, rx_release) = std::sync::mpsc::channel::<()>();
        let first = {
            let name = name.clone();
            std::thread::spawn(move || {
                let lock = acquire(&name, Duration::ZERO);
                took.send(lock.is_some()).unwrap();
                rx_release.recv().unwrap();
                drop(lock);
            })
        };
        assert!(rx_took.recv().unwrap());
        assert!(acquire(&name, Duration::from_millis(50)).is_none());
        release.send(()).unwrap();
        first.join().unwrap();
        assert!(acquire(&name, Duration::from_secs(2)).is_some());
    }

    #[test]
    fn free_space_asks_the_nearest_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let free = free_space(&dir.path().join("not").join("made")).unwrap();
        assert!(free > 0);
        assert_eq!(free_space(Path::new(r"\\?\no-such-volume\x")), None);
    }
}
