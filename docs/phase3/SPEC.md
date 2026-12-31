# fasteam Phase 3 spec: downloads

Status: final. File: `docs/phase3/SPEC.md`. It extends the specs of [Phase 1](../phase1/SPEC.md) and [Phase 2](../phase2/SPEC.md); anything not mentioned here stays. Where this spec and a research report differ, this spec wins. "Must" is testable.

Marks: **[B]** seen in the installed `steamclient64.dll`, read as a file, by two separate tools. **[B1]** the same, by one tool only. **[S]** public source. **[L]** seen in Steam's own logs or files, or in a live test of Phase 2. **[G]** guess. **[T-n]** depends on live test n in section 13. Everything else is a design choice. No call of this phase has run live yet.

## 1. Scope

**In:** hold back downloads that nobody asked for; install, update, verify, uninstall; our own queue with pause, resume, order and remove; speed limit for this run; list of library folders with free space, and the choice of one when installing.

**Out, and why**

| Left out | Reason |
|---|---|
| Launching | Cloud saves are untested. Phase 2's rule stays: no API, message, button or string for it |
| Moving a game | It runs the game's uninstall script, then deletes the whole source folder [B]. What happens after a kill in the middle is unknown |
| Adding and removing library folders | Shared with stock Steam. Removing makes every idle game in the folder "not installed" [B]. Neither can be tried on the owner's PC without touching his folder list |
| Accepting a licence (EULA) | The core has no check [B]. The recipe for storing the answer was not confirmed. Such a game is refused, with a pointer to Steam |
| DLC and beta choice | Shared with stock Steam. The call forms have only one reader, and a beta can make saves unusable |
| Auto-update rules, time window, "downloads while playing" | Shared with stock Steam. fasteam neither shows nor changes them |
| Removing a half-finished install | Files that were already put in place can stay behind [B] |
| Workshop, shader and backup jobs, transfers in the LAN, keeping the PC awake | Rarely needed |

All of these go on the list for the parity phase.

**Rules that decide every doubt**
1. Nothing is downloaded, changed or deleted without a click for exactly that app. What the core starts by itself is cut off.
2. Stock Steam always wins. A takeover beats any other work.
3. No setting of stock Steam changes. Only our session may differ.
4. Every deleting step is confirmed in the window, and the question names the game and the folder.
5. A return value is no proof. Success is what the core says afterwards.
6. If a check cannot be made, the answer is no.
7. A failure here never costs the sign-in or the library.

**Live-run rule of Phase 1 stays.** Builders use the mock only.

## 2. Files and owners

Edit only your own files. Ask the owner for a contract change. One exception: the first commit of owner 1 and that of owner 2 (section 12) may add empty match arms in the other crates, so that the workspace always compiles.

| Owner | Files |
|---|---|
| **1 shared and bench** | `crates/ipc/**`, `crates/log/**`, `crates/auth/**` (only `Risk`), `crates/bench/**`, `.github/**`, `tools/**`, `README.md`, `Cargo.lock` |
| **2 core** | `crates/core/**` |
| **3 host** | `crates/host/**` |
| **4 window** | `crates/ui/**` |
| **lead** | `docs/**`, the live tests |

No new crate and no new third-party dependency. `fasteam-core` already has the `windows-sys` features for `GetDiskFreeSpaceExW`. The crate borders of Phase 2 stay.

| New file | Content |
|---|---|
| `ipc/src/content.rs` | types and messages of section 3 |
| `core/src/content.rs` | the calls of section 4 |
| `core/src/guard.rs` | the checks of section 5, pure where possible |
| `core/src/mock_content.rs` | the mock of section 10 |
| `host/src/content.rs` | queue, brake, what the window sees; pure rules, table-tested |
| `host/src/content_test.rs` | only with `attended`: the scripts of section 13. The comparison of the `.acf` files is in `core/src/probe.rs` (owner 2) |
| `ui/src/downloads.rs`, `ui/src/ui/downloads.slint`, `ui/src/ui/game.slint` | section 9 |

## 3. `fasteam-ipc` (owner 1)

`PROTO = 3`. Header, body limit and "close on any error" stay.

```rust
#[repr(u8)] pub enum Reach { None = 0, Hold = 1, Change = 2 }      // what this build of the core allows
#[repr(u8)] pub enum Run   { Idle = 0, Running = 1, Paused = 2, GameRuns = 3 }
#[repr(u8)] pub enum Step  { Waiting = 0, Running = 1, Paused = 2, Finished = 3, Failed = 4 }
#[repr(u8)] pub enum Part  { Download = 0, Finish = 1, Check = 2, Remove = 3 }
#[repr(u8)] pub enum Act   { Install = 1, Update = 2, Verify = 3, Uninstall = 4,   // for an app
                             Remove = 5, First = 6, Pause = 7, Resume = 8, Limit = 9 } // for the queue
#[repr(u8)] pub enum Why   { None = 0, Eula = 1, NoSize = 2, Files = 3, Busy = 4, GameRuns = 5, SignedOut = 6,
    Unsupported = 7, State = 8, Folder = 9, Space = 10, Blocked = 11, QueueFull = 12, Foreign = 13,
    NotStarted = 14, StillThere = 15, Shared = 16, Steam = 17 }    // Steam: the code says why

pub struct Entry { pub id: u32, pub act: Act, pub step: Step, pub part: Part, pub why: Why, pub code: u8,
                   pub done: u64, pub total: u64 }                 // total 0 = unknown
pub struct Downloads { pub reach: Reach, pub run: Run, pub held: bool, pub rate: u32, // bytes per second
                       pub limit_kbps: u32, pub entries: Vec<Entry> }                 // LIMIT_OF_STEAM, at most 32
pub struct Folder  { pub index: u16, pub usable: bool, pub free: u64, pub total: u64, pub path: String }
pub struct AppInfo { pub id: u32, pub flags: u8, pub can: u8, pub why: Why, pub needed: u64, pub on_disk: u64,
                     pub path: String }
pub const LIMIT_OF_STEAM: u32 = u32::MAX;
pub const CAN_INSTALL: u8 = 1; pub const CAN_UPDATE: u8 = 2; pub const CAN_VERIFY: u8 = 4; pub const CAN_UNINSTALL: u8 = 8;
pub const PARTLY: u8 = 32;                                         // row flag: begun and not finished

pub enum HostMsg { .., Downloads(Downloads), Folders(Vec<Folder>), App(AppInfo), RowState { id: u32, flags: u8 },
                   Done { request: u32, app: u32, why: Why, code: u8 } }
pub enum UiMsg   { .., Watch(Watch), Change { request: u32, act: Act, app: u32, arg: u32 } }
pub enum Watch   { Nothing, Downloads, App(u32) }
```
No `Debug` that prints an id, a size or a path. As before, messages print their variant name only.

| Kind | Message | Body |
|---|---|---|
| 0x0B | `Downloads` | reach u8, run u8, held u8, rate u32, limit u32, count u8 (max 32), then per entry: id u32, act u8, step u8, part u8, why u8, code u8, done u64, total u64 = 25 |
| 0x0C | `Folders` | count u8 (max 26), then per folder: index u16, usable u8, free u64, total u64, path str8 (max 120) |
| 0x0D | `App` | id u32, flags u8, can u8, why u8, needed u64, on_disk u64, path str8 (max 255) |
| 0x0E | `RowState` | id u32, flags u8 |
| 0x0F | `Done` | request u32, app u32, why u8, code u8 |
| 0x8A | `Watch` | what u8 (0 nothing, 1 downloads, 2 app), app u32 (0 unless 2) |
| 0x8B | `Change` | request u32, act u8, app u32, arg u32 |

- `arg` is the folder index for `Install`, kbit/s for `Limit`, otherwise 0. `app` is 0 for `Pause`, `Resume` and `Limit`. Anything else is a protocol error.
- `Limit` takes 0 to 100,000,000 or `LIMIT_OF_STEAM`. A larger number is a protocol error.
- **Row flags:** `PARTLY` joins the allowed bits of `rows()`. It is set if the state lacks 4 and has 2, 0x200 or 0x400. `RowState` and `App` carry only `INSTALLED`, `UPDATE_NEEDED`, `INSTALL_KNOWN` and `PARTLY`; other bits are a protocol error, and the window keeps the two `_KNOWN` bits for playtime that the row has. `fasteam-core` exports `row_flags(state: u32) -> u8`, so only one place reads the bits.
- `Downloads`, `Folders` and `App` are complete pictures. Losing or merging one does no harm.
- `Done` answers one `Change`: `why = None` means accepted, not finished. How a job ends is in its `Entry`. `Denied` is not used here, because it does not say what it answers.
- Paths that are too long are cut in front and begin with `...`.
- `Denial` gains `Busy = 2` (7.6). `Risk` in `fasteam-auth` gains `Content = 4` with its own arm in `take_risk`; today an unknown byte is read as `SignIn`.
- `control` gains `QUERY_DOWNLOADS: usize = 3`: 0 no job, 1 paused or waiting, 2 running.

**Golden vectors (computed)**
- `Downloads{Change, Running, false, 1000, LIMIT_OF_STEAM, [{10, Install, Running, Download, None, 0, 256, 1024}]}` = `25 00 0B 00 02 01 00 E8 03 00 00 FF FF FF FF 01 0A 00 00 00 01 01 00 00 00 00 01 00 00 00 00 00 00 00 04 00 00 00 00 00 00`
- `Folders[{0, true, 256, 1024, "D:\S"}]` = `19 00 0C 00 01 00 00 01 00 01 00 00 00 00 00 00 00 04 00 00 00 00 00 00 04 44 3A 5C 53`
- `App{10, 5, 12, None, 0, 1024, "D:\G"}` = `1C 00 0D 00 0A 00 00 00 05 0C 00 00 00 00 00 00 00 00 00 00 04 00 00 00 00 00 00 04 44 3A 5C 47`
- `RowState{10, 5}` = `05 00 0E 00 0A 00 00 00 05`; `Done{7, 10, Eula, 0}` = `0A 00 0F 00 07 00 00 00 0A 00 00 00 01 00`
- `Watch(App(10))` = `05 00 8A 00 02 0A 00 00 00`; `Change{7, Install, 10, 0}` = `0D 00 8B 00 07 00 00 00 01 0A 00 00 00 00 00 00 00`

## 4. Core calls (owner 2)

### 4.1 Closed list
All on `IClientAppManager` (slot 43, `IClientAppManagerMap`), found by name, `extern "system"`, `this` first. Never pass null for an out pointer. "Mark" is the number that the wrapper writes before and after its arguments [B1; the seven that the second tool compared are B].

| Method | Form | Marks | Evidence and trap |
|---|---|---|---|
| `SetDownloadingEnabled` | `(u8) -> u8` | C5C057CD, C803F66F | [B]. We send **0 only**. 1 also lifts the block while a game runs |
| `GetDownloadingAppID` | `() -> u32` | AE86F2E8, B0CC4A91 | [B1]. 0 = none |
| `InstallApp` | `(u32 app, i32 folder, u8 = 0) -> i32` | DD9AF16D, DFC08995 | [B]. Switches downloads on for every app |
| `ChangeAppDownloadQueuePlacement` | `(u32, i32 = 1) -> u8` | 9BD943AA, 9E23C668 | [B]. Only 1, "First". The same effect. 6, "Paused", is stored and stops stock Steam too, so it is never sent |
| `StartValidatingApp` | `(u32) -> u8` | 507803D3, 52A77423 | [B]. The same effect |
| `UninstallApp` | `(u32) -> i32` | 4505E2C8, 47312407 | [B]. 0 can also mean that nothing was deleted |
| `SetDownloadThrottleRateKbps` | `(i32, u8 = 1) -> u8` | 7BDD20A3, 7E39D9AB | [B]. 1 = this session only, not stored. 0 to 100,000,000, never -1 |
| `GetDownloadThrottleRateKbps` | `(u8 = 0) -> i32` | 1F585F34, 21B5573D | [B1]. 0 = the stored setting |
| `GetUpdateInfo` | `(u32, *mut [u8; 248]) -> u8` | 27B7A56B, 29EB83CD | [B], size 0xF8 |
| `GetDownloadStats` | `(*mut [u8; 540]) -> u8` | 5AF3472C, 5D37E1D2 | [B], size 0x21C. **Read bytes 4 to 7 only.** From 0x14 on it can hold the SteamID and name of another PC |
| `GetAppContentInfo` | `(u32, u8 installed, *mut u32, *mut u32, *mut u64, *mut u64) -> i32` | F3C5DFD0, F5E68BE4 | [B]. **The result is the folder index** (with 1), -1 = unknown app. The two u32 are build id and time. The build id is compared with the `.acf`. First u64: the total, on disk with 1, needed with 0. Second u64: a part that the first already contains, so never add them |
| `GetAppInstallDir` | `(u32, *mut u8, i32) -> i32` | 369A58D4, 38C4DD10 | [B]. Length with NUL; nothing is copied if that is more than the size. Find the NUL ourselves |
| `GetNumLibraryFolders` | `() -> i32` | AB50EB23, ADA5C40B | [B1]. The index range can have holes |
| `GetLibraryFolderPath` | `(i32, *mut u8, i32) -> i32` | F27C5D44, F4D27131 | [B]. Valid only if 0 < result < size |
| `BIsLibraryFolderMounted` | `(i32) -> u8` | E13F518F, E396DF82 | [B1] |

- Already used: `GetAppInstallState`, `GetInstalledApps`, `GetAppData`, `NumGamesRunning`.
- `GetDownloadingAppID` carries the brake, so owner 2 checks its form and meaning once more with an own disassembly before the brake lands.
- The [B1] forms of this table were read out again from the wrappers while writing this spec: argument and result sizes agree with the table. They only read. Their meaning is checked by **[T-1]**.
- **Never resolved**, in addition to Phase 2: `MoveApp`, `RemoveLibraryFolder`, `AddLibraryFolder`, `ForceInstallDirOverride`, `SetDebugInstallDir`, `MarkContentCorrupt`, `RunInstallScript`, `ShutdownApp`, `BuildBackup`, `BuildInstaller`, `RestoreAppFromBackup`, `SetAppAutoUpdateBehavior`, `SetGlobalAppUpdateBehavior`, `SetAppDownloadQueueIndex`, `SetActiveBeta`, `SetDlcEnabled`, `SetLocalAppConfig`, and `BGetLibraryFolderInfo`. *Why the last one:* it sends raw pointers through the pipe and does not check them [B]. Windows tells us the free space instead.
- `NEVER_RESOLVED` lists three names that this DLL does not have: `VerifyApp`, `SetAppConfigValue`, `GetCachedJWT` [B1]. Keep them, and add the real ones above. The unit test compares the code with this table.

### 4.2 Which build may do what
`Core::reach()`:

| Reach | Condition | Allowed |
|---|---|---|
| `Change` | `Trust::Tested`, and every method of 4.1 is there with both marks | everything |
| `Hold` | the first two methods are there with both marks | the brake of section 6 |
| `None` | otherwise | nothing. As in Phase 2 |

- **Marks:** search the first 1,024 bytes of the wrapper, inside `.text`, for the four bytes of each number. For the two structures also `41 B8` and the size as u32. All of them lie within the first 0x160 bytes today [B1].
- *Why `Hold` departs from the `Tested` rule:* sending 0 can only stop something, and without it every Steam update would let the core start updates by itself. Whether each change of parameters changes the marks is [G], so nothing else relies on them alone.
- A missing method is never a `Refusal`.

### 4.3 API
```rust
pub enum CoreEvent { .., AppState { app: u32, old: u32, state: u32, error: u32 }, Transfers { on: bool } }

pub struct Progress { pub part: Part, pub done: u64, pub total: u64, pub error: u8 }
pub struct Facts    { pub state: u32, pub why: Why, pub can: u8, pub needed: u64, pub on_disk: u64, pub path: String } // no Debug
pub enum Order  { Install { app: u32, folder: u16 }, Go(u32), Verify(u32), Uninstall(u32), Limit(u32) }
pub enum Answer { Sent, No(Why, u8) }

pub trait Core { /* as before, plus: */
    fn reach(&self) -> Reach;
    /// Sends SetDownloadingEnabled(0), always, whatever the core says about it.
    fn hold(&mut self) -> Result<(), CoreError>;
    fn downloading(&mut self) -> Result<u32, CoreError>;
    fn app_state(&mut self, app: u32) -> Result<u32, CoreError>;
    fn progress(&mut self, app: u32, act: Act) -> Result<Option<Progress>, CoreError>;
    fn rate(&mut self) -> Result<u32, CoreError>;
    fn folders(&mut self, out: &mut Vec<Folder>) -> Result<(), CoreError>;
    fn facts(&mut self, app: u32) -> Result<Facts, CoreError>;
    /// Makes all checks of section 5 again, then the one call.
    fn order(&mut self, order: &Order) -> Result<Answer, CoreError>;
}
```
*Why the checks sit in the core crate:* the host cannot forget them, and no path has to leave the crate for them.

- **Callbacks:** 1270006 gives `AppState`: app at 0, old state at 4, new state at 8, error at 12, 16 bytes [B: the core registers these fields under their names; the length was also seen live, L]. 1270009 gives `Transfers`: the byte at 0, 144 bytes [B]. With another length: `Transfers { on: true }`, so that the brake looks for itself. Both ids, and 1270010, no longer give `LibraryChanged`: during a download each window would read the whole library again every 10 s.
- **Progress:** from `GetUpdateInfo`: pairs of u64 done and total at 0x50 + 0x18 * i. `Verify` uses i = 0 (`Check`). Otherwise i = 2 (`Download`) until done = total, then i = 3 (`Finish`). The error is the u32 at 0x3C. The offsets of 2, 3 and the error have two readers [B], that of 0 has one.
- **Plausible or unknown:** done <= total < 2^53, error <= 57, folder index inside the range. If not: `None`, and the window shows no number.
- **Time:** `facts` runs on `fs-core`, and a takeover waits for it. So the manifest check of `facts` only seeks from section to section and reads the second one, never the data, and only if the state has 4. `order` reads them in full, with the limits of section 5. More than 512 manifests: `Files`.
- **Buffers:** raise `SPARE` to 4,096 bytes for structures and paths. Path buffers hold 1,024 bytes. Paths must be valid UTF-8 and absolute.
- **Free space:** `GetDiskFreeSpaceExW`, bytes available to the caller. A folder is `usable` if it is mounted and that call works.

## 5. Checks before each order (owner 2, `guard.rs`)

Common: `reach` is `Change`, signed in, `NumGamesRunning` is 0 and known, else `GameRuns`. Bits of the install state [B]: 1 uninstalled, 2 update required, 4 installed, 0x10 update optional, 0x40 shared only, 0x100 running, 0x400 started, 0x800 uninstalling.

| Order | Further checks, in this order | Answer if not |
|---|---|---|
| `Install` | the core knows the type of the app | `State` |
| | state is 0 or 1. Anything begun goes through `Go`, or it could end up in two folders | `State` |
| | no licence: `GetAppData` gives nothing for `common/eulas/<n>/id` and `/url`, n = 0 to 9 | `Eula` |
| | no DLC that the account owns has a licence; the list is `extended/listofdlc`. Unknown counts as yes. For an app that the account does not own, every DLC counts | `Eula` |
| | the core would not uninstall another app for it: `config/replaceinstalledappid` is empty [B]. Also for `Go` and `Verify` | `Unsupported` |
| | folder usable; `config/installdir` is known, is no link, and no other `.acf` of this library folder names it. What an earlier install of the same game left there is no reason to refuse: the question says that such files can be replaced | `Folder` |
| | size needed is known: the first size of `GetAppContentInfo` with 0, not 0 | `NoSize` |
| | free space >= size + 5% + 1 GiB | `Space` |
| `Go` | state has 2, 0x10, 0x200 or 0x400, and not 0x800. If 4 is missing: the licence check too | `State`, `Eula` |
| `Verify` | state has 4 and none of 0x6F901 [B] | `State` |
| `Uninstall` | state has 4 and none of 0x6F9E3 [B] | `State` |
| | the install folder exists and is a direct child of `<library folder>\steamapps\common`, without `..`, and is no link or junction | `Folder` |
| | no library folder has a path that we cannot use | `Folder` |
| | no other `.acf` in any library folder names the same folder, one inside it or one around it, also through links, and none names this app under `SharedDepots` | `Shared` |
| | no app under `SharedDepots` of this app has the bit 0x40 or gives no state | `Shared` |
| | `StateFlags` in the `.acf` has 4 and none of 0x6F9E3, and `buildid` is the one of `GetAppContentInfo` | `Files` |
| | **every manifest is there and whole** | `Files` |
| | only in `order`: field 9 of the second section is the CRC-32 of length and data of the first. At most 64 MiB and 1 s | `Files` |

**Why other apps decide too.** An uninstall reaches further than the clicked game [B, two readers]. If the game borrowed depots from an app with the bit 0x40, "shared only", the core uninstalls that app as well, and its own missing manifest would cost its whole folder. We refuse instead of asking about two games.

**Why the manifests decide.** Normally the core deletes only the files that the manifests name, and leaves what the game made itself. If one manifest is missing or unreadable, it deletes **the whole install folder** [B], with every save and mod in it. So:
1. Read `<library folder>\steamapps\appmanifest_<app>.acf`, at most 1 MiB. Take each `manifest` under `InstalledDepots`. None, or anything unexpected: `Files`.
2. For each one `<Steam>\depotcache\<depot>_<manifest>.manifest` must exist and be a chain of sections: `D0 17 F6 71`, `BE 12 48 1F`, `17 B8 81 1B`, each with a u32 length and its data, then `AB 15 C4 32` as the last four bytes. Field 4 of the second section, "file names are encrypted", must be 0 or missing.

On the PC of the owner every installed app passes the first step, and every file in `depotcache` has that form [L]. The question of 9.4 still warns: the core reads the lists again later.

**The licence check must not fail open.** The core installs without asking [B]. In Steam's own app data every list that is not empty has an entry with a number from 0 to 3, many have none with 0, and all entries have `id` and `url` [L]. So trying only 0 would fail open. Nested keys of `GetAppData` work [L]. That these exact keys answer is **[T-1]**. Until then the gate below stays shut. An entry that is optional or meant for another country is refused as well: that costs a trip to Steam, not a licence that nobody saw.

**Gates:** `const PROVEN_LICENCE`, `PROVEN_DOWNLOAD` and `PROVEN_UNINSTALL` in `core/src/content.rs`, each false until its live tests passed. **All three are open since 2026-12-30** (see the report). With the real core a shut gate answers `Unsupported`, and `can` lacks the bit. The only exception is a run with `--content-test`, which refuses every app but the test app. An `attended` build alone opens nothing. `PROVEN_LICENCE` opens after T-1, `PROVEN_DOWNLOAD` after T-1 and T-3, `PROVEN_UNINSTALL` after T-1 with every installed app removable and the longest check well below 1 s, and T-3 with the extra file kept in both rounds and no other app changed. `Install`, and `Go` without the bit 4, need the first two. Update, Verify of an installed game and the speed limit need only `PROVEN_DOWNLOAD`.

## 6. The brake (owner 3)

**Facts [B].** The switch for downloads is in memory only and starts off. But the scheduler of the core puts an app at the front of its queue by itself if the user gave it high priority in stock Steam, and in some rarer cases. That switches downloads on for everything. **The Phase 2 build has the same hole.** The switch cannot be read: `BIsDownloadingEnabled` also says no while a game runs. So we never ask, we send.

`allowed` = the app of the running job, plus 228980, the shared redistributables that the core adds to installs. Empty without a running job.

1. `hold()` at every change to `In` while no job runs, and at the end or pause of each job. Not before the first `In`: the switch starts off, and the scheduler queues nothing by itself while signed out [B].
2. In **every** step after the first `In`, also in the loops of 7.6 and while the connection is lost, ask `downloading()`. If it is not 0 and not allowed: `hold()`, then rule 4. If no job runs, also `hold()` after a step with `Transfers { on: true }` or an `AppState` that gains 0x100. At most one `hold` per step. While the same app goes on, at most one per 50 ms: steps can follow each other without a pause.
3. *Why ask although there are events:* on an untested build the numbers of the events may have changed. It is one call on a tick that happens anyway, so it adds no wakeup. T-2 measures the CPU.
4. Another app pushed itself in front of our job: wait until `downloading()` is 0, at most 10 s, then `Go` for our job again. At the third time within 10 minutes, or after those 10 s, the job fails with `Foreign`.
5. `held` is set in `Downloads` for the rest of the run once `downloading()` named an app that is neither allowed nor the last job's. A late event of our own job must not set it.
6. An error in `hold` is logged once. Nothing else follows from it.
7. **Crash guard:** at the first `In` of a process `Risk::Content` replaces the mark `SignIn` before the first `hold`, and is cleared after the next step. Otherwise a build that crashes in `hold` would crash at each start.

A stray start lives at most about 1.1 s plus the time that the core needs to stop. It can leave 0x400 "started" in that game's file, and stock Steam then continues it. This is accepted. **Never** lower a game's priority or pause it to prevent that: both are shared settings.

**Our own switch has a side effect.** While it is on, the core also looks for updates of all other games [B]. They can then get the mark "update required", as in stock Steam, and one of them can start. Rule 2 cuts it off.

With `Reach::None` there is no brake. The Downloads tab says so.

## 7. Host (owner 3)

### 7.1 Queue: ours, not Valve's
A `VecDeque` of at most 32 jobs in memory. Only the first one is given to the core. The next one follows after the core is idle again.

*Why:* the core's own queue holds foreign entries, its order cannot be read back reliably, and pausing one app there is stored for stock Steam. Our pause is only the switch.

| Job | Order | Finished when |
|---|---|---|
| Install | `Install`; after a pause `Go` | see below |
| Update | `Go` | see below |
| Verify | `Verify`; after a pause `Go` [T-3] | see below |
| Uninstall | `Uninstall` | state is 0 or 1 |

- **Active** means: an `AppState` of the app had 0x100, or `downloading()` named it. Events are queued, so a short job is seen too.
- **Finished:** the job was seen active, the state has 4 and none of 2, 8, 0x100, 0x400, 0x800, and `downloading()` is 0 or foreign. Without "seen active" a job never counts as finished: a Verify that did not start looks exactly like one that found nothing.
- **Failed:** the core refused (`Steam` with its code); not active within 60 s (`NotStarted`); active before, then inactive for 30 s and not finished (`Steam` with the error of `Progress`, which is not a fault for 2, 3 and 4: then `Go` once more, after that `Steam`). The disk faults 10, 11, 12, 15, 30, 37, 38, 39 and 43 do not pass by themselves, so they are told after 3 s. Whenever a job gives up its order to get another one later, `hold()` is sent first.
- **Uninstall** is accepted only if no other job waits, runs or is paused, otherwise `Busy`. *Why:* behind a long download it would delete hours after the question. It runs with the switch off, and cannot be paused. While it runs, every other `Change` for an app gets `Busy`. It cannot be removed once it runs (`Busy`). It gets 280 s, because the core waits up to 250 s for the game's uninstall script [B]. Afterwards bit 4 still set: `StillThere`. Bit 0x40 set: `Shared`, nothing was deleted because other apps need it. If the core drops the bit 0x800 and the game is still there 10 s later, that is `StillThere` too; T-3 checks this assumption. Once the core has the order, the job stays in the list until it has ended, also when the sign-in is lost for good or a content call fails. After such an error only the state of that app is still asked for, and an unknown state counts as still uninstalling.
- **All these clocks stand still** while the job is paused, a game runs, or the connection is lost. Not that of an uninstall: Quit is denied meanwhile, so there must be an end.
- Bit 0x40 is tested before bit 4: the core keeps both if other apps still need the files.
- A new job replaces an ended one of the same app, so that a line in the window always means one job.
- A finished or failed job stays in the list until it is removed, or until the process ends. The next job starts after a finished or failed one.
- **Pause** stops the switch and keeps the queue. **Resume** goes on. **Remove** takes a job out; if it runs, `hold()` first. What was downloaded stays on the disk, and stock Steam may finish it. **First** puts a job directly behind the running one. `First` and `Remove` for an app without a job answer `State`; `Pause` and `Resume` always answer `None`.
- A game that starts meanwhile: `hold()`, `Run::GameRuns`, and go on when no game runs. Asked once per second while a job runs or waits for this.
- The queue is never stored and never passed to a successor. *Why:* after a hand-over stock Steam may already have done the work, and rule 1 wants a click.

### 7.2 Threads, commands, ticks
- `fs-core` makes all calls. Command bit `CONTENT = 512`. `Shared` gains: a FIFO of 16 `Change`s with their window number (full: `Done(QueueFull)` from main), the `Watch`, an `AtomicU32` for `QUERY_DOWNLOADS`, and one slot for output.
- While the FIFO is not empty the next wait is 0, or each click would take a tick of 1.1 s.
- Order per tick: force quit, quit, takeover, core step, **brake**, sign-in, library, then at most **one** `Change`, then the job.
- Output is a list of messages in the slot, the newest `Downloads`, `Folders` and `App` replacing older ones. `WM_CORE` gains 6 = content. Main sends all of it as one item of the queue (`Outgoing::Many`), so the hang rule for the window stays valid.
- Tick **250 ms** while a job runs or an uninstall is under way, else 1100 ms. *Why:* parts of the core may only move on in `RunFrame` [G]. T-3 compares it with 1100 ms.

### 7.3 What the window gets
- After every greeting: the full `Downloads` and `Folders`. Closing the window, or `CoreAuth` leaving `In`, sets `Watch::Nothing`. A lost connection does not. The window sends its `Watch` again when it becomes `In`.
- `Watch::Downloads`: `Downloads` at each change, and once per second while a job runs. `Folders` once, and after each job.
- `Watch::App`: `App` and `Folders` at once, and `App` again after an `AppState` for that app, at most once per second. If the running job is for that app, also `Downloads` once per second, so that its progress moves on the game page.
- After every accepted `Change`: `Downloads`, whatever is watched, so that a game page never offers a button for a job that is already in the list.
- Unwatched: only `Downloads` when a job begins, ends or stops, and `RowState`. Progress is then not read at all.
- `RowState` after `AppState`, at most one per app and tick. The window ignores it for an app without a row. Install and uninstall need no new reading of the library.
- Without a window nothing is posted, except when `QUERY_DOWNLOADS` changes. The tooltip then adds "downloading" or "downloads paused". No name.

### 7.4 A `Change`
Main checks only the queue length and that the core is `Ready` (else `State`). `fs-core` does the rest: `Blocked`, `SignedOut`, `Busy` (this app already has a job, or the rule for uninstalls in 7.1), then `facts()` for a first answer, then `Done`. The checks of section 5 run **again** directly before the call, perhaps minutes later. A folder index is only valid for the picture that the window had, so `Install` also keeps the path of the folder and compares it again. `Uninstall` is accepted only if the last `App` that went to this window was for this app, and the path in it is the one that `facts()` gives now and again directly before the call. Otherwise `State`: the user confirmed another folder.

A `Change` of a window that is gone, or that waited while a Quit, takeover, sign-out or loss of `In` came, is dropped. If the window is still there, it gets `Done(SignedOut)`, or its buttons would stay disabled. A lost connection answers `SignedOut` too. A click never survives into another process.

### 7.5 Crash
- `Risk::Content` is written directly before each `order` and cleared 10 s later, or at a normal stop. If another mark exists, the order waits until it is gone: `SignOut` must never be lost, and an order without a mark could crash at each start.
- Found at start: `Blocked` for every `Change` of this run, no `hold`, and `reach` is reported as `None`, because the crash may have been in `hold`. Sign-in and library work. The next start is normal again.
- After a crash in the middle the core's own files hold the progress. fasteam starts nothing. The app shows "Not finished", and one click continues.
- An `Err` from any content call: every job fails, except an uninstall that the core has begun (7.1). Content stays off for this run (`Blocked`), the core stays.

### 7.6 Quit, takeover, sign-out, end of session
All of them first delete the stored session if a Sign out is waiting (`last_sign_out`), then drop the FIFO and the queue, then `hold()`, then step at 50 ms until `downloading()` is 0 and the job's app has no bit 0x100, then log off as before.

| Case | Longest wait for the stop | Then |
|---|---|---|
| Quit | 3 s | log-off at most 5 s; the watchdog stays at 10 s |
| Takeover | 1.5 s | log-off at most 1 s; the watchdog stays at 5 s |
| Force quit, end of session | 1 s | log-off at most 2 s |
| Sign out | 3 s, inside `Leaving`, as a state and not as a loop, so that Quit and takeover still get through | as Phase 2 |
| Sign-in lost for good (`Out`, `Held`) | none: `hold()`, then `LogOff`. The queue is dropped, except an uninstall that the core has begun | as Phase 2 |

- If stock Steam starts while a Quit or Sign out waits for the stop, the limits of the takeover apply from then on, as for the log-off.
- *Why stop first at a takeover:* two cores that write one folder are worse than one more second. Without a job nothing changes, so the times of L-7 stay.
- **Quit during an uninstall** is denied with `Denied(Busy)` and a balloon: "A game is being uninstalled. Quit when it has finished." `WM_CORE` says which of the two denials it is. **Sign out** during an uninstall is denied in the same way. This also holds after the sign-in was lost for good and after an error of a content call. There is no forced Quit here, because the core does answer; the 280 s limit ends the wait, and the end of the Windows session is never denied.
- **Takeover during an uninstall** cannot be denied. The wait of 1.5 s applies, then we close. Whether the core finishes the deletion inside `Shutdown` is unknown (section 14).
- Quit from the tray does not ask: a stopped download loses nothing [L: Steam's log shows it staying in the schedule and running on]. The window asks (9.4).
- The connection drops: the job waits. No `hold`, the core retries. Back `In`, rule 1 of section 6 leaves the switch alone for a running job; if the job is not active 30 s later, one `Go`. If the sign-in is lost for good (`Out`, `Held`), the queue is dropped, except an uninstall that the core has begun.

### 7.7 Speed limit
Kept in memory. `Limit(kbps)` sends that number with "session only". `LIMIT_OF_STEAM` sends the stored setting, as read once at start, again with "session only"; a stored value below 0 counts as 0. A new process has no limit of its own.

## 8. Logging (all owners)

**Never:** app id, name, path, folder index, size, free space, rate, limit, number of jobs, manifest numbers. A size alone can identify a game. Do not wrap any of them in `Count`.

Events: `dl.reach reach`, `dl.held ms` (from the event to `downloading() == 0`), `dl.hold_failed op code`, `dl.order act result ms`, `dl.refused act why`, `dl.end act why code`, `dl.stop ms done`, `dl.blocked`. `result` and `code` are numbers of Valve's error list. `Act`, `Why` and `Reach` have `code()`.

The Rust names stay `Install` and `Uninstall`. Valve's names appear only in `core/src/content.rs` and in the tests, or the search of 11 becomes useless.

## 9. Window (owner 4)

### 9.1 Tabs
**Games**, **Downloads**, **Account**, **About**; `Ctrl+1` to `Ctrl+4`. Use an enum `Tab`, no numbers. Downloads shows the page of Games ("Sign in first." plus status) while nobody is signed in.

A `Change` must not go through `App::act`: that sets `busy`, which only `Auth` or `Denied` clears, and would lock Sign out. Keep a small list of open request numbers; the buttons of that app are disabled until its `Done`, or until the sign-in ends. A new window starts without open requests and never repeats one.

### 9.2 Game page
Inside Games. Enter, double-click or the button **Details** opens it; Back and Escape return to the same row and scroll position, which therefore live in the global `Library`. It sends `Watch::App`.

It shows cover, name, state, playtime, last played, size on disk or size needed, folder, and the buttons that `can` allows: **Install**, **Update** (or **Continue** for `PARTLY`), **Verify files**, **Uninstall**. Without a button, the text of `why` stands there. No button for starting the game. While the app has a job, its progress stands there with **Pause** and **Remove from queue**.

### 9.3 Downloads tab
- Top: "Downloading at 12.4 MB/s", "Paused", "Waiting until the game is closed" or "Nothing is downloading"; **Pause all** or **Resume**; a ComboBox **Speed limit**: "As set in Steam", 5, 10, 25, 50, 100, 250 Mbit/s, with "Applies until fasteam closes."
- List: name, what is done, `ProgressIndicator` with a fixed value, "1.2 of 8.0 GB", state or error, **Do next**, **Remove**. An id without a row is "Other Steam content".
- Below, from the window's own table: **Updates and unfinished installs**, each with **Update** or **Continue**, and **Update all**, which sends the next `Change` only after the `Done` of the one before, and stops at `QueueFull`. Otherwise many answers at once would fill the pipe queue, and the host would take the window for hung. Text: "This list can be out of date. Steam looks for updates only while it is open."
- Below: **Library folders**: path, free and total space. "Add or remove folders in Steam."
- `held`: "Steam wanted to update something by itself. fasteam stopped it." `Reach::Hold`: "Installing does not work with this Steam version yet." `Reach::None`: the same, plus "Steam's core may update games by itself."
- No animation. Redraw at most once per second.

### 9.4 Questions, inside the page, focus on Cancel
| Before | Text | Buttons |
|---|---|---|
| Install | "Install <name>?" Folder as a ComboBox of usable folders, first the one with most free space. "Needs <size>. Free: <size>. Files that are already in the game's folder can be replaced." | Install, Cancel |
| Verify | "Check the files of <name>? Changed or missing files are downloaded again. Mods can be lost." | Verify, Cancel |
| **Uninstall** | **"Uninstall <name>? This deletes the game's files in <full folder path>. Saves, mods and Workshop content can be lost. Steam also runs the game's own uninstall program, if it has one."** | Uninstall, Cancel |
| Remove a running job | "Stop <name>? What was downloaded stays on the disk. Steam may finish it later." | Stop, Cancel |
| Quit or Sign out with a job that runs, waits or is paused | "There are unfinished downloads. They stop now, and Steam or fasteam can continue them later." | Quit or Sign out, Cancel |

- The uninstall question appears only with a name and the complete path. Without either, no Uninstall button. Names have a letter font by script, as in the library.
- If the app, its state or its path changes while a question is open, the question closes.
- Update, Continue, Pause and Do next do not ask. The update is a click on exactly that game.
- **A click acts only on what stood there when the user aimed.** For 500 ms after rows or buttons have moved, pointer clicks on them do nothing. *Why:* the host answers within milliseconds, and the second click of a double click hit the button of another game.
- Enter never triggers the deleting button, unless the user moved the focus there.

### 9.5 Texts
| Why | Text |
|---|---|
| Eula | This game has a licence agreement. Install it once in Steam, where you can read and accept it. |
| NoSize | Steam has not told the size yet. Try again in a moment. |
| Files | fasteam cannot tell which files belong to this game. Verify it, or uninstall it in Steam. |
| Busy | This game is already in the list, or something else has to finish first. |
| GameRuns | Close the running game first. |
| SignedOut | Not connected to Steam. Sign in, or wait until the connection is back. |
| Unsupported | This does not work with this Steam version yet. |
| State | Steam does not allow this at the moment. |
| Folder | The folder of this game or library cannot be used. |
| Space | Not enough free space on this drive. |
| Blocked | Something went wrong with a download. Quit fasteam and start it again. |
| QueueFull | The list is full. |
| Foreign | Steam keeps starting another update. Open Steam to finish it. |
| NotStarted | Steam did not start this download. |
| StillThere | The game is still installed. Look at it in Steam. |
| Shared | Other Steam content uses these files, or this game's. Uninstall it in Steam. |

`Denied(Busy)`: "A game is being uninstalled. Wait until it has finished."

For `Steam`, by Valve's code [B], always with "(code N)":

| Code | Text |
|---|---|
| 5 | Your account does not own this. |
| 6, 7, 21 | No connection to Steam's download servers. |
| 10, 11, 37 | The disk could not be read or written. |
| 12, 43 | Not enough free space on this drive. |
| 13, 31, 36, 42 | Files are damaged. Verify the game. |
| 15, 30, 38, 39 | Windows does not allow writing to this folder, or a file is in use. |
| 16 | The game is running. |
| 20 | Steam is still busy with this game. |
| 24, 25, 26, 40 | This is not available for you at the moment. |
| 45 | Family settings do not allow this. |
| anything else | Steam reported an error. |

The public lists and the binary disagree from 48 on, so no text depends on those.

Row states gain "Not finished" (`PARTLY`), "Downloading" and "In the queue". In the phase's README and texts the warning "Quit fasteam before you play" stays.

### 9.6 Accessibility
Roles and labels as in Phase 2. The progress of a row is one label, "Name, downloading, 15 percent". Only a change of state is a live message, never a percentage.

## 10. Mock (owner 2)

State is a few counters in memory. The mock never writes a game file and ignores real folders. Reach is `Change` although the trust is `Unknown`, and the gates of section 5 do not apply.

**Facts per app** from its number n, on top of Phase 2's formula: n = 7 has a licence; n = 8 has no size; n = 3 lacks a manifest; n = 1 can be installed; n = 9 needs an update; n = 6 is a plain installed game; n = 12 is still needed by others (`Shared`). Only these numbers are special; every other app follows its install flags. Two folders: `X:\Mock` with much space, `Y:\Mock` with 10 MB.

| Key | Default | Effect |
|---|---|---|
| `reach` | `change` | `none`, `hold`, `change` |
| `size_mb` | 100 | size of every job |
| `dl_mbps` | 800 | speed in Mbit/s. A `Limit` applies |
| `dl_fail` | `none` | `disk` (12 at half), `net` (21), `locked` (39), `silent` (accepted, nothing happens), `error` (the call gives `Err`) |
| `foreign` | 0 | the core starts another app by itself this many times, first 2 s after `In`, then 1 s after each stop |
| `stop_ms` | 100 | time from `hold` until nothing downloads |
| `uninstall_ms` | 200 | time that an uninstall takes |
| `job` | 0 | 1: the host queues an update of app n = 9 at `In`. Mock only, for the benchmark |

`hang` accepts `content`: the call inside `order` never returns. `games` can also be set while running through the file `games` in the instance folder.

## 11. Benchmark, CI and static rules (owner 1)

**Lifetime C**, mock with `signed_in=1,apps=2000,job=1,size_mb=1000000`:

| Scenario | Steps | Private | Commit | CPU | Our wakes/s |
|---|---|---|---|---|---|
| `dl-tray` | a job runs, no window | 5 MB | 8 MB | 0.20% | 5.0 |
| `dl-open` | the same, Downloads tab open | 20 MB | 28 MB | 0.50% | reported |
| `dl-after` | second run with `job=1,size_mb=2000`: wait until `QUERY_DOWNLOADS` is 0, settle, no window | as `in-tray` | as `in-tray` | as `in-tray` | as `in-tray` |

The limits of `dl-tray` and `dl-open` are assumptions. If the first honest measurement misses one, change it once, with the numbers in the report. **Limits of idle scenarios do not change**: the signed-in tray stays inside 100 MB, 150 MB, 0.5% CPU and 1 own wakeup per second with the real core. An idle run ends with exit 2 if `QUERY_DOWNLOADS` is not 0, and a test in `tests/gate.rs` proves that. No new must-fail run: `tick_ms=50` already catches a tick that stays fast. A download with the real core has no budget: it is reported. Time limit of the `release` job: 45 minutes, of `check`: 30. A job `attended` lints and tests the code of the live tests.

- **`pe`:** two lists. The window may hold no name of table 4.1 and none that is never resolved. The host may hold the names of 4.1, nothing else. `LaunchApp` stays forbidden in both, with the known key names as exceptions.
- **`check-repo.ps1`:** the label `Install` is allowed now. "Play", "Launch" and "Start game" stay forbidden. Correct the text on top of the script. New: fail on tracked files named `appmanifest_*.acf`, `*.manifest` and `libraryfolders.vdf`, except made-up ones under `crates/core/tests/data`.
- **README:** what the program can do now, that it holds back Steam's own updates while it runs, what uninstalling deletes, what is left to Steam, `risk.bin` for this phase, the new mock keys.

## 12. Tests and order of work

No test may contact a network, open the real core, read a `Software\Valve` key, or touch a real Steam folder.

- **ipc:** round trip, golden vectors, every limit, 100,000 random buffers, no private text in `Debug`.
- **core:** calls against `FakeImage` with recorded arguments: the third argument of `InstallApp` is always 0, the second of the throttle always 1, placement is always 1, the switch is only ever 0. One mark wrong, one method missing, another structure size, each `Trust`: right `reach`, no call. Every row of section 5, each check failing alone. Made-up `.acf` files and manifests: missing, empty, cut at every section, encrypted flag, depot without manifest, 1 MiB + 1, `..`, a drive root and a junction as install folder, two games with one install folder. Implausible numbers. Overrun.
- **host rules (pure):** tables for "finished" and "failed", brake, order of the queue.
- **host (mock):**
  - Quit, takeover, sign-out, end of session and loss of the window, each during download, pause, verify and uninstall; a takeover ends within 5 s
  - a `Change` in the same tick as each of them is dropped
  - `foreign=1` without a job is cut off and nothing else changes; `foreign=9` with a job ends in `Foreign`; the shared redistributables are not cut off
  - `silent` ends in `NotStarted`; `error` leaves sign-in and library working
  - killed inside `order`: next start `Blocked`, still signed in; the one after is normal; a `SignOut` mark is never overwritten; killed inside the first `hold`: the next start signs in and does not call it
  - a Verify that never starts ends in `NotStarted`, not in "finished"; a lost connection fails no job and does not stop it
  - Sign out and Quit during an uninstall are denied; an uninstall whose path changed since the question is refused
  - 32 `Change`s one after the other take less than 5 s without a job
  - pause, resume, pause in one tick keep their order; the 17th waiting `Change` gets `QueueFull`
  - a slow reader gets everything; a new window gets the full picture; 50 windows leave handles unchanged
  - a job without a window finishes, and the tick goes back to 1100 ms
- **window (headless):** both pages at both sizes and themes, focus on Cancel, Enter does not delete, the uninstall question holds name and full path, no lasting `busy`, an entry without a row, one row patched without losing scroll or selection, every `Why` has a text.
- **Privacy:** the Phase 2 test plus a marker folder path and a marker size; neither in any log or command line.

**Order**
1. Owner 1 lands section 3 and `Risk::Content`. Owner 2 lands the trait, `reach`, `hold`, `downloading`, the two events and a mock that compiles.
2. **Owner 3 lands the brake as its own commit.** It repairs the shipped Phase 2 code. Until `RowState` exists (step 3), `AppState` still counts as `LibraryChanged`, or the list would stop following changes.
3. Owners 1 to 4 in parallel against the mock.
4. Integration, CI green. 5. Review: one reviewer for everything that deletes, one for brake, takeover and Quit, one for this spec against the code. 6. Live tests. 7. Gates, report.

## 13. Live tests, without any step by the owner

They use the saved sign-in and need no scan, password or click. The owner left the choice of such tests to us on 2026-12-30. **T-1, T-2 and T-6 may run on that. T-3 to T-5 install software on his PC, if only a test app, so the lead asks him once before the first of them.** The person or agent who runs them closes stock Steam in the normal way, only if no game runs, nothing is downloading, and nobody has used keyboard or mouse for 10 minutes, and opens it again afterwards. T-3 to T-5 download up to about 2 GB: not on a metered connection. They start within 10 minutes after stock Steam was closed, so that Steam itself has just looked for updates. If the saved sign-in is not accepted: stop, no new sign-in.

**Harness.** `attended` build, host argument `--content-test=<name>`, a fixed script on `fs-core`, no window. A successor never gets the argument, and the tester ends it with `--quit`. In such a run `order` refuses every app but the **test app**: the first of 1007 (Steamworks SDK Redist) and 480 (Spacewar), public ids that belong to no game library, that is not installed, already belongs to the account, has no licence agreement and needs less than 500 MB [G that one fits]. None fits: T-3 to T-5 are recorded as not possible. **Never add a licence to the account, and never use a real game instead.** The test app is uninstalled only if this run installed it, or if the note in fasteam's data folder says that an earlier test did. The note is written directly before the first install and deleted once the state is 0 or 1.

A content test acts as with `--tray` and never opens a window. If another fasteam runs, it ends with exit code 4 and tests nothing. It begins when the core names apps of the account and has reported nothing new about apps for 5 s, at most 60 s after the sign-in. If the note names an app that is not in state 0 or 1, an install run ends with `clean-first`. A lost sign-in, or a measurement without a connection for over 60 s, ends the run. An early end pauses the job and sends `hold()` at once, unless an uninstall runs.

**Before and after every test** the harness reads all `appmanifest_*.acf` files. Before: no app may have the bits 2, 8, 0x100, 0x200 or 0x400, or T-3 to T-5 do not run, because our switch could start that update. After: every other app is still installed, with the same build and installed depots (yes/no). Its state may have gained "update required" (section 6). 228980 is reported apart, because an install can update it. The comparison ends before stock Steam starts again, as that may update games by itself. The same files are read again before each install, update and verify; if another app or folder changed, or an app has one of these bits, the run ends. Free space at least 10 GB. Output `probe.content.*`: yes/no, ms, Valve's codes, whole percentages, and for the test app only: rate and memory.

| # | Test | Record | Stop if |
|---|---|---|---|
| **T-1** | `read`: `reach`; folders; for every installed app folder, size, manifests; the licence keys over all owned apps. Changes nothing | reach; share of apps whose folder and size equal the `.acf`; all manifests whole yes/no; **at least one licence found yes/no**; share of the owned apps that are not installed whose state is 0 or 1; longest `facts` in ms; test app found yes/no; DLC found, and a licence on any DLC, yes/no; share of installed apps whose `config/installdir` equals the `.acf`; longest check before an uninstall in ms; callback ids and lengths | crash, `overrun`, implausible values |
| **T-2** | `hold`: signed in, 15 min in the tray, no job | times that the brake acted; ms until quiet; CPU, wakeups | another app's file changed other than by the bit 0x400, or the brake needs over 5 s. Then Quit at once |
| **T-3** | `cycle`: session limit 5 Mbit/s, install the test app, **`hold` after 5 s: nothing goes on before this has worked**, `Go` at 50 Mbit/s, verify it, verify again with a pause at once and `Go`, put one small file of ours into its folder, uninstall. Tick 250 ms; a second round with 1100 ms | codes; ms per step; rate for both ticks; result by state and on disk; our file still there yes/no; ms from `hold` to quiet; size needed against size on disk in percent; `GetDownloadThrottleRateKbps(0)` the same in a new process yes/no (never open `config.vdf`, it can hold sign-in data); peak memory; the error field right after each new order; the longest single step of the core during an uninstall in ms; memory, CPU and own wakeups 5 min later | `hold` needs over 5 s, any other app is active for over 5 s, build or depots of another app change, our file is gone or cannot be put into the folder, a folder other than the test app's is touched |
| **T-4** | `stop`: install at 5 Mbit/s, pause at 20%, resume, Quit at 50%. Start stock Steam and wait 5 min. Close it. `clean`: uninstall the test app if it is installed | ms from `hold` to quiet; ms of the whole Quit; stock Steam continued by itself yes/no; needed a repair yes/no | stock Steam reports an error for any app |
| **T-5** | `takeover`: as `stop`, but stock Steam is started at 50% | detection, stop, log-off, overlap in ms; state of the test app; `ActiveUser` kept; then `clean` | overlap over 5 s, watchdog used, stock Steam signed out or repairs something |
| **T-6** | `bench run --core real --signed-in` | bench JSON | a budget of the tray is missed: report it, do not raise it |

Order: T-1, T-2, T-6, then T-3 to T-5. A stop condition ends the series until it is understood. After T-3 to T-5 the test app must be gone; if it is not, say so in the report instead of deleting files by hand. The harness deletes only its own small file, and the test app's folder if that is empty.

**What depends on them**

| Unverified | Until proven | If it fails |
|---|---|---|
| Licence keys (T-1) | `PROVEN_LICENCE = false` | install stays off; everything else can ship |
| Install, update, verify (T-3) | `PROVEN_DOWNLOAD = false` | downloads stay a view |
| Uninstall keeps foreign files (T-3) | `PROVEN_UNINSTALL = false` | leave uninstalling to Steam |
| Folder and size of an app (T-1) | shown if plausible | "Unknown"; without a folder no uninstall |
| 250 ms tick (T-3) | 250 ms | take the slower one if the rate is within 5% |
| Pause, then `Go` for a verify (T-3) | works like an update | after a pause start the check again |
| Stop times (T-3 to T-5) | limits of 7.6 | correct the limits, never the watchdog of the takeover |
| No test app | gates stay shut | report it; the owner decides |

## 14. Known risks that stay
- **Damaged manifest.** The checksum is compared before the order. Damage or loss between our check and the core's reading, up to about 4 minutes later, still costs the whole folder. The question says so.
- **Links inside a game folder.** Files that a manifest names are deleted through such a link.
- **Takeover during an uninstall.** Files of that one game can be half deleted, while its entry stays. Verify in Steam repairs it, saves in the folder may be gone.
- **A stray start** can begin before the brake acts, and the core may write a few files of that game. The forced case, a high-priority game with an update, cannot be tried without changing a setting of the owner.
- **A new Steam version** turns `Change` off until somebody lists the build. That is intended.
- **Kill or power loss during the final step.** The core has code to roll back [B1]; not tried.
- **Dependencies other than 228980** are cut off, and the job ends in `Foreign`. A Verify also marks the dependencies of the app for a full check [B].
- **Shared content.** An uninstall that would remove a shared app is refused. A shared app that stays can get the mark "update required".
- **Licences of DLC.** T-1 shows whether the list of DLC answers. If it does not, `PROVEN_LICENCE` stays shut.
- **A game that the user paused in stock Steam** loses that pause when he clicks Update here [G]. The README says so.
- **A sleeping or broken drive** can hold up a check of free space or manifests, and with it a takeover, until the watchdog ends the process.
- **Terms of Steam.** Valve can restrict accounts for unauthorised clients. Downloads make fasteam more visible than reading did.

## 15. Done means
- CI is green on a clean clone, including the must-fail runs. The zip passes `pe` and is at most 25 MB.
- The brake is in, T-2 is recorded, and T-3 has shown that `hold` stops a real download. Without T-3 the report says that the brake is unproven.
- T-1 to T-6 are recorded, or recorded as not possible, with the gate shut that belongs to them.
- No installed game of the owner changed in any test.
- The signed-in tray is inside 100 MB, 150 MB, 0.5% CPU and 1 own wakeup per second, and is so again after a download (`dl-after` with the mock, the end of T-3 with the real core).
- The three gates have the values that the tests allow, and the README names what is shut.
- `docs/phase3/REPORT.md` says which features are open, which are shut and why, and lists what is left for the parity phase.
