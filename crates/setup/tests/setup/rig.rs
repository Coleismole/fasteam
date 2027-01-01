//! One made-up PC per test: a folder below `target` and a key below `Software\hushwisp-mock`.

use std::ffi::OsStr;
use std::fs;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use hushwisp_ipc::{control, Snapshot};
use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::LibraryLoader::{
    BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY,
};
use windows_sys::Win32::System::StationsAndDesktops::CreateDesktopW;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, ResumeThread, WaitForSingleObject, CREATE_SUSPENDED,
    INFINITE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, RegisterWindowMessageW, SendMessageTimeoutW, SMTO_NORMAL,
};

use super::stand_in;

pub const SETUP: &str = env!("CARGO_BIN_EXE_hushwisp-setup");
pub const FILES: [&str; 7] = [
    "hushwisp.exe",
    "hushwisp-setup.exe",
    "hushwisp-ui.exe",
    "hushwisp-web.exe",
    "README.txt",
    "THIRD-PARTY.txt",
    "LICENSE.txt",
];
pub type Version = (u16, u16, u16);

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn id_from(message: &str) -> u32 {
    unsafe { RegisterWindowMessageW(wide(message).as_ptr()) }
}

/// The state of the host, if one answers.
pub fn ask(instance: &str) -> Option<Snapshot> {
    let class = wide(control::window_class(Some(instance)));
    let mut answer = 0;
    let answered = unsafe {
        let hwnd = FindWindowW(class.as_ptr(), null());
        let query = id_from(control::MSG_QUERY);
        !hwnd.is_null()
            && SendMessageTimeoutW(
                hwnd,
                query,
                control::QUERY_SNAPSHOT,
                0,
                SMTO_NORMAL,
                500,
                &mut answer,
            ) != 0
    };
    answered.then(|| Snapshot::from_bytes((answer as u64).to_le_bytes()))?
}

/// Runs this test program again on a desktop that nobody sees, so that no window pops up. Everything
/// it starts ends with it.
pub fn on_a_hidden_desktop() -> i32 {
    unsafe {
        let name = wide(format!("hushwisp-setup-test-{}", std::process::id()));
        let all = 0x1000_0000; // GENERIC_ALL
        let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, all, null());
        assert!(!desktop.is_null());
        let job = CreateJobObjectW(null(), null());
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        assert!(ok != 0);

        let own = std::env::current_exe().unwrap();
        let mut line = format!("\"{}\"", own.display());
        for arg in std::env::args().skip(1) {
            line += &format!(" \"{arg}\"");
        }
        std::env::set_var(super::INSIDE, "1");
        let out = std::io::stdout().as_raw_handle() as HANDLE;
        let err = std::io::stderr().as_raw_handle() as HANDLE;
        for handle in [out, err] {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: name.as_ptr().cast_mut(),
            dwFlags: STARTF_USESTDHANDLES,
            hStdOutput: out,
            hStdError: err,
            ..zeroed()
        };
        let mut process: PROCESS_INFORMATION = zeroed();
        let ok = CreateProcessW(
            wide(&own).as_ptr(),
            wide(line).as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED,
            null(),
            null(),
            &info,
            &mut process,
        );
        assert!(ok != 0, "{}", std::io::Error::last_os_error());
        assert!(AssignProcessToJobObject(job, process.hProcess) != 0);
        ResumeThread(process.hThread);
        WaitForSingleObject(process.hProcess, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(process.hProcess, &mut code);
        code as i32
    }
}

// ---- versions ----

pub fn version_of(path: &Path) -> Option<Version> {
    let path = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        let mut data = vec![0u32; size.div_ceil(4) as usize];
        let (mut info, mut len) = (null_mut(), 0);
        let ok = size > 0
            && GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0
            && VerQueryValueW(
                data.as_ptr().cast(),
                wide(r"\").as_ptr(),
                &mut info,
                &mut len,
            ) != 0;
        ok.then(|| {
            let info = info.cast::<VS_FIXEDFILEINFO>().read_unaligned();
            let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
            ((high >> 16) as u16, high as u16, (low >> 16) as u16)
        })
    }
}

/// Gives a program a version, the way the resource compiler does.
fn stamp(path: &Path, version: Version) {
    let mut data: Vec<u8> = Vec::new();
    // Length, length of the value, kind, name, zeros up to a multiple of 4, value.
    for number in [92u16, 52, 0] {
        data.extend(number.to_le_bytes());
    }
    data.extend(wide("VS_VERSION_INFO").iter().flat_map(|c| c.to_le_bytes()));
    data.resize(40, 0);
    let high = u32::from(version.0) << 16 | u32::from(version.1);
    let low = u32::from(version.2) << 16;
    for number in [
        0xFEEF_04BD,
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3F,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ] {
        data.extend(u32::to_le_bytes(number));
    }
    // A scanner may still look at the fresh copy.
    let done = (0..50).any(|_| {
        let ok = unsafe {
            let update = BeginUpdateResourceW(wide(path).as_ptr(), 0);
            let number = |number: usize| number as *const u16;
            let (kind, name) = (number(16), number(1));
            !update.is_null()
                && UpdateResourceW(update, kind, name, 0, data.as_ptr().cast(), 92) != 0
                && EndUpdateResourceW(update, 0) != 0
        };
        if !ok {
            std::thread::sleep(Duration::from_millis(100));
        }
        ok
    });
    assert!(done, "{}", std::io::Error::last_os_error());
}

/// Nobody else may write into it, as in a real `%LOCALAPPDATA%`. On other drives, like the one of
/// GitHub's machines, every user may, and then the setup rightly refuses the folder.
fn root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    let make = || {
        let name = format!("setup-{}", std::process::id());
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&root).unwrap();
        let user = format!("{}:(OI)(CI)F", std::env::var("USERNAME").unwrap());
        let done = Command::new("icacls")
            .arg(&root)
            .args(["/inheritance:r", "/grant:r", &user])
            .args(["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
            .output()
            .unwrap();
        assert!(done.status.success());
        root
    };
    ROOT.get_or_init(make).clone()
}

/// The folder with the files of a version. Made once for all tests.
pub fn payload((a, b, c): Version) -> PathBuf {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let folder = root().join(format!("payload {a}.{b}.{c}"));
    if folder.exists() {
        return folder;
    }
    let draft = root().join("draft");
    fs::create_dir_all(&draft).unwrap();
    let own = std::env::current_exe().unwrap();
    for name in FILES {
        let path = draft.join(name);
        if name == "hushwisp-setup.exe" {
            fs::copy(SETUP, path).unwrap();
        } else if name == "LICENSE.txt" {
            fs::write(path, "The same in all versions").unwrap();
        } else if name.ends_with(".exe") {
            fs::copy(&own, &path).unwrap();
            stamp(&path, (a, b, c));
        } else {
            fs::write(path, format!("{name} of {a}.{b}.{c}")).unwrap();
        }
    }
    fs::rename(&draft, &folder).unwrap();
    folder
}

pub fn remove_root() {
    let _ = fs::remove_dir_all(root());
}

// ---- one PC ----

pub struct Pc {
    pub id: String,
    local: PathBuf,
}

impl Pc {
    pub fn new(name: &str) -> Pc {
        let id = format!("{name}-{}", std::process::id());
        assert!(id.len() <= 32);
        // Spaces and umlauts, as in the names of many users.
        let local = root().join(format!("Jörg Ü {name}"));
        let pc = Pc { id, local };
        fs::create_dir_all(pc.pc().join("Temp")).unwrap();
        pc
    }

    pub fn pc(&self) -> PathBuf {
        self.local.join("hushwisp").join(self.instance()).join("pc")
    }

    pub fn instance(&self) -> String {
        format!("mock-{}", self.id)
    }

    pub fn programs(&self) -> PathBuf {
        self.pc().join(r"Programs\hushwisp")
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.programs().join(name)
    }

    /// Quits and removes the programs. One that is just ending can still hold them for a moment, and
    /// one of several starts can have waited for its turn, which comes only now.
    pub fn wipe(&self) {
        self.quit();
        let programs = self.programs();
        wait("an empty folder", || {
            if self.state().is_some() {
                self.quit();
            }
            !programs.exists() || fs::remove_dir_all(&programs).is_ok()
        });
    }

    pub fn data(&self) -> PathBuf {
        self.pc().join("hushwisp")
    }

    pub fn link(&self) -> PathBuf {
        self.pc().join(r"Start Menu\hushwisp.lnk")
    }

    pub fn journal(&self) -> PathBuf {
        self.file("update.state")
    }

    fn command(&self, program: &Path, args: &str) -> Command {
        let mut command = Command::new(program);
        command
            .args(args.split_whitespace())
            .env("LOCALAPPDATA", &self.local)
            .env(stand_in::TRACE, self.local.join("trace"))
            .env("HUSHWISP_SETUP_TEST_RIGHTS", "normal")
            .env_remove(super::INSIDE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// The download of this version. `test`: what `hook.rs` offers, as `NAME=value`.
    pub fn setup(&self, version: Version, args: &str, test: &[&str]) -> Command {
        let (a, b, c) = version;
        let mut command = self.command(Path::new(SETUP), args);
        command
            .arg(format!("--mock={}", self.id))
            .env("HUSHWISP_SETUP_TEST_PAYLOAD", payload(version))
            .env("HUSHWISP_SETUP_TEST_VERSION", format!("{a}.{b}.{c}"));
        add(&mut command, test);
        command
    }

    /// The installed `hushwisp-setup.exe`.
    pub fn installed(&self, args: &str, test: &[&str]) -> Command {
        let mut command = self.command(&self.file("hushwisp-setup.exe"), args);
        command.arg(format!("--mock={}", self.id));
        add(&mut command, test);
        command
    }

    pub fn install(&self, version: Version, test: &[&str]) -> i32 {
        run(self.setup(version, "--quiet", test))
    }

    pub fn uninstall(&self, args: &str, test: &[&str]) -> i32 {
        run(self.installed(&format!("--uninstall --quiet {args}"), test))
    }

    /// Starts the installed hushwisp as the user would.
    pub fn start(&self, args: &str) -> Child {
        self.start_with(args, &[])
    }

    pub fn start_with(&self, args: &str, env: &[&str]) -> Child {
        let mut command = self.command(&self.file("hushwisp.exe"), args);
        command.arg(format!("--mock=id={}", self.id));
        for name in env {
            command.env(name, "1");
        }
        command.spawn().unwrap()
    }

    pub fn state(&self) -> Option<Snapshot> {
        ask(&self.instance())
    }

    pub fn wait_for_host(&self) {
        wait("a running hushwisp", || self.state().is_some());
    }

    pub fn quit(&self) {
        let mut command =
            self.command(&payload((0, 5, 0)).join("hushwisp.exe"), "--quit-for-setup");
        command.arg(format!("--mock=id={}", self.id));
        assert_eq!(run(command), 0);
    }

    /// Everything that was started so far, one line each, and forgets it.
    pub fn trace(&self) -> Vec<String> {
        let path = self.local.join("trace");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        let mock = format!(" --mock=id={}", self.id);
        text.lines().map(|line| line.replace(&mock, "")).collect()
    }

    /// The version whose files are all in place. Fails for a mix. The setup is left out, as it may
    /// be newer.
    pub fn whole(&self) -> Version {
        let version = version_of(&self.file("hushwisp.exe")).expect("hushwisp.exe");
        let folder = payload(version);
        for name in FILES.iter().filter(|name| **name != "hushwisp-setup.exe") {
            let same = fs::read(self.file(name)).ok() == fs::read(folder.join(name)).ok();
            assert!(same, "{name} is not the one of {version:?}");
        }
        assert!(self.file("hushwisp-setup.exe").exists());
        version
    }

    /// Nothing but the seven files is in the program folder.
    pub fn tidy(&self) {
        let mut names = names(&self.programs());
        names.retain(|name| !FILES.contains(&name.as_str()));
        assert!(names.is_empty(), "left in the program folder: {names:?}");
    }

    // ---- registry ----

    fn key(&self, name: &str) -> String {
        format!(r"Software\hushwisp-mock\{}\pc\{name}", self.id)
    }

    pub fn entry(&self, name: &str) -> Option<String> {
        read(&self.key(r"Uninstall\hushwisp"), name)
    }

    pub fn autostart(&self) -> Option<String> {
        read(&self.key("Run"), "hushwisp")
    }

    pub fn set_autostart(&self, line: &str) {
        let (key, name, text) = (wide(self.key("Run")), wide("hushwisp"), wide(line));
        let size = (text.len() * 2) as u32;
        let data = text.as_ptr().cast();
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data,
                size,
            )
        };
        assert_eq!(code, 0);
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        let key = wide(format!(r"Software\hushwisp-mock\{}", self.id));
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
}

fn add(command: &mut Command, test: &[&str]) {
    for pair in test {
        let (name, value) = pair.split_once('=').unwrap();
        command.env(format!("HUSHWISP_SETUP_TEST_{name}"), value);
    }
}

fn read(key: &str, name: &str) -> Option<String> {
    let (mut data, mut size, mut kind) = ([0u16; 1024], 2048, 0);
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_ANY,
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if code != 0 {
        return None;
    }
    if kind != REG_SZ {
        return Some((u32::from(data[1]) << 16 | u32::from(data[0])).to_string());
    }
    Some(String::from_utf16(&data[..size as usize / 2 - 1]).unwrap())
}

/// Runs a program to its end.
pub fn run(mut command: Command) -> i32 {
    finish(command.spawn().unwrap())
}

pub fn finish(mut child: Child) -> i32 {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap();
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            panic!("a program did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A junction needs no special right, unlike a symbolic link.
pub fn junction(at: &Path, to: &Path) {
    let line = format!("/c mklink /J \"{}\" \"{}\"", at.display(), to.display());
    let done = Command::new("cmd").raw_arg(line).output().unwrap();
    assert!(done.status.success());
}
