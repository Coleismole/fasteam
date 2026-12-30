//! The checks before each order that changes something on the disk.
//!
//! The core itself checks very little: it installs a game whose licence nobody has read, and it
//! deletes a whole folder if it no longer knows which files in it are its own. So all of this
//! happens on our side, and whatever cannot be found out counts as a no.

use crate::content::{
    Facts, Order, STATE_BEGUN, STATE_INSTALLED, STATE_NEEDS_WORK, STATE_UNINSTALLED,
    STATE_UNINSTALLING,
};
use crate::CoreError;
use fasteam_ipc::{
    Act, Folder, Reach, Why, CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, LIMIT_OF_STEAM,
};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};

/// The core is busy with the app, or something about it is unclear.
const NO_VERIFY: u32 = 0x6F901;
const NO_UNINSTALL: u32 = 0x6F9E3;
const MAX_LIMIT_KBPS: u32 = 100_000_000;
/// Kept free beside the size of the game and 5% of it.
const RESERVE: u64 = 1 << 30;

const MAX_ACF: u64 = 1 << 20;
const MAX_MANIFESTS: usize = 512;
/// The part of a manifest that describes it. In truth a few dozen bytes.
const MAX_ABOUT: u32 = 64 * 1024;

/// Why an order is not sent.
#[derive(Debug, PartialEq)]
pub(crate) enum No {
    Why(Why),
    /// The core answered in a way that it must not.
    Core(CoreError),
}

impl From<CoreError> for No {
    fn from(error: CoreError) -> Self {
        No::Core(error)
    }
}

type Check = Result<(), No>;

fn need(ok: bool, why: Why) -> Check {
    ok.then_some(()).ok_or(No::Why(why))
}

/// What is the same for all apps.
#[derive(Clone, Copy)]
pub(crate) struct Now {
    pub reach: Reach,
    pub signed_in: bool,
    /// `None` if the core gives no believable number.
    pub games: Option<u32>,
}

/// The questions behind the checks. An `Err` is never a no, but the end of all trust in the core.
pub(crate) trait Ask {
    /// `None` if this build cannot say.
    fn state(&self, app: u32) -> Result<Option<u32>, CoreError>;
    fn type_known(&self, app: u32) -> Result<bool, CoreError>;
    /// Also true if it cannot be found out.
    fn has_licence(&self, app: u32) -> Result<bool, CoreError>;
    fn folders(&self) -> Result<Vec<Folder>, CoreError>;
    /// Bytes for an install, 0 if unknown.
    fn needed(&self, app: u32) -> Result<u64, CoreError>;
    /// Bytes of an install, 0 if unknown.
    fn on_disk(&self, app: u32) -> Result<u64, CoreError>;
    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError>;
    /// Would an uninstall delete the files of this app and nothing else?
    fn removable(&self, app: u32) -> Check;
}

/// All checks for `order`, in the order of the spec.
pub(crate) fn check(order: &Order, now: Now, ask: &dyn Ask) -> Check {
    common(now)?;
    match *order {
        Order::Install { app, folder } => install(app, Some(folder), ask),
        Order::Go(app) => go(app, ask),
        Order::Verify(app) => verify(app, ask),
        Order::Uninstall(app) => uninstall(app, ask),
        Order::Limit(kbps) => need(kbps <= MAX_LIMIT_KBPS || kbps == LIMIT_OF_STEAM, Why::State),
    }
}

fn common(now: Now) -> Check {
    need(now.reach == Reach::Change, Why::Unsupported)?;
    need(now.signed_in, Why::SignedOut)?;
    need(now.games == Some(0), Why::GameRuns)
}

/// Without a folder: would any of them do?
fn install(app: u32, folder: Option<u16>, ask: &dyn Ask) -> Check {
    need(ask.type_known(app)?, Why::State)?;
    // Whatever was begun has a folder already. It could end up in two of them.
    let state = ask.state(app)?;
    need(matches!(state, Some(0 | STATE_UNINSTALLED)), Why::State)?;
    need(!ask.has_licence(app)?, Why::Eula)?;
    let mut folders = ask.folders()?;
    folders.retain(|f| f.usable && folder.is_none_or(|index| f.index == index));
    need(!folders.is_empty(), Why::Folder)?;
    let needed = ask.needed(app)?;
    need(needed != 0, Why::NoSize)?;
    need(folders.iter().any(|f| fits(needed, f.free)), Why::Space)
}

fn fits(needed: u64, free: u64) -> bool {
    needed
        .checked_add(needed / 20)
        .and_then(|n| n.checked_add(RESERVE))
        .is_some_and(|n| n <= free)
}

fn go(app: u32, ask: &dyn Ask) -> Check {
    let state = ask.state(app)?.unwrap_or(0);
    let wanted = state & STATE_NEEDS_WORK != 0 && state & STATE_UNINSTALLING == 0;
    need(wanted, Why::State)?;
    if state & STATE_INSTALLED == 0 {
        need(!ask.has_licence(app)?, Why::Eula)?;
    }
    Ok(())
}

fn installed_and_none_of(bits: u32, app: u32, ask: &dyn Ask) -> Check {
    let state = ask.state(app)?.unwrap_or(0);
    need(
        state & STATE_INSTALLED != 0 && state & bits == 0,
        Why::State,
    )
}

fn verify(app: u32, ask: &dyn Ask) -> Check {
    installed_and_none_of(NO_VERIFY, app, ask)
}

fn uninstall(app: u32, ask: &dyn Ask) -> Check {
    installed_and_none_of(NO_UNINSTALL, app, ask)?;
    ask.removable(app)?;
    // The look at the disk can have taken a while.
    installed_and_none_of(NO_UNINSTALL, app, ask)
}

/// `open` tells whether this build may do that with an app in this state.
pub(crate) fn facts(
    app: u32,
    now: Now,
    ask: &dyn Ask,
    open: &dyn Fn(Act, u32) -> bool,
) -> Result<Facts, CoreError> {
    let known = ask.state(app)?;
    let state = known.unwrap_or(0);
    let mut facts = Facts::unsupported(state);
    if known.is_none() || now.reach != Reach::Change {
        return Ok(facts);
    }
    facts.why = Why::None;
    let installed = state & STATE_INSTALLED != 0;
    if installed {
        facts.on_disk = ask.on_disk(app)?;
    } else {
        facts.needed = ask.needed(app)?;
    }
    if installed || state & STATE_BEGUN != 0 {
        facts.path = ask.install_dir(app)?.unwrap_or_default();
    }

    let mut attempt = |act, can, check: &dyn Fn() -> Check| {
        let result = match open(act, state) {
            false => need(false, Why::Unsupported),
            true => common(now).and_then(|()| check()),
        };
        match result {
            Ok(()) => facts.can |= can,
            // The most important one comes first.
            Err(No::Why(why)) if facts.why == Why::None => facts.why = why,
            Err(No::Why(_)) => {}
            Err(No::Core(error)) => return Err(error),
        }
        Ok(())
    };
    if installed {
        attempt(Act::Uninstall, CAN_UNINSTALL, &|| uninstall(app, ask))?;
        attempt(Act::Verify, CAN_VERIFY, &|| verify(app, ask))?;
        if state & STATE_NEEDS_WORK != 0 {
            attempt(Act::Update, CAN_UPDATE, &|| go(app, ask))?;
        }
    } else if matches!(state, 0 | STATE_UNINSTALLED) {
        attempt(Act::Install, CAN_INSTALL, &|| install(app, None, ask))?;
    } else {
        attempt(Act::Update, CAN_UPDATE, &|| go(app, ask))?;
    }
    Ok(facts)
}

/// The checks of `Ask::removable` on the disk. `library` is the library folder of the app, `dir`
/// its own folder, both as the core has them.
pub(crate) fn removable(steam: &Path, library: &str, dir: &str, app: u32) -> Result<(), Why> {
    let name = game_folder(library, dir).ok_or(Why::Folder)?;
    let meta = fs::symlink_metadata(dir).map_err(|_| Why::Folder)?;
    let kind = meta.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT);
    if kind != FILE_ATTRIBUTE_DIRECTORY {
        return Err(Why::Folder);
    }
    let apps = Path::new(library).join("steamapps");
    if !is_alone(&apps, name, dir, app) {
        return Err(Why::Shared);
    }
    files_known(steam, &apps, name, app).ok_or(Why::Files)
}

/// The name of the game's folder, if it lies directly in `common` of this library folder.
fn game_folder<'a>(library: &str, dir: &'a str) -> Option<&'a str> {
    let same = |c: char| if c == '/' { '\\' } else { c };
    let library: String = library
        .trim_end_matches(['\\', '/'])
        .chars()
        .map(same)
        .collect();
    let (parent, name) = dir.rsplit_once(['\\', '/'])?;
    let parent: String = parent.chars().map(same).collect();
    let ups = [&library, &parent];
    let climbs = ups.iter().any(|p| p.split('\\').any(|part| part == ".."));
    let ok = Path::new(dir).is_absolute()
        && !climbs
        && same_text(&parent, &format!("{library}\\steamapps\\common"))
        && !plain(name).is_empty()
        && !name.contains([':', '*', '?', '\0']);
    ok.then_some(name)
}

/// Windows ignores these at the end of a name. Nothing is left of `.` and `..`.
fn plain(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Does no other app of this library folder use the folder `name`? No, if one of them cannot be
/// read.
fn is_alone(apps: &Path, name: &str, dir: &str, app: u32) -> bool {
    let own_file = acf_name(app);
    let Ok(real) = fs::canonicalize(dir) else {
        return false;
    };
    let Ok(entries) = fs::read_dir(apps) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let file = entry.file_name().to_string_lossy().to_lowercase();
        if !is_acf(&file) || file == own_file {
            continue;
        }
        let Some(acf) = Acf::read(&entry.path()) else {
            return false;
        };
        let Some(other) = acf.text("installdir") else {
            return false;
        };
        // A folder inside ours is as bad as ours.
        let first = other.split(['\\', '/']).next().unwrap_or("");
        let unclear = plain(first).is_empty() || first.contains(':');
        if unclear || same_text(plain(first), plain(name)) {
            return false;
        }
        // A short name or a link can lead to the same place.
        match fs::canonicalize(apps.join("common").join(first)) {
            Ok(path) if path != real => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return false,
        }
    }
    true
}

pub(crate) fn acf_name(app: u32) -> String {
    format!("appmanifest_{app}.acf")
}

/// For a name in lower case.
pub(crate) fn is_acf(name: &str) -> bool {
    name.starts_with("appmanifest_") && name.ends_with(".acf")
}

/// Is every list of files there from which the core learns what it may delete?
pub(crate) fn files_known(steam: &Path, apps: &Path, name: &str, app: u32) -> Option<()> {
    let acf = Acf::read(&apps.join(acf_name(app)))?;
    let ours = acf.number("appid")? == u64::from(app) && same_text(acf.text("installdir")?, name);
    let depots = acf.depots()?;
    let cache = steam.join("depotcache");
    let whole = |&(depot, manifest): &(u32, u64)| manifest_whole(&cache, depot, manifest).is_some();
    (ours && !depots.is_empty() && depots.iter().all(whole)).then_some(())
}

/// Is the list of files of this depot in the cache and complete? Only looks at how it is divided
/// and at the part that describes it. The names themselves can be megabytes.
fn manifest_whole(cache: &Path, depot: u32, manifest: u64) -> Option<()> {
    let mut file = File::open(cache.join(format!("{depot}_{manifest}.manifest"))).ok()?;
    let size = file.metadata().ok()?.len();
    let mut at = 0;
    // Goes to the next section and leaves the file at the start of its data.
    let mut section = |file: &mut File, magic: [u8; 4]| {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0; 8];
        file.read_exact(&mut head).ok()?;
        let [a, b, c, d, len @ ..] = head;
        let len = u32::from_le_bytes(len);
        at += 8 + u64::from(len);
        ([a, b, c, d] == magic && at <= size).then_some(len)
    };
    let names = section(&mut file, [0xD0, 0x17, 0xF6, 0x71])?;
    let len = section(&mut file, [0xBE, 0x12, 0x48, 0x1F])?;
    if names == 0 || len > MAX_ABOUT {
        return None;
    }
    let mut about = vec![0; len as usize];
    file.read_exact(&mut about).ok()?;
    section(&mut file, [0x17, 0xB8, 0x81, 0x1B])?;
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut end = Vec::new();
    file.take(5).read_to_end(&mut end).ok()?;
    let fields = Fields::read(&about)?;
    let ok = end == [0xAB, 0x15, 0xC4, 0x32]
        && fields.0 == Some(depot.into())
        && fields.1 == Some(manifest)
        && !fields.2;
    ok.then_some(())
}

/// Depot, manifest, and whether the names of the files are encrypted.
struct Fields(Option<u64>, Option<u64>, bool);

impl Fields {
    /// `None` unless `bytes` is a well-formed protobuf message.
    fn read(mut bytes: &[u8]) -> Option<Self> {
        let mut found = Fields(None, None, false);
        while !bytes.is_empty() {
            let key = varint(&mut bytes)?;
            let value = match key & 7 {
                0 => varint(&mut bytes)?,
                1 => u64::from_le_bytes(*bytes.split_off(..8)?.as_array()?),
                2 => {
                    let len = usize::try_from(varint(&mut bytes)?).ok()?;
                    bytes.split_off(..len)?;
                    // None of the three fields is a text.
                    if matches!(key >> 3, 1 | 2 | 4) {
                        return None;
                    }
                    0
                }
                5 => u32::from_le_bytes(*bytes.split_off(..4)?.as_array()?).into(),
                _ => return None,
            };
            match key >> 3 {
                0 => return None,
                1 => found.0 = Some(value),
                2 => found.1 = Some(value),
                4 => found.2 |= value != 0,
                _ => {}
            }
        }
        Some(found)
    }
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.split_off_first()?;
        value |= u64::from(byte & 0x7F) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// What the core keeps about an installed app: names with a text or a list, in quotes and braces.
/// No `Debug`: it names a game.
pub(crate) struct Acf(Vec<(String, Item)>);

enum Item {
    Text(String),
    List(Vec<(String, Item)>),
}

impl Acf {
    pub fn read(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        let file = File::open(path).ok()?;
        file.take(MAX_ACF + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_ACF {
            return None;
        }
        Self::parse(std::str::from_utf8(&bytes).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut rest = text;
        let mut root = list(&mut rest, 0)?;
        match root.pop() {
            Some((name, Item::List(items)))
                if root.is_empty() && name.eq_ignore_ascii_case("AppState") =>
            {
                Some(Acf(items))
            }
            _ => None,
        }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match get(&self.0, name)? {
            Item::Text(text) => Some(text),
            Item::List(_) => None,
        }
    }

    pub fn number(&self, name: &str) -> Option<u64> {
        digits(self.text(name)?)
    }

    /// Every depot with its manifest. `None` if one of them has none.
    pub fn depots(&self) -> Option<Vec<(u32, u64)>> {
        let Item::List(items) = get(&self.0, "InstalledDepots")? else {
            return None;
        };
        if items.len() > MAX_MANIFESTS {
            return None;
        }
        let mut seen = HashSet::new();
        items
            .iter()
            .map(|(depot, item)| {
                let depot = u32::try_from(digits(depot)?).ok()?;
                let Item::List(about) = item else {
                    return None;
                };
                let Item::Text(manifest) = get(about, "manifest")? else {
                    return None;
                };
                let manifest = digits(manifest)?;
                (manifest != 0 && seen.insert(depot)).then_some((depot, manifest))
            })
            .collect()
    }
}

/// `None` also if the name is there twice.
fn get<'a>(items: &'a [(String, Item)], name: &str) -> Option<&'a Item> {
    let mut found = items.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
    let (_, item) = found.next()?;
    found.next().is_none().then_some(item)
}

fn digits(text: &str) -> Option<u64> {
    let ok = text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| ok)
}

/// Reads up to the closing brace, or at depth 0 up to the end of the text.
fn list(rest: &mut &str, depth: u32) -> Option<Vec<(String, Item)>> {
    let mut items = Vec::new();
    loop {
        *rest = rest.trim_ascii_start();
        if depth == 0 && rest.is_empty() {
            return Some(items);
        }
        if let Some(after) = rest.strip_prefix('}') {
            *rest = after;
            return (depth > 0).then_some(items);
        }
        let name = quoted(rest)?;
        *rest = rest.trim_ascii_start();
        let item = if let Some(after) = rest.strip_prefix('{') {
            *rest = after;
            // Not deeper than any real file, so that a broken one cannot use up the stack.
            if depth == 8 {
                return None;
            }
            Item::List(list(rest, depth + 1)?)
        } else {
            Item::Text(quoted(rest)?)
        };
        items.push((name, item));
    }
}

fn quoted(rest: &mut &str) -> Option<String> {
    let mut chars = rest.strip_prefix('"')?.chars();
    let mut text = String::new();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => text.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                c @ ('\\' | '"') => c,
                _ => return None,
            }),
            '\0' => return None,
            c => text.push(c),
        }
    }
    *rest = chars.as_str();
    Some(text)
}

/// Made-up files of an installed app, for the tests of this crate.
#[cfg(test)]
pub(crate) mod fake {
    use std::fs;
    use std::path::Path;

    pub const DEPOTS: [(u32, u64); 2] = [(11, 7_000_000_000_000_000_001), (12, 5)];

    /// `extra` goes behind the entries that every app has.
    pub fn acf(app: u32, dir: &str, depots: &[(u32, u64)], extra: &str) -> String {
        let depots: String = depots
            .iter()
            .map(|(d, m)| format!("\t\t\"{d}\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"{m}\"\n\t\t\t\"size\"\t\t\"9\"\n\t\t}}\n"))
            .collect();
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app}\"\n\t\"name\"\t\t\"A \\\"B\\\" {{\"\n\
             \t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"buildid\"\t\t\"3\"\n\
             \t\"SizeOnDisk\"\t\t\"1000\"\n\t\"InstalledDepots\"\n\t{{\n{depots}\t}}\n{extra}}}\n"
        )
    }

    /// Fields 1, 2 and 4 of the part that describes a manifest, and one of each other kind.
    pub fn about(depot: u32, manifest: u64, encrypted: Option<u8>) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (key, mut n) in [(8, u64::from(depot)), (16, manifest), (24, 1_700_000_000)] {
            bytes.push(key);
            while n >= 0x80 {
                bytes.push(n as u8 | 0x80);
                n >>= 7;
            }
            bytes.push(n as u8);
        }
        bytes.extend(encrypted.iter().flat_map(|&e| [0x20, e]));
        bytes.extend([
            0x3A, 2, 0x20, 1, 0x45, 1, 2, 3, 4, 0x49, 1, 2, 3, 4, 5, 6, 7, 8,
        ]);
        bytes
    }

    pub fn sections(parts: [&[u8]; 3]) -> Vec<u8> {
        let magics = [
            [0xD0, 0x17, 0xF6, 0x71],
            [0xBE, 0x12, 0x48, 0x1F],
            [0x17, 0xB8, 0x81, 0x1B],
        ];
        let mut bytes = Vec::new();
        for (magic, part) in magics.into_iter().zip(parts) {
            bytes.extend(magic);
            bytes.extend((part.len() as u32).to_le_bytes());
            bytes.extend(part);
        }
        bytes.extend([0xAB, 0x15, 0xC4, 0x32]);
        bytes
    }

    pub fn manifest(depot: u32, manifest: u64) -> Vec<u8> {
        sections([b"some names", &about(depot, manifest, Some(0)), b"sig"])
    }

    /// Writes everything that an installed app has. `steam` also stands for the library folder.
    pub fn install(steam: &Path, app: u32, dir: &str) {
        let apps = steam.join("steamapps");
        fs::create_dir_all(apps.join("common").join(dir)).unwrap();
        fs::write(apps.join(super::acf_name(app)), acf(app, dir, &DEPOTS, "")).unwrap();
        fs::create_dir_all(steam.join("depotcache")).unwrap();
        for (d, m) in DEPOTS {
            let name = format!("depotcache/{d}_{m}.manifest");
            fs::write(steam.join(name), manifest(d, m)).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use std::cell::RefCell;
    use std::process::Command;

    const NOW: Now = Now {
        reach: Reach::Change,
        signed_in: true,
        games: Some(0),
    };
    const GIB: u64 = 1 << 30;

    /// Answers of a core that allows everything that fits to its state.
    struct Fake {
        state: Option<u32>,
        type_known: bool,
        licence: bool,
        folders: Vec<Folder>,
        needed: u64,
        dir: Option<String>,
        removable: Result<(), Why>,
        /// The state after the look at the disk.
        later: Option<u32>,
        broken: bool,
        asked: RefCell<Vec<&'static str>>,
    }

    impl Fake {
        fn new(state: u32) -> Self {
            let folder = |index, free| Folder {
                index,
                usable: true,
                free,
                total: 100 * GIB,
                path: format!(r"D:\{index}"),
            };
            Fake {
                state: Some(state),
                type_known: true,
                licence: false,
                folders: vec![folder(0, 0), folder(2, 22 * GIB)],
                needed: 20 * GIB,
                dir: Some(r"D:\2\steamapps\common\Game".to_owned()),
                removable: Ok(()),
                later: Some(state),
                broken: false,
                asked: RefCell::default(),
            }
        }

        fn answer<T>(&self, name: &'static str, value: T) -> Result<T, CoreError> {
            self.asked.borrow_mut().push(name);
            match self.broken {
                true => Err(CoreError::Busy),
                false => Ok(value),
            }
        }
    }

    impl Ask for Fake {
        fn state(&self, _: u32) -> Result<Option<u32>, CoreError> {
            let late = self.asked.borrow().contains(&"removable");
            self.answer("state", if late { self.later } else { self.state })
        }
        fn type_known(&self, _: u32) -> Result<bool, CoreError> {
            self.answer("type", self.type_known)
        }
        fn has_licence(&self, _: u32) -> Result<bool, CoreError> {
            self.answer("licence", self.licence)
        }
        fn folders(&self) -> Result<Vec<Folder>, CoreError> {
            self.answer("folders", self.folders.clone())
        }
        fn needed(&self, _: u32) -> Result<u64, CoreError> {
            self.answer("needed", self.needed)
        }
        fn on_disk(&self, _: u32) -> Result<u64, CoreError> {
            self.answer("on disk", 5)
        }
        fn install_dir(&self, _: u32) -> Result<Option<String>, CoreError> {
            self.answer("dir", self.dir.clone())
        }
        fn removable(&self, _: u32) -> Check {
            self.answer("removable", ())?;
            self.removable.map_err(No::Why)
        }
    }

    const INSTALL: Order = Order::Install { app: 10, folder: 2 };

    fn why(order: &Order, now: Now, fake: &Fake) -> Why {
        match check(order, now, fake) {
            Ok(()) => Why::None,
            Err(No::Why(why)) => why,
            Err(No::Core(_)) => panic!("an error"),
        }
    }

    #[test]
    fn what_every_order_needs() {
        let orders = [
            (INSTALL, 0),
            (Order::Go(10), 6),
            (Order::Verify(10), 4),
            (Order::Uninstall(10), 4),
            (Order::Limit(5), 0),
        ];
        for (order, state) in orders {
            let fake = Fake::new(state);
            assert_eq!(why(&order, NOW, &fake), Why::None);
            fake.asked.borrow_mut().clear();
            let games = |games| Now { games, ..NOW };
            let reach = |reach| Now { reach, ..NOW };
            let out = Now {
                signed_in: false,
                ..NOW
            };
            for (now, want) in [
                (reach(Reach::None), Why::Unsupported),
                (reach(Reach::Hold), Why::Unsupported),
                (out, Why::SignedOut),
                (games(Some(1)), Why::GameRuns),
                (games(None), Why::GameRuns),
            ] {
                assert_eq!(why(&order, now, &fake), want);
            }
            assert!(fake.asked.borrow().is_empty(), "nothing else is asked");
        }
    }

    #[test]
    fn install_checks_each_alone_and_in_order() {
        // Each of these makes one check fail.
        type Damage = fn(&mut Fake);
        let breaks: [(Damage, Why); 6] = [
            (|f| f.type_known = false, Why::State),
            (|f| f.state = Some(2), Why::State),
            (|f| f.licence = true, Why::Eula),
            (|f| f.folders[1].usable = false, Why::Folder),
            (|f| f.needed = 0, Why::NoSize),
            (|f| f.folders[1].free = 22 * GIB - 1, Why::Space),
        ];
        for (i, (damage, want)) in breaks.iter().enumerate() {
            let mut fake = Fake::new(1);
            damage(&mut fake);
            assert_eq!(why(&INSTALL, NOW, &fake), *want, "alone: {i}");
            // The first failure is the one that is told.
            for (later, _) in &breaks[i..] {
                later(&mut fake);
            }
            assert_eq!(why(&INSTALL, NOW, &fake), *want, "first: {i}");
        }
        for state in [2, 4, 5, 6, 0x10, 0x40, 0x200, 0x400, 0x402, 0x800] {
            assert_eq!(
                why(&INSTALL, NOW, &Fake::new(state)),
                Why::State,
                "{state:#x}"
            );
        }
        let mut fake = Fake::new(0);
        fake.state = None;
        assert_eq!(why(&INSTALL, NOW, &fake), Why::State);
        for folder in [1, 3, u16::MAX] {
            let order = Order::Install { app: 10, folder };
            assert_eq!(why(&order, NOW, &Fake::new(0)), Why::Folder);
        }
        let order = Order::Install { app: 10, folder: 0 };
        assert_eq!(
            why(&order, NOW, &Fake::new(0)),
            Why::Space,
            "not the other one"
        );
    }

    #[test]
    fn room_for_an_install() {
        assert!(fits(100, 105 + GIB) && !fits(100, 104 + GIB));
        assert!(fits(1, 1 + GIB) && !fits(1, GIB));
        assert!(!fits(u64::MAX, u64::MAX) && !fits(u64::MAX - GIB, u64::MAX));
    }

    #[test]
    fn states_for_go_verify_and_uninstall() {
        let ok = |order, state| why(&order, NOW, &Fake::new(state)) == Why::None;
        for bit in (0..32).map(|i| 1u32 << i) {
            let go = [2, 0x10, 0x200, 0x400].contains(&bit);
            assert_eq!(ok(Order::Go(10), bit), go, "{bit:#x}");
            assert_eq!(ok(Order::Go(10), 4 | bit), go, "{bit:#x}");
            assert!(!ok(Order::Go(10), 2 | 0x800));
            let verify = bit & 0x6F901 == 0;
            assert_eq!(ok(Order::Verify(10), 4 | bit), verify, "{bit:#x}");
            let uninstall = bit & 0x6F9E3 == 0;
            assert_eq!(ok(Order::Uninstall(10), 4 | bit), uninstall, "{bit:#x}");
            if bit != 4 {
                assert!(!ok(Order::Verify(10), bit) && !ok(Order::Uninstall(10), bit));
            }
        }
        for order in [Order::Go(10), Order::Verify(10), Order::Uninstall(10)] {
            let mut fake = Fake::new(6);
            fake.state = None;
            assert_eq!(why(&order, NOW, &fake), Why::State);
        }
    }

    #[test]
    fn going_on_with_an_install_needs_the_licence_check() {
        let mut fake = Fake::new(0x402);
        fake.licence = true;
        assert_eq!(why(&Order::Go(10), NOW, &fake), Why::Eula);
        // Whoever has it installed has accepted it.
        fake.state = Some(6);
        assert_eq!(why(&Order::Go(10), NOW, &fake), Why::None);
    }

    #[test]
    fn the_disk_has_the_last_word_about_an_uninstall() {
        for want in [Why::Folder, Why::Shared, Why::Files] {
            let mut fake = Fake::new(4);
            fake.removable = Err(want);
            assert_eq!(why(&Order::Uninstall(10), NOW, &fake), want);
            // The state comes first.
            fake.asked.borrow_mut().clear();
            fake.state = Some(6);
            assert_eq!(why(&Order::Uninstall(10), NOW, &fake), Why::State);
        }
        let mut fake = Fake::new(4);
        fake.later = Some(0x104);
        assert_eq!(why(&Order::Uninstall(10), NOW, &fake), Why::State);
    }

    #[test]
    fn limits_of_the_speed_limit() {
        let fake = Fake::new(0);
        for (kbps, want) in [
            (0, Why::None),
            (100_000_000, Why::None),
            (LIMIT_OF_STEAM, Why::None),
            (100_000_001, Why::State),
            (u32::MAX - 1, Why::State),
        ] {
            assert_eq!(why(&Order::Limit(kbps), NOW, &fake), want);
        }
    }

    #[test]
    fn an_error_of_the_core_is_not_a_no() {
        for order in [INSTALL, Order::Go(1), Order::Verify(1), Order::Uninstall(1)] {
            let mut fake = Fake::new(4);
            fake.broken = true;
            assert_eq!(check(&order, NOW, &fake), Err(No::Core(CoreError::Busy)));
        }
        let mut fake = Fake::new(4);
        fake.broken = true;
        assert!(facts(1, NOW, &fake, &|_, _| true).is_err());
    }

    fn look(fake: &Fake, now: Now, open: bool) -> (u8, Why, u64, u64, bool) {
        let f = facts(10, now, fake, &|_, _| open).ok().unwrap();
        assert_eq!(Some(f.state), fake.state);
        (f.can, f.why, f.needed, f.on_disk, !f.path.is_empty())
    }

    #[test]
    fn facts_say_what_can_be_done() {
        let size = 20 * GIB;
        let both = CAN_VERIFY | CAN_UNINSTALL;
        for (state, want) in [
            (0, (CAN_INSTALL, Why::None, size, 0, false)),
            (1, (CAN_INSTALL, Why::None, size, 0, false)),
            (4, (both, Why::None, 0, 5, true)),
            (6, (CAN_VERIFY | CAN_UPDATE, Why::State, 0, 5, true)),
            (0x14, (both | CAN_UPDATE, Why::None, 0, 5, true)),
            (0x402, (CAN_UPDATE, Why::None, size, 0, true)),
            (0x104, (0, Why::State, 0, 5, true)),
            (0x40, (0, Why::State, size, 0, false)),
        ] {
            assert_eq!(look(&Fake::new(state), NOW, true), want, "{state:#x}");
        }
        // Any folder will do, but one of them has to.
        let mut fake = Fake::new(0);
        fake.folders.pop();
        assert_eq!(look(&fake, NOW, true).1, Why::Space);
        fake.folders[0].usable = false;
        assert_eq!(look(&fake, NOW, true).1, Why::Folder);

        let mut fake = Fake::new(4);
        fake.removable = Err(Why::Files);
        assert_eq!(look(&fake, NOW, true), (CAN_VERIFY, Why::Files, 0, 5, true));
    }

    #[test]
    fn facts_with_a_shut_gate_or_a_running_game() {
        let playing = Now {
            games: Some(1),
            ..NOW
        };
        for state in [0, 4, 0x402] {
            let fake = Fake::new(state);
            let (can, why, ..) = look(&fake, NOW, false);
            assert_eq!((can, why), (0, Why::Unsupported));
            let (can, why, ..) = look(&fake, playing, true);
            assert_eq!((can, why), (0, Why::GameRuns));
            assert!(!fake.asked.borrow().contains(&"removable"), "takes time");
        }
        let hold = Now {
            reach: Reach::Hold,
            ..NOW
        };
        let fake = Fake::new(4);
        assert_eq!(look(&fake, hold, true), (0, Why::Unsupported, 0, 0, false));
        assert_eq!(*fake.asked.borrow(), ["state"]);
    }

    /// A folder of Steam with one installed app, and what `removable` says after `damage`.
    fn removable_after(damage: impl FnOnce(&Path)) -> Result<(), Why> {
        let steam = TempDir::new();
        fake::install(&steam, 10, "Game");
        damage(&steam);
        let dir = steam.join(r"steamapps\common\Game");
        removable(&steam, steam.to_str().unwrap(), dir.to_str().unwrap(), 10)
    }

    const ACF: &str = r"steamapps\appmanifest_10.acf";

    #[test]
    fn an_app_with_all_its_files_is_removable() {
        assert_eq!(removable_after(|_| {}), Ok(()));
        // Other games in the same library folder, one of them gone from the disk.
        let others = |steam: &Path| {
            fake::install(steam, 20, "Game 2");
            let gone = fake::acf(30, "Gam", &fake::DEPOTS, "");
            fs::write(steam.join(r"steamapps\appmanifest_30.acf"), gone).unwrap();
            fs::write(steam.join(r"steamapps\appmanifest_30.acf.tmp"), "").unwrap();
            fs::write(steam.join(r"steamapps\libraryfolders.vdf"), "").unwrap();
        };
        assert_eq!(removable_after(others), Ok(()));
    }

    #[test]
    fn where_the_folder_of_a_game_may_be() {
        let name = |library, dir| game_folder(library, dir).map(str::to_owned);
        let good = Some("Game".to_owned());
        for (library, dir) in [
            (r"D:\S", r"D:\S\steamapps\common\Game"),
            (r"d:\s\", r"D:\S\SteamApps\Common\Game"),
            (r"D:/S", r"D:\S/steamapps\common/Game"),
            (r"D:\", r"D:\steamapps\common\Game"),
            (r"\\pc\S", r"\\pc\S\steamapps\common\Game"),
        ] {
            assert_eq!(name(library, dir), good, "{dir}");
        }
        for (library, dir) in [
            (r"D:\S", r"D:\"),
            (r"D:\S", r"D:\S"),
            (r"D:\S", r"D:\S\steamapps"),
            (r"D:\S", r"D:\S\steamapps\common"),
            (r"D:\S", r"D:\S\steamapps\common\"),
            (r"D:\S", r"D:\S\steamapps\common\Game\"),
            (r"D:\S", r"D:\S\steamapps\common\Game\bin"),
            (r"D:\S", r"D:\S\steamapps\common\."),
            (r"D:\S", r"D:\S\steamapps\common\.."),
            (r"D:\S", r"D:\S\steamapps\common\.. "),
            (r"D:\S", r"D:\S\steamapps\common\..\Game"),
            (r"D:\S", r"D:\S\steamapps\common\Game:x"),
            (r"D:\S", r"D:\S\steamapps\music\Game"),
            (r"D:\S", r"D:\T\steamapps\common\Game"),
            (r"D:\S\..\T", r"D:\S\..\T\steamapps\common\Game"),
            (r"D:\S", r"D:\S\\steamapps\common\Game"),
            (r"S", r"S\steamapps\common\Game"),
            ("", r"\steamapps\common\Game"),
            ("", ""),
            (r"D:\S", "Game"),
        ] {
            assert_eq!(name(library, dir), None, "{dir}");
        }
    }

    #[test]
    fn a_missing_folder_a_file_and_a_link_are_refused() {
        let game = r"steamapps\common\Game";
        let gone = |steam: &Path| fs::remove_dir(steam.join(game)).unwrap();
        assert_eq!(removable_after(gone), Err(Why::Folder));
        let file = |steam: &Path| {
            gone(steam);
            fs::write(steam.join(game), "").unwrap();
        };
        assert_eq!(removable_after(file), Err(Why::Folder));
        // A junction, because a link would need special rights.
        let junction = |steam: &Path| {
            gone(steam);
            fs::create_dir(steam.join("elsewhere")).unwrap();
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/j"])
                .args([steam.join(game), steam.join("elsewhere")])
                .output()
                .unwrap();
            assert!(made.status.success());
            assert!(steam.join(game).is_dir());
        };
        assert_eq!(removable_after(junction), Err(Why::Folder));
    }

    #[test]
    fn a_folder_that_two_games_share_is_refused() {
        let other = |text: String| {
            removable_after(|steam| {
                fs::write(steam.join(r"steamapps\AppManifest_20.ACF"), text).unwrap();
            })
        };
        let named = |dir: &str| other(fake::acf(20, dir, &[], ""));
        for dir in [
            "Game",
            "GAME",
            "Game.",
            "Game ",
            r"Game\\bin",
            "Game/bin",
            "",
            ".",
            "..",
            r"..\\common\\Game",
            r"D:\\Game",
            r"\\Game",
        ] {
            assert_eq!(named(dir), Err(Why::Shared), "{dir:?}");
        }
        assert_eq!(named("Other"), Ok(()));
        // One that cannot be read could name the same folder.
        for text in ["", "\"AppState\"\n{\n", "\"AppState\"\n{\n}\n"] {
            assert_eq!(other(text.to_owned()), Err(Why::Shared), "{text:?}");
        }
        // Another name for the same place.
        let junction = |steam: &Path| {
            let common = steam.join(r"steamapps\common");
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/j"])
                .args([common.join("Other"), common.join("Game")])
                .output()
                .unwrap();
            assert!(made.status.success());
            let text = fake::acf(20, "Other", &[], "");
            fs::write(steam.join(r"steamapps\appmanifest_20.acf"), text).unwrap();
        };
        assert_eq!(removable_after(junction), Err(Why::Shared));
    }

    #[test]
    fn the_file_of_the_app_must_be_as_expected() {
        let with = |text: String| removable_after(|s| fs::write(s.join(ACF), text).unwrap());
        let good = |extra: &str| fake::acf(10, "Game", &fake::DEPOTS, extra);
        assert_eq!(with(good("")), Ok(()));
        assert_eq!(with(good("\t\"More\"\n\t{\n\t}\n")), Ok(()));
        let files = Err(Why::Files);
        let gone = removable_after(|s| fs::remove_file(s.join(ACF)).unwrap());
        assert_eq!(gone, files);

        let text = good("");
        // The last byte is a line break, which nobody misses.
        for len in 0..text.len() - 2 {
            assert_eq!(with(text[..len].to_owned()), files, "cut at {len}");
        }
        assert_eq!(with(fake::acf(11, "Game", &fake::DEPOTS, "")), files);
        assert_eq!(with(fake::acf(10, "Game2", &fake::DEPOTS, "")), files);
        assert_eq!(with(fake::acf(10, "Game", &[], "")), files, "no depot");
        assert_eq!(
            with(good("\t\"InstalledDepots\"\n\t{\n\t}\n")),
            files,
            "two lists"
        );
        assert_eq!(with(good("\t\"appid\"\t\"10\"\n")), files, "two numbers");
        for (from, to) in [
            ("InstalledDepots", "Depots"),
            ("AppState", "App"),
            ("\"manifest\"", "\"manifests\""),
            ("\"5\"", "\"x\""),
            ("\"5\"", "\"\""),
            ("\"5\"", "\"+5\""),
            ("\"5\"", "\"0\""),
            ("\"5\"", "\"-5\""),
            ("\"5\"", "\"99999999999999999999\""),
            ("\"5\"", "\"5/../5\""),
            ("\"12\"", "\"11\""),
            ("\"12\"", "\"4294967308\""),
            ("\"appid\"\t\t\"10\"", "\"appid\"\t\t\"\""),
            ("\\\"B", "\\q"),
            ("{\n\t\"appid", "{\n}\n{\n\t\"appid"),
            ("\"size\"", "size"),
        ] {
            assert!(text.contains(from));
            assert_eq!(with(text.replacen(from, to, 1)), files, "{from} {to}");
        }
        assert_eq!(with(format!("{text}\"More\" \"1\"")), files);
        assert_eq!(with(format!("{text}}}")), files);

        let mut bytes = text.clone().into_bytes();
        bytes[30] = 0xFF;
        let broken = removable_after(|s| fs::write(s.join(ACF), &bytes).unwrap());
        assert_eq!(broken, files, "no UTF-8");
    }

    #[test]
    fn size_and_depth_of_the_file_have_a_limit() {
        let text = fake::acf(10, "Game", &fake::DEPOTS, "");
        for (size, ok) in [(MAX_ACF, true), (MAX_ACF + 1, false)] {
            let text = text.clone() + &" ".repeat(size as usize - text.len());
            let result = removable_after(|s| fs::write(s.join(ACF), text).unwrap());
            assert_eq!(result.is_ok(), ok);
        }
        let nested = |n| {
            format!(
                "\"AppState\"{}{}",
                "{\"a\"".repeat(n),
                "\"\"".to_owned() + &"}".repeat(n)
            )
        };
        assert!(Acf::parse(&nested(8)).is_some());
        assert!(Acf::parse(&nested(9)).is_none());
        assert!(Acf::parse(&nested(200_000)).is_none());

        let depots = |n: u32| (1..=n).map(|d| (d, 1)).collect::<Vec<_>>();
        let count = |n| {
            let acf = Acf::parse(&fake::acf(10, "Game", &depots(n), "")).unwrap();
            acf.depots().map(|d| d.len())
        };
        assert_eq!((count(512), count(513)), (Some(512), None));
    }

    #[test]
    fn values_of_the_file() {
        let acf = Acf::parse(&fake::acf(10, r"A\\B", &fake::DEPOTS, "")).unwrap();
        assert_eq!(acf.text("INSTALLDIR"), Some(r"A\B"));
        assert_eq!(acf.text("name"), Some("A \"B\" {"));
        assert_eq!(acf.number("buildid"), Some(3));
        assert_eq!(
            (acf.number("name"), acf.text("InstalledDepots")),
            (None, None)
        );
        assert_eq!(acf.depots().unwrap(), fake::DEPOTS);
    }

    #[test]
    fn every_manifest_must_be_there_and_whole() {
        let (depot, id) = fake::DEPOTS[1];
        let with = |bytes: &[u8]| {
            removable_after(|s| {
                let name = format!("depotcache/{depot}_{id}.manifest");
                fs::write(s.join(name), bytes).unwrap();
            })
        };
        let files = Err(Why::Files);
        for (d, m) in fake::DEPOTS {
            let gone = |s: &Path| {
                fs::remove_file(s.join(format!("depotcache/{d}_{m}.manifest"))).unwrap();
            };
            assert_eq!(removable_after(gone), files);
        }
        let good = fake::manifest(depot, id);
        assert_eq!(with(&good), Ok(()));
        for len in 0..good.len() {
            assert_eq!(with(&good[..len]), files, "cut at {len}");
        }
        assert_eq!(with(&[&good[..], &[0]].concat()), files, "too long");
        assert_eq!(with(&vec![0; good.len()]), files);

        // Every byte that divides the file.
        let about = fake::about(depot, id, Some(0));
        let second = 8 + 10;
        let third = second + 8 + about.len();
        let end = third + 8 + 3;
        for at in [0, second, third]
            .into_iter()
            .flat_map(|s| s..s + 8)
            .chain(end..end + 4)
        {
            let mut bytes = good.clone();
            bytes[at] ^= 1;
            assert_eq!(with(&bytes), files, "byte {at}");
        }

        let ab = |about: &[u8]| with(&fake::sections([b"names", about, b""]));
        assert_eq!(ab(&fake::about(depot, id, None)), Ok(()), "not encrypted");
        assert_eq!(ab(&fake::about(depot, id, Some(1))), files, "encrypted");
        let twice = [fake::about(depot, id, Some(1)), vec![0x20, 0]].concat();
        assert_eq!(ab(&twice), files);
        assert_eq!(
            ab(&[about.clone(), vec![0x22, 0]].concat()),
            files,
            "another kind"
        );
        assert_eq!(
            ab(&fake::about(depot + 1, id, None)),
            files,
            "another depot"
        );
        assert_eq!(
            ab(&fake::about(depot, id + 1, None)),
            files,
            "another manifest"
        );
        assert_eq!(ab(&[]), files);
        assert_eq!(ab(&[about.clone(), vec![0x23]].concat()), files, "a group");
        assert_eq!(
            ab(&[about.clone(), vec![0x3A, 5]].concat()),
            files,
            "cut text"
        );
        assert_eq!(ab(&[0x80; 20]), files, "endless number");
        let long = [about.clone(), vec![0x3A, 0x80, 0x80, 0x04], vec![0; 65_536]].concat();
        assert_eq!(ab(&long), files, "too long");
        assert_eq!(with(&fake::sections([b"", &about, b""])), files, "no names");
    }
}
