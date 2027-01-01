//! Looks for new versions of hushwisp, loads one after a click, and starts its setup. Everything
//! that comes from outside is checked by `hushwisp-update` before it counts.
//!
//! The requests run on `fs-update`, a thread that lives only that long. `fs-main` owns the rest.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use hushwisp_core::Mode;
use hushwisp_ipc::{Update, UpdateChoice, UpdateState, UpdateWhy as Why};
use hushwisp_log::{log, Code, Count, Os};
use hushwisp_net::updates::{self as net, LoadError};
use hushwisp_net::NetError;
use hushwisp_update::{
    check, newer, Hasher, Offer, PublicKey, Refused, Version, KEYS, MAX_SIG, MAX_TEXT, UPDATES,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the main window when `receive` has something or the percentage has changed.
pub const WM_UPDATE: u32 = WM_APP + 6;

const FIRST_LOOK: Duration = Duration::from_secs(10 * 60);
const DAY: u64 = 24 * 60 * 60;
const PIECE: usize = 64 * 1024;

pub const NONE: Version = Version(0, 0, 0);

pub fn own_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(NONE)
}

pub fn release(version: Version) -> [u16; 3] {
    [version.0, version.1, version.2]
}

pub fn logged(version: Version) -> hushwisp_log::Version {
    hushwisp_log::Version(release(version))
}

fn unix_now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

// --- update.bin ---

const FILE: &str = "update.bin";
const NEW_FILE: &str = "update.tmp";
const MAGIC: [u8; 4] = *b"FSU1";
const LENGTH: usize = 68;

/// What has to last. `NONE` for a version that there is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Memory {
    /// Unix time.
    last_try: u64,
    /// The highest version ever seen with a good signature, and the key of that signature.
    highest: Version,
    key: [u8; 32],
    skipped: Version,
    went_back: Version,
    /// The user has had a balloon about this one.
    told: Version,
}

impl Memory {
    const NEW: Self = Self {
        last_try: 0,
        highest: NONE,
        key: [0; 32],
        skipped: NONE,
        went_back: NONE,
        told: NONE,
    };

    fn to_bytes(self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(self.last_try.to_le_bytes());
        let version = |out: &mut Vec<u8>, version| {
            out.extend(release(version).into_iter().flat_map(u16::to_le_bytes));
        };
        version(&mut out, self.highest);
        out.extend(self.key);
        for other in [self.skipped, self.went_back, self.told] {
            version(&mut out, other);
        }
        out
    }

    fn from_bytes(data: &[u8]) -> Option<Self> {
        let data: &[u8; LENGTH] = data.try_into().ok()?;
        let rest = data.strip_prefix(&MAGIC)?;
        let version = |at: usize| {
            let part = |i: usize| u16::from_le_bytes([rest[at + i], rest[at + i + 1]]);
            Version(part(0), part(2), part(4))
        };
        Some(Self {
            last_try: u64::from_le_bytes(*rest.first_chunk()?),
            highest: version(8),
            key: *rest[14..].first_chunk()?,
            skipped: version(46),
            went_back: version(52),
            told: version(58),
        })
    }

    /// A key that is not built in any more must not keep good versions away.
    fn highest(&self, own: Version, keys: &[PublicKey]) -> Version {
        let known = keys.iter().any(|key| key.id() == Ok(self.key));
        if known {
            self.highest.max(own)
        } else {
            own
        }
    }
}

fn load_memory(folder: &Path) -> Memory {
    let data = fs::read(folder.join(FILE)).ok();
    data.and_then(|data| Memory::from_bytes(&data))
        .unwrap_or(Memory::NEW)
}

/// The old file stays whole until the new one is safely on the disk.
fn store_memory(folder: &Path, memory: Memory) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let new = folder.join(NEW_FILE);
    let mut file = File::create(&new)?;
    file.write_all(&memory.to_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, folder.join(FILE))
}

// --- When to look ---

/// Read by `fs-core` in every round. Two numbers, so that no timer is needed.
pub struct Clock {
    start: Instant,
    first_ms: AtomicU64,
    last_try: AtomicU64,
    /// The user wants it, and the last look is not still on its way.
    on: AtomicBool,
    /// The setup may still be at work, and something has to be done after it.
    tidy: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Look,
    Tidy,
}

impl Clock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            first_ms: AtomicU64::new(FIRST_LOOK.as_millis() as u64),
            last_try: AtomicU64::new(0),
            on: AtomicBool::new(false),
            tidy: AtomicBool::new(false),
        }
    }

    pub fn due(&self) -> Option<Due> {
        if self.tidy.load(SeqCst) {
            return Some(Due::Tidy);
        }
        let first = Duration::from_millis(self.first_ms.load(SeqCst));
        let due = self.on.load(SeqCst)
            && self.start.elapsed() >= first
            && day_is_over(self.last_try.load(SeqCst), unix_now());
        // Once, until `fs-main` has dealt with it.
        (due && self.on.swap(false, SeqCst)).then_some(Due::Look)
    }

    pub fn set_tidy(&self, on: bool) {
        self.tidy.store(on, SeqCst);
    }
}

/// A clock that was set back counts as over. The next try then stores the new time.
fn day_is_over(last: u64, now: u64) -> bool {
    now < last || now - last >= DAY
}

// --- Where it comes from ---

#[derive(Clone)]
enum Source {
    Net,
    /// Of a mock. `update.txt.<n>` comes before `update.txt` in the n-th look at the two files.
    Folder {
        folder: PathBuf,
        pause: Duration,
        pairs: Arc<AtomicU32>,
    },
}

impl Source {
    /// The text and its signature. `go_on` is asked between the two.
    fn pair(&self, go_on: impl Fn() -> Result<(), Why>) -> Result<(Vec<u8>, Vec<u8>), Why> {
        match self {
            Source::Net => {
                let get = |file, max| net::fetch(file, max).map_err(|e| net_why(&e));
                let text = get(net::File::Text, MAX_TEXT)?;
                go_on()?;
                Ok((text, get(net::File::Signature, MAX_SIG)?))
            }
            Source::Folder {
                folder,
                pause,
                pairs,
            } => {
                thread::sleep(*pause);
                let number = pairs.fetch_add(1, SeqCst) + 1;
                let read = |name: &str| {
                    fs::read(folder.join(format!("{name}.{number}")))
                        .or_else(|_| fs::read(folder.join(name)))
                        .map_err(|_| Why::NoText)
                };
                let text = read("update.txt")?;
                go_on()?;
                Ok((text, read("update.txt.sig")?))
            }
        }
    }

    /// Hands on the setup in pieces, until `take` returns false.
    fn setup(&self, version: Version, take: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Why> {
        match self {
            Source::Net => {
                net::download(net::File::Setup(release(version)), take).map_err(|e| net_why(&e))
            }
            Source::Folder { folder, pause, .. } => {
                let file = File::open(folder.join(version.setup_name()));
                let mut file = file.map_err(|_| Why::Net)?;
                in_pieces(&mut file, |piece| {
                    thread::sleep(*pause);
                    take(piece)
                })
                .map_err(|_| Why::Net)
            }
        }
    }
}

fn in_pieces(file: &mut File, mut take: impl FnMut(&[u8]) -> bool) -> io::Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        let got = file.read(&mut piece)?;
        if got == 0 || !take(&piece[..got]) {
            return Ok(());
        }
    }
}

fn net_why(error: &LoadError) -> Why {
    let (code, status) = match error {
        LoadError::Net(NetError::Os(code) | NetError::Tls(code)) => (*code, 0),
        LoadError::Net(_) => (0, 0),
        LoadError::Status(status) => (0, *status),
    };
    log!(
        Warn,
        "update.net",
        code = Os(code),
        status = Count(status.into())
    );
    match error {
        LoadError::Status(404) | LoadError::Net(NetError::TooBig) => Why::NoText,
        _ => Why::Net,
    }
}

fn refused_why(refused: Refused) -> Why {
    let (why, code) = match refused {
        Refused::Text => (Why::NoText, 0),
        Refused::Signature => (Why::Signature, 0),
        Refused::Key => (Why::Key, 0),
        Refused::Crypto(code) => (Why::Blocked, code),
    };
    log!(
        Warn,
        "update.refused_text",
        why = Code(why.code()),
        code = Os(code as u32)
    );
    why
}

// --- fs-update ---

/// What `fs-update` found.
enum News {
    Looked(Result<Offer, Why>),
    /// It is no longer the version that the user was asked about.
    Changed(Offer),
    Loaded(Result<Ready, Why>),
}

/// A setup that was checked. Nobody can change, replace or delete the file while this is open.
pub struct Ready {
    pub path: PathBuf,
    file: File,
}

impl Ready {
    /// It is not wanted after all.
    pub fn discard(self) {
        drop(self.file);
        remove_setup(&self.path);
    }
}

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    percent: AtomicU32,
}

struct Job {
    thread: JoinHandle<()>,
    news: Receiver<News>,
    progress: Arc<Progress>,
}

struct Worker {
    source: Source,
    keys: Vec<PublicKey>,
    progress: Arc<Progress>,
    hwnd: isize,
}

impl Worker {
    fn post(&self) {
        unsafe { PostMessageW(self.hwnd as HWND, WM_UPDATE, 0, 0) };
    }

    /// Asked before every request: after a cancel there is no further one.
    fn go_on(&self) -> Result<(), Why> {
        match self.progress.cancel.load(SeqCst) {
            true => Err(Why::None),
            false => Ok(()),
        }
    }

    /// Between the two requests a new release can appear. So a pair that does not fit is loaded once
    /// more before anybody hears of it.
    fn look(&self) -> Result<Offer, Why> {
        let once = || {
            self.go_on()?;
            let (text, signature) = self.source.pair(|| self.go_on())?;
            Ok(check(&text, &signature, &self.keys))
        };
        match once()? {
            Ok(offer) => Ok(offer),
            Err(_) => once()?.map_err(refused_why),
        }
    }

    fn load(&self, asked: &Offer, folder: &Path) -> News {
        let offer = match self.look() {
            Ok(offer) => offer,
            Err(why) => return News::Loaded(Err(why)),
        };
        // Not the signature: every one of the same text is different.
        if (offer.version, offer.sha256) != (asked.version, asked.sha256) {
            return News::Changed(offer);
        }
        let path = folder.join(offer.version.to_string());
        let path = path.join(offer.version.setup_name());
        let loaded = self.load_to(&offer, folder, &path);
        if loaded.is_err() {
            remove_setup(&path);
        }
        News::Loaded(loaded)
    }

    fn load_to(&self, offer: &Offer, folder: &Path, path: &Path) -> Result<Ready, Why> {
        let disk = |e: io::Error| {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Warn, "update.disk", code = Os(code));
            Why::Disk
        };
        self.go_on()?;
        let mut file = new_file(folder, path).map_err(disk)?;
        let mut hasher = Hasher::new().map_err(refused_why)?;
        let (mut size, mut result) = (0u32, Ok(()));
        let sent = self.source.setup(offer.version, &mut |piece| {
            size = size.saturating_add(piece.len() as u32);
            result = self.go_on().and_then(|()| {
                if size > offer.size {
                    return Err(Why::Size);
                }
                hasher.update(piece).map_err(refused_why)?;
                file.write_all(piece).map_err(disk)
            });
            let percent = (u64::from(size) * 100 / u64::from(offer.size)).min(100) as u32;
            if self.progress.percent.swap(percent, SeqCst) != percent {
                self.post();
            }
            result.is_ok()
        });
        // Our own reason first: to the other side a stop looks like a lost connection.
        result?;
        sent?;
        if size != offer.size {
            return Err(Why::Size);
        }
        if hasher.finish().map_err(refused_why)? != offer.sha256 {
            log!(Error, "update.wrong_hash");
            return Err(Why::Signature);
        }
        file.sync_all().map_err(disk)?;
        drop(file);

        // Somebody could have changed it since. From here on nobody can.
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .map_err(disk)?;
        let mut hasher = Hasher::new().map_err(refused_why)?;
        let mut hashed = Ok(());
        in_pieces(&mut file, |piece| {
            hashed = hasher.update(piece);
            hashed.is_ok()
        })
        .map_err(disk)?;
        hashed.map_err(refused_why)?;
        if hasher.finish().map_err(refused_why)? != offer.sha256 {
            log!(Error, "update.swapped");
            return Err(Why::Signature);
        }
        let path = path.to_owned();
        Ok(Ready { path, file })
    }
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|data| data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// In a folder that is new. An old one is emptied first; anything that we do not know stops us.
fn new_file(folder: &Path, path: &Path) -> io::Result<File> {
    fs::create_dir_all(folder)?;
    if is_link(folder) {
        return Err(ErrorKind::NotADirectory.into());
    }
    remove_setup(path);
    if let Some(own) = path.parent() {
        fs::create_dir(own)?;
    }
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// With its folder, if nothing else is in there.
fn remove_setup(path: &Path) -> bool {
    let Some(folder) = path.parent() else {
        return false;
    };
    // Through a link this would delete something elsewhere.
    if !is_link(folder) {
        let _ = fs::remove_file(path);
    }
    let removed = fs::remove_dir(folder);
    removed.is_ok() || !folder.exists()
}

// --- fs-main ---

/// What the setup said about the last update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub good: bool,
    /// It was tried and did not start. Otherwise the setup could not replace the files.
    pub not_started: bool,
    pub from: Version,
    pub to: Version,
}

fn parse_outcome(text: &str) -> Option<Outcome> {
    let mut lines = text.strip_suffix("\nend\n")?.split('\n');
    let mut value = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
    if value("hushwisp-result")? != "1" {
        return None;
    }
    let code: u8 = value("code")?.parse().ok()?;
    // "-" after a first install.
    let from = Version::parse(value("from")?).unwrap_or(NONE);
    let to = Version::parse(value("to")?)?;
    lines.next().is_none().then_some(Outcome {
        good: code == 0,
        not_started: code == 10,
        from,
        to,
    })
}

/// What has happened, for whoever shows it.
pub enum Event {
    /// Show the state again.
    Changed,
    /// As `Changed`, and the user has not heard of this version yet.
    New(Version),
    Loaded(Ready),
}

pub struct Updates {
    /// `None`: this build has no keys.
    source: Option<Source>,
    keys: Vec<PublicKey>,
    own: Version,
    hwnd: isize,
    /// For `update.bin`.
    data: Option<PathBuf>,
    /// For setups and the result of one.
    folder: Option<PathBuf>,
    memory: Memory,
    state: UpdateState,
    why: Why,
    offer: Option<Offer>,
    /// What the setup could not install before this start. Until a look has found something out.
    failed: Option<Version>,
    /// The user has asked for this look.
    by_user: bool,
    job: Option<Job>,
}

impl Updates {
    pub fn new(
        mode: &Mode,
        hwnd: HWND,
        data: Option<PathBuf>,
        folder: Option<PathBuf>,
        clock: &Clock,
    ) -> Self {
        let (source, keys) = match mode {
            Mode::Real => (UPDATES.then_some(Source::Net), KEYS.to_vec()),
            Mode::Mock(spec) => {
                let update = &spec.update;
                let after = u64::from(update.after_ms);
                clock.first_ms.store(after, SeqCst);
                let source = update.folder.clone().map(|folder| Source::Folder {
                    folder,
                    pause: Duration::from_millis(update.ms.into()),
                    pairs: Arc::default(),
                });
                (source, update.key.map(PublicKey).into_iter().collect())
            }
        };
        let memory = data.as_deref().map_or(Memory::NEW, load_memory);
        clock.last_try.store(memory.last_try, SeqCst);
        let state = match source {
            Some(_) => UpdateState::Idle,
            None => UpdateState::Off,
        };
        Self {
            source,
            keys,
            own: own_version(),
            hwnd: hwnd as isize,
            data,
            folder,
            memory,
            state,
            why: Why::None,
            offer: None,
            failed: None,
            by_user: false,
            job: None,
        }
    }

    pub fn is_on(&self) -> bool {
        self.source.is_some()
    }

    pub fn state(&self) -> UpdateState {
        self.state
    }

    pub fn offer(&self) -> Option<Version> {
        self.offer.map(|offer| offer.version)
    }

    /// `hurdle`: why this copy can never replace itself.
    pub fn view(&self, choice: UpdateChoice, hurdle: Why) -> Update {
        if !self.is_on() {
            return Update {
                choice,
                ..Update::OFF
            };
        }
        let mut why = self.why;
        if self.state == UpdateState::Found && why == Why::None {
            why = hurdle;
        }
        let back = (self.why == Why::WentBack).then_some(self.memory.went_back);
        let failed = self.failed.filter(|_| self.state == UpdateState::Failed);
        let percent = match (&self.job, self.state) {
            (Some(job), UpdateState::Loading) => job.progress.percent.load(SeqCst) as u8,
            (_, UpdateState::Starting) => 100,
            _ => 0,
        };
        Update {
            state: self.state,
            why,
            version: release(self.offer().or(back).or(failed).unwrap_or(NONE)),
            date: self.offer.map_or([0; 10], |offer| offer.date),
            size: self.offer.map_or(0, |offer| offer.size),
            percent,
            choice,
            last_look: self.memory.last_try,
        }
    }

    fn set(&mut self, state: UpdateState, why: Why) {
        if (state, why) != (self.state, self.why) {
            log!(
                Info,
                "update.state",
                state = Code(state.code()),
                why = Code(why.code())
            );
        }
        (self.state, self.why) = (state, why);
    }

    fn remember(&mut self, change: impl FnOnce(&mut Memory)) {
        let old = self.memory;
        change(&mut self.memory);
        let Some(data) = self.data.as_deref().filter(|_| self.memory != old) else {
            return;
        };
        if let Err(e) = store_memory(data, self.memory) {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Warn, "update.not_stored", code = Os(code));
        }
    }

    fn works(&self) -> bool {
        let job = self.job.as_ref();
        job.is_some_and(|job| !job.thread.is_finished())
    }

    /// Whether `fs-update` has not yet noticed a cancel. It may still use its file.
    fn is_stopping(&self) -> bool {
        let job = self.job.as_ref();
        job.is_some_and(|job| job.progress.cancel.load(SeqCst)) && self.works()
    }

    /// Nothing can be begun now.
    pub fn is_busy(&self) -> bool {
        let busy = [
            UpdateState::Looking,
            UpdateState::Loading,
            UpdateState::Starting,
        ];
        !self.is_on() || busy.contains(&self.state) || self.is_stopping()
    }

    /// False if this is not the time.
    pub fn look(&mut self, by_user: bool, clock: &Clock) -> bool {
        if self.is_busy() {
            return false;
        }
        self.by_user = by_user;
        if !by_user {
            self.failed = None; // told once is enough
        }
        // Before the request, so that a crash or a restart does not add another one.
        self.remember(|memory| memory.last_try = unix_now());
        clock.last_try.store(self.memory.last_try, SeqCst);
        log!(Info, "update.look", by_user = by_user);
        match self.spawn(|worker| News::Looked(worker.look())) {
            true => self.set(UpdateState::Looking, Why::None),
            false => self.set(UpdateState::Failed, Why::Blocked),
        }
        true
    }

    /// The caller has checked that this version is the one the user was asked about.
    pub fn load(&mut self) {
        let (Some(offer), Some(folder)) = (self.offer, self.folder.clone()) else {
            return self.set(UpdateState::Failed, Why::Disk);
        };
        log!(Info, "update.load", version = logged(offer.version));
        match self.spawn(move |worker| worker.load(&offer, &folder)) {
            true => self.set(UpdateState::Loading, Why::None),
            false => self.set(UpdateState::Failed, Why::Blocked),
        }
    }

    fn spawn(&mut self, work: impl FnOnce(&Worker) -> News + Send + 'static) -> bool {
        let Some(source) = self.source.clone() else {
            return false;
        };
        let progress = Arc::new(Progress::default());
        let worker = Worker {
            source,
            keys: self.keys.clone(),
            progress: progress.clone(),
            hwnd: self.hwnd,
        };
        let (tx, news): (Sender<News>, _) = channel();
        let run = move || {
            let news = work(&worker);
            let cancelled = worker.progress.cancel.load(SeqCst);
            match (news, cancelled) {
                (News::Loaded(Ok(ready)), true) => ready.discard(),
                (news, _) => {
                    // Nobody listens any more: nobody will start this setup either.
                    if let Err(unsent) = tx.send(news) {
                        if let News::Loaded(Ok(ready)) = unsent.0 {
                            ready.discard();
                        }
                    }
                }
            }
            worker.post();
        };
        let thread = thread::Builder::new().name("fs-update".to_owned());
        self.job = thread.spawn(run).ok().map(|thread| Job {
            thread,
            news,
            progress,
        });
        self.job.is_some()
    }

    /// Back to what was there before the look or the loading.
    pub fn cancel(&mut self) {
        let state = match self.state {
            UpdateState::Looking | UpdateState::Loading if self.offer.is_some() => {
                UpdateState::Found
            }
            UpdateState::Looking => UpdateState::Idle,
            _ => return,
        };
        if let Some(job) = &self.job {
            job.progress.cancel.store(true, SeqCst);
        }
        self.set(state, Why::None);
    }

    /// The user does not want looks that come by themselves any more.
    pub fn cancel_own_look(&mut self) {
        if self.state == UpdateState::Looking && !self.by_user {
            self.cancel();
        }
    }

    /// At the end of this process. The thread gets a moment to delete its file; the next start
    /// deletes what is left.
    pub fn end(&mut self, limit: Duration) {
        self.cancel();
        let end = Instant::now() + limit;
        while self.works() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        if let Some(News::Loaded(Ok(ready))) =
            self.job.take().and_then(|job| job.news.try_recv().ok())
        {
            ready.discard();
        }
    }

    pub fn receive(&mut self) -> Event {
        let news = match &self.job {
            Some(job) => job.news.try_recv().ok(),
            None => None,
        };
        let cancelled = |job: &Job| job.progress.cancel.load(SeqCst);
        let news = match news {
            Some(news) if !self.job.as_ref().is_some_and(cancelled) => news,
            // Sent before it noticed the cancel.
            Some(News::Loaded(Ok(ready))) => {
                ready.discard();
                return Event::Changed;
            }
            _ => return Event::Changed,
        };
        match news {
            News::Looked(Ok(offer)) => return self.judge(offer),
            News::Changed(offer) => {
                // A new question for the user, even if this one was skipped before.
                self.by_user = true;
                return self.judge(offer);
            }
            News::Looked(Err(Why::Net | Why::NoText)) if self.offer.is_some() && !self.by_user => {
                self.set(UpdateState::Found, Why::None);
            }
            News::Looked(Err(why)) => {
                self.offer = None;
                self.set(UpdateState::Failed, why);
            }
            News::Loaded(Err(why)) => self.set(UpdateState::Failed, why),
            News::Loaded(Ok(ready)) => return Event::Loaded(ready),
        }
        Event::Changed
    }

    fn judge(&mut self, offer: Offer) -> Event {
        let version = offer.version;
        let highest = self.memory.highest(self.own, &self.keys);
        let is_newer = newer(version, self.own, highest);
        if version >= highest {
            self.remember(|memory| (memory.highest, memory.key) = (version, offer.key));
        }
        log!(
            Info,
            "update.seen",
            version = logged(version),
            newer = is_newer
        );
        (self.offer, self.failed) = (None, None);
        if !is_newer {
            self.set(UpdateState::Idle, Why::None);
        } else if version == self.memory.went_back {
            self.set(UpdateState::Idle, Why::WentBack);
        } else if version == self.memory.skipped && !self.by_user {
            self.set(UpdateState::Idle, Why::None);
        } else {
            self.offer = Some(offer);
            self.set(UpdateState::Found, Why::None);
            let known = self.memory.told == version || self.by_user;
            self.remember(|memory| memory.told = version);
            if !known {
                return Event::New(version);
            }
        }
        Event::Changed
    }

    pub fn skip(&mut self, version: Version) {
        self.remember(|memory| memory.skipped = version);
        self.offer = None;
        self.set(UpdateState::Idle, Why::None);
    }

    /// The offer stays, and the user can click again.
    pub fn refuse(&mut self, why: Why) {
        log!(Info, "update.refused", why = Code(why.code()));
        self.set(UpdateState::Found, why);
    }

    pub fn setup_started(&mut self) {
        self.set(UpdateState::Starting, Why::None);
    }

    pub fn fail(&mut self, why: Why) {
        self.set(UpdateState::Failed, why);
    }

    /// The setup has ended although we still run. Its exit codes are fixed.
    pub fn setup_ended(&mut self, code: u32) {
        log!(Warn, "update.setup_ended", code = Os(code));
        let why = match code {
            0 => return self.set(UpdateState::Idle, Why::None),
            3 => Why::NotClosed,
            4 => Why::Busy,
            7 => Why::Blocked,
            9 => Why::Rights,
            _ => Why::Disk,
        };
        self.set(UpdateState::Failed, why);
    }

    /// Once: the file is gone afterwards.
    pub fn take_outcome(&mut self) -> Option<Outcome> {
        let folder = self.folder.as_deref().filter(|folder| !is_link(folder))?;
        let file = folder.join("result");
        let text = fs::read_to_string(&file).ok()?;
        let _ = fs::remove_file(&file);
        let outcome = parse_outcome(&text)?;
        log!(
            Info,
            "update.result",
            good = outcome.good,
            not_started = outcome.not_started,
            from = logged(outcome.from),
            to = logged(outcome.to)
        );
        if outcome.not_started {
            self.remember(|memory| memory.went_back = outcome.to);
        }
        if !outcome.good && self.is_on() {
            let why = match outcome.not_started {
                true => Why::WentBack,
                false => Why::Disk,
            };
            self.failed = Some(outcome.to);
            self.set(UpdateState::Failed, why);
        }
        Some(outcome)
    }

    /// Deletes setups of earlier updates. True if none is left. Only while no setup runs, because it
    /// runs from there.
    pub fn tidy(&mut self) -> bool {
        if self.is_on() && self.is_busy() {
            return true; // this one is still needed, and the next start looks again
        }
        let Some(folder) = self.folder.as_deref().filter(|folder| !is_link(folder)) else {
            return true;
        };
        let Ok(entries) = fs::read_dir(folder) else {
            return true;
        };
        let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        let versions: Vec<Version> = names.filter_map(|name| Version::parse(&name)).collect();
        versions.iter().fold(true, |all, version| {
            let path = folder.join(version.to_string());
            remove_setup(&path.join(version.setup_name())) && all
        })
    }

    /// Whether a look may come by itself.
    pub fn set_clock(&self, clock: &Clock, choice: UpdateChoice) {
        let on = self.is_on() && choice == UpdateChoice::Daily;
        clock.on.store(on, SeqCst);
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
