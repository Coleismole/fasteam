//! Registry, shortcut, version of a file, and names of windows.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use hushwisp_ipc::brand;
use windows::core::{Interface, Result, HSTRING, PCWSTR};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER,
    REG_DWORD, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetVersionExW, OSVERSIONINFOW,
};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

use crate::journal::Version;
use crate::place::{same_folder, Place};
use crate::wide::{from_wide, wide};

pub fn set_app_id() {
    // Without it our windows only get a taskbar button of their own.
    unsafe { SetCurrentProcessExplicitAppUserModelID(wide(brand::APP_ID).as_ptr()) };
}

pub fn system_folder() -> Option<PathBuf> {
    let mut path = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) };
    (len > 0 && (len as usize) < path.len()).then(|| from_wide(&path).into())
}

/// 10 or later. It is 64-bit, as this program is. Windows only says so because `app.manifest` names it.
pub fn windows_is_new_enough() -> bool {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { GetVersionExW(&mut info) != 0 && info.dwMajorVersion >= 10 }
}

/// The first three numbers of the file version. `None` if the file is missing or has none.
pub fn version_of(path: &Path) -> Option<Version> {
    let path = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        // u32, because the content is aligned like that.
        let mut data = vec![0u32; (size as usize).div_ceil(4)];
        let got =
            size > 0 && GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0;
        let (mut info, mut len) = (null_mut(), 0);
        let found = got
            && VerQueryValueW(
                data.as_ptr().cast(),
                wide(r"\").as_ptr(),
                &mut info,
                &mut len,
            ) != 0
            && len as usize >= size_of::<VS_FIXEDFILEINFO>();
        if !found {
            return None;
        }
        let info = info.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
        Some(Version(
            (high >> 16) as u16,
            high as u16,
            (low >> 16) as u16,
        ))
    }
}

// ---- registry, all below HKEY_CURRENT_USER ----

fn check(code: u32) -> io::Result<()> {
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn gone(code: u32) -> io::Result<()> {
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

fn read_text(key: &str, name: &str) -> Option<OsString> {
    let (key, name) = (wide(key), wide(name));
    let mut data = vec![0u16; 2048];
    let mut size = (data.len() * 2) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (code == 0).then(|| from_wide(&data))
}

fn write_text(key: &str, name: &str, text: &OsStr) -> io::Result<()> {
    let text = wide(text);
    let (key, name) = (wide(key), wide(name));
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            (text.len() * 2) as u32,
        )
    })
}

fn write_number(key: &str, name: &str, number: u32) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_DWORD,
            (&raw const number).cast(),
            4,
        )
    })
}

/// A command line that starts one of our programs.
fn command(program: &Path, args: &str) -> OsString {
    let mut line = OsString::from("\"");
    line.push(program);
    line.push("\" ");
    line.push(args);
    line
}

/// The entry in "Installed apps".
pub fn write_entry(place: &Place, version: Version, bytes: u64) -> io::Result<()> {
    let key = &place.entry_key;
    let mock = place.mock_arg().map(|id| format!(" --mock={id}"));
    let uninstall = format!("--uninstall{}", mock.unwrap_or_default());
    let quiet = format!("{uninstall} --quiet");
    let texts: [(&str, OsString); 8] = [
        ("DisplayName", brand::PRODUCT.into()),
        ("DisplayVersion", version.to_string().into()),
        ("Publisher", brand::PUBLISHER.into()),
        ("DisplayIcon", place.host().into_os_string()),
        ("InstallLocation", place.programs.clone().into_os_string()),
        ("URLInfoAbout", brand::PROJECT.into()),
        ("UninstallString", command(&place.setup(), &uninstall)),
        ("QuietUninstallString", command(&place.setup(), &quiet)),
    ];
    for (name, text) in texts {
        write_text(key, name, &text)?;
    }
    write_number(key, "EstimatedSize", (bytes / 1024) as u32)?;
    write_number(key, "NoModify", 1)?;
    write_number(key, "NoRepair", 1)
}

pub fn remove_entry(place: &Place) -> io::Result<()> {
    gone(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&place.entry_key).as_ptr()) })
}

/// Whether Windows starts the hushwisp in our folder at sign-in. `None`: nothing with our name is
/// there. `Some(false)`: something else is.
pub fn autostart(place: &Place) -> Option<bool> {
    let line = read_text(&place.run_key, brand::ENTRY)?;
    Some(is_ours(place, &program_of(&line)))
}

pub fn write_autostart(place: &Place) -> io::Result<()> {
    let mock = place.mock_arg().map(|id| format!(" --mock=id={id}"));
    let line = command(
        &place.host(),
        &format!("--tray{}", mock.unwrap_or_default()),
    );
    // Windows ignores longer ones.
    if line.encode_wide().count() >= 260 {
        return Err(io::ErrorKind::InvalidFilename.into());
    }
    write_text(&place.run_key, brand::ENTRY, &line)
}

/// Leaves a value that starts something else.
pub fn remove_autostart(place: &Place) -> io::Result<()> {
    if autostart(place) != Some(true) {
        return Ok(());
    }
    gone(unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            wide(&place.run_key).as_ptr(),
            wide(brand::ENTRY).as_ptr(),
        )
    })
}

fn program_of(line: &OsStr) -> PathBuf {
    let line: Vec<u16> = line.encode_wide().collect();
    let quote = u16::from(b'"');
    let program = match line.strip_prefix(&[quote]) {
        Some(rest) => rest.split(|c| *c == quote).next(),
        None => line.split(|c| *c == u16::from(b' ')).next(),
    };
    OsString::from_wide(program.unwrap_or_default()).into()
}

fn is_ours(place: &Place, program: &Path) -> bool {
    program
        .parent()
        .is_some_and(|folder| same_folder(folder, &place.programs))
}

// ---- shortcut ----

struct Com(bool);

impl Com {
    fn start() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Makes the Start menu entry. One with our name that belongs to something else stays.
pub fn write_link(place: &Place) -> Result<()> {
    let path = place.link();
    if path.exists() && !link_is_ours(place) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let _com = Com::start();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(place.host().as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(place.programs.as_os_str()))?;
        if let Some(id) = place.mock_arg() {
            link.SetArguments(&HSTRING::from(format!("--mock=id={id}")))?;
        }
        let store: IPropertyStore = link.cast()?;
        store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(brand::APP_ID))?;
        store.Commit()?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(path.as_os_str()), true)
    }
}

/// Program and app id of the Start menu entry.
fn read_link(path: &Path) -> Result<(PathBuf, String)> {
    let _com = Com::start();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        let path = wide(path);
        file.Load(PCWSTR(path.as_ptr()), STGM_READ)?;
        let mut target = [0u16; 1024];
        link.GetPath(
            &mut target,
            null::<()>().cast_mut().cast(),
            SLGP_RAWPATH.0 as u32,
        )?;
        let store: IPropertyStore = link.cast()?;
        let id = store.GetValue(&PKEY_AppUserModel_ID)?;
        Ok((from_wide(&target).into(), id.to_string()))
    }
}

fn link_is_ours(place: &Place) -> bool {
    read_link(&place.link()).is_ok_and(|(program, _)| is_ours(place, &program))
}

pub fn remove_link(place: &Place) -> io::Result<()> {
    let path = place.link();
    if path.exists() && link_is_ours(place) {
        crate::files::remove(&path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_in_command_lines() {
        for (line, program) in [
            (r#""C:\a b\hushwisp.exe" --tray"#, r"C:\a b\hushwisp.exe"),
            (r"C:\a\hushwisp.exe --tray", r"C:\a\hushwisp.exe"),
            (r#""C:\a"#, r"C:\a"),
            ("", ""),
        ] {
            assert_eq!(program_of(line.as_ref()), Path::new(program));
        }
        let line = command(Path::new(r"C:\ü b\x.exe"), "--tray");
        assert_eq!(line, r#""C:\ü b\x.exe" --tray"#);
    }

    #[test]
    fn versions_of_files() {
        let system = std::env::var_os("SystemRoot").unwrap();
        let known = Path::new(&system).join(r"System32\kernel32.dll");
        assert!(version_of(&known).is_some_and(|v| v.0 >= 6));
        assert_eq!(version_of(Path::new(file!())), None);
        assert_eq!(version_of(Path::new(r"C:\no\such.exe")), None);
    }

    #[test]
    fn the_start_menu_entry_has_our_app_id() {
        let id = format!("link-{}", std::process::id());
        let mut place = Place::new(Some(&id)).unwrap();
        let folder = std::env::temp_dir().join(format!("hushwisp-setup-{id}"));
        place.move_start_menu(&folder);
        std::fs::create_dir(&folder).unwrap();
        write_link(&place).unwrap();
        let (program, app) = read_link(&place.link()).unwrap();
        assert_eq!(program, place.host());
        assert_eq!(app, brand::APP_ID);
        assert!(link_is_ours(&place));

        // One of another copy is not touched.
        place.programs = folder.join("other");
        assert!(!link_is_ours(&place));
        write_link(&place).unwrap();
        remove_link(&place).unwrap();
        assert_eq!(read_link(&place.link()).unwrap().0, program);
        crate::files::remove_tree(&folder, crate::files::time_limit()).unwrap();
    }
}
