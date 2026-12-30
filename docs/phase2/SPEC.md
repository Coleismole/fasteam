# fasteam Phase 2 spec: sign-in and library

Status: final. File: `docs/phase2/SPEC.md`. It extends `docs/phase1/SPEC.md`; anything not mentioned here stays as in Phase 1. Where this spec and a design proposal differ, this spec wins. "Must" is testable.

Marks: **[V]** checked on the owner's PC while writing this spec, in scratch programs that ran no Valve code, signed in nowhere and contacted nobody. **[P]** seen working in Phase 0 or 1. **[F]** from public sources, not seen live here. **[L-n]** depends on live test n in section 13. Everything else is a design choice.

## 1. Scope

**In:** sign-in by QR and by name and password with Steam Guard; stay signed in; sign out; library list with cover, state, playtime, last played, search, sort and filters; Valve signature check; the `ActiveUser` fix; the test that explains the busier core.

**Out:** launching, installing, downloads, friends, chat, store, installer, collections and hidden state, cover grid, details pane, token renewal, saved window settings.

**No launch path.** No API, message, menu item, button or string for starting a game may exist. The only allowed mention is the warning in 9.3.

**Rules that decide every doubt**
1. Stock Steam always wins. A takeover beats any other work.
2. Nothing of Valve's gets our token before its signature was checked.
3. A password is sent once. It is never repeated automatically.
4. Contact with Valve's sign-in service starts only from a click. Opening a window never causes any.
5. A saved sign-in is deleted only on Sign out, on result 26 or 27, when its own expiry has passed, or when the file is damaged.
6. A missing library value is shown as "Unknown", never guessed.

**Live-run rule of Phase 1 stays.** Real sign-in, the real core and real cover downloads happen only in the attended runs of section 13.

## 2. Files and owners

Edit only your own files. Ask the owner for a contract change.

| Owner | Files |
|---|---|
| **1 shared** | `Cargo.toml`, `Cargo.lock`, all crate manifests at the start, `crates/ipc/**`, `crates/log/**`, `crates/net/**` |
| **2 core** | `crates/core/**` |
| **3 auth** | `crates/auth/**` |
| **4 host** | `crates/host/**` |
| **5 window** | `crates/ui/**` |
| **6 bench and CI** | `crates/bench/**`, `.github/**`, `tools/check-repo.ps1`, `tools/package.ps1`, `README.md` |

**Order:** owner 1 lands manifests, `ipc`, `log` and the `net` signatures first. Owner 2 lands the `ActiveUser` fix (6.5) as its own commit next, because it repairs existing code. Then 2 to 6 work in parallel against the signatures below. Only owner 1 commits `Cargo.lock`.

| Crate | New or changed dependencies |
|---|---|
| `fasteam-ipc` | none |
| `fasteam-net` (new) | ipc, `windows-sys` (`Win32_Networking_WinHttp`, `Win32_System_ErrorReporting`) |
| `fasteam-auth` (new) | ipc, log, net, `windows-sys` (`Win32_Security_Cryptography`) |
| `fasteam-core` | more `windows-sys` features: `Win32_Security_WinTrust`, `Win32_Security_Cryptography`, `..._Catalog`, `..._Sip`, `Win32_Storage_FileSystem` |
| `fasteam` | auth, net (only for the crash report flag of section 4); `windows-sys` `Win32_System_Time` |
| `fasteam-ui` | net; `qrcode = { version = "0.14.1", default-features = false }`; `zune-jpeg = "0.5.19"`; `icu_normalizer = { version = "2.4", default-features = false, features = ["compiled_data"] }`; dev: `i-slint-backend-testing = "=1.19.1"` |

- `zune-jpeg` and `icu_normalizer` already ship through Slint **[V]**. `qrcode` is the only third-party crate new to the product. No GPL-only code: the test backend is also offered under the Slint licence that `check-repo.ps1` accepts **[V]**.
- `fasteam-ipc` keeps `forbid(unsafe_code)`. `fasteam-ui` keeps having no hand-written `unsafe`.
- Borders, enforced by `check-repo.ps1`: `fasteam-ui` must not reach `fasteam-core` or `fasteam-auth`; `fasteam-core` must not reach `fasteam-net` or `fasteam-auth`; `fasteam` must not reach `slint`.

*Why two new crates:* host and window both need HTTPS, and sign-in must be testable alone and unreachable from the window.

## 3. `fasteam-ipc` (owner 1)

`PROTO = 2`. The header, the 4,096-byte body limit and "close on any error" stay.

### 3.1 Types
```rust
/// Bytes that are overwritten when dropped (fill(0) and black_box, best effort).
/// No Clone, no Display. Debug prints "***".
pub struct Secret(/* Vec<u8> */);
impl Secret {
    pub fn with_capacity(n: usize) -> Self;
    pub fn from_vec(v: Vec<u8>) -> Self;
    pub fn push(&mut self, bytes: &[u8]);   // if it must grow: copy to a new buffer, wipe the old one
    pub fn as_bytes(&self) -> &[u8];
}
impl PartialEq for Secret {}                // for tests

#[repr(u8)] pub enum Logon     { Out = 0, Connecting = 1, In = 2, Leaving = 3 }        // Leaving is new
#[repr(u8)] pub enum ByeReason { Quit = 0, Restarting = 1, Refresh = 2 }               // Refresh is new
#[repr(u8)] pub enum Stage { Unknown = 0, Out = 1, Working = 2, Qr = 3, Guard = 4, Connecting = 5,
                             In = 6, Held = 7, Leaving = 8 }
#[repr(u8)] pub enum Note { None = 0, BadPassword = 1, BadCode = 2, Expired = 3, Declined = 4, Limited = 5,
    ServiceDown = 6, NoNetwork = 7, Tls = 8, Agreement = 9, UnsupportedGuard = 10, BadAnswer = 11,
    Disabled = 12, SavedInvalid = 13, NotStored = 14, UsedElsewhere = 15, Interrupted = 16,
    Rejected = 17, NotSupported = 18, Other = 19, NotRemoved = 20, OldKept = 21 }
#[repr(u8)] pub enum CodeKind { Email = 2, App = 3 }                                    // Valve's code_type
#[repr(u8)] pub enum LibGap   { SignedOut = 0, Reading = 1, Unavailable = 2 }
#[repr(u8)] pub enum Kind     { Game = 0, Demo = 1, Beta = 2, Application = 3, Tool = 4 }

pub const WAY_EMAIL_CODE: u8 = 1; pub const WAY_APP_CODE: u8 = 2;
pub const WAY_PHONE: u8 = 4;      pub const WAY_EMAIL_LINK: u8 = 8;

#[derive(Clone, PartialEq)]                 // hand-written Debug: stage and note only
pub struct AuthView {
    pub attempt: u32,                       // 0 if no attempt is meant
    pub stage: Stage, pub note: Note, pub code: i32,   // code = EResult, HTTP status or OS error, 0 if none
    pub ways: u8, pub seen: bool,           // seen: the phone has opened the request
    pub expires_days: i16,                  // days left of the saved sign-in, -1 unknown
    pub url: String,                        // only in Qr
    pub hint: String,                       // e-mail domain
    pub account: String,                    // only in In
}
pub enum HostMsg { Hello{..}, State(Snapshot), Focus, Denied(Denial), Bye(ByeReason),
    Auth(AuthView), LibStart, Rows(Vec<u8>), LibEnd { count: u32, unknown: u32, utc_offset_min: i16 }, LibNone(LibGap) }
pub enum UiMsg { Hello{..}, Resume, Quit, StartQr, StartPassword { account: String, password: Secret },
    GuardCode { attempt: u32, kind: CodeKind, code: Secret }, CancelSignIn { attempt: u32 }, SignOut, UseSaved }
```
`HostMsg` and `UiMsg` lose `Copy`. Their `Debug` prints the variant name only. The `Snapshot` stays 8 bytes.

### 3.2 Wire format
`str8` is a u8 length followed by UTF-8 bytes. Every body must be used up exactly.

| Kind | Message | Body |
|---|---|---|
| 0x06 | `Auth` | attempt u32, stage u8, note u8, code i32, ways u8, seen u8 (0/1), expires_days i16, url str8 (max 200, ASCII), hint str8 (max 64), account str8 (max 64) |
| 0x07 | `LibStart` | 0 bytes. Drops a half-received load |
| 0x08 | `Rows` | one or more packed rows |
| 0x09 | `LibEnd` | count u32, unknown u32, utc_offset_min i16 = 10 |
| 0x0A | `LibNone` | u8 = 1 |
| 0x84 | `StartQr` | 0 |
| 0x85 S | `StartPassword` | account str8 (1 to 64), password str8 (1 to 245) |
| 0x86 S | `GuardCode` | attempt u32, kind u8, code str8 (1 to 16, only `0-9A-Z`) |
| 0x87 | `CancelSignIn` | attempt u32 |
| 0x88 | `SignOut` | 0 |
| 0x89 | `UseSaved` | 0 |

S: writer and reader overwrite their frame buffers afterwards.

**Packed row:** id u32, kind u8, flags u8, minutes u32, last_played u32 (Unix seconds), art_time u32, name length u8, art length u8, name, art. That is 20 bytes plus text. Rows never span two frames. Row flags: `INSTALLED = 1`, `UPDATE_NEEDED = 2`, `INSTALL_KNOWN = 4`, `MINUTES_KNOWN = 8`, `PLAYED_KNOWN = 16`; other bits are a protocol error.

```rust
pub struct Row<'a> { pub id: u32, pub kind: Kind, pub flags: u8, pub minutes: u32, pub last_played: u32,
                     pub art_time: u32, pub name: &'a str, pub art: &'a str }
pub struct LoadBuilder { /* private */ }
impl LoadBuilder {
    pub fn new() -> Self;
    /// False above 20,000 rows or 4 MiB. Cuts the name to 255 bytes at a character border.
    pub fn push(&mut self, row: &Row) -> bool;
    pub fn finish(self, unknown: u32, utc_offset_min: i16) -> LibraryLoad;
}
/// LibStart, Rows.., LibEnd as ready-made frames. No Debug.
pub struct LibraryLoad(/* Vec<u8> */);
impl LibraryLoad { pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()>; }
/// None if the body is malformed. Checked completely before the first row is returned.
pub fn rows(body: &[u8]) -> Option<impl Iterator<Item = Row<'_>>>;

/// Optional folder of 40 lower-case hex digits and '/', then 5 to 80 of [A-Za-z0-9_.-], not starting
/// with '.', without "..", ending in ".jpg". The core and the window both apply it.
pub fn art_path_ok(path: &str) -> bool;
/// 16 hex digits: FNV-1a 64 of "<id>/<art>?<art_time>".
pub fn cover_key(id: u32, art: &str, art_time: u32) -> String;
```
`control` gains `QUERY_LIBRARY: usize = 2`: 1 if a complete library was handed to the current window, else 0.

**Golden vectors (computed [V])**
- `Hello{2, 0x1122334455667788, true}` = `0B 00 01 00 02 00 88 77 66 55 44 33 22 11 01`
- `Auth{7, Qr, None, 0, 0, false, -1, "https://s.team/q/1/2", "", ""}` = `25 00 06 00 07 00 00 00 03 00 00 00 00 00 00 00 FF FF 14 68 74 74 70 73 3A 2F 2F 73 2E 74 65 61 6D 2F 71 2F 31 2F 32 00 00`
- `Auth{9, Guard, BadCode, 88, 6, true, -1, "", "", ""}` = `11 00 06 00 09 00 00 00 04 02 58 00 00 00 06 01 FF FF 00 00 00`
- One row `{10, Game, 13, 90, 0, 0x01020304, "Ab", "a.jpg"}` = `1B 00 08 00 0A 00 00 00 00 0D 5A 00 00 00 00 00 00 00 04 03 02 01 02 05 41 62 61 2E 6A 70 67`
- `LibEnd{1, 0, -300}` = `0A 00 09 00 01 00 00 00 00 00 00 00 D4 FE`; `LibNone(Unavailable)` = `01 00 0A 00 02`
- `StartPassword{"ab", "c d"}` = `07 00 85 00 02 61 62 03 63 20 64`
- `GuardCode{7, App, "AB12C"}` = `0B 00 86 00 07 00 00 00 03 05 41 42 31 32 43`; `CancelSignIn{7}` = `04 00 87 00 07 00 00 00`
- `cover_key(10, "a.jpg", 0x01020304)` = `6d92db5decd2ee07`

*Why one queue item for the library:* about 52 frames would overflow the 16-slot queue, and the host would take the window for hung. As one item the hang rule stays valid, and the host keeps no library.

## 4. `fasteam-log` and `fasteam-net` (owner 1)

`fasteam-log` gains `pub fn data_dir(instance: Option<&str>) -> Option<PathBuf>`: `%LOCALAPPDATA%\fasteam` or `...\fasteam\<instance>`.

```rust
#[derive(Clone, Copy)] pub enum Site { Api, Covers } // api.steampowered.com | shared.steamstatic.com
pub struct Client { /* one WinHTTP session and connection */ }   // Send, not Sync
impl Client {
    pub fn new(site: Site) -> Result<Client, NetError>;
    /// `path` starts with '/' and is printable ASCII without spaces.
    pub fn get(&mut self, path: &Secret, max: usize) -> Result<Reply, NetError>;
    pub fn post_form(&mut self, path: &str, body: &Secret, max: usize) -> Result<Reply, NetError>;
}
pub struct Reply { pub status: u16, pub eresult: Option<i32>, pub body: Secret } // eresult: header x-eresult
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError { Os(u32), Tls(u32), TooBig, BadPath }
```
- HTTPS only, port 443, two fixed hosts, Windows certificate checks, no redirects, no cookies, no automatic logon, system proxy.
- Timeouts: resolve 5 s, connect 5 s, send 10 s, receive 10 s. The body must be complete 30 s after the start of the call; this is noticed at most one receive timeout late. Headers that trickle in have no total limit, because only asynchronous WinHTTP offers one. That is accepted for two fixed hosts of Valve. Above `max` is `TooBig`, never a cut reply.
- User agent `fasteam/<version>`. The spike was only proven with another one **[L-3]**. If Valve refuses it, stop and ask the owner; do not change it silently.
- `pub fn keep_heap_out_of_crash_reports()` sets `WER_FAULT_REPORTING_FLAG_NOHEAP`. Both programs call it first in `main`, because the flag is per process. It is here because the window has no `unsafe` of its own.
- No logging in this crate. No error or type can return a path: the key request carries the account name in its URL.

## 5. `fasteam-auth` (owner 3)

Files: `lib.rs`, `proto.rs`, `token.rs`, `rsa.rs`, `flow.rs`, `web.rs`, `mock.rs`, `vault.rs`.

### 5.1 Public API
```rust
/// account and token end with one NUL. expires: Unix seconds, 0 unknown. No Debug.
pub struct Session { pub steam_id: u64, pub account: Secret, pub token: Secret, pub expires: u64 }
impl Session { pub fn account_text(&self) -> String; pub fn days_left(&self, now: u64) -> i16; }

#[derive(Clone, Copy)] pub enum Method { QrBegin, PasswordKey, PasswordBegin, Code, Poll, Revoke }
pub struct Answer { pub eresult: i32, pub body: Secret }
pub enum CallError { Offline(u32), Tls(u32), Http(u16), Malformed }
pub trait Service { fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError>; }
pub struct WebService;  impl WebService  { pub fn new() -> Result<Self, CallError>; }
pub struct MockService; impl MockService { pub fn new(scenario: &str) -> Option<Self>; pub fn session() -> Session; }

pub enum Start { Qr, Password { account: String, password: Secret } }
pub enum Input { Code { kind: CodeKind, code: Secret }, Cancel }
pub enum Step  { View(AuthView), Done(Session), Failed { note: Note, code: i32 } }
pub struct Pace { pub min: Duration, pub max: Duration, pub limit: Duration } // product: 1 s, 30 s, 10 min
/// Blocks until Done, Failed or Cancel. A closed channel is a Cancel. Sends exactly one last step, none after Cancel.
pub fn run(service: &mut dyn Service, start: Start, input: &Receiver<Input>, pace: &Pace, on: &mut dyn FnMut(Step));
pub fn revoke(service: &mut dyn Service, session: &Session) -> Result<i32, CallError>;

pub enum Risk { SignIn = 1, Library = 2, SignOut = 3 }
pub enum VaultError { Damaged, Os { op: &'static str, code: u32 } }
pub struct Vault { /* folder */ }
impl Vault {
    pub fn new(folder: PathBuf) -> Self;
    pub fn load(&self) -> Result<Option<Session>, VaultError>;
    pub fn save(&self, s: &Session) -> Result<(), VaultError>;
    pub fn forget(&self) -> Result<(), VaultError>;      // Ok if there is none
    pub fn set_risk(&self, r: Risk); pub fn clear_risk(&self);
    pub fn take_risk(&self) -> Option<Risk>;             // reads and deletes
}
```

### 5.2 Requests
POST form `input_protobuf_encoded=<percent-encoded base64>` to `/IAuthenticationService/<name>/v1/`. Only `GetPasswordRSAPublicKey` is a GET with the same field in the query. Reply limit 64 KiB. Missing `x-eresult` is `Malformed`; HTTP other than 200 is `Http`.

| Method | Name | Fields sent |
|---|---|---|
| `QrBegin` | `BeginAuthSessionViaQR` | 1 `"fasteam"`, 2 = 1, 3 device |
| `PasswordKey` | `GetPasswordRSAPublicKey` | 1 account |
| `PasswordBegin` | `BeginAuthSessionViaCredentials` | 1 `"fasteam"`, 2 account, 3 encrypted password (base64), 4 key timestamp, 6 = 1, 7 = 1, 8 `"Client"`, 9 device |
| `Code` | `UpdateAuthSessionWithSteamGuardCode` | 1 client_id, 2 steamid **fixed64**, 3 code, 4 code type |
| `Poll` | `PollAuthSessionStatus` | 1 client_id, 2 request_id |
| `Revoke` | `RevokeToken` | 1 token, 2 = 1 |

Device = 1 `"fasteam"`, 2 = 1 (SteamClient), 3 = 20 (Windows 11). The QR message has the same fields as the proven spike **[P]**. The PC name is never sent.

Golden messages (account `ab`, encrypted password `QUI=`, timestamp 300, client 1, request id `01 02 03`, SteamID 0x0110000100000007, code `AB12C`, token `a.b.c`) **[V]**:
- QrBegin `0A 07 66 61 73 74 65 61 6D 10 01 1A 0D 0A 07 66 61 73 74 65 61 6D 10 01 18 14`
- PasswordKey `0A 02 61 62`
- PasswordBegin `0A 07 66 61 73 74 65 61 6D 12 02 61 62 1A 04 51 55 49 3D 20 AC 02 30 01 38 01 42 06 43 6C 69 65 6E 74 4A 0D 0A 07 66 61 73 74 65 61 6D 10 01 18 14`
- Code `08 01 11 07 00 00 00 01 00 10 01 1A 05 41 42 31 32 43 20 03`
- Poll `08 01 12 03 01 02 03`
- Revoke `0A 05 61 2E 62 2E 63 10 01`

**Reader:** borrowed slices, at most 64 fields, checked varints. A known field with the wrong wire type is `BadAnswer`; unknown fields are skipped. Fields used: QrBegin 1, 2, 3, 4; PasswordKey 1, 2, 3; PasswordBegin 1, 2, 3, 4 (`{1 type, 2 text}`), 5, 7; Code 7; Poll 1, 2, 3, 5, 6, 8.

**Key:** hex modulus and exponent, 1024 to 4096 bits, both odd, exponent at least 3. Encrypt with CNG, PKCS#1 v1.5, UTF-8 bytes of the password. CNG was tested in the facts run. Too long for the key: `BadPassword`, nothing sent. A bad key: `BadAnswer`. Log only the bit length. Fetch a fresh key for each attempt and echo its timestamp.

**Token:** at most 4 KiB, three base64url parts. A small bounded reader takes flat claims. **Hard checks:** `sub` is a decimal SteamID of an individual public account (upper 32 bits 0x01100001, lower not 0) and, after a password, equals the SteamID of the reply; `exp`, if present, is in the future. **Soft check:** whether `aud` contains `client` is only logged as yes or no. Valve's core decides the rest. Account name from the reply: 1 to 64 bytes, no control characters. Access token and `new_guard_data` are never copied out of the reply.

### 5.3 Flow
1. `Working`, then begin. QR address must be ASCII, at most 200 bytes and start with `https://s.team/q/`.
2. Password only: steamid missing in the reply is `BadPassword`. Guard types 2, 3, 4, 5 set the ways bits; 1 or an empty list means poll at once; only 6, 7 or unknown ones is `UnsupportedGuard`. Hint: e-mail domain, at most 64 printable characters.
3. Wait on `input` with the server's interval, clamped by `Pace`. Codes and polling work side by side. Poll again at once after an accepted code.
4. A new client id replaces the old one for all later calls. A new address sends a new `Qr` view.
5. An agreement address in any reply ends the attempt with `Agreement`. Never open or accept it.
6. The whole attempt ends after 10 minutes with `Expired`.

| Result | Where | Meaning |
|---|---|---|
| 1 | poll, no token | keep waiting |
| 5 | begin | `BadPassword` |
| 65, 88 | code | `BadCode`, same session, at most 5 codes, then `Failed(BadCode)` |
| 29 | code | accepted, poll now |
| 27 | any | `Expired` |
| 9 | poll | `Declined` |
| 84, 87 | any | `Limited` |
| 43 | any | `Disabled` |
| 20 | any | `ServiceDown` |
| HTTP 429 | any | `Limited` |
| HTTP 5xx | begin, code | `ServiceDown` |
| `Offline`, HTTP 5xx | poll | retry, at most 5 in a row, then `NoNetwork` or `ServiceDown` |
| `Offline` | begin, code | `NoNetwork` |
| `Tls` | any | `Tls` |
| anything else | any | `Failed(Other)` with the code |

Begin calls are never retried by us.

**Cancel** takes effect when the running call returns, at most 30 s later. Nothing is polled after it, and the host ignores it at once by its attempt number. *Why no cancel handle for WinHTTP:* it would be unsafe code for a case nobody sees.

### 5.4 Vault: a DPAPI file
`<data_dir>\session.bin`: `FSS1`, then `CryptProtectData` (current user, `UI_FORBIDDEN`, no description, entropy `fasteam/session/1`). Content: version u8 = 1, SteamID u64, expires u64, account str8, token length u16, token. At most 8 KiB. Write `session.tmp`, flush, rename over the old file.

`<data_dir>\risk.bin`: one byte. It exists only while a step runs that could crash the process, or with `SignOut` while a session is stored that should be gone (7.5).

*Why not Credential Manager:* it limits a secret to 2,560 bytes, lists our entry to every tool, and leaves test entries in the user's vault. DPAPI is proven here **[P]** and protects equally well. Neither stops malware running as the same user, and no text may claim so.

## 6. `fasteam-core` (owner 2)

New files: `library.rs`, `signature.rs`, `probe.rs` (only with the feature `attended`).

### 6.1 API changes
```rust
pub enum Refusal { /* 1..=8 as before */ Signature = 9 }
pub enum CoreEvent { Connected, ConnectFailed { result: i32, retrying: Option<bool> }, Disconnected(i32),
                     Logon(Logon), LibraryChanged }
pub struct Login<'a> { pub steam_id: u64, pub account: &'a CStr, pub token: &'a CStr } // no Debug

pub trait Core { /* as before, plus: */
    fn can_sign_in(&self) -> bool;
    /// Checks loaded modules (6.3), then SetLoginToken and LogOn. Returns the EResult of LogOn, 1 = started.
    fn log_on(&mut self, login: &Login) -> Result<i32, CoreError>;
    /// Ids of all owned apps. Err if the library cannot be read on this build.
    fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError>;
    /// Calls `with` once for a kind that we list. Ok(Listed | Skipped | NoInfo).
    fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError>;
}
```
`begin_log_off` also starts the witness of 6.5. State mapping: 0 `Out`, 4 `In`, 5 `Leaving`, 1 to 3 `Connecting`.

### 6.2 Closed list of Valve calls
Everything of Phase 1, plus exactly these. Methods are found by name; interface objects by engine slot and class name.

| Interface (slot, class) | Method and form | Status |
|---|---|---|
| `IClientUser` (8, `IClientUserMap`) | `SetLoginToken(*const c_char token, *const c_char account)` | [P] |
| | `LogOn(u64 steam_id) -> i32` | [P] |
| | `GetSubscribedApps(*mut u32, u32 capacity, u8 = 0) -> u32` | [P] |
| | `BGetAppMinutesPlayed(u32, *mut u32 total, *mut u32 recent) -> u8` | [F], L-5 |
| | `GetAppLastPlayedTime(u32) -> u32` | [F], L-5 |
| `IClientApps` (17, `IClientAppsMap`) | `GetAppData(u32, *const c_char key, *mut u8, i32 size) -> i32` | [P] |
| `IClientAppManager` (43, `IClientAppManagerMap`) | `GetAppInstallState(u32) -> u32` | [P], L-5 |
| | `GetInstalledApps(*mut u32, u32 capacity) -> u32` | [P], L-6 |

- App data keys: `common/name`, `common/type` **[P]**; `common/library_assets_full/library_capsule/image/english`, `common/store_asset_mtime` **[F, L-5]**.
- With `attended` only: `BHasCachedCredentials(*const c_char) -> u8` and `GetNumInstalledApps() -> u32`.
- **Never resolved:** every launch, install, uninstall, move, verify, `Set*Config*`, map, vector or KeyValues method; `GetAppStateInfo` (its size is disputed); `RequestAppInfoUpdate` (Phase 0 had all names without it); `SetLoginInformation`; `GetCachedJWT`; `DestroyCachedCredentials`; `InvalidateCredentials` (the last two may remove stock Steam's own sign-in). A unit test compares the list in the code with this table.
- Missing `SetLoginToken` or `LogOn`: `can_sign_in` is false, the core still runs. Missing `GetSubscribedApps`, `GetAppData` or `IClientApps`: `owned` fails. Any other missing method: that field is unknown. None of these is a `Refusal`.
- Sign-in and library reads are allowed on `Compatible` builds. *Why this departs from Phase 1's `Tested` rule:* otherwise every Steam update would sign everybody out. The files are signature-checked, and `risk.bin` stops a crash loop. Launch, install and cloud calls still require `Tested` later.

**Buffers:** zeroed, 256 bytes larger than the announced size, with a pattern behind the announced part. A changed pattern is `CoreError::Os { op: "overrun" }`. Announced: 512 bytes for text, 65,536 ids. Clamp returned counts. Find the NUL ourselves.

**Installed, but not owned** (family sharing, or another account on the same PC): `owned` adds what `GetInstalledApps` lists and whose state has the installed bit, once the account's own list is not empty.

**Rows:** compare types without case: `game`, `demo`, `beta`, `application`, `tool`. Other types are `Skipped`. No type is `NoInfo`, even with a name: without it we cannot tell a game from a soundtrack. Name: lossy UTF-8, control and bidirectional override characters removed. Installed is `state & 4 != 0`, update needed `state & 2 != 0`. `LastPlayed = 0` means never played. Art goes through `art_path_ok`, otherwise it is empty.

**Callbacks:** read 102 as i32 plus one byte at offset 4, only if at least 5 bytes long, else `retrying = None`. `LibraryChanged` for ids 1020094, 1020046, 1020070, 1280003, 1270006, 1280006, 1270010 and 1280010, without reading their payload. The public sources disagree on some numbers, so these are hints only.

### 6.3 Valve's signature: checked, without an override
*Why:* the Steam folder can be written by every user of the PC, and from now on this code receives our token.

1. In `open`, after the stock check and before `LoadLibraryExW`: open `steamclient64.dll`, `tier0_s64.dll` and `vstdlib_s64.dll` with read sharing only, and keep the handles until the DLL is loaded. While held, a file can be loaded but not renamed or written **[V]**.
2. `WinVerifyTrust` on each handle: no UI, no revocation check, cached URLs only. Organisation and common name of the signer must both be exactly `Valve Corp.`. Do not pin the certificate.
3. In `log_on`, before the first `SetLoginToken` of a process: list our loaded modules. Every one below the Steam folder that was not checked yet must pass the same check.

Failure in 1 or 2: `Refused(Signature)`, `dirty = false`. Failure in 3: the same error; the host hands over and parks.

Measured **[V]**: all 13 known files pass; 0.10 to 0.14 s for `steamclient64.dll`, 0.26 to 0.30 s for all 13. Limits: a planted extra DLL has already run its start code before step 3, and malware of the same user is not stopped. If Valve changes its signer name, fasteam parks until updated.

### 6.4 `attended` feature
Off by default, never built in CI, forbidden in the package (section 10.4). It adds `Core::probe()`, called by the host at fixed points, and the host argument `--no-library`. Output goes to `host.log` as `probe.*`: booleans, milliseconds, callback ids with payload lengths, and whole percentages. No counts of games. `probe.expiry` is the whole days left of the saved sign-in, `probe.modules` the check of 6.3 step 3 over all files loaded when the core is ready, without counting for `log_on`, and `probe.signature` names the file that failed a check if it is one of the 13 known ones, else `other`.

The host argument `--revoke-only`, also only here, is for L-10: it sends `revoke` once for the saved sign-in, keeps `session.bin` and does not sign in during that run. It is an exception to rule 4, because the tester types it. A successor process does not get it.

### 6.5 Keeping stock Steam's `ActiveUser`
Today the "before" reading is taken after our log-off. If `LogOff` clears the value, it is lost.

```rust
struct Witness { foreign: Option<Reading> }   // no Debug
impl Witness { fn look(&mut self, key: &ActiveProcess); } // keeps the last reading with a live foreign pid and a user that is not 0
```
- `look` runs directly before and after `LogOff`, in every `step` after it, and in `close` before the user is released.
- `plan` uses `foreign` in place of `before`. The other rows of Phase 1 section 6.4 stay. Before writing, read again: same pid, alive, user is 0.
- **Known limit:** if stock Steam clears the user itself while we wait for a game with the core logged off, and keeps its process, `close` writes the old id back. Telling this apart would need a reading around every single call, and would then miss a value that the core clears between two calls. Not seen; look for it in **[L-7]**.
- If the seen user is our own left-over id, write it back too. Usually both use the same account, and stock Steam writes its own value when it signs in.

## 7. `fasteam.exe` (owner 4)

New files: `account.rs` (pure state and view), `library.rs` (reading job).

### 7.1 Who holds what
| Thread | Work |
|---|---|
| `fs-main` | Picks the view, starts attempts, talks to the window |
| `fs-core` | Owns the vault, calls the core, reads the library |
| `fs-auth` | One attempt or one revoke, at most one at a time. Ends afterwards |

New command bits for `fs-core`: `LOG_ON = 16`, `SIGN_OUT = 32`, `USE_SAVED = 64`, `LIB_ON = 128`, `LIB_OFF = 256`. Order in each tick stays: force quit, quit, takeover, then the rest. `Shared` gains three slots: `session: Mutex<Option<Session>>`, `auth: Mutex<CoreAuth>`, `load: Mutex<Option<LoadResult>>`. `WM_CORE` gains 3 = auth changed, 4 = library ready, 5 = sign-out denied. `fs-auth` posts `WM_APP+4`; `WM_APP+3` is the tray icon.

```rust
enum CoreAuth { Unknown, Out(Note, i32), Connecting(Note, i32), In { account: String, expires_days: i16, note: Note, code: i32 },
                Held(Note, i32), Leaving }
enum LoadResult { Ready(LibraryLoad), Unavailable }
```
**View rule:** while an attempt runs, show the attempt; otherwise show `CoreAuth`, plus the note of the last failed attempt until the next action or until the window closes. `account.rs` is table-tested.

`Connecting` and `In` carry a note only while the core is out and we wait before the next logon (7.3, Retry): `ServiceDown` for 20, otherwise `NoNetwork`.

### 7.2 One path for every sign-in
```
attempt Done -> session slot -> LOG_ON -> vault.save -+
start with a saved file, or USE_SAVED ----------------+-> vault.load -> risk -> log_on -> In
```
- Fresh and saved sign-ins run the same code. Drop the `Session` as soon as `log_on` returns.
- `vault.save` fails: do not log on. `Out(NotStored)`, or `Held(OldKept)` if an older session is still stored, so that the user can use it or sign out of it. *Why:* every hand-over to stock Steam restarts fasteam, so a sign-in that is not stored would be lost each time. For the same reason there is no "stay signed in" box; Sign out is the way to leave nothing behind.
- A saved sign-in is used right after the first core step. The core accepts it before it is connected **[P]**.
- `set_risk(SignIn)` before `log_on`; `clear_risk` at `In`, at any verdict, at a normal stop, or 10 s later. If it is found at start: `Held(Interrupted)`, no automatic sign-in.
- Expired by its own date: `forget`, `Out(SavedInvalid)`. Damaged file: the same.
- No file: `Out(None)`. `can_sign_in` false: `Out(NotSupported)`.
- Tick 50 ms from `log_on` until `In`, at most 30 s, and while signing out. Then 1100 ms, still `Connecting`.

### 7.3 When the core refuses
Pure function `verdict(result: i32, retrying: Option<bool>) -> Verdict`, used only while a sign-in is wanted. Never applied to our own `LogOff`: the core reports its end as a disconnect with result 1 **[P]**, perhaps after the next logon has begun, so a disconnect with 1 is only logged.

| Case | Verdict |
|---|---|
| `retrying == Some(true)` | Wait: do nothing, the core retries |
| 0, 2, 3, 16, 20, 48 | Retry: if the core falls back to `Out`, call `log_on` again after 60 s, then double up to 15 min. Checked on the normal tick, no new timer. Meanwhile the window shows why and offers "Try again" (`UseSaved`), which logs on at once and starts the pauses anew |
| 26, 27 | `forget`, `Out(SavedInvalid)` |
| 5, 15 | `Held(Rejected)`; 43: `Held(Disabled)` |
| 6, 34, 50 | `Held(UsedElsewhere)`. Never automatic, or two PCs would throw each other out |
| 84, 87 | `Held(Limited)` |
| anything else | `Held(Other)` |

`Held` keeps the file and makes one `LogOff` if the core is not `Out`. A user action leaves it: "Try again" (`UseSaved`), or a new sign-in, which replaces the file. This table is a proposal **[F, L-6, L-9]**; its errors cost a click, not a sign-in.

### 7.4 Messages from the window
| Message | Accepted when | Otherwise |
|---|---|---|
| `StartQr`, `StartPassword` | core `Ready`, `CoreAuth` is `Out` or `Held`, `can_sign_in` | `Denied(NotNow)` |
| `GuardCode`, `CancelSignIn` | the attempt number matches | ignored |
| `UseSaved` | `Held` except `NotRemoved`; `Connecting` or `In` with a note | `Denied(NotNow)` |
| `SignOut` | `In`, `Held` or `Connecting` | `Denied(NotNow)` |

- After `Limited`, both starts answer with `Limited` for 5 minutes without any request.
- A closed window, Quit, takeover or parking cancels the attempt. `Done` with an old number is dropped and wiped.
- **Fresh window after a password.** Slint's copies of a typed password cannot be wiped. So when `In` is reached and this window has sent a `StartPassword`, main sends `Bye(Refresh)`, ends the process after 2 s if needed, and opens a new window from `ui_exited`. Main does not block. The old window never gets the library.

### 7.5 Sign out
1. `games_running()` above 0 or unknown: `Denied(GamesRunning)`.
2. `CoreAuth::Leaving`. Load the session into memory only if `REVOKE_ON_SIGN_OUT`. `vault.forget()` first, so a crash cannot sign the user back in.
3. `LogOff`, steps at 50 ms, at most 5 s. The core stays loaded.
4. `const REVOKE_ON_SIGN_OUT: bool = false`: if true, `fs-auth` sends `revoke` once. It stays false: L-4 showed that stock Steam uses the same token.
5. `Out(None)` and `LibNone(SignedOut)`.
6. If the file cannot be deleted, not even at the end: `Held(NotRemoved)`, which allows Sign out again. `risk.bin` = `SignOut` keeps the next start from using the file; that start tries to delete it first. While it is there, every idle tick and the end of the process try again, without a log line. Once it is gone: `Out(None)`. The same mark is set if any other deletion of the file fails.

### 7.6 Takeover while signed in
As Phase 1, with the witness of 6.5. The log-off limit for a takeover drops from 2 s to 1 s, to shorten the time in which two signed-in cores share one install. Forced quit keeps 2 s. If stock Steam starts while a Quit logs off, the limit drops to 1 s as well, and it stays a Quit. A Sign out that arrives in the same tick as the end, or while the core closes, still deletes the stored session, and the window gets `Out` before its goodbye.

### 7.7 Reading the library, on `fs-core`
- Runs only while a greeted window exists and the core is `In`. Main sends `LibNone(Reading)` and `LIB_ON`; closing the window sends `LIB_OFF`.
- `owned`, then rows for at most 8 ms, then `wait(0)` and one core step, until done. (`wait(15)` took most of the 1.4 s of L-5.) Push into `LoadBuilder`; `NoInfo` counts as unknown. UTC offset from `GetTimeZoneInformation`.
- The finished load goes to main as one queue item: `enum Outgoing { Msg(HostMsg), Load(LibraryLoad) }`. Afterwards the host keeps no copy.
- Empty list: ask again each tick for 15 s, then send an empty library.
- `LibraryChanged`: read everything again, 2 s after the last event and at most once per 10 s. If a load had unknown entries, read once more after 10 s. No single-row updates.
- Any error: `Unavailable`. `set_risk(Library)` before the first read of a process, cleared after it. If found at start, the library is `Unavailable` for this run and tried again in the next.
- **Fallback:** if L-5 measures more than 1 s for a read, keep the last `LibraryLoad` in the host and drop it at `LibraryChanged` or sign-out. Do not build this before.

### 7.8 Tray
Tooltip adds "signed in" or "not signed in". No account name. The menu is unchanged.

## 8. Logging

Allowed: method code, HTTP status, EResult, OS code, guard type numbers, key bits, milliseconds, retry flag, stage and note codes, callback ids. **Never:** account, SteamID, password, code, token or its length, client id, address, app id, game name or count, art path, search text, vault content.

Events: `auth.begin kind`, `auth.call method http eresult ms`, `auth.guard types`, `auth.key bits`, `auth.end note code`, `core.log_on result ms`, `core.verdict note code retrying`, `vault.failed op code`, `core.signature ok ms`, `lib.read ms`, `lib.failed`, `cover.stats loaded missing broken` (once, when the window closes).

## 9. `fasteam-ui.exe` (owner 5)

Files: `main.rs`, `link.rs`, `view.rs` (pure), `text.rs`, `library.rs`, `covers.rs`, `fonts.rs`, `ui/*.slint`, included by `slint::slint! { export { MainWindow } from "ui/main.slint"; }`. That form is used by Slint's own tests **[V]**, so no `slint-build` is needed.

### 9.1 Window
- 960 x 640, minimum 640 x 480, resizable. Tabs **Games**, **Account**, **About**. About stays as in Phase 1, because the Slint licence needs it.
- One notice line under the tabs with at most one button. Errors stay until the situation changes. No animation, no spinner.
- `TEST MODE` strip as before. `Ctrl+1/2/3` selects a tab, `Ctrl+F` the search. After a view change, focus goes to its first useful control.

**What Games shows**

| Core | Stage | View |
|---|---|---|
| Starting, Parked, Stopping | any | Phase 1 status text, Resume or Quit |
| Ready | Unknown, Connecting | "Signing in...". With a note: its text, "fasteam tries again from time to time." and **Try again** |
| Ready | Out, Working, Qr, Guard | Sign-in page |
| Ready | Held | Held page |
| Ready | Leaving | "Signing out..." |
| Ready | In, `Reading` | "Reading your games..." |
| Ready | In, `Unavailable` | "The library cannot be read with this Steam version." |
| Ready | In, rows | Library |

If the connection is lost after `In`, the rows stay and the notice says "Connection lost. Steam is trying again." With a note it says that text instead and offers **Try again**.

### 9.2 Sign-in page
- Left: button **Show QR code**, which has the focus. Then the code, dark modules on white with a 4-module border in both themes, and "Open the Steam app, choose Steam Guard, then scan. Scan only with the Steam app." Right: Account name, Password, **Sign in**. Below 760 px the parts stack.
- The QR appears only on a click. *Why:* rate limits are unknown, and a window that only opens must not contact Valve.
- Password field: our own component around `TextInput` with `input-type: password`, no `accessible-value`, no reveal button, copy and cut off, paste on. The stock `LineEdit` must not be used. Clear the field on submit and on every view change.
- Text: "fasteam is unofficial. Your password goes only to Steam and is never saved." and "You stay signed in on this PC until you sign out."

| Ways | Text | Controls |
|---|---|---|
| app code | Enter the code from the Steam app. | code, Continue, Cancel |
| email code | Steam sent a code to an address at <hint>. | code, Continue, Cancel |
| phone | Approve the sign-in in the Steam app on your phone. | Cancel |
| app code and phone | Approve it on your phone, or enter the code from the app. | code, Continue, Cancel |
| email link | Open the link in the email from Steam. | Cancel |
| seen | Your phone has opened the request. Approve it there. | Cancel |

The code field makes capitals, drops spaces and submits only on Enter or Continue.

| Note | Text (append "(code N)" if the code is not 0) |
|---|---|
| BadPassword | The account name or password is not correct. |
| BadCode | That code is not correct. Check it and try again. |
| Expired | This sign-in took too long. Start again. |
| Declined | The sign-in was declined on your phone. |
| Limited | Steam is limiting sign-in attempts. Wait a while before you try again. |
| ServiceDown | Steam's sign-in service is not available. Try again later. |
| NoNetwork | No connection to Steam. Check your internet connection. |
| Tls | A secure connection to Steam could not be made. Check the date and time of this PC. |
| Agreement | Steam wants you to accept an agreement first. Sign in to Steam itself, accept it, then come back. |
| UnsupportedGuard | This account needs a sign-in method that fasteam does not support. Use the QR code. |
| BadAnswer | Steam sent an answer that fasteam does not understand. |
| Disabled | Steam has disabled this account. Contact Steam Support. |
| SavedInvalid | Your saved sign-in is no longer valid. Sign in again. |
| NotStored | Your sign-in could not be saved on this PC. Check the free disk space, then try again. |
| UsedElsewhere | This account is in use by Steam somewhere else. |
| Interrupted | The last sign-in did not finish. |
| Rejected | Steam did not accept your saved sign-in. |
| NotSupported | Sign-in does not work with this Steam version yet. |
| Other | Sign-in failed. |
| NotRemoved | The saved sign-in could not be deleted. Close other programs, then choose Sign out. |
| OldKept | The new sign-in could not be saved. The earlier one is still stored on this PC. |

Held page: the text, **Try again** (`UseSaved`) and **Sign in again**. The latter shows the sign-in page, with **Use saved sign-in** in the notice line. A failed attempt from there stays on that page with its own note, because "Try again" beside it would not repeat the attempt. For `OldKept` the first button is **Use saved sign-in**, for `NotRemoved` it is **Sign out**.
Parked StockSteam becomes: "Steam is open. fasteam and Steam cannot run at the same time. Close Steam, then choose Resume."
Parked Refused with code 9: "Steam's files could not be verified. Start Steam once so that it can repair them, then choose Resume (code 9)."

### 9.3 Account tab
"Signed in as <account>", connection state, core and trust text, **Sign out**, **Quit**, "Closing this window keeps fasteam running in the tray." In the last 14 days: "You will have to sign in again in N days."
Warning, always visible: **"Quit fasteam before you play. Cloud saves have not been tested with it."**
Sign out asks inside the page: "Sign out of fasteam on this PC?" with **Sign out** and **Cancel**, focus on Cancel. While revoke is off, then show: "You are signed out here. Steam on this PC may still use the same sign-in. If you remove the device 'fasteam' in Steam Guard, Steam may ask you to sign in again." *Why:* after L-4, stock Steam signed in with our token.

### 9.4 Library
- One virtualised `ListView`, rows 96 px high: cover 60 x 90, name (two lines, then "..."), state, playtime, last played. No grid. *Why:* measured in a scratch window, the grid needed about three times the memory and 1.7 times the scrolling CPU.
- States: "Installed", "Installed, update needed", "Not installed", "Unknown". Playtime: "Never played", "35 minutes", "12.4 hours", "1,204 hours", "Unknown". Last played: "Today", "Yesterday", "3 Dec 2026", "Never", "Unknown". Local day = UTC plus the offset from `LibEnd`; near midnight it may be one day off after a clock change.
- **Show:** All, Installed, Not installed. Games and software (`application`) are always listed; demos, tools and betas only with the box **Include demos and tools**, off by default. **Sort:** Name (numbers inside names compare as numbers), Last played, Playtime. Unknown goes last, ties by name.
- **Search:** on each edit; lower case, NFKD, accents and trademark signs dropped, punctuation as space; every word must occur. Folded names are built once per load.
- Notice if `unknown > 0`: "N entries have no details yet." Texts for no match and empty filter. Without any entry: "This account has no games." only if `unknown` is 0, else "Steam has not loaded the details of your games yet."
- Keys: Up, Down, Page Up, Page Down, Home, End. Click selects. Enter and double-click do nothing. After a reload the selected app stays selected.
- Data: one text buffer, one compact entry per app, `Vec<u32>` of visible positions, and an own `Model` that builds a row when drawn. `fs-win-rx` builds the table and posts to the window once per load.
- Fonts by script of the name: kana Yu Gothic UI, hangul Malgun Gothic, other Han characters Microsoft YaHei UI, else default. Without this, Slint dropped a Simplified Chinese character in a scratch test.
- Screen reader: list role with item count and focused index; one label per row; notice line as a polite live region.

### 9.5 Covers, on one worker thread `fs-cover`
1. Only rows that Slint has created are requested, newest first, at most 32 waiting. Rows that were scrolled away are dropped.
2. Look in memory, then on disk, then `GET https://shared.steamstatic.com/store_item_assets/steam/apps/<id>/<art>` with `?t=<art_time>` if it is not 0. At most 1 MiB. `art_path_ok` is applied again before the address is built.
3. Decode with `zune-jpeg`: `set_use_unsafe(false)`, at most 1200 x 1800, RGB8. Check length = width x height x 3. Shrink with a box filter to device pixels, at most 120 x 180. Safe decoding took 2.6 ms for a 300 x 450 cover against 1.1 ms **[V]**, which is fine off the UI thread.
4. **Memory:** 4 MiB of pixels, oldest use first (about 258 covers at 100% scaling, 64 at 200%). `row_data` asks the cache, so the model never keeps evicted pixels.
5. **Disk:** `<data_dir>\covers\<cover_key>.jpg`, 128 MiB. Prune the oldest files once per window start.
6. **Crash guard:** write a finished download as `.part` directly before its first decode, rename it after success. A left-over or failed `.part`, and an empty `.404` file, both mean "no cover" for one day.
7. No path, 404, not a JPEG, too large or broken: a tile with the first letter. No error text.
8. When the view says signed out, the worker deletes the `covers` folder. It repeats this at the next start if it was interrupted. A new sign-in that succeeds (`Working`, `Qr` or `Guard`, then `Connecting`) does the same, and both empty the search field: it may have replaced the held sign-in of somebody else.
9. With `--instance`, the worker uses the disk cache only and never the network.

*Why the window and not the host:* untrusted pictures stay away from the token and the core, and the memory ends with the window. Valve's own cover folder is neither read nor written.
**Fallback:** if L-5 finds that no app has an art value, use the fixed name `library_600x900.jpg`. It is known to be missing for newer games, which then show the tile.

## 10. Mock (owners 2 and 3), benchmark and CI (owner 6)

### 10.1 New mock keys
| Key | Default | Effect |
|---|---|---|
| `signed_in` | 0 | 1: store a made-up session at start if there is none |
| `signin` | `ok` | `ok`, `qr-rotate`, `declined`, `expired`, `bad-password`, `email`, `app-and-phone`, `wrong-once`, `limited`, `agreement`, `garbage`, `offline` |
| `logon` | 1 | EResult of the logon. Not 1: `ConnectFailed { result, retrying: false }` |
| `logon_ms` | 200 | Time until `In` or the failure |
| `kick` | 0 | EResult of a disconnect 2 s after `In` |
| `log_off_ms` | 0 | Time that a log-off takes. Its end is reported as a disconnect with result 1 |
| `hang` | `none` | `none`, `log-on`, `log-off`, `library`: the call that never returns |
| `wipe_user` | 1 | `LogOff` clears `ActiveUser`, whoever owns the key |
| `apps` | 0 | 0 to 20,000 owned apps |
| `lib` | `ok` | `ok`, `fail`, `slow` |
| `churn` | 0 | 1: `LibraryChanged` in every step |

`refuse` accepts 9. In mock mode the host can only construct `MockService`, so no connection is possible. `Pace` is 50 ms at least. Names and ids come from a formula and include: missing name, missing info, 255-byte name, all script groups of 9.4, no cover, hashed and plain art paths, unknown playtime. Mock sessions, covers and logs live in the instance folder. The mock SteamID is built from hex at run time, and test tokens are assembled at run time, or `check-repo.ps1` fails.

### 10.2 Scenarios
Lifetime **A** is the Phase 1 run, signed out, unchanged. Lifetime **B**, mock with `signed_in=1,apps=2000`:

| Scenario | Steps |
|---|---|
| `in-tray` | signed in, no window |
| `lib-open` | open, wait for `QUERY_LIBRARY = 1`, scroll through the whole list, then leave it alone |
| `lib-closed` | close, 10 open and close cycles with a loaded library, measure closed |

Same settle times and windows as A. The bench makes one own JPEG (committed under `crates/bench/assets`, no Valve art) and hard-links it under all expected `cover_key` names. It scrolls by posting mouse move and wheel messages. If the window's memory does not grow by at least 1 MB, exit 2. **Fallback** if posted wheel messages do not reach Slint: a mock key `scroll=1`, passed on as a window argument that is only accepted together with `--instance`.

Real core: `run --core real` exits 2 if the core signs in. `run --core real --signed-in` runs B, waits 60 s for `In`, else exits 2. It never scrolls, so it cannot download a whole library of covers. JSON gains `logon`, `ms_to_library`, and thread switches per thread name without ids.

### 10.3 Budgets
| Scenario | Private | Commit | CPU | Our wakes/s |
|---|---|---|---|---|
| mock `in-tray` | 5 MB | 8 MB | 0.10% | 1.0; all switches 5.0 |
| mock `lib-open` | 20 MB | 28 MB | 0.20% | reported |
| mock `lib-closed` | 6 MB | 9 MB | 0.10% | 1.0; all switches 5.0 |
| **real `in-tray`** | 100 MB | 150 MB | under 0.5% | 1.0, loop counter |
| real `lib-open`, `lib-closed` | 100 MB | 150 MB | reported | reported |

A's limits stay. The projection test covers the new scenarios. New must-fail run: `churn=1` with a window open must break the CPU limit of `lib-open`; one reload per 10 s stays inside it. `tick_ms=50` breaks it on the PC of the owner (0.37%), but not on the machine of GitHub, so CI uses `spin_pct=1`. The wakeup limit of the tray still catches extra ticks. Raise the time limit of the `release` job to 35 minutes. Download limit stays 25 MB.

### 10.4 Static rules
- `pe` also forbids: `InstallApp`, `UninstallApp`, `DestroyCachedCredentials`, `InvalidateCredentials`, `GetCachedJWT`, `SetLoginInformation`, `BHasCachedCredentials`, `GetAppStateInfo`. The last but one also proves that `attended` is off.
- `check-repo.ps1` also fails on `session.bin`, `risk.bin`, the new borders, and a Slint or `text.rs` string that is exactly "Play", "Launch", "Start game" or "Install".
- `README.md`: what is stored where, what is sent to Valve (sign-in requests, cover requests), that Sign out does not yet remove the device at Valve, and the warning of 9.3.

### 10.5 The busier core
`fasteam-bench window-effect` (real core, signed out, 60 s each, switches per thread): tray; window open; window minimised; no window of ours but one of a separate mock instance; window open with the timer flag. The bench sets the flag from outside with `SetProcessInformation(ProcessPowerThrottling, IGNORE_TIMER_RESOLUTION)`, which works on another process **[V]**. So the product needs no test code.
Put the flag into the host only if L-2 shows clearly less CPU and L-4 to L-6 then still pass. Otherwise report the cause as unknown. Remove the flag again before launching games is designed.

## 11. Tests

No test may contact a network, open the real core or read a `Software\Valve` key.

- **ipc:** round trip and golden vectors; every length limit; 100,000 random buffers; rows cut at every byte; `art_path_ok` with about 30 attacks; no `Debug` output of a message contains its text.
- **net:** bad paths refused; error types hold numbers only.
- **auth:** golden messages; truncated and random replies; every row of 5.3; each guard list; new client id used for the next call; a password begin is sent exactly once in every scenario; encrypt here and decrypt with a made-up key at 2048 and 4096 bits; key limits; token claims, including wrong account type, other SteamID and past expiry. Vault: round trip, flipped byte, cut file, left-over `.tmp`, oversize.
- **core:** calls against `FakeImage` with recorded arguments; missing methods give the results of 6.2; oversized counts; missing NUL; overrun; 102 with 4 and with 5 bytes; both callback numberings. Signature: `kernel32.dll` is valid but refused as the wrong signer; a changed copy is refused; a held file cannot be replaced. `Witness`: user cleared by `LogOff`; user changed meanwhile; foreign process died; same account; nothing published.
- **host (mock):** every `signin` scenario to its view; view table; every `verdict` row; 60 s of `kick=6` cause no new logon; password sign-in ends in a new window process; closing the window at each stage cancels; takeover during QR, code entry, save, logon, reading and sign-out matches 6.5 and ends within 7 s; a sign-out in the same tick as a takeover deletes the session; killed during logon gives `Held(Interrupted)` once; killed during sign-out starts signed out (both stuck inside the call of the core, so that the order before it is tested); a file that cannot be deleted; stock Steam during a slow Quit; 2,000 rows reach a slow window without it being ended; 50 cycles leave handles and threads unchanged.
- **window (headless):** all views at both sizes, light and dark, 100% and 200%; roles, labels, focus order; at most 20 rows exist for 2,000 entries; sort, search, filters, dates; cache limits in bytes; `.part` and `.404` rules; broken and oversized JPEGs. UI Automation must not return the password, also not after the first key.
- **Privacy:** a full mock session with random marker values for password, code, token, account and one game name. Afterwards search all logs, files (outside `session.bin`), command lines and the host's private memory for the password. Search the window's memory for the token.

## 12. Order of work
1. Owner 1: contracts. 2. Owner 2: `ActiveUser` fix. 3. Owners 2 to 6 in parallel, all against the mock. 4. Integration, CI green. 5. Review: one reviewer for secrets, one for registry and takeover, one for this spec against the code. 6. Live tests. 7. Report.

## 13. Attended live tests

Each needs the owner's agreement at that moment. The owner closes Steam first and does not open it unless the step says so. Nothing else heavy runs on the PC. Output is only what is listed; no ids, names or counts are written down. Order: least to most risky. A stop condition ends the whole series until it is understood.

| # | Test | Record | Stop if |
|---|---|---|---|
| **L-1** | Signed out, `attended` build: start with signature check, Quit, then stock Steam starts | ms of both checks, pass or fail (`core.signature`, `probe.modules`), the file if one fails, stock Steam signed in yes/no | any Valve file fails, start gets over 1 s slower, stock Steam needs a repair |
| **L-2** | `bench run --core real`, then `window-effect` | bench JSON | a budget of the tray is missed |
| **L-3** | QR shown but never scanned, then cancelled | user agent accepted, seconds between new codes, final result code | HTTP error or result 84 or 87. Do not repeat |
| **L-4** | First QR sign-in, `attended` build with `--no-library`. `BHasCachedCredentials` before, after `In`, after Quit. Then stock Steam starts | three yes/no, days until expiry, `client` audience yes/no, stock Steam still signed in yes/no | stock Steam is no longer signed in, or shows another account. This **blocks release** and goes to the owner |
| **L-5** | Start with the saved sign-in, open the window, read the library | percent of apps with name, type, playtime, last played and art (hashed, plain, refused); installed total equals `GetNumInstalledApps` yes/no; ms; callback ids and lengths; memory before and after; owner confirms three games by eye | crash, `overrun`, wrong values, or any game starts to download or update by itself |
| **L-6** | `bench run --core real --signed-in`; then network off and on once | bench JSON; result codes and retry flags; signed in again yes/no | a budget is missed: report it, do not raise it |
| **L-7** | Open stock Steam while fasteam is signed in; later Resume | detection ms, overlap ms, result codes, `ActiveUser` kept yes/no, both sign-ins still valid yes/no; if the owner signs out of stock Steam, whether its process stays (6.5) | stock Steam is signed out or needs a repair |
| **L-8** | Sign out without revoke, then sign in by QR in the same process; stock Steam starts afterwards | codes, works yes/no, stock Steam signed in yes/no | the second sign-in fails: then restart the host after sign-out instead |
| **L-9** | One password sign-in, typed by the owner into the window. Only with the owner's separate consent, because the current rule for live tests is QR only | method codes, results, guard types, key bits | anything but success. No second try on the same day. Then ship QR only |
| **L-10** | `attended` build: `revoke` once for our own token with `--revoke-only`, Quit, then one normal start with that saved sign-in | result code of the revoke, result code and retry flag of the core, device gone yes/no, stock Steam still signed in yes/no | stock Steam is signed out. Then `REVOKE_ON_SIGN_OUT` stays false for good |

**What depends on them**

| Unverified | Until proven | If it fails |
|---|---|---|
| Password over HTTPS (L-9) | `const PASSWORD_SIGN_IN = false` in the window hides the right column in real mode; the mock always shows it. L-9 uses an attended build | ship QR only and say so |
| Core keeps a copy of our token (L-4) | sign-out text of 9.3 | owner decides |
| Playtime, last played, install state (L-5) | shown if the call works | drop the call, "Unknown" |
| Art keys (L-5) | tile | fixed file name, 9.5 |
| Change callbacks (L-5) | full read at each window open | the same |
| Result codes (L-6, L-7, L-10) | `verdict` table | correct the table, no data lost |

## 14. Done means
- CI is green on a clean clone, including the must-fail runs. The zip passes `pe` and is at most 25 MB.
- L-1 to L-8 are recorded. L-9 and L-10 are recorded or declined by the owner, with the fallback active.
- The signed-in tray is inside 100 MB, 150 MB, 0.5% CPU and 1 own wakeup per second. A miss is reported, not hidden by a larger budget.
- `docs/phase2/REPORT.md` states the cause of the busier core, or that it is unknown.
