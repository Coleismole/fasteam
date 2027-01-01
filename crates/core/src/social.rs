//! Friends and chat: what the core offers for them and what this build of ours may do with it.
//!
//! The shared connection has no list of allowed messages: whoever can send freely on it can trade,
//! buy and rename in the user's name. So nothing here takes bytes or the name of a method.

use crate::content::{of, Method};
use crate::library::Library;
use crate::pe::Image;
use crate::real::{function, Obj};
use crate::social_wire::{self, person, steam_id};
use crate::CoreError;
use hushwisp_ipc::{
    FriendRow, Line, Mood, Relation, Secret, Shown, SocialReach, Trust, MAY_ANNOUNCE, MAY_SAY,
};
use std::ffi::c_char;
use std::hint::black_box;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NOT_SUPPORTED};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};

// What a live test has shown to work. While one of these is false, the real core refuses what
// needs it. The mock does not care.
/// The connection on which messages arrive. Live test S-2, 2026-12-31.
const PROVEN_LINK: bool = true;
/// Announcing a state of the user.
const PROVEN_STATE: bool = false;
/// Sending a text, and marking texts as read.
const PROVEN_CHAT: bool = false;

/// The three above.
#[derive(Clone, Copy)]
struct Gates {
    link: bool,
    state: bool,
    chat: bool,
}

/// What a live test opens for its run.
#[cfg(feature = "attended")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SocialTest {
    Link,
    /// The link too.
    State,
    /// Everything.
    Chat,
}

/// A request to Valve. No `Debug`, like everything here.
pub enum Ask {
    /// The chats with unread messages.
    Sessions,
    /// Up to 50 lines before the given time and ordinal, or the newest ones.
    History {
        friend: u32,
        before: Option<(u32, u32)>,
    },
    Say {
        friend: u32,
        text: Secret,
    },
}

pub enum Reply {
    Sessions(Vec<Session>),
    History {
        /// The oldest one first.
        lines: Vec<Line>,
        /// Older ones exist.
        more: bool,
    },
    Said {
        time: u32,
        ordinal: u32,
        /// What the friend got, if the server says so.
        text: Option<Secret>,
    },
    /// Number of Valve's result list.
    Failed {
        code: i32,
    },
    /// No answer. A text may have arrived.
    Lost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub friend: u32,
    pub unread: u16,
}

/// Something that the server sent by itself.
pub enum Push {
    Message {
        friend: u32,
        line: Line,
        /// Of low priority.
        quiet: bool,
    },
    /// The user has read this chat on another device, up to this time.
    Read {
        friend: u32,
        time: u32,
    },
    News,
    /// At least one message was lost.
    Gap,
}

/// One open request. Give it back with `Core::answer` or `Core::forget`.
///
/// The number is of use only for tests with a core of their own.
pub struct Ticket(pub u64);

// Slots of the engine, in the form of the three getters in real.rs.
pub(crate) const GET_FRIENDS_IFACE: usize = 13;
pub(crate) const GET_REQUESTS_IFACE: usize = 52;
pub(crate) const GET_LINK_IFACE: usize = 69;
pub(crate) const FRIENDS_CLASS: &str = "IClientFriendsMap";
pub(crate) const LINK_CLASS: &str = "IClientSharedConnectionMap";
pub(crate) const REQUESTS_CLASS: &str = "IClientUnifiedMessagesMap";

/// `SocialReach::Read` needs these.
pub(crate) const FRIENDS: [Method; 8] = [
    of("GetFriendArray", 0x80FD_04D8, 0x8223_2000),
    of("GetFriendRelationship", 0xC750_9DDB, 0xC867_F4C7),
    of("GetFriendPersonaState", 0xBB9A_6E86, 0xBCB2_0473),
    of("GetFriendPersonaName", 0x3063_E884, 0x317B_BD72),
    of("GetPlayerNickname", 0xE169_AE35, 0xE28C_184E),
    of("GetFriendGamePlayed", 0xE0CE_1828, 0xE1FF_467D),
    of("GetFriendGamePlayedExtraInfo", 0xA612_7B95, 0xA77F_38DC),
    of("GetFriendAvatarHash", 0x857C_D7BA, 0x8699_59BB),
];

/// `SocialReach::Full` needs these and `REQUESTS` as well.
pub(crate) const LINK: [Method; 5] = [
    of("AllocateSharedConnection", 0x309E_423E, 0x3571_51AC),
    of("ReleaseSharedConnection", 0x6BCD_C51D, 0x70A1_138C),
    of("RegisterServiceMethodHandler", 0xCD56_3E36, 0xD22E_39B8),
    of("SendMessage", 0x8AD7_0A51, 0x8FAC_11C7),
    of("BPopReceivedMessage", 0xC37B_2BD8, 0xC854_A160),
];

pub(crate) const REQUESTS: [Method; 5] = [
    of("SendMethod", 0x3A82_7C55, 0x3E68_FF95),
    of("GetMethodResponseInfo", 0x2E0D_5B7E, 0x31F5_97C5),
    of("GetMethodResponseData", 0x10A0_688D, 0x148B_1ADE),
    of("ReleaseMethod", 0xA62F_2683, 0xAA1A_D4D8),
    of("SendNotification", 0x044E_3DA5, 0x083B_6600),
];

type GetFriendArray = unsafe extern "system" fn(Obj, *mut u64, *mut i8, i32, i32) -> i32;
type GetNumber = unsafe extern "system" fn(Obj, u64) -> i32;
type GetText = unsafe extern "system" fn(Obj, u64) -> *const c_char;
type GetGamePlayed = unsafe extern "system" fn(Obj, u64, *mut [u8; GAME_SIZE]) -> u8;
type GetAvatarHash = unsafe extern "system" fn(Obj, *mut u8, u32, u64) -> u8;

/// The object, then the methods of `FRIENDS` in that order.
struct FriendCalls {
    this: Obj,
    array: GetFriendArray,
    relationship: GetNumber,
    state: GetNumber,
    name: GetText,
    nick: GetText,
    game: GetGamePlayed,
    game_text: GetText,
    avatar: GetAvatarHash,
}

type Allocate = unsafe extern "system" fn(Obj) -> u32;
type Release = unsafe extern "system" fn(Obj, u32);
type Register = unsafe extern "system" fn(Obj, u32, *const c_char);
type SendFrame = unsafe extern "system" fn(Obj, u32, *const u8, u32) -> u8;
type Pop = unsafe extern "system" fn(Obj, u32, *mut CoreBuffer, *mut u32) -> u8;

/// The same for `LINK`.
struct LinkCalls {
    this: Obj,
    allocate: Allocate,
    release: Release,
    register: Register,
    send: SendFrame,
    pop: Pop,
}

type SendMethod = unsafe extern "system" fn(Obj, *const c_char, *const u8, u32, u64) -> u64;
type GetInfo = unsafe extern "system" fn(Obj, u64, *mut u32, *mut i32) -> u8;
type GetData = unsafe extern "system" fn(Obj, u64, *mut u8, u32, u8) -> u8;
type ReleaseMethod = unsafe extern "system" fn(Obj, u64) -> u8;
type SendNotification = unsafe extern "system" fn(Obj, *const c_char, *const u8, u32) -> u8;

/// The same for `REQUESTS`.
struct RequestCalls {
    this: Obj,
    send: SendMethod,
    info: GetInfo,
    data: GetData,
    release: ReleaseMethod,
    notify: SendNotification,
}

const MAX_FRIENDS: usize = 2_500;
/// Friends and both kinds of open requests.
const FRIENDS_AND_REQUESTS: i32 = 0x86;
/// Numbers for a relationship.
const INCOMING: i32 = 2;
const FRIEND: i32 = 3;
const OUTGOING: i32 = 4;
/// A game that a friend plays. Behind the first number are the address and the lobby of the
/// friend, which are not our business.
const GAME_SIZE: usize = 24;
/// 40 hex digits and a zero.
const AVATAR_SIZE: usize = 41;
/// A text of the core from here on is nonsense.
const MAX_TEXT: usize = 1024;

const MAX_OPEN: usize = 4;
const MAX_ANSWER: usize = 1024 * 1024;
const GIVE_UP: Duration = Duration::from_secs(30);
/// Valve's results for "worked" and "failed".
const WORKED: i32 = 1;
const FAILED: i32 = 2;

/// Size that we tell the core for a pushed message.
const FRAME_SIZE: usize = 65_536;
const POPS_PER_STEP: u32 = 64;

/// Memory for the core to write to, like `library::Buffer`: larger than we say, with a pattern in
/// the extra part. What it holds is private, so it is overwritten at the end.
struct Room {
    bytes: Vec<u8>,
    size: usize,
}

const SPARE: usize = 256;
const PATTERN: u8 = 0xA5;

impl Room {
    fn new(size: usize) -> Self {
        let mut bytes = Vec::with_capacity(size + SPARE);
        bytes.resize(size, 0);
        bytes.resize(size + SPARE, PATTERN);
        Self { bytes, size }
    }

    fn ptr(&mut self) -> *mut u8 {
        self.bytes.as_mut_ptr()
    }

    fn filled(&self) -> Result<&[u8], CoreError> {
        let (filled, spare) = self.bytes.split_at(self.size);
        match spare.iter().all(|&b| b == PATTERN) {
            true => Ok(filled),
            false => Err(overrun()),
        }
    }

    /// For a room of four bytes.
    fn number(&self) -> Result<u32, CoreError> {
        let first = self.filled()?.first_chunk();
        Ok(u32::from_le_bytes(first.copied().unwrap_or_default()))
    }

    fn wipe(&mut self) {
        self.bytes[..self.size].fill(0);
        // Keeps the compiler from dropping writes that nobody reads.
        black_box(self.bytes.as_mut_slice());
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.wipe();
    }
}

fn overrun() -> CoreError {
    CoreError::Os {
        op: "overrun",
        code: ERROR_BUFFER_OVERFLOW,
    }
}

/// The buffer class of the core, set up so that it uses our memory and never gets any of its own.
#[repr(C)]
#[derive(Clone, Copy)]
struct CoreBuffer {
    memory: *mut u8,
    size: i32,
    /// -1: the memory is not its own, and must not grow.
    grow: i32,
    get: i32,
    put: i32,
    max_put: i32,
    tab: u16,
    error: u8,
    flags: u8,
    /// Functions, called when there is no room. As numbers, because the core could change them.
    on_get: usize,
    on_put: usize,
}

/// The core writes only to the first part.
#[repr(C)]
struct GuardedBuffer {
    buffer: CoreBuffer,
    spare: [u8; 64],
}

/// "There will be no more room."
extern "system" fn no_room(_: *mut CoreBuffer, _: i32) -> u8 {
    0
}

/// An open shared connection.
struct Link {
    number: u32,
    room: Room,
    /// Read, but not handed over yet.
    waiting: Vec<Push>,
    /// The last look ended before the core had nothing left.
    more: bool,
    /// Opened completely.
    registered: bool,
}

/// What was asked, as far as the answer needs it.
#[derive(Clone, Copy)]
enum Asked {
    Sessions,
    History(u32),
    Say,
}

struct Open {
    /// The number that the core gave it.
    call: u64,
    asked: Asked,
    since: Instant,
}

/// The part of the real core that belongs to friends and chat.
pub(crate) struct Social {
    friends: Option<FriendCalls>,
    /// Only on a build that we have run ourselves.
    chat: Option<(LinkCalls, RequestCalls)>,
    gates: Gates,
    /// Account id of the user. 0 before the first sign-in.
    own: u32,
    /// The core had a friends list since the last sign-in.
    has_list: bool,
    link: Option<Link>,
    open: Vec<Open>,
    #[cfg(feature = "attended")]
    probe: SocialProbe,
    /// Of a pushed message only the header is read.
    #[cfg(feature = "attended")]
    headers_only: bool,
}

/// What the live tests want to know. No `Debug`: it says something about the user.
#[cfg(feature = "attended")]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SocialProbe {
    /// The friends list held a relationship other than friend and open request.
    pub other_relation: bool,
    /// Whether the core gave us a connection. `None` before the first try.
    pub allocated: Option<bool>,
    /// The number of every kind of message on the connection, in the order of their first
    /// appearance, without those that the server pushes to us.
    pub others: Vec<u32>,
    /// Whether the very first message was a 5501. `None` before it.
    pub first_was_5501: Option<bool>,
    /// The numbers under which the messages came that we have asked for.
    pub pushed: Vec<u32>,
    /// Our buffer was as it has to be after every call. `None` before the first call.
    pub buffer_intact: Option<bool>,
    /// Valve's result for the last request for the chats with unread messages.
    pub sessions_result: Option<i32>,
    /// Whether its answer could be read.
    pub sessions_read: Option<bool>,
    /// Number of the state in the friends data of the core for the user himself. Only to compare
    /// it, never to write it down.
    pub own_state: Option<i32>,
}

/// The reach of a build with these methods.
fn reach_of(friends: bool, chat: bool, gates: Gates) -> SocialReach {
    match friends {
        true if chat && gates.link => SocialReach::Full,
        true => SocialReach::Read,
        false => SocialReach::None,
    }
}

fn can_of(reach: SocialReach, gates: Gates) -> u8 {
    if reach != SocialReach::Full {
        return 0;
    }
    let bit = |open: bool, bit: u8| if open { bit } else { 0 };
    bit(gates.state, MAY_ANNOUNCE) | bit(gates.chat, MAY_SAY)
}

// Every `unsafe fn` below has to run on the thread that owns the core, while its user exists.
// `signed_in` is what the core says at this moment.
impl Social {
    /// `interface` returns the object at a slot of the engine, and is only asked for what this
    /// build may use.
    ///
    /// # Safety
    /// As for `Library::new`, for the objects that `interface` returns.
    pub unsafe fn new(image: &Image, trust: Trust, interface: &dyn Fn(usize) -> Obj) -> Self {
        let friends = find(image, interface(GET_FRIENDS_IFACE), FRIENDS_CLASS, &FRIENDS);
        let friends = friends.map(|(this, found)| {
            let [array, relationship, state, name, nick, game, game_text, avatar] = found;
            FriendCalls {
                this,
                array: function(array),
                relationship: function(relationship),
                state: function(state),
                name: function(name),
                nick: function(nick),
                game: function(game),
                game_text: function(game_text),
                avatar: function(avatar),
            }
        });
        let chat = if friends.is_some() && trust == Trust::Tested {
            let link = find(image, interface(GET_LINK_IFACE), LINK_CLASS, &LINK);
            let requests = match link {
                Some(_) => find(
                    image,
                    interface(GET_REQUESTS_IFACE),
                    REQUESTS_CLASS,
                    &REQUESTS,
                ),
                None => None,
            };
            link.zip(requests)
        } else {
            None
        };
        let chat = chat.map(|((link, found), (requests, others))| {
            let [allocate, release, register, send, pop] = found;
            let link = LinkCalls {
                this: link,
                allocate: function(allocate),
                release: function(release),
                register: function(register),
                send: function(send),
                pop: function(pop),
            };
            let [send, info, data, release, notify] = others;
            let requests = RequestCalls {
                this: requests,
                send: function(send),
                info: function(info),
                data: function(data),
                release: function(release),
                notify: function(notify),
            };
            (link, requests)
        });
        Self {
            friends,
            chat,
            gates: Gates {
                link: PROVEN_LINK,
                state: PROVEN_STATE,
                chat: PROVEN_CHAT,
            },
            own: 0,
            has_list: false,
            link: None,
            open: Vec::new(),
            #[cfg(feature = "attended")]
            probe: SocialProbe::default(),
            #[cfg(feature = "attended")]
            headers_only: false,
        }
    }

    pub fn reach(&self) -> SocialReach {
        reach_of(self.friends.is_some(), self.chat.is_some(), self.gates)
    }

    /// `MAY_ANNOUNCE` and `MAY_SAY`.
    pub fn can(&self) -> u8 {
        can_of(self.reach(), self.gates)
    }

    #[cfg(test)]
    pub fn open_gates(&mut self, link: bool, state: bool, chat: bool) {
        self.gates = Gates { link, state, chat };
    }

    /// Makes every open request older.
    #[cfg(test)]
    pub fn age(&mut self, by: Duration) {
        for open in &mut self.open {
            open.since -= by;
        }
    }

    #[cfg(feature = "attended")]
    pub fn open_for_test(&mut self, test: SocialTest) {
        self.gates = Gates {
            link: true,
            state: test != SocialTest::Link,
            chat: test == SocialTest::Chat,
        };
        // It could be a private text, and this test has no need for it.
        self.headers_only = test == SocialTest::Link;
    }

    /// # Safety
    /// See above.
    #[cfg(feature = "attended")]
    pub unsafe fn probe(&self) -> SocialProbe {
        let own_state = self
            .friends
            .as_ref()
            .filter(|_| self.own != 0)
            .map(|calls| (calls.state)(calls.this, steam_id(self.own)));
        SocialProbe {
            own_state,
            ..self.probe.clone()
        }
    }

    /// The methods for the connection and for requests, if this run may use them.
    fn chat(&self) -> Result<&(LinkCalls, RequestCalls), CoreError> {
        match self.reach() {
            SocialReach::Full => self.chat.as_ref().ok_or(unsupported()),
            _ => Err(unsupported()),
        }
    }

    /// A sign-in begins.
    ///
    /// # Safety
    /// See above.
    pub unsafe fn sign_in(&mut self, steam_id: u64) {
        self.sign_out();
        self.own = person(steam_id).unwrap_or(0);
    }

    /// Everything that ends with a sign-in. Can be called at any time, also twice.
    ///
    /// # Safety
    /// See above.
    pub unsafe fn sign_out(&mut self) {
        self.link_close();
        self.has_list = false;
        if let Some((_, calls)) = &self.chat {
            for open in self.open.drain(..) {
                (calls.release)(calls.this, open.call);
            }
        }
    }

    // ---- friends ----

    /// # Safety
    /// See above.
    pub unsafe fn friends(
        &mut self,
        signed_in: bool,
        out: &mut Vec<u32>,
    ) -> Result<Option<()>, CoreError> {
        out.clear();
        let calls = self.friends.as_ref().ok_or(unsupported())?;
        if !signed_in {
            return Ok(None);
        }
        let Some(ids) = calls.list(MAX_FRIENDS)? else {
            return Ok(None);
        };
        self.has_list = true;
        for id in ids {
            let relation = (calls.relationship)(calls.this, id);
            #[cfg(feature = "attended")]
            {
                self.probe.other_relation |= relation_of(relation) == Relation::None;
            }
            if relation_of(relation) != Relation::None {
                out.extend(person(id));
            }
        }
        Ok(Some(()))
    }

    /// # Safety
    /// See above.
    pub unsafe fn friend(
        &self,
        id: u32,
        library: &Library,
        with: &mut dyn FnMut(&FriendRow),
    ) -> Result<(), CoreError> {
        let calls = self.friends.as_ref().ok_or(unsupported())?;
        let relation = calls.relation(id);
        let mut row = FriendRow {
            id,
            relation,
            mood: Mood::Offline,
            app: 0,
            avatar: [0; 20],
            name: "",
            nick: "",
            game: "",
        };
        if relation == Relation::None {
            with(&row);
            return Ok(());
        }
        let steam_id = steam_id(id);
        let text = |get: GetText| {
            // SAFETY: a method of this object, and its text stays until the next call.
            unsafe { copy_text((get)(calls.this, steam_id)) }
        };
        let name = text(calls.name);
        let nick = text(calls.nick);
        row.mood = match (calls.state)(calls.this, steam_id) {
            1 | 5 | 6 => Mood::Online,
            2 => Mood::Busy,
            3 => Mood::Away,
            4 => Mood::Snooze,
            _ => Mood::Offline,
        };
        row.avatar = calls.avatar(steam_id)?;
        let game = match calls.game(steam_id)? {
            None => Secret::with_capacity(0),
            Some(0) => text(calls.game_text),
            Some(app) => {
                row.app = app;
                clean(library.name(app)?.as_bytes(), false)
            }
        };
        with(&FriendRow {
            name: plain(&name),
            nick: plain(&nick),
            game: plain(&game),
            ..row
        });
        Ok(())
    }

    /// Whether the core can tell friends from strangers yet.
    unsafe fn knows_friends(&mut self) -> Result<bool, CoreError> {
        if !self.has_list {
            let calls = self.friends.as_ref().ok_or(unsupported())?;
            self.has_list = calls.list(1)?.is_some();
        }
        Ok(self.has_list)
    }

    unsafe fn is_friend(&self, id: u32) -> bool {
        self.friends
            .as_ref()
            .is_some_and(|calls| calls.relation(id) == Relation::Friend)
    }

    // ---- the connection ----

    /// # Safety
    /// See above.
    pub unsafe fn link_open(&mut self, signed_in: bool) -> Result<bool, CoreError> {
        let (calls, _) = self.chat()?;
        if !signed_in {
            return Ok(false);
        }
        if let Some(link) = &self.link {
            // False after an open that has failed on its way.
            return Ok(link.registered);
        }
        let number = (calls.allocate)(calls.this);
        #[cfg(feature = "attended")]
        {
            self.probe.allocated = Some(number != 0);
        }
        if number == 0 {
            return Ok(false);
        }
        self.link = Some(Link {
            number,
            room: Room::new(FRAME_SIZE),
            waiting: Vec::new(),
            more: false,
            registered: false,
        });
        // The core can have put something there for a program that it expects.
        self.pop_all()?;
        let (calls, _) = self.chat()?;
        for name in social_wire::PUSHED {
            (calls.register)(calls.this, number, name.as_ptr());
        }
        self.pop_all()?;
        if let Some(link) = &mut self.link {
            link.registered = true;
        }
        Ok(true)
    }

    /// # Safety
    /// See above.
    pub unsafe fn link_close(&mut self) {
        if let (Some(link), Some((calls, _))) = (self.link.take(), &self.chat) {
            (calls.release)(calls.this, link.number);
        }
    }

    /// Whether `pushes` has something to do that the core has already announced.
    pub fn has_pushes(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.more || !link.waiting.is_empty())
    }

    /// Takes everything that waits in the core, but not without end.
    unsafe fn pop_all(&mut self) -> Result<(), CoreError> {
        let (calls, _) = self.chat()?;
        let (this, pop) = (calls.this, calls.pop);
        #[cfg(feature = "attended")]
        let headers_only = self.headers_only;
        let Some(link) = &mut self.link else {
            return Ok(());
        };
        link.more = true;
        for _ in 0..POPS_PER_STEP {
            let popped = pop_one(this, pop, link.number, &mut link.room);
            #[cfg(feature = "attended")]
            {
                let before = self.probe.buffer_intact.unwrap_or(true);
                self.probe.buffer_intact = Some(before && popped.is_ok());
            }
            let push = match popped {
                Err(error) => {
                    link.room.wipe();
                    return Err(error);
                }
                Ok(Popped::Nothing) => {
                    link.more = false;
                    return Ok(());
                }
                Ok(Popped::TooLong) => Some(Push::Gap),
                Ok(Popped::Frame(len)) => {
                    let frame = &link.room.bytes[..len];
                    #[cfg(feature = "attended")]
                    self.probe.look(frame);
                    #[cfg(feature = "attended")]
                    let frame = if headers_only { &[] } else { frame };
                    social_wire::read_push(frame)
                }
            };
            link.room.wipe();
            link.waiting.extend(push);
        }
        Ok(())
    }

    /// # Safety
    /// See above.
    pub unsafe fn pushes(
        &mut self,
        signed_in: bool,
        on: &mut dyn FnMut(Push),
    ) -> Result<(), CoreError> {
        self.chat()?;
        // Until then everybody would look like a stranger. The messages stay where they are.
        if !signed_in || self.link.is_none() || !self.knows_friends()? {
            return Ok(());
        }
        self.pop_all()?;
        let waiting = self
            .link
            .as_mut()
            .map(|link| std::mem::take(&mut link.waiting));
        for push in waiting.unwrap_or_default() {
            match push {
                Push::Message { friend, .. } if !self.is_friend(friend) => {}
                push => on(push),
            }
        }
        Ok(())
    }

    /// # Safety
    /// See above.
    pub unsafe fn announce(
        &self,
        signed_in: bool,
        state: Shown,
        first: bool,
    ) -> Result<bool, CoreError> {
        let (calls, _) = self.chat()?;
        let Some(link) = self.link.as_ref().filter(|_| signed_in) else {
            return Ok(false);
        };
        if self.can() & MAY_ANNOUNCE == 0 {
            return Ok(false);
        }
        let Some(frame) = social_wire::announcement(state, first) else {
            return Ok(false);
        };
        let frame = frame.as_bytes();
        let sent = (calls.send)(calls.this, link.number, frame.as_ptr(), frame.len() as u32);
        Ok(sent != 0)
    }

    // ---- requests ----

    /// # Safety
    /// See above.
    pub unsafe fn ask(&mut self, signed_in: bool, ask: Ask) -> Result<Option<Ticket>, CoreError> {
        self.chat()?;
        if !signed_in || self.open.len() >= MAX_OPEN {
            return Ok(None);
        }
        let (asked, message) = match &ask {
            Ask::Sessions => (Asked::Sessions, social_wire::sessions()),
            Ask::History { friend, before } => (
                Asked::History(*friend),
                social_wire::history(self.own, *friend, *before),
            ),
            Ask::Say { friend, text } => {
                if self.can() & MAY_SAY == 0 || !self.is_friend(*friend) {
                    return Ok(None);
                }
                let id = random_id();
                let message = id.and_then(|id| social_wire::say(*friend, text.as_bytes(), id));
                (Asked::Say, message)
            }
        };
        let Some(message) = message else {
            return Ok(None);
        };
        let (_, calls) = self.chat()?;
        let body = message.body();
        let call = (calls.send)(
            calls.this,
            message.name().as_ptr(),
            body.as_ptr(),
            body.len() as u32,
            0,
        );
        if call == 0 {
            return Ok(None);
        }
        self.open.push(Open {
            call,
            asked,
            since: Instant::now(),
        });
        Ok(Some(Ticket(call)))
    }

    /// # Safety
    /// See above.
    pub unsafe fn answer(&mut self, ticket: &Ticket) -> Result<Option<Reply>, CoreError> {
        self.chat()?;
        let Some(at) = self.open.iter().position(|open| open.call == ticket.0) else {
            // It ended with its sign-in.
            return Ok(Some(Reply::Lost));
        };
        let Open { call, asked, since } = self.open[at];
        let is_late = since.elapsed() >= GIVE_UP;
        // An answer about chats waits until we can tell friends from strangers.
        let is_wanted = !matches!(asked, Asked::Sessions) || self.knows_friends()?;
        let (_, calls) = self.chat()?;
        let answer = match is_wanted {
            true => calls.take(call),
            false => Ok(None),
        };
        let answer = match answer {
            Ok(Some(answer)) => answer,
            Ok(None) if !is_late => return Ok(None),
            Ok(None) => {
                self.forget(ticket);
                return Ok(Some(Reply::Lost));
            }
            Err(error) => {
                // Not released: after this no call is safe any more, and it may be gone already.
                self.open.swap_remove(at);
                return Err(error);
            }
        };
        self.open.swap_remove(at);
        let reply = self.reply(asked, &answer);
        #[cfg(feature = "attended")]
        if matches!(asked, Asked::Sessions) {
            self.probe.sessions_result = Some(match answer {
                Answer::Refused(code) => code,
                _ => WORKED,
            });
            self.probe.sessions_read = Some(matches!(reply, Reply::Sessions(_)));
        }
        Ok(Some(reply))
    }

    unsafe fn reply(&self, asked: Asked, answer: &Answer) -> Reply {
        let body = match answer {
            // The core says 2 after 20 s without an answer, too. The text can have arrived.
            Answer::Refused(2 | 3 | 16) if matches!(asked, Asked::Say) => return Reply::Lost,
            Answer::Refused(code) => return Reply::Failed { code: *code },
            Answer::Unusable => None,
            Answer::Body(body) => Some(body.filled().unwrap_or_default()),
        };
        let reply = match asked {
            Asked::Sessions => body.and_then(social_wire::read_sessions).map(|mut list| {
                // SAFETY: by the contract of this function.
                list.retain(|session| unsafe { self.is_friend(session.friend) });
                Reply::Sessions(list)
            }),
            Asked::History(friend) => body
                .and_then(|body| social_wire::read_history(body, self.own, friend))
                .map(|(lines, more)| Reply::History { lines, more }),
            Asked::Say => {
                let said = body.and_then(social_wire::read_said);
                let said = said.map(|(time, ordinal, text)| Reply::Said {
                    time,
                    ordinal,
                    text,
                });
                // The server has taken it. "Failed" would invite the user to send it again.
                Some(said.unwrap_or(Reply::Lost))
            }
        };
        reply.unwrap_or(Reply::Failed { code: FAILED })
    }

    /// # Safety
    /// See above.
    pub unsafe fn forget(&mut self, ticket: &Ticket) {
        let Some(at) = self.open.iter().position(|open| open.call == ticket.0) else {
            return;
        };
        let open = self.open.swap_remove(at);
        if let Some((_, calls)) = &self.chat {
            (calls.release)(calls.this, open.call);
        }
    }

    /// # Safety
    /// See above.
    pub unsafe fn mark_read(
        &self,
        signed_in: bool,
        friend: u32,
        time: u32,
    ) -> Result<(), CoreError> {
        let (_, calls) = self.chat()?;
        if !signed_in || self.can() & MAY_SAY == 0 || !self.is_friend(friend) {
            return Ok(());
        }
        if let Some(message) = social_wire::mark_read(friend, time) {
            let body = message.body();
            let name = message.name().as_ptr();
            // If it does not get through, the next one covers the same messages.
            let _ = (calls.notify)(calls.this, name, body.as_ptr(), body.len() as u32);
        }
        Ok(())
    }
}

/// The object and the addresses of all wanted methods, or nothing.
unsafe fn find<const N: usize>(
    image: &Image,
    this: Obj,
    class: &str,
    wanted: &[Method; N],
) -> Option<(Obj, [usize; N])> {
    let methods = image.methods_of(this, class);
    let mut found = [0; N];
    for (address, method) in found.iter_mut().zip(wanted) {
        *address = method.find(image, &methods)?;
    }
    Some((this, found))
}

fn relation_of(number: i32) -> Relation {
    match number {
        INCOMING => Relation::Incoming,
        FRIEND => Relation::Friend,
        OUTGOING => Relation::Outgoing,
        _ => Relation::None,
    }
}

impl FriendCalls {
    /// The SteamIDs of friends and open requests, at most `max`. `None`: not loaded yet.
    unsafe fn list(&self, max: usize) -> Result<Option<Vec<u64>>, CoreError> {
        let mut ids = Room::new(max * size_of::<u64>());
        let mut kinds = Room::new(max);
        let count = (self.array)(
            self.this,
            ids.ptr().cast(),
            kinds.ptr().cast(),
            max as i32,
            FRIENDS_AND_REQUESTS,
        );
        kinds.filled()?;
        let (ids, _) = ids.filled()?.as_chunks();
        let ids = ids.iter().map(|id| u64::from_le_bytes(*id));
        Ok(usize::try_from(count)
            .ok()
            .map(|count| ids.take(count).collect()))
    }

    unsafe fn relation(&self, id: u32) -> Relation {
        match id {
            0 => Relation::None,
            id => relation_of((self.relationship)(self.this, steam_id(id))),
        }
    }

    unsafe fn avatar(&self, steam_id: u64) -> Result<[u8; 20], CoreError> {
        let mut text = Room::new(AVATAR_SIZE);
        let known = (self.avatar)(self.this, text.ptr(), AVATAR_SIZE as u32, steam_id) != 0;
        let text = text.filled()?;
        Ok(match known {
            true => picture(text).unwrap_or_default(),
            false => [0; 20],
        })
    }

    /// The app that this friend plays, or 0 for a game that is not from Steam.
    unsafe fn game(&self, steam_id: u64) -> Result<Option<u32>, CoreError> {
        let mut game = Room::new(GAME_SIZE);
        let plays = (self.game)(self.this, steam_id, game.ptr().cast()) == 1;
        // Not one byte more than these four.
        let [a, b, c, kind, ..] = *game.filled()? else {
            return Ok(None);
        };
        let app = u32::from_le_bytes([a, b, c, 0]);
        Ok(plays.then_some(if kind == 0 { app } else { 0 }))
    }
}

/// 40 hex digits and a zero.
fn picture(text: &[u8]) -> Option<[u8; 20]> {
    let (digits, [0]) = text.split_at_checked(40)? else {
        return None;
    };
    let mut hash = [0; 20];
    for (byte, pair) in hash.iter_mut().zip(digits.as_chunks::<2>().0) {
        let [high, low] = pair.map(|digit| char::from(digit).to_digit(16));
        *byte = (high? << 4 | low?) as u8;
    }
    Some(hash)
}

/// # Safety
/// `text` must be null or a C string.
unsafe fn copy_text(text: *const c_char) -> Secret {
    if text.is_null() {
        return Secret::with_capacity(0);
    }
    let text = text.cast::<u8>();
    let len = (0..MAX_TEXT).position(|i| *text.add(i) == 0);
    clean(
        std::slice::from_raw_parts(text, len.unwrap_or(MAX_TEXT)),
        false,
    )
}

/// `clean` returns nothing else.
fn plain(text: &Secret) -> &str {
    str::from_utf8(text.as_bytes()).unwrap_or_default()
}

enum Answer {
    /// Valve's result.
    Refused(i32),
    /// It worked, but the answer is too long, or the core did not hand it over.
    Unusable,
    Body(Room),
}

impl RequestCalls {
    /// `None` as long as there is no answer. The core is done with this request otherwise, except
    /// after an error.
    unsafe fn take(&self, call: u64) -> Result<Option<Answer>, CoreError> {
        let (mut size, mut result) = (Room::new(4), Room::new(4));
        let done = (self.info)(self.this, call, size.ptr().cast(), result.ptr().cast()) != 0;
        let (size, result) = (size.number()? as usize, result.number()? as i32);
        if !done {
            return Ok(None);
        }
        if result != WORKED || size == 0 || size > MAX_ANSWER {
            (self.release)(self.this, call);
            return Ok(Some(match size {
                _ if result != WORKED => Answer::Refused(result),
                0 => Answer::Body(Room::new(0)),
                _ => Answer::Unusable,
            }));
        }
        let mut body = Room::new(size);
        let done = (self.data)(self.this, call, body.ptr(), size as u32, 1) != 0;
        body.filled()?;
        if !done {
            (self.release)(self.this, call);
            return Ok(Some(Answer::Unusable));
        }
        Ok(Some(Answer::Body(body)))
    }
}

enum Popped {
    Nothing,
    /// The length of the message in our memory.
    Frame(usize),
    /// It is lost.
    TooLong,
}

/// # Safety
/// `pop` must be the method of `this`, and `link` a connection that is open.
unsafe fn pop_one(this: Obj, pop: Pop, link: u32, room: &mut Room) -> Result<Popped, CoreError> {
    let handler = no_room as *const () as usize;
    let before = CoreBuffer {
        memory: room.ptr(),
        size: FRAME_SIZE as i32,
        grow: -1,
        get: 0,
        put: 0,
        max_put: 0,
        tab: 0,
        error: 0,
        flags: 0,
        on_get: handler,
        on_put: handler,
    };
    let mut guarded = GuardedBuffer {
        buffer: before,
        spare: [PATTERN; 64],
    };
    let mut kind = Room::new(4);
    // From the whole, so that the spare part belongs to the pointer too.
    let buffer = (&raw mut guarded).cast::<CoreBuffer>();
    let some = pop(this, link, buffer, kind.ptr().cast()) != 0;
    kind.filled()?;
    room.filled()?;
    let after = guarded.buffer;
    let same = after.memory == before.memory
        && (after.size, after.grow) == (before.size, before.grow)
        && (after.on_get, after.on_put) == (handler, handler)
        && guarded.spare == [PATTERN; 64];
    let len = usize::try_from(after.put).ok().filter(|&n| n <= FRAME_SIZE);
    let Some(len) = len.filter(|_| same) else {
        return Err(overrun());
    };
    Ok(match some {
        false => Popped::Nothing,
        true if after.error != 0 => Popped::TooLong,
        true => Popped::Frame(len),
    })
}

/// From the random generator of Windows.
fn random_id() -> Option<[u8; 8]> {
    let mut id = [0; 8];
    // SAFETY: writes the eight bytes.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            id.as_mut_ptr(),
            id.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    (status == 0).then_some(id)
}

#[cfg(feature = "attended")]
impl SocialProbe {
    /// Reads the number and the header, never the body.
    fn look(&mut self, frame: &[u8]) {
        let Some(number) = social_wire::number(frame) else {
            return;
        };
        self.first_was_5501.get_or_insert(number == 5501);
        let list = match social_wire::topic(frame) {
            Some(_) => &mut self.pushed,
            None => &mut self.others,
        };
        if !list.contains(&number) {
            list.push(number);
        }
    }
}

pub(crate) fn unsupported() -> CoreError {
    CoreError::Os {
        op: "social",
        code: ERROR_NOT_SUPPORTED,
    }
}

/// Text of other people without what could break a line or change the direction of our own text.
/// Only a message keeps its line feeds.
pub(crate) fn clean(text: &[u8], line_feeds: bool) -> Secret {
    let harmful = |c: char| {
        (c.is_control() && !(line_feeds && c == '\n'))
            || matches!(
                c,
                '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
    };
    let mut out = Secret::with_capacity(text.len());
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars().filter(|&c| !harmful(c)) {
            out.push(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        if !chunk.invalid().is_empty() {
            out.push("\u{FFFD}".as_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_that_are_shut() {
        // Each is opened in a commit of its own, after its live test.
        assert_eq!(
            [PROVEN_LINK, PROVEN_STATE, PROVEN_CHAT],
            [true, false, false]
        );
    }

    #[test]
    fn reach_and_can_follow_methods_and_gates() {
        let check = |friends, chat, gates: [bool; 3], reach, can| {
            let [link, state, say] = gates;
            let gates = Gates {
                link,
                state,
                chat: say,
            };
            assert!(reach_of(friends, chat, gates) == reach);
            assert_eq!(can_of(reach, gates), can);
        };
        let (none, read, full) = (SocialReach::None, SocialReach::Read, SocialReach::Full);
        check(true, true, [true, true, true], full, 3);
        check(true, true, [true, true, false], full, MAY_ANNOUNCE);
        check(true, true, [true, false, true], full, MAY_SAY);
        check(true, true, [true, false, false], full, 0);
        check(true, true, [false, true, true], read, 0);
        check(true, false, [true, true, true], read, 0);
        check(false, false, [true, true, true], none, 0);
    }

    #[test]
    fn text_of_others_is_cleaned() {
        let check = |text: &[u8], line_feeds, want: &str| {
            assert_eq!(clean(text, line_feeds).as_bytes(), want.as_bytes());
        };
        check(b"a\r\nb\tc\0d\x7F", true, "a\nbcd");
        check(b"a\r\nb", false, "ab");
        let marks = "\u{200E}\u{200F}\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\
                     \u{2068}\u{2069}\u{2028}\u{2029}\u{85}";
        for line_feeds in [false, true] {
            check(marks.as_bytes(), line_feeds, "");
        }
        check("\u{30C6}\u{1F600}!".as_bytes(), false, "\u{30C6}\u{1F600}!");
        check(b"a\xFF\xF0\x9F\x98", false, "a\u{FFFD}\u{FFFD}");
    }

    #[test]
    fn the_buffer_has_the_layout_of_the_core() {
        use std::mem::offset_of;
        assert_eq!(size_of::<CoreBuffer>(), 48);
        let offsets = [
            offset_of!(CoreBuffer, memory),
            offset_of!(CoreBuffer, size),
            offset_of!(CoreBuffer, grow),
            offset_of!(CoreBuffer, get),
            offset_of!(CoreBuffer, put),
            offset_of!(CoreBuffer, max_put),
            offset_of!(CoreBuffer, tab),
            offset_of!(CoreBuffer, error),
            offset_of!(CoreBuffer, flags),
            offset_of!(CoreBuffer, on_get),
            offset_of!(CoreBuffer, on_put),
        ];
        assert_eq!(offsets, [0, 8, 12, 16, 20, 24, 28, 30, 31, 32, 40]);
        assert_eq!(offset_of!(GuardedBuffer, spare), 48);
        assert_eq!(no_room(std::ptr::null_mut(), 1), 0);
    }

    #[test]
    fn pictures() {
        let digits = b"000102030405060708090a0b0C0D0E0F1011121f\0";
        let hash = picture(digits).unwrap();
        assert_eq!((hash[1], hash[12], hash[19]), (1, 12, 0x1F));
        assert!(picture(&digits[..40]).is_none());
        for (at, byte) in [(0, b'g'), (39, 0), (40, b'0')] {
            let mut bad = *digits;
            bad[at] = byte;
            assert!(picture(&bad).is_none());
        }
    }

    #[test]
    fn every_text_gets_an_id_of_its_own() {
        assert_ne!(random_id().unwrap(), random_id().unwrap());
    }
}
