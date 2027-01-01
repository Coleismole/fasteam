//! What this copy of hushwisp is to Windows: installed or not, started with Windows or not.

use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use hushwisp_ipc::brand;
use hushwisp_log::{data_dir, log, Code, Count};
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevationType, TokenElevationTypeFull, TOKEN_QUERY,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::journal;
use crate::spawn::{own_folder, wide};

/// Windows ignores longer ones.
const MAX_LINE: usize = 259;

/// Where our setup keeps what it knows, below `HKEY_CURRENT_USER`. A mock has a place of its own,
/// the same as in the setup.
fn software(instance: Option<&str>) -> String {
    match instance.and_then(|name| name.strip_prefix("mock-")) {
        None => r"Software\Microsoft\Windows\CurrentVersion".to_owned(),
        Some(id) => format!(r"Software\hushwisp-mock\{id}\pc"),
    }
}

/// Folder for setups that we have loaded, and for the result that the setup leaves.
pub fn update_folder(instance: Option<&str>) -> Option<PathBuf> {
    let data = data_dir(instance)?;
    Some(match instance {
        None => data.join("update"),
        Some(_) => data.join("pc").join(brand::DATA_FOLDER).join("update"),
    })
}

/// Whether our setup has put this copy here, so that it can also replace it.
pub fn is_installed(instance: Option<&str>) -> bool {
    let key = format!(r"{}\Uninstall\{}", software(instance), brand::ENTRY);
    let (Some(place), Ok(own)) = (read_text(&key, "InstallLocation"), own_folder()) else {
        return false;
    };
    same(Path::new(&place), &own) && own.join(journal::SETUP).is_file()
}

/// Whether Windows starts this copy at the sign-in. Its own list of startup apps can still say no.
pub fn autostart(instance: Option<&str>) -> bool {
    let line = read_text(&run_key(instance), brand::ENTRY);
    let own = std::env::current_exe();
    match (line, own) {
        (Some(line), Ok(own)) => same(Path::new(program_of(&line.to_string_lossy())), &own),
        _ => false,
    }
}

pub fn set_autostart(instance: Option<&str>, on: bool) -> io::Result<()> {
    let key = wide(run_key(instance));
    let name = wide(brand::ENTRY);
    let status = if on {
        let line = wide(start_line(&std::env::current_exe()?, instance)?);
        let size = (line.len() * 2) as u32;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                line.as_ptr().cast(),
                size,
            )
        }
    } else if autostart(instance) {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    } else {
        // One that starts something else is not ours.
        return Ok(());
    };
    match status {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn run_key(instance: Option<&str>) -> String {
    format!(r"{}\Run", software(instance))
}

/// The same line as the setup writes.
fn start_line(exe: &Path, instance: Option<&str>) -> io::Result<OsString> {
    let mut line = OsString::from("\"");
    line.push(exe);
    line.push("\" --tray");
    if let Some(id) = instance.and_then(|name| name.strip_prefix("mock-")) {
        line.push(format!(" --mock=id={id}"));
    }
    if wide(&line).len() - 1 > MAX_LINE {
        return Err(io::ErrorKind::InvalidFilename.into());
    }
    Ok(line)
}

fn program_of(line: &str) -> &str {
    match line.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => line.split(' ').next().unwrap_or_default(),
    }
}

/// Short names, links and letter case give one place several spellings.
fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn read_text(key: &str, name: &str) -> Option<OsString> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let end = text.iter().position(|c| *c == 0)?;
    (status == 0).then(|| OsString::from_wide(&text[..end]))
}

/// The user has started us "as administrator". A setup without those rights could not close us.
pub fn has_admin_rights() -> bool {
    let mut token = null_mut();
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let (mut kind, mut size) = (0i32, 0);
        let read = GetTokenInformation(
            token.as_raw_handle(),
            TokenElevationType,
            (&raw mut kind).cast(),
            size_of::<i32>() as u32,
            &mut size,
        );
        read != 0 && kind == TokenElevationTypeFull
    }
}

/// Opens a page or a file in the program that the user has for it. A mock only says so in the log.
/// `target` is never something that came from the window.
pub fn open(target: impl AsRef<OsStr>, what: &'static str, mock: bool) {
    let result = match mock {
        true => 33,
        false => unsafe {
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                wide(target).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            ) as usize
        },
    };
    // Up to 32 is an error.
    let code = if result > 32 { 0 } else { result as u32 };
    log!(Info, "host.open", what = Code(what), code = Count(code));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mock_has_its_own_place() {
        assert_eq!(software(Some("mock-a1")), r"Software\hushwisp-mock\a1\pc");
        assert_eq!(
            run_key(None),
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        );
        let folder = update_folder(Some("mock-a1")).unwrap();
        assert!(folder.ends_with(r"hushwisp\mock-a1\pc\hushwisp\update"));
        assert!(update_folder(None).unwrap().ends_with(r"hushwisp\update"));
    }

    #[test]
    fn the_line_for_windows() {
        let line = |exe: &str, instance| start_line(Path::new(exe), instance);
        let exe = r"C:\a b\hushwisp.exe";
        assert_eq!(line(exe, None).unwrap(), r#""C:\a b\hushwisp.exe" --tray"#);
        let mock = line(exe, Some("mock-a1")).unwrap();
        assert_eq!(mock, r#""C:\a b\hushwisp.exe" --tray --mock=id=a1"#);
        assert_eq!(program_of(&mock.to_string_lossy()), exe);
        assert_eq!(program_of("x.exe --tray"), "x.exe");
        // Two quotes, a space and `--tray` are 9 characters.
        assert!(line(&"x".repeat(250), None).is_ok());
        assert!(line(&"x".repeat(251), None).is_err());
    }
}
