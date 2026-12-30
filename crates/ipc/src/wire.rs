//! Framing: `u16` body length, `u8` kind, `u8` zero, then the body. Little-endian.

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};

use crate::{ByeReason, Denial, HostMsg, Snapshot, UiMsg};

pub const MAX_BODY: usize = 4096;

const HEADER: usize = 4;

const HOST_HELLO: u8 = 0x01;
const HOST_STATE: u8 = 0x02;
const HOST_FOCUS: u8 = 0x03;
const HOST_DENIED: u8 = 0x04;
const HOST_BYE: u8 = 0x05;
const UI_HELLO: u8 = 0x81;
const UI_RESUME: u8 = 0x82;
const UI_QUIT: u8 = 0x83;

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

pub fn write_host<W: Write>(w: &mut W, m: &HostMsg) -> io::Result<()> {
    match *m {
        HostMsg::Hello { proto, build, mock } => {
            let mut body = [0; 11];
            body[..2].copy_from_slice(&proto.to_le_bytes());
            body[2..10].copy_from_slice(&build.to_le_bytes());
            body[10] = mock as u8;
            write_frame(w, HOST_HELLO, &body)
        }
        HostMsg::State(snapshot) => write_frame(w, HOST_STATE, &snapshot.to_bytes()),
        HostMsg::Focus => write_frame(w, HOST_FOCUS, &[]),
        HostMsg::Denied(denial) => write_frame(w, HOST_DENIED, &[denial as u8]),
        HostMsg::Bye(reason) => write_frame(w, HOST_BYE, &[reason as u8]),
    }
}

pub fn write_ui<W: Write>(w: &mut W, m: &UiMsg) -> io::Result<()> {
    match *m {
        UiMsg::Hello { proto, build } => {
            let mut body = [0; 10];
            body[..2].copy_from_slice(&proto.to_le_bytes());
            body[2..].copy_from_slice(&build.to_le_bytes());
            write_frame(w, UI_HELLO, &body)
        }
        UiMsg::Resume => write_frame(w, UI_RESUME, &[]),
        UiMsg::Quit => write_frame(w, UI_QUIT, &[]),
    }
}

/// `Ok(None)` only on EOF at a frame boundary. EOF inside a frame is `Protocol`.
pub fn read_host<R: Read>(r: &mut R) -> Result<Option<HostMsg>, ReadError> {
    read_message(r, host_body_len, decode_host)
}

/// `Ok(None)` only on EOF at a frame boundary. EOF inside a frame is `Protocol`.
pub fn read_ui<R: Read>(r: &mut R) -> Result<Option<UiMsg>, ReadError> {
    read_message(r, ui_body_len, decode_ui)
}

fn host_body_len(kind: u8) -> Option<usize> {
    match kind {
        HOST_HELLO => Some(11),
        HOST_STATE => Some(8),
        HOST_FOCUS => Some(0),
        HOST_DENIED | HOST_BYE => Some(1),
        _ => None,
    }
}

fn ui_body_len(kind: u8) -> Option<usize> {
    match kind {
        UI_HELLO => Some(10),
        UI_RESUME | UI_QUIT => Some(0),
        _ => None,
    }
}

fn decode_host(kind: u8, body: &[u8]) -> Option<HostMsg> {
    match (kind, body) {
        (HOST_HELLO, [hello @ .., mock]) => {
            let (proto, build) = decode_hello(hello)?;
            let mock = match mock {
                0 => false,
                1 => true,
                _ => return None,
            };
            Some(HostMsg::Hello { proto, build, mock })
        }
        (HOST_STATE, _) => Snapshot::from_bytes(body.try_into().ok()?).map(HostMsg::State),
        (HOST_FOCUS, []) => Some(HostMsg::Focus),
        (HOST_DENIED, [v]) => Denial::from_u8(*v).map(HostMsg::Denied),
        (HOST_BYE, [v]) => ByeReason::from_u8(*v).map(HostMsg::Bye),
        _ => None,
    }
}

fn decode_ui(kind: u8, body: &[u8]) -> Option<UiMsg> {
    match (kind, body) {
        (UI_HELLO, _) => {
            let (proto, build) = decode_hello(body)?;
            Some(UiMsg::Hello { proto, build })
        }
        (UI_RESUME, []) => Some(UiMsg::Resume),
        (UI_QUIT, []) => Some(UiMsg::Quit),
        _ => None,
    }
}

/// The part both hellos share.
fn decode_hello(body: &[u8]) -> Option<(u16, u64)> {
    let (proto, build) = body.split_first_chunk::<2>()?;
    Some((
        u16::from_le_bytes(*proto),
        u64::from_le_bytes(build.try_into().ok()?),
    ))
}

/// One `write_all` per frame, so a frame is never interleaved or half sent by us.
fn write_frame<W: Write>(w: &mut W, kind: u8, body: &[u8]) -> io::Result<()> {
    let mut frame = [0; HEADER + 11];
    let len = HEADER + body.len();
    frame[..2].copy_from_slice(&(body.len() as u16).to_le_bytes());
    frame[2] = kind;
    frame[HEADER..len].copy_from_slice(body);
    w.write_all(&frame[..len])?;
    w.flush()
}

fn read_message<R: Read, M>(
    r: &mut R,
    body_len: fn(u8) -> Option<usize>,
    decode: fn(u8, &[u8]) -> Option<M>,
) -> Result<Option<M>, ReadError> {
    let mut header = [0; HEADER];
    if !read_header(r, &mut header)? {
        return Ok(None);
    }
    let [len_lo, len_hi, kind, zero] = header;
    let len = usize::from(u16::from_le_bytes([len_lo, len_hi]));

    // Judge the header before waiting for a body that may never come.
    if zero != 0 || len > MAX_BODY || body_len(kind) != Some(len) {
        return Err(ReadError::Protocol);
    }

    let mut buf = [0; MAX_BODY];
    let body = &mut buf[..len];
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
