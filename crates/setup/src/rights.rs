//! The program folder can be written by every program of the user, so nothing from there may run
//! with admin rights because of us.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use hushwisp_log::{log, Os};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    AddAccessAllowedAce, CreateRestrictedToken, CreateWellKnownSid, GetTokenInformation,
    InitializeAcl, LookupAccountSidW, SetTokenInformation, TokenDefaultDacl, TokenElevation,
    TokenElevationType, TokenElevationTypeFull, TokenIntegrityLevel, TokenOwner, TokenUser,
    WinLocalSystemSid, WinMediumLabelSid, ACL, ACL_REVISION, LUA_TOKEN, SID_AND_ATTRIBUTES,
    TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE,
    TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL,
    TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SESSION,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
    WaitForSingleObject, INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
};

use crate::hook;
use crate::wide::{from_wide_ptr, wide};

const GENERIC_ALL: u32 = windows_sys::Win32::Foundation::GENERIC_ALL;
const HIGH: u32 = 0x3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    Normal,
    /// Admin rights that can be given up.
    TooMany,
    /// Admin rights on a PC where the user has nothing below them.
    OnlyThese,
    /// Somebody else is signed in at the screen.
    OtherUser,
}

pub fn look() -> Rights {
    // The machines of GitHub run everything with admin rights, also the tests.
    match hook::var("RIGHTS").as_deref() {
        Some("normal") => return Rights::Normal,
        Some("only-these") => return Rights::OnlyThese,
        Some("other-user") => return Rights::OtherUser,
        _ => {}
    }
    let Ok(token) = own_token() else {
        return Rights::Normal;
    };
    if other_user(&token) {
        return Rights::OtherUser;
    }
    let kind: Option<TOKEN_ELEVATION_TYPE> = small(&token, TokenElevationType);
    let elevated: Option<TOKEN_ELEVATION> = small(&token, TokenElevation);
    if kind == Some(TokenElevationTypeFull) {
        // Our own second start keeps the kind on some versions of Windows, but not the level.
        return match integrity(&token) {
            Some(level) if level < HIGH => Rights::Normal,
            _ => Rights::TooMany,
        };
    }
    match elevated {
        Some(e) if e.TokenIsElevated != 0 => Rights::OnlyThese,
        _ => Rights::Normal,
    }
}

fn own_token() -> io::Result<OwnedHandle> {
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
    let mut token = null_mut();
    unsafe {
        check(OpenProcessToken(GetCurrentProcess(), access, &mut token))?;
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Information of a fixed size.
fn small<T>(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> Option<T> {
    let mut size = size_of::<T>() as u32;
    unsafe {
        let mut out: T = zeroed();
        let into = (&raw mut out).cast();
        let ok = GetTokenInformation(token.as_raw_handle(), class, into, size, &mut size);
        (ok != 0).then_some(out)
    }
}

/// Information that ends with a SID. u64, because it begins with a pointer. In a box, because that
/// pointer leads into the same memory, which must not move.
fn with_sid(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> Option<Box<[u64; 16]>> {
    let mut out = Box::new([0u64; 16]);
    let mut size = size_of_val(&*out) as u32;
    let into = out.as_mut_ptr().cast();
    let ok = unsafe { GetTokenInformation(token.as_raw_handle(), class, into, size, &mut size) };
    (ok != 0).then_some(out)
}

fn integrity(token: &OwnedHandle) -> Option<u32> {
    let label = with_sid(token, TokenIntegrityLevel)?;
    unsafe {
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        // One byte version, one byte count, six bytes authority, then the numbers.
        let count = usize::from(*sid.cast::<u8>().add(1));
        let last = sid.cast::<u8>().add(8 + 4 * count.checked_sub(1)?);
        Some(last.cast::<u32>().read_unaligned())
    }
}

/// If Windows does not tell who is at the screen, for example because nobody is, we go on.
fn other_user(token: &OwnedHandle) -> bool {
    let (Some(name), Some(domain)) = (session(WTSUserName), session(WTSDomainName)) else {
        return false;
    };
    let Some(user) = with_sid(token, TokenUser) else {
        return false;
    };
    let mut own_name = [0u16; 257];
    let mut own_domain = [0u16; 257];
    let (mut name_len, mut domain_len, mut kind) = (257, 257, 0);
    let known = unsafe {
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        LookupAccountSidW(
            null(),
            sid,
            own_name.as_mut_ptr(),
            &mut name_len,
            own_domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        ) != 0
    };
    if !known || name.is_empty() {
        return false;
    }
    let own = |text: &[u16; 257]| unsafe { from_wide_ptr(text.as_ptr()) };
    let same = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    };
    !(same_user(&name.to_string_lossy(), &own(&own_name).to_string_lossy())
        && same(&domain, &own(&own_domain)))
}

/// Windows may cut the name of the user at the screen after 20 characters.
fn same_user(at_screen: &str, own: &str) -> bool {
    let (at_screen, own) = (at_screen.to_lowercase(), own.to_lowercase());
    at_screen == own || at_screen.encode_utf16().count() == 20 && own.starts_with(&at_screen)
}

fn session(class: i32) -> Option<std::ffi::OsString> {
    let (mut text, mut size) = (null_mut(), 0);
    unsafe {
        let server = null_mut(); // this PC
        let ok =
            WTSQuerySessionInformationW(server, WTS_CURRENT_SESSION, class, &mut text, &mut size);
        if ok == 0 || text.is_null() {
            return None;
        }
        let out = from_wide_ptr(text);
        WTSFreeMemory(text.cast());
        Some(out)
    }
}

/// Runs this program again without admin rights and returns its exit code.
pub fn again_without() -> Option<u32> {
    let program = std::env::current_exe().ok()?;
    let line = unsafe { from_wide_ptr(windows_sys::Win32::System::Environment::GetCommandLineW()) };
    match run_lowered(&program, &wide(line)) {
        Ok(code) => Some(code),
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Error, "setup.lower_failed", code = Os(code));
            None
        }
    }
}

/// Runs a program without admin rights. `line`: its command line with a zero at the end.
pub fn run_lowered(program: &Path, line: &[u16]) -> io::Result<u32> {
    let token = lowered(&own_token()?)?;
    let mut line = line.to_vec();
    unsafe {
        let mut info: STARTUPINFOW = zeroed();
        info.cb = size_of::<STARTUPINFOW>() as u32;
        let mut out: PROCESS_INFORMATION = zeroed();
        check(CreateProcessAsUserW(
            token.as_raw_handle(),
            wide(program).as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &info,
            &mut out,
        ))?;
        drop(OwnedHandle::from_raw_handle(out.hThread));
        let process = OwnedHandle::from_raw_handle(out.hProcess);
        if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        check(GetExitCodeProcess(process.as_raw_handle(), &mut code))?;
        Ok(code)
    }
}

/// The own token as Windows would give it to a program that was started normally.
fn lowered(token: &OwnedHandle) -> io::Result<OwnedHandle> {
    let mut new = null_mut();
    let new = unsafe {
        check(CreateRestrictedToken(
            token.as_raw_handle(),
            LUA_TOKEN,
            0,
            null(),
            0,
            null(),
            0,
            null(),
            &mut new,
        ))?;
        OwnedHandle::from_raw_handle(new)
    };
    let user = with_sid(token, TokenUser).ok_or_else(io::Error::last_os_error)?;
    let user = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let medium = well_known(WinMediumLabelSid)?;
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: medium.as_ptr().cast_mut().cast(),
            Attributes: SE_GROUP_INTEGRITY as u32,
        },
    };
    set(&new, TokenIntegrityLevel, &label)?;
    // New files and processes would otherwise belong to the administrators, and the user could not
    // change them afterwards.
    set(&new, TokenOwner, &TOKEN_OWNER { Owner: user })?;
    let system = well_known(WinLocalSystemSid)?;
    let mut acl = [0u32; 64];
    let list: *mut ACL = acl.as_mut_ptr().cast();
    unsafe {
        check(InitializeAcl(list, 256, ACL_REVISION))?;
        check(AddAccessAllowedAce(list, ACL_REVISION, GENERIC_ALL, user))?;
        let system = system.as_ptr().cast_mut().cast();
        check(AddAccessAllowedAce(list, ACL_REVISION, GENERIC_ALL, system))?;
    }
    set(
        &new,
        TokenDefaultDacl,
        &TOKEN_DEFAULT_DACL { DefaultDacl: list },
    )?;
    Ok(new)
}

fn well_known(kind: i32) -> io::Result<[u32; 17]> {
    let mut sid = [0u32; 17];
    let mut size = 68;
    let into = sid.as_mut_ptr().cast();
    check(unsafe { CreateWellKnownSid(kind, null_mut(), into, &mut size) })?;
    Ok(sid)
}

fn set<T>(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS, value: &T) -> io::Result<()> {
    let handle: HANDLE = token.as_raw_handle();
    let value = std::ptr::from_ref(value).cast();
    // Extra bytes behind the value are allowed; the pointers in it lead to the rest.
    check(unsafe { SetTokenInformation(handle, class, value, size_of::<T>() as u32) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lowered_program_passes_its_exit_code_on() {
        let system = std::env::var_os("SystemRoot").unwrap();
        let cmd = Path::new(&system).join(r"System32\cmd.exe");
        assert_eq!(run_lowered(&cmd, &wide("cmd /c exit 7")).unwrap(), 7);
        assert!(run_lowered(Path::new(r"C:\no\such.exe"), &wide("x")).is_err());
    }

    #[test]
    fn a_lowered_token_has_no_admin_rights() {
        let token = lowered(&own_token().unwrap()).unwrap();
        assert_eq!(integrity(&token), Some(0x2000));
        let elevated: TOKEN_ELEVATION = small(&token, TokenElevation).unwrap();
        assert_eq!(elevated.TokenIsElevated, 0);
    }

    #[test]
    fn a_long_name_may_be_cut() {
        assert!(same_user("Anna", "anna") && !same_user("anna", "annabel"));
        let long = "firstname.lastname-of-somebody";
        assert!(same_user(&long[..20], long) && !same_user(&long[..19], long));
        assert!(!same_user(long, &long[..20]));
    }

    #[test]
    fn the_own_token_can_be_read() {
        let token = own_token().unwrap();
        assert!(integrity(&token).is_some_and(|level| level >= 0x1000));
        assert!(!other_user(&token));
    }
}
