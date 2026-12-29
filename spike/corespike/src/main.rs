//! Phase 0 probe. Prints counts and states only: never account names, SteamIDs, game
//! lists or tokens. Valve's core itself prints launched game paths to this console.
mod auth;
mod core;
mod host;
mod pe;
use crate::core::{steam_dir, Core, Engine};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const NEEDED: &[(&str, &[&str])] = &[
    ("IClientUser", &["LogOn", "LogOff", "BLoggedOn", "BConnected", "GetLogonState", "SetLoginToken", "GetSubscribedApps", "BIsSubscribedApp"]),
    ("IClientAppManager", &["InstallApp", "UninstallApp", "LaunchApp", "ShutdownApp", "GetNumInstalledApps", "GetInstalledApps", "GetAppInstallState"]),
    ("IClientApps", &["GetAppData", "RequestAppInfoUpdate"]),
    ("IClientUtils", &["GetInstallPath", "SetClientUIProcess", "SetLauncherType", "SetCurrentUIMode"]),
];

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn attach(core: &Core, idle: u64) -> Result<(), String> {
    let t = Instant::now();
    let pipe = core.create_pipe();
    if pipe == 0 {
        return Err("no pipe: is Steam running?".into());
    }
    let user = core.connect_global_user(pipe);
    if user == 0 {
        core.release_pipe(pipe);
        return Err("ConnectToGlobalUser refused".into());
    }
    println!("connected to the running Steam in {:?}", t.elapsed());
    let r = report(core, user, pipe);
    let mut seen: BTreeMap<i32, usize> = BTreeMap::new();
    let end = Instant::now() + Duration::from_secs(idle);
    while Instant::now() < end {
        core.pump(pipe, |id, _| *seen.entry(id).or_default() += 1)?;
        std::thread::sleep(Duration::from_millis(1000));
    }
    if idle > 0 {
        println!("callback ids seen while idle (id: count): {seen:?}");
    }
    core.release_user(pipe, user);
    println!("pipe released: {}", core.release_pipe(pipe));
    r
}

fn report(core: &Core, user: i32, pipe: i32) -> Result<(), String> {
    let ifs = [
        core.iface(Engine::GetIClientUser, "IClientUser", user, pipe)?,
        core.iface(Engine::GetIClientAppManager, "IClientAppManager", user, pipe)?,
        core.iface(Engine::GetIClientApps, "IClientApps", user, pipe)?,
        core.utils(pipe)?,
    ];
    for (i, (name, methods)) in ifs.iter().zip(NEEDED) {
        let missing: Vec<_> = methods.iter().filter(|m| i.method(m).is_err()).collect();
        println!("{name}: class {} slots {} named {} missing {missing:?}", i.class, i.total, i.slots.len());
    }
    let [u, am, apps, _] = &ifs;
    println!("BConnected = {}", vcall!(u, "BConnected", () -> u8)? != 0);
    println!("BLoggedOn = {}", vcall!(u, "BLoggedOn", () -> u8)? != 0);
    println!("GetLogonState = {}", vcall!(u, "GetLogonState", () -> i32)?);
    let mut ids = vec![0u32; 65536];
    let n = vcall!(u, "GetSubscribedApps", (ids.as_mut_ptr() => *mut u32, ids.len() as u32 => u32, 0u8 => u8) -> u32)? as usize;
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut named = 0;
    for &id in ids.iter().take(n) {
        let get = |key: &std::ffi::CStr| -> Result<String, String> {
            let mut b = [0u8; 256];
            vcall!(apps, "GetAppData", (id => u32, key.as_ptr() => *const i8, b.as_mut_ptr() => *mut u8, 256 => i32) -> i32)?;
            Ok(String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(0)]).into_owned())
        };
        *kinds.entry(get(c"common/type")?.to_lowercase()).or_default() += 1;
        named += usize::from(!get(c"common/name")?.is_empty());
    }
    println!("subscribed apps = {n}, with a name = {named}, by type = {kinds:?}");
    println!("installed apps = {}", vcall!(am, "GetNumInstalledApps", () -> u32)?);
    Ok(())
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let run = || -> Result<(), String> {
        if mode == "host" {
            return host::run(steam_dir()?, arg("--control").map(Into::into));
        }
        let dir = arg("--dir").map(Into::into).map_or_else(steam_dir, Ok)?;
        let core = Core::load(&dir)?;
        println!("loaded {} and got IClientEngine; engine slots = {}", core.dll.file_name().unwrap().to_string_lossy(), unsafe { core.image.slot_count(core.engine) });
        match mode.as_str() {
            "inspect" => Ok(()),
            "attach" => attach(&core, arg("--idle").and_then(|s| s.parse().ok()).unwrap_or(0)),
            _ => Err("usage: corespike inspect | attach [--idle SECONDS] | host [--save] --control FILE".into()),
        }
    };
    if let Err(e) = run() {
        eprintln!("FAILED: {e}");
        std::process::exit(1);
    }
}
