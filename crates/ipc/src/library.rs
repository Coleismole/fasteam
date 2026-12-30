//! The game list on its way from the host to the window.

use std::io::{self, Write};

use crate::wire::{header, Fields, HEADER, HOST_LIB_END, HOST_LIB_START, HOST_ROWS, MAX_BODY};
use crate::{fnv1a, Kind, FNV_OFFSET};

// Flags of a row.
pub const INSTALLED: u8 = 1;
pub const UPDATE_NEEDED: u8 = 2;
/// Without it nothing is known about the two flags above.
pub const INSTALL_KNOWN: u8 = 4;
pub const MINUTES_KNOWN: u8 = 8;
pub const PLAYED_KNOWN: u8 = 16;
/// An install that was begun and not finished.
pub const PARTLY: u8 = 32;
/// The flags that also come alone, after a change of the app.
pub(crate) const STATE_FLAGS: u8 = INSTALLED | UPDATE_NEEDED | INSTALL_KNOWN | PARTLY;
const ALL_FLAGS: u8 = STATE_FLAGS | MINUTES_KNOWN | PLAYED_KNOWN;

const MAX_ROWS: u32 = 20_000;
const MAX_LOAD: usize = 4 * 1024 * 1024;
/// A row without its two texts.
pub(crate) const ROW_FIXED: usize = 20;
const LIB_END_FRAME: usize = HEADER + 10;

/// One app. No `Debug`: it says what somebody owns and plays.
#[derive(Clone, Copy, PartialEq)]
pub struct Row<'a> {
    pub id: u32,
    pub kind: Kind,
    pub flags: u8,
    pub minutes: u32,
    /// Unix seconds.
    pub last_played: u32,
    pub art_time: u32,
    pub name: &'a str,
    pub art: &'a str,
}

/// Packs rows into frames.
pub struct LoadBuilder {
    frames: Vec<u8>,
    /// Where the open `Rows` frame starts, if there is one.
    open: Option<usize>,
    count: u32,
}

impl Default for LoadBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl LoadBuilder {
    pub fn new() -> Self {
        LoadBuilder {
            frames: header(HOST_LIB_START, 0).to_vec(),
            open: None,
            count: 0,
        }
    }

    /// False above 20,000 rows or 4 MiB. Cuts the name to 255 bytes at a character border.
    ///
    /// Drops what the window would refuse: unknown flags, and an art path that cannot be valid
    /// because its length does not fit.
    pub fn push(&mut self, row: &Row) -> bool {
        let name = &row.name[..row.name.floor_char_boundary(255)];
        let art = if row.art.len() > 255 { "" } else { row.art };
        let size = ROW_FIXED + name.len() + art.len();

        let start = self
            .open
            .filter(|start| self.frames.len() - start - HEADER + size <= MAX_BODY);
        let extra = size + if start.is_none() { HEADER } else { 0 };
        if self.count == MAX_ROWS || self.frames.len() + extra + LIB_END_FRAME > MAX_LOAD {
            return false;
        }
        let start = start.unwrap_or_else(|| {
            let start = self.frames.len();
            self.frames.extend_from_slice(&header(HOST_ROWS, 0));
            self.open = Some(start);
            start
        });

        let out = &mut self.frames;
        out.extend_from_slice(&row.id.to_le_bytes());
        out.extend_from_slice(&[row.kind as u8, row.flags & ALL_FLAGS]);
        out.extend_from_slice(&row.minutes.to_le_bytes());
        out.extend_from_slice(&row.last_played.to_le_bytes());
        out.extend_from_slice(&row.art_time.to_le_bytes());
        out.extend_from_slice(&[name.len() as u8, art.len() as u8]);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(art.as_bytes());

        let body = out.len() - start - HEADER;
        out[start..start + HEADER].copy_from_slice(&header(HOST_ROWS, body));
        self.count += 1;
        true
    }

    /// `unknown`: apps that have no row because nothing is known about them yet.
    pub fn finish(mut self, unknown: u32, utc_offset_min: i16) -> LibraryLoad {
        let out = &mut self.frames;
        out.extend_from_slice(&header(HOST_LIB_END, 10));
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&unknown.to_le_bytes());
        out.extend_from_slice(&utc_offset_min.to_le_bytes());
        LibraryLoad(self.frames)
    }
}

/// `LibStart`, `Rows`.., `LibEnd` as ready-made frames. No `Debug`, like `Row`.
pub struct LibraryLoad(Vec<u8>);

impl LibraryLoad {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(&self.0)?;
        w.flush()
    }
}

/// `None` if the body is malformed. Checked completely before the first row is returned.
pub fn rows(body: &[u8]) -> Option<impl Iterator<Item = Row<'_>>> {
    let mut check = Fields(body);
    // At least one row.
    next_row(&mut check)?;
    while !check.0.is_empty() {
        next_row(&mut check)?;
    }
    let mut rest = Fields(body);
    Some(std::iter::from_fn(move || next_row(&mut rest)))
}

fn next_row<'a>(f: &mut Fields<'a>) -> Option<Row<'a>> {
    let id = f.u32()?;
    let kind = Kind::from_u8(f.u8()?)?;
    let flags = f.bits(ALL_FLAGS)?;
    let minutes = f.u32()?;
    let last_played = f.u32()?;
    let art_time = f.u32()?;
    let name_len = f.u8()?;
    let art_len = f.u8()?;
    Some(Row {
        id,
        kind,
        flags,
        minutes,
        last_played,
        art_time,
        name: f.text(name_len.into())?,
        art: f.text(art_len.into())?,
    })
}

/// Whether this may become part of an address and of a request to Valve's picture server.
///
/// Optional folder of 40 lower-case hex digits and '/', then 5 to 80 of `[A-Za-z0-9_.-]`, not
/// starting with '.', without "..", ending in ".jpg".
pub fn art_path_ok(path: &str) -> bool {
    let file = match path.split_once('/') {
        None => path,
        Some((folder, file)) => {
            let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
            if folder.len() != 40 || !folder.bytes().all(hex) {
                return false;
            }
            file
        }
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
    (5..=80).contains(&file.len())
        && file.bytes().all(plain)
        && !file.starts_with('.')
        && !file.contains("..")
        && file.ends_with(".jpg")
}

/// File name of a cover on disk: 16 hex digits of FNV-1a 64 of `<id>/<art>?<art_time>`.
pub fn cover_key(id: u32, art: &str, art_time: u32) -> String {
    let text = format!("{id}/{art}?{art_time}");
    format!("{:016x}", fnv1a(FNV_OFFSET, text.as_bytes()))
}
