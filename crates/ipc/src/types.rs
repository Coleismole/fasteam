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
});

wire_enum!(
    /// Why the host did not do what the window asked.
    Denial {
        GamesRunning = 0 => "games-running",
        NotNow = 1 => "not-now",
    }
);

wire_enum!(ByeReason {
    Quit = 0 => "quit",
    Restarting = 1 => "restarting",
});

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

/// Host to window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMsg {
    Hello { proto: u16, build: u64, mock: bool },
    State(Snapshot),
    Focus,
    Denied(Denial),
    Bye(ByeReason),
}

/// Window to host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiMsg {
    Hello { proto: u16, build: u64 },
    Resume,
    Quit,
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
