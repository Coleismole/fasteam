//! Updates of hushwisp itself, the first page, and what the window has to know about this PC.

use crate::types::wire_enum;
use crate::wire::Fields;

/// Number of the text about the risk that the first page shows. A new number is used only if the
/// risk itself changes, because everybody is asked again then.
pub const WELCOME: u8 = 1;

/// Like 0.6.0. All zero if none is meant.
pub type Release = [u16; 3];

wire_enum!(UpdateState {
    // This build has no keys, so the window shows nothing about updates.
    Off = 0 => "off",
    Idle = 1 => "idle",
    Looking = 2 => "looking",
    Found = 3 => "found",
    Loading = 4 => "loading",
    // The setup runs. It asks us to quit.
    Starting = 5 => "starting",
    Failed = 6 => "failed",
});

wire_enum!(
    /// Why an update was not found, not installed or not begun.
    UpdateWhy {
        None = 0 => "none",
        Net = 1 => "net",
        // There is no text about a new version, or this version does not understand it.
        NoText = 2 => "no-text",
        Signature = 3 => "signature",
        Size = 4 => "size",
        // A file could not be written, or the setup failed before it had changed anything.
        Disk = 5 => "disk",
        // Windows did not let the setup or the new version run, or could not check a signature.
        Blocked = 6 => "blocked",
        NotClosed = 7 => "not-closed",
        GameRuns = 8 => "game-runs",
        // A sign-in, an order about a game or another setup is on its way.
        Busy = 9 => "busy",
        Payment = 10 => "payment",
        // `Update::version` did not start, so the version from before was put back.
        WentBack = 11 => "went-back",
        // This copy cannot replace itself, for example one from the zip.
        NotInstalled = 12 => "not-installed",
        // hushwisp runs with admin rights.
        Rights = 13 => "rights",
        // Signed by a key that this version does not know.
        Key = 14 => "key",
        CoreStuck = 15 => "core-stuck",
    }
);

wire_enum!(
    /// What the user has chosen. Without a choice there is no request.
    UpdateChoice {
        Unset = 0 => "unset",
        Off = 1 => "off",
        Daily = 2 => "daily",
    }
);

/// A complete picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    pub state: UpdateState,
    /// With `Found` it says why a click on Update did not or will not work.
    pub why: UpdateWhy,
    /// The new version, or the one that went back.
    pub version: Release,
    /// Like `2027-02-01`. Zeros if there is none.
    pub date: [u8; 10],
    /// Bytes to load.
    pub size: u32,
    /// Loaded so far, 0 to 100.
    pub percent: u8,
    pub choice: UpdateChoice,
    /// Unix time of the last try, 0 for never.
    pub last_look: u64,
}

impl Update {
    pub const OFF: Update = Update {
        state: UpdateState::Off,
        why: UpdateWhy::None,
        version: [0; 3],
        date: [0; 10],
        size: 0,
        percent: 0,
        choice: UpdateChoice::Unset,
        last_look: 0,
    };

    pub(crate) fn to_bytes(self) -> [u8; UPDATE] {
        let mut out = [0; UPDATE];
        out[..2].copy_from_slice(&[self.state as u8, self.why as u8]);
        out[2..8].copy_from_slice(&release_bytes(self.version));
        out[8..18].copy_from_slice(&self.date);
        out[18..22].copy_from_slice(&self.size.to_le_bytes());
        out[22..24].copy_from_slice(&[self.percent, self.choice as u8]);
        out[24..].copy_from_slice(&self.last_look.to_le_bytes());
        out
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        Some(Self {
            state: UpdateState::from_u8(f.u8()?)?,
            why: UpdateWhy::from_u8(f.u8()?)?,
            version: read_release(f)?,
            date: f.array().filter(date_ok)?,
            size: f.u32()?,
            percent: f.u8().filter(|percent| *percent <= 100)?,
            choice: UpdateChoice::from_u8(f.u8()?)?,
            last_look: f.u64()?,
        })
    }
}

/// Bytes of an `Update`.
pub(crate) const UPDATE: usize = 32;

fn date_ok(date: &[u8; 10]) -> bool {
    let form = |(i, c): (usize, &u8)| match i {
        4 | 7 => *c == b'-',
        _ => c.is_ascii_digit(),
    };
    *date == [0; 10] || date.iter().enumerate().all(form)
}

fn release_bytes(version: Release) -> [u8; 6] {
    let [a, b, c] = version.map(u16::to_le_bytes);
    [a[0], a[1], b[0], b[1], c[0], c[1]]
}

fn read_release(f: &mut Fields) -> Option<Release> {
    Some([f.u16()?, f.u16()?, f.u16()?])
}

/// A click about updates. The version is the one that the window has named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAct {
    Look,
    Install(Release),
    Cancel,
    Skip(Release),
    /// Opens the page of the offered version, or of all versions, in the browser of the user.
    OpenPage,
}

impl UpdateAct {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Install(_) => "install",
            Self::Cancel => "cancel",
            Self::Skip(_) => "skip",
            Self::OpenPage => "open-page",
        }
    }

    pub(crate) fn to_bytes(self) -> [u8; 7] {
        let (what, version) = match self {
            Self::Look => (0, [0; 3]),
            Self::Install(version) => (1, version),
            Self::Cancel => (2, [0; 3]),
            Self::Skip(version) => (3, version),
            Self::OpenPage => (4, [0; 3]),
        };
        let mut out = [what; 7];
        out[1..].copy_from_slice(&release_bytes(version));
        out
    }

    pub(crate) fn read(f: &mut Fields) -> Option<Self> {
        Some(match (f.u8()?, read_release(f)?) {
            (0, [0, 0, 0]) => Self::Look,
            (1, version) => Self::Install(version),
            (2, [0, 0, 0]) => Self::Cancel,
            (3, version) => Self::Skip(version),
            (4, [0, 0, 0]) => Self::OpenPage,
            _ => return None,
        })
    }
}

/// What the first page and the settings need to know. A complete picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pc {
    /// Steam is installed for this Windows user.
    pub steam: bool,
    /// This copy was installed by our setup. Only such a one can start with Windows.
    pub installed: bool,
    /// hushwisp starts with Windows.
    pub autostart: bool,
}

wire_enum!(
    /// A page or a file that the host opens for the user. The window never names an address.
    Link {
        // Valve's page with the installer of Steam.
        GetSteam = 0 => "get-steam",
        Project = 1 => "project",
        // THIRD-PARTY.txt beside the program.
        Licences = 2 => "licences",
    }
);
