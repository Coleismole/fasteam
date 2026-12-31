//! Friends and chat: what the core offers for them and what this build of ours may do with it.
//!
//! The shared connection has no list of allowed messages: whoever can send freely on it can trade,
//! buy and rename in the user's name. So nothing here takes bytes or the name of a method.

use crate::content::{of, Method};
use crate::pe::Image;
use crate::real::Obj;
use crate::CoreError;
use fasteam_ipc::{Line, Secret, SocialReach, Trust, MAY_ANNOUNCE, MAY_SAY};
use windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED;

// What a live test has shown to work. While one of these is false, the real core refuses what
// needs it. The mock does not care.
/// The connection on which messages arrive.
const PROVEN_LINK: bool = false;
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
pub struct Ticket(pub(crate) u64);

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

/// The part of the real core that belongs to friends and chat.
pub(crate) struct Social {
    /// Every method of `FRIENDS` has the form that we know.
    friends: bool,
    /// The same for `LINK` and `REQUESTS`, on a build that we have run ourselves.
    chat: bool,
    gates: Gates,
}

impl Social {
    /// `interface` returns the object at a slot of the engine, and is only asked for what this
    /// build may use.
    ///
    /// # Safety
    /// As for `Library::new`, for the objects that `interface` returns.
    pub unsafe fn new(image: &Image, trust: Trust, interface: &dyn Fn(usize) -> Obj) -> Self {
        let complete = |slot: usize, class: &str, wanted: &[Method]| {
            // SAFETY: by the contract above.
            let methods = unsafe { image.methods_of(interface(slot), class) };
            wanted
                .iter()
                // SAFETY: the methods are those of this image.
                .all(|method| unsafe { method.find(image, &methods) }.is_some())
        };
        let friends = complete(GET_FRIENDS_IFACE, FRIENDS_CLASS, &FRIENDS);
        let chat = friends
            && trust == Trust::Tested
            && complete(GET_LINK_IFACE, LINK_CLASS, &LINK)
            && complete(GET_REQUESTS_IFACE, REQUESTS_CLASS, &REQUESTS);
        Self {
            friends,
            chat,
            gates: Gates {
                link: PROVEN_LINK,
                state: PROVEN_STATE,
                chat: PROVEN_CHAT,
            },
        }
    }

    pub fn reach(&self) -> SocialReach {
        match self.friends {
            true if self.chat && self.gates.link => SocialReach::Full,
            true => SocialReach::Read,
            false => SocialReach::None,
        }
    }

    /// `MAY_ANNOUNCE` and `MAY_SAY`.
    pub fn can(&self) -> u8 {
        if self.reach() != SocialReach::Full {
            return 0;
        }
        let bit = |open: bool, bit: u8| if open { bit } else { 0 };
        bit(self.gates.state, MAY_ANNOUNCE) | bit(self.gates.chat, MAY_SAY)
    }

    #[cfg(test)]
    pub fn open_link(&mut self) {
        self.gates.link = true;
    }

    #[cfg(feature = "attended")]
    pub fn open_for_test(&mut self, test: SocialTest) {
        self.gates = Gates {
            link: true,
            state: test != SocialTest::Link,
            chat: test == SocialTest::Chat,
        };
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
    fn all_gates_are_shut() {
        // Each is opened in a commit of its own, after its live test.
        assert_eq!([PROVEN_LINK, PROVEN_STATE, PROVEN_CHAT], [false; 3]);
    }

    #[test]
    fn reach_and_can_follow_methods_and_gates() {
        let check = |friends, chat, gates: [bool; 3], reach, can| {
            let [link, state, say] = gates;
            let social = Social {
                friends,
                chat,
                gates: Gates {
                    link,
                    state,
                    chat: say,
                },
            };
            assert!(social.reach() == reach);
            assert_eq!(social.can(), can);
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
}
