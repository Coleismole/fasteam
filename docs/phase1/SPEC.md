# fasteam Phase 1 spec: skeleton with an always-loaded core

Status: final. Where this spec and a design proposal differ, this spec wins. "Must" is testable.

Facts marked **[V]** were checked on the owner's PC while writing this spec, using a scratch program that never touched Steam. Facts marked **[P]** come from the Phase 0 report or the design prototypes. Everything else is a design choice.

## 1. Scope

**In:** workspace, host process with tray and core thread, UI process with a status and About page, IPC, logging, real and mock core, benchmark gate, CI that produces a signed-ready zip.

**Out:** sign-in, library, downloads, installing, launching, autostart, installer, GitHub releases, provenance attestation, crash dumps, supervisor process, secret-holding types. No API, message, menu item or string for launching a game may exist.

**Consequence:** the Phase 1 core is always signed out. "Friends stay live" becomes real when sign-in lands. Phase 1 only keeps the core loaded and pumped.

**Audience:** Phase 1 builds are for development only and are not given to users. A signed-out core publishes itself as the running Steam, so a game started from its own shortcut may find it and fail to start.

**Live-run rule:** starting `fasteam.exe` without `--mock` may load Valve's core. Only the attended runs in 11.6 may do that, never an automated test, a build step or a developer's quick check. The one exception is the CI-only `no-steam` mode, on a machine without Steam.

## 2. Files and owners

Edit only your own files. If you need a contract change, ask the owner of that file.

| Owner | Files |
|---|---|
| **1 shared** | `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/config.toml`, `crates/ipc/**`, `crates/log/**` |
| **2 core** | `crates/core/**` |
| **3 apps** | `crates/host/**`, `crates/ui/**` |
| **4 bench and CI** | `crates/bench/**`, `.github/workflows/ci.yml`, `tools/sign.ps1`, `tools/package.ps1`, `tools/check-repo.ps1`, `README.md` |

- `spike/**`, `docs/phase0/**` and the existing `tools/*` files are frozen evidence. Copy from the spike, never edit it.
- Owner 1 lands the root files first, plus the crate manifests of section 3 with empty `lib.rs`/`main.rs`, so everybody can build. After that each owner owns their crate's manifest.
- Only owner 1 commits `Cargo.lock`. Others leave it uncommitted and report new dependencies. None beyond section 3 are expected.

## 3. Workspace

Root `Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = ["crates/*"]
exclude = ["spike"]

[workspace.package]
version = "0.1.0"
edition = "2021"
publish = false

[workspace.dependencies]
fasteam-ipc = { path = "crates/ipc" }
fasteam-log = { path = "crates/log" }
fasteam-core = { path = "crates/core" }
windows-sys = "0.61"
embed-resource = "3.0"

[workspace.lints.clippy]
print_stdout = "deny"
print_stderr = "deny"
dbg_macro = "deny"

[profile.release]
opt-level = "s"
lto = "thin"
codegen-units = 1
panic = "abort"
strip = true
trim-paths = "all"
```

`rust-toolchain.toml`: channel `1.101.0`, components `rustfmt`, `clippy`.

`.cargo/config.toml`:
```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```
Never set the `RUSTFLAGS` environment variable in CI: it would override this file.

| Dir | Package | Output | Dependencies |
|---|---|---|---|
| `crates/ipc` | `fasteam-ipc` | lib `fasteam_ipc` | none |
| `crates/log` | `fasteam-log` | lib `fasteam_log` | none |
| `crates/core` | `fasteam-core` | lib `fasteam_core` | `fasteam-ipc`, `windows-sys` |
| `crates/host` | `fasteam` | bin `fasteam.exe` | ipc, log, core, `windows-sys`; build: `embed-resource` |
| `crates/ui` | `fasteam-ui` | bin `fasteam-ui.exe` | ipc, log, `slint`; build: `embed-resource` |
| `crates/bench` | `fasteam-bench` | bin `fasteam-bench.exe`, never shipped | ipc, `windows-sys` |

- Slint line, exactly: `slint = { version = "=1.19.1", default-features = false, features = ["std", "compat-1-2", "backend-winit", "renderer-software", "accessibility"] }`.
- All crates use `[lints] workspace = true`. `fasteam-bench` has `#![allow(clippy::print_stdout, clippy::print_stderr)]`.
- `fasteam-ipc` and `fasteam-log` have `#![forbid(unsafe_code)]`.
- UI must not reach `fasteam-core`. Host must not reach `slint`. `check-repo.ps1` enforces both.

**Why these choices**
- *Core depends on ipc:* it reuses the small enums instead of converting between two copies.
- *No shared Win32 crate:* it would be a fifth owner's bottleneck. Each crate wraps the few calls it needs.
- *Edition 2021:* the spike code ports without new `unsafe` lints.
- *Thin LTO:* relinks took 38 s against 85 s [P], for about 1 MB of size.
- *Trimmed paths:* panic locations of dependencies otherwise hold the Windows user name of whoever built the program.
- *`panic = "abort"`:* continuing after a panic beside live Valve code is not safer. Revisit before launching is offered.

## 4. `fasteam-ipc` (owner 1)

### 4.1 Types
All enums derive `Debug, Clone, Copy, PartialEq, Eq` and provide `pub const fn code(self) -> &'static str` (kebab-case variant name, except where given) and `pub const fn from_u8(v: u8) -> Option<Self>`.

```rust
#[repr(u8)] pub enum CoreState  { Starting = 0, Ready = 1, Stopping = 2, Parked = 3 }
#[repr(u8)] pub enum ParkReason { None = 0, StockSteam = 1, NoInstall = 2, Refused = 3, Failed = 4, Busy = 5 }
#[repr(u8)] pub enum Trust      { Unknown = 0, Tested = 1, Compatible = 2 }
#[repr(u8)] pub enum Logon      { Out = 0, Connecting = 1, In = 2 }
#[repr(u8)] pub enum Denial     { GamesRunning = 0, NotNow = 1 }
#[repr(u8)] pub enum ByeReason  { Quit = 0, Restarting = 1 }

impl ParkReason { pub fn from_code(s: &str) -> Option<Self>; }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub state: CoreState, pub park: ParkReason, pub detail: u16,
    pub trust: Trust, pub logon: Logon, pub games: u16,
}
impl Snapshot {
    pub const START: Snapshot; // Starting, None, 0, Unknown, Out, 0
    pub fn to_bytes(self) -> [u8; 8];
    pub fn from_bytes(b: [u8; 8]) -> Option<Self>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMsg {
    Hello { proto: u16, build: u64, mock: bool },
    State(Snapshot),
    Focus,
    Denied(Denial),
    Bye(ByeReason),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiMsg { Hello { proto: u16, build: u64 }, Resume, Quit }

pub const PROTO: u16 = 1;
/// const FNV-1a 64 of CARGO_PKG_VERSION, "|", option_env!("FASTEAM_BUILD") or "local"
pub const BUILD_ID: u64;
pub const MAX_BODY: usize = 4096;
```

### 4.2 Wire format
Little-endian. 4-byte header, then body.
```
0  u16  body length, 0..=4096
2  u8   kind
3  u8   must be 0
4  ..   body, exact length per kind
```
| Kind | Message | Body |
|---|---|---|
| 0x01 | `HostMsg::Hello` | proto u16, build u64, mock u8 (0/1) = 11 |
| 0x02 | `HostMsg::State` | state, park, detail u16, trust, logon, games u16 = 8 |
| 0x03 | `HostMsg::Focus` | 0 |
| 0x04 | `HostMsg::Denied` | u8 = 1 |
| 0x05 | `HostMsg::Bye` | u8 = 1 |
| 0x81 | `UiMsg::Hello` | proto u16, build u64 = 10 |
| 0x82 | `UiMsg::Resume` | 0 |
| 0x83 | `UiMsg::Quit` | 0 |

Golden vectors:
- `Hello{1, 0x1122334455667788, true}` = `0B 00 01 00 01 00 88 77 66 55 44 33 22 11 01`
- `State{Parked, Refused, 0x0102, Unknown, Out, 0}` = `08 00 02 00 03 03 02 01 00 00 00 00`

```rust
pub enum ReadError { Io(std::io::Error), Protocol }
pub fn write_host<W: Write>(w: &mut W, m: &HostMsg) -> io::Result<()>; // one write_all, then flush
pub fn write_ui<W: Write>(w: &mut W, m: &UiMsg) -> io::Result<()>;
/// Ok(None) only on EOF at a frame boundary. EOF inside a frame is Protocol.
pub fn read_host<R: Read>(r: &mut R) -> Result<Option<HostMsg>, ReadError>;
pub fn read_ui<R: Read>(r: &mut R) -> Result<Option<UiMsg>, ReadError>;
```
Bad length, kind, enum value, bool or non-zero byte 3 is `Protocol`. The length is checked before reading the body, into a fixed stack buffer. There is no resync: the caller closes the link.

*Why hand-written:* eight tiny messages do not justify serde or postcard. *Why no sequence or reply ids:* the pipe is ordered and reliable, and no command needs matching.

### 4.3 `pub mod control`: names shared with the bench
`instance` is `None` for the real product and `Some("mock-<id>")` for a mock.
```rust
pub fn window_class(instance: Option<&str>) -> String; // "fasteam.host" or "fasteam.host.mock-<id>"
pub fn host_mutex(instance: Option<&str>) -> String;   // "Local\\fasteam-host" or "Local\\fasteam-host-mock-<id>"
pub fn successor_event(instance: Option<&str>) -> String; // "Local\\fasteam-successor" or "...-mock-<id>"
pub const MSG_SHOW: &str  = "fasteam.show";   // all three via RegisterWindowMessageW
pub const MSG_QUIT: &str  = "fasteam.quit";
pub const MSG_QUERY: &str = "fasteam.query";
pub const QUERY_WAKES: usize = 0;     // result = (fs-main wait returns as u32) << 32 | fs-core wait returns
pub const QUERY_SNAPSHOT: usize = 1;  // result = u64::from_le_bytes(snapshot.to_bytes())
```
`fasteam.query` is read-only, costs nothing at idle, and carries no private data.

## 5. `fasteam-log` (owner 1)

```rust
pub enum Proc { Host, Ui }
pub enum Level { Info, Warn, Error }
/// Opens the file and installs the panic hook. False if logging is off; the app must continue.
pub fn init(proc: Proc, instance: Option<&str>) -> bool;
pub fn log_dir(instance: Option<&str>) -> Option<PathBuf>;

pub trait LogValue: sealed::Sealed { /* hidden writer method */ }
// implemented only for bool and:
pub struct Count(pub u32); pub struct Ms(pub u32); pub struct Os(pub u32); // Win32 error
pub struct EResult(pub i32); pub struct Pid(pub u32); pub struct Code(pub &'static str);

log!(Info, "core.ready", ms = Ms(312), trust = Code(t.code()));
```
- The event name is a literal, checked at compile time against `[a-z0-9_.]{1,40}`. Keys are identifiers.
- No impl for `&str`, `String`, `Path`, any bare integer or `io::Error`. SteamIDs, app ids and paths therefore do not compile.
- `Code` takes `&'static str`, so runtime text cannot enter without a deliberate leak. Never log app ids, game counts tied to a user, callback payloads or registry values.
- **Line:** `2026-12-29T14:03:07.123Z INFO core.ready ms=312 trust=tested`, UTC, `\n`.
- **Files:** `%LOCALAPPDATA%\fasteam\logs\host.log` and `ui.log`. With an instance: `%LOCALAPPDATA%\fasteam\<instance>\logs\`.
- **Rotation:** before a write that would pass 512 KiB, rename to `.1`, replacing it. At most 1 MiB per process.
- One `write` per line under a mutex. No thread, buffer, timer or heartbeat. Write errors are ignored.
- **Panic hook:** logs `panic` with the **base name** of the source file and the line, never the message or full path. Dependency paths contain the Windows user name.

*Why not a closed event enum:* every new event would force all teams to edit this crate.

## 6. `fasteam-core` (owner 2)

Files: `lib.rs` (public API), `real.rs`, `pe.rs`, `builds.rs`, `mock.rs`, `active_process.rs`, `stock.rs`. This crate does no logging. Only `real.rs`, `pe.rs` and `builds.rs` know Valve method names.

### 6.1 Public API
```rust
pub enum Mode { Real, Mock(MockSpec) }
impl Mode { pub fn instance(&self) -> Option<String>; } // None | Some("mock-<id>")

#[derive(Clone)] pub struct MockSpec { /* fields of 6.6, all pub */ }
impl MockSpec { pub fn parse(s: &str) -> Result<Self, ()>; }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Refusal { NotX64 = 1, NoExport = 2, EngineClass = 3, EngineSlots = 4, Anchor = 5,
                   IfaceClass = 6, MethodMissing = 7, NoUser = 8 }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreError { NoInstall, StockRunning, Busy, Refused(Refusal), Os { op: &'static str, code: u32 } }
impl CoreError {
    pub fn park(self) -> ParkReason;   // Os -> Failed, others by name
    pub fn detail(self) -> u16;        // Refusal number, or the low 16 bits of the OS code, else 0
}
/// dirty = Valve's DLL is mapped in this process, so this process must not try again.
pub struct OpenError { pub error: CoreError, pub dirty: bool }

pub enum CoreEvent { Connected, ConnectFailed(i32), Disconnected(i32), Logon(Logon) }
pub struct CloseReport { pub pipe_released: bool, pub shut_down: bool, pub user_restored: bool }

/// Created, used and closed on one thread. Implementations must be !Send.
pub trait Core {
    fn trust(&self) -> Trust;
    /// One RunFrame plus all queued callbacks. Payloads never leave this call.
    fn step(&mut self, on: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError>;
    fn games_running(&mut self) -> Result<u32, CoreError>;
    fn begin_log_off(&mut self) -> Result<(), CoreError>;
    /// Release user and pipe, shut down, repair the registry, release the install mutex.
    fn close(self: Box<Self>) -> CloseReport;
}

/// Where Steam is and how it is recognised. No Debug: it holds a path.
#[derive(Clone)] pub struct Site { /* private */ }
impl Site {
    pub fn new(mode: &Mode) -> Result<Site, CoreError>; // NoInstall if SteamPath or steamclient64.dll is missing
    pub fn repair_stale(&self) -> bool;                 // see 6.4
}
pub fn open(site: &Site, mode: &Mode) -> Result<Box<dyn Core>, OpenError>;

/// Cheap process check for the core tick.
pub struct ProcessWatch { /* private */ }
impl ProcessWatch { pub fn new(site: &Site) -> Self; pub fn poll(&mut self) -> bool; }

/// Registry notification on ActiveProcess.
pub struct KeyWatch { /* private */ }
impl KeyWatch {
    pub fn new(site: &Site) -> Result<Self, CoreError>;
    pub fn handle(&self) -> windows_sys::Win32::Foundation::HANDLE; // auto-reset event
    /// Re-arms FIRST, then reads. True if pid is not 0, not ours, and that process is alive.
    pub fn check(&mut self) -> bool;
}
```

### 6.2 `open` order (real)
1. Take `Global\fasteam-core-<16 hex of FNV-1a 64 over the canonical, lower-cased install path>`. Already owned or `ERROR_ACCESS_DENIED` gives `Busy`. An abandoned mutex counts as acquired.
2. Full process scan for `steam.exe` or `steamwebhelper.exe` in any session: `StockRunning`.
3. Save the ActiveProcess values. Point `STD_OUTPUT` and `STD_ERROR` at `NUL`, because the core prints launched game paths. Set the current directory to the Steam folder.
4. `LoadLibraryExW(absolute path, LOAD_WITH_ALTERED_SEARCH_PATH)`. From here every error is `dirty`.
5. Spike checks before any engine call: x64 image, `CreateInterface`, RTTI class `CSteamClient`, 84 slots, the five anchors.
6. Second process scan. If found: `StockRunning`, dirty, and no user was ever created.
7. `CreateGlobalUser`, then `IClientUser` with class `IClientUserMap`. Resolve `GetLogonState`, `LogOff`, `NumGamesRunning` and the exports `Steam_BGetCallback`, `Steam_FreeLastCallback` **once** into function pointers, then drop the name maps.
8. If step 7 fails, `open` itself releases user and pipe, shuts down and repairs the registry before returning.

The DLL is never freed. Logon mapping: 0 = `Out`, 4 = `In`, anything else = `Connecting`. Callbacks 101, 102 and 103 map to `Connected`, `ConnectFailed` and `Disconnected`; the EResult is the first i32 of 102 and 103.

### 6.3 Unknown builds
`builds.rs` holds `TESTED: &[(u32 /*TimeDateStamp*/, u32 /*SizeOfImage*/)]`, read from the mapped image headers. First entry: `(0x6B29A23C, 0x01CA6000)`, which is version 11.36.18.21 **[V]**.
- Listed: `Trust::Tested`. Not listed but all checks pass: `Trust::Compatible`. Any failed check: `Refused`.
- Phase 1 runs in both `Tested` and `Compatible`. There is no override switch.
- **Rule for later phases:** every state-changing call (launch, install, cloud) requires `Tested`.

*Why not refuse all unlisted builds:* Phase 1 uses five engine and user calls that take no complex parameters, and a strict list would lock users out at every Steam update. A method that keeps its name but changes parameters stays undetectable.

*Why no signature check now:* stock Steam has the same exposure and Phase 1 holds no secret. Decide it before sign-in.

### 6.4 ActiveProcess rules
Values: `pid`, `ActiveUser`, `SteamClientDll`, `SteamClientDll64`, `Universe`. `ActiveUser` is an account id: keep it in RAM only, never in logs, errors or files.

`repair_stale`: if `pid` is not 0 and is not a live process with a stock image name, write `pid = 0` and `ActiveUser = 0`. If the process cannot be opened because of access rights, leave it alone.

`close` reads the key **before** releasing the user and **after** shutdown, then applies this pure, table-tested function:

| After shutdown | Action |
|---|---|
| `pid` is 0 or ours, no stock Steam running | Restore the three saved values (delete those that did not exist); `pid = 0`, `ActiveUser = 0` |
| `pid` is 0 or ours, stock Steam running | Only `pid = 0`, `ActiveUser = 0` |
| `pid` foreign and alive; `before` had the same pid and `ActiveUser != 0`; now 0 | Write back only that `ActiveUser` (closes the Phase 0 gap); `user_restored = true` |
| `pid` foreign, anything else | Write nothing |

Re-read `pid` directly before each write. A race of microseconds remains and is accepted.

### 6.5 Stock detection
- `ProcessWatch::poll`: `K32EnumProcesses`, compare with the previous pid set, open only new pids with `PROCESS_QUERY_LIMITED_INFORMATION` and compare the base name with `steam.exe`. About 0.05 ms per call [P]. If a new pid cannot be opened, do one Toolhelp snapshot in that poll. Toolhelp costs about 6.5 ms [P], so it must not run on every tick.
- Any session and any path counts. A false match only parks us, which is the safe direction.
- `KeyWatch`: `RegNotifyChangeKeyValue(LAST_SET)` on the ActiveProcess key only.

### 6.6 Mock
Shipped inside `fasteam.exe` so CI measures the exact release bytes. It must never open a `Software\Valve` key, load a Valve file or react to the real `steam.exe`.

`--mock=<spec>`, comma-separated `key=value`; an unknown key is a parse error:

| Key | Default | Effect |
|---|---|---|
| `id` | required, `[a-z0-9]{1,24}` | Isolates window, mutexes, logs and registry |
| `open_ms` | 300 | Delay in `open` |
| `refuse` | 0 | `Refusal` number returned by `open`, with `dirty = true` |
| `games` | 0 | Value of `games_running` |
| `step_hang_after` | off | Step number that never returns |
| `close_hang` | 0 | 1 = `close` never returns |
| `ballast_mb` | 0 | Allocate and touch memory |
| `spin_pct` | 0 | Busy thread at N% of one core |
| `tick_ms` | off | Overrides the host idle tick |
| `stock` | `fasteam-fake-steam.exe` | Image name treated as stock Steam, at start and in the watch |

- Registry key: `HKCU\Software\fasteam-mock\<id>\ActiveProcess`, created by `Site::new`. `open` writes our pid. `close` zeroes `ActiveUser` first, copying the real core's habit, then runs the normal repair.
- Install mutex: `Global\fasteam-core-mock-<id>`.

## 7. `fasteam.exe` (owner 3)

Files: `main.rs`, `args.rs`, `tray.rs`, `core_thread.rs`, `ui_link.rs`, `spawn.rs`, `build.rs`, `app.rc`, `app.manifest`, `app.ico` (own artwork, nothing resembling Valve's logo). Product name and tray text come from one constant.

### 7.1 Command line and exit codes
| Flag | Meaning |
|---|---|
| none | Start and open the window |
| `--tray` | Start without a window |
| `--quit` | Ask the running instance to quit, wait up to 15 s for its process |
| `--parked=<ParkReason code>[:<detail u16>]` | Internal: start without opening the core |
| `--mock=<spec>` | Mock core. Combines with all of the above |
| `--version` | Exit 0 at once, no side effects. Used by the signing test |

| Exit | Meaning |
|---|---|
| 0 | Normal end, second start handed over, or `--quit` succeeded or found nothing running |
| 1 | Startup failure, or teardown had to be cut off |
| 2 | Bad arguments |
| 3 | `--quit`: still running after 15 s, for example because a game runs |

### 7.2 Threads
| Thread | Lifetime | Waits on |
|---|---|---|
| `fs-main` | always | `MsgWaitForMultipleObjectsEx([ui process?, key event?], INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)` |
| `fs-core` | always | `WaitForMultipleObjects([command event], tick)`; `INFINITE` when parked |
| `fs-ui-rx`, `fs-ui-tx` | only while a UI exists | blocking pipe I/O |

- `std::thread::Builder::name` sets the name the bench reads **[V]**. Set `fs-main` explicitly with `SetThreadDescription`.
- `fs-main` and `fs-core` each increment a static `AtomicU32` every time their wait returns.
- main to core: `AtomicU32` bits `RESUME=1, QUIT=2, TAKEOVER=4, FORCE_QUIT=8` plus the event.
- core to main: `Mutex<Snapshot>` plus `PostMessageW(WM_APP+1, what)`: 0 = snapshot changed, 1 = quit denied, 2 = finished.
- `fs-core` must never use `SendMessage`, because main may be waiting for it.

### 7.3 Tick
| Situation | Interval |
|---|---|
| Idle, window open or not | **1100 ms** |
| After `open`, until `Connected` or `ConnectFailed`, at most 10 s; and while logging off | 50 ms |
| Parked | none |

*Why 1100:* 1000 ms gave 1.03 switches/s [P], over the limit. 1100 ms gave 0.86/s **[V]**. 1200 ms moves further from the 1 s that Phase 0 proved. The real core at 1100 ms still needs the local check in 11.6.

Each tick: `ProcessWatch::poll()` first. If true, start takeover and skip the step. Otherwise `step`.

### 7.4 Startup
1. Parse arguments, init log, `WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP)`.
2. Take `control::host_mutex`. If owned: find the window by class. If found, `AllowSetForegroundWindow` for its process, post `fasteam.show` or `fasteam.quit`, and exit. If there is no window, or a start finds a host that is ending (`QUERY_SNAPSHOT` says `Stopping` with no game, or gets no answer), keep looking for up to 15 s, longer than the watchdog of the old host, then exit 1. A start is so never lost to a host that is going away. An abandoned mutex counts as acquired. `--quit` with nothing running exits 0.
3. Create a hidden **top-level** window. Message-only windows miss the `TaskbarCreated` broadcast.
4. Add the tray icon by window and id. Failure is logged as `Warn`; retry on `TaskbarCreated`.
5. Start `fs-core`: `Site::new`, `repair_stale`, then `open` unless `--parked`. Main creates the `KeyWatch` before `open` and drops it when parked. If `KeyWatch::new` fails, log it and rely on `ProcessWatch`.
6. Open the UI unless `--tray`.

**Rule:** a process that has mapped Valve's DLL never opens a core again and never goes back to parked. It relaunches itself (7.7). A clean failure (`dirty == false`) becomes `Parked` in place.

### 7.5 Tray
- Left click: open the UI or send `Focus`. Menu: Open, Resume (only when parked), Quit. Tooltip: name, state, and `TEST MODE` for a mock.
- `WM_CLOSE` on the hidden window is treated as Quit.
- While the menu is open, its modal loop does not serve our handles. Posted messages and timers still arrive, so detection by `fs-core` keeps working.

### 7.6 Quit and takeover, on `fs-core`
**Quit**
1. `games_running()` above 0 or `Err`: deny. Main shows a balloon and sends `Denied(GamesRunning)`.
2. State `Stopping`. If logon is not `Out`: `begin_log_off`, step at 50 ms until `Out`, at most 5 s.
3. `close()`, finished.

If the core has not answered a Quit within 10 s (neither denied nor `Stopping`), main shows a balloon: the core is not responding, choose Quit again to force it, a running game may stop working. Only that second, explicit Quit ends the process, through the watchdog path. Main never kills an unanswered core by itself.

**Takeover** (from `ProcessWatch`, or main's `KeyWatch::check()` through `TAKEOVER`)
1. State `Stopping`. Log off as above, at most 2 s; skipped when signed out.
2. While `games_running()` returns `Ok(n > 0)`: publish `games` and keep stepping at 1100 ms. `Err` counts as 0 here, since two live cores is worse.
3. `close()`, then finished with `Parked(StockSteam)`.

**Watchdog on main:** when the state becomes `Stopping`, or when main itself sends `TAKEOVER`, arm one `SetTimer`: 5 s for takeover, 10 s for quit. Cancel it while the snapshot says `games > 0`; re-arm at 0. On expiry: remove the icon, relaunch parked (takeover only), `TerminateProcess(self, 1)`. The next start repairs the registry.

**`WM_ENDSESSION`:** set `FORCE_QUIT` (no game check, log-off at most 2 s) and wait up to 4 s for `fs-core`.

**A `step` error** outside quit or takeover: finish like a takeover, but park as `Failed`.

### 7.7 End of process and relaunch
After "finished": send `Bye`, give the UI 2 s, then terminate it; remove the icon; take any Quit still in the queue, which cancels a parked successor; destroy the window; release the host mutex. If parking is needed, start our own exe with `--parked=<code>:<detail>`, the same `--mock`, and `--tray` if no UI was open. Then exit normally.

- **No gap for `--quit`:** before it releases the mutex, a parking host creates the event `control::successor_event` and then duplicates its handle into the successor, which holds it until it ends. A `--quit` that gets the mutex, or sees the old host end, while the event exists keeps looking and asks the successor.
- Relaunch uses `CreateProcessW` with `bInheritHandles = FALSE`, so no Valve handle leaks out, and our own folder as current directory.
- A parked process has never loaded the DLL, does not poll, and never resumes by itself. Steam restarts itself during updates, so only the user's Resume starts the core again. Resume checks for stock Steam as part of `open`.

*Why no supervisor process:* it costs about 0.7 MB private and 1.0 MB committed all the time [P]. Relaunch plus `repair_stale` covers the same cases except an unattended crash, where the icon disappears until the next start.

### 7.8 UI link
- Two `std::io::pipe()` pairs as the child's stdin and stdout. They are non-inheritable by default **[V]**. Mark the two child ends inheritable just before the spawn and drop them right after.
- `CreateProcessW` with the absolute path of `fasteam-ui.exe` beside our exe, our folder as current directory, `STARTF_USESTDHANDLES`, stderr null, and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` holding exactly those two handles. Probed end to end **[V]**.
- Do not use `std::process::Command` here: it has no handle list, and Valve's inheritable handles could leak into the UI.
- **The process handle, not EOF, decides that the UI is gone.** A Valve helper started in the same instant could hold a pipe end. After exit call `CancelSynchronousIo` on `fs-ui-rx`.
- Host sends `Hello`, then expects `UiMsg::Hello` within 10 s (one-shot timer). Different `proto` or `build`, or no answer: terminate the UI and show the balloon "Program files do not match". Then send `State`, and again on every change.
- Outgoing: `sync_channel(16)` with `try_send`. Full means the UI hangs: terminate it. Incoming: `sync_channel(16)`; when full, the reader blocks. `fs-core` never touches the link.
- A protocol error terminates the UI. A UI crash is logged with its exit code. No automatic respawn.
- `Resume` when not parked gets `Denied(NotNow)`.

*Why anonymous pipes over a named pipe:* there is no name to squat, no ACL and no handshake secret, and the code is mostly std. Same-user malware can already inject into us, so neither choice stops it.

## 8. `fasteam-ui.exe` (owner 3)

Files: `main.rs`, `build.rs`, `app.rc`, `app.manifest`. Inline `slint!` UI. No hand-written `unsafe`.

- Command line: `--link [--instance=<name>]`. Without `--link`: start `fasteam.exe` from our own folder and exit 0.
- Exit codes: 0 closed or `Bye`, 2 bad arguments, 4 protocol or build mismatch.
- The reader thread `fs-win-rx` reads stdin and posts through `slint::invoke_from_event_loop`. Writes go directly to locked stdout from the UI thread. Nothing else may print.
- Closing the window ends the process. EOF without `Bye`: show "The core has stopped" with a Restart button, which starts `fasteam.exe` and exits.
- **Window:** 480 x 320, tabs **Status** and **About** always visible. Text is English, in one table.
  - Status: one state line, one detail line, `Resume` (only when parked), `Quit`. `TEST MODE` banner when `mock`.
  - About: name, version, "Unofficial. Not affiliated with or endorsed by Valve.", and Slint's `AboutSlint` widget. Condition 2(a) of its royalty-free licence 2.0 requires that widget on an About screen reachable from the top-level menu **[V]**.
- No timers and no animation at idle.

| State | Text |
|---|---|
| Starting | Starting Steam core |
| Ready | Steam core running, not signed in |
| Stopping, games > 0 | Waiting for a running game to close |
| Stopping | Closing Steam core |
| Parked StockSteam | Paused because Steam was opened. Close Steam, then choose Resume |
| Parked NoInstall | Steam is not installed for this user |
| Parked Refused | This Steam version is not supported (code N) |
| Parked Busy | Another user or program is using this Steam install |
| Parked Failed | The core could not start (code N) |

**Both exes:** `build.rs` embeds icon (id 1), VERSIONINFO (0.1.0.0, "unofficial") and a manifest (`asInvoker`, PerMonitorV2, UTF-8, supportedOS 10), and prints `cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800`, so our static imports resolve from System32 only. `#![windows_subsystem = "windows"]`.

## 9. Benchmark `fasteam-bench.exe` (owner 4)

Files: `main.rs`, `budgets.rs`, `sample.rs`, `scenario.rs`, `pe.rs`.

```
fasteam-bench run --dir <folder> --core mock|real [--mock-extra <k=v,..>] [--expect-fail private|commit|cpu|wakes] [--json <file>]
fasteam-bench no-steam --dir <folder>
fasteam-bench pe <exe>...
```
Exit codes: **0** pass, **1** over budget (or `pe` rule broken), **2** invalid measurement or usage. CI fails on 1 and 2. With `--expect-fail`: 0 if that metric is among the failures, 1 if not.

### 9.1 Measuring
Start `fasteam.exe` suspended, assign it to a job object, resume. The job catches children and relaunches. Mock jobs use kill-on-close; real jobs must not.

One `NtQuerySystemInformation(5)` buffer per sample, 1 Hz, summed over the job's pids. In real mode also add `SteamService.exe` if it was not running at the start.

| Metric | Source (x64 offsets) |
|---|---|
| Private working set | process +8, u64 **[V]** |
| Committed | process +200, u64 **[V]** |
| CPU, % of one core | process +24 `CycleTime` delta over the TSC rate calibrated against QPC. Also report kernel (+48) plus user (+40) time |
| Thread switches | threads start at +256, 80 bytes each: pid +40, tid +48, `ContextSwitches` u32 +64 **[V]** |
| Loop counter | `SendMessageTimeoutW(fasteam.query, QUERY_WAKES)` at both ends of the window, minus 1 on main for the query itself |

- Other offsets: next entry +0 u32, thread count +4 u32, pid +80 u64.
- "Our threads" are those whose `GetThreadDescription` starts with `fs-`. If `fs-main` or `fs-core` is missing: exit 2.
- At start, compare private and commit of `fasteam.exe` with `PROCESS_MEMORY_COUNTERS_EX2`. More than 5% apart: exit 2.
- Handle u32 counter wrap and reused thread ids as `tools/measure.ps1` does.
- Before each window `QUERY_SNAPSHOT` must say `Ready`, otherwise exit 2. Any process of ours ending inside a window: exit 2.

### 9.2 Scenarios, in one host lifetime
1. `tray`: start with `--tray`.
2. `ui-open`: run `fasteam.exe` again, wait for the window, do not touch it.
3. `ui-closed`: close with `WM_CLOSE`, repeat open and close 10 times, measure with it closed. The UI process must exit within 3 s each time.

End with `fasteam.exe --quit`, which must return 0.

| | Settle | Windows |
|---|---|---|
| mock | 10 s before each scenario | 3 x 20 s |
| mock with `--expect-fail` | 5 s, `tray` only | 1 x 20 s |
| real | 300 s before `tray`, 30 s before the others | `tray` 1 x 300 s, others 1 x 60 s |

RAM and commit: the **highest** sample. CPU and wakes: the **lowest** window, because runner noise only adds. All windows are in the output. No other retry.

### 9.3 Budgets (`budgets.rs`; 1 MB = 1,048,576 bytes)
| Scenario | Private | Commit | CPU | Our wakes/s |
|---|---|---|---|---|
| mock `tray` | 5 MB | 8 MB | 0.10% | 1.0 loop counter; 5.0 thread switches, all threads |
| mock `ui-open` | 20 MB | 28 MB | 0.20% | reported |
| mock `ui-closed` | 6 MB | 9 MB | 0.10% | 1.0 loop counter; 5.0 thread switches, all threads |
| real `tray` | 100 MB | 150 MB | under 0.5% | 1.0, loop counter only |
| real `ui-open`, `ui-closed` | 100 MB | 150 MB | reported | reported |

- *Why two wake limits (changed after integration):* the budget is about our own wakeups. The loop counter measures exactly those (0.90/s). Thread switches also count Windows interrupting a thread that is already awake: 1.00 to 1.50/s on the same files, with no extra wakeup, so a 1.0 limit on them failed at random. The 5.0 limit stays as a guard against a thread or timer that the loop counter does not see. It counts every thread of our processes, because such a thread may have no `fs-` name; with the mock core all of them are ours. The switches of the named threads alone are held to the same limit. All values are always reported.
- *Why the real wake gate uses only the loop counter:* `fs-core` also blocks inside Valve's code, and those switches are not ours. They are reported.
- A unit test asserts every mock budget plus Valve's 40.6 and 97.7 MB stays within 100 and 150 MB. That is a projection. CI output must never present it as a measurement of the product.
- The mock limits are estimates from a 1.0 / 1.4 MB prototype and a 5.1 / 5.8 MB Slint window [P]. After the first green CI run owner 4 sets them once to measured + 20%. Later increases need a reviewed reason.

### 9.4 Other modes
- `real` refuses with exit 2 if `steam.exe`, `cargo.exe`, `rustc.exe` or `link.exe` runs. It never closes Steam. It exits 2 if `steam.exe` appears during a window.
- `no-steam`: exit 2 if `HKCU\Software\Valve\Steam` has a `SteamPath`. Otherwise start the shipped `fasteam.exe --tray` without a mock, expect `Parked/NoInstall` within 10 s, quit it, expect 0. CI only.
- `pe`: x64; GUI subsystem; ASLR, high-entropy VA and DEP set; load-config `DependentLoadFlags` (+0x4E) equals 0x800; every import exists in System32 or is an `api-ms-`/`ext-ms-` set; no `vcruntime*`, `msvcp*` or Valve file; none of the strings `EmptyWorkingSet`, `SetProcessWorkingSetSize`, `LaunchApp`.
- JSON: `tool_version`, `commit`, `windows_build`, `core`, `trust`, and per scenario `private_mb`, `commit_mb`, `cpu_pct_cycles`, `cpu_pct_times`, `wakes_threads` (named threads), `switches_all` (every thread), `wakes_loop`, `windows[]`, `limits`, `failed[]`. No paths, pids or user names.

## 10. CI and packaging (owner 4)

`.github/workflows/ci.yml`: push to `main` and `phase-*`, and pull requests. `runs-on: windows-2025`, `permissions: contents: read`, cancel superseded runs, no secrets, `--locked` everywhere. No `continue-on-error`. Actions pinned **[V]**:
- `actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1` (v7.0.1)
- `actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9` (v6.1.0): cargo registry and `target`, keyed on `Cargo.lock` and `rust-toolchain.toml`
- `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9` (v7.0.2)

**Job `check`** (15 min limit): `cargo fmt --all --check`; `cargo clippy --locked --workspace --all-targets -- -D warnings`; `cargo build --locked --workspace`; `cargo test --locked --workspace`; `tools/check-repo.ps1`. The build comes first because host tests need `fasteam-ui.exe` beside `fasteam.exe`.

**Job `release`** (25 min limit), one job so the tested bytes are the shipped bytes:
1. `cargo build --release --locked -p fasteam -p fasteam-ui -p fasteam-bench` with `FASTEAM_BUILD=${{ github.sha }}`.
2. `tools/sign.ps1` on both exes.
3. `tools/package.ps1`, then unpack the zip to a clean folder. All later steps use that folder.
4. `fasteam-bench pe`, then `no-steam`, then `run --core mock --json`.
5. Must-fail runs: `ballast_mb=64` with `--expect-fail private`, `spin_pct=5` with `cpu`, `tick_ms=50` with `wakes`.
6. Signing rehearsal: make a self-signed code-signing certificate, sign **copies** of both exes with the same `sign.ps1`, check the signer thumbprint, run the host copy with `--version` (exit 0), delete the copies and the certificate.
7. Upload zip, `SHA256SUMS` and JSON; write the result table to the job summary.

**`tools/sign.ps1 -Files <exe[]> [-Thumbprint <hex>] [-NoTimestamp]`:** the thumbprint defaults to `$env:FASTEAM_SIGN_THUMBPRINT`. Empty: print `UNSIGNED`, change nothing, exit 0. Otherwise use `signtool` (newest x64 under the Windows SDK `bin`) with SHA-256 and an RFC 3161 timestamp, then verify. Any failure exits 1. Adding a real certificate later needs only the certificate and this variable in a protected environment.

**`tools/package.ps1 -BinDir <dir> -OutDir <dir>`:** zip `fasteam-0.1.0-x64-unsigned.zip`; `-unsigned` disappears only if both exes carry a valid signature. Exactly four files: `fasteam.exe`, `fasteam-ui.exe`, `README.txt`, `THIRD-PARTY.txt` (name, version, licence and licence text of every shipped dependency, and the notices that the toolchain ships for the Rust standard library). Add `LICENSE` once the owner picks one. Fails above 25 MB, if VERSIONINFO differs from the workspace version, or if a program holds a path below a user folder. Hashes are made last.

**`tools/check-repo.ps1`** fails on:
- a tracked file that starts with `MZ`, ends in `.dll`, `.exe` or `.dmp`, or has a file name from `docs/phase0/data/valve-files.json`;
- `7656119` followed by 10 digits that are not all zero (the all-zero one is a made-up test value), or a JWT-like `eyA...` or `eyJ...` of 20 or more characters, in a tracked file;
- a dependency with no allowed licence. Allowed: MIT, Apache-2.0 (also WITH LLVM-exception), BSD-2/3-Clause, ISC, Zlib, BSL-1.0, 0BSD, CC0-1.0, Unlicense, Unicode-3.0, and Slint only as `LicenseRef-Slint-Royalty-free-2.0`. Extend the list only by review, never with GPL or AGPL;
- `fasteam-ui` reaching `fasteam-core`, or `fasteam` reaching `slint`;
- a workflow or script that fetches from a Steam host.

`README.md`: how to build and test, what the mock is, and a clear warning that while fasteam runs, a Steam game started from its own shortcut may find our signed-out core instead of stock Steam and fail to start.

## 11. Tests

Host and mock tests must use `--mock`, so they are safe while the owner's real Steam runs. **No `cargo test` may open the real core or read a `Software\Valve` key.**

### 11.1 ipc
- Round trip of every message; both golden vectors.
- 100,000 seeded random buffers: no panic. Rejected: each bad length, kind, enum value, bool, non-zero byte 3, truncated frame. Clean EOF gives `Ok(None)`. Frames split at every byte still decode.

### 11.2 log
- `compile_fail` doctests for `&str` from a `String`, `String`, `u32`, `u64`, `Path`, `io::Error`.
- Line format; rotation at the limit; unwritable folder returns false and does not panic; the panic line holds no message or directory.

### 11.3 core
- Table test of every row in 6.4, and of `repair_stale`, on a key under `Software\fasteam-mock`.
- `pe.rs` against a synthetic in-memory image: wrong class, slot count, anchor, missing method, duplicate name, pointer outside the image. Each refuses.
- `KeyWatch::check` ignores our pid and a dead pid, and reports a live foreign one, twice in a row (re-arm works).
- `ProcessWatch` finds a copy of the test exe renamed to the stock name.
- `MockSpec::parse`: defaults, every key, unknown key, bad id. `real::SteamCore` is `!Send`.

### 11.4 host and UI (integration, mock)
- A second start opens the window of the first and exits 0. 20 parallel starts leave one host.
- Takeover by process only, and by registry only: the core closes, the parked host appears within 5 s, the registry matches 6.4, and Resume works after the fake Steam has gone.
- Fake Steam already running at start: parked without `open`.
- `close_hang=1` and `step_hang_after=N` during takeover: the old process is gone within 7 s and a parked one runs.
- `step_hang_after=1`: one Quit leaves the process alive and shows the balloon after 10 s; the next Quit ends it with exit 1 and no successor.
- A start during a slow end takes over afterwards. A Quit during the teardown of a takeover leaves nothing running.
- `games=1`: Quit is denied and `--quit` returns 3; takeover keeps the core and arms no kill.
- `refuse=5`: parked as `Refused` with detail 5, in a new process.
- UI killed: the host stays up and a new UI opens. UI silent or with a wrong build id: terminated, core still ticking.
- 50 open and close cycles: handle and thread counts return to the start, +/- 5 handles.
- Host killed with the UI open: the UI offers Restart. The next start clears the dead pid.
- After a full session, no log contains `7656119`, `eyA`, `eyJ`, `:\Users\` or the user name.

### 11.5 bench
- Counter wrap and thread-id reuse; `pe` rules against fixtures built in the test; the projection test of 9.3.
- A host that dies inside a window gives exit 2. The three must-fail runs in CI.

### 11.6 Local, by hand
Each run needs the owner's agreement at that moment, with Steam closed by the owner first:
1. `fasteam-bench run --core real --json`. This is also the first test of the 1100 ms tick and of signed-out CPU at that rate. Phase 0 measured 1.21% signed out, but at 20 steps/s.
2. Open stock Steam while fasteam runs. Record detection time, overlap, and whether `pid` and `ActiveUser` are consistent. Never record their values.
3. Close Steam, Resume, then Quit. Stock Steam then starts signed in, with no repair.
4. Sleep and resume; restart `explorer.exe` (icon returns); sign out of Windows while running.

## 12. Done means
- CI is green on a clean clone, including the three must-fail runs.
- The artifact zip is at most 25 MB and passes `pe`.
- 11.6 was run once and its JSON committed under `docs/phase1/data/`.
- Any miss of a real budget is reported as a finding. Budgets are not raised to pass.
