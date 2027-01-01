//! Finds a running stock Steam. Any session and any path counts: a false match only parks us.

use crate::{last_error, CoreError, Site};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcesses;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Image names that mean "stock Steam is here", in lower case.
#[derive(Clone)]
pub(crate) struct Stock {
    /// The client itself. Its pid is the one in the registry.
    pub main: String,
    /// Also blocks `open`: a leftover helper means that Steam is still closing.
    pub helper: Option<String>,
}

impl Stock {
    pub fn is_main(&self, name: &str) -> bool {
        name.eq_ignore_ascii_case(&self.main)
    }

    /// Full scan with Toolhelp, about 6.5 ms.
    pub fn running(&self) -> Result<bool, CoreError> {
        scan(|name| {
            self.is_main(name)
                || self
                    .helper
                    .as_ref()
                    .is_some_and(|h| name.eq_ignore_ascii_case(h))
        })
    }
}

/// Is there any process whose image name passes `want`?
fn scan(want: impl Fn(&str) -> bool) -> Result<bool, CoreError> {
    // SAFETY: no pointers.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(last_error("process_scan"));
    }
    // SAFETY: a valid handle that nobody else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: open snapshot, and `entry` carries its own size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        let name = &entry.szExeFile;
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        if want(&String::from_utf16_lossy(&name[..len])) {
            return Ok(true);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    // Anything but the normal end means that the list is incomplete.
    match last_error("process_scan") {
        CoreError::Os { code, .. } if code == ERROR_NO_MORE_FILES => Ok(false),
        error => Err(error),
    }
}

pub(crate) enum Process {
    Gone,
    /// Base name of the image.
    Alive(String),
    /// It exists, but we may not look at it.
    Unreadable,
}

pub(crate) fn inspect(pid: u32) -> Process {
    if pid == 0 {
        return Process::Gone;
    }
    // SAFETY: no pointers.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        // SAFETY: always allowed.
        return match unsafe { GetLastError() } {
            ERROR_INVALID_PARAMETER => Process::Gone,
            _ => Process::Unreadable,
        };
    }
    // SAFETY: a valid handle that nobody else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut code = 0;
    // SAFETY: open handle, and `code` outlives the call.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Process::Unreadable;
    }
    // An ended process stays openable while somebody holds a handle to it.
    if code != STILL_ACTIVE as u32 {
        return Process::Gone;
    }
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `len` is the size of the buffer in characters.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut len,
        )
    };
    if ok == 0 {
        return Process::Unreadable;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    let name = path.rsplit('\\').next().unwrap_or_default();
    Process::Alive(name.to_owned())
}

pub(crate) fn is_alive(pid: u32) -> bool {
    !matches!(inspect(pid), Process::Gone)
}

/// Cheap process check for the core tick.
///
/// It looks only at pids that were not there last time. A pid that is reused between two polls is
/// therefore missed; `KeyWatch` covers that case.
pub struct ProcessWatch {
    stock: Stock,
    /// Pids already known not to be stock Steam, sorted.
    known: Vec<u32>,
    buffer: Vec<u32>,
}

impl ProcessWatch {
    pub fn new(site: &Site) -> Self {
        Self {
            stock: site.stock.clone(),
            known: Vec::new(),
            buffer: vec![0; 1024],
        }
    }

    /// True as long as stock Steam runs.
    pub fn poll(&mut self) -> bool {
        let Some(count) = self.list() else {
            return false;
        };
        let mut found = false;
        let mut known = Vec::with_capacity(count);
        let mut unreadable = Vec::new();
        for &pid in &self.buffer[..count] {
            if self.known.binary_search(&pid).is_ok() {
                known.push(pid);
                continue;
            }
            match inspect(pid) {
                // Not remembered, so the next poll finds it again.
                Process::Alive(name) if self.stock.is_main(&name) => found = true,
                Process::Unreadable => unreadable.push(pid),
                _ => known.push(pid),
            }
        }
        if !unreadable.is_empty() {
            match scan(|name| self.stock.is_main(name)) {
                Ok(true) => found = true,
                Ok(false) => known.append(&mut unreadable),
                Err(_) => {} // looked at again next time
            }
        }
        known.sort_unstable();
        self.known = known;
        found
    }

    /// Fills `buffer` and returns the number of pids.
    fn list(&mut self) -> Option<usize> {
        loop {
            let size = (self.buffer.len() * 4) as u32;
            let mut used = 0;
            // SAFETY: `size` is the size of the buffer in bytes.
            if unsafe { K32EnumProcesses(self.buffer.as_mut_ptr(), size, &mut used) } == 0 {
                return None;
            }
            // A full buffer may be a cut-off list.
            if used < size {
                return Some(used as usize / 4);
            }
            let bigger = self.buffer.len() * 2;
            self.buffer.resize(bigger, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{unique_id, FakeProcess, KeyCleanup};
    use crate::{MockSpec, Mode};

    #[test]
    fn watch_and_scan_find_a_renamed_copy() {
        let id = unique_id();
        let stock = format!("hushwisp-fake-{id}.exe");
        let mode = Mode::Mock(MockSpec::parse(&format!("id={id},stock={stock}")).unwrap());
        let _cleanup = KeyCleanup(id);
        let site = Site::new(&mode).unwrap();
        let mut watch = ProcessWatch::new(&site);
        assert!(!watch.poll());
        assert!(!watch.poll());
        assert!(!site.stock.running().unwrap());

        // Upper case on disk: names are compared without case.
        let fake = FakeProcess::start(&stock.to_uppercase());
        assert!(watch.poll());
        assert!(watch.poll(), "must stay true while it runs");
        assert!(site.stock.running().unwrap());
        assert!(ProcessWatch::new(&site).poll(), "already running at start");

        drop(fake);
        assert!(!watch.poll());
        assert!(!site.stock.running().unwrap());
    }

    #[test]
    fn helper_blocks_the_scan_but_not_the_watch() {
        let helper = format!("hushwisp-helper-{}.exe", unique_id());
        let _fake = FakeProcess::start(&helper);
        let stock = Stock {
            main: "hushwisp-not-there.exe".into(),
            helper: Some(helper),
        };
        assert!(stock.running().unwrap());
        let mut watch = ProcessWatch {
            stock,
            known: Vec::new(),
            buffer: vec![0; 1],
        };
        assert!(!watch.poll());
        assert!(watch.buffer.len() > 1, "a short buffer must grow");
    }

    #[test]
    fn inspect_tells_live_from_dead() {
        assert!(matches!(inspect(0), Process::Gone));
        let mut fake = FakeProcess::start(&format!("hushwisp-inspect-{}.exe", unique_id()));
        let pid = fake.pid();
        assert!(matches!(inspect(pid), Process::Alive(n) if n.starts_with("hushwisp-inspect-")));
        // Ended, but still openable because the test holds a handle.
        fake.stop();
        assert!(matches!(inspect(pid), Process::Gone));
    }
}
