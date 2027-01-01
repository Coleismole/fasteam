use std::fmt;

use crate::{
    Act, AppInfo, Downloads, Folder, Line, Link, Look, Own, Page, Pc, PlayMsg, PlayOrder, SayWhy,
    Secret, Show, Social, Update, UpdateAct, UpdateChoice, Watch, Why,
};

/// A byte-sized enum with a fixed log code per variant.
macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal => $code:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant = $value),+
        }

        impl $name {
            pub const fn code(self) -> &'static str {
                match self {
                    $(Self::$variant => $code),+
                }
            }

            pub const fn from_u8(v: u8) -> Option<Self> {
                match v {
                    $($value => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
pub(crate) use wire_enum;

wire_enum!(CoreState {
    Starting = 0 => "starting",
    Ready = 1 => "ready",
    Stopping = 2 => "stopping",
    Parked = 3 => "parked",
});

wire_enum!(
    /// Why the core is not loaded. `None` unless the state is `Parked`.
    ParkReason {
        None = 0 => "none",
        StockSteam = 1 => "stock-steam",
        NoInstall = 2 => "no-install",
        Refused = 3 => "refused",
        Failed = 4 => "failed",
        Busy = 5 => "busy",
        // The user has not read the first page yet. Nothing of Steam was loaded.
        Welcome = 6 => "welcome",
    }
);

wire_enum!(
    /// How well this build of the Steam core is known.
    Trust {
        Unknown = 0 => "unknown",
        Tested = 1 => "tested",
        Compatible = 2 => "compatible",
    }
);

wire_enum!(Logon {
    Out = 0 => "out",
    Connecting = 1 => "connecting",
    In = 2 => "in",
    Leaving = 3 => "leaving",
});

wire_enum!(
    /// Why the host did not do what the window asked.
    Denial {
        GamesRunning = 0 => "games-running",
        NotNow = 1 => "not-now",
        // A game is being uninstalled.
        Busy = 2 => "busy",
        // A payment page is open.
        Payment = 3 => "payment",
        // A save is on its way to the cloud, or a start is being stopped.
        Saving = 4 => "saving",
    }
);

wire_enum!(ByeReason {
    Quit = 0 => "quit",
    Restarting = 1 => "restarting",
    // Only this window ends. The host opens a new one.
    Refresh = 2 => "refresh",
});

wire_enum!(
    /// Where the sign-in stands.
    Stage {
        Unknown = 0 => "unknown",
        Out = 1 => "out",
        Working = 2 => "working",
        Qr = 3 => "qr",
        Guard = 4 => "guard",
        Connecting = 5 => "connecting",
        In = 6 => "in",
        // There is a saved sign-in, but only the user may try it again.
        Held = 7 => "held",
        Leaving = 8 => "leaving",
    }
);

wire_enum!(
    /// Why the last sign-in did not work.
    Note {
        None = 0 => "none",
        BadPassword = 1 => "bad-password",
        BadCode = 2 => "bad-code",
        Expired = 3 => "expired",
        Declined = 4 => "declined",
        Limited = 5 => "limited",
        ServiceDown = 6 => "service-down",
        NoNetwork = 7 => "no-network",
        Tls = 8 => "tls",
        Agreement = 9 => "agreement",
        UnsupportedGuard = 10 => "unsupported-guard",
        BadAnswer = 11 => "bad-answer",
        Disabled = 12 => "disabled",
        SavedInvalid = 13 => "saved-invalid",
        NotStored = 14 => "not-stored",
        UsedElsewhere = 15 => "used-elsewhere",
        Interrupted = 16 => "interrupted",
        Rejected = 17 => "rejected",
        NotSupported = 18 => "not-supported",
        Other = 19 => "other",
        // The user signed out, but the saved sign-in is still on the disk.
        NotRemoved = 20 => "not-removed",
        // A new sign-in could not be saved, so the one from before is still there.
        OldKept = 21 => "old-kept",
    }
);

wire_enum!(
    /// Valve's numbers for the two kinds of codes.
    CodeKind {
        Email = 2 => "email",
        App = 3 => "app",
    }
);

wire_enum!(
    /// Why there is no game list.
    LibGap {
        SignedOut = 0 => "signed-out",
        Reading = 1 => "reading",
        Unavailable = 2 => "unavailable",
    }
);

wire_enum!(Kind {
    Game = 0 => "game",
    Demo = 1 => "demo",
    Beta = 2 => "beta",
    Application = 3 => "application",
    Tool = 4 => "tool",
});

// Ways to confirm a sign-in, as bits of `AuthView::ways`.
pub const WAY_EMAIL_CODE: u8 = 1;
pub const WAY_APP_CODE: u8 = 2;
pub const WAY_PHONE: u8 = 4;
pub const WAY_EMAIL_LINK: u8 = 8;

impl ParkReason {
    /// Reverse of `code`, for the `--parked` argument.
    pub fn from_code(s: &str) -> Option<Self> {
        (0..=u8::MAX)
            .map_while(Self::from_u8)
            .find(|reason| reason.code() == s)
    }
}

/// Everything the window shows about the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub state: CoreState,
    pub park: ParkReason,
    pub detail: u16,
    pub trust: Trust,
    pub logon: Logon,
    pub games: u16,
}

impl Snapshot {
    pub const START: Snapshot = Snapshot {
        state: CoreState::Starting,
        park: ParkReason::None,
        detail: 0,
        trust: Trust::Unknown,
        logon: Logon::Out,
        games: 0,
    };

    pub fn to_bytes(self) -> [u8; 8] {
        let detail = self.detail.to_le_bytes();
        let games = self.games.to_le_bytes();
        [
            self.state as u8,
            self.park as u8,
            detail[0],
            detail[1],
            self.trust as u8,
            self.logon as u8,
            games[0],
            games[1],
        ]
    }

    pub fn from_bytes(b: [u8; 8]) -> Option<Self> {
        Some(Snapshot {
            state: CoreState::from_u8(b[0])?,
            park: ParkReason::from_u8(b[1])?,
            detail: u16::from_le_bytes([b[2], b[3]]),
            trust: Trust::from_u8(b[4])?,
            logon: Logon::from_u8(b[5])?,
            games: u16::from_le_bytes([b[6], b[7]]),
        })
    }
}

/// Everything the window shows about the sign-in.
#[derive(Clone, PartialEq)]
pub struct AuthView {
    /// 0 if no attempt is meant.
    pub attempt: u32,
    pub stage: Stage,
    pub note: Note,
    /// EResult, HTTP status or OS error, 0 if none.
    pub code: i32,
    pub ways: u8,
    /// The phone has opened the request.
    pub seen: bool,
    /// Days left of the saved sign-in, -1 unknown.
    pub expires_days: i16,
    /// Only in `Qr`.
    pub url: String,
    /// E-mail domain.
    pub hint: String,
    /// Only in `In`.
    pub account: String,
}

/// The address, the hint and the account are nobody's business.
impl fmt::Debug for AuthView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthView")
            .field("stage", &self.stage)
            .field("note", &self.note)
            .finish_non_exhaustive()
    }
}

/// Host to window.
#[derive(PartialEq)]
pub enum HostMsg {
    Hello {
        proto: u16,
        build: u64,
        mock: bool,
    },
    State(Snapshot),
    Focus,
    Denied(Denial),
    Bye(ByeReason),
    Auth(AuthView),
    /// Drops a half-received load.
    LibStart,
    /// Packed rows, see `rows`. The host normally sends them as part of a `LibraryLoad`.
    Rows(Vec<u8>),
    LibEnd {
        count: u32,
        unknown: u32,
        utc_offset_min: i16,
    },
    LibNone(LibGap),
    /// This and the next two are complete pictures, so losing or merging one does no harm.
    Downloads(Downloads),
    Folders(Vec<Folder>),
    App(AppInfo),
    /// New flags for the row of an app. They say nothing about the playtime.
    RowState {
        id: u32,
        flags: u8,
    },
    /// The answer to one `Change`. `Why::None` means accepted, not finished.
    Done {
        request: u32,
        app: u32,
        why: Why,
        code: u8,
    },
    /// This and `Unread` are complete pictures.
    Social(Social),
    /// Packed rows, see `friend_rows`. The host normally sends them as part of a `FriendList`.
    FriendRows {
        /// The `ROWS_` bits.
        flags: u8,
        rows: Secret,
    },
    /// One row, made by `pack_friend`. It takes the place of the row with the same id.
    Friend(Secret),
    /// Friends, and how many messages of each are unread.
    Unread(Vec<(u32, u16)>),
    /// Lines of one chat. `chat_load` makes them from lines of any length.
    Chat {
        friend: u32,
        /// The `CHAT_` bits.
        flags: u8,
        lines: Vec<Line>,
    },
    /// The answer to one `Say`.
    Said {
        request: u32,
        friend: u32,
        why: SayWhy,
        /// EResult, 0 if none.
        code: i32,
    },
    Show(Show),
    /// This and `Pc` are complete pictures.
    Update(Update),
    Pc(Pc),
    Play(PlayMsg),
}

/// Window to host.
#[derive(PartialEq)]
pub enum UiMsg {
    Hello {
        proto: u16,
        build: u64,
    },
    Resume,
    Quit,
    StartQr,
    StartPassword {
        account: String,
        password: Secret,
    },
    GuardCode {
        attempt: u32,
        kind: CodeKind,
        code: Secret,
    },
    CancelSignIn {
        attempt: u32,
    },
    SignOut,
    UseSaved,
    Watch(Watch),
    Change {
        request: u32,
        act: Act,
        /// 0 for `Pause`, `Resume` and `Limit`.
        app: u32,
        /// The folder index for `Install`, kbit/s for `Limit`, otherwise 0.
        arg: u32,
    },
    Look(Look),
    Own(Own),
    /// Only after a click or a key of the user, once for each.
    Say {
        request: u32,
        friend: u32,
        /// 1 to 2,000 bytes.
        text: Secret,
    },
    /// The user has seen the newest line of this chat.
    Seen {
        friend: u32,
    },
    /// Asks for lines before the oldest one.
    Older {
        friend: u32,
    },
    Web {
        page: Page,
        /// An app or a friend, 0 for a page that needs neither.
        id: u32,
    },
    /// Only brings the web window to the front. Loads nothing and starts nothing.
    WebFront,
    Update(UpdateAct),
    /// Never `Unset`.
    SetUpdates(UpdateChoice),
    /// Start with Windows.
    SetAutostart(bool),
    /// The user has read this text on the first page (`WELCOME`) and wants to begin. The choices
    /// on that page were sent before it.
    Accept {
        text: u8,
    },
    /// Looks for Steam again. The answer is a `Pc`.
    FindSteam,
    Open(Link),
    Play(PlayOrder),
}

/// The variant name only: messages carry sign-in data, the list of games and private
/// texts.
impl fmt::Debug for HostMsg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            HostMsg::Hello { .. } => "Hello",
            HostMsg::State(_) => "State",
            HostMsg::Focus => "Focus",
            HostMsg::Denied(_) => "Denied",
            HostMsg::Bye(_) => "Bye",
            HostMsg::Auth(_) => "Auth",
            HostMsg::LibStart => "LibStart",
            HostMsg::Rows(_) => "Rows",
            HostMsg::LibEnd { .. } => "LibEnd",
            HostMsg::LibNone(_) => "LibNone",
            HostMsg::Downloads(_) => "Downloads",
            HostMsg::Folders(_) => "Folders",
            HostMsg::App(_) => "App",
            HostMsg::RowState { .. } => "RowState",
            HostMsg::Done { .. } => "Done",
            HostMsg::Social(_) => "Social",
            HostMsg::FriendRows { .. } => "FriendRows",
            HostMsg::Friend(_) => "Friend",
            HostMsg::Unread(_) => "Unread",
            HostMsg::Chat { .. } => "Chat",
            HostMsg::Said { .. } => "Said",
            HostMsg::Show(_) => "Show",
            HostMsg::Update(_) => "Update",
            HostMsg::Pc(_) => "Pc",
            HostMsg::Play(msg) => return msg.fmt(f),
        })
    }
}

/// The variant name only, as for `HostMsg`.
impl fmt::Debug for UiMsg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UiMsg::Hello { .. } => "Hello",
            UiMsg::Resume => "Resume",
            UiMsg::Quit => "Quit",
            UiMsg::StartQr => "StartQr",
            UiMsg::StartPassword { .. } => "StartPassword",
            UiMsg::GuardCode { .. } => "GuardCode",
            UiMsg::CancelSignIn { .. } => "CancelSignIn",
            UiMsg::SignOut => "SignOut",
            UiMsg::UseSaved => "UseSaved",
            UiMsg::Watch(_) => "Watch",
            UiMsg::Change { .. } => "Change",
            UiMsg::Look(_) => "Look",
            UiMsg::Own(_) => "Own",
            UiMsg::Say { .. } => "Say",
            UiMsg::Seen { .. } => "Seen",
            UiMsg::Older { .. } => "Older",
            UiMsg::Web { .. } => "Web",
            UiMsg::WebFront => "WebFront",
            UiMsg::Update(_) => "Update",
            UiMsg::SetUpdates(_) => "SetUpdates",
            UiMsg::SetAutostart(_) => "SetAutostart",
            UiMsg::Accept { .. } => "Accept",
            UiMsg::FindSteam => "FindSteam",
            UiMsg::Open(_) => "Open",
            UiMsg::Play(order) => return order.fmt(f),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn park_reason_codes_are_reversible() {
        let codes = [
            "none",
            "stock-steam",
            "no-install",
            "refused",
            "failed",
            "busy",
            "welcome",
        ];
        for (value, code) in codes.iter().enumerate() {
            let reason = ParkReason::from_u8(value as u8).unwrap();
            assert_eq!(reason.code(), *code);
            assert_eq!(ParkReason::from_code(code), Some(reason));
        }
        assert_eq!(ParkReason::from_u8(codes.len() as u8), None);
        for bad in ["", "None", "stock_steam", "busy "] {
            assert_eq!(ParkReason::from_code(bad), None);
        }
    }
}
