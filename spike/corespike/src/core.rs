//! Thin, checked access to steamclient64.dll from the user's own Steam install.
use crate::pe::Image;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Registry::*;

pub type Pipe = i32;
pub type User = i32;
type Obj = *mut c_void;

#[repr(C)]
pub struct CallbackMsg {
    pub user: User,
    pub id: i32,
    pub data: *const u8,
    pub len: i32,
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

pub fn steam_dir() -> Result<PathBuf, String> {
    let (k, v) = (wide("Software\\Valve\\Steam".as_ref()), wide("SteamPath".as_ref()));
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    if r != 0 {
        return Err(format!("SteamPath not in the registry (error {r})"));
    }
    let s = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]);
    Ok(PathBuf::from(s.replace('/', "\\")))
}

/// IClientEngine slots, from the public open-steamworks header: most carry no name string.
/// `Core::load` refuses a build whose table size or named anchors differ, and every interface
/// they return is checked by RTTI before use.
#[derive(Clone, Copy)]
pub enum Engine {
    CreateSteamPipe = 0,
    BReleaseSteamPipe = 1,
    CreateGlobalUser = 2,
    ConnectToGlobalUser = 3,
    ReleaseUser = 6,
    GetIClientUser = 8,
    GetIClientUtils = 14,
    GetIClientApps = 17,
    RunFrame = 19,
    GetIClientAppManager = 43,
    BShutdownIfAllPipesClosed = 49,
}

const ENGINE_SLOTS: usize = 84;
/// Engine methods that do name themselves. They bracket the fixed slots above.
const ANCHORS: &[(usize, &str)] = &[
    (2, "CSteamClient::CreateGlobalUser"),
    (19, "CSteamClient::RunFrame"),
    (32, "IsOverlayEnabled"),
    (45, "BOverlayNeedsPresent"),
    (48, "CSteamClient::FlushBeforeValidate"),
];

pub struct Iface {
    pub obj: Obj,
    pub class: String,
    pub slots: HashMap<String, usize>,
    pub total: usize,
}

impl Iface {
    /// Address of a method, or an error if this build does not have exactly one of that name.
    pub fn method(&self, name: &str) -> Result<usize, String> {
        let slot = *self.slots.get(name).ok_or_else(|| format!("{}::{name} not found in this Steam build", self.class))?;
        Ok(unsafe { *(*(self.obj as *const *const usize)).add(slot) })
    }
}

/// Call `$iface.$name(args...) -> $ret`, resolving the slot by name.
#[macro_export]
macro_rules! vcall {
    ($i:expr, $name:literal, ($($a:expr => $t:ty),*) -> $r:ty) => {
        $i.method($name).map(|f| unsafe {
            let f: unsafe extern "system" fn(*mut std::ffi::c_void $(, $t)*) -> $r = std::mem::transmute(f);
            f($i.obj $(, $a)*)
        })
    };
}

pub struct Core {
    pub image: Image,
    pub engine: Obj,
    pub dll: PathBuf,
    module: *mut c_void,
}

impl Core {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let dll = dir.join("steamclient64.dll");
        let w = wide(dll.as_os_str());
        unsafe {
            let module = LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
            if module.is_null() {
                return Err(format!("LoadLibraryEx failed: {}", GetLastError()));
            }
            let image = Image::new(module)?;
            let mut core = Core { image, engine: std::ptr::null_mut(), dll, module };
            let ci: unsafe extern "C" fn(*const c_char, *mut i32) -> Obj = std::mem::transmute(core.export("CreateInterface")?);
            let mut code = 0;
            core.engine = ci(c"CLIENTENGINE_INTERFACE_VERSION005".as_ptr(), &mut code);
            match core.image.class_name(core.engine).as_deref() {
                Some("CSteamClient") => {
                    let n = core.image.slot_count(core.engine);
                    if n != ENGINE_SLOTS {
                        return Err(format!("unknown Steam build: engine has {n} methods, expected {ENGINE_SLOTS}"));
                    }
                    match ANCHORS.iter().find(|(s, name)| !core.image.slot_mentions(core.engine, *s, name)) {
                        Some((s, name)) => Err(format!("unknown Steam build: engine slot {s} is not {name}")),
                        None => Ok(core),
                    }
                }
                other => Err(format!("unexpected engine object: {other:?} (code {code})")),
            }
        }
    }

    pub fn export(&self, name: &str) -> Result<usize, String> {
        let c = CString::new(name).unwrap();
        unsafe { GetProcAddress(self.module, c.as_ptr().cast()) }.map(|f| f as usize).ok_or(format!("export {name} missing"))
    }

    unsafe fn slot(&self, e: Engine) -> usize {
        *(*(self.engine as *const *const usize)).add(e as usize)
    }

    pub fn create_pipe(&self) -> Pipe {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj) -> Pipe>(self.slot(Engine::CreateSteamPipe))(self.engine) }
    }
    pub fn release_pipe(&self, p: Pipe) -> bool {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, Pipe) -> u8>(self.slot(Engine::BReleaseSteamPipe))(self.engine, p) != 0 }
    }
    pub fn connect_global_user(&self, p: Pipe) -> User {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, Pipe) -> User>(self.slot(Engine::ConnectToGlobalUser))(self.engine, p) }
    }
    pub fn create_global_user(&self) -> (User, Pipe) {
        let mut p = 0;
        let u = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, *mut Pipe) -> User>(self.slot(Engine::CreateGlobalUser))(self.engine, &mut p) };
        (u, p)
    }
    pub fn release_user(&self, p: Pipe, u: User) {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, Pipe, User)>(self.slot(Engine::ReleaseUser))(self.engine, p, u) }
    }

    /// The per-frame step steam.exe drives.
    pub fn run_frame(&self) {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj)>(self.slot(Engine::RunFrame))(self.engine) }
    }
    pub fn shutdown(&self) -> bool {
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj) -> u8>(self.slot(Engine::BShutdownIfAllPipesClosed))(self.engine) != 0 }
    }

    fn check(&self, obj: Obj, want: &str) -> Result<Iface, String> {
        let class = unsafe { self.image.class_name(obj) }.ok_or(format!("{want}: null or unrecognised object"))?;
        if class != format!("{want}Map") {
            return Err(format!("{want}: engine returned a {class}; refusing to call it"));
        }
        let (slots, total) = unsafe { self.image.method_slots(obj) };
        Ok(Iface { obj, class, slots, total })
    }
    pub fn iface(&self, e: Engine, want: &str, u: User, p: Pipe) -> Result<Iface, String> {
        let o = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, User, Pipe) -> Obj>(self.slot(e))(self.engine, u, p) };
        self.check(o, want)
    }
    pub fn utils(&self, p: Pipe) -> Result<Iface, String> {
        let o = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(Obj, Pipe) -> Obj>(self.slot(Engine::GetIClientUtils))(self.engine, p) };
        self.check(o, "IClientUtils")
    }

    /// Drain queued callbacks. Payloads can hold private data: callers must never print them.
    pub fn pump(&self, p: Pipe, mut on: impl FnMut(i32, &[u8])) -> Result<usize, String> {
        let get: unsafe extern "C" fn(Pipe, *mut CallbackMsg) -> u8 = unsafe { std::mem::transmute(self.export("Steam_BGetCallback")?) };
        let free: unsafe extern "C" fn(Pipe) = unsafe { std::mem::transmute(self.export("Steam_FreeLastCallback")?) };
        let mut n = 0;
        loop {
            let mut m = CallbackMsg { user: 0, id: 0, data: std::ptr::null(), len: 0 };
            if unsafe { get(p, &mut m) } == 0 {
                return Ok(n);
            }
            let data = if m.data.is_null() || m.len <= 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(m.data, m.len as usize) } };
            on(m.id, data);
            unsafe { free(p) };
            n += 1;
        }
    }
}
