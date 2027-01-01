# fasteam Phase 4 spec: friends, chat, notifications and web views

Status: final, checked by a second reviewer. File: `docs/phase4/SPEC.md`. It extends the specs of [Phase 1](../phase1/SPEC.md), [Phase 2](../phase2/SPEC.md) and [Phase 3](../phase3/SPEC.md); anything not mentioned here stays. Where this spec and a research report differ, this spec wins. "Must" is testable.

Marks: **[B]** seen in the installed `steamclient64.dll`, read as a file. **[B-js]** seen in the static scripts of Steam's own window. **[S]** public source, listed in section 17. **[L]** seen in a live test or log of this repo. **[M]** measured with a scratch program that opened public pages without a sign-in. **[G]** guess. **[S-n]**, **[O-n]**: depends on that live test in section 14. Everything else is a design choice. No call of this phase has run live yet.

## 1. Scope

**In:** friends list with state, game and picture; one-to-one text chat with history and unread counts; the user's own state; notices for messages and friend requests; one mark for other Steam news; web views for store, community, market, workshop, payment, support and Valve's web chat, in a program of their own.

**Out, and why**

| Left out | Reason | Where the user finds it |
|---|---|---|
| Group chats | About 50 more server methods with roles, rooms and bans [S]. A project of its own | Valve's web chat |
| Voice | Runs as WebRTC in Valve's web chat [S]. We found no other route that is in use today [G] | Valve's web chat, while that window is open |
| Sending pictures, emoticon pictures, stickers, reactions, link previews | They need Valve's BBCode, uploads and foreign pictures. They are shown as text | Valve's web chat |
| Adding, accepting, removing, blocking friends | The core has no method for it in this build [B]. A wrong call costs a friend | Web page |
| "Is typing", both ways | It tells others about a text that was not sent | parity phase |
| Friend groups, own nicknames for friends (editing), "last online", notice when a friend comes online or starts a game, clickable links in a chat | Rarely needed | parity phase |
| Busy or Away chosen by hand | Rarely needed | parity phase |
| Invitations to games, joining, trades by our own window | No launching; contacts others in the user's name | Web page or Steam |
| Windows toasts with buttons and pictures | They need an app registration. That belongs to the installer | parity phase |
| Signing in to web pages with the token of the core | See rule 5 | the user signs in inside the view |
| Launching | Phase 2's rule stays: no API, message, button or string for it | |

**Rules that decide every doubt**
1. Nothing goes to another person without the user's own click or key for exactly that. No automatic repeat, no automatic answer, no way to send from a command line, a file or another program.
2. The user's visible state never changes silently. Until he has chosen one, fasteam announces nothing. What it announces stands in the window all the time.
3. Stock Steam always wins. A takeover beats any other work.
4. No message text, name, id or picture of a friend in a log or on the disk. One exception, which the user has to switch on: a kept web sign-in (7.5).
5. The token never leaves the host, except to Valve's core. No web page, no other host and no other program of ours gets it or anything made from it.
6. A web view is a program of its own. It starts by a click, and when its window closes, all its processes end. Its folder is deleted, unless the user has chosen to stay signed in there.
7. A return value is no proof. If we do not know whether a message arrived, we say so.
8. If a check cannot be made, the answer is no.
9. A failure here never costs the sign-in, the library or the downloads.

**Live-run rule of Phase 1 stays.** Builders use the mock only. No builder opens a Steam page in a web view.

## 2. What the core does today, and what follows

- The core has two chat modes. fasteam runs in the one for Valve's web window [B; that our UI mode counts as the normal one is G].
- In this mode `SetPersonaState` sends nothing, `GetPersonaState` returns only a stored wish, and the core throws away new messages unless a game listens [B]. So none of the three is used.
- The core sends its status message at sign-in without a state [B]. The user is therefore probably shown as offline while only fasteam runs [S, O-1], and friends may show no state until we announce one [S, S-1].
- **"Friends stay live" is therefore not free.** It needs a state of ours, and the user has to choose it.
- Valve's own window sends its state, its chat and everything else as raw messages through `IClientSharedConnection` [B-js]. We use the same connection, for exactly two things: announcing the state and receiving what the server pushes. Requests go through `IClientUnifiedMessages`, which needs no structure and no frame of ours.
- The old way, `-nofriendsui`, is not used. It announces Online by itself [B], and Valve's window no longer uses it.

## 3. Files and owners

Edit only your own files. Ask the owner for a contract change. As in Phase 3, the first commits of owners 1 and 2 may add empty match arms in the other crates.

| Owner | Files |
|---|---|
| **1 shared, web, bench** | `Cargo.toml`, `Cargo.lock`, `crates/ipc/**`, `crates/log/**`, `crates/net/**`, `crates/auth/**` (only `Risk` and the move of 4.4), `crates/web/**`, `crates/bench/**`, `.github/**`, `tools/**`, `README.md` |
| **2 core** | `crates/core/**` |
| **3 host** | `crates/host/**` |
| **4 window** | `crates/ui/**` |
| **lead** | `docs/**`, the live tests |

| New file | Content |
|---|---|
| `ipc/src/social.rs`, `ipc/src/web.rs`, `ipc/src/pb.rs` | sections 4.1 to 4.4 |
| `core/src/social.rs` | the calls of section 5 |
| `core/src/social_wire.rs` | the messages of 5.4 and the one frame of 5.5. Pure, no `unsafe` |
| `core/src/mock_social.rs` | the mock of section 11 |
| `host/src/social.rs` | queue, unread counts, own state, notices. Pure rules, table-tested |
| `host/src/web_link.rs` | the web process, its job object, its folder |
| `host/src/settings.rs` | section 7.7 |
| `host/src/social_test.rs` | only with `attended`: the scripts of section 14, also the one for `web`, which runs on `fs-main` |
| `ui/src/friends.rs`, `ui/src/chat.rs`, `ui/src/ui/friends.slint`, `ui/src/ui/chat.slint` | section 8 |
| `crates/web/src/{main,window,view,rules,pages}.rs` | section 9. `rules.rs` and `pages.rs` are pure |

| Crate | Dependencies |
|---|---|
| `fasteam-web` (new, `fasteam-web.exe`) | ipc, log, net (only the crash report flag), `webview2-com = "=0.39.1"`, `windows` in the version that is already in `Cargo.lock` (0.62.2, which `webview2-com` accepts [S]); build: `embed-resource` |
| `fasteam` | more `windows-sys` features: `Win32_System_JobObjects` |
| all others | nothing new |

- `webview2-com` is MIT [S]. Its loader is linked statically, so there is no extra DLL [S]. The loader has a licence of its own, BSD 3-clause [S]: `package.ps1` adds that text by hand. If static loader and `+crt-static` do not link together, stop and ask the lead. Do not call the runtime's undocumented exports instead.
- **Borders**, enforced by `check-repo.ps1`: `fasteam-web` must not reach `fasteam-core`, `fasteam-auth` or `slint`. `fasteam`, `fasteam-ui` and `fasteam-core` must not reach `webview2-com`. The core stays without `fasteam-net`.

*Why the host starts the web program and not the window:* closing the window would orphan it, and only the host sees a sign-out or a takeover.

## 4. `fasteam-ipc` and `fasteam-net` (owner 1)

`PROTO = 4`. Header, body limit and "close on any error" stay.

### 4.1 Types
A friend is named by the **account id**, a u32. The SteamID is `0x0110000100000000 | id`, and only the core and `web/src/pages.rs` build it. Entries of another kind are skipped by the core. An id of 0 is a protocol error where a friend is meant.

```rust
#[repr(u8)] pub enum SocialReach { None = 0, Read = 1, Full = 2 }
#[repr(u8)] pub enum Presence { Unset = 0, Online = 1, Invisible = 2, Offline = 3 }          // the choice of the user
#[repr(u8)] pub enum Shown    { Nothing = 0, Online = 1, Away = 2, Snooze = 3, Invisible = 4, Offline = 5 } // sent last
#[repr(u8)] pub enum LinkState { Off = 0, Waiting = 1, Ready = 2, Failed = 3 }
#[repr(u8)] pub enum Notify   { Off = 0, Plain = 1, Name = 2 }
#[repr(u8)] pub enum Relation { None = 0, Friend = 1, Incoming = 2, Outgoing = 3 }           // None removes the row
#[repr(u8)] pub enum Mood     { Offline = 0, Online = 1, Busy = 2, Away = 3, Snooze = 4 }
#[repr(u8)] pub enum LineKind { Text = 0, Invite = 1, Other = 2 }
#[repr(u8)] pub enum SayWhy   { Sent = 0, Off = 1, SignedOut = 2, NotFriend = 3, TooFast = 4, Limited = 5,
                                Unknown = 6, Failed = 7 }                                    // Unknown: may have arrived
#[repr(u8)] pub enum WebState { Closed = 0, Starting = 1, Open = 2, Payment = 3, Failed = 4 }
#[repr(u8)] pub enum WebWhy   { None = 0, NoRuntime = 1, Create = 2, Crashed = 3, Protocol = 4, Disk = 5 }
#[repr(u8)] pub enum Page     { Store = 1, StoreApp = 2, Cart = 3, Community = 4, Profile = 5, Market = 6, Workshop = 7,
                                Chat = 8, Requests = 9, News = 10, Support = 11 }

pub const MAY_ANNOUNCE: u8 = 1; pub const MAY_SAY: u8 = 2;                                  // bits of `can`
pub struct Social { pub reach: SocialReach, pub can: u8, pub own: Presence, pub shown: Shown, pub link: LinkState,
                    pub notify: Notify, pub news: bool, pub web: WebState, pub web_why: WebWhy, pub keep: bool }
pub struct FriendRow<'a> { pub id: u32, pub relation: Relation, pub mood: Mood, pub app: u32, pub avatar: [u8; 20],
                           pub name: &'a str, pub nick: &'a str, pub game: &'a str }
pub struct Line { pub time: u32, pub ordinal: u32, pub from_me: bool, pub kind: LineKind, pub goes_on: bool, pub text: Secret }
```
No type here derives `Debug`. Messages print their variant name only. `Denial` gains `Payment = 3`.

`can` says which gates of 5.2 are open: without it the window could not know that a choice or a text field makes no sense. Other bits are a protocol error.

### 4.2 Host and window

| Kind | Message | Body |
|---|---|---|
| 0x10 | `Social` | the 10 fields in the order above, u8 each |
| 0x11 S | `FriendRows` | flags u8 (1 first, 2 last, 4 the core has no list; 4 only together with 1 and 2 and without rows), then packed rows. A row never spans two frames |
| 0x12 S | `Friend` | one packed row. Replaces the row with this id |
| 0x13 | `Unread` | count u8 (max 255), then per friend: id u32, count u16 (1 to 999). A complete picture |
| 0x14 S | `Chat` | friend u32, flags u8 (1 reset, 2 older ones exist, 4 load complete, 8 load failed, which ends the load, too, and comes without 4), count u8, then lines |
| 0x15 | `Said` | request u32, friend u32, why u8, code i32 |
| 0x16 | `Show` | what u8 (1 friends list, 2 chat, 3 game page), id u32 (0 for 1) |
| 0x8C | `Look` | what u8 (0 nothing, 1 friends list, 2 chat), friend u32 (0 unless 2) |
| 0x8D | `Own` | what u8 (1 state, 2 notices, 3 keep the web sign-in), value u8 (a `Presence` that is not `Unset`, a `Notify`, or 0 and 1) |
| 0x8E S | `Say` | request u32, friend u32, length u16 (1 to 2,000), text |
| 0x8F | `Seen` | friend u32 |
| 0x90 | `Older` | friend u32 |
| 0x91 | `Web` | page u8, id u32 (needed for 2 and 5, allowed for 7, otherwise 0) |
| 0x92 | `WebFront` | 0. Only brings the web window to the front |

- **Packed row:** id u32, relation u8, mood u8, app u32, avatar 20 bytes, name length u8 (max 128), nick length u8 (max 128), game length u8 (max 64), name, nick, game. That is 33 bytes plus text. At most 2,500 rows per load. An avatar of zeros means none.
- **Line:** time u32, ordinal u32, from_me u8, kind u8, goes_on u8, length u16, text. That is 13 bytes plus text. A long message is cut into parts at character borders; `goes_on` means that the next line belongs to the same message. Above 16 KiB it ends with "...".
- Text is valid UTF-8 without NUL. S: writer and reader overwrite their frame buffers afterwards.
- `control` gains `QUERY_SOCIAL: usize = 4`: bit 0 list sent to this window, 1 chat open, 2 web process or its folder exists, 3 link ready, 4 a request is open, 5 a state is announced (`Shown` is not `Nothing`).

**Golden vectors (computed)**
- `Social{Full, 3, Online, Online, Ready, Plain, false, Closed, None, false}` = `0A 00 10 00 02 03 01 01 02 01 00 00 00 00`
- `FriendRows(3, [{10, Friend, Online, 0, 00..13, "Ab", "", ""}])` = `24 00 11 00 03 0A 00 00 00 01 01 00 00 00 00 00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 11 12 13 02 00 00 41 62`
- `Unread[(10, 3)]` = `07 00 13 00 01 0A 00 00 00 03 00`
- `Chat{10, 1, [{256, 1, false, Text, false, "Hi"}]}` = `15 00 14 00 0A 00 00 00 01 01 00 01 00 00 01 00 00 00 00 00 00 02 00 48 69`
- `Said{7, 10, Sent, 0}` = `0D 00 15 00 07 00 00 00 0A 00 00 00 00 00 00 00 00`; `Show{2, 10}` = `05 00 16 00 02 0A 00 00 00`
- `Look(Chat(10))` = `05 00 8C 00 02 0A 00 00 00`; `Own(State(Invisible))` = `02 00 8D 00 01 02`
- `Say{7, 10, "Hi"}` = `0C 00 8E 00 07 00 00 00 0A 00 00 00 02 00 48 69`
- `Seen(10)` = `04 00 8F 00 0A 00 00 00`; `Older(10)` = `04 00 90 00 0A 00 00 00`; `Web{StoreApp, 10}` = `05 00 91 00 02 0A 00 00 00`

### 4.3 Host and web program
The same header and limits, but a set of messages of its own in `ipc/src/web.rs`. The window cannot read them, and the web program cannot read those of the window.

| Direction | Kind | Message | Body |
|---|---|---|---|
| to web | 0x01 | `Hello` | proto u16, build u64, mock u8, keep u8 |
| | 0x02 | `Open` | page u8, id u32 |
| | 0x03 / 0x04 | `Focus` / `Bye` | 0 |
| from web | 0x81 | `Hello` | proto u16, build u64 |
| | 0x82 | `State` | state u8 (`Open`, `Payment` or `Failed`), why u8 |
| | 0x83 | `Page` | what u8 (1 friends list, 3 game page), id u32 |

`Open{StoreApp, 10}` = `05 00 02 00 02 0A 00 00 00`; `State{Failed, NoRuntime}` = `02 00 82 00 04 01`.

**No message carries an address, a title or a secret.** The address is made in `web/src/pages.rs` from the page and the number.

### 4.4 Shared protobuf code, `Risk`, `net`, `log`
- Move `varint`, `put_int`, `put_fixed64`, `put_bytes` and the bounded reader from `auth/src/proto.rs` to `ipc/src/pb.rs`, without a change in behaviour. The limit of fields becomes an argument: 64 for the sign-in, 4,096 for lists of messages. The reader gains fixed32.
- `Risk` gains `Social = 5` with its own arm in `take_risk`. Today an unknown byte is read as `SignIn`.
- `Site` gains `Avatars` = `avatars.steamstatic.com` [B]. Keep-alive as for `Covers`.
- `Proc` in `fasteam-log` gains `Web`, file `web.log`.

## 5. Core (owner 2)

### 5.1 Closed list of calls
Methods are found by name; objects by engine slot and class name; `this` first, `extern "system"`. The number on each side of the arguments ("marks") is searched in the wrapper as in Phase 3, 4.2. The forms and marks below have two readers [B].

| Interface (slot, class) | Method and form | Marks | Trap |
|---|---|---|---|
| `IClientFriends` (13, `IClientFriendsMap`) | `GetFriendArray(*mut u64, *mut i8, i32 max, i32 flags) -> i32` | 80FD04D8, 82232000 | -1 if the list is not loaded; the full count even above `max`. Clamp both. Both arrays have `max` entries |
| | `GetFriendRelationship(u64) -> i32` | C7509DDB, C867F4C7 | |
| | `GetFriendPersonaState(u64) -> i32` | BB9A6E86, BCB20473 | |
| | `GetFriendPersonaName(u64) -> *const c_char` | 3063E884, 317BBD72 | can be null; copy before the next call |
| | `GetPlayerNickname(u64) -> *const c_char` | E169AE35, E28C184E | the same |
| | `GetFriendGamePlayed(u64, *mut [u8; 24]) -> u8` | E0CE1828, E1FF467D | use it only if the result is 1. Bytes 8 to 23 are the address and lobby of the friend: never read them |
| | `GetFriendGamePlayedExtraInfo(u64) -> *const c_char` | A6127B95, A77F38DC | can be null |
| | `GetFriendAvatarHash(*mut u8, u32 size, u64) -> u8` | 857CD7BA, 869959BB | size at least 41, else 0. 40 hex digits and NUL |
| `IClientSharedConnection` (69, `IClientSharedConnectionMap`) | `AllocateSharedConnection() -> u32` | 309E423E, 357151AC | |
| | `ReleaseSharedConnection(u32)` | 6BCDC51D, 70A1138C | only a number that we got |
| | `RegisterServiceMethodHandler(u32, *const c_char)` | CD563E36, D22E39B8 | |
| | `SendMessage(u32, *const u8, u32) -> u8` | 8AD70A51, 8FAC11C7 | **does not check the number, and a malformed frame can crash the core** |
| | `BPopReceivedMessage(u32, *mut Buffer, *mut u32) -> u8` | C37B2BD8, C854A160 | 5.5 |
| `IClientUnifiedMessages` (52, `IClientUnifiedMessagesMap`) | `SendMethod(*const c_char, *const u8, u32, u64 = 0) -> u64` | 3A827C55, 3E68FF95 | 0 = failed |
| | `GetMethodResponseInfo(u64, *mut u32 size, *mut i32 result) -> u8` | 2E0D5B7E, 31F597C5 | 0 = not finished |
| | `GetMethodResponseData(u64, *mut u8, u32, u8 release) -> u8` | 10A0688D, 148B1ADE | 0 if the buffer is too small |
| | `ReleaseMethod(u64) -> u8` | A62F2683, AA1AD4D8 | an answer that is never released stays in memory. Allowed while the answer is still missing: the core then drops it when it comes [B] |
| | `SendNotification(*const c_char, *const u8, u32) -> u8` | 044E3DA5, 083B6600 | |

The three getters of the engine take `(engine, user, pipe)`, as for slot 8.

- The methods of `IClientUnifiedMessages` and the five of `IClientSharedConnection` were read out again while writing this spec, without a difference. The review read all methods of this table a third time, with the same result.
- **Never resolved**, in addition to Phases 2 and 3: `InitiateConnection` (starts a login), `SendMessageAndAwaitResponse`, `RegisterEMsgHandler`, `SetPersonaName`, `SetPersonaNameSDK`, `SetPersonaState`, `GetPersonaState`, `SendMsgToFriend`, `ReplyToFriendMessage`, `SetListenForFriendsMessages`, `RequestFriendMessageHistory`, `ClearChatHistory`, `SetIgnoreFriend`, `HideFriend`, `SetPlayerNickname`, `CreateFriendsGroup`, `DeleteFriendsGroup`, `RenameFriendsGroup`, `AddFriendToGroup`, `RemoveFriendFromGroup`, `InviteUserToGame`, `InviteFriendToClan`, `InviteUserToChatRoom`, `RequestTrade`, `TradeResponse`, `CancelTradeRequest`, `JoinChatRoom`, `JoinClanChatRoom`, `JoinChatRoomGroup`, `SendChatMsg`, `SendClanChatMessage`, `SetRichPresence`, `SetPlayedWith`, `SetCommunityPreference`, `VoiceCall`, `VoiceCallNew`, `ActivateGameOverlay`, `GetSmallFriendAvatar`, `GetMediumFriendAvatar`, `GetLargeFriendAvatar` (they would fill the picture cache in the Steam folder [G]), `RequestUserInformation`, `RequestWebAuthToken`, `GetCurrentWebAuthToken`, and on the engine `SetClientCommandLine`. The unit test compares the code with this table.

### 5.2 Which build may do what

| `SocialReach` | Condition | Allowed |
|---|---|---|
| `Full` | `Trust::Tested`, every method of 5.1 with both marks, `PROVEN_LINK` | everything that the other gates allow |
| `Read` | the eight methods of `IClientFriends` with both marks | the list |
| `None` | otherwise | nothing |

**Gates** in `core/src/social.rs`, each `bool = false`: `PROVEN_LINK` (S-2), `PROVEN_STATE` (O-1), `PROVEN_CHAT` (O-2). Without `PROVEN_STATE` nothing is announced, without `PROVEN_CHAT` no text is sent and nothing is marked as read. The mock ignores the gates. `Core::social_can()` reports the last two as the bits of `can`, both 0 below `Full`. An `attended` build alone opens nothing. Exceptions, and only in a run with `--social-test`: `link` and `handover` open `PROVEN_LINK`, `state` opens that and `PROVEN_STATE`, `chat` opens all three.

**`--no-announce`**, a host argument in every build: the stored choice is neither used nor changed, `announce` is never called, and `MAY_ANNOUNCE` is 0. A successor gets it too. Every `--content-test` and every `--social-test` except `state` and `chat` implies it. *Why:* once the owner has chosen Online, a benchmark or a test would otherwise show him online.

A missing method is never a `Refusal`.

### 5.3 API
```rust
pub enum CoreEvent { .., FriendChanged(u32), FriendsChanged, LinkMessage, News }     // no Debug

pub enum Ask    { Sessions, History { friend: u32, before: Option<(u32, u32)> }, Say { friend: u32, text: Secret } }
pub enum Reply  { Sessions(Vec<Session>), History { lines: Vec<Line>, more: bool },
                  Said { time: u32, ordinal: u32, text: Option<Secret> }, Failed { code: i32 }, Lost }
pub struct Session { pub friend: u32, pub unread: u16 }
pub enum Push   { Message { friend: u32, line: Line, quiet: bool }, Read { friend: u32, time: u32 }, News, Gap }
pub struct Ticket(/* private */);                                                    // one open request

pub trait Core { /* as before, plus: */
    fn social_reach(&self) -> SocialReach;
    fn social_can(&self) -> u8;                                                      // MAY_ANNOUNCE | MAY_SAY
    /// Friends and open requests. None: the core has no list yet.
    fn friends(&mut self, out: &mut Vec<u32>) -> Result<Option<()>, CoreError>;
    fn friend(&mut self, id: u32, with: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError>;
    /// Allocates, empties and registers. True once it is ready. `link_close` releases it.
    fn link_open(&mut self) -> Result<bool, CoreError>;
    fn link_close(&mut self);
    fn announce(&mut self, state: Shown, first: bool) -> Result<bool, CoreError>;
    fn ask(&mut self, ask: Ask) -> Result<Option<Ticket>, CoreError>;                // None: not accepted, nothing was sent
    fn answer(&mut self, ticket: &Ticket) -> Result<Option<Reply>, CoreError>;       // releases it with the answer
    fn forget(&mut self, ticket: Ticket);
    fn mark_read(&mut self, friend: u32, time: u32) -> Result<(), CoreError>;
    /// Everything that was pushed since the last call.
    fn pushes(&mut self, on: &mut dyn FnMut(Push)) -> Result<(), CoreError>;
}
```
**There is no function that sends bytes or takes a method name.** *Why:* the shared connection has no list of allowed messages. Whoever can send freely on it can trade, buy and rename in the user's name.

- **Friends:** flags 0x86 (friends and open requests) [S, S-1]. The relationship decides: 3 friend, 2 request received, 4 request sent [S]; any other is skipped. At most 2,500.
- **Mood:** 0 and 7 offline, 1, 5 and 6 online, 2 busy, 3 away, 4 snooze [S]; anything else offline.
- **Game:** the low 24 bits of the first u64, only if bits 24 to 31 are 0 [S]. Then `game` is `GetAppData common/name`, which can be empty for a game that the user does not own [G]. Otherwise `game` is the extra info.
- **Text from others** (names, messages): lossy UTF-8. Remove control characters except line feed in messages, and the direction marks U+200E, U+200F, U+202A to U+202E and U+2066 to U+2069.
- **Callbacks:** 304 with 16 bytes gives `FriendChanged` from the u64 at 0 [B], or nothing if that is no person. With another length: `FriendsChanged`. 1010019 gives `FriendsChanged`; its layout is not settled, so it is not read. 1160001 gives `LinkMessage` [B]. 1020071 and 1020060 give `News` if one of the counts is not 0: the u32 at 4 of 8 bytes, or any of the three u32 of 12 bytes [B]; with another length they are ignored. 1020042 is never read: it would carry a web token. The closed list in the test grows by these.

### 5.4 The messages, a closed list

| Use | Method | Fields sent | Fields read |
|---|---|---|---|
| `Sessions` | `FriendMessages.GetActiveMessageSessions#1` | 2 = 1 | 1 session: 1 account id, 4 unread |
| `History` | `FriendMessages.GetRecentMessages#1` | 1 own SteamID fixed64, 2 friend fixed64, 3 = 50, then for older ones 8 time and 9 ordinal of the oldest line | 1 message: 1 account id, 2 time, 3 text, 4 ordinal; 4 more |
| `Say` | `FriendMessages.SendMessage#1` | 1 friend fixed64, 2 = 1, 3 text, 4 = 0, 8 a random id | 1 changed text, 2 time, 3 ordinal, 4 text without BBCode |
| `mark_read` | `FriendMessages.AckMessage#1`, a notification | 1 friend fixed64, 2 time | none |
| push | `FriendMessagesClient.IncomingMessage#1` | | 1 friend, 2 type, 4 text, 5 time fixed32, 6 ordinal, 7 sent from another device, 8 text without BBCode, 9 low priority |
| push | `FriendMessagesClient.NotifyAckMessageEcho#1` | | 1 friend, 2 time |
| push | `SteamNotificationClient.NotificationsReceived#1` | | nothing. It only means `News` |

Field numbers and types come from the descriptions inside the DLL [B] and from Valve's scripts [B-js]. **Never write** any other field. A unit test compares the names and numbers in the code with this table.

- Field 8 of `Say` is 16 random hex digits, as in Valve's window [B-js], from the random generator of Windows. That the server drops a second message with the same id is not proven, so rule 1 stays: no repeat.
- History asks for text without BBCode, by leaving field 6 out. If a pushed message lacks field 8, field 4 is shown as it is.
- Message types [S]: 1 text; 3 is an `Invite`, without its content; 2, 6 and other notices without text are dropped; anything else with text is `Other`.
- A message of a person who is no friend is dropped and not counted.
- **Answers:** `GetMethodResponseInfo` in each step while a request is open. Result first, then the data, with release = 1. An answer above 1 MiB is released and counts as failed. After 30 s without one: `Lost`, and release. **For a `Say` the results 2, 3 and 16 are `Lost` too**: the core itself gives up after 20 s and then says 2, whether the text went out or not [B]. At most 4 open requests. All buffers for text are `Secret`.
- `Said` returns field 4, else field 1, else nothing. The window then shows what the friend really got.

**Golden messages** (own SteamID 0x0110000100000007, friend 0x0110000100000008, time 256, id `0123456789abcdef`)
- Sessions `10 01`
- History `09 07 00 00 00 01 00 10 01 11 08 00 00 00 01 00 10 01 18 32`
- Say "Hi" `09 08 00 00 00 01 00 10 01 10 01 1A 02 48 69 20 00 42 10 30 31 32 33 34 35 36 37 38 39 61 62 63 64 65 66`
- mark_read `09 08 00 00 00 01 00 10 01 10 80 02`

### 5.5 The shared connection
**Opening**, once per sign-in, when the core is `In`: allocate (0 = failed); pop until 0, because the core can put EMsg 5501 there first [B]; register the three pushes; pop again.

**The buffer** is ours, so that the core allocates nothing for us [B, not run, S-2]:
```
48 bytes: 0 ptr | 8 i32 size | 12 i32 grow = -1 | 16 i32 get | 20 i32 put | 24 i32 max put | 28 u16 tab
          | 30 u8 error | 31 u8 flags = 0 | 32 fn get overflow | 40 fn put overflow
handlers: extern "system" fn(*mut Buffer, i32) -> u8, both return 0
```
- Memory: 65,536 bytes plus 256 with a pattern behind them, as in Phase 2. A changed pattern is `overrun`.
- Before **every** pop: get, put, max put and error to 0. Afterwards: pointer, size, grow and handlers unchanged, 0 <= put <= size. If not: `overrun`.
- Error bit set: the message was too long. It is lost, and `pushes` reports `Gap`.
- At most 64 pops per step. A message is wiped after reading.
- **Reading:** u32 `EMsg | 0x80000000`, u32 header length, header, body, each length checked. Only EMsg 146 and 147 with one of the three names in header field 12 count [G, S-2 shows which number arrives]; any other message is dropped unread.

**Announcing** is the only frame that we ever send: EMsg 716, empty header. The core adds session and SteamID, and its length check accepts an empty header [B]. No test before O-1 can send this frame, because every form of it announces something. So O-1 begins with Invisible.

| Field | Value |
|---|---|
| 1 `persona_state` | 0 offline, 1 online, 3 away, 4 snooze, 7 invisible |
| 5 `persona_set_by_user` | **always 0** |
| 7 `need_persona_response` | 1 for the first one after a sign-in, else 0 |
| 8 `is_client_idle` | 1 for away and snooze, else 0 |

- *Why field 5 is 0:* the other Steam windows of the account take over a state that carries 1, and with "offline" they sign out of chat [B-js]. A choice in fasteam is for fasteam only.
- **Never field 2:** it is the public name. The frame is built by a function that takes only `Shown` and `first`, and it is read back and compared before each call.
- Golden: invisible, first = `CC 02 00 80 00 00 00 00 08 07 28 00 38 01 40 00`; away = `CC 02 00 80 00 00 00 00 08 03 28 00 38 00 40 01`.
- Sent only if the link is ready and the core is `In`.

`link_close` runs before each `LogOff`, when `In` is lost, and in `close`.

## 6. Traps in the existing code
| Place | What to do |
|---|---|
| `real.rs`, `CallbackMsg::event` | Extend the list, its promise about payloads and the closed-list test together |
| `real.rs`, `step` | Events are given out while the core is borrowed. The host collects ids and reads rows after the step |
| `core_thread.rs`, wait of 0 ms while a click waits | Only if that click can be answered now. Otherwise it is a busy loop |
| `desk.rs` | Texts and ids need their own queue, wiped on drop. Merging `Friend` rows one by one is slow: above 32 changes send the whole list |
| `ui_link.rs`, 16 slots | A list, a history and a burst are one item each (`Outgoing::Many`) |
| `app.rs`, wait handles | "Index 0 is the window" is no longer true with a third handle. Compare the handle |
| `app.rs`, end of the process | Window and web program get their goodbye together and share one limit of 2 s. The job of the web program is ended (`TerminateJobObject`) **before** `relaunch`, also in `cut_off`: otherwise the successor finds a folder in use |
| `app.rs`, `quit` and `sign_out` | Only `fs-main` knows about a payment page. It has to deny before it sets `quit_wanted` or sends a command. The core thread cannot: while parked it ends at once |
| `app.rs`, `WM_TRAY` | Clicks on a balloon (`NIN_BALLOONUSERCLICK`) are not handled today |
| `app.rs`, `denial` | An unknown number becomes "a game is running". `Payment` needs its own text |
| `app.rs`, watchdog | It must end the job of the web program too |
| `tray.rs`, `copy` | Never cut inside a surrogate pair |
| `spawn.rs` | Generalise the program name and add an environment. Exactly two handles stay, plus the job in the attribute list, whose size and count are fixed to one entry today |
| `pe.rs`, `package.ps1`, `ci.yml` | They know two programs. An unknown name must fail, not count as a window |

## 7. Host (owner 3)

### 7.1 Threads, commands, ticks
- `fs-core` makes all calls. Command bit `SOCIAL = 1024`. `Shared` gains a FIFO of 8 orders from the window with its number, and one slot for output. Texts in it are `Secret`.
- **What the window gets by itself:** after every greeting `Social` and `Unread`; both again at each change, and `Unread` also after each new sign-in, even if it is empty and unchanged: the window drops its counts at the end of a sign-in. A `Show` for a window that has to be opened first waits for its greeting. `Social` for a change of the web view comes from `fs-main`, everything else in it from `fs-core`: one struct behind one mutex, always sent complete.
- Order per tick: ..., content, then at most **one** order, one slice of the list, the open requests, the pushes.
- Tick **300 ms** while a chat is open in a greeted window or a request is open, else 1100 ms. No new timer and no new thread. A message in the tray is noticed at most about 1.1 s late.
- `Risk::Social` is written before the first use of each group in a process (list, link, each kind of request, announcing) and cleared 10 s later or at a normal stop. A second use inside that time only extends it. The mark of another group of calls (`SignIn`, `Library`, `SignOut`, `Content`) is never overwritten; the call waits. A `Say` that has waited 10 s is answered with `TooFast` and not sent: a text must not go out long after the key. Found at start: reach is `None` for this run.
- An `Err` from any social call: reach `None` for this run, link closed, everything open answered with `Failed`. Nothing else stops. One log line.

### 7.2 Own state
The choice is kept in `settings.bin`. At `Unset` nothing is sent, ever.

| Situation | Sent |
|---|---|
| The user chooses Online or Invisible | that state |
| He chooses Offline after something was sent in this session | offline, once |
| Sign-in or reconnect with Online or Invisible stored | that state, but away or snooze if the PC has been idle that long. The window says so permanently (8.2) |
| The same with Offline or `Unset` | nothing |
| Online, and no key or mouse for 5 minutes / 2 hours | away / snooze; back to online with the next input |
| Quit or Sign out, if something was sent | offline, directly before the log-off, without waiting and outside of the limits below |
| Takeover, end of the Windows session | nothing. The log-off ends the session at Valve anyway. One more frame costs time, and stock Steam is signing in at that moment |

- The times are those of Valve's window [B-js]. `GetLastInputInfo` is asked in the existing tick, only while `Shown` is Online, Away or Snooze.
- At most one message per 5 s and 10 per 5 minutes; the newest state wins. A state that waits is not `Shown` yet. **A choice of Invisible or Offline by the user never waits:** being seen too long is worse than one message too many. The limits then only hold back the next Online, away and snooze.
- **The choice belongs to the account.** It goes back to `Unset` whenever the stored sign-in is deleted (Sign out, results 26 and 27, expired, damaged), and when a new sign-in is stored while none, or one with another SteamID, was stored before. The reset is written before the new session is. If it cannot be written, delete the file; if that fails too, the sign-in ends as `NotStored`. *Why:* a sign-in that expired is gone without a Sign out, and the next person would be shown online by a choice that was not his.
- `Shown` goes back to `Nothing` with each loss of `In`.

### 7.3 Friends list
- The host keeps no friends table. It reads the list in slices of 8 ms when `Look(Friends)` or `Look(Chat)` comes, sends it as one item and forgets it. If the core has no list yet: again each tick for 30 s, then `FriendRows` with the flag 4. Never an empty list: that would say that he has no friends. At the first `FriendsChanged` after that, the list is read again.
- While a window looks: `FriendChanged` ids are collected without duplicates, and after the step each row is read once, the first ones at once and then at most once per 2 s: each hand-over wakes the main thread, too. Above 32, or at `FriendsChanged`: the whole list, at most once per 2 s.
- Without a window that looks, the ids are dropped without a call. Exception: `FriendsChanged` counts the received requests if a notice for them is allowed (7.6), at most once per 10 s.
- **At the end of a sign-in** (Sign out, `Held`, `Out`) the host drops counts, ids, the target of a balloon and the news flag, and sends `Unread` with 0. A lost connection drops nothing.

### 7.4 Chat
- **Counts:** `Sessions` once after each sign-in or reconnect with the link ready, and after a `Gap`. Then pushes add, and `Read` clears if its time is not older than the last message. At most 255 friends, 999 each.
- **A chat opens** (`Look(Chat)`): `History` without `before`, sent with the flags reset and complete. Pushes for this friend follow as lines, and if the history failed, without waiting for it. `Older` asks for the 50 before the oldest one, at most 500 lines in all.
- **A push without that chat open:** the count grows, the text is wiped at once. The server has it, and `History` brings it back. `quiet` (low priority) gives no notice. A line sent from another device is shown but not counted.
- Lines are ordered by time and ordinal, and the same pair is shown once. More than 200 waiting lines: drop them, load the history again.
- **`Say`:** checked again in the host: reach, gates, the choice is Online or Invisible and `Shown` is not `Nothing` (else `Off`), `In`, link ready, friend (`GetFriendRelationship` is 3), 1 to 2,000 bytes, valid text. Then the limits: one per second, 10 per minute and friend, 20 per minute in all, one open `Say`. Then exactly one `ask`. The limits are ours; the core has none on this path [B].

| Outcome | Answer |
|---|---|
| result 1 | the line with the text that the server returned, then `Said(Sent)` |
| 15 | `NotFriend` |
| 84 | `Limited`; no `Say` for 60 s |
| another result | `Failed` with the code |
| `Lost`, or the sign-in is lost while it is open, or a call failed with `Err` while it is open | `Unknown` |
| `ask` gives `None` | `SignedOut` |

- **Never repeated by us**, in no case.
- **`Seen`:** `mark_read` with the time of the newest line that this window got, at most once per 2 s and friend. It clears the count on all devices of the user [B-js]. The friend is not told [G].
- An order of a window that is gone, or one that waited while a Quit, takeover, sign-out or loss of `In` came, is dropped and wiped. A window that still exists gets `SignedOut`. A text never survives into another process.

### 7.5 Web program
`web_link.rs`. At most one process. `Web` starts it, or sends `Open` and `Focus` to the running one, also for the page that was asked for last: the user may have gone on from there. `WebFront` sends only `Focus`, and nothing if no view runs. **In `Payment` every `Web` sends only `Focus`**: a click elsewhere in fasteam must not throw a payment away. The web program does the same with an `Open` that was sent before the host heard of the payment.

- Start as for the window: our own folder, handle list, exactly two pipe ends, no address on the command line. `Hello` within 10 s with the same `proto` and `build`, else the program is ended: `Failed(Protocol)`.
- **Environment:** a copy that the host made at the start of `main`, before Valve's code was loaded, without the variables that begin with `WEBVIEW2_`. *Why:* the core can add variables of its own to our process [G], and pages must not run in a program that carries them.
- It is born inside a job object with kill-on-close (`PROC_THREAD_ATTRIBUTE_JOB_LIST`). The host holds the only handle, and it cannot be inherited. *Why a job:* the end of the pipe covers a normal death of the host, but not a hung program or browser processes that stay behind.
- **End of a view:** the program has ended, or `Bye` and 2 s. Then up to 5 s until the job is empty, then the job is closed. Then `<data_dir>\web` is deleted. One thread `fs-web` does this and ends. If the folder stays: `web.wiped ok=false`, `Failed(Disk)`, and again before the next view and at the next start. **No new view starts while an old folder exists.** The deletion never follows a link.
- **Kept web sign-in**, off by default. With it the view uses `<data_dir>\web-kept` and a normal profile instead of `web` and InPrivate, and that folder stays. *Why offered:* otherwise every look into the store that needs a sign-in costs a scan with the phone. *Why off:* cookies, pages and with them names stay on the disk; the browser encrypts the cookies for the Windows user [G], nothing else.
  - The folder is deleted at Sign out, when the user switches it off, and when a new sign-in belongs to another account than the last one (the test of 7.2). Each deletion waits for the end of a view and follows the rules above, with `web.wiped`. Until it has worked, no view starts and the switch shows off.
  - A change while a view is open counts from the next view on.
  - A kept folder does not count in bit 2 of `QUERY_SOCIAL`.
- **A click while the last view is still ending** shows `Starting` and waits for it; the newest click counts. Only after 10 s it is `Failed(Disk)`. At the start of the host the deletion is also tried for 5 s before anything is said: after a takeover the last processes can still be ending.
- Tried by the review with a blank page [M]: all 6 browser processes were in the job; after the job was closed they were gone in 41 ms, and the folder could be deleted at once. A page that is signed in, busy or in a call has not been tried (S-3, O-3).

| Event | Action |
|---|---|
| The window of fasteam closes, or the connection is lost | nothing |
| `Held`, `Out`, a lost connection, parking | nothing. The view has a sign-in of its own, and a payment must not end because of ours |
| Sign out | end the view, delete a kept folder too. In `Payment`: denied with `Denied(Payment)` |
| Quit | end the view. In `Payment`: denied with `Denied(Payment)` and a balloon, by `fs-main`, before anything is sent to the core, also while parked. `--quit` then returns 3 |
| Quit again after "the core is not responding" | the forced end of Phase 1. It is not denied |
| Takeover, end of session, watchdog | end the view; never denied, never waited for by the core. The successor deletes the folder and does not open it again |
| Crash of the host | the job closes with its handle; the next start deletes the folder |
| Crash or protocol error of the view | `Failed`, no restart |

- `Page(..)` from the view opens our window at the friends list or at the page of that game, at most once per 2 s. It never starts anything.
- A web view needs no sign-in of fasteam, no core and no `reach`. It also works while fasteam is parked.

### 7.6 Notices
One function `notify(kind, target)` over the balloon of `tray.rs`.

| Kind | When | Text with `Plain` | Text with `Name` |
|---|---|---|---|
| Message | a push that is counted | "New message" or "N new messages" | "New message from <name>", or "N new messages" if from several |
| Friend request | the number of received requests grew since the last look, not at the first look after a sign-in | "New friend request" | the same |

- **Default `Plain`.** *Why no name:* Windows can keep a balloon in its notification centre, on the disk and on the lock screen [G], outside our control. `Name` says so (8.2). The text of a message is never shown, in no setting.
- None if the chat of that friend is open and our window is in front. None unless `SHQueryUserNotificationState` says "accepts notifications" [S]. It is asked only when a notice is due.
- At most one per 5 s; what comes in between is counted together at the next tick. Flags: `NIIF_RESPECT_QUIET_TIME` and our own icon.
- A click opens the chat if all notices since the last click came from one friend, else the friends list. Every other balloon (Quit denied, core not responding, ...) clears the target, and so does the end of a sign-in: a click on an old balloon in the notification centre then only opens the window.
- **Other news** (trade offers, comments, gifts, items): only `news = true` in `Social`, a dot in the window. No balloon, no number, and nothing is marked as read at Valve. The host clears it when it hands `Page::News` to the web program.
- Tooltip: adds "new messages" while a count is not 0. No number, no name.

### 7.7 `settings.bin`
`<data_dir>\settings.bin`: `FSE1`, version u8 = 1, `Presence` u8, `Notify` u8, keep u8. The first stored settings of the product. No account, no id. Written like the vault: temporary file, then rename. Missing or damaged: `Unset`, `Plain`, not kept. It stays at Sign out, with `Presence` reset and keep off. If a new choice cannot be written, it holds for this run and the file is deleted, so that no older choice comes back. For the reset see 7.2: `store_and_use` reads the old session before it writes the new one, and compares the SteamIDs in memory.

### 7.8 Quit, takeover, sign-out
All of them, after the steps of Phase 3, 7.6 and before the log-off: drop and wipe the orders, announce offline as in 7.2, `forget` open requests, `link_close`. A Quit or Sign out waits at most 2 s for an open `Say`, so that the user learns its fate; a takeover does not. None of the limits of Phase 3 grows for a takeover.

## 8. Window (owner 4)

### 8.1 Tabs
**Games**, **Friends**, **Downloads**, **Store**, **Account**, **About**; `Ctrl+1` to `Ctrl+6`. Friends shows the number of unread messages in its label. While nobody is signed in it shows the page of Games.

### 8.2 Friends
- The tab sends `Look(Friends)` when it is shown and again after each new `In`, the chat page `Look(Chat)`, every other page `Look(Nothing)`. At the end of a sign-in the window drops rows, lines, pictures, the text in the field and the search.
- **Top line, always visible:** what fasteam announces.

| `Shown` | Text |
|---|---|
| Nothing, choice `Unset` | "fasteam shows nothing about you. Choose how your friends see you." with **Online**, **Invisible**, **Offline**; no choice is preselected |
| Nothing, choice Offline | "Offline in fasteam. Messages do not arrive here." |
| Nothing, another choice | "Not announced yet." |
| Online / Away / Snooze | "fasteam shows you as online / away / away for a long time." |
| Invisible | "Invisible. fasteam shows you as offline." |
| Any other, without `MAY_ANNOUNCE`, because a call failed (7.1) | The text of that state, and "Friends and chat have stopped. Sign out or quit fasteam to be shown as offline." No choice is offered |
| Nothing, without `MAY_ANNOUNCE` | "fasteam shows nothing about you. Choosing a state is still switched off, or does not work with this Steam version." No choice is offered |

The texts say what fasteam announces, not what others see: that we do not know.

- A ComboBox changes it. Below, once and for good: "fasteam announces this each time it signs in, until you change it. Online turns to away after 5 minutes without keyboard or mouse. A phone or browser that is signed in can show another state."
- **List**, virtualised, rows 48 px: picture 32 x 32, nickname or name, state or "Playing <name>", number of unread messages. Order: received requests, unread, playing, online, away and busy, offline; by name inside. A search field as in Games. A name that is missing is "Unknown". Without rows: "No friends yet."; with the flag 4: "Steam has not loaded your friends list yet."
- **While nothing is announced, or Offline, a friend without a state is "State not known", not "Offline":** in S-1 no friend had another state then.
- Game name: from the window's own library, else `game`, else "Playing a game".
- A received or sent request has one button, **Open in web view** (`Page::Requests`), and the text "Accept or decline it on Steam's page."
- Enter, double-click or **Chat** opens the chat; the menu of a row has **Chat** and **Profile page**. No button for a game, for joining or for inviting.
- **Notices:** ComboBox "Off", "Without a name", "With the name of the friend". For the last one: "Windows may keep the name in its notification list and show it on the lock screen."
- **Group chats and voice:** button **Open Steam's web chat**, with "It is a second chat of its own: you sign in there, messages arrive in both places, and voice ends when that window closes."
- `reach` Read: "Chat is still switched off in fasteam, or does not work with this Steam version. Use Steam's web chat." None: "The friends list cannot be read with this Steam version."

### 8.3 Chat page
Inside Friends. Back and Escape return to the same row. It sends `Look(Chat)`.

- Header: picture, name, state. No promise about who can read the chat: we do not know what Valve keeps.
- Lines grouped by day, time beside each, own ones on the right. Text can be selected and copied. A link is plain text. `Invite`: "Invited you to a game. fasteam cannot start games." At the top **Load earlier messages** if there are any.
- Input: one field, several lines with Shift+Enter, at most 2,000 bytes with a counter from 1,800 on. Longer pasted text is refused as a whole, not cut. **Only Enter or the button Send sends**, once per press; a held key counts once. An Enter that ends a composition of an input method (Japanese, Chinese, Korean) only ends that composition. Pasted text never sends, whatever line ends it has.
- **The line belongs to the friend whose chat stood there when the key was pressed.** The text in the field is dropped when another chat opens. For 500 ms after the page changed, Enter and Send do nothing. *Why:* a private text to the wrong person cannot be taken back.
- A sent text stands in the list as "Sending..." until its `Said`. Then the line of the host replaces it. After a refusal it stays with the reason and the button **Copy**, never **Send again**.
- While one text is open, Send is disabled, the field is not.
- `Seen` is sent only when the chat was opened by the user, or he pressed a key, clicked or scrolled in it, and only if the newest line is visible. A line that arrives while nobody is there stays unread. "Opened" counts once: it ends when the history is complete, when the connection is lost, and 30 s after the click.

| `SayWhy` | Text |
|---|---|
| Off | Sending is still switched off in fasteam, or does not work with this Steam version. |
| SignedOut | Not sent. There is no connection to Steam. |
| NotFriend | Not sent. This person is not on your friends list. |
| TooFast | Not sent. Wait a moment before the next message. |
| Limited | Not sent. Steam is limiting your messages. Wait at least a minute. |
| Unknown | Steam did not answer. The message may have arrived. Check before you send it again. |
| Failed | Not sent. Steam reported an error. (code N) |

Without `MAY_SAY` the field is replaced by the text of `Off`. At choice `Unset` or Offline it is replaced by "Choose Online or Invisible to chat." Whether Invisible is enough is **[O-1]**.

### 8.4 Pictures
The worker of `covers.rs` gets size, limits and address as parameters. Pictures of friends: `https://avatars.steamstatic.com/<40 hex>_medium.jpg`, 64 px [S]. **Memory only**, 4 MiB apart from the covers, at most 64 KiB per file. *Why no disk:* the number names a person (rule 4). Only visible rows ask. No picture, an error or zeros: a tile with the first letter. With `--instance` the network is never used; pictures are made up from the number.

### 8.5 Store tab and other doors
- Buttons **Store**, **Cart**, **Community**, **Market**, **Workshop**, **Support**, **Steam news** (with the dot of `news`). Above them: "These pages open in a window of their own, with the browser part of Windows. You sign in there with your phone."
- A switch below: **Stay signed in on these pages**. Off: "fasteam deletes cookies and files when you close the window, so you sign in each time." On: "Cookies and pages stay on this PC until you switch this off or sign out of fasteam." Switching off says: "This deletes the sign-in for these pages from this PC."
- The game page gains **Store page** and **Workshop**.
- State of the view: "A web window is open." with **Bring to front**. `Payment`: "A payment page is open. Close it before you quit." Failures:

| `WebWhy` | Text |
|---|---|
| NoRuntime | The part "Microsoft Edge WebView2 Runtime" is missing in Windows. Install it from Microsoft, or use your browser. |
| Create, Protocol | The web window could not be opened. |
| Crashed | The web window has stopped. |
| Disk | Files of the last web window could not be deleted. Close other programs, then try again. |

- `Denied(Payment)`, for Quit and Sign out, and after a click on a door while a payment page is open: "A payment page is open. Finish or close it first."

### 8.6 Accessibility
Roles and labels as before. A row is one label: "Name, online, playing X, 2 unread". New lines in an open chat are a polite live message. A change of a friend's state is not.

## 9. `fasteam-web.exe` (owner 1)

### 9.1 Program
- Arguments: `--link [--instance=<name>] [--selftest]`. Without `--link`: exit 2. `--selftest` only together with `--instance`.
- First, before any other thread: crash report flag, and removal of every environment variable that begins with `WEBVIEW2_`, because they can add browser arguments [S].
- One native window, 1100 x 760. A strip of our own on top, outside the page: **Back**, **Reload**, the real host of the page in full, a note line, **Open in browser**. One WebView2 below. The title is "fasteam - Steam pages", never that of the page.
- UI thread and one pipe reader. Closing the window closes the controller, waits up to 2 s for `BrowserProcessExited`, and ends. `Bye` or the end of the pipe does the same.
- User data folder `<data_dir>\web`, **InPrivate**; with `keep` in `Hello` `<data_dir>\web-kept` and a normal profile. The host deletes them (7.5).
- Runtime: Evergreen only, found with `GetAvailableCoreWebView2BrowserVersionString`. Missing: `Failed(NoRuntime)`. fasteam downloads and installs nothing.
- Normal user agent of WebView2. Never pretend to be Steam.
- With `--instance`: the native window opens, but **no WebView2**. It reports `Payment` for the page Cart and `Open` for every other one, so that the host rules can be tested. With `--selftest` too: the real runtime with a page that is built in.

### 9.2 Signing in
The user signs in on Valve's page inside the view, by QR code. fasteam reads nothing from it, injects nothing and knows only "open" or "payment". The session is separate from that of the core [G].

*Why not Valve's own way, a web token from the core:* it is a key to the whole account, it would pass through three processes into pages, and signing out on a page might sign stock Steam out [G], because both come from the same parent token [L]. *The price:* one scan per opening, or one scan once with the switch of 8.5.

### 9.3 Rules for addresses, `rules.rs`
**Our hosts**, exact match, `https` only, default port, no user name in the address: `store.steampowered.com`, `checkout.steampowered.com`, `login.steampowered.com`, `help.steampowered.com`, `steamcommunity.com`. No pattern with a star.

| Navigation of the whole page | Action |
|---|---|
| one of our hosts | allowed |
| another `https` host in payment mode | allowed, with the note "This page belongs to <host>, not to Steam." |
| another `https` host, by a click | not opened. The note names the host and offers **Open in browser** |
| the same without a click, `http`, `file`, `data`, `blob`, `javascript`, anything else | cancelled |

- **Payment mode** begins when a page of `checkout.steampowered.com`, or of `store.steampowered.com` below `/checkout`, is open. It ends when a page of our hosts outside of those is open. *Why:* payment providers are on foreign hosts and must return into the same session. *The risk:* in this mode the page can go anywhere on https, so the host is always shown. If the address of the open page cannot be read, the note says so and warns against typing; the strip is never empty while a page is open.
- **Frames:** `https`, `about:blank` and `about:srcdoc`; everything else is cancelled. The community pages may put `steam:` into frames [M], so this event must be handled too.
- **New windows:** never. One of our hosts opens in the same view, any other follows the table.
- **Open in browser:** only by a click in our strip, only `https`, by `ShellExecuteW` with exactly the address that was checked. Off while a page of `login.steampowered.com` is open: such an address can carry a part of the sign-in [G].
- **This PC is no web host.** Store, community and chat pages may look for a running Steam at `127.0.0.1:27060` and `localhost:27062` [M]. While fasteam is parked, stock Steam can be listening there. So requests to `localhost`, `127.0.0.0/8` and `[::1]`, from pages and frames, are answered with an error (`WebResourceRequested`). WebSockets may pass this filter [G], and the browser can still open a bare connection, without a request, for a navigation that is then stopped [M]; the README says both.

**`steam:` addresses:** every one is cancelled, in `NavigationStarting`, `FrameNavigationStarting` and `LaunchingExternalUriScheme`. *Why:* Windows would start stock Steam, which is a takeover, or a game. After a click on one of our hosts we look at it ourselves. A click in a foreign frame on such a page counts too, because the event of a navigation does not say which frame started it; it can only reach what the table lists, and starts nothing.

| Address | Action |
|---|---|
| `steam://store/<id>` | our page `StoreApp` |
| `steam://openurl/<https address>` | the table above |
| `steam://install/<id>` | `Page(game page)`: our own window with its own question. Nothing is installed by it |
| `steam://friends`, `steam://open/friends` | `Page(friends list)` |
| anything else | the note "This needs Steam. fasteam did not start it." |

Ids are 1 to 10 digits and fit in a u32. All other external schemes are cancelled without a note.

### 9.4 Settings of the view
| Part | Value |
|---|---|
| Web messages, host objects, scripts injected by us | off, none |
| Developer tools, context menus, browser keys, status bar, built-in error page | off |
| Password saving, form filling | off. The second is on by default [S] |
| Reputation check (SmartScreen) | stays on. It can send addresses to Microsoft; the README says so |
| Crash reports of the browser | kept local (`IsCustomCrashReportingEnabled`), so they are deleted with the folder |
| Certificate errors | always cancelled, with our own text. No way around |
| Downloads | cancelled. The note offers **Open in browser** |
| Permissions | denied. Exception: the microphone for `steamcommunity.com`, where the browser's own question appears each time |
| Login prompts of a server, client certificates | cancelled |
| Browser arguments | none |

A setting that cannot be made is `Failed(Create)`: no page is opened without all of them.

### 9.5 Pages, `pages.rs`
| Page | Address |
|---|---|
| Store, StoreApp, Cart | `https://store.steampowered.com/`, `/app/<id>/`, `/cart/` |
| Community, Market | `https://steamcommunity.com/`, `/market/` |
| Workshop | `/workshop/`, or `/app/<id>/workshop/` with an id |
| Profile | `/profiles/<SteamID in decimal>` |
| Chat, Requests, News | `/chat/`, `/my/friends/pending`, `/my/notifications` |
| Support | `https://help.steampowered.com/` |

Subscribing in the Workshop is a matter of the page. Whether our core then loads the item is not promised: Phase 3's brake cuts off what nobody asked for here.

## 10. Logging (all owners)
**Never:** SteamID or account id, name, nickname, number of a picture, text, length of a text, number of friends, requests, messages or unread ones, the chosen or shown state, page or its id, address, host, title, the setting for notices.

Events: `social.reach reach`, `social.list ms`, `social.link ok ms`, `social.gap`, `social.said result ms`, `social.failed op code`, `social.blocked`, `web.started ms`, `web.ended code ms`, `web.failed why`, `web.wiped ok ms`, `web.start_failed code`, `web.create_failed code`, `settings.failed op code` (codes of Windows). `social.said` never says to whom. No event for a push, a notice or an announced state: a log of them would show the user's day.

## 11. Mock (owner 2)
Reach is `Full` although the trust is `Unknown`. Everything is in memory. Friend ids are built from a number at run time.

| Key | Default | Effect |
|---|---|---|
| `social` | `full` | `none`, `read`, `link` (`Full`, but `can` is 0), `full` |
| `web` | `window` | `window`, `selftest`: the host starts the web program with `--selftest`. Mock only |
| `friends` | 0 | 0 to 2,500. Names by formula: every script group of Phase 2, emoji at the cutting point, direction marks, 128 bytes, empty; requests in both directions; a non-Steam game |
| `friend_churn` | 0 | changes of state per second |
| `chat` | `ok` | `ok`, `limited` (84), `not-friend` (15), `fail` (10), `silent` (no answer), `changed` (the server returns another text) |
| `chat_every_ms` | 0 | a new message from friend 1 every so often |
| `offline_msgs` | 0 | unread messages at sign-in |
| `link` | `ok` | `ok`, `fail`, `gap` (every third push is too long) |
| `presence` | `unset` | the stored choice, instead of the file. Mock only |

`hang` accepts `friends`, `link` and `say`. The mock counts every announced state and every sent text; tests read these numbers through the file `sent` in the instance folder, which holds counts only. The friend states appear only while something other than offline is announced, as we expect of the server [G].

## 12. Benchmark, CI and static rules (owner 1)

**Lifetime D**, mock with `signed_in=1,apps=2000,friends=300,friend_churn=5,presence=online`:

| Scenario | Steps | Private | Commit | CPU | Our wakes/s |
|---|---|---|---|---|---|
| `fr-tray` | link ready, no window | as `in-tray` | as `in-tray` | as `in-tray` | as `in-tray` |
| `fr-open` | friends tab open, whole list scrolled once | 24 MB | 32 MB | 0.50% | reported |
| `chat-open` | a chat open, `chat_every_ms=5000` | 24 MB | 32 MB | 0.50% | 5.0 |
| `web-after` | open and close the web window 10 times, then settle | as `in-tray` | as `in-tray` | as `in-tray` | as `in-tray` |
| `web-open` | mock key `web=selftest`, so the real runtime | reported | reported | reported | reported |

- The limits of `fr-open` and `chat-open` are assumptions. If the first honest measurement misses one, change it once, with the numbers in the report. Idle limits do not change.
- **A web view has no limit.** Expect about 240 MB private and 390 MB committed for a store page [M]; more when signed in. It is reported, and the window of fasteam does not hide it. The tray budget holds whenever no web view is open.
- An idle run ends with exit 2 if bit 1, 2 or 4 of `QUERY_SOCIAL` is set. `fr-tray`, and a signed-in run with the real core once `PROVEN_LINK` is open, also end so if bit 3 is **not** set: otherwise a budget would be kept by a link that never opened. The bench posts `Look` and `Say` through the window's own keys, never by a side door.
- Must-fail: `spin_pct=1` with friends breaks the CPU limit. `friend_churn=2000`, the first choice, no longer does on every PC, because the host hands on changes at most once per 2 s.
- `web-after` once more with `web=selftest`, 10 times: after each close no process is left in the job after 5 s, and the folder is gone. If the machine of GitHub has no WebView2 runtime, the step says "not measured" in the summary, and the lead runs it on the owner's PC. It never passes in silence.
- **Real core:** the bench starts the host with `--no-announce` (5.2) and ends with exit 2 if bit 5 is set. With `--announced` (O-5) it leaves the argument out and ends with exit 2 if bit 5 is not set within 60 s of `In`; it never makes a choice.
- **CI:** the job `attended` builds only the window program beside the host today. Both it and `release` have to build `fasteam-web` as well, and `sign.ps1`, `pe` and the signing rehearsal get three files.
- **`pe`:** a third program. The host may hold the names of 5.1, window and web program none of them, with one exception: `SendMessage` is also the start of a function name of Windows and is in both programs today, so it is not searched. `AllocateSharedConnection`, `BPopReceivedMessage` and `FriendMessages.` are searched in its place. None may hold a name of the never-resolved list, or `RequestWebAuthToken`. `LaunchApp` stays forbidden in all three. The web program must import `ole32` and friends only from System32, and must not import `WebView2Loader.dll`.
- **`check-repo.ps1`:** the borders of section 3; `settings.bin` and any path with `EBWebView` are private names; a Steam host name in a `.rs` file is allowed only in `crates/net/src` and `crates/web/src`; the label list gains "Join game" and "Invite".
- **`package.ps1`:** five files with `fasteam-web.exe`; the licence text of the loader; the sentence that nothing is sent to anybody else is no longer true and is rewritten. At most 25 MB; expected growth about 1 MB [G].
- **README:** what is announced and when; that chat runs through Valve's core and is not kept by us; the address of the pictures; the web window, its sign-in, its hosts, payment providers, Microsoft's SmartScreen, and that a closed web window does not end the session at Valve before it expires; `settings.bin`; the first sentence, which says "without an embedded browser"; the new mock keys.

## 13. Tests and order of work

No test may contact a Steam host, open the real core, read a `Software\Valve` key or touch a real Steam folder. `--selftest` loads only its own page; what Microsoft's runtime does by itself is outside our control.

- **ipc:** round trip, golden vectors, every limit, 100,000 random buffers, no private text in `Debug`; a host message for the window is refused by the web program and the other way round. `pb`: the tests of `auth` still pass after the move.
- **core, wire:** golden messages and frames; every message read back; 100,000 random answers and pushes; cut at each byte; a frame never has field 2; names and numbers equal the table of 5.4.
- **core, calls against `FakeImage`:** one mark wrong, one method missing, each `Trust`: right reach, no call. `GetFriendArray` with -1, above `max`, other account types. Null texts. A buffer that the fake fills completely, by one byte too much, with a changed handler, with a changed pattern. 65 waiting messages. The first message is 5501. An answer that never comes is released. Gates shut: no announce, no send, no mark as read.
- **host rules (pure):** own state (every row of 7.2, limits, idle), counts, order and duplicates, notices, limits for `Say`, the target of a click.
- **host (mock):**
  - at `Unset`, a full session with friends, chat opened, Quit and takeover announces **nothing** and sends **nothing**
  - each `chat` value gives its `SayWhy`; the mock counts exactly one sent text in each case, also for `silent`, for a lost connection and for a killed window
  - Quit, takeover, sign-out, end of session and loss of the window, each with an open `Say`, an open history, an open web view; a takeover keeps the limits of Phase 3
  - a `Say` in the same tick as each of them is dropped, or sent once, never twice
  - killed inside each group of calls: the next start has reach `None` and is signed in; `SignOut` is never overwritten
  - 2,500 friends reach a slow window; 2,000 changes per second do not fill the queue; 50 windows leave handles unchanged
  - Sign out resets the choice; another account gets `Unset`, also after an expired, a damaged and a refused saved sign-in, and with a `settings.bin` that cannot be written
  - Online, then Invisible within the same second: the second one is sent at once; with 10 messages used up as well
  - `--no-announce` with a stored Online announces nothing, also in the successor
  - `Held` and a lost connection leave a payment page open; Sign out and Quit are denied then, Quit also while parked, and a takeover afterwards still parks
  - web program (native window): ends with Sign out, Quit, takeover, watchdog, kill of the host and kill of itself, each time with an empty job and no folder; Quit in payment mode is denied; a folder that cannot be deleted blocks the next view; a kept folder stays after a view and goes at Sign out, at switching off and for another account
- **window (headless):** both pages at both sizes and themes; no choice is preselected; Enter in the first 500 ms sends nothing; a held Enter sends once; Enter during a composition and a pasted line end send nothing; with `can` 0 there is neither a choice nor a field; text is dropped when the chat changes; no `Seen` without an input; each `SayWhy`, `Shown` and `WebWhy` has a text; hostile names do not change the layout or the direction of our own text.
- **web, `rules.rs`:** about 80 addresses: capitals, a dot at the end, user name in front, another port, Unicode and `xn--` look-alikes, `steampowered.com.example`, `steam:` in each form, `openurl` inside `openurl`, 3,000-byte addresses, payment mode in and out. `pages.rs`: every page is allowed by `rules.rs`.
- **Privacy:** the Phase 2 test plus a marker friend name, a marker nickname, a marker message in both directions, a marker picture number and a marker account id. None in any log, file, command line or environment of the three programs. The token is not in the memory of window or web program.

**Order**
1. Owner 1 lands sections 4 and `Risk::Social`, and the manifest of `crates/web` with an empty program. Owner 2 lands the trait, the events and a mock that compiles.
2. In parallel against the mock: owner 1 web program, then bench and rules; owner 2 the real calls; owner 3; owner 4. Owner 3 uses the native window of `--instance` as soon as it exists, before that an empty program.
3. Integration, CI green.
4. Review: one reviewer for everything that can send (5.4, 5.5, 7.2, 7.4), one for the web program and its end, one for privacy, one for this spec against the code.
5. Live tests S-1 to S-5, then O-1 to O-5. 6. Gates, report.

Phase 4 starts on top of a finished Phase 3. If the live tests of Phase 3 are still open, steps 1 to 4 may go on, step 5 may not.

## 14. Live tests

**Harness.** `attended` build, host argument `--social-test=<name>` with `friends`, `link`, `web`, `handover`, `state` or `chat`. The first four are fixed scripts without a window of fasteam. `state` and `chat` have no script: they open the gates of 5.2 for this run, and the owner uses the normal window. As in Phase 3: saved sign-in only, never a new sign-in; a successor never gets the argument; if another fasteam runs, it ends with exit code 4; stock Steam is closed in the normal way only if no game runs, nothing downloads and nobody used keyboard or mouse for 10 minutes, and is opened again afterwards. Output `probe.social.*`: yes/no, ms, Valve's result codes, callback ids with lengths, whole percentages above 5 entries, memory. No counts of friends or messages, no lengths of messages. A stop condition ends the series until it is understood.

### 14.1 Without any step by the owner. They send nothing to anybody
One thing can be seen by others, as in every live test so far: while stock Steam is closed, his friends probably see him offline, and online again afterwards.

Nothing here announces a state, sends a text, marks anything as read or loads a history. The tests may read the friends list and the unread counts of the account into memory. The owner left tests without his help to us on 2026-12-30, so they need no further question. The report tells him what was read.

| # | Test | Record | Stop if |
|---|---|---|---|
| **S-1** | `friends`: signed in, reads the list and all rows, waits 5 min, reads again | reach; list there after ms; share of rows with a name, a state other than offline, a picture; a relationship outside the known numbers yes/no; ms for a full read; states change without a state of ours yes/no; callback ids | crash, `overrun`, implausible values |
| **S-2** | `link`: allocate, pop until 0, register, one `Sessions` request, pop, 10 min in the tray, release, Quit. Of a pushed message only the header is read, and the body is wiped unread: it could be a private text. Remembers the state of the own account in the friends data before and after | allocated yes/no; first message was 5501 yes/no; buffer intact yes/no; result code of `Sessions`; answer read completely yes/no; a push arrived yes/no and its EMsg; own state unchanged yes/no; our process listens on port 27060 or 27062 yes/no; ms of the Quit; then stock Steam signs in by itself yes/no | crash, `overrun`, the own state changed, a result other than 1, stock Steam is signed out |
| **S-3** | `web`: the real web program signed out, driven by `Open`: Store, one public store page, Community, Market, Chat, Support, 30 s each; close. Three rounds; in the third the host is killed instead | host and state after each page, only as "expected yes/no"; memory; ms until all processes are gone; folder gone yes/no; all browser processes in the job yes/no; a request to this PC was stopped yes/no; anything tried to start Steam yes/no | a process is left after 5 s, stock Steam starts, a page leaves our hosts, anything is typed, clicked or bought |
| **S-4** | `bench run --core real --signed-in`, nothing announced, link ready | bench JSON | a budget of the tray is missed: report it, do not raise it |
| **S-5** | `handover`: link ready and a web view open, then stock Steam is started | detection, log-off, overlap in ms; web processes gone; folder gone after the successor's start; `ActiveUser` kept; stock Steam signed in yes/no | overlap over 5 s, watchdog used, stock Steam signed out |

Order: S-3, S-1, S-2, S-4, S-5. S-3 needs no core and stays parked, but stock Steam is closed for it as well: a page or a `steam:` address that gets through would otherwise reach the running Steam, and nobody would see it start.

The normal build has a shut gate, so S-4 would measure a core without a link. **After S-2 has passed, the lead opens `PROVEN_LINK` in a commit of its own, and S-4 runs with that build.** In the same way O-5 needs a build with `PROVEN_STATE`, after O-1.

### 14.2 With the owner
Decision of the lead: everything is built, and the gates `PROVEN_STATE` and `PROVEN_CHAT` stay shut until he has done O-1 and O-2. They are offered to him together, once, when the rest is finished. Each one only when he says so at that moment. They change what others see, or need his phone or his eyes.

| # | Test | Record | Stop if |
|---|---|---|---|
| **O-1** | `state`. **His friends can see the step Online, and Steam may tell them that he came online. The lead says so when asking.** He looks at his own profile in a private browser window, or from a second account: before a choice, then Invisible, Online, Offline, one minute each; Online once more, then Quit; then stock Steam starts | seen as offline / online at each step; friend states arrive with Invisible yes/no; the phone app keeps its state yes/no; stock Steam's own state is as before yes/no; the public name is unchanged | the name changes, the phone or stock Steam takes over the state of fasteam |
| **O-2** | `chat`. Chat with a **second account of his own**, which has to be on his friends list already: one text each way, in Online and in Invisible; one text from his phone; read on the phone; history; pull the network plug right after one Send | result codes; arrived once yes/no; ms from sending to the balloon; count cleared on both sides yes/no; `Unknown` shown and nothing sent twice yes/no | a text arrives twice, or anywhere else |
| **O-3** | He signs in to the web view by QR, looks at his account page, the web chat, and the first payment page **without buying**; closes. Then stock Steam starts | works yes/no; hosts of the payment pages (host names only, if they are no secret of his bank); microphone question appears yes/no; memory; all processes gone; stock Steam still signed in yes/no; the web chat changes his visible state yes/no | stock Steam is signed out, a process stays |
| **O-4** | He looks at the balloons: normal, do not disturb, full-screen program, lock screen | shown yes/no; name or text visible where it should not be yes/no | a message text is visible |
| **O-5** | `bench run --core real --signed-in --announced` with Online, then 2 hours in the tray. His friends see him online all that time | bench JSON; away and snooze as described | a budget is missed: report it |

**Never tested on his account:** signing out on a website, "sign out everywhere", accepting or removing a friend, a purchase.

### 14.3 What depends on them

| Unverified | Until proven | If it fails |
|---|---|---|
| Buffer and link (S-2) | `PROVEN_LINK = false`: list only, chat by web view | the same for good. No second way of receiving is built |
| Requests through `IClientUnifiedMessages` (S-2) | the same | the await form of the shared connection, after a new review of the frames |
| EMsg of a push (S-2, O-2) | both numbers | correct the list |
| Announcing, and the frame for it (O-1) | `PROVEN_STATE = false`: no choice is offered, the top line says why. Without a state there is no sending either, whatever `PROVEN_CHAT` says | leave the state to the web chat |
| Invisible receives chat and states (O-1) | offered | the text says what is missing |
| Sending, counts, marking as read (O-2) | `PROVEN_CHAT = false`: chat can be read, not written | reading only |
| Friend states without a state of ours (S-1) | the list shows what the core says | text: "Choose Online or Invisible to see your friends' state." |
| Payment hosts (O-3) | payment mode as in 9.3 | "Open in browser" for the payment |
| Name in a balloon (O-4) | default without a name | remove `Name` |
| Five hosts are enough (S-3, O-3) | the note offers the browser | add a host only by review |
| Requests to this PC are stopped (S-3) | the filter of 9.3 | the README says that pages can find a running Steam |

If the owner does not want O-1 or O-2, the phase ends with friends list and web views, and the report says so.

## 15. Known risks that stay
- **Raw messages in the user's name.** A mistake in 5.4 or 5.5 goes to Valve under his account. The closed list, golden bytes and the gates are the protection, not a promise.
- **"Friends stay live" can stay unproven.** Without O-1 nothing is announced, and S-1 decides whether friends show any state at all.
- **Terms of Steam.** Valve can restrict accounts for unauthorised clients. Chat and an announced state make fasteam more visible than reading did.
- **Limits against spam are unknown.** Ours are a guess below what a person types.
- **An unanswered text** can have arrived. We say it and cannot find out by ourselves.
- **Several devices.** How the server mixes the states of phone, web chat and fasteam is not known.
- **Takeover during a payment** closes the web window. Whether the purchase went through is then only visible in the account. The README says it.
- **The browser part belongs to Microsoft.** It updates itself, reports to Microsoft as Windows is set up, and can break the view.
- **Payment mode** allows any https host. The user has to read the host in our strip.
- **Memory of the window.** Copies of chat texts inside Slint cannot be wiped. They end with the window.
- **Files of the core.** Valve's core can write names and states into the Steam folder, as with stock Steam [B]. We neither read nor clean them.
- **A kept web sign-in is as safe as in a browser.** Malware that runs as the user can take it. The README says it.
- **A deleted folder is not wiped.** Traces of a web view can be recovered from the disk with special tools.
- **A new Steam version** turns chat off until somebody lists the build. The list stays, if its marks are still there.

## 16. Done means
- CI is green on a clean clone, including the must-fail run. The zip passes `pe` with three programs and is at most 25 MB.
- The tests prove that at `Unset` nothing is announced, and that no path sends a text twice.
- S-1 to S-5 are recorded. O-1 to O-5 are recorded or declined by the owner, with the gate shut that belongs to them.
- After every web view, in every test, no process is left, and no folder without the switch for it.
- The signed-in tray is inside 100 MB, 150 MB, 0.5% CPU and 1 own wakeup per second, with the link ready, and again after a web view. With Online too, or the miss is reported. If O-5 was declined, the report says that the budget with Online is unproven.
- No friend of the owner received a message or a request in any test.
- `docs/phase4/REPORT.md` says which gates are open and why, and lists what is left for the parity phase and what stays with Valve's web chat.

## 17. Public sources
- Messages: https://github.com/SteamDatabase/Protobufs and https://github.com/SteamRE/SteamKit
- Interfaces and numbers: https://github.com/OpenSteamClient/OpenSteamworks
- State and offline behaviour: https://github.com/DoctorMcKay/node-steam-user
- Exchange of a token: https://github.com/DoctorMcKay/node-steam-session
- Web chat and voice: https://steamcommunity.com/updates/chatupdate
- Sizes of avatars: https://partner.steamgames.com/doc/api/ISteamFriends; form of the address: https://neroblackstone.github.io/SteamWebAPIs.jl/dev/ISteamUser
- WebView2: https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/security, `.../concepts/process-model`, `.../concepts/distribution`, `.../concepts/user-data-folder`
- Loader and its licence: https://github.com/wravery/webview2-rs, https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.4402.50/License
- Balloons: https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shqueryusernotificationstate
