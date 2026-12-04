//! Shells in the project folder for the UI's terminal panel. Each runs in a pseudo-terminal and
//! is read by long polling, so the desktop and the web shell reach it through the plain workspace
//! calls (`termOpen`, `termWrite`, `termRead`, `termResize`, `termClose`).

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Output kept for a terminal nobody reads; older output is dropped.
const MAX_BUFFER: usize = 1 << 20;
/// How long `read` waits for output before it returns empty.
const POLL: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Output {
    buf: Vec<u8>,
    closed: bool,
}
type Shared = Arc<(Mutex<Output>, Condvar)>;

struct Term {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    out: Shared,
}

// ponytail: a shell whose page was closed without `termClose` lives until the process exits;
// reap terminals that stop polling if that matters for a long-running `serve`.
fn terms() -> MutexGuard<'static, HashMap<String, Term>> {
    static TERMS: OnceLock<Mutex<HashMap<String, Term>>> = OnceLock::new();
    let m = TERMS.get_or_init(Default::default);
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock(m: &Mutex<Output>) -> MutexGuard<'_, Output> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: if rows == 0 { 24 } else { rows },
        cols: if cols == 0 { 80 } else { cols },
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// `TUSKWRIGHT_SHELL`, else PowerShell on Windows and `$SHELL` elsewhere.
fn shell() -> CommandBuilder {
    if let Ok(s) = std::env::var("TUSKWRIGHT_SHELL") {
        return CommandBuilder::new(s);
    }
    if cfg!(windows) {
        // PowerShell 7 when installed: Windows PowerShell 5 often refuses the user's profile.
        let pwsh = std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()));
        let mut c = CommandBuilder::new(if pwsh { "pwsh.exe" } else { "powershell.exe" });
        c.arg("-NoLogo");
        c
    } else {
        let mut c =
            CommandBuilder::new(std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()));
        c.env("TERM", "xterm-256color");
        c
    }
}

/// Starts a shell in `dir`; returns its id.
pub fn open(dir: &str, cols: u16, rows: u16) -> Result<String, String> {
    if !std::path::Path::new(dir).is_dir() {
        return Err(format!("{dir} is not a folder"));
    }
    let pair = native_pty_system()
        .openpty(size(cols, rows))
        .map_err(|e| e.to_string())?;
    let mut cmd = shell();
    cmd.cwd(dir);
    // The downloaded PostgreSQL tools (psql, pg_dump, ...) come first on the shell's PATH.
    if let Some(b) = crate::pgtools::bin() {
        let rest = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(b).chain(std::env::split_paths(&rest));
        if let Ok(p) = std::env::join_paths(paths) {
            cmd.env("PATH", p);
        }
    }
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("cannot start the shell: {e}"))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let out: Shared = Arc::default();
    let o = out.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            let n = reader.read(&mut chunk).unwrap_or(0);
            let (m, cv) = &*o;
            let mut g = lock(m);
            if n == 0 {
                g.closed = true;
                cv.notify_all();
                return;
            }
            g.buf.extend_from_slice(&chunk[..n]);
            if g.buf.len() > MAX_BUFFER {
                let extra = g.buf.len() - MAX_BUFFER;
                g.buf.drain(..extra);
            }
            cv.notify_all();
        }
    });
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("t{}", NEXT.fetch_add(1, Ordering::Relaxed));
    terms().insert(
        id.clone(),
        Term {
            master: pair.master,
            writer,
            child,
            out,
        },
    );
    Ok(id)
}

/// Types `text` into the shell.
pub fn write(id: &str, text: &str) -> Result<(), String> {
    let mut t = terms();
    let term = t.get_mut(id).ok_or("the terminal has closed")?;
    term.writer
        .write_all(text.as_bytes())
        .and_then(|_| term.writer.flush())
        .map_err(|e| e.to_string())
}

/// Output since the last read, waiting up to `POLL` for some; `closed` once the shell has exited.
pub fn read(id: &str) -> Result<(String, bool), String> {
    let (out, exited) = {
        let mut t = terms();
        let term = t.get_mut(id).ok_or("the terminal has closed")?;
        let exited = matches!(term.child.try_wait(), Ok(Some(_)));
        (term.out.clone(), exited)
    };
    let (m, cv) = &*out;
    let mut g = lock(m);
    if g.buf.is_empty() && !g.closed && !exited {
        g = cv
            .wait_timeout_while(g, POLL, |o| o.buf.is_empty() && !o.closed)
            .map(|(g, _)| g)
            .unwrap_or_else(|e| e.into_inner().0);
    }
    // Keep a multi-byte character split across reads for the next one.
    let take = match std::str::from_utf8(&g.buf) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => g.buf.len(),
    };
    let text = String::from_utf8_lossy(&g.buf[..take]).into_owned();
    g.buf.drain(..take);
    Ok((text.clone(), g.closed || (exited && text.is_empty())))
}

pub fn resize(id: &str, cols: u16, rows: u16) -> Result<(), String> {
    let t = terms();
    let term = t.get(id).ok_or("the terminal has closed")?;
    term.master
        .resize(size(cols, rows))
        .map_err(|e| e.to_string())
}

/// Ends the shell.
pub fn close(id: &str) {
    if let Some(mut term) = terms().remove(id) {
        let _ = term.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_runs_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("tusk-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = open(&dir.to_string_lossy(), 120, 30).unwrap();
        // `$((6*7))` is arithmetic in sh and a subexpression in PowerShell: both print 42.
        write(&id, "echo tusk-$((6*7))-ok\r").unwrap();
        let mut seen = String::new();
        for _ in 0..30 {
            let (text, closed) = read(&id).unwrap();
            // A terminal answers "where is the cursor?" (Windows' ConPTY asks before it starts).
            if text.contains("\x1b[6n") {
                write(&id, "\x1b[1;1R").unwrap();
            }
            seen.push_str(&text);
            if seen.contains("tusk-42-ok") || closed {
                break;
            }
        }
        close(&id);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(seen.contains("tusk-42-ok"), "{seen}");
    }
}
