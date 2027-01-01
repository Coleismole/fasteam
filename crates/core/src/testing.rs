//! Helpers for the tests of this crate. Everything lives below `Software\hushwisp-mock` and the
//! temp folder, and only processes started here are ever stopped.

use crate::wide;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};

/// Valid as a mock id, and different for every test and run.
pub fn unique_id() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("t{}x{n}", std::process::id())
}

/// Deletes the registry key of a mock id.
pub struct KeyCleanup(pub String);

impl Drop for KeyCleanup {
    fn drop(&mut self) {
        let path = format!("Software\\hushwisp-mock\\{}", self.0);
        // The parent key stays: deleting it could hit another test that is just creating its own.
        // SAFETY: zero-terminated path.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&path).as_ptr()) };
    }
}

/// A folder of its own for one test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("hushwisp-core-{}", unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl std::ops::Deref for TempDir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A copy of this test program under another name. It does nothing until it is stopped.
pub struct FakeProcess {
    child: Child,
    dir: PathBuf,
}

const CHILD: &str = "HUSHWISP_CORE_TEST_CHILD";

impl FakeProcess {
    pub fn start(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hushwisp-core-{}", unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(name);
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let child = Command::new(exe)
            .args(["--exact", "testing::child_entry"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { child, dir }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Ends the process but keeps its handle, so its pid is not reused.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for FakeProcess {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Body of `FakeProcess`. In a normal test run it does nothing.
#[test]
fn child_entry() {
    if std::env::var_os(CHILD).is_some() {
        // Ends by itself if the parent dies, because the pipe closes.
        let _ = std::io::read_to_string(std::io::stdin());
    }
}
