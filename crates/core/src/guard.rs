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
use hushwisp_ipc::{
    Act, Folder, Reach, Why, CAN_INSTALL, CAN_UNINSTALL, CAN_UPDATE, CAN_VERIFY, LIMIT_OF_STEAM,
};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};

/// The core is busy with the app, or something about it is unclear.
const NO_VERIFY: u32 = 0x6F901;
pub(crate) const NO_UNINSTALL: u32 = 0x6F9E3;
const MAX_LIMIT_KBPS: u32 = 100_000_000;
/// Kept free beside the size of the game and 5% of it.
const RESERVE: u64 = 1 << 30;

const MAX_ACF: u64 = 1 << 20;
const MAX_MANIFESTS: usize = 512;
/// The part of a manifest that describes it. In truth a few dozen bytes.
const MAX_ABOUT: u32 = 64 * 1024;
/// How much of the lists of one app is read in full before an uninstall, and for how long. A
/// takeover waits for it, and has to end within 5 s, of which it needs up to 2.5 s itself. Real
/// apps stay below 16 MiB, which takes a small part of a second.
const MAX_READ: u64 = 64 << 20;
const MAX_READ_TIME: Duration = Duration::from_secs(1);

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
    /// Whether the app has a licence agreement that is not accepted, or a DLC that would come with
    /// it has any. Also true if it cannot be found out.
    fn has_licence(&self, app: u32) -> Result<bool, CoreError>;
    /// Whether the core uninstalls another app when an install or update of this one is finished.
    /// Also true if it cannot be found out.
    fn replaces(&self, app: u32) -> Result<bool, CoreError>;
    /// Whether the folder that the app would get belongs to another app or leads elsewhere. Also true
    /// if it cannot be found out.
    fn taken(&self, app: u32, folder: &Folder) -> Result<bool, CoreError>;
    fn folders(&self) -> Result<Vec<Folder>, CoreError>;
    /// Bytes for an install, 0 if unknown.
    fn needed(&self, app: u32) -> Result<u64, CoreError>;
    /// Bytes of an install, 0 if unknown.
    fn on_disk(&self, app: u32) -> Result<u64, CoreError>;
    fn install_dir(&self, app: u32) -> Result<Option<String>, CoreError>;
    /// Would an uninstall delete the files of this app and nothing else? `thorough` also looks for
    /// damage inside the lists of its files, which takes longer.
    fn removable(&self, app: u32, thorough: bool) -> Check;
}

/// All checks for `order`, in the order of the spec.
pub(crate) fn check(order: &Order, now: Now, ask: &dyn Ask) -> Check {
    common(now)?;
    match *order {
        Order::Install { app, folder } => install(app, Some(folder), ask),
        Order::Go(app) => go(app, ask),
        Order::Verify(app) => verify(app, ask),
        Order::Uninstall(app) => uninstall(app, true, ask),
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
    need(!ask.replaces(app)?, Why::Unsupported)?;
    let mut folders = Vec::new();
    for f in ask.folders()? {
        let wanted = f.usable && folder.is_none_or(|index| f.index == index);
        if wanted && !ask.taken(app, &f)? {
            folders.push(f);
        }
    }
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
    need(!ask.replaces(app)?, Why::Unsupported)
}

fn installed_and_none_of(bits: u32, app: u32, ask: &dyn Ask) -> Check {
    let state = ask.state(app)?.unwrap_or(0);
    need(
        state & STATE_INSTALLED != 0 && state & bits == 0,
        Why::State,
    )
}

fn verify(app: u32, ask: &dyn Ask) -> Check {
    installed_and_none_of(NO_VERIFY, app, ask)?;
    need(!ask.replaces(app)?, Why::Unsupported)
}

fn uninstall(app: u32, thorough: bool, ask: &dyn Ask) -> Check {
    installed_and_none_of(NO_UNINSTALL, app, ask)?;
    ask.removable(app, thorough)?;
    // The look at the disk can have taken a while.
    installed_and_none_of(NO_UNINSTALL, app, ask)
}

/// The checks for an uninstall, without the search for damage.
pub(crate) fn may_uninstall(app: u32, ask: &dyn Ask) -> Result<bool, CoreError> {
    match uninstall(app, false, ask) {
        Ok(()) => Ok(true),
        Err(No::Why(_)) => Ok(false),
        Err(No::Core(error)) => Err(error),
    }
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
        attempt(Act::Uninstall, CAN_UNINSTALL, &|| {
            uninstall(app, false, ask)
        })?;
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

/// An installed app as the core has it.
pub(crate) struct Target<'a> {
    pub app: u32,
    /// Index of its library folder.
    pub folder: i32,
    /// Its own folder.
    pub dir: &'a str,
    pub build: u32,
}

/// The checks of `Ask::removable` on the disk, except for damage. `folders` are all library
/// folders. What is left to ask is in the result.
pub(crate) fn removable(steam: &Path, folders: &[Folder], of: &Target) -> Result<Files, Why> {
    let own = folders.iter().find(|f| i32::from(f.index) == of.folder);
    let own = own.filter(|f| f.usable).ok_or(Why::Folder)?;
    let name = game_folder(&own.path, of.dir).ok_or(Why::Folder)?;
    let meta = fs::symlink_metadata(of.dir).map_err(|_| Why::Folder)?;
    if !is_real_folder(&meta) {
        return Err(Why::Folder);
    }
    if !is_alone(folders, own, name, of) {
        return Err(Why::Shared);
    }
    let apps = Path::new(&own.path).join("steamapps");
    let files = files_known(steam, &apps, name, of.app).ok_or(Why::Files)?;
    // The core goes by what it has in memory. If that is not what the file says, we have looked at
    // the wrong lists.
    let state = files.acf.number("StateFlags").unwrap_or(0);
    let fits = state & u64::from(STATE_INSTALLED) != 0
        && state & u64::from(NO_UNINSTALL) == 0
        && files.acf.number("buildid") == Some(of.build.into());
    fits.then_some(files).ok_or(Why::Files)
}

/// May `app` with this `installdir` not be installed here? What an earlier install of it has left,
/// such as saves, is no reason: Steam goes on with it, too, and the question of the window says so.
pub(crate) fn taken(library: &str, name: &str, app: u32) -> bool {
    let normal = |c| matches!(c, Component::Normal(_));
    let clear = !name.is_empty()
        && plain(name) == name
        && !name.contains([':', '*', '?', '\0'])
        && Path::new(name).components().all(normal);
    let missing = |e: &std::io::Error| e.kind() == ErrorKind::NotFound;
    let apps = Path::new(library).join("steamapps");
    let top = |name: &str| plain(name.split(['\\', '/']).next().unwrap_or("")).to_lowercase();
    let elsewhere = |path: &Path| match fs::symlink_metadata(path) {
        Ok(meta) => !is_real_folder(&meta),
        Err(e) => !missing(&e),
    };
    let named = |entry: std::io::Result<fs::DirEntry>| {
        entry.map_or(true, |entry| {
            let file = entry.file_name().to_string_lossy().to_lowercase();
            is_acf(&file) && file != acf_name(app) && {
                let other = Acf::read(&entry.path());
                let other = other.as_ref().and_then(|acf| acf.text("installdir"));
                other.is_none_or(|other| top(other) == top(name))
            }
        })
    };
    let mut path = apps.join("common");
    let parts = Path::new(name).components();
    !clear
        || parts.into_iter().any(|part| {
            path.push(part);
            elsewhere(&path)
        })
        || match fs::read_dir(&apps) {
            Ok(mut entries) => entries.any(named),
            Err(e) => !missing(&e),
        }
}

fn is_real_folder(meta: &fs::Metadata) -> bool {
    let bits = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & bits == FILE_ATTRIBUTE_DIRECTORY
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
        && !name.is_empty()
        // Windows would look at another folder than the core, which turns this off.
        && plain(name) == name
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

/// Does no other app use the folder or the files of this one? No, if one of them cannot be read.
fn is_alone(folders: &[Folder], own: &Folder, name: &str, of: &Target) -> bool {
    let Ok(real) = fs::canonicalize(of.dir) else {
        return false;
    };
    folders.iter().all(|folder| {
        let own_name = (folder.index == own.index).then_some(name);
        let apps = Path::new(&folder.path).join("steamapps");
        match fs::read_dir(&apps) {
            Ok(entries) => entries.into_iter().all(|entry| {
                entry.is_ok_and(|entry| {
                    let file = entry.file_name().to_string_lossy().to_lowercase();
                    let ours = own_name.is_some() && file == acf_name(of.app);
                    !is_acf(&file) || ours || {
                        let acf = Acf::read(&entry.path());
                        acf.is_some_and(|acf| is_apart(&acf, &apps, own_name, &real, of.app))
                    }
                })
            }),
            // A drive that is not there.
            Err(e) => own_name.is_none() && e.kind() == ErrorKind::NotFound,
        }
    })
}

/// Has the app of `acf` nothing to do with `app` and its folder `real`? `name` is the name of that
/// folder if both apps are in the same library folder.
fn is_apart(acf: &Acf, apps: &Path, name: Option<&str>, real: &Path, app: u32) -> bool {
    // The core would delete nothing now, but later together with the other app.
    let needs_us = acf.sources().is_none_or(|sources| sources.contains(&app));
    let Some(other) = acf.text("installdir").filter(|_| !needs_us) else {
        return false;
    };
    let first = other.split(['\\', '/']).next().unwrap_or("");
    let unclear = plain(first).is_empty() || first.contains(':');
    // A folder inside ours is as bad as ours.
    if unclear || name.is_some_and(|name| same_text(plain(first), plain(name))) {
        return false;
    }
    // A short name or a link can lead to the same place, into it, or to a folder around it.
    [first, other].into_iter().all(
        |path| match fs::canonicalize(apps.join("common").join(path)) {
            Ok(path) => !path.starts_with(real) && !real.starts_with(&path),
            Err(e) => e.kind() == ErrorKind::NotFound,
        },
    )
}

pub(crate) fn acf_name(app: u32) -> String {
    format!("appmanifest_{app}.acf")
}

/// For a name in lower case.
pub(crate) fn is_acf(name: &str) -> bool {
    name.starts_with("appmanifest_") && name.ends_with(".acf")
}

/// What the file of an installed app says about its content.
pub(crate) struct Files {
    pub acf: Acf,
    depots: Vec<(u32, u64)>,
    /// The apps that lend it depots. The core uninstalls them too if they were only kept for this
    /// app: it ends the dependency first, and then looks for the bit `STATE_SHARED`.
    pub sources: Vec<u32>,
}

/// `Some` if every list of files is there from which the core learns what it may delete.
pub(crate) fn files_known(steam: &Path, apps: &Path, name: &str, app: u32) -> Option<Files> {
    let acf = Acf::read(&apps.join(acf_name(app)))?;
    let ours = acf.number("appid")? == u64::from(app) && same_text(acf.text("installdir")?, name);
    let (depots, sources) = (acf.depots()?, acf.sources()?);
    let whole = |of: &(u32, u64)| Manifest::open(steam, of).is_some();
    let ok = ours && !depots.is_empty() && !sources.contains(&app) && depots.iter().all(whole);
    ok.then_some(Files {
        acf,
        depots,
        sources,
    })
}

impl Files {
    /// Reads all lists and compares them with their checksums. The core does the same, and deletes
    /// the whole folder if it then cannot get a new list. False if it takes too long.
    pub fn undamaged(&self, steam: &Path) -> bool {
        self.sound(steam, MAX_READ, MAX_READ_TIME).is_some()
    }

    fn sound(&self, steam: &Path, mut left: u64, time: Duration) -> Option<()> {
        let start = Instant::now();
        let mut block = vec![0; 64 * 1024];
        for of in &self.depots {
            let mut manifest = Manifest::open(steam, of)?;
            // The checksum begins with the length.
            let len = 4 + u64::from(manifest.names);
            left = left.checked_sub(len)?;
            manifest.file.seek(SeekFrom::Start(4)).ok()?;
            let mut names = manifest.file.take(len);
            let mut crc = !0;
            loop {
                if start.elapsed() >= time {
                    return None;
                }
                match names.read(&mut block).ok()? {
                    0 => break,
                    n => crc = crc32(crc, &block[..n]),
                }
            }
            if names.limit() != 0 || manifest.crc != Some(u64::from(!crc)) {
                return None;
            }
        }
        Some(())
    }
}

/// The usual CRC-32, without the inversion before and after it.
fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 * 8 {
            let c = if i % 8 == 0 {
                i as u32 / 8
            } else {
                table[i / 8]
            };
            table[i / 8] = (c >> 1) ^ (0xEDB8_8320 * (c & 1));
            i += 1;
        }
        table
    };
    let step = |crc: u32, &b: &u8| TABLE[usize::from(crc as u8 ^ b)] ^ (crc >> 8);
    bytes.iter().fold(crc, step)
}

/// The list of files of one depot.
struct Manifest {
    file: File,
    /// Length of the section with the names.
    names: u32,
    crc: Option<u64>,
}

impl Manifest {
    /// `None` unless it is in the cache and complete. Only looks at how it is divided and at the
    /// part that describes it. The names themselves can be megabytes.
    fn open(steam: &Path, &(depot, manifest): &(u32, u64)) -> Option<Self> {
        let name = format!("{depot}_{manifest}.manifest");
        let mut file = File::open(steam.join("depotcache").join(name)).ok()?;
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
        (&mut file).take(5).read_to_end(&mut end).ok()?;
        let fields = Fields::read(&about)?;
        let ok = end == [0xAB, 0x15, 0xC4, 0x32]
            && fields.depot == Some(depot.into())
            && fields.manifest == Some(manifest)
            && !fields.encrypted;
        ok.then_some(Self {
            file,
            names,
            crc: fields.crc,
        })
    }
}

/// From the part that describes a manifest.
#[derive(Default)]
struct Fields {
    depot: Option<u64>,
    manifest: Option<u64>,
    /// The names of the files are encrypted.
    encrypted: bool,
    /// Of the names, if they are not encrypted.
    crc: Option<u64>,
}

impl Fields {
    /// `None` unless `bytes` is a well-formed protobuf message.
    fn read(mut bytes: &[u8]) -> Option<Self> {
        let mut found = Fields::default();
        while !bytes.is_empty() {
            let key = varint(&mut bytes)?;
            let value = match key & 7 {
                0 => varint(&mut bytes)?,
                1 => u64::from_le_bytes(*bytes.split_off(..8)?.as_array()?),
                2 => {
                    let len = usize::try_from(varint(&mut bytes)?).ok()?;
                    bytes.split_off(..len)?;
                    // None of the four fields is a text.
                    if matches!(key >> 3, 1 | 2 | 4 | 9) {
                        return None;
                    }
                    0
                }
                5 => u32::from_le_bytes(*bytes.split_off(..4)?.as_array()?).into(),
                _ => return None,
            };
            match key >> 3 {
                0 => return None,
                1 => found.depot = Some(value),
                2 => found.manifest = Some(value),
                4 => found.encrypted |= value != 0,
                9 => found.crc = Some(value),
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

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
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
                let depot = id(depot)?;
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

    /// The apps that lend depots to this one. `None` if the list has another form than expected.
    pub fn sources(&self) -> Option<Vec<u32>> {
        const NAME: &str = "SharedDepots";
        if !self.has(NAME) {
            return Some(Vec::new());
        }
        let Item::List(items) = get(&self.0, NAME)? else {
            return None;
        };
        let mut seen = HashSet::new();
        let mut sources = items
            .iter()
            .map(|(depot, item)| match item {
                Item::Text(app) if seen.insert(id(depot)?) => id(app),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        sources.sort_unstable();
        sources.dedup();
        Some(sources)
    }
}

/// `None` also if the name is there twice.
fn get<'a>(items: &'a [(String, Item)], name: &str) -> Option<&'a Item> {
    let mut found = items.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
    let (_, item) = found.next()?;
    found.next().is_none().then_some(item)
}

/// The number of an app or depot. The core writes them with a sign, so larger ones are refused.
fn id(text: &str) -> Option<u32> {
    let id = i32::try_from(digits(text)?).ok()?;
    u32::try_from(id).ok().filter(|&id| id != 0)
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

    pub const NAMES_CRC: u64 = 0x3CF5_BEF1;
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
        for (key, n) in [(8, u64::from(depot)), (16, manifest), (24, 1_700_000_000)] {
            bytes.extend(field(key, n));
        }
        bytes.extend(encrypted.iter().flat_map(|&e| [0x20, e]));
        bytes.extend([
            0x3A, 2, 0x20, 1, 0x45, 1, 2, 3, 4, 0x49, 1, 2, 3, 4, 5, 6, 7, 8,
        ]);
        bytes
    }

    pub fn field(key: u8, mut n: u64) -> Vec<u8> {
        let mut bytes = vec![key];
        while n >= 0x80 {
            bytes.push(n as u8 | 0x80);
            n >>= 7;
        }
        bytes.push(n as u8);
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
        // CRC-32 of 0A 00 00 00 and the names, by another program.
        let crc = field(0x48, NAMES_CRC);
        let about = [about(depot, manifest, Some(0)), crc].concat();
        sections([b"some names", &about, b"sig"])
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
        replaces: bool,
        /// The library folder in which something is in the way.
        taken: Option<u16>,
        removable: Result<(), Why>,
        damaged: bool,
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
                replaces: false,
                taken: None,
                removable: Ok(()),
                damaged: false,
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
        fn replaces(&self, _: u32) -> Result<bool, CoreError> {
            self.answer("replaces", self.replaces)
        }
        fn taken(&self, _: u32, folder: &Folder) -> Result<bool, CoreError> {
            self.answer("taken", self.taken == Some(folder.index))
        }
        fn removable(&self, _: u32, thorough: bool) -> Check {
            self.answer("removable", ())?;
            need(!(thorough && self.damaged), Why::Files)?;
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
        let breaks: [(Damage, Why); 8] = [
            (|f| f.type_known = false, Why::State),
            (|f| f.state = Some(2), Why::State),
            (|f| f.licence = true, Why::Eula),
            (|f| f.replaces = true, Why::Unsupported),
            (|f| f.folders[1].usable = false, Why::Folder),
            (|f| f.taken = Some(2), Why::Folder),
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
    fn an_app_that_replaces_another_one_is_left_alone() {
        for order in [INSTALL, Order::Go(10), Order::Verify(10)] {
            let state = [1, 6, 4][order.target().1 as usize - 1];
            let mut fake = Fake::new(state);
            assert_eq!(why(&order, NOW, &fake), Why::None);
            fake.replaces = true;
            assert_eq!(why(&order, NOW, &fake), Why::Unsupported);
        }
    }

    #[test]
    fn damage_is_looked_for_in_order_but_not_in_facts() {
        let mut fake = Fake::new(4);
        fake.damaged = true;
        assert_eq!(why(&Order::Uninstall(10), NOW, &fake), Why::Files);
        assert_eq!(look(&fake, NOW, true).0, CAN_VERIFY | CAN_UNINSTALL);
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
        look_at(&steam).map(|_| ())
    }

    /// The second library folder is `more`, the third a drive that is not there.
    fn look_at(steam: &Path) -> Result<Files, Why> {
        let folder = |index, path: &Path| Folder {
            index,
            usable: index != 9,
            free: 0,
            total: 0,
            path: path.to_str().unwrap().to_owned(),
        };
        let folders = [
            folder(0, &steam.join("more")),
            folder(5, steam),
            folder(9, &steam.join("gone")),
        ];
        let dir = steam.join(r"steamapps\common\Game");
        let target = Target {
            app: 10,
            folder: 5,
            dir: dir.to_str().unwrap(),
            build: 3,
        };
        removable(steam, &folders, &target)
    }

    /// A junction, because a link would need special rights.
    fn junction(from: &Path, to: &Path) {
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/j"])
            .args([from, to])
            .output()
            .unwrap();
        assert!(made.status.success() && from.is_dir());
    }

    fn write_acf(library: &Path, app: u32, text: &str) {
        fs::create_dir_all(library.join("steamapps")).unwrap();
        fs::write(library.join("steamapps").join(acf_name(app)), text).unwrap();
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
            (r"D:\S", r"D:\S\steamapps\common\Game."),
            (r"D:\S", r"D:\S\steamapps\common\Game "),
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
        let link = |steam: &Path| {
            gone(steam);
            fs::create_dir(steam.join("elsewhere")).unwrap();
            junction(&steam.join(game), &steam.join("elsewhere"));
        };
        assert_eq!(removable_after(link), Err(Why::Folder));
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
        let link = |steam: &Path| {
            let common = steam.join(r"steamapps\common");
            junction(&common.join("Other"), &common.join("Game"));
            write_acf(steam, 20, &fake::acf(20, "Other", &[], ""));
        };
        assert_eq!(removable_after(link), Err(Why::Shared));
    }

    #[test]
    fn a_folder_that_is_shared_through_links_is_refused() {
        // In the other library folder, where the same name alone means nothing.
        let other = |dir: &str, link: Option<(&str, &str)>| {
            removable_after(|steam| {
                fs::create_dir_all(steam.join(r"steamapps\common\Game\bin")).unwrap();
                fs::create_dir_all(steam.join(r"more\steamapps\common\Game")).unwrap();
                fs::create_dir(steam.join(r"more\steamapps\common\Game\own")).unwrap();
                if let Some((from, to)) = link {
                    let from = steam.join(r"more\steamapps\common").join(from);
                    junction(&from, &steam.join(to));
                }
                write_acf(&steam.join("more"), 20, &fake::acf(20, dir, &[], ""));
            })
        };
        let shared = Err(Why::Shared);
        assert_eq!(other("Game", None), Ok(()));
        assert_eq!(other("Missing", None), Ok(()));
        for to in ["Game", r"Game\bin", ""] {
            let to = format!(r"steamapps\common\{to}");
            assert_eq!(other("Link", Some(("Link", &to))), shared, "{to}");
        }
        let deep = other(
            r"Game\\Link",
            Some((r"Game\Link", r"steamapps\common\Game")),
        );
        assert_eq!(deep, shared);
        // The whole of `common`.
        let common = removable_after(|steam| {
            write_acf(&steam.join("more"), 20, &fake::acf(20, "Game", &[], ""));
            let common = r"steamapps\common";
            junction(&steam.join("more").join(common), &steam.join(common));
        });
        assert_eq!(common, shared);
        let broken = removable_after(|steam| write_acf(&steam.join("more"), 20, ""));
        assert_eq!(broken, shared);
    }

    #[test]
    fn an_app_whose_files_others_need_is_refused() {
        let other = |library: &str, shared: &str| {
            removable_after(|steam| {
                let text = fake::acf(20, "Other", &fake::DEPOTS, shared);
                write_acf(&steam.join(library), 20, &text);
            })
        };
        for library in ["", "more"] {
            let list = |app| format!("\t\"SharedDepots\"\n\t{{\n\t\t\"99\"\t\t\"{app}\"\n\t}}\n");
            assert_eq!(other(library, &list("10")), Err(Why::Shared));
            assert_eq!(other(library, &list("30")), Ok(()));
            assert_eq!(other(library, &list("x")), Err(Why::Shared));
        }
    }

    #[test]
    fn apps_that_lend_depots_are_named() {
        let sources = |shared: &str| {
            let steam = TempDir::new();
            fake::install(&steam, 10, "Game");
            write_acf(&steam, 10, &fake::acf(10, "Game", &fake::DEPOTS, shared));
            look_at(&steam).map(|files| files.sources)
        };
        assert_eq!(sources(""), Ok(vec![]));
        assert_eq!(sources("\"SharedDepots\" { }"), Ok(vec![]));
        let two = r#""shareddepots" { "99" "30" "98" "20" "97" "30" }"#;
        assert_eq!(sources(two), Ok(vec![20, 30]));
        for bad in [
            r#""SharedDepots" "20""#,
            r#""SharedDepots" { "99" "20" "99" "30" }"#,
            r#""SharedDepots" { "99" "20" } "SharedDepots" { }"#,
            r#""SharedDepots" { "99" { "app" "20" } }"#,
            r#""SharedDepots" { "99" "" }"#,
            r#""SharedDepots" { "99" "0" }"#,
            r#""SharedDepots" { "99" "-1" }"#,
            r#""SharedDepots" { "x" "20" }"#,
            r#""SharedDepots" { "99" "10" }"#,
        ] {
            assert_eq!(sources(bad), Err(Why::Files), "{bad}");
        }
    }

    #[test]
    fn the_file_must_say_what_the_core_says() {
        let with = |from: &str, to: &str| {
            let text = fake::acf(10, "Game", &fake::DEPOTS, "");
            assert!(text.contains(from));
            removable_after(|steam| write_acf(steam, 10, &text.replacen(from, to, 1)))
        };
        let state = |n: &str| {
            with(
                "\"StateFlags\"\t\t\"4\"",
                &format!("\"StateFlags\" \"{n}\""),
            )
        };
        for (n, ok) in [("4", true), ("516", true), ("20", true)] {
            assert_eq!(state(n).is_ok(), ok, "{n}");
        }
        for n in ["1030", "6", "68", "2", "0", "", "x", "4294967300000"] {
            assert_eq!(state(n), Err(Why::Files), "{n}");
        }
        assert_eq!(with("StateFlags", "Flags"), Err(Why::Files));
        for (from, to) in [("\"3\"", "\"4\""), ("\"3\"", "\"\""), ("buildid", "build")] {
            assert_eq!(with(from, to), Err(Why::Files), "{to}");
        }
    }

    #[test]
    fn damage_inside_a_list_of_files_is_found() {
        assert_eq!(!crc32(!0, b"123456789"), 0xCBF4_3926);
        let steam = TempDir::new();
        fake::install(&steam, 10, "Game");
        let files = look_at(&steam).ok().unwrap();
        assert!(files.undamaged(&steam));

        let (depot, id) = fake::DEPOTS[1];
        let path = steam.join(format!("depotcache/{depot}_{id}.manifest"));
        let good = fake::manifest(depot, id);
        for at in 8..18 {
            let mut bytes = good.clone();
            bytes[at] ^= 0x10;
            fs::write(&path, bytes).unwrap();
            assert!(!files.undamaged(&steam), "byte {at}");
            assert!(look_at(&steam).is_ok(), "costs too much time there");
        }
        let about = fake::about(depot, id, None);
        let crc = |key, crc| [about.clone(), fake::field(key, crc)].concat();
        for (about, ok) in [
            (crc(0x48, fake::NAMES_CRC), true),
            (crc(0x40, fake::NAMES_CRC), false),
            (crc(0x48, fake::NAMES_CRC ^ 1), false),
            (about.clone(), false),
        ] {
            fs::write(&path, fake::sections([b"some names", &about, b""])).unwrap();
            assert_eq!(files.undamaged(&steam), ok);
        }
        fs::remove_file(&path).unwrap();
        assert!(!files.undamaged(&steam));
    }

    #[test]
    fn the_search_for_damage_has_an_end() {
        let steam = TempDir::new();
        fake::install(&steam, 10, "Game");
        let files = look_at(&steam).ok().unwrap();
        let sound = |bytes, time| files.sound(&steam, bytes, time).is_some();
        assert!(sound(28, MAX_READ_TIME) && !sound(27, MAX_READ_TIME));
        assert!(!sound(28, Duration::ZERO));
    }

    #[test]
    fn where_an_install_may_go() {
        let library = TempDir::new();
        let is = |name: &str| taken(library.to_str().unwrap(), name, 10);
        assert!(!is("Game"), "not even `common` is there");
        let game = library.join(r"steamapps\common\Game");
        fs::create_dir_all(&game).unwrap();
        assert!(!is("Game") && !is("Other") && !is(r"Other\bin"));
        fs::write(game.join("save"), "").unwrap();
        assert!(!is("Game"), "left by an earlier install");
        assert!(is(r"Game\save"), "a file");
        // Another app has that folder, or one around it.
        let acf = library.join(r"steamapps\appmanifest_11.acf");
        fs::write(&acf, fake::acf(11, r"Shared\\bin", &fake::DEPOTS, "")).unwrap();
        assert!(is("Shared") && is("SHARED") && is(r"shared\other") && !is("Game"));
        fs::write(&acf, "cut").unwrap();
        assert!(is("Game"), "whose folder is that?");
        fs::remove_file(&acf).unwrap();
        fs::write(library.join(r"steamapps\appmanifest_10.acf"), "cut").unwrap();
        assert!(!is("Shared") && !is("Game"), "its own");
        junction(&library.join(r"steamapps\common\Link"), &game);
        assert!(is("Link") && is(r"Link\bin"), "leads elsewhere");
        for name in [
            "", ".", "..", "Other.", "Other ", r"..\x", r"C:\x", r"\x", "a:b", "a?",
        ] {
            assert!(is(name), "{name:?}");
        }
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
            ("\"12\"", "\"2147483648\""),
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
        let limit = ["2147483647", "2147483648", "0"].map(id);
        assert_eq!(limit, [Some(i32::MAX as u32), None, None]);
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
        let end = good.len() - 4;
        let third = end - 3 - 8;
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
