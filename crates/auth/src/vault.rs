//! The saved sign-in, encrypted for this Windows user.

use std::fs::{self, File};
use std::hint::black_box;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use hushwisp_ipc::Secret;
use hushwisp_log::{log, Code, Os};
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use crate::{token, Session};

const MAGIC: &[u8] = b"FSS1";
const VERSION: u8 = 1;
/// Keeps other programs of this user from reading the file by accident. It is not a secret.
const ENTROPY: &[u8] = b"hushwisp/session/1";
const MAX_FILE: usize = 8 * 1024;

/// `STATUS_INVALID_PARAMETER` in the form of an HRESULT.
const NT_INVALID_PARAMETER: u32 = 0xD000_000D;

const FILE: &str = "session.bin";
const NEW_FILE: &str = "session.tmp";
const RISK_FILE: &str = "risk.bin";

/// A step that could crash the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Risk {
    SignIn = 1,
    Library = 2,
    /// No crash: the session should be gone but could not be deleted.
    SignOut = 3,
    /// Downloads, updates and everything else that changes games.
    Content = 4,
    /// Friends, chat and the connection for both.
    Social = 5,
    /// Starting a game, and its saves.
    Play = 6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// The file can never be read again.
    Damaged,
    Os {
        op: &'static str,
        code: u32,
    },
}

/// Failures of `load`, `save` and `forget` are returned and not logged. Those of the risk
/// functions are logged here, because they return nothing.
pub struct Vault {
    folder: PathBuf,
}

impl Vault {
    pub fn new(folder: PathBuf) -> Self {
        Vault { folder }
    }

    /// Does not look at the expiry.
    pub fn load(&self) -> Result<Option<Session>, VaultError> {
        let file = match File::open(self.folder.join(FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(os("open", &e)),
        };
        let mut data = Vec::new();
        file.take(MAX_FILE as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| os("read", &e))?;
        if data.len() > MAX_FILE {
            return Err(VaultError::Damaged);
        }
        let sealed = data.strip_prefix(MAGIC).ok_or(VaultError::Damaged)?;
        let content = unprotect(sealed)?;
        let session = unpack(content.as_bytes()).ok_or(VaultError::Damaged)?;
        Ok(Some(session))
    }

    pub fn save(&self, s: &Session) -> Result<(), VaultError> {
        let content = pack(s);
        // Never write what `load` would refuse.
        if unpack(content.as_bytes()).is_none() {
            return Err(VaultError::Os {
                op: "check",
                code: ERROR_INVALID_DATA,
            });
        }
        let mut data = MAGIC.to_vec();
        data.extend_from_slice(&protect(&content)?);

        fs::create_dir_all(&self.folder).map_err(|e| os("folder", &e))?;
        let new = self.folder.join(NEW_FILE);
        let written = self.replace(&data);
        if written.is_err() {
            let _ = fs::remove_file(new);
        }
        written
    }

    /// The old file stays whole until the new one is safely on the disk.
    fn replace(&self, data: &[u8]) -> Result<(), VaultError> {
        let new = self.folder.join(NEW_FILE);
        let mut file = File::create(&new).map_err(|e| os("create", &e))?;
        file.write_all(data).map_err(|e| os("write", &e))?;
        file.sync_all().map_err(|e| os("flush", &e))?;
        drop(file);
        fs::rename(&new, self.folder.join(FILE)).map_err(|e| os("rename", &e))
    }

    /// `Ok` if there is none.
    pub fn forget(&self) -> Result<(), VaultError> {
        // An interrupted `save` leaves a sign-in in the second file.
        for name in [FILE, NEW_FILE] {
            remove(&self.folder.join(name)).map_err(|e| os("delete", &e))?;
        }
        Ok(())
    }

    pub fn set_risk(&self, r: Risk) {
        let written = fs::create_dir_all(&self.folder)
            .and_then(|()| fs::write(self.folder.join(RISK_FILE), [r as u8]));
        log_risk("risk-set", written);
    }

    pub fn clear_risk(&self) {
        log_risk("risk-clear", remove(&self.folder.join(RISK_FILE)));
    }

    /// Reads and deletes.
    pub fn take_risk(&self) -> Option<Risk> {
        let risk = match fs::read(self.folder.join(RISK_FILE)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Ok(data) if data == [Risk::Library as u8] => Risk::Library,
            Ok(data) if data == [Risk::SignOut as u8] => Risk::SignOut,
            Ok(data) if data == [Risk::Content as u8] => Risk::Content,
            Ok(data) if data == [Risk::Social as u8] => Risk::Social,
            Ok(data) if data == [Risk::Play as u8] => Risk::Play,
            // Also for a file that makes no sense: something was interrupted, and one more click
            // to sign in is better than a crash at every start.
            _ => Risk::SignIn,
        };
        self.clear_risk();
        Some(risk)
    }
}

fn os(op: &'static str, e: &io::Error) -> VaultError {
    let code = e.raw_os_error().unwrap_or(0) as u32;
    VaultError::Os { op, code }
}

fn remove(path: &std::path::Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn log_risk(op: &'static str, result: io::Result<()>) {
    if let Err(e) = result {
        let code = e.raw_os_error().unwrap_or(0) as u32;
        log!(Warn, "vault.failed", op = Code(op), code = Os(code));
    }
}

/// Without the NULs at the end of the two texts.
fn pack(s: &Session) -> Secret {
    let (account, token) = (s.account_bytes(), s.token_bytes());
    let mut out = Secret::with_capacity(20 + account.len() + token.len());
    out.push(&[VERSION]);
    out.push(&s.steam_id.to_le_bytes());
    out.push(&s.expires.to_le_bytes());
    // A length that does not fit is cut here, and then refused by the check in `save`.
    out.push(&[account.len() as u8]);
    out.push(account);
    out.push(&(token.len() as u16).to_le_bytes());
    out.push(token);
    out
}

fn unpack(content: &[u8]) -> Option<Session> {
    let (&version, rest) = content.split_first()?;
    let (steam_id, rest) = rest.split_first_chunk()?;
    let (expires, rest) = rest.split_first_chunk()?;
    let (&len, rest) = rest.split_first()?;
    let (account, rest) = rest.split_at_checked(usize::from(len))?;
    let (len, token) = rest.split_first_chunk()?;
    let steam_id = u64::from_le_bytes(*steam_id);
    let good = version == VERSION
        && token.len() == usize::from(u16::from_le_bytes(*len))
        && token::account_ok(account)
        && token::belongs_to(token, steam_id);
    good.then(|| Session::new(steam_id, account, token, u64::from_le_bytes(*expires)))
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        // Windows only reads it.
        pbData: data.as_ptr().cast_mut(),
    }
}

/// Memory that Windows allocated. Overwritten before it is freed.
struct Output(CRYPT_INTEGER_BLOB);

impl Output {
    fn bytes(&mut self) -> &mut [u8] {
        if self.0.pbData.is_null() {
            return &mut [];
        }
        // SAFETY: Windows filled in both, and nobody else has the pointer.
        unsafe { std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let bytes = self.bytes();
        bytes.fill(0);
        black_box(bytes);
        // SAFETY: the documented way to free it. Null is allowed.
        unsafe { LocalFree(self.0.pbData.cast()) };
    }
}

fn protect(content: &Secret) -> Result<Vec<u8>, VaultError> {
    let mut out = Output(CRYPT_INTEGER_BLOB::default());
    // SAFETY: the two input buffers outlive the call, `out` receives the result.
    let ok = unsafe {
        CryptProtectData(
            &blob(content.as_bytes()),
            null(),
            &blob(ENTROPY),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.0,
        )
    };
    if ok == 0 {
        // SAFETY: no arguments, always allowed.
        let code = unsafe { GetLastError() };
        return Err(VaultError::Os {
            op: "protect",
            code,
        });
    }
    Ok(out.bytes().to_vec())
}

fn unprotect(sealed: &[u8]) -> Result<Secret, VaultError> {
    let mut out = Output(CRYPT_INTEGER_BLOB::default());
    // SAFETY: as in `protect`.
    let ok = unsafe {
        CryptUnprotectData(
            &blob(sealed),
            null_mut(),
            &blob(ENTROPY),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.0,
        )
    };
    if ok == 0 {
        // SAFETY: no arguments, always allowed.
        let code = unsafe { GetLastError() };
        return Err(match code {
            // Besides the documented code, two that Windows gives for data that is cut or whose
            // lengths make no sense. All other arguments are always the same and valid.
            ERROR_INVALID_DATA | ERROR_INVALID_PARAMETER | NT_INVALID_PARAMETER => {
                VaultError::Damaged
            }
            // For example, Windows has no access to the key right now. The file may be fine.
            _ => VaultError::Os {
                op: "unprotect",
                code,
            },
        });
    }
    Ok(Secret::from_vec(out.bytes().to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{same_session, Folder, Random};
    use crate::MockService;

    fn vault(folder: &Folder) -> Vault {
        Vault::new(folder.0.join("deeper"))
    }

    fn write(vault: &Vault, name: &str, data: &[u8]) {
        fs::create_dir_all(&vault.folder).unwrap();
        fs::write(vault.folder.join(name), data).unwrap();
    }

    fn sealed(content: &[u8]) -> Vec<u8> {
        let content = Secret::from_vec(content.to_vec());
        [MAGIC, &protect(&content).unwrap()].concat()
    }

    #[test]
    fn round_trip_and_forget() {
        let folder = Folder::new();
        let vault = vault(&folder);
        assert!(vault.load().unwrap().is_none());
        assert_eq!(vault.forget(), Ok(()));

        let session = MockService::session();
        vault.save(&session).unwrap();
        let loaded = vault.load().unwrap().unwrap();
        assert!(same_session(&loaded, &session));
        assert!(!vault.folder.join(NEW_FILE).exists());

        // A second one replaces the first.
        let mut other = MockService::session();
        other.expires += 5;
        vault.save(&other).unwrap();
        assert!(same_session(&vault.load().unwrap().unwrap(), &other));

        assert_eq!(vault.forget(), Ok(()));
        assert!(vault.load().unwrap().is_none());
        assert_eq!(fs::read_dir(&vault.folder).unwrap().count(), 0);
    }

    #[test]
    fn the_file_is_small_and_shows_nothing() {
        let folder = Folder::new();
        let vault = vault(&folder);
        let session = MockService::session();
        vault.save(&session).unwrap();
        let data = fs::read(vault.folder.join(FILE)).unwrap();
        assert!(data.starts_with(MAGIC) && data.len() <= MAX_FILE);
        let holds = |part: &[u8]| data.windows(part.len()).any(|w| w == part);
        assert!(!holds(session.account_bytes()));
        assert!(!holds(&session.token_bytes()[..12]));
        assert!(!holds(&session.steam_id.to_le_bytes()));
    }

    #[test]
    fn the_longest_session_fits() {
        let folder = Folder::new();
        let vault = vault(&folder);
        let mut session = MockService::session();
        let mut token = session.token_bytes().to_vec();
        token.resize(token::MAX_TOKEN, b'A');
        let account = [b'a'; token::MAX_ACCOUNT];
        session = Session::new(session.steam_id, &account, &token, u64::MAX);
        vault.save(&session).unwrap();
        assert!(same_session(&vault.load().unwrap().unwrap(), &session));
        assert!(fs::metadata(vault.folder.join(FILE)).unwrap().len() <= MAX_FILE as u64);
    }

    #[test]
    fn a_session_that_could_not_be_loaded_is_not_saved() {
        let folder = Folder::new();
        let vault = vault(&folder);
        let good = MockService::session();
        vault.save(&good).unwrap();
        let (id, token) = (good.steam_id, good.token_bytes());
        let long = [token, &vec![b'A'; 70_000][..]].concat();
        for bad in [
            Session::new(id, b"", token, 0),
            Session::new(id, &[b'a'; 65], token, 0),
            Session::new(id, &[b'a'; 256 + 5], token, 0),
            Session::new(id, b"a\0b", token, 0),
            Session::new(id + 1, b"a", token, 0),
            Session::new(id, b"a", b"", 0),
            Session::new(id, b"a", &long, 0),
        ] {
            assert!(matches!(vault.save(&bad), Err(VaultError::Os { .. })));
        }
        assert!(same_session(&vault.load().unwrap().unwrap(), &good));
    }

    #[test]
    fn a_flipped_byte_never_changes_the_session() {
        let folder = Folder::new();
        let vault = vault(&folder);
        let session = MockService::session();
        vault.save(&session).unwrap();
        let good = fs::read(vault.folder.join(FILE)).unwrap();
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x20;
            write(&vault, FILE, &bad);
            match vault.load() {
                // Windows itself does not look at the 16 bytes that name the program which
                // encrypted the data. Nothing of ours can change with them.
                Ok(Some(loaded)) if (8..24).contains(&at) => {
                    assert!(same_session(&loaded, &session));
                }
                // The 16 bytes that name the key. Windows finds no such key, which is also what
                // it would say about a good file whose key is out of reach.
                Err(VaultError::Os {
                    op: "unprotect", ..
                }) if (28..44).contains(&at) => {}
                Err(VaultError::Damaged) => {}
                _ => panic!("byte {at} was not noticed"),
            }
        }
    }

    #[test]
    fn cut_long_and_foreign_files_are_damaged() {
        let folder = Folder::new();
        let vault = vault(&folder);
        vault.save(&MockService::session()).unwrap();
        let good = fs::read(vault.folder.join(FILE)).unwrap();
        for cut in 0..good.len() {
            write(&vault, FILE, &good[..cut]);
            assert_eq!(
                vault.load().err(),
                Some(VaultError::Damaged),
                "cut at {cut}"
            );
        }
        let mut long = good.clone();
        long.resize(MAX_FILE + 1, 0);
        for bad in [
            &b""[..],
            b"FSS2",
            MAGIC,
            &long,
            &Random(3).bytes(500),
            &sealed(b""),
            &sealed(&[VERSION]),
        ] {
            write(&vault, FILE, bad);
            assert_eq!(vault.load().err(), Some(VaultError::Damaged));
        }
    }

    #[test]
    fn content_is_checked_at_every_byte() {
        let session = MockService::session();
        let content = pack(&session);
        let content = content.as_bytes();
        assert!(same_session(&unpack(content).unwrap(), &session));
        for cut in 0..content.len() {
            assert!(unpack(&content[..cut]).is_none(), "cut at {cut}");
        }
        assert!(unpack(&[content, b"A"].concat()).is_none());
        // Another version, and another SteamID than the one in the token.
        for at in [0, 1] {
            let mut bad = content.to_vec();
            bad[at] ^= 1;
            assert!(unpack(&bad).is_none());
        }
    }

    #[test]
    fn a_left_over_new_file_changes_nothing() {
        let folder = Folder::new();
        let vault = vault(&folder);
        write(&vault, NEW_FILE, b"half");
        assert!(vault.load().unwrap().is_none());
        let session = MockService::session();
        vault.save(&session).unwrap();
        assert!(!vault.folder.join(NEW_FILE).exists());
        write(&vault, NEW_FILE, b"half");
        assert!(same_session(&vault.load().unwrap().unwrap(), &session));
        vault.forget().unwrap();
        assert!(!vault.folder.join(NEW_FILE).exists());
    }

    #[test]
    fn a_failed_save_keeps_the_old_file() {
        let folder = Folder::new();
        let vault = vault(&folder);
        let session = MockService::session();
        vault.save(&session).unwrap();
        // A folder in the place of the new file.
        fs::create_dir(vault.folder.join(NEW_FILE)).unwrap();
        let mut other = MockService::session();
        other.expires += 5;
        let failed = vault.save(&other);
        assert!(matches!(failed, Err(VaultError::Os { op: "create", .. })));
        assert!(same_session(&vault.load().unwrap().unwrap(), &session));
    }

    #[test]
    fn risk_is_reported_once() {
        let folder = Folder::new();
        let vault = vault(&folder);
        assert_eq!(vault.take_risk(), None);
        vault.clear_risk();
        for risk in [
            Risk::SignIn,
            Risk::Library,
            Risk::SignOut,
            Risk::Content,
            Risk::Social,
            Risk::Play,
        ] {
            vault.set_risk(risk);
            assert_eq!(vault.take_risk(), Some(risk));
            assert_eq!(vault.take_risk(), None);
            vault.set_risk(risk);
            vault.clear_risk();
            assert_eq!(vault.take_risk(), None);
        }
        for odd in [&b""[..], b"\x07", b"\x09", b"\x02\x02", b"\x05\x05"] {
            write(&vault, RISK_FILE, odd);
            assert_eq!(vault.take_risk(), Some(Risk::SignIn));
        }
        assert_eq!(vault.take_risk(), None);
    }
}
