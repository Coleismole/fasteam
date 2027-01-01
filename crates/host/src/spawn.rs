//! Starting our two other programs and our own next process.
//!
//! `std::process::Command` is not used: it lets the child inherit every inheritable handle,
//! and Valve's code creates some of those in this process.

use std::io::{self, PipeReader, PipeWriter};
use std::marker::PhantomData;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use hushwisp_ipc::control;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, OpenEventW, UpdateProcThreadAttribute,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, SYNCHRONIZATION_SYNCHRONIZE,
};

pub struct Child {
    pub process: OwnedHandle,
    pub pid: u32,
}

/// Zero-terminated UTF-16.
pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn own_folder() -> io::Result<PathBuf> {
    let mut path = std::env::current_exe()?;
    path.pop();
    Ok(path)
}

/// Starts our own exe again. The child inherits no handle.
pub fn start_self(args: &[String]) -> io::Result<Child> {
    let exe = std::env::current_exe()?;
    let mut info: STARTUPINFOW = unsafe { zeroed() };
    info.cb = size_of::<STARTUPINFOW>() as u32;
    unsafe { create(&exe, args, false, 0, None, &own_folder()?, &info) }
}

/// Starts our setup by its absolute path. It inherits no handle, and it works in System32, because
/// it replaces the files in our folder.
pub fn start_setup(exe: &Path, args: &[String]) -> io::Result<Child> {
    let mut system = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    let system = match system.get(..len) {
        Some(path) if len > 0 => std::ffi::OsString::from_wide(path),
        _ => return Err(io::Error::last_os_error()),
    };
    let mut info: STARTUPINFOW = unsafe { zeroed() };
    info.cb = size_of::<STARTUPINFOW>() as u32;
    unsafe { create(exe, args, false, 0, None, Path::new(&system), &info) }
}

/// Starts a program that is not ours by its absolute path. It inherits no handle. `line` is the rest
/// of the command line as it is, so nothing from outside may get into it unchecked.
pub fn start_other(
    exe: &Path,
    line: &str,
    folder: &Path,
    environment: Option<&Environment>,
) -> io::Result<Child> {
    let mut whole = String::new();
    push_quoted(&mut whole, &exe.to_string_lossy());
    let whole = format!("{whole} {line}");
    let mut info: STARTUPINFOW = unsafe { zeroed() };
    info.cb = size_of::<STARTUPINFOW>() as u32;
    unsafe { create_with(exe, whole, false, 0, environment, folder, &info) }
}

/// Shows this folder in the Explorer of Windows.
pub fn show_folder(folder: &Path) -> io::Result<()> {
    let mut windows = [0u16; 260];
    let len = unsafe { GetWindowsDirectoryW(windows.as_mut_ptr(), windows.len() as u32) } as usize;
    let windows = match windows.get(..len) {
        Some(path) if len > 0 => PathBuf::from(std::ffi::OsString::from_wide(path)),
        _ => return Err(io::Error::last_os_error()),
    };
    // No name of a file can hold a quote.
    let line = format!(
        "\"{}\"",
        folder.to_str().ok_or(io::ErrorKind::InvalidInput)?
    );
    start_other(&windows.join("explorer.exe"), &line, &windows, None).map(drop)
}

/// Marks that a successor is on its way (see `control::successor_event`). Windows removes the mark
/// when the last process that holds it ends, so a crash cannot leave a false one behind.
pub struct SuccessorMark(OwnedHandle);

impl SuccessorMark {
    pub fn new(instance: Option<&str>) -> io::Result<Self> {
        let name = wide(control::successor_event(instance));
        let handle = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    pub fn exists(instance: Option<&str>) -> bool {
        let name = wide(control::successor_event(instance));
        let handle = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            return false;
        }
        drop(unsafe { OwnedHandle::from_raw_handle(handle) });
        true
    }

    /// Lets the successor hold the mark for the rest of its life. It needs no code for that.
    pub fn give_to(&self, child: &Child) -> io::Result<()> {
        let mut theirs = null_mut();
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.0.as_raw_handle(),
                child.process.as_raw_handle(),
                &mut theirs,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// A copy of our environment, for a program that must not get what the core adds to it later.
#[derive(Clone)]
pub struct Environment(Vec<u16>);

impl Environment {
    /// Now, without the variables whose names begin with `prefix`, in capitals.
    pub fn without(prefix: &str) -> Self {
        let mut block = Vec::new();
        for (name, value) in std::env::vars_os() {
            if name.to_string_lossy().to_uppercase().starts_with(prefix) {
                continue;
            }
            block.extend(name.encode_wide());
            block.push(u16::from(b'='));
            block.extend(value.encode_wide());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        Self(block)
    }
}

/// What only the web program needs.
pub struct Confined<'a> {
    pub environment: &'a Environment,
    /// The process is born in it.
    pub job: BorrowedHandle<'a>,
}

/// Starts one of our programs from our folder. It inherits exactly these two pipe ends, which are
/// closed here.
pub fn start_linked(
    name: &str,
    args: &[String],
    stdin: PipeReader,
    stdout: PipeWriter,
    confined: Option<Confined>,
) -> io::Result<Child> {
    let exe = own_folder()?.join(name);
    let handles: [HANDLE; 2] = [stdin.as_raw_handle(), stdout.as_raw_handle()];
    // As late as possible: Valve's code may start a process at the same moment.
    for handle in handles {
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let jobs = confined.as_ref().map(|c| [c.job.as_raw_handle()]);
    let list = Attributes::new(&handles, jobs.as_ref())?;
    let mut info: STARTUPINFOEXW = unsafe { zeroed() };
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.StartupInfo.hStdInput = handles[0];
    info.StartupInfo.hStdOutput = handles[1];
    info.lpAttributeList = list.as_ptr();
    unsafe {
        create(
            &exe,
            args,
            true,
            EXTENDED_STARTUPINFO_PRESENT,
            confined.map(|c| c.environment),
            &own_folder()?,
            (&raw const info).cast(),
        )
    }
}

/// Attribute list that limits inheritance to the handles it borrows, and names a job.
struct Attributes<'a> {
    // usize, because the list must be aligned like a pointer.
    buffer: Vec<usize>,
    _handles: PhantomData<&'a HANDLE>,
}

impl<'a> Attributes<'a> {
    fn new(handles: &'a [HANDLE; 2], jobs: Option<&'a [HANDLE; 1]>) -> io::Result<Self> {
        let count = 1 + u32::from(jobs.is_some());
        let mut size = 0;
        // This first call only reports the size, by failing.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let this = Self {
            buffer,
            _handles: PhantomData,
        };
        this.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles)?;
        if let Some(jobs) = jobs {
            this.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs)?;
        }
        Ok(this)
    }

    /// The list keeps a pointer to them.
    fn add(&self, attribute: u32, handles: &'a [HANDLE]) -> io::Result<()> {
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_ptr().cast_mut().cast()
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

/// `info` must be valid, and be a `STARTUPINFOEXW` if `flags` says so.
unsafe fn create(
    exe: &Path,
    args: &[String],
    inherit: bool,
    flags: u32,
    environment: Option<&Environment>,
    folder: &Path,
    info: *const STARTUPINFOW,
) -> io::Result<Child> {
    let mut line = String::from("hushwisp");
    for arg in args {
        line.push(' ');
        push_quoted(&mut line, arg);
    }
    create_with(exe, line, inherit, flags, environment, folder, info)
}

/// As `create`, with the whole command line.
unsafe fn create_with(
    exe: &Path,
    line: String,
    inherit: bool,
    flags: u32,
    environment: Option<&Environment>,
    folder: &Path,
    info: *const STARTUPINFOW,
) -> io::Result<Child> {
    let mut line = wide(line);
    let mut out: PROCESS_INFORMATION = zeroed();
    let ok = CreateProcessW(
        wide(exe).as_ptr(),
        line.as_mut_ptr(),
        null(),
        null(),
        inherit.into(),
        flags | environment.map_or(0, |_| CREATE_UNICODE_ENVIRONMENT),
        environment.map_or(null(), |e| e.0.as_ptr().cast()),
        wide(folder).as_ptr(),
        info,
        &mut out,
    );
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(OwnedHandle::from_raw_handle(out.hThread));
    Ok(Child {
        process: OwnedHandle::from_raw_handle(out.hProcess),
        pid: out.dwProcessId,
    })
}

/// Quotes one argument the way the C runtime and Rust split a command line.
fn push_quoted(line: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '"' {
            // Backslashes before a quote count double, plus one for the quote itself.
            line.extend(std::iter::repeat_n('\\', backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        line.push(c);
    }
    line.extend(std::iter::repeat_n('\\', backslashes));
    line.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_the_environment_leaves_some_out() {
        std::env::set_var("hushwisp_Test_One", "a=b");
        std::env::set_var("HUSHWISP_KEEP", "1");
        let has = |environment: &Environment, line: &str| {
            let line: Vec<u16> = line.encode_utf16().collect();
            let mut lines = environment.0.split(|unit| *unit == 0);
            lines.any(|found| found == line)
        };
        let all = Environment::without("NOTHING_LIKE_THIS");
        assert!(has(&all, "hushwisp_Test_One=a=b") && has(&all, "HUSHWISP_KEEP=1"));
        let some = Environment::without("HUSHWISP_TEST_");
        assert!(!has(&some, "hushwisp_Test_One=a=b") && has(&some, "HUSHWISP_KEEP=1"));
        assert!(some.0.ends_with(&[0, 0]));
    }

    #[test]
    fn quoting() {
        let cases = [
            ("--tray", "--tray"),
            (r"a\b", r"a\b"),
            ("", r#""""#),
            ("a b", r#""a b""#),
            (r"a b\", r#""a b\\""#),
            (r#"a"b"#, r#""a\"b""#),
            (r#"a\"b"#, r#""a\\\"b""#),
        ];
        for (arg, expected) in cases {
            let mut line = String::new();
            push_quoted(&mut line, arg);
            assert_eq!(line, expected);
        }
    }
}
