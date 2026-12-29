//! Running external programs (winget, Ludusavi, PowerShell, powercfg ...).
//!
//! Every child process is started without a console window, its output is
//! read as UTF-8 (lossy), and long-running ones can be cancelled.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::error::{Error, Result};

/// Output of a finished program.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Exit code, if the program exited normally.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Creates a [`Command`] that won't flash a console window.
pub fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn program_name(cmd: &Command) -> String {
    cmd.get_program().to_string_lossy().into_owned()
}

/// Runs a program to completion and captures its output.
pub fn run(mut cmd: Command) -> Result<Output> {
    let program = program_name(&cmd);
    tracing::debug!(?cmd, "run");
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| not_found_or(&program, e))?;
    Ok(Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// The exe names of everything that runs, in lower case.
pub fn running_programs() -> std::collections::HashSet<String> {
    let mut cmd = command("tasklist");
    cmd.args(["/NH", "/FO", "CSV"]);
    run(cmd)
        .map(|o| {
            o.stdout
                .lines()
                .filter_map(|l| l.strip_prefix('"')?.split('"').next())
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_default()
}

fn not_found_or(program: &str, e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Error::NotInstalled(program.to_string())
    } else {
        Error::Command {
            program: program.to_string(),
            message: e.to_string(),
        }
    }
}

/// Runs a program and calls `on_line` for every line it prints (stdout and
/// stderr, split on `\n` and `\r` so progress spinners show up as lines).
/// The program is killed if `cancel` becomes true.
pub fn run_streaming(
    cmd: Command,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<Output> {
    stream(cmd, cancel, None, on_line)
}

/// [`run_streaming`], but stops the program when its output shows no
/// progress for `idle`: no new line with a letter or digit in it (spinner
/// frames don't count, a changing percentage does).
pub fn run_streaming_idle(
    cmd: Command,
    cancel: &AtomicBool,
    idle: Duration,
    on_line: impl FnMut(&str),
) -> Result<Output> {
    stream(cmd, cancel, Some(idle), on_line)
}

/// A Windows job object holding a child and everything it starts (winget's
/// installers: msiexec, NSIS setups...), so stopping it stops them all.
/// Without it, killing winget leaves the installer running and holding the
/// output pipes, and NGplus would wait for them forever. Processes are not
/// killed when NGplus just closes the handle (an installer may start the
/// installed app at the end, which must keep running).
struct ProcessGroup {
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl ProcessGroup {
    /// Puts `child` in a new job. `None` if Windows refuses (then only the
    /// child itself can be stopped).
    fn new(child: &std::process::Child) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW,
            };
            // SAFETY: plain Win32 calls with valid arguments; the job handle
            // is owned by the returned value and closed in Drop.
            #[allow(unsafe_code)]
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                if AssignProcessToJobObject(job, child.as_raw_handle() as _) == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(ProcessGroup { job })
            }
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            None
        }
    }

    fn kill_all(&self) {
        #[cfg(windows)]
        // SAFETY: `job` is a valid job handle owned by self.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job, 1);
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: closes the handle made in `new`, once.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}

/// How long to wait for the output pipes to close after stopping a program,
/// in case something outside the job still holds them.
const PIPE_GRACE: Duration = Duration::from_secs(10);

fn stream(
    mut cmd: Command,
    cancel: &AtomicBool,
    idle: Option<Duration>,
    mut on_line: impl FnMut(&str),
) -> Result<Output> {
    let program = program_name(&cmd);
    tracing::debug!(?cmd, "run (streaming)");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| not_found_or(&program, e))?;
    let group = ProcessGroup::new(&child);

    let (tx, rx) = std::sync::mpsc::channel::<(bool, Vec<u8>)>();
    let mut readers = Vec::new();
    for (is_err, pipe) in [
        (
            false,
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
        (
            true,
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
    ] {
        if let Some(mut pipe) = pipe {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((is_err, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            }));
        }
    }
    drop(tx);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    // One unfinished line per pipe, so stdout and stderr don't mix halves.
    let mut pending_out = Vec::new();
    let mut pending_err = Vec::new();
    let flush_lines = |pending: &mut Vec<u8>, on_line: &mut dyn FnMut(&str), all: bool| {
        while let Some(pos) = pending.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            let text = text.trim();
            if !text.is_empty() {
                on_line(text);
            }
        }
        if all && !pending.is_empty() {
            let text = String::from_utf8_lossy(pending).trim().to_string();
            if !text.is_empty() {
                on_line(&text);
            }
            pending.clear();
        }
    };

    let mut killed = false;
    let mut killed_at = std::time::Instant::now();
    let mut stalled = false;
    let mut pipes_closed = false;
    let stop = |child: &mut std::process::Child| {
        if let Some(group) = &group {
            group.kill_all();
        }
        let _ = child.kill();
    };
    let last_change = std::cell::Cell::new(std::time::Instant::now());
    let mut last_line = String::new();
    let mut watch = |line: &str| {
        if line.chars().any(|c| c.is_alphanumeric()) && line != last_line {
            last_line = line.to_string();
            last_change.set(std::time::Instant::now());
        }
        on_line(line);
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((is_err, chunk)) => {
                let (all, pending) = if is_err {
                    (&mut stderr, &mut pending_err)
                } else {
                    (&mut stdout, &mut pending_out)
                };
                all.extend_from_slice(&chunk);
                pending.extend_from_slice(&chunk);
                flush_lines(pending, &mut watch, false);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                pipes_closed = true;
                break;
            }
        }
        if killed {
            // Something outside the job may still hold the pipes: don't
            // wait for them forever.
            if killed_at.elapsed() >= PIPE_GRACE {
                break;
            }
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            killed = true;
            killed_at = std::time::Instant::now();
        } else if idle.is_some_and(|limit| last_change.get().elapsed() >= limit) {
            stop(&mut child);
            killed = true;
            killed_at = std::time::Instant::now();
            stalled = true;
        }
    }
    flush_lines(&mut pending_out, &mut watch, true);
    flush_lines(&mut pending_err, &mut watch, true);
    if pipes_closed {
        for r in readers {
            let _ = r.join();
        }
    }
    // Otherwise the reader threads end by themselves once the pipes close.
    let status = child.wait().map_err(|e| not_found_or(&program, e))?;
    if stalled {
        let minutes = idle.map(|d| d.as_secs().div_ceil(60)).unwrap_or_default();
        return Err(Error::Command {
            program,
            message: format!("showed no progress for {minutes} min, so it was stopped"),
        });
    }
    if killed {
        return Err(Error::Cancelled);
    }
    Ok(Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// A PowerShell command (Windows PowerShell 5.1, always present on Windows 11)
/// that prints UTF-8.
pub fn powershell_command(script: &str) -> Command {
    let mut cmd = command("powershell.exe");
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}"
    );
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    cmd
}

/// Runs a PowerShell script and fails if it exits with an error.
pub fn powershell(script: &str) -> Result<Output> {
    let out = run(powershell_command(script))?;
    if !out.success() {
        return Err(Error::Command {
            program: "PowerShell".into(),
            message: first_line(&out.stderr)
                .unwrap_or("unknown error")
                .to_string(),
        });
    }
    Ok(out)
}

/// Runs a PowerShell expression and parses its result as JSON.
/// The expression's output is always wrapped in an array, so `T` should be a
/// `Vec<_>`.
pub fn powershell_json<T: DeserializeOwned>(expression: &str) -> Result<T> {
    let out = powershell(&format!(
        "ConvertTo-Json -Compress -Depth 5 -InputObject @({expression})"
    ))?;
    let text = out.stdout.trim();
    let text = if text.is_empty() { "[]" } else { text };
    serde_json::from_str(text).map_err(|e| Error::parse("PowerShell output", e))
}

/// For `#[serde(deserialize_with = ...)]`: PowerShell 5.1 prints a list with
/// one item as that item, and an empty one as `null`.
pub fn one_or_many<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    use serde::Deserialize;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        Many(Vec<T>),
        One(T),
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(d)? {
        Some(OneOrMany::Many(v)) => v,
        Some(OneOrMany::One(x)) => vec![x],
        None => Vec::new(),
    })
}

/// Quotes a string for use inside a PowerShell single-quoted literal.
/// PowerShell also ends such a literal at the curly quotes U+2018-U+201B,
/// so those are doubled too (a doubled quote is one literal quote).
pub fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// First non-empty line of a text, trimmed.
pub fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_escapes_single_quotes() {
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert_eq!(ps_quote("Bob’s ‘x‚y‛"), "'Bob’’s ‘‘x‚‚y‛‛'");
    }

    #[cfg(windows)]
    #[test]
    fn curly_quotes_survive_powershell() {
        // Read-only: PowerShell just echoes the literal back.
        let text = "D:\\Bob’s ‘ISO’ ‚x‛ it's.iso";
        let out = powershell(&format!("Write-Output {}", ps_quote(text))).unwrap();
        assert_eq!(out.stdout.trim(), text);
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(first_line("\n  \n hello \nworld"), Some("hello"));
        assert_eq!(first_line("  "), None);
    }

    #[cfg(windows)]
    #[test]
    fn streaming_splits_lines() {
        let mut cmd = command("cmd.exe");
        cmd.args(["/C", "echo one&& echo two"]);
        let mut lines = Vec::new();
        let out =
            run_streaming(cmd, &AtomicBool::new(false), |l| lines.push(l.to_string())).unwrap();
        assert!(out.success());
        assert_eq!(lines, ["one", "two"]);
    }

    #[cfg(windows)]
    #[test]
    fn streaming_stops_a_program_without_progress() {
        let mut cmd = command("cmd.exe");
        cmd.args([
            "/C",
            "echo start&& ping -n 4 127.0.0.1 >nul 2>nul&& echo end",
        ]);
        let mut lines = Vec::new();
        let err = run_streaming_idle(
            cmd,
            &AtomicBool::new(false),
            Duration::from_millis(500),
            |l| lines.push(l.to_string()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no progress"), "{err}");
        assert_eq!(lines, ["start"]);
    }

    #[cfg(windows)]
    #[test]
    fn cancel_stops_child_processes_too() {
        // cmd starts ping (like winget starts an installer); ping holds the
        // output pipes for a minute. Cancel must stop both right away.
        let mut cmd = command("cmd.exe");
        cmd.args(["/C", "echo start&& ping -n 60 127.0.0.1"]);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            flag.store(true, Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        let err = run_streaming(cmd, &cancel, |_| {}).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}: the child kept the pipes open",
            started.elapsed()
        );
    }

    #[cfg(windows)]
    #[test]
    fn stdout_and_stderr_lines_stay_whole() {
        let mut cmd = command("cmd.exe");
        cmd.args(["/C", "echo out-line&& echo err-line 1>&2&& echo out-two"]);
        let mut lines = Vec::new();
        run_streaming(cmd, &AtomicBool::new(false), |l| lines.push(l.to_string())).unwrap();
        lines.sort();
        assert_eq!(lines, ["err-line", "out-line", "out-two"]);
    }

    #[test]
    fn missing_program_is_not_installed() {
        let err = run(command("definitely-not-a-real-program-ngplus")).unwrap_err();
        assert!(matches!(err, Error::NotInstalled(_)));
    }
}
