//! Messages between the host and the web program. No message carries an address, a title or a
//! secret.
//!
//! The frames are those of the window, the messages are not. Who is at the other end shows in the
//! first message of the host: the two greetings have different lengths.

use std::fmt;
use std::io::{self, Read, Write};
use std::ops::RangeInclusive;

use crate::play::{decode_page, encode_page, PAGE_BODY, TO_WEB_LICENCE};
use crate::social::silent_enum;
use crate::wire::{read_message, write_message, Fields, Frame};
use crate::{LicencePage, ReadError, Show};

silent_enum!(WebState {
    Closed = 0,
    Starting = 1,
    Open = 2,
    /// A payment page is open.
    Payment = 3,
    Failed = 4,
});

silent_enum!(
    /// Why there is no web view.
    WebWhy {
        None = 0,
        /// Windows lacks the WebView2 runtime.
        NoRuntime = 1,
        Create = 2,
        Crashed = 3,
        Protocol = 4,
        /// The folder of the last view could not be deleted.
        Disk = 5,
    }
);

impl WebWhy {
    /// For the log.
    pub const fn code(self) -> &'static str {
        match self {
            WebWhy::None => "none",
            WebWhy::NoRuntime => "no-runtime",
            WebWhy::Create => "create",
            WebWhy::Crashed => "crashed",
            WebWhy::Protocol => "protocol",
            WebWhy::Disk => "disk",
        }
    }
}

silent_enum!(
    /// The address is made from it in the web program only.
    Page {
        Store = 1,
        /// With the id of an app.
        StoreApp = 2,
        Cart = 3,
        Community = 4,
        /// With the id of a friend.
        Profile = 5,
        Market = 6,
        /// With the id of an app, or 0.
        Workshop = 7,
        Chat = 8,
        Requests = 9,
        News = 10,
        Support = 11,
        Inventory = 12,
    }
);

/// A page and its id as they stand in a message. `None` if they do not fit together.
pub(crate) fn read_page(f: &mut Fields) -> Option<(Page, u32)> {
    let page = Page::from_u8(f.u8()?)?;
    let id = f.u32()?;
    let good = match page {
        Page::StoreApp | Page::Profile => id != 0,
        Page::Workshop => true,
        _ => id == 0,
    };
    good.then_some((page, id))
}

/// Host to web program.
#[derive(PartialEq)]
pub enum ToWeb {
    Hello {
        proto: u16,
        build: u64,
        mock: bool,
        /// Use the folder that stays.
        keep: bool,
    },
    Open {
        page: Page,
        id: u32,
    },
    Focus,
    Bye,
    Licence(LicencePage),
}

/// Web program to host.
#[derive(PartialEq)]
pub enum FromWeb {
    Hello {
        proto: u16,
        build: u64,
    },
    /// `Open`, `Payment` or `Failed`.
    State {
        state: WebState,
        why: WebWhy,
    },
    /// The window of hushwisp should open this. Only friends or a game.
    Page(Show),
    /// The page of the licence that the host has asked for last is open. With its app.
    Licence(u32),
}

/// The variant name only, as for the messages of the window.
impl fmt::Debug for ToWeb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ToWeb::Hello { .. } => "Hello",
            ToWeb::Open { .. } => "Open",
            ToWeb::Focus => "Focus",
            ToWeb::Bye => "Bye",
            ToWeb::Licence(_) => "Licence",
        })
    }
}

impl fmt::Debug for FromWeb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FromWeb::Hello { .. } => "Hello",
            FromWeb::State { .. } => "State",
            FromWeb::Page(_) => "Page",
            FromWeb::Licence(_) => "Licence",
        })
    }
}

const TO_HELLO: u8 = 0x01;
const TO_OPEN: u8 = 0x02;
const TO_FOCUS: u8 = 0x03;
const TO_BYE: u8 = 0x04;
const FROM_HELLO: u8 = 0x81;
const FROM_STATE: u8 = 0x82;
const FROM_PAGE: u8 = 0x83;
const FROM_LICENCE: u8 = 0x84;

/// `InvalidInput` for a message that breaks a limit of the format. Nothing is written then.
pub fn write_to_web<W: Write>(w: &mut W, m: &ToWeb) -> io::Result<()> {
    write_message(w, |f| encode_to(f, m), to_body_len, decode_to)
}

/// `InvalidInput` for a message that breaks a limit of the format. Nothing is written then.
pub fn write_from_web<W: Write>(w: &mut W, m: &FromWeb) -> io::Result<()> {
    write_message(w, |f| encode_from(f, m), from_body_len, decode_from)
}

/// For the web program. `Ok(None)` only on EOF at a frame boundary.
pub fn read_to_web<R: Read>(r: &mut R) -> Result<Option<ToWeb>, ReadError> {
    read_message(r, to_body_len, decode_to)
}

/// For the host. `Ok(None)` only on EOF at a frame boundary.
pub fn read_from_web<R: Read>(r: &mut R) -> Result<Option<FromWeb>, ReadError> {
    read_message(r, from_body_len, decode_from)
}

fn to_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        TO_HELLO => Some(12..=12),
        TO_OPEN => Some(5..=5),
        TO_FOCUS | TO_BYE => Some(0..=0),
        TO_WEB_LICENCE => Some(PAGE_BODY),
        _ => None,
    }
}

fn from_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        FROM_HELLO => Some(10..=10),
        FROM_STATE => Some(2..=2),
        FROM_PAGE => Some(5..=5),
        FROM_LICENCE => Some(4..=4),
        _ => None,
    }
}

fn encode_to(f: &mut Frame, m: &ToWeb) -> Option<()> {
    match m {
        ToWeb::Hello {
            proto,
            build,
            mock,
            keep,
        } => {
            f.kind(TO_HELLO);
            f.put(&proto.to_le_bytes())?;
            f.put(&build.to_le_bytes())?;
            f.put(&[*mock as u8, *keep as u8])
        }
        ToWeb::Open { page, id } => {
            f.kind(TO_OPEN);
            f.put_pair((*page as u8, *id))
        }
        ToWeb::Focus => f.kind(TO_FOCUS),
        ToWeb::Bye => f.kind(TO_BYE),
        ToWeb::Licence(page) => encode_page(f, page),
    }
}

fn encode_from(f: &mut Frame, m: &FromWeb) -> Option<()> {
    match m {
        FromWeb::Hello { proto, build } => {
            f.kind(FROM_HELLO);
            f.put(&proto.to_le_bytes())?;
            f.put(&build.to_le_bytes())
        }
        FromWeb::State { state, why } => {
            f.kind(FROM_STATE);
            f.put(&[*state as u8, *why as u8])
        }
        FromWeb::Page(show) => {
            f.kind(FROM_PAGE);
            f.put_pair(show.parts())
        }
        FromWeb::Licence(app) => {
            f.kind(FROM_LICENCE);
            f.put(&app.to_le_bytes())
        }
    }
}

fn decode_to(kind: u8, body: &[u8]) -> Option<ToWeb> {
    let mut f = Fields(body);
    let msg = match kind {
        TO_HELLO => ToWeb::Hello {
            proto: f.u16()?,
            build: f.u64()?,
            mock: f.bool()?,
            keep: f.bool()?,
        },
        TO_OPEN => {
            let (page, id) = read_page(&mut f)?;
            ToWeb::Open { page, id }
        }
        TO_FOCUS => ToWeb::Focus,
        TO_BYE => ToWeb::Bye,
        TO_WEB_LICENCE => return decode_page(body).map(ToWeb::Licence),
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}

fn decode_from(kind: u8, body: &[u8]) -> Option<FromWeb> {
    let mut f = Fields(body);
    let msg = match kind {
        FROM_HELLO => FromWeb::Hello {
            proto: f.u16()?,
            build: f.u64()?,
        },
        FROM_STATE => FromWeb::State {
            state: match WebState::from_u8(f.u8()?)? {
                // Only the host knows these two.
                WebState::Closed | WebState::Starting => return None,
                state => state,
            },
            why: WebWhy::from_u8(f.u8()?)?,
        },
        FROM_PAGE => FromWeb::Page(match Show::read(&mut f)? {
            show @ (Show::Friends | Show::Game(_)) => show,
            _ => return None,
        }),
        FROM_LICENCE => FromWeb::Licence(f.u32().filter(|app| *app != 0)?),
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}
