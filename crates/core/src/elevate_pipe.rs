//! The Windows plumbing for [`crate::elevate`]: starting the elevated helper
//! with UAC and the named pipe between it and the app.
//!
//! Who can talk to whom:
//! - the app creates the pipe (one instance, local clients only, random
//!   name) before Windows asks for admin permission;
//! - after the helper connects, the app checks that the client is the very
//!   process Windows started for it;
//! - the helper checks that the pipe's server is the app process that asked
//!   for it (its process ID is on the helper's command line).
//!
//! So no other program can feed the helper actions or read its answers.
//!
//! There are two pipes: requests and answers on the first, and a second one,
//! app to helper only, for [`crate::elevate::CANCEL`]. I/O on a synchronous
//! pipe handle runs one call at a time, so one pipe can't be read by one
//! thread while another writes to it.

#![allow(unsafe_code)]

use std::fs::File;
use std::io::BufReader;

use crate::error::{Error, Result};

/// Message when the UAC prompt is declined (or times out).
pub const DECLINED: &str = "Windows didn't get admin permission (the prompt was declined).";

/// How long the helper may take to connect after the prompt is answered.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The app's side of a running helper.
pub struct Helper {
    pub reader: BufReader<File>,
    pub writer: File,
    /// The cancel pipe (see the module notes).
    pub cancel: File,
    // Closing the pipe (dropping the files) makes the helper exit.
    #[cfg(windows)]
    _process: std::os::windows::io::OwnedHandle,
}

/// Why starting the helper failed.
pub enum StartError {
    /// The UAC prompt was declined.
    Declined,
    Other(Error),
}

/// The cancel pipe that goes with request pipe `name`.
pub fn cancel_pipe_name(name: &str) -> String {
    format!("{name}-cancel")
}

/// A pipe name nobody can guess.
fn random_pipe_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut parts = [0u64; 2];
    for (i, part) in parts.iter_mut().enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
        );
        h.write_usize(i);
        h.write_u32(std::process::id());
        *part = h.finish();
    }
    format!(
        r"\\.\pipe\ngplus-{}-{:016x}{:016x}",
        std::process::id(),
        parts[0],
        parts[1]
    )
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn last_error() -> u32 {
    // SAFETY: reads the calling thread's last-error value.
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}

/// Creates the pipe, asks Windows for admin rights to start
/// `exe elevated-session <pipe> <our pid>`, and waits for it to connect.
#[cfg(windows)]
pub fn start(exe: &std::path::Path) -> std::result::Result<Helper, StartError> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::Foundation::ERROR_CANCELLED;
    use windows_sys::Win32::Storage::FileSystem::{PIPE_ACCESS_DUPLEX, PIPE_ACCESS_OUTBOUND};
    use windows_sys::Win32::System::Threading::GetProcessId;
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let other = |m: String| StartError::Other(Error::msg(m));
    let name = random_pipe_name();
    let pipe = create_pipe(&name, PIPE_ACCESS_DUPLEX).map_err(StartError::Other)?;
    let cancel_pipe =
        create_pipe(&cancel_pipe_name(&name), PIPE_ACCESS_OUTBOUND).map_err(StartError::Other)?;

    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params = wide(&format!("elevated-session {name} {}", std::process::id()));
    // SAFETY: all-zero is a valid SHELLEXECUTEINFOW (null pointers, zero
    // flags); the fields set below point at buffers alive during the call.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: `info` is fully initialised and its pointers are valid.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let code = last_error();
        return Err(if code == ERROR_CANCELLED {
            StartError::Declined
        } else {
            other(format!("couldn't start the admin helper (error {code})"))
        });
    }
    if info.hProcess.is_null() {
        return Err(other("the admin helper didn't start".into()));
    }
    // SAFETY: with SEE_MASK_NOCLOSEPROCESS the handle is ours to close.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess as RawHandle) };
    let process_raw = pipe_raw(&process);
    // SAFETY: valid process handle.
    let helper_pid = unsafe { GetProcessId(process_raw) };

    // The helper connects to the request pipe first, then the cancel pipe.
    let started = std::time::Instant::now();
    for p in [&pipe, &cancel_pipe] {
        accept(p, Some(process_raw), helper_pid, started).map_err(StartError::Other)?;
    }
    let file = File::from(pipe);
    let writer = file
        .try_clone()
        .map_err(|e| other(format!("admin helper pipe: {e}")))?;
    Ok(Helper {
        reader: BufReader::new(file),
        writer,
        cancel: File::from(cancel_pipe),
        _process: process,
    })
}

/// A new pipe: one instance, local clients only, non-blocking until
/// [`accept`].
#[cfg(windows)]
fn create_pipe(name: &str, access: u32) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_FIRST_PIPE_INSTANCE;
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE,
    };
    let wname = wide(name);
    // SAFETY: `wname` is a NUL-terminated UTF-16 string that outlives the
    // call; a null security-attributes pointer means the default DACL.
    let pipe = unsafe {
        CreateNamedPipeW(
            wname.as_ptr(),
            access | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            std::ptr::null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(Error::msg(format!(
            "couldn't create the pipe for the admin helper (error {})",
            last_error()
        )));
    }
    // SAFETY: `pipe` is a valid handle we own from here on.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe as RawHandle) })
}

/// Waits for the client to connect (non-blocking pipe, so poll), checks
/// that it is process `client_pid`, then makes the pipe blocking.
/// `process`: give up when it exits.
#[cfg(windows)]
fn accept(
    pipe: &std::os::windows::io::OwnedHandle,
    process: Option<windows_sys::Win32::Foundation::HANDLE>,
    client_pid: u32,
    started: std::time::Instant,
) -> Result<()> {
    use windows_sys::Win32::Foundation::{
        ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE, PIPE_WAIT,
        SetNamedPipeHandleState,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let raw = pipe_raw(pipe);
    loop {
        // SAFETY: valid pipe handle; no OVERLAPPED.
        let ok = unsafe { ConnectNamedPipe(raw, std::ptr::null_mut()) };
        let code = last_error();
        if ok != 0 || code == ERROR_PIPE_CONNECTED {
            break;
        }
        if code != ERROR_PIPE_LISTENING {
            return Err(Error::msg(format!(
                "the admin helper couldn't connect (error {code})"
            )));
        }
        // SAFETY: valid process handle; 0 ms means "just check".
        if let Some(p) = process
            && unsafe { WaitForSingleObject(p, 0) } == WAIT_OBJECT_0
        {
            return Err(Error::msg("the admin helper stopped before it connected"));
        }
        if started.elapsed() > CONNECT_TIMEOUT {
            return Err(Error::msg("the admin helper didn't connect in time"));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Only the process Windows started for us may be on the other end.
    let mut pid = 0u32;
    // SAFETY: valid pipe handle and out pointer.
    let ok = unsafe { GetNamedPipeClientProcessId(raw, &mut pid) };
    if ok == 0 || pid != client_pid {
        return Err(Error::msg(
            "a different program connected to the admin helper's pipe, so it was closed",
        ));
    }

    // Blocking reads and writes from now on.
    let mode = PIPE_READMODE_BYTE | PIPE_WAIT;
    // SAFETY: valid pipe handle; `mode` lives during the call.
    if unsafe { SetNamedPipeHandleState(raw, &mode, std::ptr::null(), std::ptr::null()) } == 0 {
        return Err(Error::msg(format!(
            "couldn't set up the admin helper's pipe (error {})",
            last_error()
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn pipe_raw(h: &std::os::windows::io::OwnedHandle) -> windows_sys::Win32::Foundation::HANDLE {
    use std::os::windows::io::AsRawHandle;
    h.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE
}

#[cfg(not(windows))]
pub fn start(_exe: &std::path::Path) -> std::result::Result<Helper, StartError> {
    Err(StartError::Other(Error::msg(
        "admin rights are only asked for on Windows",
    )))
}

/// The helper's side: opens the request pipe and the cancel pipe, and
/// checks that their server is the app process that asked for them.
/// Returns the request reader and writer and the cancel reader.
#[cfg(windows)]
pub fn connect(name: &str, parent_pid: u32) -> Result<(BufReader<File>, File, BufReader<File>)> {
    if !name.starts_with(r"\\.\pipe\ngplus-") {
        return Err(Error::msg(format!("not a NewGame+ pipe: {name}")));
    }
    let file = open_pipe(name, true, parent_pid)?;
    let cancel = open_pipe(&cancel_pipe_name(name), false, parent_pid)?;
    let writer = file.try_clone().map_err(|e| Error::msg(e.to_string()))?;
    Ok((BufReader::new(file), writer, BufReader::new(cancel)))
}

#[cfg(windows)]
fn open_pipe(name: &str, write: bool, server_pid: u32) -> Result<File> {
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(write)
        .open(name)
        .map_err(|e| Error::msg(format!("couldn't open {name}: {e}")))?;
    let raw = {
        use std::os::windows::io::AsRawHandle;
        file.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE
    };
    let mut pid = 0u32;
    // SAFETY: valid pipe handle and out pointer.
    let ok = unsafe { GetNamedPipeServerProcessId(raw, &mut pid) };
    if ok == 0 || pid != server_pid {
        return Err(Error::msg(
            "the pipe doesn't belong to the NewGame+ that asked for admin rights",
        ));
    }
    Ok(file)
}

#[cfg(not(windows))]
pub fn connect(_name: &str, _parent_pid: u32) -> Result<(BufReader<File>, File, BufReader<File>)> {
    Err(Error::msg("only on Windows"))
}

/// Both ends of a real request pipe and cancel pipe inside this process,
/// for tests: (app reader, app writer, app cancel, helper reader, helper
/// writer, helper cancel reader).
#[cfg(all(test, windows))]
#[allow(clippy::type_complexity)]
pub(crate) fn test_pair() -> (
    BufReader<File>,
    File,
    File,
    BufReader<File>,
    File,
    BufReader<File>,
) {
    use windows_sys::Win32::Storage::FileSystem::{PIPE_ACCESS_DUPLEX, PIPE_ACCESS_OUTBOUND};
    let me = std::process::id();
    let name = random_pipe_name();
    let pipe = create_pipe(&name, PIPE_ACCESS_DUPLEX).unwrap();
    let cancel_pipe = create_pipe(&cancel_pipe_name(&name), PIPE_ACCESS_OUTBOUND).unwrap();
    let started = std::time::Instant::now();
    let helper_file = open_pipe(&name, true, me).unwrap();
    accept(&pipe, None, me, started).unwrap();
    let helper_cancel = open_pipe(&cancel_pipe_name(&name), false, me).unwrap();
    accept(&cancel_pipe, None, me, started).unwrap();
    let app = File::from(pipe);
    let app_writer = app.try_clone().unwrap();
    let helper_writer = helper_file.try_clone().unwrap();
    (
        BufReader::new(app),
        app_writer,
        File::from(cancel_pipe),
        BufReader::new(helper_file),
        helper_writer,
        BufReader::new(helper_cancel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_names_differ_and_are_ours() {
        let a = random_pipe_name();
        let b = random_pipe_name();
        assert_ne!(a, b);
        assert!(a.starts_with(r"\\.\pipe\ngplus-"));
        assert!(a.len() > 40);
    }
}
