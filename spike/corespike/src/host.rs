//! Option A: act as the Steam core. Requires the stock client to be fully closed.
//! Sign-in is by QR, or by the token this program saved after an earlier QR approval.
use crate::auth;
use crate::core::{Core, Engine, Iface};
use crate::vcall;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

/// Ctrl+C or closing the window takes the normal shutdown path, so the core is released properly.
unsafe extern "system" fn on_ctrl(_: u32) -> i32 {
    STOP.store(true, SeqCst);
    while !DONE.load(SeqCst) {
        std::thread::sleep(Duration::from_millis(20));
    }
    1
}

/// (pid, parent pid, lower-case image name)
fn processes() -> Result<Vec<(u32, u32, String)>, String> {
    let mut v = vec![];
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return Err(format!("process list unavailable: {}", GetLastError()));
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(s, &mut e);
        while ok != 0 {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
            v.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase()));
            ok = Process32NextW(s, &mut e);
        }
        CloseHandle(s);
    }
    Ok(v)
}

/// Report Valve's own helper processes started after a launch. Other names are never printed.
fn watch_helpers(t0: Instant) {
    const HELPERS: [&str; 6] = ["x64launcher.exe", "x86launcher.exe", "gameoverlayui64.exe", "gameoverlayui.exe", "steamwebhelper.exe", "steamservice.exe"];
    std::thread::spawn(move || {
        let mut seen: Vec<u32> = processes().unwrap_or_default().iter().map(|p| p.0).collect();
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            for (id, _, name) in processes().unwrap_or_default() {
                if !seen.contains(&id) {
                    seen.push(id);
                    if HELPERS.contains(&name.as_str()) {
                        println!("[{:.1?}] Valve helper started: {name}", t0.elapsed());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });
}

const KEY: &str = "Software\\Valve\\Steam\\ActiveProcess";
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn dword(name: &str) -> u32 {
    let (mut v, mut len) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(name).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut len) };
    v
}

/// The core rewrites Steam's discovery values. Put the old ones back on every normal exit, but only
/// while they still describe us, so a Steam started meanwhile is left alone. A killed process
/// cannot clean up; stock Steam rewrites these values itself when it starts.
/// `pid` and `ActiveUser` go back to 0: the old pid is dead and must not point at a stranger.
struct SavedKeys(Vec<(&'static str, Option<(u32, Vec<u8>)>)>);
impl SavedKeys {
    fn take() -> Self {
        let read = |name| {
            let (mut ty, mut buf, mut len) = (0u32, vec![0u8; 2048], 2048u32);
            let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(name).as_ptr(), RRF_RT_ANY, &mut ty, buf.as_mut_ptr().cast(), &mut len) };
            buf.truncate(len as usize);
            if matches!(name, "pid" | "ActiveUser") {
                buf.fill(0);
            }
            (name, (r == 0).then_some((ty, buf)))
        };
        Self(["pid", "ActiveUser", "SteamClientDll", "SteamClientDll64", "Universe"].into_iter().map(read).collect())
    }
}
impl Drop for SavedKeys {
    fn drop(&mut self) {
        if ![0, std::process::id()].contains(&dword("pid")) {
            return;
        }
        for (name, old) in &self.0 {
            unsafe {
                match old {
                    Some((ty, d)) => RegSetKeyValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(name).as_ptr(), *ty, d.as_ptr().cast(), d.len() as u32),
                    None => RegDeleteKeyValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(name).as_ptr()),
                };
            }
        }
    }
}

/// Whether the core published this process as the running Steam. Prints no account id.
fn discovery() -> String {
    format!("pid is ours = {}, account published = {}", dword("pid") == std::process::id(), dword("ActiveUser") != 0)
}

pub fn run(dir: PathBuf, control: Option<PathBuf>) -> Result<(), String> {
    // Held until the process ends: never two of our cores on one install.
    let m = unsafe { CreateMutexW(std::ptr::null(), 1, w("Local\\fasteam-core-host").as_ptr()) };
    if m.is_null() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err("another fasteam core host is already running".into());
    }
    if processes()?.iter().any(|p| matches!(p.2.as_str(), "steam.exe" | "steamwebhelper.exe")) {
        return Err("Steam is running. Exit it fully first: two cores on one install can corrupt it.".into());
    }
    let control = match control {
        Some(p) => Some(std::fs::canonicalize(&p).map_err(|e| format!("control file: {e}"))?),
        None => None,
    };
    // Only the working directory is set: environment variables would leak into launched games.
    std::env::set_current_dir(&dir).map_err(|e| e.to_string())?;
    let _restore = SavedKeys::take();
    let t0 = Instant::now();
    let core = Core::load(&dir)?;
    println!("[{:.1?}] core loaded, build recognised; host pid {}, main thread {}", t0.elapsed(), std::process::id(), unsafe { GetCurrentThreadId() });
    let (user, pipe) = core.create_global_user();
    if user == 0 || pipe == 0 {
        return Err(format!("CreateGlobalUser failed (user {user}, pipe {pipe})"));
    }
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
    println!("[{:.1?}] global user created", t0.elapsed());
    let r = Host::new(&core, user, pipe, control, t0).and_then(|mut h| h.drive());
    core.release_user(pipe, user);
    println!("pipe released: {}; core shut down: {}", core.release_pipe(pipe), core.shutdown());
    drop(_restore);
    DONE.store(true, SeqCst);
    r
}

struct Host<'a> {
    core: &'a Core,
    user: i32,
    pipe: i32,
    t0: Instant,
    u: Iface,
    am: Iface,
    ut: Iface,
    control: Option<PathBuf>,
    done: usize,
    tick: Duration,
    seen: BTreeMap<i32, usize>,
    state: i32,
}

impl<'a> Host<'a> {
    fn new(core: &'a Core, user: i32, pipe: i32, control: Option<PathBuf>, t0: Instant) -> Result<Self, String> {
        let u = core.iface(Engine::GetIClientUser, "IClientUser", user, pipe)?;
        let am = core.iface(Engine::GetIClientAppManager, "IClientAppManager", user, pipe)?;
        let ut = core.utils(pipe)?;
        // Commands left over from an earlier run are not replayed.
        let done = control.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map_or(0, |t| t.lines().count());
        println!("ready, not signed in; discovery: {}", discovery());
        Ok(Self { core, user, pipe, t0, u, am, ut, control, done, tick: Duration::from_millis(50), seen: BTreeMap::new(), state: -1 })
    }

    /// One step of Valve's core plus its queued callbacks.
    fn step(&mut self) -> Result<(), String> {
        self.core.run_frame();
        let (seen, t0) = (&mut self.seen, self.t0);
        self.core.pump(self.pipe, |id, d| {
            *seen.entry(id).or_default() += 1;
            let int = |o: usize| d.get(o..o + 4).map(|b| i32::from_le_bytes(b.try_into().unwrap()));
            match id {
                101 => println!("[{:.1?}] connected to Steam servers", t0.elapsed()),
                102 | 103 => println!("[{:.1?}] callback {id}: eresult {:?}", t0.elapsed(), int(0)),
                1270027 => println!("[{:.1?}] AppLaunchResult: {} bytes, app error {:?} (0 = ok)", t0.elapsed(), d.len(), int(8)),
                _ => {}
            }
        })?;
        let s = vcall!(self.u, "GetLogonState", () -> i32)?;
        if s != self.state {
            println!("[{:.1?}] logon state {} -> {s}{}", self.t0.elapsed(), self.state, if s == 4 { " (signed in)" } else { "" });
            self.state = s;
        }
        Ok(())
    }

    fn drive(&mut self) -> Result<(), String> {
        loop {
            self.step()?;
            let mut quit = STOP.load(SeqCst);
            if let Some(text) = self.control.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
                for line in text.lines().skip(self.done) {
                    self.done += 1;
                    match self.command(line) {
                        Ok(q) => quit |= q,
                        Err(e) => println!("command failed: {e}"), // the core stays up
                    }
                }
            }
            if quit {
                // Closing the core under a game hangs that game.
                let games = vcall!(self.u, "NumGamesRunning", () -> i32)?;
                if games == 0 {
                    return self.sign_out();
                }
                if !STOP.load(SeqCst) {
                    println!("not quitting: {games} game(s) still running");
                }
            }
            let _ = std::io::stdout().flush();
            std::thread::sleep(self.tick);
        }
    }

    fn sign_out(&mut self) -> Result<(), String> {
        if self.state != 0 {
            vcall!(self.u, "LogOff", () -> ())?;
            let end = Instant::now() + Duration::from_secs(5);
            while self.state != 0 && Instant::now() < end {
                self.step()?;
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Ok(())
    }

    fn command(&mut self, line: &str) -> Result<bool, String> {
        let mut a = line.split_whitespace();
        match (a.next().unwrap_or(""), a.next().and_then(|x| x.parse::<u64>().ok())) {
            ("launch", Some(app)) => {
                watch_helpers(self.t0);
                // The game id goes by pointer on x64, not by value.
                let call = vcall!(self.am, "LaunchApp", (&app => *const u64, 0 => u32, 0 => u32, c"".as_ptr() => *const i8) -> u64)?;
                println!("[{:.1?}] LaunchApp submitted: {}", self.t0.elapsed(), call != 0);
            }
            ("forget", _) => {
                auth::forget()?;
                println!("local copy of our sign-in deleted; also remove the device under Steam Guard > authorised devices");
            }
            (how @ ("login" | "resume"), _) => {
                let t = if how == "resume" { auth::Token::load()? } else { auth::qr_login(|| self.step().is_ok() && !STOP.load(SeqCst))? };
                if how == "login" && std::env::args().any(|a| a == "--save") {
                    t.save()?;
                }
                println!("handing the sign-in to Valve's core ({how})");
                vcall!(self.u, "SetLoginToken", (t.refresh.as_ptr() => *const u8, t.account.as_ptr() => *const u8) -> ())?;
                println!("LogOn returned {} (1 = started)", vcall!(self.u, "LogOn", (t.steam_id => u64) -> i32)?);
                // `t` is wiped here; the core owns the session from now on.
            }
            // Optional: declare this process the client UI, as the prior art does.
            ("ui", _) => {
                vcall!(self.ut, "SetLauncherType", (5i32 => i32) -> ())?;
                vcall!(self.ut, "SetCurrentUIMode", (7i32 => i32) -> ())?;
                vcall!(self.ut, "SetClientUIProcess", () -> ())?;
                println!("declared as the UI process");
            }
            ("overlay", Some(app)) => {
                println!("overlay enabled for app = {}", vcall!(self.u, "BIsAppOverlayEnabled", (&app => *const u64) -> u8)? != 0);
            }
            ("report", _) => {
                crate::report(self.core, self.user, self.pipe)?;
                println!("discovery: {}", discovery());
            }
            ("seen", _) => println!("callback counts: {:?}", self.seen),
            ("tick", Some(ms)) => {
                self.tick = Duration::from_millis(ms.clamp(5, 5000));
                println!("tick {:?}", self.tick);
            }
            ("quit", _) => return Ok(true),
            ("", _) => {}
            (other, _) => println!("unknown command {other}"),
        }
        Ok(false)
    }
}
