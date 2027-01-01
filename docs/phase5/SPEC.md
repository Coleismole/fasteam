# hushwisp Phase 5 spec: starting games, and the parity items that are worth it now

Status: draft, attacked once by a second reviewer; what he changed is in section 20. File: `docs/phase5/SPEC.md`. It extends the specs of [Phase 1](../phase1/SPEC.md), [Phase 2](../phase2/SPEC.md), [Phase 3](../phase3/SPEC.md) and [Phase 4](../phase4/SPEC.md); anything not mentioned here stays. Where this spec and a research report or [PARITY.md](PARITY.md) differ, this spec wins. "Must" is testable.

Marks: **[B]** seen in the installed `steamclient64.dll` or `SteamUI.dll`, read as a file, and checked by a second reader. **[B1]** the same, one reader; the form was read out again while writing this spec, but with the same disassembler. **[B-js]** seen in the static scripts of Steam's window. **[S]** public source. **[L]** live test of this repo. **[G]** guess. **[R-n]**, **[G-n]**: depends on that live test in section 16. Everything else is a design choice. Of the calls that are new here, only `LaunchApp` has ever run live, once, in the test program of Phase 0.

## 1. Scope

**Part A, starting games:** launch option, checks, cloud saves before and after, states, errors, refusals, Stop, Quit and takeover while a game runs, and **Start in Steam** for everything that hushwisp does not start itself.

**Part B, the other items**, chosen by value for a normal user and by effort:

| Item | Why now |
|---|---|
| Licence agreements: see which are accepted, read them, accept them | today every game with a licence needs a trip to Steam, for installing and for starting |
| Launch options text: show and edit | many players have one; it already applies, because the core reads it itself |
| Achievements, read only | asked for often, changes nothing |
| DLC list, read only | the same |
| Right-click menu, **Open folder** | small |
| Notice when downloads have finished, more doors in the tray menu, **Inventory** page | small |

**Out, and why.** The full list stays in PARITY.md.

| Left out | Reason |
|---|---|
| Choosing a side in a cloud conflict, "start anyway" after a cloud problem | A wrong choice overwrites saves for good [B]. Stock Steam asks that question |
| Anti-cheat, multiplayer, VR, trials, CD keys, Workshop games, purchases inside a game | Handed to stock Steam, section 5 |
| Starting while offline | The state of the cloud is then unknown |
| Kicking the other PC of the account | The other game can lose its connection and its progress |
| Moving a game, adding and removing library folders | Shared with stock Steam. A kill in the middle leaves a game that looks missing [B] |
| Changing DLC or betas | Needs a free test app that has them. A beta can make saves unusable |
| Writing collections | A wrong upload changes them on every PC of the user |
| Several accounts | It is not settled whether our sign-in leaves a token in Steam's own cache, and a switch can make the core move local saves [B strings, G]. 8.5 keeps Play away from such a PC |
| First start of a game with cloud saves on this PC | Only testable with a second PC. Steam does it once, then hushwisp can (section 5, rule 12) |
| Favorites, collections, hidden games (10.5) | Decided by the lead: the next phase. Until then the host answers `See` for groups with "failed" |
| Offline mode, auto-update rules, cloud switch per game | Shared settings; the first depends on Steam's own saved sign-in, the last also acts on other PCs |
| Desktop shortcuts, `hushwisp://` | Of little use before **Play** is open. Never `steam://`: that entry belongs to Steam |
| Screenshots, controller layouts, playtime of friends, notices for achievements | Outputs or callbacks are not settled |
| Settings page, start with Windows | Phase 6 builds them |
| Overlay, Big Picture, recording, hosting Remote Play | Not possible without Valve's browser (PARITY.md, section 13) |

## 2. Rules that decide every doubt

1. **No save may be lost.** If a step could lose one, it is not made, even if the game then does not start or a save stays on this PC only.
2. **When the state of the cloud is unknown, the answer is no.** Unreadable, late, implausible and "failed" all count as unknown.
3. Whatever could be an anti-cheat or multiplayer game is handed to stock Steam. Nothing is bypassed, and no test is made with such a game.
4. Nothing starts by itself: no game, no second try of a start, no start after an update, no start from a link, a file or a command line.
5. A setting that is shared with stock Steam changes only by a click whose label or question says so.
6. **With the real core there is no Play button until the live tests have shown that no save can be lost** (gate `PROVEN_PLAY`, section 15).
7. Stock Steam always wins. The one thing that a takeover waits for is a running game and its save. This changes the order of Phase 1, 7.6 (see 8.3).
8. A return value is no proof. Success is what the core says afterwards.
9. If a check cannot be made, the answer is no.
10. A failure here never costs the sign-in, the library, the downloads or the chat.

**Live-run rule of Phase 1 stays.** Builders use the mock only. No builder starts `steam.exe` or a game, in no build.

## 3. Files and owners

Edit only your own files. Ask the owner for a contract change. As before, the first commits of owners 1 and 2 may add empty match arms in the other crates.

| Owner | Files |
|---|---|
| **1 shared, web, bench** | `crates/ipc/**`, `crates/log/**`, `crates/auth/**` (only `Risk`), `crates/net/**`, `crates/web/**`, `crates/bench/**`, `tools/**`, `.github/**`, `README.md`, `Cargo.toml`, `Cargo.lock` |
| **2 core, starting** | `crates/core/**` except the files of owner 3 |
| **3 core, reading** | `crates/core/src/{config,licence,goals,extras,groups,json,mock_extra}.rs` |
| **4 host** | `crates/host/**` |
| **5 window** | `crates/ui/**` |
| **lead** | `docs/**`, the live tests, the gates |

| New file | Content |
|---|---|
| `ipc/src/play.rs` | types and messages of section 11 |
| `core/src/play.rs` | the calls of 4.1, `OpenRun` |
| `core/src/play_rules.rs` | sections 5 and 6: tables and decisions. Pure |
| `core/src/cloud.rs` | section 7: states, results, folder check. Pure except for asking whether a folder is there |
| `core/src/mock_play.rs`, `core/src/mock_extra.rs` | section 13 |
| `core/src/config.rs` | the config store, only the keys of section 10 |
| `core/src/{licence,goals,extras,groups}.rs` | licences, achievements, DLC, collections |
| `core/src/json.rs` | a small bounded JSON reader. Pure |
| `host/src/play.rs` | the run as a state machine. Pure, table-tested |
| `host/src/run_note.rs` | `play.bin` (8.5) |
| `host/src/hand_over.rs` | **Start in Steam** (section 9) |
| `host/src/extras.rs` | the orders of Part B |
| `host/src/play_test.rs` | only with `attended`: the scripts of section 16 |
| `ui/src/play.rs`, `ui/src/ui/play.slint`, `ui/src/ui/extras.slint` | section 12 |

No new crate and no new third-party dependency. The crate borders stay. The host needs more `windows-sys` features for shutdown reasons.

**Phase 6 touches the same host, ipc and window files.** This phase therefore takes fixed numbers: the message kinds of section 11, `Risk` 6, `QUERY_PLAY` 5. Phase 6 took the next free ones and landed first with `PROTO = 6`, so this phase is `PROTO = 7`. `settings.bin` is not changed here.

**What Phase 6 has to take over from here** (its spec is changed by the lead, not by an owner):
- The files that its uninstall deletes, and `check-repo.ps1`, gain `play.bin`, `play.tmp` and `play.bad`. Before it deletes them it says: "The list of saves that are only on this PC is deleted too."
- An update is refused not only while a game runs, but also while a run is open or bit 1 of `QUERY_PLAY` is set (`update_hurdle` in `downloads.rs`). It only looks: it cancels no start. `--quit-for-setup` is denied then in any case (8.2).
- Its line "Launching: Phase 2's rule stays" ends with this phase. Its risk text stays until `PROVEN_PLAY` opens.
- The setup can go back to an older version. An older one does not know `play.bin` and leaves it alone; a version byte that a program does not know means no start, and the file is **not** touched (8.5).

# Part A: starting games

## 4. Core calls (owner 2)

### 4.1 Closed list
Found by name, `this` first, `extern "system"`, marks searched as in Phase 3, 4.2. All [B] unless marked.

| Interface | Method and form | Marks | Use and trap |
|---|---|---|---|
| `IClientApps` | `GetAvailableLaunchOptions(u32, *mut u32, u32 max) -> u32` | FB478CD5, FD558026 | the result can be above `max` |
| `IClientAppManager` | `BIsAppUpToDate(u32) -> u8` | 5016B41B, 5251B59A | |
| | `LaunchApp(*const u64 game, u32 option, u32 source = 0, *const c_char = "") -> u64` | 0F248F73, 1142C57D | a handle, 0 = not submitted. The text is **always empty**: the core adds the user's own launch options itself, else they would count twice |
| | `ShutdownApp(u32, u8 force = 0) -> u8` | 056CCDDD, 078B42E8 | **force is always 0** |
| `IClientUser` | `BUpdateAppOwnershipTicket(u32, u8 = 1) -> u8` | CEDD4F18, CF1B1592 | |
| | `RequestCustomBinaries(u32, u8 = 0, u8 = 1, *mut u32) -> i32` | 08711E2C, 08B15AB0 | the pointer goes through the pipe as a raw number: only inside our process, never null |
| | `RunInstallScript(u32, u8 uninstall = 0) -> u8` | 269F7B82, 26F4E25C | what a 0 as answer means is not settled (6.3) |
| | `IsInstallScriptRunning() -> u32` | 1603FB11, 1659A0EC [B1] | the app, or 0 |
| | `BIsOtherSessionPlaying(*mut u32) -> u8` | 77870812, 783BAD6F | |
| `IClientUtils` | `GetAPICallResult(u64, *mut u8, u32 size, i32 id, *mut u8 failed) -> u8` | 2D3D397B, 2EE05B1E [B1] | only for `LaunchApp`: 524 bytes, id 1270027 |
| `IClientRemoteStorage` | `IsCloudEnabledForAccount() -> u8` | 8694E9A5, 89D1573E | |
| | `IsCloudEnabledForApp(u32) -> u8` | 88A727BE, 8BE41359 | |
| | `GetQuota(u32, *mut u64, *mut u64) -> u8` | C2E7346C, C61BC1E5 [B1] | which of the two is the total: [R-1] |
| | `GetLastKnownSyncState(u32) -> i32` | 927210A5, 95BF3A82 | for display |
| | `GetRemoteStorageSyncState(u32) -> i32` | 0A033094, 0D509972 | for decisions |
| | `IsAppSyncInProgress(u32) -> u8` | D3E00EF9, D72CF9D5 | 0 means any app |
| | `GetConflictingFileTimestamps(u32, *mut u32, *mut u32) -> u8` | A7FAC644, AB453B16 | after result 60: this PC, cloud |
| | `SynchronizeApp(u32 app, u32 mode, u64 flags) -> u8` | 7B22F652, 7E6B731C | only the five forms of 7.2. The public header is wrong about it. **App never 0**, which means "the app of this pipe", and never an app that runs |

- **Slots of the engine:** `IClientApps` is 17. Those of `IClientUtils`, `IClientRemoteStorage`, `IClientUserStats` and `IClientConfigStore` are in no report yet. Owners 2 and 3 take them from the public header and prove them from the file before the first commit: the code of the slot must hand out an object of class `<name>Map`. `IClientUtils` may have a getter without the user argument [S]; that is read from the file too. A slot that cannot be proven is not called.
- **Never resolved**, in addition to Phases 2 to 4: `CancelCurrentAndPendingOperations`, `ResolveSyncConflict`, `GetPendingRemoteOperationInfo`, `ResetFileRequestState`, `SetCloudEnabledForAccount`, `SetCloudEnabledForApp`, `RunAutoCloudOnAppLaunch`, `RunAutoCloudOnAppExit`, `LoadLocalFileInfoCache`, `EvaluateRemoteStorageSyncState`, `BKickOtherPlayingSession`, `AcceptAllEULAs`, `AcceptEULA`, `AddShortcut`, `RemoveShortcut`. `RunInstallScript` and `ShutdownApp` leave the list of Phase 3. The unit test compares the code with this table.
- **Callbacks** that join the closed list:

| Id | Size | Read |
|---|---|---|
| 1020030 | 20 | byte 4: 1 = ended, 0 = started; the u64 at **5, unaligned**: game id. The app is its low 24 bits, only if bits 24 to 31 are 0 |
| 1250001, 1250002 | 12 | app, result, number of files. Down and up. The number is not read |
| 1020025 | any | nothing. It only means "ask again" (6.2) |

  1250003 holds a file name and is never read. Another size of 1020030 or of the two sync callbacks: `PlayReach::None` for the rest of the run, and an open run is handled as in 8.4.

### 4.2 Which build may do what

| `PlayReach` | Condition | Allowed |
|---|---|---|
| `Full` | `Trust::Tested`, every method of 4.1 with both marks | what the gates allow |
| `None` | otherwise | nothing. Only **Start in Steam** |

Gates in section 15. A missing method is never a `Refusal`.

### 4.3 API: the exit step cannot be sent twice, late or alone
```rust
pub enum CoreEvent { .., Game { app: u32, ended: bool }, Synced { app: u32, up: bool, result: i32 }, Binaries }

pub struct PlayFacts { pub can: u8, pub why: PlayWhy, pub cloud: Cloud, pub options: Vec<LaunchOption> }  // no Debug
/// One start of one game. No Clone. Made only by `run_open`, used up by `run_close`.
pub struct OpenRun(/* app, install folder and its file id, save folders that were there and which of them held a file, kind of cloud, when opened */);
pub enum Down   { Wait, Good, Bad(PlayWhy) }
pub enum Launch { Wait, Started, Failed(PlayWhy, u8) }
pub enum Closed { Wait(OpenRun), Upload, Local, Nothing, Refused(PlayWhy) }            // Wait: a sync of this app still runs

pub trait Core { /* as before, plus: */
    fn play_reach(&self) -> PlayReach;
    fn play_facts(&mut self, app: u32) -> Result<PlayFacts, CoreError>;
    fn prepare(&mut self, app: u32, step: Prepare) -> Result<Ready, CoreError>;        // 6.2, one step at a time
    /// All checks again, then the order before the start (7.2).
    fn run_open(&mut self, app: u32, option: u32) -> Result<Result<OpenRun, PlayWhy>, CoreError>;
    fn run_down(&mut self, run: &mut OpenRun, seen: Option<i32>) -> Result<Down, CoreError>;
    fn run_start(&mut self, run: &mut OpenRun) -> Result<(), CoreError>;               // LaunchApp, once
    fn run_started(&mut self, run: &OpenRun) -> Result<Launch, CoreError>;
    /// The exit step, at once. Takes the run, so there is no second time. Gives it back only with `Wait`, and then nothing was sent.
    fn run_close(&mut self, run: OpenRun, online: bool) -> Result<Closed, CoreError>;
    fn saved(&mut self, app: u32) -> Result<Saved, CoreError>;                         // 7.5
    fn save_again(&mut self, app: u32) -> Result<PlayWhy, CoreError>;                  // (app, 2, 0) only
    fn stop_game(&mut self, app: u32) -> Result<bool, CoreError>;
}
```
**There is no function that takes a mode or a flag.** *Why:* the exit step compares the files seen at the start with those present now, and what is missing is **deleted in the cloud and on the other PCs** [B]. Late, or after the game was uninstalled, moved, or its drive unplugged, it can delete good saves. An `OpenRun` that is dropped without `run_close` sends nothing and logs `play.lost`.

## 5. Which games hushwisp starts (owner 2, `play_rules.rs`)

First version: **one plain single-player game at a time.** Everything else gets **Start in Steam** and the reason. The rules are checked for the game page, again on the click, and again directly before `run_open`.

| # | Check | Answer if not |
|---|---|---|
| 1 | not marked "Always start in Steam" (8.5) | `Always` |
| 2 | `common/type` is `game` | `Kind` |
| 3 | **categories:** `common/category/category_<n>` for n = 0 to 255. 2 (single-player) is there; none of 1, 8, 9, 24, 27, 36, 38, 39, 48, 49; every other one is in our table of harmless ones | `Online` |
| 4 | **files:** no name in the install folder is on the anti-cheat list. At most 20,000 entries, 6 levels deep, no links followed, in slices of 8 ms on `fs-core`. Above a limit, or unreadable: a hit | `AntiCheat` |
| 5 | name, text and program of every launch option have no hit on the same list | `AntiCheat` |
| 6 | not in the small list of known public app numbers | `AntiCheat` |
| 7 | at least one launch option that we can start (6.1) | `Option` |
| 8 | every licence is accepted (10.1) | `Licence` |
| 9 | install state has 4 and none of 2, 0x100, 0x200, 0x400, 0x800, and `BIsAppUpToDate` | `Update`, `NotInstalled` |
| 10 | the install folder passes the checks for an uninstall in Phase 3, 5: exists, direct child of `steamapps\common`, no link. It and every save folder are on a drive that Windows calls fixed, not on a network or removable one | `Folder` |
| 11 | the cloud is known (7.1) | `CloudUnknown` |
| 12 | with cloud `On`: `GetLastKnownSyncState` is 2, 4, 5, 6 or 7, so this game has been synced on **this PC** before. 0, 1, 3, 8, anything else: no | `CloudUnknown` |
| 13 | only this account has used Steam here (8.5) | `Account` |
| 14 | the app is not in the unsaved list, and there is no `play.bad` | its reason, `Disk` |

- **Harmless categories** are a list of numbers with a comment each: achievements, trading cards, stats, controller support, captions, commentary, Steam Cloud, leaderboards, Remote Play on phone, tablet and TV, family sharing. Owner 2 checks each number against public store pages of well-known games before it goes in [S]. Purchases inside the game, Workshop, Remote Play Together and VR stay out on purpose: they need the overlay, mods that our brake cuts off, or parts of Steam that we do not have. *Why a list of allowed ones:* category 8 means VAC only, and known games with another anti-cheat do not have it [S]. A number that we do not know counts as a hit.
- **Anti-cheat names** (no case, whole file or folder name or its beginning): `EasyAntiCheat`, `EasyAntiCheat_EOS`, `start_protected_game`, `BattlEye`, `BEService`, `EAAntiCheat`, `vgk`, `vgc`, `PunkBuster`, `pbsvc`, `nProtect`, `GameGuard`, `XIGNCODE`, `FACEIT`, `Ricochet`, `mhyprot` [G]. The list cannot be complete, so rule 3 has to carry the weight.
- The app numbers of the list are public facts about well-known games, never taken from the owner's library.
- The developers fill in the categories themselves. **A wrong entry is a risk that stays** (section 17); the switch of rule 1 is the way out.
- *Why rule 12:* at the first start on a PC the saves come into an empty folder, or meet old local ones that the core has never compared. That is the most common way to a conflict, and it cannot be tested with one PC. The price is one start in Steam per game and PC. Only a passed G-13 can lift it.
- Family View, playtime limits, a borrowed game in use and a trial: the core refuses at `LaunchApp` with 45, 48, 56 or 33 [B]. The run is then closed like a cancelled one.

## 6. From the click to the game (host: owner 4, calls: owner 2)

### 6.1 Launch option
- **None:** `Option`. **One that we can start:** taken without asking. **More:** the window asks. Pass the **number of the entry**, never its place in the list [B]. Above 16: `Option`.
- An entry is offered only if `config/launch/<n>/type` is missing or one of `none`, `default`, `safemode`, `option1`, `option2`, `option3` [G, R-1], and `config/launch/<n>/executable` is known and holds no `://`. VR, editor, server, multiplayer, unknown: not offered. Text from `config/launch/<n>/description`, cleaned as in Phase 4, 5.3.
- The choice is not stored.

### 6.2 Order
Each line is one or more ticks. The brake, a Quit and a takeover stay in front of it in every tick.

| # | Step (`RunStep`) | What | Limit | If not |
|---|---|---|---|---|
| 1 | `Preparing` | `In` and connected; no game, no open run, no uninstall; no sign-in or sign-out under way; `play.bin` can be written; rules of section 5 | - | that reason |
| 2 | | downloads: `hold()`, `Run::GameRuns` of Phase 3 from here until the run is over, and wait until `downloading()` is 0 | 10 s | `Busy` |
| 3 | | `BIsOtherSessionPlaying` is 0 | - | `OtherSession` |
| 4 | | `BUpdateAppOwnershipTicket(app, 1)` gives 1 | - | `Steam` |
| 5 | | `RequestCustomBinaries`: if the output is not 0, wait for `Binaries`, then ask again; it must be 0 then | 60 s | `Prepare` |
| 6 | | install script (6.3) | 10 min | `Script` |
| 7 | `Cloud` | `IsAppSyncInProgress(0)` is 0 | 30 s | `CloudFailed` |
| 8 | | **write `play.bin`**, then `run_open`, then the result of 7.3 | 120 s | 7.3 |
| 9 | `Starting` | no game, `BIsOtherSessionPlaying` 0, still `In`, no stock Steam: **stage 2 into `play.bin`**, then `run_start`, **once** | - | that reason |
| 10 | | started = result with error 0 **and** the notice "started" for this app | 30 s | see below |
| 11 | `Running` | tick back to 1100 ms | - | |

- **Step 10 without both signals:** if `NumGamesRunning` is 0, the run is closed and the answer is `NotStarted`. If it is above 0 or unknown, the state is `Running`. A notice "started" for this app that comes after the run was closed is a foreign game (8.4). hushwisp never tries again: the core drops a start silently while it still clears the last run of the game [L].
- An error of `LaunchApp`: close the run, `Steam` with the code.
- **Cancel** works up to step 8. A step of the core that is already running is not broken off; its end is awaited in the background, and from step 8 on the run is closed.
- A click for a game does not outlive its window. If the window closes before step 9, that is a Cancel. *Why:* a game that opens minutes after the window was closed looks like it started by itself.
- `RequestCurrentStats(app, 3)` is sent once after step 7, as stock Steam does [B]. Its answer changes nothing.

### 6.3 Install script
`RunInstallScript(app, 0)`. With 1: wait until `IsInstallScriptRunning()` is another number. Windows may ask for admin rights; the window says so before.

With 0 the meaning is not settled: "nothing to do" and "failed" look alike. **Until G-1 has shown it, 0 counts as good only if the game was played after it was installed here**: `GetAppLastPlayedTime` is later than the time at which the install folder was made. That can have been on another PC; the price is then a game that does not start, never a save. Otherwise `Script`: "Start it once in Steam". There is no "start anyway".

## 7. Cloud saves (owner 2)

**Facts [B].** The core does not sync around a game by itself. Stock Steam's window orders both syncs, so we have to. `LaunchApp` alone skips the cloud.

### 7.1 What kind of cloud

| Kind | Condition | Then |
|---|---|---|
| `None` | app data is loaded (`common/type` answers), **and** `ufs/quota` is missing or 0, **and** `GetQuota` gives a total of 0 or answers 0, **and** category 23 is not there, **and** `ufs/savefiles/<n>/root` answers for no n | no sync call at all. *Why:* the core would answer "failed" for such a game [B], and every one of them would look broken |
| `Off` | the game has a cloud, but it is off for the account or the app | mode 4 before and after. The window says "Saves stay on this PC" |
| `On` | the game has a cloud, both switches are on | 7.2 |
| unknown | anything else, or two of the sources disagree | `CloudUnknown`, no start |

**Save folders.** From `ufs/savefiles/<n>/root` and `/path` [G, R-1]: the part of each path before the first `*` or `{`. **All** n from 0 to 31 are asked, because the numbers can have gaps; if 32 answers too: `CloudUnknown`. Known roots: the install folder, Documents, Saved Games, and AppData Roaming, Local and LocalLow, each asked from Windows (`SHGetKnownFolderPath`), because users move them. An unknown root, or any entry under `ufs/rootoverrides` [G, R-1]: `CloudUnknown`. A game with a quota and no entry stores its saves through the core; its list of folders is empty, and that is fine.

Which of these folders exist, and which of them hold at least one file, is noted **twice**: in `run_open`, and again when the download was good. Both count. *Why:* a folder that only the download has made would otherwise not be missed at the end.

### 7.2 The only five orders

| Order | When |
|---|---|
| `(app, 1, 2)` | `On`, before the start: download, and note the files |
| `(app, 4, 2)` | `Off`, before the start: only note the files |
| `(app, 2, 4)` | `On`, connected, **the download had ended well**: exit step and upload |
| `(app, 4, 4)` | `Off`; or not connected; or the download had not ended well: exit step only |
| `(app, 2, 0)` | later try of an upload (7.6). **Never with flag 4** |

Flag 1, "ignore what another PC has not finished", and flag 8 are never sent. An order goes out only while no game runs, except that the exit step of our run does not wait for a **different** game that somebody started meanwhile.

### 7.3 Before the start
`Good` needs all of: our order was accepted; `Synced { up: false, result: 1 }` for this app **after** our order; `IsAppSyncInProgress(app)` is 0; `GetRemoteStorageSyncState(app)` is 2 (same) or 5 (this PC has newer files). It has to hold in **two steps in a row**, because the result of an earlier job can come first. For `Off`, only `IsAppSyncInProgress(app)` = 0 counts [G-1 shows whether a callback comes].

| Outcome | Answer | What the window offers |
|---|---|---|
| good | go on | |
| result 60, or state 6 or 7 | `Conflict`, with both times | **Start in Steam**, Cancel |
| result 108: another device has not finished | `OtherDevice` | the same |
| any other result, `SynchronizeApp` gives 0, another state, 120 s over | `CloudFailed` | the same |

**No way to start anyway.** *Why:* stock Steam offers it, but every one of these states can end in two histories of the same save. Stock Steam also goes on silently when the failure repeats [B]; hushwisp says it each time.

In each of these cases the run is closed as in 7.4: as long as a record is open, the core skips the launch step of every later start [B]. After 120 s, or after a Cancel, the download can still be running. Then `run_close` waits for its end. The window says "Stopping", and no other start is possible.

### 7.4 After the end, or after a cancel
`run_close` runs **in the step** in which the run is known to be over, before brake, chat and downloads. If notice and number agree, that is the step of the end.

- **More than one process:** the notices "started" and "ended" of this app are counted. An "ended" without its "started" is late news of an earlier run and does not count. **Notices and `NumGamesRunning` have to agree**, because nobody knows how far the number is behind [G-1], and an exit step for a game that runs can lose its save:

  | Notices | The number has counted our game | The run is over |
  |---|---|---|
  | equal | yes | as soon as the number says that no game but foreign ones runs |
  | the game runs | yes | after 10 s with 0 and no break: a lost notice must not lose a save |
  | equal | never | after 30 s without our game and no break |
  | the game runs | never | after 30 s with 0 it is dropped **without an order**, unsaved with `Crashed`. Nothing says whether it still runs |

  A new "started" for the app begins the time again. If the number answers with an error, only the notices count; an error alone is never an end. For 10 s after the end of a foreign game the number does not show ours. *Price:* in the odd cases the upload starts later. That costs no save, as the folders are checked directly before the order.

- **A sync of any app still runs**, `IsAppSyncInProgress(0)` (the download of a cancelled start, or one that the core made by itself after a sleep): `Closed::Wait`, and `run_close` again in the next step. *Why not at once:* the core does one job at a time, so a second order is queued [B], also behind another app, so its search for files would come long after our check of the folders. After 10 minutes the run is dropped without an order, and the app is unsaved with `CloudFailed`.

Directly before the order:
1. The install folder is there, and it is the same one (volume and file id as at the start).
2. Every save folder that was noted (7.1) is still there, and every one that held a file still holds one.
3. Neither the app nor its folder is part of an uninstall.
4. The kind of cloud and the list of save folders are read again and are the same as at the start. *Why:* new app data, or a folder that the user has moved, would let the core look at another place than we did.
5. `play.bin` need not be writable: the order does not wait for it.

**If one fails: no order, now or later.** `Closed::Refused(Folder)`, the app goes to the unsaved list. *Why:* "missing" would be read as "deleted by the game". A save that stays on this PC only can still be saved; one that was deleted everywhere cannot. A game that deletes its last save on purpose falls under this too; that costs one start in Steam.

While a run is open, from `Preparing` to the end of `Saving`, `Uninstall`, `Verify`, `Go` and `Install` of Phase 3 answer the new `Why::Saving = 18` for **every** app, and for an app in the unsaved list always. As long as the list is damaged or cannot be read, `Uninstall` is refused for every app: it could take the only copy of a save with it. Phase 3's jobs check it again directly before their order. Moving a game and removing a folder do not exist in hushwisp.

### 7.5 When a save is safe
All of: `Synced { up: true, result: 1 }` for this app after our order; `IsAppSyncInProgress(0)` is 0; `GetRemoteStorageSyncState(app)` is 2; all this in two steps in a row, and no sync callback of an unknown form has come. Then the app leaves `play.bin`, and the state is `Ended`. As soon as a `Synced { up: true }` for this app came, with whatever result, the exit step is over, because it runs before the network part [B]; the note then gets stage 3. Limit 10 minutes, then unsaved with `CloudFailed`. If `SynchronizeApp` gives 0: unsaved, stage 2 stays. Result 60 or state 6 or 7: unsaved with `Conflict`.

After `(app, 4, 4)`: `IsAppSyncInProgress(app)` is 0, at most 30 s. With `Off`, that is `Ended`. Without a connection: unsaved with `Offline`, with stage 3 only if the state is now 5 and was not 5 before the start. Else the stage stays 2. *Why:* no callback says that the exit step has found the new files, and the state can be the one from before the game. If no game was started, nothing of the user has changed: the app leaves the note.

In `Cloud` and `Saving` the host asks Windows not to sleep by itself (`SetThreadExecutionState`). A closed lid still sleeps.

### 7.6 Later try
`(app, 2, 0)`, only if the note has **stage 3**, `In`, connected, the account is the only one on this PC (8.5), no game, no other sync, the folder check of 7.4 holds, and `GetRemoteStorageSyncState(app)` is 5. State 2: nothing is sent, and it is done only if this process has seen the state at 5 since the run (and it was not 5 before it). Else, and with any other state, it stays on the list: the window points to Steam. The result is judged as in 7.5. If the number of games is too high in two steps in a row during the try, it can be the same game: then `Foreign`, stage 2, whatever the result. *Price:* a game that has changed nothing without a connection needs **Done in Steam** once.

- **By itself** only in the process that ran the game, with the same sign-in, and at most 1 hour after the game: when the connection is back, then after 1, 5 and 30 minutes.
- **Later, or in another process,** only by the button **Try again**, after a question: "Did you play <name> on another PC or device since then? If so, start it in Steam instead." Focus on Cancel.

*Why not by itself:* state 5 is what **this PC** remembers. We never call the function with which stock Steam asks again, as nobody has read whether it writes. If another PC has saved meanwhile, an old save would go up against a newer one. We expect the core to answer 60 then [G]; that is only testable with a second PC (G-13).

### 7.7 How a save could be lost, and what prevents it

| Way | Prevention |
|---|---|
| No sync after the game, then playing on another PC | 7.4, 7.5, unsaved list, balloon |
| Start with an old save | 7.3: no start without a good download |
| First start on this PC | section 5, rule 12: Steam does it |
| An old save goes up late, over a newer one of another PC | 7.6: after an hour only with a question |
| A folder that was emptied, not deleted | 7.4, check 2 |
| Power cut during the game | the note is on the disk before the game starts (8.5); then as after a crash |
| The note is lost or damaged | 8.5: no start until the user has said that he checked |
| Stock Steam syncs the same game while our core still runs it | cannot be prevented. G-7 looks for it, and the gate stays shut if it happens |
| Exit step late, twice, or with the folder or drive gone; game uninstalled or moved meanwhile | `OpenRun`, 7.4, 7.6 without flag 4 |
| Wrong side in a conflict | never chosen here |
| Sync while the game runs | no order for a running app |
| Host dies during the game | new files are **not** registered later [B]. 8.4: the user is told, and hushwisp does not start this game again until he has started it once in Steam |
| Core ends during a transfer | 8.2, 8.3. What the core makes of it: G-5 |
| The PC sleeps with the game open | the core has a path of its own [B], which also downloads on waking. G-8 decides |
| Game started past us | 8.4 |
| Another account was used | 8.5 |
| A Steam update changes a call | `Tested` builds only |

## 8. While a game runs (owner 4)

### 8.1 States
```
Idle -> Preparing -> Cloud -> Starting -> Running -> Saving -> Ended | Unsaved
             \-> cancelled    \-> closing the run, then Unsaved or Idle
```
Tick 250 ms in `Preparing`, `Cloud`, `Starting` and `Saving`, 1100 ms in all others. No new timer and no new thread. Everything runs on `fs-core`; command bits `PLAY = 4096` and `QUIT_FOR_SETUP = 8192`. The orders are a FIFO of 4 on the desk of the window, so they go with it.

While a run is open: no content job, no `Say` is delayed, the friends list goes on. hushwisp closes no window of its own. The game keeps running if the window of hushwisp is closed; the host must stay.

`Risk::Play = 6`, written before the first call of each step and cleared 10 s later, with the rules of Phase 4, 7.1, for marks of others. **It never delays `run_close`:** then the order goes out without a mark. Found at the start: `Blocked` for this run.

An `Err` from a play call: `PlayReach` is `None` for the rest of the process. An open run whose game runs is still watched. After an `Err` from `IClientRemoteStorage`, or a sync callback of a wrong size, **no order is sent any more**: we then do not know what an exit step would do, and the app is unsaved with `Crashed`. After an `Err` from any other call `run_close` is still tried once.

### 8.2 Quit, Sign out, setup

| Situation | Quit, `--quit`, `--quit-for-setup` | Sign out |
|---|---|---|
| `Preparing` (no order yet) | cancels the start, then quits. While an install script runs: `NotNow` | the same |
| `Cloud`, `Starting` before `LaunchApp` | cancels the start and is denied, `Saving`: "The start is being stopped. Quit again in a moment." The denial comes at once | the same |
| after `LaunchApp`, `Running` | denied, `GamesRunning`, as before | denied |
| `Saving` | denied, `Denial::Saving = 4`: "Your save is being copied to the Steam cloud." After 60 s in this state the next Quit from the menu, the window or `--quit` is accepted; the balloon says "Quit again to stop. This save then stays on this PC only." The app stays in the unsaved list, and only with stage 3 can it be tried again. **`--quit-for-setup` is always denied** | the same |
| an unsaved app, no run | allowed. The window asks first: "One save is only on this PC." | allowed after the same question; 8.5 |

"A run is open" decides, not `NumGamesRunning`: between the end of the game and the upload that number is already 0, and the rule of Phase 1 would quit there. In `Saving` the window asks before a Quit or a Sign out: "A save is still being copied to the Steam cloud. If that is stopped, it may stay only on this PC." With a damaged list it says that, too. The watchdog of 10 s starts only when the core has begun to end, never in `Saving`. `--quit` and `--quit-for-setup` return 3 when denied; every denial comes within one tick, because both wait only 15 s.

### 8.3 Takeover and end of session

**Change to Phase 1, 7.6.** There, and in the code of today, a takeover logs off **first** and then waits for the game. An upload would never be possible. New: **if a run is open after `LaunchApp`, the log-off comes after the run.** Chat and downloads end at once as before. Without a run nothing changes.

| Situation | Takeover |
|---|---|
| before `LaunchApp` | no `LaunchApp` any more. A sync that runs gets at most 5 s, then log-off. The run is closed if its sync has ended by then, else its note stays |
| after `LaunchApp`, `Running` | the core stays, signed in, until the game has ended |
| the game ends, still `In` | `run_close` at once, then at most **30 s** for the upload, then log-off at most 1 s |
| the game ends, no longer `In`, or no longer `In` while the exit step waits (7.4) | **no order.** Unsaved with `Offline`, stage 2. *Why not at least the exit step:* stock Steam is alive and owns the same files by now |
| `Saving` | the same 30 s, counted from the takeover |
| only a later try (7.6) runs | 5 s |
| `NumGamesRunning` answers with an error | as in Phase 1: the core closes. No exit step |

- **Watchdog.** Today `fs-main` arms 5 s as soon as the registry names a foreign Steam, and stops them only for `games > 0`. That would end the core in the middle of an upload. New: `fs-main` reads the state of the run first. Run open: 35 s until `fs-core` has answered, none in `Running`, 35 s from the end of the game. No run, or none any more because its start was cancelled: 5 s as before.
- **A Sign out that comes together with the takeover** counts only after the run. Else it would cut the game off from its exit step.
- **A save that is not safe at the end of a takeover:** our icon goes at once, and a balloon with it. So with no window open the parked successor gets `--not-saved` and says it once.
- *Why 30 s, although two cores then live side by side:* that already happens during the whole game. Ending the upload in the middle is the one case whose result we do not know (G-5).
- **Not known:** whether Valve lets both sign-ins of one account live side by side (L-7 has only seen us log off first), and whether stock Steam syncs the running game by itself in the background, as its window does for unfinished apps [B]. G-7 answers both. If our connection is thrown out, the second to last case applies.

**End of the Windows session.** `ShutdownBlockReasonCreate` with "A game is running" or "Saving to the Steam cloud" while a run is open, and `WM_QUERYENDSESSION` answers no in `Running` and `Saving`; Windows then lets the user decide. This is new: Phase 3 never denies the end of the session. It stays so without a run. `SetProcessShutdownParameters(0x200, 0)`, so that the game is asked before us. At `WM_ENDSESSION` one more step of the core comes first, as the game has often ended since the last one: if the game has ended, `run_close` and at most 4 s; if it still runs, **no exit step**, only the note.

### 8.4 Games that hushwisp did not start, and crashes
- A notice "started" for an app without an open run, or `NumGamesRunning` above 0 without one: the state is `Running` with the flag "foreign". Quit, takeover and downloads behave as for our own game.
- With `PROVEN_READ` shut, and during R-1, which opens it for one run only, such a game gets no entry: no cloud may be asked then, so nothing could take it off the list again. After its end the user is told once, with `Foreign` and without an entry. An entry that is there already goes back to stage 2 when the game starts, whatever its cloud.
- After its end **nothing is sent**. *Why not an upload:* the core has no list of the files at the start and skips new ones [B], and the state of the cloud before the game is unknown. If the game has a cloud (`On`), it goes to the unsaved list with `Foreign`: "Not backed up. Start and close it once in Steam."
- A second start of our own app during `Saving`, for example by a launcher that comes back: the running upload is left alone, no further order, then the same as foreign. `NumGamesRunning` alone is enough for this, if it is too high in two steps in a row.
- **A game started from its own shortcut:** one made by Steam starts stock Steam, so it is a takeover. An exe that starts by itself finds our core and is foreign. Its save can be older than the cloud, and nothing can stop it. The entry `Foreign` and its assertive message are all we can do.
- **After a crash or a kill of the host** the note in `play.bin` says how far the run was:

| Stage in the note | Written | At the next start |
|---|---|---|
| 1 opened | before `run_open` | unsaved with `Crashed` |
| 2 started | before `LaunchApp` | unsaved with `Crashed`. **Never an exit step** |
| 3 exit step over | after the signal of 7.5 | unsaved with its reason; **Try again**, 7.6 |

*Why stage 3 comes after and not before the order:* a kill in between would leave a note that says "registered" for files that nobody has registered. State 2 would then look like "saved".

**No app in the list can be started by hushwisp,** whatever its reason. **Done in Steam** takes it off the list, after the question: "Did you start and close this game in Steam, and did Steam show the cloud as up to date?" For the damaged list (app 0): "Have you checked in Steam that the saves of your last games are in the cloud?" The focus is on Cancel. The host takes it off only if `GetLastKnownSyncState` is 2, or the cloud is `Off`; otherwise `CloudFailed`, and it stays.

### 8.5 `play.bin`
`<data_dir>\play.bin`: `FSP1`, version u8 = 1, count u8 (max 32), per entry app u32, stage u8, why u8; count u16 (max 1,024), the apps marked "Always start in Steam". Written like the vault (`play.tmp`, flush, rename), but the rename is `MoveFileExW` with `MOVEFILE_WRITE_THROUGH`, so that a power cut finds it on the disk. If stage 1 or 2 cannot be written, there is no start (`Disk`).

- **Missing:** empty. **Unknown version:** no start (`Disk`), the file is not touched. **Damaged:** it becomes `play.bad`, and there is no start **as long as `play.bad` exists**, also in later runs: it may have named a save that is only on this PC. The window shows an entry without a game: "The list of saves that are only on this PC was damaged. Check your last games in Steam." **Done in Steam** with app 0 writes the list and deletes `play.bad`. As long as it is there, entries have stage 2 at most, and the bit of `QUERY_PLAY` for the list is set.
- **A write fails and the disk says less than we know** (an entry is missing, or its stage is too high): `play.bin` is renamed to `play.bad`, which needs no room. If we die then, the next process does not trust the list. What the renamed file names is still read. The next write that works deletes the `play.bad` that we have made. So that there is something to rename, an empty `play.bin` is written at the first start.
- It holds app numbers and nothing else: no name, no path, no account, no time. Like `session.bin`, it is private and never leaves the PC.
- More than 32 unsaved entries: no start.
- **Sign out, or a new sign-in that Phase 4, 7.2 treats as another account:** a run that is open ends without a further order, and the entries **stay**, but go back to stage 2, so that no later try acts on a wrong account. *Why not empty the list:* the same user could sign in again, and nothing would warn of a save that is only here. The marks stay too. For an app that the library does not have, the window says "a game".

**Another account on this PC.** The first start after a switch can move local saves aside [B strings, G]. A switch in **stock Steam** counts as well, and we would not see it. So the host does not remember accounts, it looks: `<Steam folder>\userdata` must have exactly one folder with a number as its name (`0` is not counted), and that number is the account that is signed in. Otherwise `Play` answers `Account`. Only the names of these folders are read, nothing in them, and neither a name nor a count is logged. **Start in Steam** works as before. [R-1] shows whether this holds; if it does not, there is no Play.

### 8.6 Stop
**Stop** on the game page, only for the run that hushwisp started. Question, focus on Cancel: "Stop <name>? Progress that the game has not saved is lost." Then `ShutdownApp(app, 0)`, once. The end arrives as a normal notice. If the game still runs after 30 s: "The game does not react. Close it in its own window." hushwisp ends no process of a game.

## 9. Start in Steam (owner 4, `hand_over.rs`)

For every installed game, whatever section 5 says. It needs no `PlayReach`, and it also works while hushwisp is parked.

1. The window asks: "hushwisp closes its connection, and Steam starts <name>. Downloads here stop." **Start in Steam**, Cancel.
2. Refused while a run is open or saving, for a game that is unsaved with `Folder` while its folder is still missing (`Folder`), during an uninstall, and while a payment page is open (`Denied`, as for a Quit).
3. The core ends as in a Quit: chat, downloads, log-off, `Shutdown`, repair of the registry entry.
4. Only then `CreateProcessW` for `<Steam folder>\steam.exe` with `-- "steam://rungameid/<app>"`, by absolute path, without inherited handles, with the Steam folder as the current one. The folder is the one of the core; the signature of the file is checked as that of the core is.
5. The host goes on as after a takeover: parked. The detail of `StockSteam` is then the Windows code, 0 if Steam was started, 1460 if our core did not end in time.

- The link is built from a u32 in code. No text from a page, a file or the window gets into it. The link handler of Windows is not used, and hushwisp never registers one.
- If `steam.exe` cannot be started: parked, with "Steam could not be started. (code N)". Resume works.
- One start per click. *Why this is not against rule 4:* the click names the game, and Steam makes its own checks and asks its own questions.

# Part B: the other items

## 10. Reading and small changes (calls: owner 3, orders: owner 4)

| Interface | Method and form, all [B1] | Marks |
|---|---|---|
| `IClientConfigStore` | `GetInt(i32 store, str, i32 default) -> i32` | FED466A8, 0244078C |
| | `SetInt(i32, str, i32) -> u8` | 9DA58962, A11D4967 |
| | `GetString(i32, str, str default) -> ptr` | 51D86408, 5548C1EF |
| | `SetString(i32, str, str) -> u8` | B94BF8CA, BCC475D2 |
| `IClientUserStats` | `RequestCurrentStats(u32, u32 = 3) -> u8` | 2770122A, 2A38D2EF |
| | `GetNumAchievements(u32) -> i32` | BA52364A, BD1A3A0C |
| | `GetAchievementName(u32, i32) -> ptr` | 1447DBA8, 17101E6B |
| | `GetAchievement(u32, str, *mut u8, *mut u32) -> u8` | 26BA179F, 298B7587 |
| | `GetAchievementDisplayAttribute(u32, str, str, u8 = 0) -> ptr` | B46E22BB, B74D48DB |
| `IClientApps` | `GetDLCCount(u32) -> i32` | 6EFFB35C, 711700D3 |
| | `BGetDLCDataByIndex(u32, i32, *mut u32, *mut u8, *mut u8 name, i32) -> u8` | A6889CCF, A8A1644C |
| `IClientAppManager` | `IsAppDlcInstalled(u32, u32) -> u8` | CDBD8C79, CFE6D5B0 |

- **The two setters and `GetAchievement` need a second reader:** owner 3 reads their forms with a disassembly of his own before they land.
- Returned texts are copied at once and cleaned as in Phase 4, 5.3. Null is "unknown".
- **`config.rs` takes no key from outside.** It has four functions, each builds its key from a u32 and, for licences, a checked id. Store 3 only. No function removes a key.
- **Never resolved:** every other method of `IClientConfigStore`, `SetAchievement`, `ClearAchievement`, `StoreStats`, `ResetAllStats`, `IndicateAchievementProgress`, `UploadLeaderboardScore`, `SetDlcEnabled`, `SetActiveBeta`, `CheckBetaPassword`, `BHasCachedCredentials`, `SetAccountNameForCachedCredentialLogin`, `DestroyCachedCredentials`.
- Reach is as in 4.2, with these methods. One missing method switches off its own item only.

### 10.1 Licences
**Recipe [B1, B-js].** `eulas/<n>/id`, `/url`, `/version` in the app data under `common`. Accepted: `GetInt(3, "Software\Valve\Steam\Apps\<app>\<id>", -1) >= version`; no version counts as 0. Older form: the first entry has version 0 and `...\Apps\<app>\ViewedLaunchEULA` is above 0. Valve skips entries for other countries; hushwisp shows them.

- The id must be 1 to 64 letters, digits or `_`. Otherwise, or if a part cannot be read: unknown, which is "not accepted", and accepting is left to Steam.
- Phase 3 then refuses an install only for a licence that is **not accepted**. Licences of DLC are refused as before: where their answers are stored is not known.
- **Reading it:** button **Read the licence**. The web window opens `https://store.steampowered.com/eula/<id>`, only if the `url` in the app data is that address, with `https:`, `http:` or without a scheme. Any other address: "Accept it in Steam." The pipe carries the id, not an address.
- A 0 counts only if the key `...\Apps\<app>\hushwisp-never-set`, which is read and never written, gives -1: the core also says 0 if the call fails.
- **Accepting:** the button **I accept** can be used once the web window has reported this page as open (`Licence` below). Text above it: "This accepts version N of the licence for your Steam account. Steam will not ask again." The order names app, id and version. The host reads all three from the core again and compares, then `SetInt`, then `GetInt`. Another value than expected: `Failed`.
- One licence per click. Never in advance, never "all", never by hushwisp itself.

### 10.2 Launch options text
Store 3, `...\Apps\<app>\LaunchOptions`. Shown on the game page as it is. Edit field, at most 1,024 bytes, no control characters; an existing longer text is only shown. **Save for Steam too** writes it, and it is read back. Below: "Steam uses the same text. It can start other programs; enter only what you understand." No writing while a game runs or a run is open. The text is `Secret`: it can hold a password for a server. It is never taken from a page, a link or the clipboard by itself.

### 10.3 Achievements
`RequestCurrentStats`, then ask for the number in each tick, at most 10 s. At most 1,000. Attributes `name`, `desc`, `hidden` [G, R-1]. The text of a hidden one that is not achieved is not sent to the window: "Hidden achievement". No icons, no percentages of others. An empty answer: "Steam has no achievements for this game, or did not answer."

### 10.4 DLC
Id, name and installed yes/no, at most 512. Nothing can be changed: "Switch DLC on or off in Steam."

### 10.5 Favorites, collections, hidden games
**Moved to the next phase** by the lead. The message `Groups` exists already.

- One request `CloudConfigStore.Download#1` through the closed list of Phase 4, 5.4, which grows by this one name: field 1 { 1 = 1, 2 = 0 }. Read: field 1 { 1 namespace, 3 entries { 1 key, 2 deleted, 3 value } } [B-js]. **`Upload` is not in the list.**
- When a window has got its library, and at most once per 10 minutes. The host sends the result on and keeps nothing.
- Only keys that begin with `user-collections.` and are not deleted. The value is JSON: `id`, `name`, `added`, `filterSpec`. `favorite` and `hidden` are the ids of the two fixed ones. With `filterSpec`: shown as "dynamic" with a note that only Steam can work out its games.
- **`json.rs`:** at most 4 MiB, 16 levels, numbers only as u32, unknown fields skipped, no recursion without a limit. A bad entry is skipped, a bad frame ends the load.
- The window: a ComboBox **Collection** beside the search; favourites first in it. Hidden games leave the list and every collection, and are found only under **Hidden games**. If the load fails: "Collections could not be read, so hidden games are shown."

### 10.6 Small ones
- **Right-click menu** of a game: Details, Open folder, Store page, Workshop, Achievements, Verify files, Uninstall. The last two open the questions of Phase 3. Also with the menu key and `Shift+F10`.
- **Open folder:** the host asks the core for the path, checks that it is a folder without a link, and opens it with `explorer.exe` from the Windows folder. The window sends only the app.
- **Notice "downloads finished":** once when the queue has become empty after a job, only without a hushwisp window in front. Text by `Notify`: "Downloads have finished" or "<name> has been downloaded"; with a failure "A download needs your attention". The click opens the Downloads tab. All rules of Phase 4, 7.6.
- **Tray menu:** Open, Games, Friends, Downloads, Store, then Resume and Quit. No names of games. `Show` gains 4 = Downloads and 5 = Games.
- **`Page::Inventory` = 12:** `https://steamcommunity.com/my/inventory/`, a button in the Store tab.

# Both parts

## 11. `hushwisp-ipc` (owner 1)

`PROTO = 7`. Header, body limit and "close on any error" stay. Nothing here derives `Debug` with an id or a text.

```rust
#[repr(u8)] pub enum PlayReach { None = 0, Full = 1 }
#[repr(u8)] pub enum Cloud   { Unknown = 0, None = 1, Off = 2, Same = 3, Here = 4, There = 5, Conflict = 6, Busy = 7 } // shown only
#[repr(u8)] pub enum RunStep { Idle = 0, Preparing = 1, Cloud = 2, Starting = 3, Running = 4, Saving = 5, Ended = 6, Unsaved = 7 }
#[repr(u8)] pub enum PlayWhy { None = 0, Gate = 1, SignedOut = 2, GameRuns = 3, Busy = 4, Update = 5, NotInstalled = 6,
    AntiCheat = 7, Online = 8, Kind = 9, Licence = 10, Option = 11, CloudUnknown = 12, Conflict = 13, OtherDevice = 14,
    CloudFailed = 15, Folder = 16, Script = 17, Prepare = 18, OtherSession = 19, NotStarted = 20, Steam = 21, Blocked = 22,
    Cancelled = 23, Disk = 24, Offline = 25, Foreign = 26, Crashed = 27, Always = 28, Account = 29, Unsupported = 30, Failed = 31 }
#[repr(u8)] pub enum RunAct  { Stop = 1, Cancel = 2, InSteam = 3, SaveAgain = 4, DoneInSteam = 5, AlwaysOn = 6, AlwaysOff = 7,
                               OpenFolder = 8 }
pub const CAN_PLAY: u8 = 1; pub const CAN_IN_STEAM: u8 = 2; pub const CAN_STOP: u8 = 4; pub const CAN_ACCEPT: u8 = 8;
pub const CAN_EDIT: u8 = 16;
```

| Kind | Message | Body |
|---|---|---|
| 0x17 | `Play` | app u32, can u8, why u8, cloud u8, always u8, count u8 (max 16), then per option: number u32, text str8 (max 64) |
| 0x18 | `Run` | app u32, step u8, why u8, code u8, flags u8 (1 foreign, 2 stays: nothing of its saves comes from the cloud or goes there in this step) |
| 0x19 | `Unsaved` | count u8 (max 33), then per app: app u32, why u8, flags u8 (1 **Try again** is possible, 2 this build may **Start in Steam**). App 0 with `Disk`: there is a `play.bad`, and no flag. A complete picture |
| 0x1A S | `LaunchText` | app u32, state u8 (0 unknown, 1 known, 2 too long to edit), length u16 (max 1,024), text |
| 0x1B | `Licences` | app u32, count u8 (max 10), then: id str8 (max 64), version i32, state u8 (0 open, 1 accepted, 2 only in Steam, 3 its page is open) |
| 0x1C | `Goals` | app u32, flags u8 (1 first, 2 last, 4 failed), count u8, then: flags u8 (1 achieved, 2 hidden), time u32, name str8 (max 128), text str8 (max 255) |
| 0x1D | `Extras` | app u32, flags as above, count u8, then: id u32, installed u8, name str8 (max 128) |
| 0x1E | `Groups` | flags as above, plus 8 = goes on with the group of the last frame; kind u8 (0 favourites, 1 hidden, 2 collection, 3 dynamic), name str8 (max 128), count u16 (max 900), apps u32 |
| 0x1F | `Answer` | request u32, app u32, why u8, code u8 |
| 0x20 | `Clash` | app u32, time on this PC u32, time in the cloud u32 |
| 0x93 | `Start` | request u32, app u32, option u32 |
| 0x94 | `RunAct` | request u32, app u32 (0 only for `DoneInSteam`), what u8 |
| 0x95 S | `SetText` | request u32, app u32, length u16 (max 1,024), text |
| 0x96 | `Accept` | request u32, app u32, version i32, id str8 |
| 0x97 | `ReadLicence` | app u32, id str8 |
| 0x98 | `See` | what u8 (1 achievements, 2 DLC, 3 groups), app u32 (0 for 3) |

- S: writer and reader wipe their buffers. `Clash` follows directly after a `Run` or `Unsaved` that names a `Conflict`; without plausible times it is left out, and the text then has no times.
- `Watch::App` also brings `Play`, `LaunchText` and `Licences`. After each greeting: `Run` and `Unsaved`.
- `Why` gains `Saving = 18`, `Denial` gains `Saving = 4`, `Risk` in `hushwisp-auth` gains `Play = 6` with its own arm. `control` gains `QUERY_PLAY = 5`: bit 0 a run is open (from `Cloud` to the end of `Saving`), 1 a sync of ours runs, 2 the unsaved list is not empty.
- To the web program: 0x05 `Licence`, app u32, id str8. Its page is made in `pages.rs`. From it: 0x84 `Licence`, app u32, once that page is open. Until then the licence cannot be accepted.
- In `wire.rs` the messages of this table are one variant each: `HostMsg::Play` and `UiMsg::Play`.
- `Show` gains 4 = Downloads and 5 = Games, `Page` gains `Inventory = 12`.

**Golden vectors (computed)**
- `Play{10, 3, None, Same, false, [(0, "Hi")]}` = `10 00 17 00 0A 00 00 00 03 00 03 00 01 00 00 00 00 02 48 69`
- `Run{10, Running, None, 0, 0}` = `08 00 18 00 0A 00 00 00 04 00 00 00`; `Unsaved[(10, Offline, true)]` = `07 00 19 00 01 0A 00 00 00 19 01`
- `LaunchText{10, 1, "-w"}` = `09 00 1A 00 0A 00 00 00 01 02 00 2D 77`
- `Licences{10, [("10_eula_0", 1, 0)]}` = `14 00 1B 00 0A 00 00 00 01 09 31 30 5F 65 75 6C 61 5F 30 01 00 00 00 00`
- `Goals{10, 3, [(1, 256, "Ab", "")]}` = `0F 00 1C 00 0A 00 00 00 03 01 01 00 01 00 00 02 41 62 00`
- `Extras{10, 3, [(11, true, "Ab")]}` = `0E 00 1D 00 0A 00 00 00 03 01 0B 00 00 00 01 02 41 62`
- `Groups{3, favourites, "", [10]}` = `09 00 1E 00 03 00 00 01 00 0A 00 00 00`; `Answer{7, 10, Conflict, 0}` = `0A 00 1F 00 07 00 00 00 0A 00 00 00 0D 00`
- `Clash{10, 256, 512}` = `0C 00 20 00 0A 00 00 00 00 01 00 00 00 02 00 00`
- `Start{7, 10, 0}` = `0C 00 93 00 07 00 00 00 0A 00 00 00 00 00 00 00`; `RunAct{7, 10, Stop}` = `09 00 94 00 07 00 00 00 0A 00 00 00 01`
- `SetText{7, 10, "-w"}` = `0C 00 95 00 07 00 00 00 0A 00 00 00 02 00 2D 77`
- `Accept{7, 10, 1, "10_eula_0"}` = `16 00 96 00 07 00 00 00 0A 00 00 00 01 00 00 00 09 31 30 5F 65 75 6C 61 5F 30`
- `ReadLicence{10, "10_eula_0"}` = `0E 00 97 00 0A 00 00 00 09 31 30 5F 65 75 6C 61 5F 30`; `See{1, 10}` = `05 00 98 00 01 0A 00 00 00`
- web `Licence{10, "10_eula_0"}` = `0E 00 05 00 0A 00 00 00 09 31 30 5F 65 75 6C 61 5F 30`

## 12. Window (owner 5)

### 12.1 Game page
- **Play** stands there only with `CAN_PLAY`. **Start in Steam** only with `CAN_IN_STEAM`. If both: Play first. Without `CAN_PLAY` the reason stands beside the button.
- With `PROVEN_PLAY` shut every game has `Gate`, and no window with the real core shows the word Play.
- Beside Play, always: "No Steam overlay, no Steam controller layouts, no pop-up for achievements. Use Start in Steam if you need them."
- **Cloud line:** "Cloud: up to date", "newer files on this PC", "newer files in the cloud", "conflict", "busy", "off for this game", "this game has none", "unknown". From `GetLastKnownSyncState`, which is only for show.
- Below: **Launch options**, **Achievements**, **DLC**, **Licence**, each folded and loaded when it is opened. Tick box **Always start in Steam**.
- More than one launch option: a list in the page, "How do you want to start <name>?", no preselection.
- A click acts only on what stood there when the user aimed (500 ms, Phase 3, 9.4). After a click on Play the button is off until `Answer`; a double click starts one game.

### 12.2 The run
A strip on every tab: "Preparing <name>", "Loading saves from the cloud" with **Cancel**, "Starting <name>", "<name> is running" with **Stop**, "Stopping" and "Saving to the cloud. Keep the PC on." with no button, then it goes away. With the flag "stays" of `Run` the steps `Cloud` and `Saving` say "Saves stay on this PC" instead: for a game whose cloud is off, and for an exit step without an upload.

**Unsaved** is a strip that stays until the list is empty: "1 save is not in the cloud", with the games, the reason, and **Try again**, **Start in Steam** or **Done in Steam**, as the reason allows. Without a window: one balloon, "A save is not in the cloud yet.", without a name, whatever `Notify` says except Off. The tooltip of the tray adds "a game is running" or "saving".

### 12.3 Texts

| `PlayWhy` | Text |
|---|---|
| Gate | hushwisp does not start games yet. Steam does it. |
| SignedOut, Offline | Not connected to Steam. hushwisp starts games only when it can check your saves. In the unsaved strip: The connection was lost. This save is only on this PC. |
| GameRuns | Close the running game first. |
| Busy | Something else has to finish first. |
| Update / NotInstalled | Update this game first. / This game is not completely installed. |
| AntiCheat | This game uses, or may use, anti-cheat software. Start it in Steam. |
| Online | This game can be played with others, or hushwisp cannot tell. Start it in Steam. |
| Kind, Option | This needs parts of Steam that hushwisp does not have. Start it in Steam. |
| Licence | Accept the licence of this game first. |
| CloudUnknown | hushwisp does not know the cloud saves of this game on this PC yet. Start and close it once in Steam. If this stays, always start it there. |
| Conflict | Your saves here and in the cloud differ. This PC: <time>. Cloud: <time>. Nothing was changed. Choose in Steam. |
| OtherDevice | Another device has not finished saving this game. Let it finish, or start the game in Steam. |
| CloudFailed | The cloud did not answer as it should. Nothing was started. In the unsaved strip: This save is only on this PC. |
| Folder | A folder of this game is missing, empty, or on a drive that can be unplugged. Nothing was sent, so that nothing is deleted in the cloud. Connect the drive or put the folder back before you start the game in Steam. |
| Script, Prepare | This game needs a setup step. Start it once in Steam. |
| OtherSession | Your account is playing on another PC. |
| NotStarted | Steam did not start the game. |
| Steam | the texts of Phase 3, 9.5, by code; new: 17 "Files that this game shares are missing.", 28 "The program of this game is missing. Verify it.", 33 "Somebody in your family is playing this.", 35 as OtherSession, 46 "Windows could not start this game.", 48 and 56 "The time for this game is used up.". Always "(code N)" |
| Blocked | Something went wrong while starting a game. Quit hushwisp and start it again. |
| Cancelled | Cancelled. |
| Disk | hushwisp could not write its note about your saves, so it starts nothing. |
| Foreign | This game was not started by hushwisp, so its save was not backed up. Start and close it once in Steam. |
| Crashed | hushwisp stopped while this game was open. Start and close it once in Steam. |
| Always | You chose Steam for this game. |
| Account | More than one Steam account has been used on this PC. Start games in Steam. |
| Unsupported | This does not work with this Steam version yet. |
| Failed | Steam did not take the change. |

The warning "Quit hushwisp before you play" stays everywhere, also in the risk text of Phase 6, until `PROVEN_PLAY` opens. It is then rewritten together with the gate.

### 12.4 Accessibility
The strips take at most 200 px and scroll, so that the page below stays usable; a question in a strip takes the place of its list. They are not on the first page of Phase 6. Roles and labels as before. A change of the run is a polite live message; "not in the cloud" is an assertive one. The menu works with the keyboard.

## 13. Mock (owners 2 and 3)

`PlayReach` is `Full`, and the gates are ignored. No process is ever started: **Start in Steam** writes the arguments that it would use into the file `steam-start` of the instance folder, and the host behaves as if stock Steam had come up.

| App n | Special |
|---|---|
| 6 | plain single-player game with cloud `On` |
| 7 | has a licence, not accepted |
| 21 / 22 / 23 | cloud `None` / `Off` / unknown |
| 24 / 25 | VAC / a file `EasyAntiCheat` in a made-up folder list |
| 26 | single-player **and** multiplayer |
| 27 | three launch options with the numbers 0, 2 and 7, one of them VR |
| 28 | an unknown category |
| 29 | cloud `On`, never synced on this PC (last known state 0) |

| Key | Default | Effect |
|---|---|---|
| `down` | `ok` | `ok`, `conflict` (60), `other` (108), `fail`, `silent`, `wrong-app`, `twice` |
| `up` | `ok` | the same, plus `late` (a callback of an earlier job first) and `state` (result 1, state stays 5) |
| `launch` | `ok` | `ok`, `error` (46), `silent`, `no-notice`, `no-result`, `zero` |
| `script` | `none` | `none`, `run`, `never` |
| `play_ms` | 3000 | how long a game runs; the file `games` still works |
| `sync_ms` | 200 | length of each sync |
| `lose` | `none` | `install`, `save`: that folder is gone when the game ends. `empty`: it is there without files. `notice`: the end is not reported |
| `own_sync` | 0 | ms of a sync that the core itself runs for the app when the game ends |
| `other_sync` | 0 | the same for another app |
| `start_ms` | 100 | time from `LaunchApp` to the start of the game |
| `late_number` | 0 | so many steps `NumGamesRunning` is behind the notices |
| `deaf_look` | 0 | 1: `(app, 4, 4)` finds no new files |
| `processes` | 1 | 2: two notices "started", the first "ended" comes while the second still runs |
| `accounts` | 1 | number of made-up account folders |
| `elsewhere` | 0 | 1: the made-up cloud gets a newer file from "another PC" after the game |
| `kicked` | 0 | 1: at a takeover our sign-in is thrown out |
| `foreign_game` | 0 | 1: a game starts past us, 5 s after `In` |
| `groups` | `ok` | `ok`, `fail`, `broken` |
| `goals`, `dlc` | 20, 3 | numbers per game |

**The mock is the judge.** It keeps a journal of every `SynchronizeApp`, `LaunchApp`, `SetInt` and `SetString` with app class, mode, flags and state, in the file `journal`. It holds a small model of the cloud: a set of made-up files on both sides, and deletes on both sides what an exit step finds missing, as the real core does. Every test of section 14 ends with: **no file that existed on either side is lost**. `hang` accepts `cloud`, `launch` and `config`.

## 14. Tests, benchmark, static rules

**The six points of the adversarial check of the calls [B], each as a rule and as tests.** None may be dropped without a new review.

| Point | Rule | Tests |
|---|---|---|
| The exit step can delete in the cloud: only at once, only with the folders there, nothing removed meanwhile, never in a later try | 4.3, 7.4, 7.6 | property test; `lose`; Phase 3 orders during a run; G-6 |
| A later try is `(app, 2, 0)` | 7.2, 7.6 | recorded arguments; `up=fail`, then again |
| Without a record in the memory of the core new files are not registered | 8.4 | `foreign_game=1`; kill in `Running`; G-4 |
| A game without cloud answers "failed" | 7.1 | apps 21 and 6 swapped; no sync call for 21; G-1 |
| An open record blocks the next launch step | 7.3, 7.4 | each value of `down`, Cancel, then a second start; G-3 |
| A switch of accounts touches local saves | 8.5 | `accounts=2`; never live with real saves |

No test may contact a Steam host, open the real core, read a `Software\Valve` key, touch a real Steam folder or start a program other than ours.

- **ipc:** round trip, golden vectors, every limit, 100,000 random buffers, no private text in `Debug`.
- **`play_rules.rs`:** each rule of section 5 failing alone; each category from 0 to 255 alone and with 2; no data at all; names in capitals, at depth 6 and 7, behind a link; 20,001 entries.
- **`cloud.rs`:** every kind of 7.1 with each source missing or contradicting; every result and state of 7.3, 7.5 and 7.6; every save root, unknown ones, wildcards.
- **core against `FakeImage`:** recorded arguments: the text of `LaunchApp` always empty, `force` and `uninstall` always 0, app never 0, **only the five orders of 7.2**; one mark wrong, one method missing, each `Trust`; the unaligned game id; wrong sizes; `GetAvailableLaunchOptions` above `max`. Gates shut: no call of 4.1 except the reading ones.
- **Property test,** 10,000 random sequences of notices, results, lost connections, Quit, takeover, cancels, missing folders and kills against the mock: at most one exit step per run; none while a sync of that app runs; none after an error of a cloud call; no later try with a flag, none without stage 3; none with a missing folder; none after a kill; no order for a running app; no start without a good download; no file lost.
- **host (mock):**
  - each value of `down`, `up`, `launch`, `script` and `lose` gives its state, its text and its entry in `play.bin`
  - Quit, Sign out, takeover, end of session, loss of the window, loss of the connection and kill in **each** state of 8.1; limits of 8.2 and 8.3; Phase 3's 5 s for a takeover without a run stay
  - stages 1 and 2 are written before their order, stage 3 only after the signal: killed before and after each write and each order, the next start sends nothing with flag 4, and never calls a save good that was not registered
  - a takeover with a run: the log-off comes after the run; with `kicked=1` no order; the watchdog does not fire within 30 s of upload and does fire at 35 s; without a run the times of Phase 3 hold
  - Quit in the step between the end of the game and `run_close`; `--quit` and `--quit-for-setup` get an answer within 2 s in every state; the second one is never accepted in `Saving`
  - `elsewhere=1`: no try by itself after 1 hour or in a new process; the button asks first
  - Uninstall, Verify, Go and Install of any app in each state of a run, and of an unsaved app: `Saving`, also for a job that was accepted before
  - **Done in Steam** with a last known state other than 2: the entry stays
  - a `play.bin` that cannot be written, is damaged, full or of a newer version: no start; after damage also not in the next process
  - downloads stop before a start and go on after it; a removal and a start exclude each other, in both orders
  - a foreign game: nothing is sent, the entry appears; two clicks on Play start one game; no start after an update, after a cancel or in a successor
  - Start in Steam: arguments exactly as in section 9; refused while saving; works while parked
  - two account folders, none, or a wrong one: `Account`; after Sign out and in again: the list is still there, no later try
  - licences: other version, other id, a page that was not opened, `SetInt` that does not stick; texts of 1,024 and 1,025 bytes
- **window (headless):** no Play without `CAN_PLAY`; every `PlayWhy` has a text; focus on Cancel in each question; hidden games appear nowhere, also not in search and Downloads names; hostile names; the menu by keyboard.
- **json:** 100,000 random inputs, cut at each byte, 17 levels, large numbers, double keys.
- **Privacy:** the earlier test plus a marker launch text, a marker collection name, a marker save path and a marker achievement: in no log, file, command line or environment. `play.bin` holds no marker.

**Logging, never:** app, name, path, option, any text, licence id, number of achievements, DLC, collections or hidden games, times of saves, the reason together with anything that names a game. Events: `play.reach reach`, `play.step step ms`, `play.refused why`, `play.down result state ms`, `play.closed how ms`, `play.up result state ms`, `play.end why code`, `play.lost`, `play.told`, `play.blocked`, `handover.started ms code`, `config.set op ok`, `groups.loaded ok ms`. How long a game ran is not logged.

**Lifetime E**, mock with `signed_in=1,apps=2000,play_ms=600000`:

| Scenario | Steps | Private | Commit | CPU | Our wakes/s |
|---|---|---|---|---|---|
| `play-tray` | a run in `Running`, no window | as `in-tray` | as `in-tray` | as `in-tray` | as `in-tray` |
| `play-after` | 20 runs of 1 s each with cloud, then settle | as `in-tray` | as `in-tray` | as `in-tray` | as `in-tray` |
| `extras-open` | game page with 1,000 achievements, scrolled once | 24 MB | 32 MB | 0.50% | reported |

- **The budget of the tray stays, also while a game runs:** 100 MB private, 150 MB commit, 0.5% of a core and 1 own wakeup per second, signed in, with the real core. The limits of `extras-open` are an assumption that may be corrected once, with the numbers in the report.
- An idle run ends with exit 2 if a bit of `QUERY_PLAY` is set; `play-tray` if bit 0 is not. Must-fail: `sync_ms=600000` in an idle run.
- **`pe`:** the host may hold the names of 4.1 and 10, so `LaunchApp`, `RunInstallScript` and `ShutdownApp` move from the forbidden names to what only the host may hold; window, web program and setup none. None may hold a never-resolved name.
- **`check-repo.ps1`:** the label `Play` is allowed only in `ui/src/ui/play.slint` and `ui/src/play.rs`; "Launch", "Start game", "Join game" and "Invite" stay forbidden. `rungameid` only in `hand_over.rs`, its test and the rules of the web program. `play.bin`, `play.tmp` and `play.bad` are private names. `PROVEN_PLAY` is `false` unless the report has a line for each of G-1 to G-8.
- **README:** which games hushwisp starts and which it hands on, what happens to saves, the unsaved list, `play.bin`, that launch options and accepted licences are shared with Steam.

## 15. Gates

`bool` constants, each `false` until its tests have passed. The lead opens each in a commit of its own, after a reviewer has read the record of the test. The mock ignores them. An `attended` build alone opens nothing; `--play-test` opens one only for that run and only for the app that the run names.

| Gate, file | Opens after | Shut means |
|---|---|---|
| `PROVEN_HANDOVER`, `host/src/hand_over.rs` | R-3 | no **Start in Steam** |
| `PROVEN_READ`, `core/src/lib.rs` | R-1 | no cloud line, achievements, DLC list, launch text; a licence counts as not accepted, as in Phase 3 |
| `PROVEN_GROUPS`, `core/src/groups.rs` | S-2 of Phase 4, R-2 | no collections. Comes with 10.5 in the next phase |
| **`PROVEN_PLAY`**, `core/src/play.rs` | **R-1 and G-1 to G-8, all of them** | no Play. No order of 7.2, no `LaunchApp` |
| `PROVEN_ACCEPT`, `core/src/licence.rs` | R-1, G-9 | "Accept it in Steam" |
| `PROVEN_TEXT`, `core/src/config.rs` | R-1, G-10 | the text can be read, not changed |

`PROVEN_PLAY` counts only together with `PROVEN_READ`: without reading, nothing could tell whether a save is safe.

`PROVEN_PLAY` has no half-open form, for example for games without a cloud. *Why:* `None` in 7.1 is itself a claim that only the tests can carry.

**If the owner declines the G tests,** the phase ends with Part B and **Start in Steam**. That is a complete product: one click more than Play, with Steam's own care for the saves.

## 16. Live tests

**Harness** as in Phases 3 and 4: `attended` build, host argument `--play-test=<name>`, saved sign-in only, no window, exit code 4 if another hushwisp runs, stock Steam closed in the normal way only if no game runs, nothing downloads and nobody used keyboard or mouse for 10 minutes, opened again afterwards. Every test implies `--no-announce`. Output `probe.play.*`: yes/no, ms, Valve's codes and states, sizes of callbacks. No name, id or count of a game; the test app is named only as "test app". A stop condition ends the series until it is understood.

### 16.1 Without the owner. They change nothing and start no game

| # | Test | Record | Stop if |
|---|---|---|---|
| **R-1** | `read`: signed in, the reading calls of 4.1 and 10 over the installed games, twice, 10 s apart. **Not** `SynchronizeApp`, `LaunchApp`, `ShutdownApp`, `RunInstallScript`, `RequestCustomBinaries`, `BUpdateAppOwnershipTicket` or a setter | every form plausible yes/no; which output of `GetQuota` is the total; share of games where the three sources of 7.1 agree; states outside 0 to 8 yes/no; keys for categories, launch options, `ufs` and `eulas` answer yes/no; a save root that we do not know, or `rootoverrides`, yes/no; exactly one account folder and it is ours yes/no; share of the games with cloud whose last known state passes rule 12; size or time of `local.vdf` changed by our sign-in yes/no, never opened (for a later phase); an accepted licence found yes/no; achievements have name and text yes/no; both rounds equal yes/no; longest check of section 5 in ms | crash, `overrun`, a value that changes the file of an app |
| **R-2** | Next phase, with 10.5. `groups`: one `Download` request | result code; read completely yes/no; JSON accepted yes/no; `favorite` or `hidden` found yes/no; size below 4 MiB yes/no | a result other than 1 |
| **R-3** | `handover`: section 9 with `steam://open/games` in place of the game link. Nothing is started but Steam | ms of the log-off; ms until our core is gone; Steam starts after that yes/no; Steam signed in by itself yes/no; hushwisp parked yes/no; one Steam only yes/no | two cores at once, Steam signed out, any game starts |
| **R-4** | `bench run --core real --signed-in` with the gates that R-1 to R-3 have opened | bench JSON | a budget is missed: report it, do not raise it |

Order: R-1, R-3, R-4. R-2 needs a passed S-2 and comes with 10.5.

### 16.2 With the owner. **Starting a game always needs his yes, for that game and that run**
He sits at the PC. The lead says before each one what will be started, what is written, and what can go wrong. Two test apps: **A** = 480 (Spacewar, Valve's sample; he agreed to installing it for Phase 3, starting it is a new question). **B** = a free single-player game with Steam Cloud by files, which passes section 5, which he **has never played**, and which he picks. For A the rules 2 and 3 of section 5 do not apply, because it is a sample for programmers with all kinds of features; nobody joins a server with it. For B every rule applies. **Only made-up files.** Before that its save folder is empty or missing; if not, B is the wrong game. Because of rule 12 he then starts and closes B once **in Steam**. Before each test the save folder is copied aside. No test may use a game with real saves.

| # | Test | Record | Stop if |
|---|---|---|---|
| **G-1** | A: start and close it, three times, the third time with **Stop**; then with the cloud switched off for A in Steam; then a cancel after the download | result and notice arrive, in ms; order of the signals; notice and number in each step; how many steps `NumGamesRunning` is behind the notices, at the start and at the end; what mode 4 answers, and a quota of 0 if A has none; what `RunInstallScript` answers; does the core end cleanly | crash, `overrun`, the game hangs at its end, the second start is dropped |
| **G-2** | B: start, let it write a save, close; then look in stock Steam; then delete the local file while **Steam is closed**, start with hushwisp: the file is back | 1250002 with 1, state 2; the file is in the cloud, seen in stock Steam; the download brings it back; the file has the same hash. Once without a connection: `GetRemoteStorageSyncState` before the game, after `(app, 4, 4)`, and with the connection back (7.5: does it turn to 5?). If the core takes the deletion as the user's wish instead, that is written down, and the download then has to be proven by G-13 | a file differs anywhere, or is gone although nobody deleted it |
| **G-3** | B: cancel right after the download; then start stock Steam and the game there | does Steam speak of an unfinished session; is the file unchanged | a file is missing, or a conflict |
| **G-4** | B: kill the host while the game runs and has written a new file; then stock Steam: start and close it once | is the new file found afterwards, and by whom; is `Crashed` shown; no exit step was sent | an **old** file is gone |
| **G-5** | B: a file of 20 MB; end the core in the middle of its upload, first by a takeover, then by a kill | conflict, new try or loss; does 7.6 finish it; hash. If G-2 has shown a download: the same kill in the middle of it | a file is lost or cut off on both sides |
| **G-6** | B: rename the save folder while the game runs, then close it. **a)** with our check; **a2)** empty the folder instead; **b)** with the check switched off, only in an `attended` build and for this run, and with a copy of the made-up files put aside | does the core read `ufs/savefiles` and the known folders again at the exit step; a) and a2) nothing is sent, the file in the cloud stays; b) whether the core really deletes in the cloud | a) or a2) sends anything |
| **G-7** | B: Steam is started while the game runs; the game goes on for 5 minutes and is closed. Then the same with Quit, Sign out and the end of the Windows session | the game goes on yes/no; both sign-ins live yes/no; **does stock Steam order a sync for B while B runs** yes/no; overlap in ms; upload good within 30 s; Steam then shows the same state; the block text of Windows is seen | the game ends or hangs, a conflict, the watchdog is used, stock Steam syncs B during the game |
| **G-8** | B: sleep for 10 minutes with the game open, wake up, save, close; once with, once without network on waking | which sync orders the core makes by itself; is the newest file the one in the cloud | an older file replaces a newer one |
| **G-9** | He reads and accepts one real licence that he wants to accept anyway | stored and read back; Steam does not ask again | Steam asks again, or another key changed |
| **G-10** | A: write `-test` as launch options, look in Steam, start A once, put the old text back | the same text in Steam; the core uses it once, not twice | another setting changed |
| **G-11** | **Start in Steam** with B | Steam starts it; the cloud is as before | two games start |
| **G-12** | `bench` while A runs for 30 min in the tray; playtime and one achievement of A afterwards on the website | bench JSON; arrived yes/no | a budget is missed: report it |
| **G-13** | Only with a second PC. B: save on PC 1, first start with hushwisp on PC 2, save there, back to PC 1. Then an upload that was cut off on PC 1, a newer save on PC 2, and **Try again** on PC 1 | the newest file arrives each time before the game starts; the last case answers 60 and changes nothing | an older file replaces a newer one |

Order: G-1, G-2, G-3, G-6, G-4, G-5, G-7, G-8, then the rest. After G-1 to G-8 he removes B himself, or asks us to.

**Never tested:** anti-cheat games, a conflict with real saves, `(app, 1, 3)`, kicking another PC, a switch of accounts with real saves.

### 16.3 What depends on them

| Unverified | Until proven | If it fails |
|---|---|---|
| Upload and download (G-2) | gate shut | the gate stays shut for good; Start in Steam |
| Cancel closes the record (G-3) | the same | after a cancel the game counts as `Crashed` |
| Two sign-ins at a takeover, and what stock Steam syncs meanwhile (G-7) | the same | log off first as in Phase 1, no order after the game, unsaved with `Offline`; if stock Steam syncs a running game: gate shut |
| First start on a PC, late upload (G-13) | rule 12, question of 7.6 | both stay for good |
| One account folder (R-1) | `Account` | no Play on that PC |
| End of the core during an upload (G-5) | the same | no takeover during `Saving` before it is done, with a new decision about the limit |
| Sleep (G-8) | the same | the gate stays shut. A warning is not enough: people close the lid |
| Meaning of the script's 0 (G-1) | 6.3 | stays as in 6.3 |
| `ufs` keys, quota (R-1) | `CloudUnknown` | games with that gap go to Steam |
| Save roots (R-1) | the six known ones | add one only by review |
| Playtime and achievements (G-12) | the page says nothing about them | the text beside Play says that they are missing |
| Categories (R-1) | our table | fewer games; never a guess |

## 17. Known risks that stay
- **A developer's wrong categories.** A game with anti-cheat that calls itself single-player and has no file of our list would be started. The core is Valve's and unmodified, but nobody can promise what a protected server makes of it.
- **The core deletes in the cloud what the game deleted.** That is how Steam works. We only make sure that a missing or emptied folder is not mistaken for it. A single file that vanishes for another reason is not noticed.
- **A folder that has lost some of its files, but not all,** passes our check. So does an online drive that shows files it has not loaded.
- **The moment between our check and the search of the core.** A drive that is unplugged in it, or during the search, is not noticed.
- **Kill or power loss during a game.** New files of that run are not registered. The list says so, but only if the user reads it.
- **Stock Steam started at once after a crash** works on its own; what it does with the open record was seen only with made-up files.
- **Other programs in the save folder.** Not our matter, and not noticed.
- **No overlay, no Steam Input layouts.** Some controllers will not work in games started here.
- **30 s more at a takeover** with two cores alive, and two sign-ins of one account during a game.
- **A foreign game** can play on with an old save. We can only say so afterwards.
- **Launch options and licences** are written into Steam's own settings. A mistake there shows up in stock Steam.
- **Collections** are read in a form that Valve can change on any day; then hidden games appear, with a note.
- **Terms of Steam.** Starting games with an unofficial client is the most visible thing that hushwisp can do. Valve can restrict accounts for it.
- **A new Steam version** closes Play until somebody lists the build **and repeats G-2, G-3 and G-6**. That is intended.

## 18. Order of work

**Before Phase 4 is merged** (new files only, no conflict with its open fixes):

| Owner | May start now |
|---|---|
| 1 | `ipc/src/play.rs` with its golden vectors, as a module that `wire.rs` does not use yet; the texts for the README |
| 2 | proof of the engine slots; `play_rules.rs`, `cloud.rs`, `play.rs` against `FakeImage`, the cloud model of `mock_play.rs` |
| 3 | second reading of the setters; `json.rs`, `licence.rs`, `config.rs`, `goals.rs`, `extras.rs` |
| 4 | `host/src/play.rs` as a pure state machine with the property test, `run_note.rs` |
| 5 | `play.slint` and `extras.slint` with made-up data, all texts |

**Only after Phase 4 is merged:** `wire.rs` and `PROTO`, the trait and the mock keys, everything in `core_thread.rs`, `app.rs`, `desk.rs`, `tray.rs`, the web page for licences, Inventory, `groups.rs` (needs its closed list of messages), tabs and menu in the window, bench.

**The phase is large, so it has three deliveries.** Each is merged and can be released alone; a later one never holds up an earlier one.

| Delivery | Content |
|---|---|
| **5a** | sections 9 and 10 without 10.5, with R-1, R-3, R-4 |
| **5b** | Part A with the gate shut: mock, tests, reviews. Then the G tests |
| **5c** | 10.5, collections. Moved to the next phase |

`PROTO = 7` with all messages comes with 5a, so the numbers do not change again. Until 5b, `Play` carries `Gate` and `Start` is answered with it.

1. The parts above, each on a branch of its own. About three owners compile at the same time.
2. Phase 4 merged. Owner 1 lands `PROTO = 7` and `Risk::Play`; owner 2 the trait and a mock that compiles, in one day's first commits.
3. **Owner 4 lands `hand_over.rs` first**, then Part B, then the run. *Why:* Start in Steam and Part B are useful with every gate of Part A shut.
4. Integration, CI green.
5. Review: one reviewer only for 7 and 8 with the question "how do I lose a save", one for section 5 and the handover, one for everything that writes a shared setting and for privacy, one for this spec against the code.
6. R-1 to R-4, gates, a report. This state can be merged and released.
7. G-1 to G-12 when the owner has time, offered to him once and together. Then `PROVEN_PLAY`, or not.

If Phase 6 reaches the same host files first, it lands first, and owner 4 rebases. Two phases never edit `app.rs` at the same time.

## 19. Done means
- The points below hold for each delivery, as far as they concern it.
- CI is green on a clean clone, including the must-fail runs. The zip passes `pe` and is at most 25 MB.
- The property test of section 14 has run 10,000 sequences without a lost file, an exit step too many, or one too late.
- With the real core and `PROVEN_PLAY` shut, no window shows Play, and a test proves that neither `LaunchApp` nor `SynchronizeApp` is reached.
- R-1 to R-4 are recorded, with the gates that they allow.
- G-1 to G-12 are recorded, or declined by the owner, with the gate shut that belongs to them. `PROVEN_PLAY` is open only if G-1 to G-8 have all passed.
- No save, setting or game of the owner changed in any test, except what G-9 and G-10 name.
- The signed-in tray is inside 100 MB, 150 MB, 0.5% CPU and 1 own wakeup per second, also while a game runs and after 20 runs.
- PARITY.md is brought up to date: what is done, what is shut, and the reason for everything that stays out.
- `docs/phase5/REPORT.md` says in plain words which games hushwisp starts, what happens to saves, and what is left to Steam.

## 20. What the second reviewer changed
The marks and forms of 4.1 and 10 were read out of the file once more; all agree. Changed:

| Was | Now |
|---|---|
| A takeover logged off before the game ended (Phase 1), so no upload was possible; the 5 s watchdog would have cut it | 8.3 |
| "Exit step sent" was noted before the order: after a kill, new files could count as saved | stage 3 only after the signal, 8.4 |
| Later uploads by themselves for days, from a state that only this PC remembers | 1 hour, then a question, 7.6 |
| The first start on a PC was allowed without any test for it | rule 12, G-13 |
| The exit step could wait in the queue behind a download that still ran | `Closed::Wait`, 7.4 |
| Save folders were noted before the download, and an emptied one passed | 7.1, 7.4 |
| The test for another account would have hit every first sign-in and missed a switch in stock Steam | 8.5 |
| Sign out emptied the unsaved list; a damaged list blocked only one run | 8.5 |
| A Quit could wait 30 s, but `--quit` waits 15 s | denied at once, 8.2 |
| After an error of a cloud call an exit step was still sent | none, 8.1 |
| One large phase | three deliveries, section 18 |
