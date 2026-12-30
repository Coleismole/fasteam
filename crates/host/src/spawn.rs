//! Starting `fasteam-ui.exe` and our own next process.
//!
//! `std::process::Command` is not used: it lets the child inherit every inheritable handle,
//! and Valve's code creates some of those in this process.

use std::io::{self, PipeReader, PipeWriter};
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use fasteam_ipc::control;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    InitializeProcThreadAttributeList, OpenEventW, UpdateProcThreadAttribute,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    SYNCHRONIZATION_SYNCHRONIZE,
};

pub struct Child {
    pub process: OwnedHandle,
    pub pid: u32,
}

/// Zero-terminated UTF-16.
pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

fn own_folder() -> io::Result<PathBuf> {
    let mut path = std::env::current_exe()?;
    path.pop();
    Ok(path)
}

/// Starts our own exe again. The child inherits no handle.
pub fn start_self(args: &[String]) -> io::Result<Child> {
    let exe = std::env::current_exe()?;
    let mut info: STARTUPINFOW = unsafe { zeroed() };
    info.cb = size_of::<STARTUPINFOW>() as u32;
    unsafe { create(&exe, args, false, 0, &info) }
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

/// Starts the window process. It inherits exactly these two pipe ends, which are closed here.
pub fn start_ui(args: &[String], stdin: PipeReader, stdout: PipeWriter) -> io::Result<Child> {
    let exe = own_folder()?.join("fasteam-ui.exe");
    let handles: [HANDLE; 2] = [stdin.as_raw_handle(), stdout.as_raw_handle()];
    // As late as possible: Valve's code may start a process at the same moment.
    for handle in handles {
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let list = HandleList::new(&handles)?;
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
            (&raw const info).cast(),
        )
    }
}

/// Attribute list that limits inheritance to the handles it borrows.
struct HandleList<'a> {
    // usize, because the list must be aligned like a pointer.
    buffer: Vec<usize>,
    _handles: &'a [HANDLE; 2],
}

impl<'a> HandleList<'a> {
    fn new(handles: &'a [HANDLE; 2]) -> io::Result<Self> {
        let mut size = 0;
        // This first call only reports the size, by failing.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let this = Self {
            buffer,
            _handles: handles,
        };
        let ok = unsafe {
            UpdateProcThreadAttribute(
                this.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(this)
    }

    fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_ptr().cast_mut().cast()
    }
}

impl Drop for HandleList<'_> {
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
    info: *const STARTUPINFOW,
) -> io::Result<Child> {
    let mut line = String::from("fasteam");
    for arg in args {
        line.push(' ');
        push_quoted(&mut line, arg);
    }
    let folder = own_folder()?;
    let mut line = wide(line);
    let mut out: PROCESS_INFORMATION = zeroed();
    let ok = CreateProcessW(
        wide(exe).as_ptr(),
        line.as_mut_ptr(),
        null(),
        null(),
        inherit.into(),
        flags,
        null(),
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
