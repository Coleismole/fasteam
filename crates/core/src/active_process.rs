//! Steam's ActiveProcess registry key: how games find the running Steam.
//!
//! `ActiveUser` is an account id. It stays in RAM and must never reach a log, an error or a file,
//! so the types that hold it have no `Debug`.

use crate::stock::{inspect, is_alive, Process, Stock};
use crate::{last_error, wide, CoreError, Site};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, HANDLE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegNotifyChangeKeyValue,
    RegOpenKeyExW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE,
    REG_DWORD, REG_NOTIFY_CHANGE_LAST_SET, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE, RRF_NOEXPAND,
    RRF_RT_ANY, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::System::Threading::CreateEventW;

const PID: &str = "pid";
const USER: &str = "ActiveUser";
/// Written by the core; put back as they were when it closes.
const RESTORED: [&str; 3] = ["SteamClientDll", "SteamClientDll64", "Universe"];

#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(crate) struct Value {
    pub kind: REG_VALUE_TYPE,
    pub data: Vec<u8>,
}

/// The key, as a path below HKCU.
#[derive(Clone)]
pub(crate) struct ActiveProcess {
    path: String,
}

#[derive(Clone, Copy)]
pub(crate) struct Reading {
    pub pid: u32,
    pub user: u32,
}

/// Remembers which user another Steam has published, because our core clears that value when it logs
/// off or releases its user, whoever owns the key by then. No `Debug`.
#[derive(Default)]
pub(crate) struct Witness {
    /// The last reading with a live foreign pid and a user that is not 0.
    foreign: Option<Reading>,
}

impl Witness {
    pub fn look(&mut self, key: &ActiveProcess) {
        let Some(now) = key.read() else { return };
        let foreign = now.pid != 0 && now.pid != std::process::id();
        // The process check comes last: it is the only part that costs anything.
        if foreign && now.user != 0 && is_alive(now.pid) {
            self.foreign = Some(now);
        }
    }
}

/// Values from before our core wrote its own. `None` means that the value did not exist.
pub(crate) struct Saved([Option<Value>; RESTORED.len()]);

/// What to do with the key after our core has shut down.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(test, derive(Debug))]
enum Repair {
    /// Put the saved values back, then clear pid and user.
    Restore,
    /// Clear pid and user only.
    Clear,
    /// Our core wiped the user that the other Steam had published. Write it back.
    GiveBack {
        pid: u32,
        user: u32,
    },
    Nothing,
}

/// The table of section 6.4 of the Phase 1 spec, with the witness of Phase 2 as `seen`.
fn plan(
    seen: Option<Reading>,
    after: Reading,
    our_pid: u32,
    foreign_alive: bool,
    stock_running: bool,
) -> Repair {
    if after.pid == 0 || after.pid == our_pid {
        return if stock_running {
            Repair::Clear
        } else {
            Repair::Restore
        };
    }
    match seen {
        Some(s) if foreign_alive && s.pid == after.pid && s.user != 0 && after.user == 0 => {
            Repair::GiveBack {
                pid: s.pid,
                user: s.user,
            }
        }
        _ => Repair::Nothing,
    }
}

impl ActiveProcess {
    pub fn new(path: String) -> Self {
        Self { path }
    }

    pub fn create(&self) -> Result<(), CoreError> {
        let mut key: HKEY = null_mut();
        // SAFETY: zero-terminated path, optional arguments null, `key` outlives the call.
        let code = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(&self.path).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE,
                std::ptr::null(),
                &mut key,
                null_mut(),
            )
        };
        if code != ERROR_SUCCESS {
            return Err(CoreError::Os {
                op: "key_create",
                code,
            });
        }
        // SAFETY: just opened, used nowhere else.
        unsafe { RegCloseKey(key) };
        Ok(())
    }

    /// `None` if the key cannot be read. A missing value counts as 0.
    pub fn read(&self) -> Option<Reading> {
        Some(Reading {
            pid: self.number(PID)?,
            user: self.number(USER)?,
        })
    }

    fn number(&self, name: &str) -> Option<u32> {
        let mut value = 0u32;
        let mut len = 4u32;
        // SAFETY: zero-terminated names; `value` has the `len` bytes announced.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(&self.path).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut value).cast(),
                &mut len,
            )
        };
        match code {
            ERROR_SUCCESS => Some(value),
            ERROR_FILE_NOT_FOUND => Some(0),
            _ => None,
        }
    }

    pub fn save(&self) -> Result<Saved, CoreError> {
        let [dll32, dll64, universe] = RESTORED.map(|name| read_value(&self.path, name));
        Ok(Saved([dll32?, dll64?, universe?]))
    }

    fn write(&self, name: &str, value: &Value) -> bool {
        // SAFETY: zero-terminated names; pointer and length describe one live buffer.
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(&self.path).as_ptr(),
                wide(name).as_ptr(),
                value.kind,
                value.data.as_ptr().cast(),
                value.data.len() as u32,
            )
        };
        code == ERROR_SUCCESS
    }

    pub fn write_pid(&self, pid: u32) -> bool {
        self.write_number(PID, pid)
    }

    pub fn write_user(&self, user: u32) -> bool {
        self.write_number(USER, user)
    }

    fn write_number(&self, name: &str, value: u32) -> bool {
        let data = value.to_le_bytes().to_vec();
        self.write(
            name,
            &Value {
                kind: REG_DWORD,
                data,
            },
        )
    }

    fn delete(&self, name: &str) {
        // SAFETY: zero-terminated names.
        unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                wide(&self.path).as_ptr(),
                wide(name).as_ptr(),
            )
        };
    }

    /// Clears the pid of a Steam that is no longer alive. True if something was cleared.
    pub fn repair_stale(&self, stock: &Stock) -> bool {
        let Some(stale) = self.number(PID).filter(|&pid| pid != 0) else {
            return false;
        };
        let keep = match inspect(stale) {
            Process::Gone => false,
            Process::Alive(name) => stock.is_main(&name),
            Process::Unreadable => true,
        };
        !keep && self.clear(|pid| pid == stale)
    }

    /// Clears user and pid while `ours` still accepts the pid in the key. The pid goes last, so an
    /// interrupted clear is finished by the next `repair_stale`.
    fn clear(&self, ours: impl Fn(u32) -> bool) -> bool {
        let still_ours = || self.number(PID).is_some_and(&ours);
        still_ours() && self.write_user(0) && still_ours() && self.write_pid(0)
    }

    /// Leaves the key consistent after our core has shut down. `witness` must have looked just
    /// before the core released its user. True if another Steam's user was written back.
    pub fn repair(&self, witness: &Witness, saved: &Saved, stock: &Stock) -> bool {
        let Some(after) = self.read() else {
            return false;
        };
        let our_pid = std::process::id();
        // If the scan fails, assume that Steam runs: that is the case with fewer writes.
        let stock_running = stock.running().unwrap_or(true);
        let ours = |pid| pid == 0 || pid == our_pid;
        let alive = is_alive(after.pid);
        match plan(witness.foreign, after, our_pid, alive, stock_running) {
            Repair::Restore => {
                for (name, value) in RESTORED.iter().zip(&saved.0) {
                    if !self.number(PID).is_some_and(ours) {
                        return false;
                    }
                    match value {
                        Some(value) => {
                            self.write(name, value);
                        }
                        None => self.delete(name),
                    }
                }
                self.clear(ours);
                false
            }
            Repair::Clear => {
                self.clear(ours);
                false
            }
            Repair::GiveBack { pid, user } => {
                let wiped = |r: Reading| r.pid == pid && r.user == 0;
                is_alive(pid) && self.read().is_some_and(wiped) && self.write_user(user)
            }
            Repair::Nothing => false,
        }
    }
}

/// Reads any value below HKCU as it is stored. `None` if it does not exist.
pub(crate) fn read_value(path: &str, name: &str) -> Result<Option<Value>, CoreError> {
    let mut data = vec![0u8; 1024];
    loop {
        let mut kind = 0;
        let mut len = data.len() as u32;
        // SAFETY: zero-terminated names; `data` has the `len` bytes announced.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_ANY | RRF_NOEXPAND,
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut len,
            )
        };
        match code {
            ERROR_SUCCESS => {
                data.truncate(len as usize);
                return Ok(Some(Value { kind, data }));
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA => {
                let bigger = data.len() * 2;
                data.resize(bigger, 0);
            }
            code => {
                return Err(CoreError::Os {
                    op: "key_read",
                    code,
                })
            }
        }
    }
}

/// Registry notification on ActiveProcess.
///
/// Windows signals the event early if the thread that created or last checked this ends.
pub struct KeyWatch {
    key: OpenKey,
    event: OwnedHandle,
    active: ActiveProcess,
}

struct OpenKey(HKEY);

impl OpenKey {
    fn new(path: &str) -> Result<Self, CoreError> {
        let mut key: HKEY = null_mut();
        // SAFETY: zero-terminated path, `key` outlives the call.
        let code = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                KEY_NOTIFY | KEY_QUERY_VALUE,
                &mut key,
            )
        };
        match code {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(CoreError::Os {
                op: "key_open",
                code,
            }),
        }
    }

    /// Asks for one signal on the next value change of this key.
    fn arm(&self, event: &OwnedHandle) -> Result<(), CoreError> {
        // SAFETY: open key and event. Windows keeps its own reference to the event.
        let code = unsafe {
            RegNotifyChangeKeyValue(
                self.0,
                0,
                REG_NOTIFY_CHANGE_LAST_SET,
                event.as_raw_handle(),
                1,
            )
        };
        match code {
            ERROR_SUCCESS => Ok(()),
            code => Err(CoreError::Os {
                op: "key_notify",
                code,
            }),
        }
    }
}

impl Drop for OpenKey {
    fn drop(&mut self) {
        // SAFETY: opened by `new`, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl KeyWatch {
    pub fn new(site: &Site) -> Result<Self, CoreError> {
        let key = OpenKey::new(&site.key.path)?;
        // SAFETY: no name and no attributes. Auto-reset, not signalled.
        let raw = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if raw.is_null() {
            return Err(last_error("key_event"));
        }
        // SAFETY: a valid handle that nobody else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        key.arm(&event)?;
        Ok(Self {
            key,
            event,
            active: site.key.clone(),
        })
    }

    /// Auto-reset event.
    pub fn handle(&self) -> HANDLE {
        self.event.as_raw_handle()
    }

    /// Re-arms first, then reads. True if pid is not 0, not ours, and that process is alive.
    pub fn check(&mut self) -> bool {
        if self.key.arm(&self.event).is_err() {
            // The key was deleted, perhaps to be created anew.
            if let Ok(key) = OpenKey::new(&self.active.path) {
                if key.arm(&self.event).is_ok() {
                    self.key = key;
                }
            }
        }
        let pid = self.active.number(PID).unwrap_or(0);
        pid != 0 && pid != std::process::id() && is_alive(pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{unique_id, FakeProcess, KeyCleanup};
    use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, REG_EXPAND_SZ, REG_SZ};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    const OURS: u32 = 1000;
    const FOREIGN: u32 = 2000;
    const OTHER: u32 = 3000;

    #[test]
    fn plan_follows_every_row() {
        use Repair::*;
        let give_back = GiveBack {
            pid: FOREIGN,
            user: 7,
        };
        // seen (pid, user), after (pid, user), foreign alive, stock running
        let table = [
            // Ours or nobody's, no stock Steam.
            ((OURS, 7), (0, 0), false, false, Restore),
            ((OURS, 7), (OURS, 0), false, false, Restore),
            ((FOREIGN, 7), (0, 0), false, false, Restore),
            // Ours or nobody's, stock Steam running.
            ((OURS, 7), (0, 0), false, true, Clear),
            ((OURS, 7), (OURS, 7), false, true, Clear),
            // Foreign and alive, and we wiped its user.
            ((FOREIGN, 7), (FOREIGN, 0), true, true, give_back),
            ((FOREIGN, 7), (FOREIGN, 0), true, false, give_back),
            // Foreign, anything else.
            ((FOREIGN, 7), (FOREIGN, 0), false, true, Nothing),
            ((FOREIGN, 0), (FOREIGN, 0), true, true, Nothing),
            ((FOREIGN, 7), (FOREIGN, 7), true, true, Nothing),
            ((FOREIGN, 7), (FOREIGN, 8), true, true, Nothing),
            ((OTHER, 7), (FOREIGN, 0), true, true, Nothing),
            ((OURS, 7), (FOREIGN, 0), true, true, Nothing),
            ((OURS, 7), (FOREIGN, 0), true, false, Nothing),
        ];
        for (i, (seen, after, alive, stock, want)) in table.into_iter().enumerate() {
            let reading = |(pid, user)| Reading { pid, user };
            let got = plan(Some(reading(seen)), reading(after), OURS, alive, stock);
            assert_eq!(got, want, "row {i}");
        }
        let after = Reading {
            pid: FOREIGN,
            user: 0,
        };
        assert_eq!(plan(None, after, OURS, true, true), Nothing);
    }

    struct Fixture {
        key: ActiveProcess,
        stock: Stock,
        _cleanup: KeyCleanup,
    }

    fn fixture() -> Fixture {
        let id = unique_id();
        let key = ActiveProcess::new(format!("Software\\hushwisp-mock\\{id}\\ActiveProcess"));
        key.create().unwrap();
        let stock = Stock {
            main: format!("hushwisp-fake-{id}.exe"),
            helper: None,
        };
        Fixture {
            key,
            stock,
            _cleanup: KeyCleanup(id),
        }
    }

    impl Fixture {
        fn set(&self, pid: u32, user: u32) {
            assert!(self.key.write_pid(pid) && self.key.write_user(user));
        }
        fn get(&self) -> (u32, u32) {
            let r = self.key.read().unwrap();
            (r.pid, r.user)
        }
        /// A witness that has looked once, now.
        fn witness(&self) -> Witness {
            let mut witness = Witness::default();
            witness.look(&self.key);
            witness
        }
        fn value(&self, name: &str) -> Option<Value> {
            read_value(&self.key.path, name).unwrap()
        }
    }

    fn text(kind: REG_VALUE_TYPE, s: &str) -> Value {
        let data = wide(s).iter().flat_map(|c| c.to_le_bytes()).collect();
        Value { kind, data }
    }

    #[test]
    fn restore_puts_values_back_exactly() {
        let f = fixture();
        // Longer than the first read buffer, and a type that must not be expanded.
        let long = text(REG_SZ, &"x".repeat(3000));
        let expand = text(REG_EXPAND_SZ, "%TEMP%\\a.dll");
        assert!(f.key.write(RESTORED[0], &long) && f.key.write(RESTORED[1], &expand));
        let saved = f.key.save().unwrap();
        for name in RESTORED {
            assert!(f.key.write(name, &text(REG_SZ, "from the core")));
        }
        for pid in [std::process::id(), 0] {
            f.set(pid, 7);
            assert!(!f.key.repair(&f.witness(), &saved, &f.stock));
            assert_eq!(f.get(), (0, 0));
            assert_eq!(f.value(RESTORED[0]).as_ref(), Some(&long));
            assert_eq!(f.value(RESTORED[1]).as_ref(), Some(&expand));
            assert_eq!(f.value(RESTORED[2]), None, "did not exist before");
        }
    }

    #[test]
    fn repair_beside_a_running_stock_steam() {
        let f = fixture();
        let saved = f.key.save().unwrap();
        let theirs = text(REG_SZ, "from stock Steam");
        assert!(f.key.write(RESTORED[0], &theirs));
        let steam = FakeProcess::start(&f.stock.main);

        // It has not published itself yet: clear ours, leave the rest.
        f.set(std::process::id(), 7);
        assert!(!f.key.repair(&f.witness(), &saved, &f.stock));
        assert_eq!(f.get(), (0, 0));
        assert_eq!(f.value(RESTORED[0]).as_ref(), Some(&theirs));

        // It has, and our core wiped its user.
        f.set(steam.pid(), 9);
        let seen = f.witness();
        f.set(steam.pid(), 0);
        assert!(f.key.repair(&seen, &saved, &f.stock));
        assert_eq!(f.get(), (steam.pid(), 9));

        // It published a different user meanwhile: hands off.
        f.set(steam.pid(), 8);
        assert!(!f.key.repair(&seen, &saved, &f.stock));
        assert_eq!(f.get(), (steam.pid(), 8));
        assert_eq!(f.value(RESTORED[0]).as_ref(), Some(&theirs));

        // It died after wiping: nothing to give back to.
        f.set(steam.pid(), 0);
        drop(steam);
        assert!(!f.key.repair(&seen, &saved, &f.stock));
        assert_eq!(f.get().1, 0);
    }

    #[test]
    fn witness_keeps_the_last_live_foreign_user() {
        let f = fixture();
        let seen = |w: &Witness| w.foreign.map(|r| (r.pid, r.user));
        let mut witness = f.witness();
        assert_eq!(seen(&witness), None, "nothing published");
        let steam = FakeProcess::start(&f.stock.main);
        let mut dead = FakeProcess::start(&f.stock.main);
        dead.stop();
        for (pid, user) in [
            (0, 5),
            (std::process::id(), 5),
            (dead.pid(), 5),
            (steam.pid(), 0),
        ] {
            f.set(pid, user);
            witness.look(&f.key);
            assert_eq!(seen(&witness), None);
        }

        f.set(steam.pid(), 7);
        witness.look(&f.key);
        // The user changed meanwhile: the newer one counts.
        f.set(steam.pid(), 8);
        witness.look(&f.key);
        // Later readings without a user do not make it forget.
        for (pid, user) in [(steam.pid(), 0), (0, 0), (dead.pid(), 9)] {
            f.set(pid, user);
            witness.look(&f.key);
            assert_eq!(seen(&witness), Some((steam.pid(), 8)));
        }

        // Another Steam took over since: its key is not touched.
        let saved = f.key.save().unwrap();
        let other = FakeProcess::start(&f.stock.main);
        f.set(other.pid(), 0);
        assert!(!f.key.repair(&witness, &saved, &f.stock));
        assert_eq!(f.get(), (other.pid(), 0));
    }

    #[test]
    fn repair_stale_clears_only_dead_or_foreign_images() {
        let f = fixture();
        assert!(!f.key.repair_stale(&f.stock), "no values at all");
        f.set(0, 5);
        assert!(!f.key.repair_stale(&f.stock));
        assert_eq!(f.get(), (0, 5), "pid 0 is not stale");

        let mut steam = FakeProcess::start(&f.stock.main);
        f.set(steam.pid(), 5);
        assert!(!f.key.repair_stale(&f.stock));
        assert_eq!(f.get(), (steam.pid(), 5));
        steam.stop();
        assert!(f.key.repair_stale(&f.stock));
        assert_eq!(f.get(), (0, 0));

        // The pid was reused by a program that is not Steam. Here: this test.
        f.set(std::process::id(), 5);
        assert!(f.key.repair_stale(&f.stock));
        assert_eq!(f.get(), (0, 0));
    }

    #[test]
    fn repair_stale_leaves_an_unreadable_process_alone() {
        // The System process (pid 4) exists but cannot be opened by a normal user.
        if !matches!(inspect(4), Process::Unreadable) {
            return; // elevated run
        }
        let f = fixture();
        f.set(4, 5);
        assert!(!f.key.repair_stale(&f.stock));
        assert_eq!(f.get(), (4, 5));
    }

    fn signalled(watch: &KeyWatch, ms: u32) -> bool {
        // SAFETY: the event lives as long as `watch`.
        match unsafe { WaitForSingleObject(watch.handle(), ms) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            other => panic!("wait failed: {other}"),
        }
    }

    fn watch(f: &Fixture) -> KeyWatch {
        KeyWatch::new(&Site {
            dir: None,
            lock: String::new(),
            key: f.key.clone(),
            stock: f.stock.clone(),
        })
        .ok()
        .unwrap()
    }

    #[test]
    fn key_watch_reports_only_a_live_foreign_pid_and_rearms() {
        let f = fixture();
        let mut dead = FakeProcess::start(&f.stock.main);
        dead.stop();
        let alive = FakeProcess::start(&f.stock.main);
        let mut watch = watch(&f);
        assert!(!signalled(&watch, 0));
        assert!(!watch.check(), "no pid yet");

        for (i, (pid, want)) in [
            (std::process::id(), false),
            (dead.pid(), false),
            (0, false),
            (alive.pid(), true),
            (alive.pid(), true),
        ]
        .into_iter()
        .enumerate()
        {
            // Windows does not signal a write that changes nothing, so change the user as well.
            assert!(f.key.write_user(i as u32 + 1) && f.key.write_pid(pid));
            assert!(signalled(&watch, 5000), "not armed in round {i}");
            assert_eq!(watch.check(), want, "round {i}");
        }
    }

    #[test]
    fn key_watch_survives_a_recreated_key() {
        let f = fixture();
        let alive = FakeProcess::start(&f.stock.main);
        let mut watch = watch(&f);
        // SAFETY: zero-terminated path below our own mock key.
        let code = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&f.key.path).as_ptr()) };
        assert_eq!(code, ERROR_SUCCESS);
        f.key.create().unwrap();
        assert!(!watch.check());
        while signalled(&watch, 100) {} // closing the old key signals too
        assert!(f.key.write_pid(alive.pid()));
        assert!(signalled(&watch, 5000));
        assert!(watch.check());
    }

    #[test]
    fn key_watch_needs_the_key() {
        let f = fixture();
        let site = Site {
            dir: None,
            lock: String::new(),
            key: ActiveProcess::new(format!("{}\\missing", f.key.path)),
            stock: f.stock.clone(),
        };
        assert!(matches!(
            KeyWatch::new(&site),
            Err(CoreError::Os { op: "key_open", .. })
        ));
    }
}
