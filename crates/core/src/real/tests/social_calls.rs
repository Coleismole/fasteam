//! The fakes here also check what they get. A failed check ends the whole test program, because
//! nothing may unwind out of them. A test with several cores has to drop one before the next: they
//! share the fakes.

use super::*;
use crate::social::{Session, Ticket};
use crate::social_wire::{pushed_frame, steam_id, PUSHED};
use hushwisp_ipc::pb::{put_bytes, put_fixed64, put_int};
use hushwisp_ipc::{FriendRow, LineKind, Mood, Relation, Secret, Shown, MAY_ANNOUNCE, MAY_SAY};
use std::ffi::CString;
use std::time::Duration;

/// Numbers of the first connection and the first request. The next ones follow.
const LINK: u32 = 40;
const CALL: u64 = 900;
const HI: &[u8] = b"\x09\x08\0\0\0\x01\0\x10\x01\x10\x01\x1A\x02Hi\x20\0\x42\x10";

/// The fields of the buffer, written down a second time.
#[repr(C)]
struct Buffer {
    memory: *mut u8,
    size: i32,
    grow: i32,
    get: i32,
    put: i32,
    max_put: i32,
    tab: u16,
    error: u8,
    flags: u8,
    on_get: Option<Handler>,
    on_put: Option<Handler>,
}
type Handler = extern "system" fn(*mut Buffer, i32) -> u8;

/// What goes wrong in a call.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Harm {
    None,
    /// Behind the ids and behind their kinds.
    Ids,
    Kinds,
    Game,
    Avatar,
    /// Behind the size and behind the result of an answer.
    Size,
    Result,
    Data,
    /// Of a pushed message.
    Frame,
    FrameKind,
    Handler,
    Pointer,
    Length,
    Grow,
    Put,
    NegativePut,
    /// Behind the buffer class itself.
    Class,
}

/// What an answer consists of. Without a result it is not there yet.
#[derive(Default)]
struct Prepared {
    result: Option<i32>,
    body: Vec<u8>,
    /// The size that the core tells us, if it is not the true one.
    size: Option<u32>,
    withheld: bool,
}

struct Fake {
    friends: Vec<(u64, i32)>,
    count: Option<i32>,
    states: HashMap<u64, i32>,
    names: HashMap<u64, CString>,
    nicks: HashMap<u64, CString>,
    games: HashMap<u64, (u8, u64)>,
    game_texts: HashMap<u64, CString>,
    avatars: HashMap<u64, (u8, Vec<u8>)>,

    next_link: u32,
    links: Vec<u32>,
    registered: Vec<(u32, String)>,
    /// None is a message that is too long.
    frames: VecDeque<Option<Vec<u8>>>,
    pops: u32,
    sent_frames: Vec<(u32, Vec<u8>)>,

    next_call: u64,
    asked: Vec<(String, Vec<u8>)>,
    notified: Vec<(String, Vec<u8>)>,
    answers: HashMap<u64, Prepared>,
    released: Vec<u64>,
    harm: Harm,
}

thread_local!(static FAKE: RefCell<Option<Fake>> = const { RefCell::new(None) });

fn chat<R>(f: impl FnOnce(&mut Fake) -> R) -> R {
    FAKE.with_borrow_mut(|fake| f(fake.as_mut().unwrap()))
}

pub(super) fn reset() {
    FAKE.set(Some(Fake {
        friends: Vec::new(),
        count: None,
        states: HashMap::new(),
        names: HashMap::new(),
        nicks: HashMap::new(),
        games: HashMap::new(),
        game_texts: HashMap::new(),
        avatars: HashMap::new(),
        next_link: LINK,
        links: Vec::new(),
        registered: Vec::new(),
        frames: VecDeque::new(),
        pops: 0,
        sent_frames: Vec::new(),
        next_call: CALL,
        asked: Vec::new(),
        notified: Vec::new(),
        answers: HashMap::new(),
        released: Vec::new(),
        harm: Harm::None,
    }));
}

/// The function that plays this method.
pub(super) fn fake(name: &str) -> usize {
    let function = match name {
        "GetFriendArray" => get_array as *const (),
        "GetFriendRelationship" => get_relationship as *const (),
        "GetFriendPersonaState" => get_state as *const (),
        "GetFriendPersonaName" => get_name as *const (),
        "GetPlayerNickname" => get_nick as *const (),
        "GetFriendGamePlayed" => get_game as *const (),
        "GetFriendGamePlayedExtraInfo" => get_game_text as *const (),
        "GetFriendAvatarHash" => get_avatar as *const (),
        "AllocateSharedConnection" => allocate as *const (),
        "ReleaseSharedConnection" => release_link as *const (),
        "RegisterServiceMethodHandler" => register as *const (),
        "SendMessage" => send_frame as *const (),
        "BPopReceivedMessage" => pop as *const (),
        "SendMethod" => send_method as *const (),
        "GetMethodResponseInfo" => get_info as *const (),
        "GetMethodResponseData" => get_data as *const (),
        "ReleaseMethod" => release_method as *const (),
        "SendNotification" => notify as *const (),
        _ => wrong_method as *const (),
    };
    function as usize
}

fn noted(call: &'static str, which: usize, this: Obj) {
    note(call, world(|w| w.social_ifaces[which] == this));
}

/// Writes `data`, and one byte behind `size` if that is the harm of this test.
///
/// # Safety
/// `out` must have room for `size` and a few more bytes.
unsafe fn write(out: *mut u8, data: &[u8], size: usize, harm: Harm) {
    assert!(data.len() <= size);
    std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    if chat(|c| c.harm == harm) {
        *out.add(size) = 0;
    }
}

/// # Safety
/// `data` must point to `len` readable bytes.
unsafe fn bytes(data: *const u8, len: u32) -> Vec<u8> {
    std::slice::from_raw_parts(data, len as usize).to_vec()
}

/// # Safety
/// `text` must be a C string.
unsafe fn string(text: *const c_char) -> String {
    CStr::from_ptr(text).to_str().unwrap().to_owned()
}

extern "system" fn get_array(
    this: Obj,
    ids: *mut u64,
    kinds: *mut i8,
    max: i32,
    flags: i32,
) -> i32 {
    noted("friends", 0, this);
    assert_eq!(flags, 0x86);
    let max = max as usize;
    let friends = chat(|c| c.friends.clone());
    let shown = friends.len().min(max);
    let ids_of: Vec<u8> = friends[..shown]
        .iter()
        .flat_map(|f| f.0.to_le_bytes())
        .collect();
    // SAFETY: both arrays have `max` entries and spare room.
    unsafe {
        write(ids.cast(), &ids_of, max * 8, Harm::Ids);
        write(kinds.cast(), &vec![1; shown], max, Harm::Kinds);
    }
    chat(|c| c.count).unwrap_or(friends.len() as i32)
}
extern "system" fn get_relationship(this: Obj, id: u64) -> i32 {
    noted("relationship", 0, this);
    chat(|c| c.friends.iter().find(|f| f.0 == id).map_or(0, |f| f.1))
}
extern "system" fn get_state(this: Obj, id: u64) -> i32 {
    noted("state", 0, this);
    chat(|c| c.states.get(&id).copied().unwrap_or(0))
}
fn text_of(texts: &HashMap<u64, CString>, id: u64) -> *const c_char {
    texts.get(&id).map_or(std::ptr::null(), |t| t.as_ptr())
}
extern "system" fn get_name(this: Obj, id: u64) -> *const c_char {
    noted("name", 0, this);
    chat(|c| text_of(&c.names, id))
}
extern "system" fn get_nick(this: Obj, id: u64) -> *const c_char {
    noted("nick", 0, this);
    chat(|c| text_of(&c.nicks, id))
}
extern "system" fn get_game(this: Obj, id: u64, out: *mut u8) -> u8 {
    noted("game", 0, this);
    let (result, game) = chat(|c| c.games.get(&id).copied().unwrap_or((0, 0)));
    let mut data = vec![0xEE; 24];
    data[..8].copy_from_slice(&game.to_le_bytes());
    // SAFETY: 24 bytes and spare room.
    unsafe { write(out, &data, 24, Harm::Game) };
    result
}
extern "system" fn get_game_text(this: Obj, id: u64) -> *const c_char {
    noted("game text", 0, this);
    chat(|c| text_of(&c.game_texts, id))
}
extern "system" fn get_avatar(this: Obj, out: *mut u8, size: u32, id: u64) -> u8 {
    noted("avatar", 0, this);
    assert_eq!(size, 41);
    let (result, hash) = chat(|c| c.avatars.get(&id).cloned().unwrap_or_default());
    // SAFETY: `size` bytes and spare room.
    unsafe { write(out, &hash, 41, Harm::Avatar) };
    result
}

extern "system" fn allocate(this: Obj) -> u32 {
    noted("allocate", 1, this);
    chat(|c| {
        if c.next_link != 0 {
            c.links.push(c.next_link);
            c.next_link += 1;
        }
        c.links.last().copied().unwrap_or(0)
    })
}
extern "system" fn release_link(this: Obj, link: u32) {
    noted("release link", 1, this);
    chat(|c| {
        assert!(c.links.contains(&link));
        c.links.retain(|&l| l != link);
    });
}
extern "system" fn register(this: Obj, link: u32, name: *const c_char) {
    noted("register", 1, this);
    // SAFETY: C string of the caller.
    let name = unsafe { string(name) };
    chat(|c| c.registered.push((link, name)));
}
extern "system" fn send_frame(this: Obj, link: u32, data: *const u8, len: u32) -> u8 {
    noted("send frame", 1, this);
    // SAFETY: by the contract of the method.
    let frame = unsafe { bytes(data, len) };
    chat(|c| {
        assert!(c.links.contains(&link));
        c.sent_frames.push((link, frame));
    });
    1
}
extern "system" fn other_handler(_: *mut Buffer, _: i32) -> u8 {
    1
}
extern "system" fn pop(this: Obj, link: u32, buffer: *mut Buffer, kind: *mut u32) -> u8 {
    noted("pop", 1, this);
    let (frame, harm) = chat(|c| {
        c.pops += 1;
        assert!(c.links.contains(&link));
        (c.frames.pop_front(), c.harm)
    });
    let Some(frame) = frame else {
        return 0;
    };
    // SAFETY: a buffer of the caller, 65,536 bytes large and with spare room.
    unsafe {
        let b = &mut *buffer;
        assert_eq!((b.size, b.grow, b.flags, b.tab), (65_536, -1, 0, 0));
        assert_eq!((b.get, b.put, b.max_put, b.error), (0, 0, 0, 0));
        for handler in [b.on_get, b.on_put] {
            assert_eq!(handler.unwrap()(buffer, 1), 0);
        }
        // The last message is gone.
        let old = std::slice::from_raw_parts(b.memory, b.size as usize);
        assert!(old.iter().all(|&byte| byte == 0));
        *kind = 9;
        match &frame {
            Some(frame) => {
                write(b.memory, frame, 65_536, Harm::Frame);
                b.put = frame.len() as i32;
                b.max_put = b.put;
            }
            None => {
                std::ptr::write_bytes(b.memory, 7, 65_536);
                b.put = 65_536;
                b.error = 1;
            }
        }
        match harm {
            Harm::FrameKind => *kind.add(1) = 0,
            Harm::Handler => b.on_put = Some(other_handler),
            Harm::Pointer => b.memory = b.memory.add(1),
            Harm::Length => b.size += 1,
            Harm::Grow => b.grow = 0,
            Harm::Put => b.put = 65_537,
            Harm::NegativePut => b.put = -1,
            Harm::Class => *buffer.add(1).cast::<u8>() = 0,
            _ => {}
        }
    }
    1
}

extern "system" fn send_method(
    this: Obj,
    name: *const c_char,
    data: *const u8,
    len: u32,
    last: u64,
) -> u64 {
    noted("send method", 2, this);
    assert_eq!(last, 0);
    // SAFETY: by the contract of the method.
    let sent = unsafe { (string(name), bytes(data, len)) };
    chat(|c| {
        c.asked.push(sent);
        if c.next_call == 0 {
            return 0;
        }
        c.next_call += 1;
        c.next_call - 1
    })
}
extern "system" fn get_info(this: Obj, call: u64, size: *mut u32, result: *mut i32) -> u8 {
    noted("info", 2, this);
    let answer = chat(|c| {
        assert!(!c.released.contains(&call));
        let answer = c.answers.get(&call)?;
        let len = answer.size.unwrap_or(answer.body.len() as u32);
        Some((answer.result?, len))
    });
    let (code, len) = answer.unwrap_or((0, 0));
    // SAFETY: two numbers of the caller with spare room.
    unsafe {
        write(size.cast(), &len.to_le_bytes(), 4, Harm::Size);
        write(result.cast(), &code.to_le_bytes(), 4, Harm::Result);
    }
    answer.is_some().into()
}
extern "system" fn get_data(this: Obj, call: u64, out: *mut u8, len: u32, release: u8) -> u8 {
    noted("data", 2, this);
    assert_eq!(release, 1);
    let (body, withheld) = chat(|c| {
        let answer = &c.answers[&call];
        (answer.body.clone(), answer.withheld)
    });
    if withheld {
        return 0;
    }
    // SAFETY: `len` bytes and spare room.
    unsafe { write(out, &body, len as usize, Harm::Data) };
    chat(|c| c.released.push(call));
    1
}
extern "system" fn release_method(this: Obj, call: u64) -> u8 {
    noted("release method", 2, this);
    chat(|c| {
        assert!(!c.released.contains(&call), "released twice");
        c.released.push(call);
    });
    1
}
extern "system" fn notify(this: Obj, name: *const c_char, data: *const u8, len: u32) -> u8 {
    noted("notify", 2, this);
    // SAFETY: by the contract of the method.
    let sent = unsafe { (string(name), bytes(data, len)) };
    chat(|c| c.notified.push(sent));
    1
}

/// With less than `Full`, no method of the connection may even be tried.
pub(super) fn nothing_of_the_chat_works(core: &mut SteamCore) {
    assert!(core.link_open().is_err());
    assert!(core.announce(Shown::Online, true).is_err());
    assert!(core.ask(Ask::Sessions).is_err());
    assert!(core.ask(say(8, b"Hi")).is_err());
    assert!(core.answer(&Ticket(CALL)).is_err());
    assert!(core.mark_read(8, 1).is_err());
    assert!(core.pushes(&mut |_| {}).is_err());
    core.link_close();
    core.forget(Ticket(CALL));
}

fn say(friend: u32, text: &[u8]) -> Ask {
    let text = Secret::from_vec(text.to_vec());
    Ask::Say { friend, text }
}

/// Signed in on a listed build, with the friend 8 and all gates open.
fn signed_in() -> (Test, SteamCore) {
    let (test, mut core) = running(Setup {
        tested: true,
        ..Setup::good()
    });
    core.social.open_gates(true, true, true);
    chat(|c| c.friends = vec![(steam_id(8), 3), (steam_id(9), 2)]);
    assert_eq!(core.log_on(&LOGIN), Ok(1));
    world(|w| w.logon = 4);
    core.step(&mut |_| {}).unwrap();
    calls();
    (test, core)
}

fn linked() -> (Test, SteamCore) {
    let (test, mut core) = signed_in();
    assert_eq!(core.link_open(), Ok(true));
    calls();
    chat(|c| c.pops = 0);
    (test, core)
}

fn body(fill: impl Fn(&mut Secret)) -> Vec<u8> {
    let mut out = Secret::with_capacity(0);
    fill(&mut out);
    out.as_bytes().to_vec()
}

fn message(friend: u32, text: &str) -> Vec<u8> {
    let message = body(|m| {
        put_fixed64(m, 1, steam_id(friend));
        put_int(m, 2, 1);
        put_bytes(m, 8, text.as_bytes());
    });
    pushed_frame(146, PUSHED[0].to_bytes(), &message)
}

/// Texts of new messages, and one word for everything else.
fn pushes(core: &mut SteamCore) -> Result<Vec<String>, CoreError> {
    let mut seen = Vec::new();
    core.pushes(&mut |push| {
        seen.push(match push {
            Push::Message { line, .. } => String::from_utf8(line.text.as_bytes().to_vec()).unwrap(),
            Push::Read { friend, time } => format!("read {friend} {time}"),
            Push::News => "news".to_owned(),
            Push::Gap => "gap".to_owned(),
        });
    })?;
    Ok(seen)
}

fn is_overrun<T>(result: Result<T, CoreError>) -> bool {
    matches!(result, Err(CoreError::Os { op: "overrun", .. }))
}

// ---- friends ----

#[test]
fn the_friends_list() {
    let (_test, mut core) = signed_in();
    let mut ids = vec![99];
    chat(|c| {
        c.friends = vec![
            (steam_id(1), 3),
            (steam_id(2), 2),
            (steam_id(3), 4),
            // Blocked, ignored, suggested, unknown.
            (steam_id(4), 1),
            (steam_id(5), 5),
            (steam_id(6), 6),
            (steam_id(7), 7),
            (steam_id(8), 99),
            // A group, another universe, nobody.
            (0x0170_0000_0000_0009, 3),
            (0x0210_0001_0000_0009, 3),
            (0x0110_0001_0000_0000, 3),
        ]
    });
    assert_eq!(core.friends(&mut ids), Ok(Some(())));
    assert_eq!(ids, [1, 2, 3]);

    for count in [-1, i32::MIN] {
        chat(|c| c.count = Some(count));
        assert_eq!(core.friends(&mut ids), Ok(None), "not loaded");
        assert!(ids.is_empty());
    }
    chat(|c| {
        c.count = None;
        c.friends = (1..=2_600).map(|n| (steam_id(n), 3)).collect();
    });
    assert_eq!(core.friends(&mut ids), Ok(Some(())));
    assert_eq!((ids.len(), ids[2_499]), (2_500, 2_500));
    chat(|c| c.count = Some(i32::MAX));
    assert_eq!(core.friends(&mut ids), Ok(Some(())));
    assert_eq!(ids.len(), 2_500);

    chat(|c| (c.friends, c.count) = (Vec::new(), None));
    assert_eq!(core.friends(&mut ids), Ok(Some(())), "no friends is a list");
    for harm in [Harm::Ids, Harm::Kinds] {
        chat(|c| c.harm = harm);
        assert!(is_overrun(core.friends(&mut ids)), "{harm:?}");
    }
    calls();
    world(|w| w.logon = 1);
    assert_eq!(core.friends(&mut ids), Ok(None));
    assert_eq!(calls(), ["logon state"]);
}

/// Everything in a row but the id.
#[derive(Debug, PartialEq, Default)]
struct Seen {
    relation: u8,
    mood: u8,
    app: u32,
    avatar: [u8; 20],
    texts: [String; 3],
}

fn row(core: &mut SteamCore, id: u32) -> Result<Seen, CoreError> {
    let mut rows = Vec::new();
    core.friend(id, &mut |row: &FriendRow| {
        assert_eq!(row.id, id);
        rows.push(Seen {
            relation: row.relation as u8,
            mood: row.mood as u8,
            app: row.app,
            avatar: row.avatar,
            texts: [row.name, row.nick, row.game].map(str::to_owned),
        });
    })?;
    assert_eq!(rows.len(), 1);
    Ok(rows.remove(0))
}

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

#[test]
fn a_friend_with_everything() {
    let (_test, mut core) = signed_in();
    let id = steam_id(8);
    chat(|f| {
        f.names.insert(id, c("A\u{202E}b\n"));
        f.nicks.insert(id, c("Nick"));
        f.states.insert(id, 1);
        f.games.insert(id, (1, 440));
        f.game_texts.insert(id, c("not this"));
        f.avatars.insert(id, (1, b"ff".repeat(20)));
    });
    set(440, "common/name", b"Game");
    let want = Seen {
        relation: Relation::Friend as u8,
        mood: Mood::Online as u8,
        app: 440,
        avatar: [0xFF; 20],
        texts: ["Ab", "Nick", "Game"].map(str::to_owned),
    };
    assert_eq!(row(&mut core, 8), Ok(want));
    assert!(!calls().contains(&"game text"));

    // Not owned, so without a name.
    chat(|f| f.games.insert(id, (1, 441)));
    let seen = row(&mut core, 8).unwrap();
    assert_eq!((seen.app, seen.texts[2].as_str()), (441, ""));
    // A shortcut and a mod. The upper half does not matter.
    for game in [0x8000_0000_0200_0000, 0x0100_01B8] {
        chat(|f| f.games.insert(id, (1, game)));
        let seen = row(&mut core, 8).unwrap();
        assert_eq!((seen.app, seen.texts[2].as_str()), (0, "not this"));
    }
    // Any other result means that the bytes say nothing.
    for result in [0, 2, 255] {
        chat(|f| f.games.insert(id, (result, 440)));
        let seen = row(&mut core, 8).unwrap();
        assert_eq!((seen.app, seen.texts[2].as_str()), (0, ""));
    }
    for (state, mood) in [
        (0, Mood::Offline),
        (1, Mood::Online),
        (2, Mood::Busy),
        (3, Mood::Away),
        (4, Mood::Snooze),
        (5, Mood::Online),
        (6, Mood::Online),
        (7, Mood::Offline),
        (8, Mood::Offline),
        (-1, Mood::Offline),
    ] {
        chat(|f| f.states.insert(id, state));
        assert_eq!(row(&mut core, 8).unwrap().mood, mood as u8, "{state}");
    }
    for (result, hash) in [
        (0, b"ff".repeat(20)),
        (1, b"ff".repeat(19)),
        (1, vec![b'f'; 41]),
    ] {
        chat(|f| f.avatars.insert(id, (result, hash)));
        assert_eq!(row(&mut core, 8).unwrap().avatar, [0; 20]);
    }
}

#[test]
fn a_friend_with_nothing_and_a_stranger() {
    let (_test, mut core) = signed_in();
    let want = |relation: Relation| Seen {
        relation: relation as u8,
        ..Seen::default()
    };
    assert_eq!(row(&mut core, 8), Ok(want(Relation::Friend)));
    assert_eq!(row(&mut core, 9), Ok(want(Relation::Incoming)));
    chat(|f| f.friends[1].1 = 4);
    assert_eq!(row(&mut core, 9), Ok(want(Relation::Outgoing)));
    calls();
    assert_eq!(row(&mut core, 10), Ok(want(Relation::None)));
    assert_eq!(calls(), ["relationship"]);
    assert_eq!(row(&mut core, 0), Ok(want(Relation::None)));
    assert_eq!(calls(), [""; 0]);

    // A name without an end is cut.
    chat(|f| f.names.insert(steam_id(8), c(&"x".repeat(5_000))));
    assert_eq!(row(&mut core, 8).unwrap().texts[0].len(), 1_024);
    for harm in [Harm::Game, Harm::Avatar] {
        chat(|f| f.harm = harm);
        assert!(is_overrun(row(&mut core, 8)), "{harm:?}");
    }
}

// ---- the connection ----

#[test]
fn the_link_is_opened_once_and_released_once() {
    let (_test, mut core) = signed_in();
    world(|w| w.logon = 1);
    assert_eq!(core.link_open(), Ok(false));
    assert_eq!(calls(), ["logon state"]);
    world(|w| w.logon = 4);
    // What the core puts there first is no protobuf message.
    chat(|c| c.frames.push_back(Some(5501u32.to_le_bytes().to_vec())));
    assert_eq!(core.link_open(), Ok(true));
    assert_eq!(
        calls(),
        [
            "logon state",
            "allocate",
            "pop",
            "pop",
            "register",
            "register",
            "register",
            "pop"
        ]
    );
    let names = [
        "FriendMessagesClient.IncomingMessage#1",
        "FriendMessagesClient.NotifyAckMessageEcho#1",
        "SteamNotificationClient.NotificationsReceived#1",
    ];
    chat(|c| assert_eq!(c.registered, names.map(|n| (LINK, n.to_owned()))));
    assert_eq!(core.link_open(), Ok(true));
    assert_eq!(calls(), ["logon state"]);
    core.link_close();
    core.link_close();
    assert_eq!(calls(), ["release link"]);
    assert_eq!(pushes(&mut core).unwrap(), [""; 0]);
    assert_eq!(calls(), ["logon state"]);

    chat(|c| c.next_link = 0);
    assert_eq!(core.link_open(), Ok(false));
    assert_eq!(calls(), ["logon state", "allocate"]);
    core.link_close();
    assert_eq!(calls(), [""; 0]);
}

#[test]
fn the_link_ends_before_every_other_end() {
    type End = (&'static str, fn(SteamCore));
    let ends: [End; 5] = [
        ("log off", |mut core| {
            core.begin_log_off().unwrap();
            assert_eq!(calls(), ["release link", "release method", "log off"]);
            // Nothing is left for the end.
            Box::new(core).close();
            assert_eq!(calls(), ["release user", "release pipe", "shutdown"]);
        }),
        ("lost", |mut core| {
            world(|w| w.logon = 1);
            core.step(&mut |event| {
                assert!(matches!(event, CoreEvent::Logon(Logon::Connecting)));
                assert_eq!(calls()[2..], ["release link", "release method"]);
            })
            .unwrap();
        }),
        ("another sign-in", |mut core| {
            core.log_on(&LOGIN).unwrap();
            assert_eq!(
                calls(),
                ["release link", "release method", "set token", "log on"]
            );
        }),
        ("close", |core| {
            Box::new(core).close();
            assert_eq!(
                calls()[..3],
                ["release link", "release method", "release user"]
            );
        }),
        ("drop", |core| {
            drop(core);
            assert_eq!(
                calls()[..3],
                ["release link", "release method", "release user"]
            );
        }),
    ];
    for (name, end) in ends {
        let (_test, mut core) = linked();
        assert!(core.ask(Ask::Sessions).unwrap().is_some());
        calls();
        end(core);
        chat(|c| {
            assert!(c.links.is_empty(), "{name}");
            assert_eq!(c.released, [CALL], "{name}");
        });
    }
}

#[test]
fn a_request_ends_with_its_sign_in() {
    let (_test, mut core) = linked();
    let ticket = core.ask(say(8, b"Hi")).unwrap().unwrap();
    for logon in [1, 4] {
        world(|w| w.logon = logon);
        core.step(&mut |_| {}).unwrap();
    }
    assert!(matches!(core.answer(&ticket), Ok(Some(Reply::Lost))));
    core.forget(ticket);
    assert!(matches!(core.link_open(), Ok(true)));
    chat(|c| {
        assert_eq!(c.links, [LINK + 1]);
        assert_eq!((c.asked.len(), &c.released[..]), (1, &[CALL][..]));
    });
}

#[test]
fn messages_arrive_in_order_and_only_from_friends() {
    let (_test, mut core) = linked();
    let echo = body(|m| {
        put_fixed64(m, 1, steam_id(8));
        put_int(m, 2, 5);
    });
    chat(|c| {
        c.frames = [
            Some(message(8, "a")),
            Some(message(7, "a stranger")),
            Some(message(9, "only asks to be a friend")),
            None,
            Some(b"\x01\x02".to_vec()),
            Some(vec![]),
            Some(pushed_frame(147, PUSHED[1].to_bytes(), &echo)),
            Some(pushed_frame(146, PUSHED[2].to_bytes(), b"")),
            Some(pushed_frame(146, b"Player.GetOwnedGames#1", b"")),
            Some(message(8, "b")),
        ]
        .into()
    });
    let want = ["a", "gap", "read 8 5", "news", "b"];
    assert_eq!(pushes(&mut core).unwrap(), want);
    assert_eq!(pushes(&mut core).unwrap(), [""; 0]);
    assert!(!calls().contains(&"bad arguments"));
}

#[test]
fn messages_wait_until_friends_are_known() {
    let (_test, mut core) = signed_in();
    chat(|c| c.count = Some(-1));
    // One is there as soon as the link opens.
    chat(|c| c.frames = [None, Some(message(8, "a"))].into());
    assert_eq!(core.link_open(), Ok(true));
    chat(|c| c.frames.push_back(Some(message(8, "b"))));
    assert_eq!(pushes(&mut core).unwrap(), [""; 0]);
    chat(|c| assert_eq!(c.frames.len(), 1));
    // The host is told again, because the core will not do it.
    let mut hints = 0;
    let hint = &mut |e| hints += u32::from(matches!(e, CoreEvent::LinkMessage));
    core.step(hint).unwrap();
    assert_eq!(hints, 1);
    chat(|c| c.count = None);
    assert_eq!(pushes(&mut core).unwrap(), ["gap", "a", "b"]);
    core.step(&mut |_| panic!("nothing waits")).unwrap();
}

#[test]
fn at_most_64_messages_per_step() {
    let (_test, mut core) = linked();
    chat(|c| c.frames = (0..65).map(|n| Some(message(8, &n.to_string()))).collect());
    let seen = pushes(&mut core).unwrap();
    assert_eq!((seen.len(), seen[63].as_str()), (64, "63"));
    assert_eq!(chat(|c| c.pops), 64);
    let mut hints = 0;
    let hint = &mut |e| hints += u32::from(matches!(e, CoreEvent::LinkMessage));
    core.step(hint).unwrap();
    assert_eq!(hints, 1);
    assert_eq!(pushes(&mut core).unwrap(), ["64"]);
    core.step(&mut |_| panic!("nothing waits")).unwrap();
}

#[test]
fn a_buffer_may_be_full_but_not_changed() {
    // Exactly full.
    let (_test, mut core) = linked();
    let empty = message(8, "").len();
    let fill = |len: usize| "x".repeat(len);
    // Two more bytes for the length of the text.
    let full = message(8, &fill(65_536 - empty - 2));
    assert_eq!(full.len(), 65_536);
    chat(|c| c.frames.push_back(Some(full)));
    assert_eq!(pushes(&mut core).unwrap()[0].len(), 65_536 - empty - 2);

    drop(core);
    for harm in [
        Harm::Frame,
        Harm::FrameKind,
        Harm::Handler,
        Harm::Pointer,
        Harm::Length,
        Harm::Grow,
        Harm::Put,
        Harm::NegativePut,
        Harm::Class,
    ] {
        let (_test, mut core) = linked();
        chat(|c| {
            c.harm = harm;
            c.frames.push_back(Some(message(8, "a")));
        });
        assert!(is_overrun(pushes(&mut core)), "{harm:?}");
        core.link_close();
        chat(|c| assert!(c.links.is_empty()));

        drop(core);
        let (_test, mut core) = signed_in();
        chat(|c| {
            c.harm = harm;
            c.frames.push_back(Some(message(8, "a")));
        });
        assert!(is_overrun(core.link_open()), "{harm:?}");
        assert!(matches!(core.link_open(), Ok(false)), "not half open");
    }
}

// ---- sending ----

#[test]
fn a_state_is_announced_as_one_frame() {
    let (_test, mut core) = signed_in();
    assert_eq!(core.announce(Shown::Online, true), Ok(false), "no link");
    assert_eq!(core.link_open(), Ok(true));
    calls();
    assert_eq!(core.announce(Shown::Nothing, true), Ok(false));
    world(|w| w.logon = 1);
    assert_eq!(core.announce(Shown::Online, true), Ok(false));
    world(|w| w.logon = 4);
    assert!(!calls().contains(&"send frame"));
    assert_eq!(core.announce(Shown::Invisible, true), Ok(true));
    assert_eq!(core.announce(Shown::Away, false), Ok(true));
    let head = b"\xCC\x02\x00\x80\0\0\0\0";
    let want = [
        (
            LINK,
            [&head[..], b"\x08\x07\x28\x00\x38\x01\x40\x00"].concat(),
        ),
        (
            LINK,
            [&head[..], b"\x08\x03\x28\x00\x38\x00\x40\x01"].concat(),
        ),
    ];
    chat(|c| assert_eq!(c.sent_frames, want));
}

#[test]
fn shut_gates_send_nothing() {
    for (state, text) in [(false, false), (true, false), (false, true)] {
        let (_test, mut core) = signed_in();
        core.social.open_gates(true, state, text);
        let can = [(state, MAY_ANNOUNCE), (text, MAY_SAY)];
        let can = can.iter().map(|&(open, bit)| u8::from(open) * bit).sum();
        assert_eq!(core.social_can(), can);
        assert_eq!(core.link_open(), Ok(true));
        assert_eq!(core.announce(Shown::Online, true), Ok(state));
        assert_eq!(core.ask(say(8, b"Hi")).unwrap().is_some(), text);
        assert_eq!(core.mark_read(8, 256), Ok(()));
        // Reading needs only the first gate.
        assert!(core.ask(Ask::Sessions).unwrap().is_some());
        chat(|c| {
            assert_eq!(c.sent_frames.len(), usize::from(state));
            assert_eq!(c.notified.len(), usize::from(text));
            assert_eq!(c.asked.len(), 1 + usize::from(text));
        });
    }

    let (_test, mut core) = signed_in();
    core.social.open_gates(false, true, true);
    calls();
    assert_eq!(core.social_can(), 0);
    nothing_of_the_chat_works(&mut core);
    assert!(calls().iter().all(|&call| call == "logon state"));
}

#[test]
fn a_text_goes_out_once_and_only_to_a_friend() {
    let (_test, mut core) = linked();
    for (friend, text) in [
        (7, &b"Hi"[..]),
        (9, b"Hi"),
        (0, b"Hi"),
        (8, b""),
        (8, b"a\0"),
        (8, b"\xFF"),
        (8, &[b'a'; 2_001]),
    ] {
        assert!(core.ask(say(friend, text)).unwrap().is_none());
    }
    world(|w| w.logon = 1);
    assert!(core.ask(say(8, b"Hi")).unwrap().is_none());
    world(|w| w.logon = 4);
    chat(|c| assert!(c.asked.is_empty()));

    let ticket = core.ask(say(8, b"Hi")).unwrap().unwrap();
    for _ in 0..3 {
        assert!(core.answer(&ticket).unwrap().is_none());
    }
    core.social.age(Duration::from_secs(31));
    assert!(matches!(core.answer(&ticket), Ok(Some(Reply::Lost))));
    // Also the second time.
    assert!(matches!(core.answer(&ticket), Ok(Some(Reply::Lost))));
    chat(|c| {
        assert_eq!(c.released, [CALL]);
        assert_eq!(c.asked.len(), 1);
        let (name, body) = &c.asked[0];
        assert_eq!(name, "FriendMessages.SendMessage#1");
        let id = body.strip_prefix(HI).unwrap();
        assert!(id.len() == 16 && id.iter().all(|b| b"0123456789abcdef".contains(b)));
        c.next_call = 0;
    });
    assert!(core.ask(say(8, b"Hi")).unwrap().is_none(), "not accepted");
}

#[test]
fn marks_as_read() {
    let (_test, mut core) = linked();
    core.mark_read(9, 256).unwrap();
    core.mark_read(0, 256).unwrap();
    world(|w| w.logon = 1);
    core.mark_read(8, 256).unwrap();
    world(|w| w.logon = 4);
    chat(|c| assert!(c.notified.is_empty()));
    core.mark_read(8, 256).unwrap();
    let want = (
        "FriendMessages.AckMessage#1".to_owned(),
        b"\x09\x08\0\0\0\x01\0\x10\x01\x10\x80\x02".to_vec(),
    );
    chat(|c| assert_eq!(c.notified, [want]));
}

// ---- answers ----

fn answered(core: &mut SteamCore, ask: Ask, answer: Prepared) -> Result<Reply, CoreError> {
    let ticket = core.ask(ask)?.unwrap();
    assert!(core.answer(&ticket)?.is_none());
    chat(|c| c.answers.insert(ticket.0, answer));
    let reply = core.answer(&ticket)?.unwrap();
    // The core has nothing left of it.
    chat(|c| assert!(c.released.contains(&ticket.0)));
    Ok(reply)
}

fn good(body: Vec<u8>) -> Prepared {
    Prepared {
        result: Some(1),
        body,
        ..Prepared::default()
    }
}

#[test]
fn chats_with_unread_messages() {
    let (_test, mut core) = signed_in();
    let session = |friend: u64, unread: u64| {
        body(|m| {
            put_int(m, 1, friend);
            put_int(m, 4, unread);
        })
    };
    let answer = body(|m| {
        put_bytes(m, 1, &session(8, 3));
        put_bytes(m, 1, &session(7, 4)); // a stranger
    });
    let sessions = |reply| match reply {
        Ok(Reply::Sessions(list)) => list,
        _ => panic!("another answer"),
    };
    let list = sessions(answered(&mut core, Ask::Sessions, good(answer.clone())));
    let want = Session {
        friend: 8,
        unread: 3,
    };
    assert!(list == [want]);
    chat(|c| {
        let name = "FriendMessages.GetActiveMessageSessions#1".to_owned();
        assert_eq!(c.asked, [(name, vec![0x10, 1])]);
    });
    // An empty answer has no bytes at all.
    assert!(sessions(answered(&mut core, Ask::Sessions, good(vec![]))).is_empty());

    // Without a friends list everybody would be a stranger.
    drop(core);
    let (_test, mut core) = signed_in();
    chat(|c| c.count = Some(-1));
    let ticket = core.ask(Ask::Sessions).unwrap().unwrap();
    chat(|c| c.answers.insert(ticket.0, good(answer)));
    assert!(core.answer(&ticket).unwrap().is_none());
    chat(|c| c.count = None);
    assert_eq!(sessions(core.answer(&ticket).map(Option::unwrap)).len(), 1);
}

#[test]
fn a_page_of_a_chat() {
    let (_test, mut core) = signed_in();
    let line = |from: u64, time: u64| {
        body(|m| {
            put_int(m, 1, from);
            put_int(m, 2, time);
            put_bytes(m, 3, b"x");
        })
    };
    let answer = body(|m| {
        put_bytes(m, 1, &line(7, 20));
        put_bytes(m, 1, &line(8, 10));
        put_int(m, 4, 1);
    });
    let ask = Ask::History {
        friend: 8,
        before: Some((256, 3)),
    };
    let Ok(Reply::History { lines, more }) = answered(&mut core, ask, good(answer)) else {
        panic!("another answer");
    };
    let seen: Vec<_> = lines.iter().map(|l| (l.time, l.from_me)).collect();
    assert!(more && seen == [(10, false), (20, true)]);
    assert!(lines.iter().all(|line| line.kind == LineKind::Text));
    chat(|c| {
        assert_eq!(c.asked[0].0, "FriendMessages.GetRecentMessages#1");
        assert!(c.asked[0].1.ends_with(b"\x18\x32\x40\x80\x02\x48\x03"));
    });
}

#[test]
fn what_becomes_of_a_text() {
    let (_test, mut core) = signed_in();
    let answer = body(|m| {
        put_bytes(m, 1, b"[b]a[/b]");
        put_int(m, 2, 256);
        put_int(m, 3, 2);
        put_bytes(m, 4, b"a");
    });
    let Ok(Reply::Said {
        time,
        ordinal,
        text,
    }) = answered(&mut core, say(8, b"Hi"), good(answer))
    else {
        panic!("another answer");
    };
    assert_eq!((time, ordinal), (256, 2));
    assert_eq!(text.unwrap().as_bytes(), b"a");
    // Nobody knows whether these have arrived.
    for code in [2, 3, 16] {
        let unknown = Prepared {
            result: Some(code),
            ..Prepared::default()
        };
        let reply = answered(&mut core, say(8, b"Hi"), unknown);
        assert!(matches!(reply, Ok(Reply::Lost)), "{code}");
    }
    for code in [15, 84, 0, -1] {
        let refused = Prepared {
            result: Some(code),
            ..Prepared::default()
        };
        let reply = answered(&mut core, say(8, b"Hi"), refused);
        assert!(matches!(reply, Ok(Reply::Failed { code: c }) if c == code));
    }
}

#[test]
fn answers_that_cannot_be_used() {
    let (_test, mut core) = signed_in();
    let bad = || {
        [
            good(b"\xFF".to_vec()),
            Prepared {
                size: Some(1024 * 1024 + 1),
                ..good(vec![])
            },
            Prepared {
                withheld: true,
                ..good(vec![1])
            },
        ]
    };
    for answer in bad() {
        let reply = answered(&mut core, Ask::Sessions, answer);
        assert!(matches!(reply, Ok(Reply::Failed { code: 2 })));
    }
    // The server has taken the text, so "failed" would be wrong.
    for answer in bad() {
        let reply = answered(&mut core, say(8, b"Hi"), answer);
        assert!(matches!(reply, Ok(Reply::Lost)));
    }
    let largest = Prepared {
        size: Some(1024 * 1024),
        ..good(vec![])
    };
    assert!(answered(&mut core, Ask::Sessions, largest).is_ok_and(
        // Zeros are no message.
        |reply| matches!(reply, Reply::Failed { code: 2 })
    ));
    drop(core);
    for harm in [Harm::Size, Harm::Result, Harm::Data] {
        let (_test, mut core) = signed_in();
        let ticket = core.ask(Ask::Sessions).unwrap().unwrap();
        chat(|c| {
            c.answers.insert(ticket.0, good(vec![0x10, 1]));
            c.harm = harm;
        });
        assert!(is_overrun(core.answer(&ticket)), "{harm:?}");
    }
}

#[test]
fn four_requests_at_a_time() {
    let (_test, mut core) = signed_in();
    let mut tickets: Vec<_> = (0..4)
        .map(|_| core.ask(Ask::Sessions).unwrap().unwrap())
        .collect();
    assert!(core.ask(say(8, b"Hi")).unwrap().is_none());
    core.forget(tickets.remove(1));
    chat(|c| assert_eq!(c.released, [CALL + 1]));
    let last = core.ask(say(8, b"Hi")).unwrap().unwrap();
    // The others still find their own answers.
    chat(|c| c.answers.insert(last.0, good(vec![])));
    assert!(core.answer(&tickets[2]).unwrap().is_none());
    assert!(matches!(core.answer(&last), Ok(Some(Reply::Said { .. }))));
}

#[cfg(feature = "attended")]
#[test]
fn a_live_test_reads_no_message_that_it_does_not_need() {
    use crate::SocialProbe;
    let (_test, mut core) = signed_in();
    chat(|c| {
        c.friends.push((steam_id(10), 1));
        c.states.insert(steam_id(7), 3);
    });
    core.social_test(SocialTest::Link);
    assert!(core.social_probe().first_was_5501.is_none());
    assert_eq!(core.friends(&mut Vec::new()), Ok(Some(())));
    chat(|c| c.frames.push_back(Some(5501u32.to_le_bytes().to_vec())));
    assert_eq!(core.link_open(), Ok(true));
    chat(|c| c.frames = [Some(message(8, "private")), Some(message(8, "b"))].into());
    assert_eq!(pushes(&mut core).unwrap(), [""; 0]);
    assert!(answered(&mut core, Ask::Sessions, good(vec![])).is_ok());
    let want = SocialProbe {
        other_relation: true,
        allocated: Some(true),
        others: vec![5501],
        first_was_5501: Some(true),
        pushed: vec![146],
        buffer_intact: Some(true),
        sessions_result: Some(1),
        sessions_read: Some(true),
        own_state: Some(3),
    };
    assert!(core.social_probe() == want);
    let refused = Prepared {
        result: Some(84),
        ..Prepared::default()
    };
    assert!(answered(&mut core, Ask::Sessions, refused).is_ok());
    chat(|c| {
        c.harm = Harm::Handler;
        c.frames.push_back(Some(vec![]));
    });
    assert!(is_overrun(pushes(&mut core)));
    let probe = core.social_probe();
    assert_eq!(probe.buffer_intact, Some(false));
    assert_eq!(
        (probe.sessions_result, probe.sessions_read),
        (Some(84), Some(false))
    );

    // With the gates for a chat, messages are read.
    drop(core);
    let (_test, mut core) = signed_in();
    core.social_test(SocialTest::Chat);
    assert_eq!(core.link_open(), Ok(true));
    chat(|c| c.frames.push_back(Some(message(8, "a"))));
    assert_eq!(pushes(&mut core).unwrap(), ["a"]);
}

#[test]
fn nothing_goes_out_after_the_log_off_has_begun() {
    let (_test, mut core) = signed_in();
    core.begin_log_off().unwrap();
    // The core can still say that it is signed in.
    assert!(matches!(core.link_open(), Ok(false)));
    assert!(matches!(core.ask(say(8, b"Hi")), Ok(None)));
    assert!(matches!(core.announce(Shown::Online, true), Ok(false)));
}
