//! Reads the counters of all processes with one system call and turns two readings into rates.

use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::Instant;

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{LocalFree, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::{
    GetThreadDescription, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION,
    THREAD_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub tid: u32,
    /// Tells a new thread from an old one with the same id.
    pub created: u64,
    pub switches: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub created: u64,
    pub private_bytes: u64,
    pub commit_bytes: u64,
    pub cycles: u64,
    /// Kernel plus user time in 100 ns units.
    pub cpu_time: u64,
    pub threads: Vec<Thread>,
}

/// One reading of every process, with the clocks at that moment.
pub struct Reading {
    pub at: Instant,
    pub tsc: u64,
    pub processes: Vec<Process>,
}

impl Reading {
    pub fn take() -> Result<Reading, String> {
        let (buf, base) = query()?;
        let at = Instant::now();
        // SAFETY: every x64 CPU has rdtsc.
        let tsc = unsafe { core::arch::x86_64::_rdtsc() };
        let processes = parse(as_bytes(&buf), base).ok_or("unexpected process list layout")?;
        Ok(Reading { at, tsc, processes })
    }

    pub fn by_pid(&self, pid: u32) -> Option<&Process> {
        self.processes.iter().find(|p| p.pid == pid)
    }

    pub fn has_image(&self, name: &str) -> bool {
        self.processes
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn only(&self, pids: &[u32]) -> Vec<Process> {
        self.processes
            .iter()
            .filter(|p| pids.contains(&p.pid))
            .cloned()
            .collect()
    }
}

fn as_bytes(buf: &[u64]) -> &[u8] {
    // SAFETY: any initialised u64 slice can be read as bytes.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), std::mem::size_of_val(buf)) }
}

/// The raw list and the address it was written to. Names inside it are absolute pointers.
fn query() -> Result<(Vec<u64>, usize), String> {
    let mut words = 128 * 1024;
    for _ in 0..8 {
        let mut buf = vec![0u64; words];
        let bytes = (words * 8) as u32;
        let mut needed = 0;
        // SAFETY: the buffer is writable, 8-byte aligned and `bytes` long.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buf.as_mut_ptr().cast(),
                bytes,
                &mut needed,
            )
        };
        if status == 0 {
            let base = buf.as_ptr() as usize;
            return Ok((buf, base));
        }
        if status != STATUS_INFO_LENGTH_MISMATCH {
            return Err(format!("process list failed with status {status:#x}"));
        }
        // Processes can start between two calls, so leave room.
        words = (needed as usize / 8 + 16 * 1024).max(words * 2);
    }
    Err("process list keeps growing".into())
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Offsets are those of SPEC 9.1 for x64 Windows. `None` if an entry leaves the buffer.
fn parse(b: &[u8], base: usize) -> Option<Vec<Process>> {
    const FIRST_THREAD: usize = 256;
    const THREAD_SIZE: usize = 80;
    let mut out = Vec::new();
    let mut entry = 0;
    loop {
        let e = b.get(entry..)?;
        let mut threads = Vec::new();
        for i in 0..u32_at(e, 4)? as usize {
            let t = e.get(FIRST_THREAD + i * THREAD_SIZE..)?;
            threads.push(Thread {
                tid: u64_at(t, 48)? as u32,
                created: u64_at(t, 16)?,
                switches: u32_at(t, 64)?,
            });
        }
        out.push(Process {
            pid: u64_at(e, 80)? as u32,
            name: image_name(b, base, u32_at(e, 56)? as u16, u64_at(e, 64)? as usize)?,
            created: u64_at(e, 32)?,
            private_bytes: u64_at(e, 8)?,
            commit_bytes: u64_at(e, 200)?,
            cycles: u64_at(e, 24)?,
            cpu_time: u64_at(e, 40)? + u64_at(e, 48)?,
            threads,
        });
        match u32_at(e, 0)? as usize {
            0 => return Some(out),
            next => entry += next,
        }
    }
}

fn image_name(b: &[u8], base: usize, len: u16, address: usize) -> Option<String> {
    if address == 0 {
        return Some(String::new()); // the idle process
    }
    let start = address.checked_sub(base)?;
    let raw = b.get(start..start + len as usize)?;
    let wide: Vec<u16> = raw
        .as_chunks()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    Some(String::from_utf16_lossy(&wide))
}

/// Context switches of a thread since `before`. The counter has 32 bits and may wrap. A thread that
/// did not exist before, or that reuses the id of an ended one, contributes its whole count.
pub fn switch_delta(before: Option<&Thread>, after: &Thread) -> u32 {
    match before {
        Some(b) if b.created == after.created => after.switches.wrapping_sub(b.switches),
        _ => after.switches,
    }
}

/// One thread between two readings.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadUse {
    pub pid: u32,
    pub tid: u32,
    pub per_second: f64,
}

/// Use of a group of processes between two readings.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub cpu_pct_cycles: f64,
    pub cpu_pct_times: f64,
    /// Switches per second of the threads in `ours`, and of all threads of the group.
    pub wakes_ours: f64,
    pub wakes_all: f64,
    pub threads: Vec<ThreadUse>,
}

pub fn usage(
    before: &[Process],
    after: &[Process],
    ours: &[(u32, u32)],
    seconds: f64,
    tsc: u64,
) -> Usage {
    let (mut cycles, mut time, mut own, mut all) = (0u64, 0u64, 0u64, 0u64);
    let mut threads = Vec::new();
    for a in after {
        let b = before
            .iter()
            .find(|b| b.pid == a.pid && b.created == a.created);
        cycles += a.cycles.saturating_sub(b.map_or(0, |b| b.cycles));
        time += a.cpu_time.saturating_sub(b.map_or(0, |b| b.cpu_time));
        for t in &a.threads {
            let old = b.and_then(|b| b.threads.iter().find(|o| o.tid == t.tid));
            let n = switch_delta(old, t) as u64;
            all += n;
            threads.push(ThreadUse {
                pid: a.pid,
                tid: t.tid,
                per_second: n as f64 / seconds,
            });
            if ours.contains(&(a.pid, t.tid)) {
                own += n;
            }
        }
    }
    Usage {
        // Process cycles are counted at the TSC rate. Both TSC readings sit beside the clock
        // readings of the same window, so that rate times the elapsed time is just their distance.
        cpu_pct_cycles: 100.0 * cycles as f64 / tsc as f64,
        cpu_pct_times: 100.0 * time as f64 / (seconds * 1e7),
        wakes_ours: own as f64 / seconds,
        wakes_all: all as f64 / seconds,
        threads,
    }
}

/// The threads that have a name, as (pid, tid, name).
pub fn named_threads(group: &[Process]) -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    for p in group {
        for t in &p.threads {
            if let Some(name) = thread_name(t.tid).filter(|name| !name.is_empty()) {
                out.push((p.pid, t.tid, name));
            }
        }
    }
    out
}

/// Whether the name is one that we gave.
pub fn is_ours(name: &str) -> bool {
    name.starts_with("fs-")
}

/// A thread name as it may stand in a report. Valve and Windows choose some of the names, so digits
/// go, because they could be an id, and so does everything that JSON would have to escape.
pub fn report_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().take(40) {
        match c {
            '0'..='9' if out.ends_with('#') => {}
            '0'..='9' => out.push('#'),
            'a'..='z' | 'A'..='Z' | '-' | '_' | '.' | ':' | ' ' => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn thread_name(tid: u32) -> Option<String> {
    // SAFETY: plain calls; the handle is owned and the returned string is freed once.
    unsafe {
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if handle.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(handle);
        let mut text = null_mut();
        if GetThreadDescription(handle.as_raw_handle(), &mut text) < 0 || text.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as *mut c_void);
        Some(name)
    }
}

/// Private working set and commit of one process from the documented API.
fn documented_memory(pid: u32) -> Option<(u64, u64)> {
    // SAFETY: the structure is plain data and its size is passed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(handle);
        let mut m: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        if K32GetProcessMemoryInfo(handle.as_raw_handle(), (&raw mut m).cast(), size) == 0 {
            return None;
        }
        Some((m.PrivateWorkingSetSize as u64, m.PrivateUsage as u64))
    }
}

/// The offsets above are undocumented, so compare them with the documented API once per run.
pub fn cross_check(p: &Process) -> Result<(), String> {
    let (private, commit) = documented_memory(p.pid).ok_or("cannot read the host's memory")?;
    let near = |a: u64, b: u64| a.abs_diff(b) as f64 <= 0.05 * a.max(b) as f64;
    if private > 0 && near(p.private_bytes, private) && near(p.commit_bytes, commit) {
        Ok(())
    } else {
        Err("the two memory sources disagree by more than 5%".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(tid: u32, created: u64, switches: u32) -> Thread {
        Thread {
            tid,
            created,
            switches,
        }
    }

    fn process(pid: u32, cycles: u64, cpu_time: u64, threads: Vec<Thread>) -> Process {
        Process {
            pid,
            name: "x.exe".into(),
            created: 1,
            private_bytes: 0,
            commit_bytes: 0,
            cycles,
            cpu_time,
            threads,
        }
    }

    #[test]
    fn switch_counter_wraps() {
        let before = thread(7, 1, u32::MAX - 4);
        assert_eq!(switch_delta(Some(&before), &thread(7, 1, 5)), 10);
        assert_eq!(switch_delta(Some(&before), &before), 0);
    }

    #[test]
    fn reused_thread_id_counts_from_zero() {
        // Both a lower and a higher count than the ended thread had.
        for count in [3, 900] {
            let before = thread(7, 1, 500);
            assert_eq!(switch_delta(Some(&before), &thread(7, 2, count)), count);
        }
        assert_eq!(switch_delta(None, &thread(8, 2, 4)), 4);
    }

    #[test]
    fn usage_sums_the_group() {
        let before = [process(
            1,
            1000,
            50,
            vec![thread(1, 1, 10), thread(2, 1, 0)],
        )];
        let after = [
            process(1, 3000, 1_000_050, vec![thread(1, 1, 30), thread(2, 1, 7)]),
            process(2, 500, 0, vec![thread(3, 9, 3)]),
        ];
        let u = usage(&before, &after, &[(1, 1)], 10.0, 250_000);
        assert_eq!(u.cpu_pct_cycles, 1.0);
        assert_eq!(u.cpu_pct_times, 1.0);
        assert_eq!(u.wakes_ours, 2.0);
        assert_eq!(u.wakes_all, 3.0);
        let rates: Vec<_> = u.threads.iter().map(|t| (t.tid, t.per_second)).collect();
        assert_eq!(rates, [(1, 2.0), (2, 0.7), (3, 0.3)]);
    }

    #[test]
    fn reused_process_id_counts_from_zero() {
        let before = [process(1, 5000, 0, vec![])];
        let mut new = process(1, 100, 0, vec![]);
        new.created = 2;
        let u = usage(&before, &[new], &[], 1.0, 1000);
        assert_eq!(u.cpu_pct_cycles, 10.0);
    }

    #[test]
    fn parses_a_built_list_and_rejects_a_cut_one() {
        const BASE: usize = 0x10000;
        let mut b = vec![0u8; 256 + 80 + 256 + 8];
        let put = |b: &mut Vec<u8>, o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());
        put(&mut b, 0, 336 | 1 << 32); // next entry, one thread
        put(&mut b, 8, 11);
        put(&mut b, 24, 22);
        put(&mut b, 32, 33);
        put(&mut b, 40, 4);
        put(&mut b, 48, 5);
        put(&mut b, 56, 4); // name length in bytes
        put(&mut b, 64, (BASE + 592) as u64);
        put(&mut b, 80, 77);
        put(&mut b, 200, 66);
        put(&mut b, 256 + 16, 88);
        put(&mut b, 256 + 48, 99);
        put(&mut b, 256 + 64, 123);
        b[592..596].copy_from_slice(&[b'a', 0, b'b', 0]);
        let list = parse(&b, BASE).unwrap();
        assert_eq!(list.len(), 2);
        let expected = Process {
            pid: 77,
            name: "ab".into(),
            created: 33,
            private_bytes: 11,
            commit_bytes: 66,
            cycles: 22,
            cpu_time: 9,
            threads: vec![thread(99, 88, 123)],
        };
        assert_eq!(list[0], expected);
        assert_eq!(parse(&b[..400], BASE), None);
        assert_eq!(parse(&b, BASE + 4096), None);
    }

    /// The reading itself allocates, so the check needs another process: a shell that waits for
    /// input.
    #[test]
    fn offsets_match_the_documented_api() {
        let mut shell = std::process::Command::new("cmd.exe")
            .arg("/q")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let reading = Reading::take().unwrap();
        let checked = cross_check(reading.by_pid(shell.id()).unwrap());
        drop(shell.stdin.take()); // end of input ends the shell
        shell.wait().unwrap();
        checked.unwrap();
        assert!(reading.has_image("CMD.EXE"));
    }

    #[test]
    fn report_names_hold_no_numbers() {
        assert_eq!(report_name("fs-core"), "fs-core");
        assert_eq!(report_name("Worker 1204:7"), "Worker #:#");
        assert_eq!(report_name("a\"b\\c\n\u{e9}"), "a?b?c??");
        assert_eq!(report_name(&"x".repeat(99)).len(), 40);
    }

    #[test]
    fn our_threads_are_found_by_name() {
        let named = std::thread::Builder::new().name("fs-probe".into());
        let found = named
            .spawn(|| {
                let reading = Reading::take().unwrap();
                named_threads(&reading.only(&[std::process::id()]))
            })
            .unwrap()
            .join()
            .unwrap();
        let ours: Vec<&str> = found
            .iter()
            .map(|(_, _, name)| name.as_str())
            .filter(|name| is_ours(name))
            .collect();
        assert_eq!(ours, ["fs-probe"]);
    }
}
