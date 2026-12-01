//! The launcher's logs, all in one folder (Settings › Logs › Open logs folder):
//!
//!   launcher.log   what the launcher did this run: paths, sign-ins (never passwords), installs,
//!                  updates, client builds, Play, and every error. The last runs are kept as
//!                  launcher.1.log, launcher.2.log.
//!   install.log    the disc install's own output, newest install only
//!   build.log      the client build's own output, newest build only
//!   game.log       the game's own output, newest run only (game.1.log is the run before)
//!
//! Verbose logging adds detail to launcher.log and turns on the game's network logs.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

const KEEP: usize = 3;

struct Log {
    dir: PathBuf,
    file: Mutex<Option<File>>,
}

static LOG: OnceLock<Log> = OnceLock::new();
static VERBOSE: AtomicBool = AtomicBool::new(false);

/// Moves `name` to `name.1`, `name.1` to `name.2`, and so on, dropping the oldest.
pub fn rotate(dir: &Path, stem: &str, keep: usize) {
    let path = |n: usize| {
        if n == 0 {
            dir.join(format!("{stem}.log"))
        } else {
            dir.join(format!("{stem}.{n}.log"))
        }
    };
    let _ = std::fs::remove_file(path(keep - 1));
    for n in (0..keep - 1).rev() {
        let _ = std::fs::rename(path(n), path(n + 1));
    }
}

/// Starts this run's launcher.log in `dir`.
pub fn start(dir: &Path, verbose: bool) {
    let _ = std::fs::create_dir_all(dir);
    rotate(dir, "launcher", KEEP);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("launcher.log"))
        .ok();
    VERBOSE.store(verbose, Ordering::Relaxed);
    let _ = LOG.set(Log {
        dir: dir.to_path_buf(),
        file: Mutex::new(file),
    });
}

pub fn set_verbose(on: bool) {
    VERBOSE.store(on, Ordering::Relaxed);
}

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

pub fn dir() -> Option<PathBuf> {
    LOG.get().map(|l| l.dir.clone())
}

fn write(level: &str, msg: &str) {
    let line = format!("{} {level} {msg}\n", timestamp());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    if let Some(log) = LOG.get() {
        if let Some(f) = log.file.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

pub fn info(msg: impl AsRef<str>) {
    write("INFO ", msg.as_ref());
}

pub fn error(msg: impl AsRef<str>) {
    write("ERROR", msg.as_ref());
}

/// Written only with verbose logging on.
pub fn debug(msg: impl AsRef<str>) {
    if verbose() {
        write("DEBUG", msg.as_ref());
    }
}

/// Logs a command's error before handing it back to the window.
pub fn failed<T>(what: &str, r: Result<T, String>) -> Result<T, String> {
    if let Err(e) = &r {
        error(format!("{what}: {e}"));
    }
    r
}

static TOOL: Mutex<Option<File>> = Mutex::new(None);

/// Sends the output of the programs the launcher runs (client::run_cancellable) to a fresh
/// `<stem>.log` until `end_tool`.
pub fn begin_tool(stem: &str) {
    let file = dir().and_then(|d| File::create(d.join(format!("{stem}.log"))).ok());
    *TOOL.lock().unwrap() = file;
    info(format!("{stem}.log started"));
}

pub fn end_tool() {
    *TOOL.lock().unwrap() = None;
}

pub fn tool_line(line: &str) {
    if let Some(f) = TOOL.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

/// UTC time of day with milliseconds; the file's name and the run's first line give the date.
fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil(days as i64);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        now.subsec_millis()
    )
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_423), (2025, 12, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn rotation_keeps_the_newest() {
        let dir = std::env::temp_dir().join(format!("xiv-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for run in 0..5 {
            rotate(&dir, "launcher", 3);
            std::fs::write(dir.join("launcher.log"), run.to_string()).unwrap();
        }
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
        assert_eq!(read("launcher.log"), "4");
        assert_eq!(read("launcher.1.log"), "3");
        assert_eq!(read("launcher.2.log"), "2");
        assert!(!dir.join("launcher.3.log").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
