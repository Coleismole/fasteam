//! Checks that a file is signed by Valve.
//!
//! The Steam folder can be written by every user of the PC, and this process hands a sign-in token
//! to the code in it. There is deliberately no switch to turn this off.
//!
//! Limits: a planted extra DLL has already run its start code before `Modules::check` sees it, and
//! nothing here stops malware of the same Windows user.

use crate::{last_error, wide, CoreError, Refusal};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::{
    szOID_COMMON_NAME, szOID_ORGANIZATION_NAME, CertGetNameStringW, CERT_CONTEXT,
    CERT_NAME_ATTR_TYPE,
};
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFinalPathNameByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, VOLUME_NAME_NT,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcessModulesEx, K32GetMappedFileNameW, LIST_MODULES_ALL,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Organisation and common name in Valve's certificate.
const SIGNER: &str = "Valve Corp.";
/// steamclient64.dll and what it cannot be loaded without.
const LOADED_FIRST: [&str; 3] = ["steamclient64.dll", "tier0_s64.dll", "vstdlib_s64.dll"];
const REFUSED: CoreError = CoreError::Refused(Refusal::Signature);

/// Organisation and common name of whoever signed this file, if Windows trusts the signature.
/// `path` must be the one that `file` was opened with; Windows reads through the handle.
fn signer(path: &Path, file: &File) -> Option<(String, String)> {
    let path = wide(path.to_str()?);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        pgKnownSubject: null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        // No request to anybody: this must work offline, and quickly.
        dwProvFlags: WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut run = |data: &mut WINTRUST_DATA| {
        // SAFETY: `data`, and `info` and `path` that it points to, outlive both calls. The invalid
        // window handle means that there is nobody to ask.
        unsafe { WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, (&raw mut *data).cast()) }
    };
    let trusted = run(&mut data) == 0;
    // SAFETY: the state is valid until the close below. Every step may return null, and none is
    // followed then.
    let names = unsafe {
        let state = WTHelperProvDataFromStateData(data.hWVTStateData);
        if !trusted || state.is_null() {
            None
        } else {
            let first = WTHelperGetProvSignerFromChain(state, 0, 0, 0);
            let leaf = if first.is_null() {
                null_mut()
            } else {
                WTHelperGetProvCertFromChain(first, 0)
            };
            leaf.as_ref().filter(|c| !c.pCert.is_null()).map(|c| {
                (
                    attribute(c.pCert, szOID_ORGANIZATION_NAME),
                    attribute(c.pCert, szOID_COMMON_NAME),
                )
            })
        }
    };
    // Also after a failure, or the state leaks.
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    run(&mut data);
    names
}

/// One part of the subject name. Empty if it is missing.
///
/// # Safety
/// `cert` must be a valid certificate, `oid` a zero-terminated string.
unsafe fn attribute(cert: *const CERT_CONTEXT, oid: *const u8) -> String {
    let mut text = [0u16; 256];
    let len = CertGetNameStringW(
        cert,
        CERT_NAME_ATTR_TYPE,
        0,
        oid.cast(),
        text.as_mut_ptr(),
        text.len() as u32,
    );
    // The length includes the final zero.
    let len = (len as usize).clamp(1, text.len()) - 1;
    String::from_utf16_lossy(&text[..len])
}

/// What Valve ships and loads into this process, for `suspect`.
#[cfg(feature = "attended")]
const KNOWN_FILES: [&str; 13] = [
    "steamclient64.dll",
    "tier0_s64.dll",
    "vstdlib_s64.dll",
    "crashhandler64.dll",
    "SDL3.dll",
    "libusb-1.0.dll",
    "video64.dll",
    "libavfilter-11.dll",
    "libavcodec-62.dll",
    "libavformat-62.dll",
    "libswresample-6.dll",
    "libavutil-60.dll",
    "libswscale-9.dll",
];

#[cfg(feature = "attended")]
thread_local!(static SUSPECT: std::cell::Cell<&'static str> = const { std::cell::Cell::new("none") });

/// The file that failed the last check on this thread: a name that everybody has, `other`, or
/// `none`. Only for the live tests.
#[cfg(feature = "attended")]
pub fn suspect() -> &'static str {
    SUSPECT.get()
}

#[cfg(feature = "attended")]
fn note_suspect(path: &Path) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let known = KNOWN_FILES
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(name));
    SUSPECT.set(known.unwrap_or("other"));
}

/// Opens a file so that nobody can write, rename or delete it while the result lives, and checks
/// it.
fn hold_valve_file(path: &Path) -> Result<File, CoreError> {
    let held = open_valve_file(path);
    #[cfg(feature = "attended")]
    if held.is_err() {
        note_suspect(path);
    }
    held
}

fn open_valve_file(path: &Path) -> Result<File, CoreError> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|_| REFUSED)?;
    match signer(path, &file) {
        Some((organisation, name)) if organisation == SIGNER && name == SIGNER => Ok(file),
        _ => Err(REFUSED),
    }
}

/// `\Device\...` name of an open file or folder, in lower case.
fn device_name(file: &File) -> Option<String> {
    let mut text = vec![0u16; 1024];
    loop {
        // SAFETY: open handle; the length is that of the buffer.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                text.as_mut_ptr(),
                text.len() as u32,
                VOLUME_NAME_NT,
            )
        } as usize;
        match len {
            0 => return None,
            // If the buffer is too short, this is the size needed.
            n if n >= text.len() => text.resize(n + 1, 0),
            n => return Some(String::from_utf16_lossy(&text[..n]).to_lowercase()),
        }
    }
}

/// Opens a file or folder for its name only, which disturbs nobody.
fn open_for_name(path: &Path) -> Option<File> {
    OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()
}

/// Lower-case prefix of everything below this folder.
fn below(folder: &str) -> String {
    format!("{}\\", folder.trim_end_matches('\\')).to_lowercase()
}

/// `folder` is `dir` as Windows knows it, from `below`. `name` in small letters.
fn hold_in(folder: &str, dir: &Path, name: &str) -> Result<(File, String), CoreError> {
    let file = hold_valve_file(&dir.join(name))?;
    // A symbolic link could be pointed elsewhere while we hold only its old target.
    let real = device_name(&file).ok_or(REFUSED)?;
    if real != format!("{folder}{name}") {
        return Err(REFUSED);
    }
    Ok((file, real))
}

/// A checked file of Valve in this folder. Nobody can replace it while the result is alive.
pub(crate) fn hold_one(dir: &Path, name: &str) -> Result<File, CoreError> {
    let folder = open_for_name(dir).and_then(|d| device_name(&d));
    hold_in(&below(&folder.ok_or(REFUSED)?), dir, name).map(|(file, _)| file)
}

/// The checked files that the loader is about to map. Keep it until they are loaded.
pub(crate) struct Held {
    files: Vec<File>,
    names: Vec<String>,
    pub took: Duration,
}

impl Held {
    pub fn new(dir: &Path) -> Result<Self, CoreError> {
        let start = Instant::now();
        let folder = open_for_name(dir).and_then(|d| device_name(&d));
        let folder = below(&folder.ok_or(REFUSED)?);
        let mut files = Vec::new();
        let mut names = Vec::new();
        for name in LOADED_FIRST {
            let (file, real) = hold_in(&folder, dir, name)?;
            files.push(file);
            names.push(real);
        }
        Ok(Self {
            files,
            names,
            took: start.elapsed(),
        })
    }
}

/// Which modules of this process may see a sign-in.
pub(crate) struct Modules {
    dir: PathBuf,
    /// Addresses of modules whose file was checked and held while it was loaded.
    known: Vec<usize>,
    passed: bool,
}

impl Modules {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            known: Vec::new(),
            passed: false,
        }
    }

    /// Steam's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Call right after loading. Releases the files.
    pub fn loaded(&mut self, held: Held) {
        // If this fails, `check` simply looks at these files again.
        for module in list().unwrap_or_default() {
            let name = mapped_name(module).and_then(|name| normal_name(&name));
            if name.is_some_and(|name| held.names.contains(&name)) {
                self.known.push(module);
            }
        }
        drop(held.files);
    }

    /// Every loaded module from the Steam folder must be signed by Valve. Runs once.
    pub fn check(&mut self) -> Result<(), CoreError> {
        if !self.passed {
            self.look()?;
            self.passed = true;
        }
        Ok(())
    }

    /// The check itself.
    pub fn look(&self) -> Result<(), CoreError> {
        let folder = open_for_name(&self.dir).and_then(|d| device_name(&d));
        let folder = below(&folder.ok_or(REFUSED)?);
        let as_loaded = below(&self.dir.to_string_lossy());
        for module in list()? {
            if self.known.contains(&module) {
                continue;
            }
            let Some(_pin) = Pin::new(module) else {
                continue; // unloaded since we made the list
            };
            // The name of the mapped file itself: the loader's own name can be out of date. A
            // file that was moved out of the folder is still caught by the latter.
            let mapped = mapped_name(module).ok_or(REFUSED)?;
            let real = normal_name(&mapped).unwrap_or_else(|| mapped.to_lowercase());
            let from_steam = real.starts_with(&folder)
                || loader_name(module).to_lowercase().starts_with(&as_loaded);
            if !from_steam {
                continue;
            }
            let _file = hold_valve_file(&openable(&mapped))?;
            // Still the same name while we hold the file, so nobody swapped the two.
            if mapped_name(module).as_ref() != Some(&mapped) {
                return Err(REFUSED);
            }
        }
        Ok(())
    }
}

/// A path that opens exactly this `\Device\...` name.
fn openable(device: &str) -> PathBuf {
    PathBuf::from(format!("\\\\?\\GLOBALROOT{device}"))
}

/// A mapped name can hold short 8.3 parts.
fn normal_name(mapped: &str) -> Option<String> {
    device_name(&open_for_name(&openable(mapped))?)
}

/// Base addresses of all modules of this process.
fn list() -> Result<Vec<usize>, CoreError> {
    let mut modules: Vec<HMODULE> = vec![null_mut(); 256];
    loop {
        let size = size_of_val(modules.as_slice()) as u32;
        let mut needed = 0;
        // SAFETY: `size` is the size of the buffer in bytes.
        let ok = unsafe {
            K32EnumProcessModulesEx(
                GetCurrentProcess(),
                modules.as_mut_ptr(),
                size,
                &mut needed,
                LIST_MODULES_ALL,
            )
        };
        if ok == 0 {
            return Err(last_error("module_list"));
        }
        let count = needed as usize / size_of::<HMODULE>();
        if count <= modules.len() {
            modules.truncate(count);
            return Ok(modules.into_iter().map(|m| m as usize).collect());
        }
        // Some room for modules that load meanwhile.
        modules.resize(count + 64, null_mut());
    }
}

/// Keeps a module loaded.
struct Pin(HMODULE);

impl Pin {
    fn new(module: usize) -> Option<Self> {
        let mut pinned = null_mut();
        // SAFETY: with this flag the second argument is any address, and it is not read.
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                module as *const u16,
                &mut pinned,
            )
        };
        (ok != 0).then_some(Self(pinned))
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        // SAFETY: undoes the count of `new`.
        unsafe { FreeLibrary(self.0) };
    }
}

/// `\Device\...` name of the file that is mapped at this address.
fn mapped_name(module: usize) -> Option<String> {
    // The longest path that Windows knows.
    let mut text = vec![0u16; 32 * 1024];
    // SAFETY: the address is only looked up; the length is that of the buffer.
    let len = unsafe {
        K32GetMappedFileNameW(
            GetCurrentProcess(),
            module as *const _,
            text.as_mut_ptr(),
            text.len() as u32,
        )
    } as usize;
    // Lossless, because the name is used to open the file.
    (len > 0).then(|| String::from_utf16(&text[..len]).ok())?
}

/// Path that the loader was asked for. Empty if it is not known.
fn loader_name(module: usize) -> String {
    let mut text = vec![0u16; 32 * 1024];
    // SAFETY: a loaded module; the length is that of the buffer.
    let len =
        unsafe { GetModuleFileNameW(module as HMODULE, text.as_mut_ptr(), text.len() as u32) };
    String::from_utf16_lossy(&text[..len as usize])
}

#[cfg(test)]
mod tests {
    //! No file of Valve's is needed: `kernel32.dll` stands for a good signature of somebody else.

    use super::*;
    use crate::testing::TempDir;
    use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    fn system(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join(name)
    }

    fn signer_of(path: &Path) -> Option<(String, String)> {
        signer(path, &File::open(path).unwrap())
    }

    fn load(path: &Path) -> HMODULE {
        // SAFETY: a copy of a system DLL.
        let module = unsafe {
            LoadLibraryExW(
                wide(path.to_str().unwrap()).as_ptr(),
                null_mut(),
                if path.is_absolute() {
                    0
                } else {
                    LOAD_LIBRARY_SEARCH_SYSTEM32
                },
            )
        };
        assert!(!module.is_null());
        module
    }

    #[test]
    fn a_good_signature_of_somebody_else_is_refused() {
        let path = system("kernel32.dll");
        let (organisation, name) = signer_of(&path).expect("kernel32.dll is signed");
        assert_eq!(organisation, "Microsoft Corporation");
        assert!(name.starts_with("Microsoft Windows"));
        assert_eq!(hold_valve_file(&path).err(), Some(REFUSED));
    }

    #[test]
    fn changed_unsigned_and_missing_files_are_refused() {
        let dir = TempDir::new();
        let copy = dir.join("copy.dll");
        std::fs::copy(system("kernel32.dll"), &copy).unwrap();
        assert!(signer_of(&copy).is_some());

        let mut bytes = std::fs::read(&copy).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&copy, bytes).unwrap();
        assert_eq!(signer_of(&copy), None);

        assert_eq!(signer_of(&std::env::current_exe().unwrap()), None);
        assert_eq!(hold_valve_file(&dir.join("none.dll")).err(), Some(REFUSED));
        std::fs::write(&copy, "no program at all").unwrap();
        assert_eq!(signer_of(&copy), None);
    }

    #[test]
    fn a_held_file_can_be_loaded_but_not_replaced() {
        let dir = TempDir::new();
        let path = dir.join("held.dll");
        std::fs::copy(system("version.dll"), &path).unwrap();
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let other = dir.join("other.dll");
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::rename(&path, &other).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        std::fs::write(&other, "x").unwrap();
        assert!(std::fs::rename(&other, &path).is_err());
        // Nor can the folder be moved away from under it.
        assert!(std::fs::rename(&*dir, dir.with_extension("moved")).is_err());

        let module = load(&path);
        // SAFETY: loaded just above.
        unsafe { FreeLibrary(module) };
        drop(file);
        std::fs::rename(&other, &path).unwrap();
    }

    #[test]
    fn the_first_files_must_all_be_there_and_valves() {
        let dir = TempDir::new();
        assert_eq!(Held::new(&dir).err(), Some(REFUSED));
        for name in LOADED_FIRST {
            std::fs::copy(system("kernel32.dll"), dir.join(name)).unwrap();
        }
        assert_eq!(Held::new(&dir).err(), Some(REFUSED));
        #[cfg(feature = "attended")]
        assert_eq!(suspect(), "steamclient64.dll");
    }

    #[test]
    fn a_loaded_module_below_the_folder_must_be_valves() {
        let dir = TempDir::new();
        // Hundreds of modules from elsewhere do not matter.
        assert_eq!(Modules::new(&dir).check(), Ok(()));

        std::fs::create_dir(dir.join("bin")).unwrap();
        let path = dir.join("bin").join("planted.dll");
        std::fs::copy(system("version.dll"), &path).unwrap();
        let module = load(&path);
        // Written in another way, the folder is still the same.
        let upper = PathBuf::from(dir.to_str().unwrap().to_uppercase());
        for folder in [&*dir, &upper, &dir.join("bin")] {
            let mut modules = Modules::new(folder);
            assert_eq!(modules.check(), Err(REFUSED));
            #[cfg(feature = "attended")]
            assert_eq!(suspect(), "other", "says nothing about unknown files");
            assert_eq!(
                modules.check(),
                Err(REFUSED),
                "a failure is not remembered as good"
            );
        }
        assert_eq!(
            Modules::new(&dir.join("bi")).check(),
            Err(REFUSED),
            "no such folder"
        );

        // Renamed, with another file under the old name: the mapped file counts.
        let moved = dir.join("bin").join("moved.dll");
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, "x").unwrap();
        let mapped = mapped_name(module as usize).unwrap();
        assert!(mapped.to_lowercase().ends_with("\\moved.dll"), "stale name");
        assert_eq!(Modules::new(&dir).check(), Err(REFUSED));
        // Moved out of the folder.
        let outside = TempDir::new();
        std::fs::rename(&moved, outside.join("moved.dll")).unwrap();
        assert_eq!(Modules::new(&dir).check(), Err(REFUSED));

        // SAFETY: loaded above.
        unsafe { FreeLibrary(module) };
        assert_eq!(Modules::new(&dir).check(), Ok(()));
    }

    #[test]
    fn files_held_while_loading_are_not_checked_again() {
        let dir = TempDir::new();
        let path = dir.join("known.dll");
        std::fs::copy(system("version.dll"), &path).unwrap();
        let file = File::open(&path).unwrap();
        let held = Held {
            names: vec![device_name(&file).unwrap()],
            files: vec![file],
            took: Duration::ZERO,
        };
        let module = load(&path);
        let mut modules = Modules::new(&dir);
        assert_eq!(modules.check(), Err(REFUSED));
        modules.loaded(held);
        assert_eq!(modules.known, [module as usize]);
        assert_eq!(modules.check(), Ok(()));
        // SAFETY: loaded above.
        unsafe { FreeLibrary(module) };
    }
}
