//! Framing: `u16` body length, `u8` kind, `u8` zero, then the body. Little-endian.

use std::fmt;
use std::hint::black_box;
use std::io::{self, ErrorKind, Read, Write};
use std::ops::RangeInclusive;

use crate::content::{change_ok, cut_path, ALL_CAN};
use crate::library::{rows, ROW_FIXED, STATE_FLAGS};
use crate::{
    Act, AppInfo, AuthView, ByeReason, CodeKind, Denial, Downloads, Entry, Folder, HostMsg, LibGap,
    Note, Part, Reach, Run, Secret, Snapshot, Stage, Step, UiMsg, Watch, Why, WAY_APP_CODE,
    WAY_EMAIL_CODE, WAY_EMAIL_LINK, WAY_PHONE,
};

pub const MAX_BODY: usize = 4096;

pub(crate) const HEADER: usize = 4;

const HOST_HELLO: u8 = 0x01;
const HOST_STATE: u8 = 0x02;
const HOST_FOCUS: u8 = 0x03;
const HOST_DENIED: u8 = 0x04;
const HOST_BYE: u8 = 0x05;
const HOST_AUTH: u8 = 0x06;
pub(crate) const HOST_LIB_START: u8 = 0x07;
pub(crate) const HOST_ROWS: u8 = 0x08;
pub(crate) const HOST_LIB_END: u8 = 0x09;
const HOST_LIB_NONE: u8 = 0x0A;
const HOST_DOWNLOADS: u8 = 0x0B;
const HOST_FOLDERS: u8 = 0x0C;
const HOST_APP: u8 = 0x0D;
const HOST_ROW_STATE: u8 = 0x0E;
const HOST_DONE: u8 = 0x0F;
const UI_HELLO: u8 = 0x81;
const UI_RESUME: u8 = 0x82;
const UI_QUIT: u8 = 0x83;
const UI_START_QR: u8 = 0x84;
const UI_START_PASSWORD: u8 = 0x85;
const UI_GUARD_CODE: u8 = 0x86;
const UI_CANCEL_SIGN_IN: u8 = 0x87;
const UI_SIGN_OUT: u8 = 0x88;
const UI_USE_SAVED: u8 = 0x89;
const UI_WATCH: u8 = 0x8A;
const UI_CHANGE: u8 = 0x8B;

// Longest texts in bytes.
const MAX_URL: usize = 200;
const MAX_HINT: usize = 64;
const MAX_ACCOUNT: usize = 64;
const MAX_PASSWORD: usize = 245;
const MAX_CODE: usize = 16;
const MAX_FOLDER_PATH: usize = 120;
const MAX_APP_PATH: usize = 255;

const MAX_ENTRIES: usize = 32;
const ENTRY: usize = 25;
const MAX_FOLDERS: usize = 26;
/// A folder without its path.
const FOLDER_FIXED: usize = 20;

const ALL_WAYS: u8 = WAY_EMAIL_CODE | WAY_APP_CODE | WAY_PHONE | WAY_EMAIL_LINK;

/// There is no resync after an error: the caller closes the link.
#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    Protocol,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "read failed: {e}"),
            ReadError::Protocol => f.write_str("malformed message"),
        }
    }
}

impl std::error::Error for ReadError {}

/// `InvalidInput` for a message that breaks a limit of the format. Nothing is written then.
pub fn write_host<W: Write>(w: &mut W, m: &HostMsg) -> io::Result<()> {
    let mut frame = Frame::new();
    encode_host(&mut frame, m)
        .and_then(|()| frame.sendable(host_body_len, decode_host))
        .ok_or(ErrorKind::InvalidInput)?;
    frame.send(w)
}

/// `InvalidInput` for a message that breaks a limit of the format. Nothing is written then.
pub fn write_ui<W: Write>(w: &mut W, m: &UiMsg) -> io::Result<()> {
    let mut frame = Frame::new();
    encode_ui(&mut frame, m)
        .and_then(|()| frame.sendable(ui_body_len, decode_ui))
        .ok_or(ErrorKind::InvalidInput)?;
    frame.send(w)
}

/// `Ok(None)` only on EOF at a frame boundary. EOF inside a frame is `Protocol`.
pub fn read_host<R: Read>(r: &mut R) -> Result<Option<HostMsg>, ReadError> {
    read_message(r, host_body_len, decode_host)
}

/// `Ok(None)` only on EOF at a frame boundary. EOF inside a frame is `Protocol`.
pub fn read_ui<R: Read>(r: &mut R) -> Result<Option<UiMsg>, ReadError> {
    read_message(r, ui_body_len, decode_ui)
}

type BodyLen = fn(u8) -> Option<RangeInclusive<usize>>;
type Decode<M> = fn(u8, &[u8]) -> Option<M>;

fn host_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        HOST_HELLO => Some(11..=11),
        HOST_STATE => Some(8..=8),
        HOST_FOCUS | HOST_LIB_START => Some(0..=0),
        HOST_DENIED | HOST_BYE | HOST_LIB_NONE => Some(1..=1),
        HOST_AUTH => Some(17..=17 + MAX_URL + MAX_HINT + MAX_ACCOUNT),
        HOST_ROWS => Some(ROW_FIXED..=MAX_BODY),
        HOST_LIB_END | HOST_DONE => Some(10..=10),
        HOST_DOWNLOADS => Some(12..=12 + MAX_ENTRIES * ENTRY),
        HOST_FOLDERS => Some(1..=1 + MAX_FOLDERS * (FOLDER_FIXED + MAX_FOLDER_PATH)),
        HOST_APP => Some(24..=24 + MAX_APP_PATH),
        HOST_ROW_STATE => Some(5..=5),
        _ => None,
    }
}

fn ui_body_len(kind: u8) -> Option<RangeInclusive<usize>> {
    match kind {
        UI_HELLO => Some(10..=10),
        UI_RESUME | UI_QUIT | UI_START_QR | UI_SIGN_OUT | UI_USE_SAVED => Some(0..=0),
        UI_START_PASSWORD => Some(4..=2 + MAX_ACCOUNT + MAX_PASSWORD),
        UI_GUARD_CODE => Some(7..=6 + MAX_CODE),
        UI_CANCEL_SIGN_IN => Some(4..=4),
        UI_WATCH => Some(5..=5),
        UI_CHANGE => Some(13..=13),
        _ => None,
    }
}

/// `None` if something does not even fit the format. `Frame::sendable` checks the rest.
fn encode_host(f: &mut Frame, m: &HostMsg) -> Option<()> {
    match m {
        HostMsg::Hello { proto, build, mock } => {
            f.kind(HOST_HELLO);
            f.put(&proto.to_le_bytes())?;
            f.put(&build.to_le_bytes())?;
            f.put(&[*mock as u8])
        }
        HostMsg::State(snapshot) => {
            f.kind(HOST_STATE);
            f.put(&snapshot.to_bytes())
        }
        HostMsg::Focus => f.kind(HOST_FOCUS),
        HostMsg::Denied(denial) => {
            f.kind(HOST_DENIED);
            f.put(&[*denial as u8])
        }
        HostMsg::Bye(reason) => {
            f.kind(HOST_BYE);
            f.put(&[*reason as u8])
        }
        HostMsg::Auth(view) => {
            f.kind(HOST_AUTH);
            f.put(&view.attempt.to_le_bytes())?;
            f.put(&[view.stage as u8, view.note as u8])?;
            f.put(&view.code.to_le_bytes())?;
            f.put(&[view.ways, view.seen as u8])?;
            f.put(&view.expires_days.to_le_bytes())?;
            f.put_str8(view.url.as_bytes())?;
            f.put_str8(view.hint.as_bytes())?;
            f.put_str8(view.account.as_bytes())
        }
        HostMsg::LibStart => f.kind(HOST_LIB_START),
        HostMsg::Rows(body) => {
            f.kind(HOST_ROWS);
            f.put(body)
        }
        HostMsg::LibEnd {
            count,
            unknown,
            utc_offset_min,
        } => {
            f.kind(HOST_LIB_END);
            f.put(&count.to_le_bytes())?;
            f.put(&unknown.to_le_bytes())?;
            f.put(&utc_offset_min.to_le_bytes())
        }
        HostMsg::LibNone(gap) => {
            f.kind(HOST_LIB_NONE);
            f.put(&[*gap as u8])
        }
        HostMsg::Downloads(downloads) => {
            f.kind(HOST_DOWNLOADS);
            let Downloads {
                reach, run, held, ..
            } = downloads;
            f.put(&[*reach as u8, *run as u8, *held as u8])?;
            f.put(&downloads.rate.to_le_bytes())?;
            f.put(&downloads.limit_kbps.to_le_bytes())?;
            f.put(&[u8::try_from(downloads.entries.len()).ok()?])?;
            downloads.entries.iter().try_for_each(|entry| {
                f.put(&entry.id.to_le_bytes())?;
                f.put(&[entry.act as u8, entry.step as u8, entry.part as u8])?;
                f.put(&[entry.why as u8, entry.code])?;
                f.put(&entry.done.to_le_bytes())?;
                f.put(&entry.total.to_le_bytes())
            })
        }
        HostMsg::Folders(folders) => {
            f.kind(HOST_FOLDERS);
            f.put(&[u8::try_from(folders.len()).ok()?])?;
            folders.iter().try_for_each(|folder| {
                f.put(&folder.index.to_le_bytes())?;
                f.put(&[folder.usable as u8])?;
                f.put(&folder.free.to_le_bytes())?;
                f.put(&folder.total.to_le_bytes())?;
                f.put_str8(cut_path(&folder.path, MAX_FOLDER_PATH).as_bytes())
            })
        }
        HostMsg::App(app) => {
            f.kind(HOST_APP);
            f.put(&app.id.to_le_bytes())?;
            f.put(&[app.flags, app.can, app.why as u8])?;
            f.put(&app.needed.to_le_bytes())?;
            f.put(&app.on_disk.to_le_bytes())?;
            f.put_str8(cut_path(&app.path, MAX_APP_PATH).as_bytes())
        }
        HostMsg::RowState { id, flags } => {
            f.kind(HOST_ROW_STATE);
            f.put(&id.to_le_bytes())?;
            f.put(&[*flags])
        }
        HostMsg::Done {
            request,
            app,
            why,
            code,
        } => {
            f.kind(HOST_DONE);
            f.put(&request.to_le_bytes())?;
            f.put(&app.to_le_bytes())?;
            f.put(&[*why as u8, *code])
        }
    }
}

fn encode_ui(f: &mut Frame, m: &UiMsg) -> Option<()> {
    match m {
        UiMsg::Hello { proto, build } => {
            f.kind(UI_HELLO);
            f.put(&proto.to_le_bytes())?;
            f.put(&build.to_le_bytes())
        }
        UiMsg::Resume => f.kind(UI_RESUME),
        UiMsg::Quit => f.kind(UI_QUIT),
        UiMsg::StartQr => f.kind(UI_START_QR),
        UiMsg::StartPassword { account, password } => {
            f.kind(UI_START_PASSWORD);
            f.put_str8(account.as_bytes())?;
            f.put_str8(password.as_bytes())
        }
        UiMsg::GuardCode {
            attempt,
            kind,
            code,
        } => {
            f.kind(UI_GUARD_CODE);
            f.put(&attempt.to_le_bytes())?;
            f.put(&[*kind as u8])?;
            f.put_str8(code.as_bytes())
        }
        UiMsg::CancelSignIn { attempt } => {
            f.kind(UI_CANCEL_SIGN_IN);
            f.put(&attempt.to_le_bytes())
        }
        UiMsg::SignOut => f.kind(UI_SIGN_OUT),
        UiMsg::UseSaved => f.kind(UI_USE_SAVED),
        UiMsg::Watch(watch) => {
            f.kind(UI_WATCH);
            let (what, app) = match *watch {
                Watch::Nothing => (0, 0),
                Watch::Downloads => (1, 0),
                Watch::App(app) => (2, app),
            };
            f.put(&[what])?;
            f.put(&app.to_le_bytes())
        }
        UiMsg::Change {
            request,
            act,
            app,
            arg,
        } => {
            f.kind(UI_CHANGE);
            f.put(&request.to_le_bytes())?;
            f.put(&[*act as u8])?;
            f.put(&app.to_le_bytes())?;
            f.put(&arg.to_le_bytes())
        }
    }
}

fn decode_host(kind: u8, body: &[u8]) -> Option<HostMsg> {
    let mut f = Fields(body);
    let msg = match kind {
        HOST_HELLO => HostMsg::Hello {
            proto: f.u16()?,
            build: f.u64()?,
            mock: f.bool()?,
        },
        HOST_STATE => HostMsg::State(Snapshot::from_bytes(f.array()?)?),
        HOST_FOCUS => HostMsg::Focus,
        HOST_DENIED => HostMsg::Denied(Denial::from_u8(f.u8()?)?),
        HOST_BYE => HostMsg::Bye(ByeReason::from_u8(f.u8()?)?),
        HOST_AUTH => HostMsg::Auth(AuthView {
            attempt: f.u32()?,
            stage: Stage::from_u8(f.u8()?)?,
            note: Note::from_u8(f.u8()?)?,
            code: f.i32()?,
            ways: f.bits(ALL_WAYS)?,
            seen: f.bool()?,
            expires_days: f.i16()?,
            url: f.str8(0..=MAX_URL).filter(|url| url.is_ascii())?.to_owned(),
            hint: f.str8(0..=MAX_HINT)?.to_owned(),
            account: f.str8(0..=MAX_ACCOUNT)?.to_owned(),
        }),
        HOST_LIB_START => HostMsg::LibStart,
        HOST_ROWS => {
            // Only the check counts here. The window takes the rows apart itself.
            let _ = rows(body)?;
            return Some(HostMsg::Rows(body.to_vec()));
        }
        HOST_LIB_END => HostMsg::LibEnd {
            count: f.u32()?,
            unknown: f.u32()?,
            utc_offset_min: f.i16()?,
        },
        HOST_LIB_NONE => HostMsg::LibNone(LibGap::from_u8(f.u8()?)?),
        HOST_DOWNLOADS => HostMsg::Downloads(Downloads {
            reach: Reach::from_u8(f.u8()?)?,
            run: Run::from_u8(f.u8()?)?,
            held: f.bool()?,
            rate: f.u32()?,
            limit_kbps: f.u32()?,
            entries: f.list(MAX_ENTRIES, |f| {
                Some(Entry {
                    id: f.u32()?,
                    act: Act::from_u8(f.u8()?)?,
                    step: Step::from_u8(f.u8()?)?,
                    part: Part::from_u8(f.u8()?)?,
                    why: Why::from_u8(f.u8()?)?,
                    code: f.u8()?,
                    done: f.u64()?,
                    total: f.u64()?,
                })
            })?,
        }),
        HOST_FOLDERS => HostMsg::Folders(f.list(MAX_FOLDERS, |f| {
            Some(Folder {
                index: f.u16()?,
                usable: f.bool()?,
                free: f.u64()?,
                total: f.u64()?,
                path: f.str8(0..=MAX_FOLDER_PATH)?.to_owned(),
            })
        })?),
        HOST_APP => HostMsg::App(AppInfo {
            id: f.u32()?,
            flags: f.bits(STATE_FLAGS)?,
            can: f.bits(ALL_CAN)?,
            why: Why::from_u8(f.u8()?)?,
            needed: f.u64()?,
            on_disk: f.u64()?,
            path: f.str8(0..=MAX_APP_PATH)?.to_owned(),
        }),
        HOST_ROW_STATE => HostMsg::RowState {
            id: f.u32()?,
            flags: f.bits(STATE_FLAGS)?,
        },
        HOST_DONE => HostMsg::Done {
            request: f.u32()?,
            app: f.u32()?,
            why: Why::from_u8(f.u8()?)?,
            code: f.u8()?,
        },
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}

fn decode_ui(kind: u8, body: &[u8]) -> Option<UiMsg> {
    let mut f = Fields(body);
    let msg = match kind {
        UI_HELLO => UiMsg::Hello {
            proto: f.u16()?,
            build: f.u64()?,
        },
        UI_RESUME => UiMsg::Resume,
        UI_QUIT => UiMsg::Quit,
        UI_START_QR => UiMsg::StartQr,
        UI_START_PASSWORD => UiMsg::StartPassword {
            account: f.str8(1..=MAX_ACCOUNT)?.to_owned(),
            password: secret(f.str8(1..=MAX_PASSWORD)?),
        },
        UI_GUARD_CODE => UiMsg::GuardCode {
            attempt: f.u32()?,
            kind: CodeKind::from_u8(f.u8()?)?,
            code: secret(f.str8(1..=MAX_CODE).filter(|code| is_code(code))?),
        },
        UI_CANCEL_SIGN_IN => UiMsg::CancelSignIn { attempt: f.u32()? },
        UI_SIGN_OUT => UiMsg::SignOut,
        UI_USE_SAVED => UiMsg::UseSaved,
        UI_WATCH => UiMsg::Watch(match (f.u8()?, f.u32()?) {
            (0, 0) => Watch::Nothing,
            (1, 0) => Watch::Downloads,
            (2, app) => Watch::App(app),
            _ => return None,
        }),
        UI_CHANGE => {
            let request = f.u32()?;
            let act = Act::from_u8(f.u8()?)?;
            let (app, arg) = (f.u32()?, f.u32()?);
            change_ok(act, app, arg).then_some(UiMsg::Change {
                request,
                act,
                app,
                arg,
            })?
        }
        _ => return None,
    };
    f.0.is_empty().then_some(msg)
}

fn secret(text: &str) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

fn is_code(code: &str) -> bool {
    code.bytes()
        .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
}

/// Takes a body apart from the front. `None` if there is too little left.
pub(crate) struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*first)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_le_bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn bool(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// A byte in which no other bits than these are set.
    pub fn bits(&mut self, allowed: u8) -> Option<u8> {
        self.u8().filter(|bits| bits & !allowed == 0)
    }

    /// A count byte, then that many items.
    fn list<T>(&mut self, max: usize, item: impl Fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = usize::from(self.u8()?);
        (count <= max).then(|| (0..count).map(|_| item(self)).collect())?
    }

    pub fn text(&mut self, len: usize) -> Option<&'a str> {
        let (text, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        str::from_utf8(text).ok()
    }

    /// A length byte, then that many bytes of UTF-8.
    fn str8(&mut self, allowed: RangeInclusive<usize>) -> Option<&'a str> {
        let len = usize::from(self.u8()?);
        allowed.contains(&len).then(|| self.text(len))?
    }
}

pub(crate) fn header(kind: u8, len: usize) -> [u8; HEADER] {
    debug_assert!(len <= MAX_BODY);
    let [lo, hi] = (len as u16).to_le_bytes();
    [lo, hi, kind, 0]
}

/// Buffer for one frame. Always overwritten afterwards, because it may hold a password or a code.
struct Frame {
    bytes: [u8; HEADER + MAX_BODY],
    /// Header and body.
    len: usize,
}

impl Frame {
    fn new() -> Self {
        Frame {
            bytes: [0; HEADER + MAX_BODY],
            len: HEADER,
        }
    }

    /// Always `Some`, so that it can end a match arm for a message without a body.
    fn kind(&mut self, kind: u8) -> Option<()> {
        self.bytes[2] = kind;
        Some(())
    }

    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        let end = self.len + bytes.len();
        self.bytes.get_mut(self.len..end)?.copy_from_slice(bytes);
        self.len = end;
        Some(())
    }

    fn put_str8(&mut self, text: &[u8]) -> Option<()> {
        self.put(&[u8::try_from(text.len()).ok()?])?;
        self.put(text)
    }

    /// Our own reader is the judge, so both sides always have the same limits.
    fn sendable<M>(&self, body_len: BodyLen, decode: Decode<M>) -> Option<()> {
        let kind = self.bytes[2];
        let body = &self.bytes[HEADER..self.len];
        body_len(kind)?.contains(&body.len()).then_some(())?;
        decode(kind, body).map(|_| ())
    }

    /// One `write_all` per frame, so a frame is never interleaved or half sent by us.
    fn send<W: Write>(mut self, w: &mut W) -> io::Result<()> {
        let head = header(self.bytes[2], self.len - HEADER);
        self.bytes[..HEADER].copy_from_slice(&head);
        w.write_all(&self.bytes[..self.len])?;
        w.flush()
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.bytes.fill(0);
        black_box(&mut self.bytes);
    }
}

fn read_message<R: Read, M>(
    r: &mut R,
    body_len: BodyLen,
    decode: Decode<M>,
) -> Result<Option<M>, ReadError> {
    let mut head = [0; HEADER];
    if !read_header(r, &mut head)? {
        return Ok(None);
    }
    let [len_lo, len_hi, kind, zero] = head;
    let len = usize::from(u16::from_le_bytes([len_lo, len_hi]));

    // Judge the header before waiting for a body that may never come.
    if zero != 0 || !body_len(kind).is_some_and(|allowed| allowed.contains(&len)) {
        return Err(ReadError::Protocol);
    }

    let mut frame = Frame::new();
    let body = &mut frame.bytes[HEADER..HEADER + len];
    r.read_exact(body).map_err(|e| match e.kind() {
        ErrorKind::UnexpectedEof => ReadError::Protocol,
        _ => ReadError::Io(e),
    })?;
    decode(kind, body).map(Some).ok_or(ReadError::Protocol)
}

/// False on EOF before the first byte. `read_exact` cannot tell that from a cut header.
fn read_header<R: Read>(r: &mut R, header: &mut [u8; HEADER]) -> Result<bool, ReadError> {
    let mut filled = 0;
    while filled < HEADER {
        match r.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => return Err(ReadError::Protocol),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(ReadError::Io(e)),
        }
    }
    Ok(true)
}
