//! File log that cannot carry private data by accident.
//!
//! An event has a fixed name and values of a few numeric or fixed-text types. Runtime text
//! such as a path, an account name or an error message does not compile.
#![deny(unsafe_code)]

mod app_id;
mod file;
mod line;
mod value;

use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, PoisonError, TryLockError};
use std::time::{Duration, SystemTime};
use std::{env, fs, thread};

pub use app_id::set_app_id;
use file::LogFile;
use value::SourceFile;
pub use value::{Code, Count, EResult, LogValue, Ms, Os, Pid, Version};

/// Size of one file. With the rotated one this makes at most 1 MiB per process.
const FILE_LIMIT: u64 = 512 * 1024;

static LOG: Mutex<Option<LogFile>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proc {
    Host,
    Ui,
    Web,
    Setup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Opens the file and installs the panic hook. False if logging is off; the app must continue.
///
/// The hook is installed either way, because the default one prints the message and full path.
pub fn init(proc: Proc, instance: Option<&str>) -> bool {
    open(proc, log_dir(instance))
}

/// Like `init`, for the setup: it does not take its folders from the environment.
pub fn init_in(proc: Proc, dir: &Path) -> bool {
    open(proc, Some(dir.to_owned()))
}

/// Nothing is written after this, so that the folder can be deleted.
pub fn close() {
    *lock() = None;
}

fn open(proc: Proc, dir: Option<PathBuf>) -> bool {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| std::panic::set_hook(Box::new(log_panic)));

    let file = dir.and_then(|dir| open_in(&dir, proc));
    let opened = file.is_some();
    *lock() = file;
    opened
}

/// Folder for everything that hushwisp keeps: `%LOCALAPPDATA%\hushwisp`, or `<instance>` below it.
///
/// `None` if there is no local app data folder or `instance` is not a plain name. The folder may
/// not exist yet.
pub fn data_dir(instance: Option<&str>) -> Option<PathBuf> {
    let base = PathBuf::from(env::var_os("LOCALAPPDATA")?);
    if !base.is_absolute() {
        return None;
    }
    let mut dir = base.join("hushwisp");
    if let Some(name) = instance {
        // The name comes from a command line, so it must not be able to leave our folder.
        let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if name.is_empty() || !name.bytes().all(plain) {
            return None;
        }
        dir.push(name);
    }
    Some(dir)
}

/// `logs` in the folder of `data_dir`.
pub fn log_dir(instance: Option<&str>) -> Option<PathBuf> {
    Some(data_dir(instance)?.join("logs"))
}

fn open_in(dir: &Path, proc: Proc) -> Option<LogFile> {
    fs::create_dir_all(dir).ok()?;
    let name = match proc {
        Proc::Host => "host.log",
        Proc::Ui => "ui.log",
        Proc::Web => "web.log",
        Proc::Setup => "setup.log",
    };
    LogFile::open(dir.join(name), FILE_LIMIT)
}

/// Writes one line: `log!(Info, "core.ready", ms = Ms(312))`.
///
/// The event name is checked when compiling:
/// ```
/// use hushwisp_log::{log, Code, Count, EResult, Ms, Os, Pid};
/// log!(Info, "test.plain");
/// log!(Warn, "test.values", a = Count(1), b = Ms(2), c = Os(3), d = EResult(-4));
/// log!(Error, "test.more_1", pid = Pid(5), code = Code("six"), ok = true,);
/// ```
/// ```compile_fail,E0080
/// hushwisp_log::log!(Info, "Not a valid name");
/// ```
/// ```compile_fail,E0080
/// hushwisp_log::log!(Info, "");
/// ```
/// ```compile_fail
/// let name = "test.runtime";
/// hushwisp_log::log!(Info, name);
/// ```
#[macro_export]
macro_rules! log {
    ($level:ident, $event:literal $(, $key:ident = $value:expr)* $(,)?) => {{
        const _: () = ::core::assert!(
            $crate::__valid_event($event),
            "event names must be 1 to 40 characters of a-z, 0-9, _ and ."
        );
        $crate::__write(
            $crate::Level::$level,
            $event,
            &[$((::core::stringify!($key), &$value as &dyn $crate::LogValue)),*],
        )
    }};
}

#[doc(hidden)]
pub const fn __valid_event(name: &str) -> bool {
    let name = name.as_bytes();
    if name.is_empty() || name.len() > 40 {
        return false;
    }
    let mut i = 0;
    while i < name.len() {
        if !matches!(name[i], b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.') {
            return false;
        }
        i += 1;
    }
    true
}

#[doc(hidden)]
pub fn __write(level: Level, event: &'static str, fields: &[(&'static str, &dyn LogValue)]) {
    write_to(lock(), level, event, fields);
}

fn write_to(
    mut log: MutexGuard<'_, Option<LogFile>>,
    level: Level,
    event: &str,
    fields: &[(&str, &dyn LogValue)],
) {
    if let Some(file) = log.as_mut() {
        // Read the clock while holding the lock, so times never run backwards in the file.
        let line = line::format(SystemTime::now(), level, event, fields);
        file.write_line(line.as_bytes());
    }
}

fn lock() -> MutexGuard<'static, Option<LogFile>> {
    LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

fn log_panic(info: &PanicHookInfo<'_>) {
    // If this thread panicked while it held the lock, waiting for it would hang the process.
    for _ in 0..100 {
        let log = match LOG.try_lock() {
            Ok(log) => log,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
        };
        let (file, line) = info.location().map_or(("", 0), |l| (l.file(), l.line()));
        let fields: [(&str, &dyn LogValue); 2] =
            [("file", &SourceFile(file)), ("line", &Count(line))];
        write_to(log, Level::Error, "panic", &fields);
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::__valid_event as valid;

    #[test]
    fn event_names() {
        let longest = "a".repeat(40);
        for good in ["a", "core.ready", "ui_2.x", &longest] {
            assert!(valid(good), "{good}");
        }
        let too_long = "a".repeat(41);
        for bad in ["", "Core", "a b", "a-b", "a\n", "\u{e9}", &too_long] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
