//! Pictures of games and of friends: a small cache in memory, for games a larger one on disk, and
//! one worker thread that fills them. The pictures come from a server, so nothing about them is
//! trusted.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use hushwisp_ipc::{art_path_ok, cover_key, Secret};
use hushwisp_log::{log, Count};
use hushwisp_net::{Client, NetError, Site};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// What the pictures of games and those of friends do not share.
pub struct Kind {
    /// Size in the list, in logical pixels.
    size: (f32, f32),
    /// More device pixels are not worth their memory, or are not in the file.
    max_size: (u32, u32),
    max_file: usize,
    max_source: (usize, usize),
    site: Site,
    thread: &'static str,
}

pub static COVERS: Kind = Kind {
    size: (60.0, 90.0),
    max_size: (120, 180),
    max_file: 1024 * 1024,
    max_source: (1200, 1800),
    site: Site::Covers,
    thread: "fs-cover",
};

pub static AVATARS: Kind = Kind {
    size: (32.0, 32.0),
    max_size: (64, 64),
    max_file: 64 * 1024,
    max_source: (256, 256),
    site: Site::Avatars,
    thread: "fs-avatar",
};

const MEMORY_LIMIT: usize = 4 * 1024 * 1024;
const DISK_LIMIT: u64 = 128 * 1024 * 1024;
const MAX_WAITING: usize = 32;
/// How long "there is no cover" holds.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long the network is left alone after it failed.
const PAUSE: Duration = Duration::from_secs(60);

/// What a cover is known by.
pub struct Cover<'a> {
    pub id: u32,
    pub art: &'a str,
    pub art_time: u32,
}

struct Job {
    key: String,
    /// Of the app, or `avatar_id`.
    id: u32,
    source: Source,
    size: (u32, u32),
}

enum Source {
    Cover { art: String, art_time: u32 },
    Avatar([u8; 20]),
}

/// RGB, three bytes per pixel.
pub struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

enum Outcome {
    Loaded(Picture),
    /// The server has none, or what it has is broken.
    Missing,
    /// The network did not work, which may change soon.
    Failed,
}

/// Result of the worker for the UI thread.
pub struct Done {
    pub id: u32,
    key: String,
    size: (u32, u32),
    outcome: Outcome,
}

pub enum Fetched {
    File(Secret),
    /// Made up for a test window.
    Made(Picture),
    Missing,
    Failed,
}

/// Gets one address path from the picture server.
pub type Fetch = Box<dyn FnMut(String) -> Fetched + Send>;

/// A picture server. Contacts nobody before the first call.
pub fn download(kind: &'static Kind) -> Fetch {
    let mut client = None;
    Box::new(move |path| {
        if client.is_none() {
            client = Client::new(kind.site).ok();
        }
        let Some(client) = &mut client else {
            return Fetched::Failed;
        };
        match client.get(&Secret::from_vec(path.into_bytes()), kind.max_file) {
            Ok(reply) if reply.status == 200 => Fetched::File(reply.body),
            Ok(reply) if reply.status == 404 => Fetched::Missing,
            Err(NetError::TooBig) => Fetched::Missing,
            Ok(_) | Err(_) => Fetched::Failed,
        }
    })
}

/// Pictures of friends for a test window, which must contact nobody. The same number always gives
/// the same pattern.
pub fn made_up() -> Fetch {
    const SIZE: u32 = 64;
    Box::new(|path| {
        let digits: Vec<u8> = path.bytes().filter(u8::is_ascii_hexdigit).collect();
        let digit = |at: usize| digits.get(at).map_or(0, |d| d % 16);
        let color = [0, 1, 2].map(|at| 60 + digit(at) * 8);
        let mut pixels = Vec::new();
        for at in 0..SIZE * SIZE {
            // Five by five fields, the right half as the left one.
            let (x, y) = (
                (at % SIZE * 5 / SIZE) as usize,
                (at / SIZE * 5 / SIZE) as usize,
            );
            let on = digit(3 + y * 3 + x.min(4 - x)) % 2 == 0;
            pixels.extend(if on { color } else { [225, 225, 225] });
        }
        Fetched::Made(Picture {
            width: SIZE,
            height: SIZE,
            pixels,
        })
    })
}

// ---- UI thread ----

struct Kept {
    image: Image,
    /// Requested size. The picture itself may be smaller.
    size: (u32, u32),
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Memory {
    kept: HashMap<String, Kept>,
    bytes: usize,
    clock: u64,
    /// No cover until then.
    missing: HashMap<String, Instant>,
    waiting: HashSet<String>,
}

impl Memory {
    fn keep(&mut self, key: String, size: (u32, u32), picture: &Picture) {
        let buffer = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
            &picture.pixels,
            picture.width,
            picture.height,
        );
        self.clock += 1;
        let kept = Kept {
            image: Image::from_rgb8(buffer),
            size,
            bytes: picture.pixels.len(),
            used: self.clock,
        };
        self.bytes += kept.bytes;
        if let Some(old) = self.kept.insert(key, kept) {
            self.bytes -= old.bytes;
        }
        while self.bytes > MEMORY_LIMIT {
            let oldest = self.kept.iter().min_by_key(|(_, kept)| kept.used);
            let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                return;
            };
            if let Some(old) = self.kept.remove(&key) {
                self.bytes -= old.bytes;
            }
        }
    }
}

pub struct Covers {
    kind: &'static Kind,
    memory: RefCell<Memory>,
    size: Cell<(u32, u32)>,
    /// `None` keeps everything in memory.
    folder: Option<PathBuf>,
    /// Handed to the worker when it starts, which is when there is something to do.
    start: Cell<Option<Start>>,
    shared: Arc<Shared>,
}

struct Start {
    fetch: Option<Fetch>,
    post: Box<dyn Fn(Done) + Send>,
}

impl Covers {
    /// Without `fetch` only the disk is used. `post` brings a result back to the UI thread.
    pub fn new(
        kind: &'static Kind,
        folder: Option<PathBuf>,
        fetch: Option<Fetch>,
        post: impl Fn(Done) + Send + 'static,
    ) -> Self {
        let post = Box::new(post);
        Covers {
            kind,
            memory: RefCell::default(),
            size: Cell::new(target_size(kind, 1.0)),
            folder,
            start: Cell::new(Some(Start { fetch, post })),
            shared: Arc::default(),
        }
    }

    /// Covers of another size are loaded again when they are drawn.
    pub fn set_scale(&self, scale: f32) {
        self.size.set(target_size(self.kind, scale));
    }

    /// The cover if it is in memory. Otherwise it is requested, unless there is none.
    pub fn get(&self, cover: &Cover) -> Option<Image> {
        if self.folder.is_none() || !art_path_ok(cover.art) {
            return None;
        }
        let key = cover_key(cover.id, cover.art, cover.art_time);
        self.find(key, cover.id, || Source::Cover {
            art: cover.art.to_owned(),
            art_time: cover.art_time,
        })
    }

    /// The same for the picture of a friend. Zeros mean that there is none.
    pub fn avatar(&self, number: &[u8; 20]) -> Option<Image> {
        if *number == [0; 20] {
            return None;
        }
        self.find(hex(number), avatar_id(number), || Source::Avatar(*number))
    }

    fn find(&self, key: String, id: u32, source: impl FnOnce() -> Source) -> Option<Image> {
        let size = self.size.get();
        let memory = &mut *self.memory.borrow_mut();
        memory.clock += 1;
        if let Some(kept) = memory.kept.get_mut(&key).filter(|kept| kept.size == size) {
            kept.used = memory.clock;
            return Some(kept.image.clone());
        }
        if let Some(until) = memory.missing.get(&key) {
            if Instant::now() < *until {
                return None;
            }
            memory.missing.remove(&key);
        }
        if memory.waiting.insert(key.clone()) {
            let dropped = self.shared.add(Job {
                key,
                id,
                source: source(),
                size,
            });
            if let Some(job) = dropped {
                memory.waiting.remove(&job.key);
            }
            self.start_worker();
        }
        None
    }

    /// Drops all requests for others.
    pub fn keep_only(&self, ids: &[u32]) {
        let mut memory = self.memory.borrow_mut();
        self.shared.lock().jobs.retain(|job| {
            let keep = ids.contains(&job.id);
            if !keep {
                memory.waiting.remove(&job.key);
            }
            keep
        });
    }

    pub fn finished(&self, done: Done) {
        let mut memory = self.memory.borrow_mut();
        // Nobody waits any more after a sign-out.
        if !memory.waiting.remove(&done.key) {
            return;
        }
        match done.outcome {
            Outcome::Loaded(picture) => memory.keep(done.key, done.size, &picture),
            Outcome::Missing => drop(memory.missing.insert(done.key, Instant::now() + DAY)),
            Outcome::Failed => drop(memory.missing.insert(done.key, Instant::now() + PAUSE)),
        }
    }

    /// Forgets all covers, also on disk: they show what somebody owns.
    pub fn wipe(&self) {
        *self.memory.borrow_mut() = Memory::default();
        self.shared.lock().jobs.clear();
        let Some(folder) = &self.folder else {
            return;
        };
        // The new name comes first and at once: whatever an interruption leaves is deleted by the
        // next worker, whoever is signed in then. The worker repeats it if a file is still open.
        {
            let _trying = self.shared.trying();
            let _ = fs::rename(folder, trash(folder));
        }
        if self.shared.started.load(Relaxed) != 0 || folder.exists() || trash(folder).exists() {
            self.shared.lock().wipe = true;
            self.shared.wake.notify_one();
            self.start_worker();
        }
    }

    fn start_worker(&self) {
        let Some(start) = self.start.take() else {
            return;
        };
        self.shared.started.store(1, Relaxed);
        let mut worker = Worker {
            kind: self.kind,
            folder: self.folder.clone(),
            fetch: start.fetch,
            offline_until: None,
            shared: self.shared.clone(),
            disk_limit: DISK_LIMIT,
        };
        let thread = thread::Builder::new().name(self.kind.thread.to_owned());
        // Without the thread there are only tiles.
        let _ = thread.spawn(move || worker.run(&start.post));
    }

    /// Call it before the process ends. It waits a moment if a new file is just being tried, which
    /// would otherwise look like one that crashed us.
    pub fn stop(&self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
        drop(self.shared.trying());
        // Without a folder they are pictures of friends, and nobody may read how many there are.
        if self.shared.started.load(Relaxed) != 0 && self.folder.is_some() {
            let count = |n: &AtomicU32| Count(n.load(Relaxed));
            log!(
                Info,
                "cover.stats",
                loaded = count(&self.shared.loaded),
                missing = count(&self.shared.missing),
                broken = count(&self.shared.broken)
            );
        }
    }
}

fn target_size(kind: &Kind, scale: f32) -> (u32, u32) {
    let pixels = |size: f32, max| ((size * scale).round() as u32).clamp(1, max);
    (
        pixels(kind.size.0, kind.max_size.0),
        pixels(kind.size.1, kind.max_size.1),
    )
}

/// Stands for a picture in `keep_only` and `Done`. Two pictures with the same one do no harm.
pub fn avatar_id(number: &[u8; 20]) -> u32 {
    u32::from_le_bytes([number[0], number[1], number[2], number[3]])
}

fn hex(number: &[u8; 20]) -> String {
    number.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---- both threads ----

#[derive(Default)]
struct Queue {
    /// Newest first.
    jobs: VecDeque<Job>,
    wipe: bool,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    /// Held from the first byte of a new file until it was decoded.
    trying: Mutex<()>,
    started: AtomicU32,
    loaded: AtomicU32,
    missing: AtomicU32,
    broken: AtomicU32,
}

enum Order {
    Load(Job),
    Wipe,
    Stop,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn trying(&self) -> MutexGuard<'_, ()> {
        self.trying.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the oldest job if there are too many.
    fn add(&self, job: Job) -> Option<Job> {
        let mut queue = self.lock();
        queue.jobs.push_front(job);
        self.wake.notify_one();
        match queue.jobs.len() > MAX_WAITING {
            true => queue.jobs.pop_back(),
            false => None,
        }
    }

    fn next(&self) -> Order {
        let mut queue = self.lock();
        loop {
            if queue.stop {
                return Order::Stop;
            }
            if std::mem::take(&mut queue.wipe) {
                return Order::Wipe;
            }
            if let Some(job) = queue.jobs.pop_front() {
                return Order::Load(job);
            }
            queue = self
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

// ---- worker ----

struct Worker {
    kind: &'static Kind,
    folder: Option<PathBuf>,
    fetch: Option<Fetch>,
    offline_until: Option<Instant>,
    shared: Arc<Shared>,
    disk_limit: u64,
}

impl Worker {
    fn run(&mut self, post: &dyn Fn(Done)) {
        if let Some(folder) = &self.folder {
            // A wipe that was interrupted.
            let _ = fs::remove_dir_all(trash(folder));
            prune(folder, self.disk_limit);
        }
        loop {
            match self.shared.next() {
                Order::Stop => return,
                Order::Wipe => self.wipe(),
                Order::Load(job) => {
                    let outcome = self.load(&job);
                    let counter = match outcome {
                        Outcome::Loaded(_) => &self.shared.loaded,
                        Outcome::Missing | Outcome::Failed => &self.shared.missing,
                    };
                    counter.fetch_add(1, Relaxed);
                    post(Done {
                        id: job.id,
                        key: job.key,
                        size: job.size,
                        outcome,
                    });
                }
            }
        }
    }

    fn wipe(&self) {
        let Some(folder) = &self.folder else { return };
        let trash = trash(folder);
        let _ = fs::remove_dir_all(&trash);
        let _ = fs::rename(folder, &trash);
        let _ = fs::remove_dir_all(&trash);
        let _ = fs::remove_dir_all(folder);
    }

    fn load(&mut self, job: &Job) -> Outcome {
        match self.folder.clone() {
            Some(folder) => self.load_with_disk(job, &folder),
            None => match self.ask(job) {
                None | Some(Fetched::Missing) => Outcome::Missing,
                Some(Fetched::Failed) => Outcome::Failed,
                Some(Fetched::Made(picture)) => Outcome::Loaded(picture),
                Some(Fetched::File(bytes)) => self.decode(bytes.as_bytes(), job.size),
            },
        }
    }

    fn decode(&self, bytes: &[u8], size: (u32, u32)) -> Outcome {
        match decode(bytes, size, self.kind.max_source) {
            Some(picture) => Outcome::Loaded(picture),
            None => {
                self.shared.broken.fetch_add(1, Relaxed);
                Outcome::Missing
            }
        }
    }

    /// `None` if there is nobody to ask or nothing to ask for.
    fn ask(&mut self, job: &Job) -> Option<Fetched> {
        let address = address(job)?;
        let fetch = self.fetch.as_mut()?;
        if self
            .offline_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Some(Fetched::Failed);
        }
        let fetched = fetch(address);
        if matches!(fetched, Fetched::Failed) {
            self.offline_until = Some(Instant::now() + PAUSE);
        }
        Some(fetched)
    }

    fn load_with_disk(&mut self, job: &Job, folder: &Path) -> Outcome {
        let file = |ending: &str| folder.join(format!("{}.{ending}", job.key));
        let (good, part, none) = (file("jpg"), file("part"), file("404"));

        if let Some(bytes) = read_small(&good, self.kind.max_file) {
            if let Some(picture) = decode(&bytes, job.size, self.kind.max_source) {
                return Outcome::Loaded(picture);
            }
            self.shared.broken.fetch_add(1, Relaxed);
            let _ = fs::remove_file(&good);
        }
        if fresh(&part) || fresh(&none) {
            return Outcome::Missing;
        }

        let bytes = match self.ask(job) {
            None => return Outcome::Missing,
            Some(Fetched::File(bytes)) => bytes,
            Some(Fetched::Made(picture)) => return Outcome::Loaded(picture),
            Some(Fetched::Missing) => {
                let _ = fs::create_dir_all(folder);
                let _ = fs::write(&none, []);
                return Outcome::Missing;
            }
            Some(Fetched::Failed) => return Outcome::Failed,
        };

        let _trying = self.shared.trying();
        if self.shared.lock().stop {
            return Outcome::Failed;
        }
        // If the decoder takes the process down, this file stays and keeps us from trying again.
        // So without the file there is no try.
        let written = fs::create_dir_all(folder).and_then(|()| fs::write(&part, bytes.as_bytes()));
        if written.is_err() {
            let _ = fs::remove_file(&part);
            return Outcome::Failed;
        }
        let outcome = self.decode(bytes.as_bytes(), job.size);
        if matches!(outcome, Outcome::Loaded(_)) {
            let _ = fs::rename(&part, &good);
        }
        outcome
    }
}

/// Where the folder goes before it is deleted.
fn trash(folder: &Path) -> PathBuf {
    folder.with_extension("old")
}

/// `None` if the path is not one that we ask for. It was checked before, and here once more.
fn address(job: &Job) -> Option<String> {
    let (art, art_time) = match &job.source {
        Source::Avatar(number) => return Some(format!("/{}_medium.jpg", hex(number))),
        Source::Cover { art, art_time } => (art, *art_time),
    };
    if !art_path_ok(art) {
        return None;
    }
    let path = format!("/store_item_assets/steam/apps/{}/{art}", job.id);
    Some(match art_time {
        0 => path,
        time => format!("{path}?t={time}"),
    })
}

/// `None` also for a file that is larger than any we write.
fn read_small(path: &Path, max: usize) -> Option<Vec<u8>> {
    let size = fs::metadata(path).ok()?.len();
    (size <= max as u64).then(|| fs::read(path).ok())?
}

/// Whether the file is there and less than a day old.
fn fresh(path: &Path) -> bool {
    let changed = fs::metadata(path).and_then(|data| data.modified());
    changed.is_ok_and(|time| time.elapsed().is_ok_and(|age| age < DAY))
}

/// Deletes the oldest files above `limit`, and all marks that no longer count.
fn prune(folder: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(data) = entry.metadata() else {
            continue;
        };
        if path.extension().is_some_and(|ending| ending == "jpg") || fresh(&path) {
            let changed = data.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((changed, data.len(), path));
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    files.sort();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= limit {
            return;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// `None` if it is not a JPEG, too large or broken.
fn decode(jpeg: &[u8], size: (u32, u32), max: (usize, usize)) -> Option<Picture> {
    if !jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let options = DecoderOptions::default()
        .set_use_unsafe(false)
        .set_max_width(max.0)
        .set_max_height(max.1)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.output_dimensions()?;
    if width == 0 || height == 0 || width > max.0 || height > max.1 {
        return None;
    }
    let pixels = decoder.decode().ok()?;
    if pixels.len() != width * height * 3 {
        return None;
    }
    Some(shrink(&pixels, width, height, size))
}

/// Cuts the middle out in the shape of `size` and makes every new pixel the mean of the area that
/// it covers. Never makes a picture larger.
fn shrink(pixels: &[u8], width: usize, height: usize, size: (u32, u32)) -> Picture {
    let (to_width, to_height) = (size.0 as usize, size.1 as usize);
    let cut_width = width.min((height * to_width).div_ceil(to_height));
    let cut_height = height.min((width * to_height).div_ceil(to_width));
    let left = (width - cut_width) / 2;
    let top = (height - cut_height) / 2;
    let columns = spans(cut_width, to_width.min(cut_width));
    let rows = spans(cut_height, to_height.min(cut_height));

    // First every line gets narrower, then the lines are put together.
    let mut narrow = Vec::with_capacity(cut_height * columns.len() * 3);
    for line in pixels.chunks_exact(width * 3).skip(top).take(cut_height) {
        for column in &columns {
            for channel in 0..3 {
                let at = |x: usize| f32::from(line[(left + x) * 3 + channel]);
                narrow.push(column.mean(at));
            }
        }
    }
    let line_len = columns.len() * 3;
    let mut out = Vec::with_capacity(rows.len() * line_len);
    for row in &rows {
        for at in 0..line_len {
            out.push(row.mean(|y| narrow[y * line_len + at]).round() as u8);
        }
    }
    Picture {
        width: columns.len() as u32,
        height: rows.len() as u32,
        pixels: out,
    }
}

/// The old pixels below one new pixel.
struct Span {
    pixels: Range<usize>,
    /// How much of the first and the last one counts.
    first: f32,
    last: f32,
}

impl Span {
    fn mean(&self, value: impl Fn(usize) -> f32) -> f32 {
        let end = self.pixels.end - 1;
        let (mut sum, mut weights) = (0.0, 0.0);
        for at in self.pixels.clone() {
            let weight = match at {
                _ if at == self.pixels.start => self.first,
                _ if at == end => self.last,
                _ => 1.0,
            };
            sum += value(at) * weight;
            weights += weight;
        }
        sum / weights
    }
}

fn spans(from: usize, to: usize) -> Vec<Span> {
    (0..to)
        .map(|n| {
            // In units of 1/to of an old pixel, so that all borders are whole numbers.
            let (start, end) = (n * from, (n + 1) * from);
            let pixels = start / to..end.div_ceil(to);
            let part = |units: usize| units as f32 / to as f32;
            Span {
                first: part(((pixels.start + 1) * to).min(end) - start),
                last: part(end - (pixels.end - 1) * to),
                pixels,
            }
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};

    /// Our own picture, 300 x 450.
    pub const JPEG: &[u8] = include_bytes!("../tests/cover.jpg");
    const ART: &str = "a_600.jpg";

    /// A folder of its own for each test, deleted at the end.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let name = format!("hushwisp-ui-{}-{name}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn covers(&self) -> PathBuf {
            self.0.join("covers")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn cover(id: u32) -> Cover<'static> {
        Cover {
            id,
            art: ART,
            art_time: 5,
        }
    }

    fn put(folder: &Path, id: u32, ending: &str, bytes: &[u8]) -> PathBuf {
        fs::create_dir_all(folder).unwrap();
        let path = folder.join(format!("{}.{ending}", cover_key(id, ART, 5)));
        fs::write(&path, bytes).unwrap();
        path
    }

    fn age(path: &Path, age: Duration) {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    fn worker(folder: PathBuf, fetch: Option<Fetch>) -> Worker {
        Worker {
            kind: &COVERS,
            folder: Some(folder),
            fetch,
            offline_until: None,
            shared: Arc::default(),
            disk_limit: DISK_LIMIT,
        }
    }

    fn source(art: &str, art_time: u32) -> Source {
        Source::Cover {
            art: art.to_owned(),
            art_time,
        }
    }

    fn job(id: u32) -> Job {
        Job {
            key: cover_key(id, ART, 5),
            id,
            source: source(ART, 5),
            size: (60, 90),
        }
    }

    /// Answers every request with `answer` and reports the addresses.
    fn server(answer: fn() -> Fetched) -> (Option<Fetch>, Receiver<String>) {
        let (asked, addresses) = channel();
        let fetch = move |path| {
            asked.send(path).unwrap();
            answer()
        };
        (Some(Box::new(fetch)), addresses)
    }

    fn no_request(_: String) -> Fetched {
        panic!("asked the server")
    }

    fn good() -> Fetched {
        Fetched::File(Secret::from_vec(JPEG.to_vec()))
    }

    fn is_loaded(outcome: &Outcome) -> bool {
        matches!(outcome, Outcome::Loaded(_))
    }

    fn cover_of(jpeg: &[u8], size: (u32, u32)) -> Option<Picture> {
        decode(jpeg, size, COVERS.max_source)
    }

    /// Position of the height and width in the frame header.
    fn frame_size_at(jpeg: &[u8]) -> usize {
        let marker = |bytes: &[u8]| bytes[0] == 0xFF && matches!(bytes[1], 0xC0..=0xC2);
        jpeg.windows(2).position(marker).unwrap() + 5
    }

    #[test]
    fn decoding_makes_the_wanted_size() {
        for size in [(60, 90), (90, 135), (120, 180)] {
            let picture = cover_of(JPEG, size).unwrap();
            assert_eq!((picture.width, picture.height), size);
            assert_eq!(picture.pixels.len(), (size.0 * size.1 * 3) as usize);
        }
        // Another shape is cut, and nothing is made larger.
        let picture = cover_of(JPEG, (90, 90)).unwrap();
        assert_eq!((picture.width, picture.height), (90, 90));
        let picture = shrink(&[7; 20 * 10 * 3], 20, 10, (60, 90));
        assert_eq!((picture.width, picture.height), (7, 10));
        assert!(picture.pixels.iter().all(|&value| value == 7));
    }

    #[test]
    fn broken_and_oversized_files_are_refused() {
        let size = (60, 90);
        assert!(cover_of(&[], size).is_none());
        assert!(cover_of(b"\x89PNG\r\n\x1a\n and more", size).is_none());
        assert!(cover_of(&JPEG[..200], size).is_none());

        let at = frame_size_at(JPEG);
        for (height, width) in [
            (1801u16, 300u16),
            (450, 1201),
            (65_535, 65_535),
            (0, 300),
            (450, 0),
        ] {
            let mut bytes = JPEG.to_vec();
            bytes[at..at + 2].copy_from_slice(&height.to_be_bytes());
            bytes[at + 2..at + 4].copy_from_slice(&width.to_be_bytes());
            assert!(cover_of(&bytes, size).is_none(), "{width} x {height}");
        }
        // Any damage gives a picture of the right size or none, but no panic.
        let mut seed = 1u32;
        for _ in 0..300 {
            let mut bytes = JPEG.to_vec();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = seed as usize % bytes.len();
                bytes[at] ^= (seed >> 24) as u8;
            }
            bytes.truncate(bytes.len() - seed as usize % 500);
            if let Some(picture) = cover_of(&bytes, size) {
                assert_eq!(
                    picture.pixels.len(),
                    (picture.width * picture.height * 3) as usize
                );
            }
        }
    }

    #[test]
    fn shrinking_takes_the_mean() {
        // 3 to 2 pixels: the middle one counts half on each side.
        let line = [0, 0, 0, 90, 90, 90, 210, 210, 210];
        let picture = shrink(&line, 3, 1, (2, 1));
        assert_eq!((picture.width, picture.height), (2, 1));
        // The cut keeps the shape 2 to 1, so two of the three columns are left.
        assert_eq!(picture.pixels.len(), 6);
        let spans = spans(3, 2);
        assert_eq!(spans[0].mean(|x| [0.0, 90.0, 210.0][x]), 30.0);
        assert_eq!(spans[1].mean(|x| [0.0, 90.0, 210.0][x]), 170.0);
        let one = self::spans(4, 4);
        assert_eq!(one[2].mean(|x| x as f32), 2.0);
    }

    #[test]
    fn disk_comes_before_the_network() {
        let folder = Folder::new("disk");
        put(&folder.covers(), 1, "jpg", JPEG);
        let mut worker = worker(folder.covers(), Some(Box::new(no_request)));
        assert!(is_loaded(&worker.load(&job(1))));
    }

    #[test]
    fn a_download_is_kept() {
        let folder = Folder::new("download");
        let (fetch, addresses) = server(good);
        let mut worker = worker(folder.covers(), fetch);
        assert!(is_loaded(&worker.load(&job(3))));
        assert!(is_loaded(&worker.load(&job(3))));
        let want = "/store_item_assets/steam/apps/3/a_600.jpg?t=5";
        assert_eq!(addresses.try_iter().collect::<Vec<_>>(), [want]);
        let names: Vec<_> = fs::read_dir(folder.covers()).unwrap().collect();
        assert_eq!(names.len(), 1);
        assert_eq!(
            address(&Job {
                source: source(ART, 0),
                ..job(3)
            })
            .unwrap(),
            want[..want.len() - 4]
        );
    }

    #[test]
    fn marks_hold_for_a_day() {
        for ending in ["part", "404"] {
            let folder = Folder::new(&format!("mark-{ending}"));
            let mark = put(&folder.covers(), 1, ending, b"");
            let (fetch, addresses) = server(good);
            let mut worker = worker(folder.covers(), fetch);
            assert!(matches!(worker.load(&job(1)), Outcome::Missing));
            assert!(addresses.try_recv().is_err(), "asked the server");
            age(&mark, DAY + Duration::from_secs(5));
            assert!(is_loaded(&worker.load(&job(1))));
        }
    }

    #[test]
    fn a_missing_cover_leaves_an_empty_mark() {
        let folder = Folder::new("missing");
        let (fetch, addresses) = server(|| Fetched::Missing);
        let mut worker = worker(folder.covers(), fetch);
        for _ in 0..2 {
            assert!(matches!(worker.load(&job(1)), Outcome::Missing));
        }
        assert_eq!(addresses.try_iter().count(), 1);
        let mark = folder.covers().join(format!("{}.404", job(1).key));
        assert_eq!(fs::read(mark).unwrap(), b"");
    }

    #[test]
    fn a_broken_download_is_not_tried_again() {
        let folder = Folder::new("broken");
        let (fetch, addresses) = server(|| Fetched::File(Secret::from_vec(b"<html>".to_vec())));
        let mut worker = worker(folder.covers(), fetch);
        for _ in 0..2 {
            assert!(matches!(worker.load(&job(1)), Outcome::Missing));
        }
        assert_eq!(addresses.try_iter().count(), 1);
        assert!(folder
            .covers()
            .join(format!("{}.part", job(1).key))
            .exists());
        assert_eq!(worker.shared.broken.load(Relaxed), 1);
    }

    #[test]
    fn a_broken_file_on_disk_is_replaced() {
        let folder = Folder::new("replace");
        let path = put(&folder.covers(), 1, "jpg", b"nonsense");
        let (fetch, addresses) = server(good);
        assert!(is_loaded(&worker(folder.covers(), fetch).load(&job(1))));
        assert_eq!(addresses.try_iter().count(), 1);
        assert_eq!(fs::read(path).unwrap(), JPEG);
        // Without a network it only goes away.
        let path = put(&folder.covers(), 2, "jpg", b"nonsense");
        let mut worker = worker(folder.covers(), None);
        assert!(matches!(worker.load(&job(2)), Outcome::Missing));
        assert!(!path.exists());
    }

    #[test]
    fn a_failed_network_is_left_alone_for_a_while() {
        let folder = Folder::new("offline");
        let (fetch, addresses) = server(|| Fetched::Failed);
        let mut worker = worker(folder.covers(), fetch);
        for id in 1..5 {
            assert!(matches!(worker.load(&job(id)), Outcome::Failed));
        }
        assert_eq!(addresses.try_iter().count(), 1);
        assert!(!folder.covers().exists(), "no mark for a passing problem");
    }

    #[test]
    fn a_bad_path_never_becomes_an_address() {
        let folder = Folder::new("path");
        let mut worker = worker(folder.covers(), Some(Box::new(no_request)));
        let bad = Job {
            source: source("../x.jpg", 5),
            ..job(1)
        };
        assert!(matches!(worker.load(&bad), Outcome::Missing));
        let covers = Covers::new(&COVERS, Some(folder.covers()), None, |_| {});
        let bad = Cover {
            art: "../x.jpg",
            ..cover(1)
        };
        assert!(covers.get(&bad).is_none());
        assert!(covers.shared.lock().jobs.is_empty());
    }

    #[test]
    fn pruning_takes_the_oldest_first() {
        let folder = Folder::new("prune");
        let mut paths = Vec::new();
        for id in 0..5 {
            let path = put(&folder.0, id, "jpg", &[0; 100]);
            age(&path, Duration::from_secs(1000 - u64::from(id)));
            paths.push(path);
        }
        let old_mark = put(&folder.0, 9, "404", b"");
        age(&old_mark, DAY * 2);
        let new_mark = put(&folder.0, 10, "404", b"");
        prune(&folder.0, 250);
        let left: Vec<bool> = paths.iter().map(|path| path.exists()).collect();
        assert_eq!(left, [false, false, false, true, true]);
        assert!(!old_mark.exists() && new_mark.exists());
    }

    fn picture(size: (u32, u32)) -> Picture {
        Picture {
            width: size.0,
            height: size.1,
            pixels: vec![0; (size.0 * size.1 * 3) as usize],
        }
    }

    #[test]
    fn memory_stays_below_its_limit() {
        for (size, fits) in [((60, 90), 258), ((120, 180), 64)] {
            let mut memory = Memory::default();
            for n in 0..400 {
                memory.keep(n.to_string(), size, &picture(size));
                // The first one is used all the time.
                memory.clock += 1;
                memory.kept.get_mut("0").unwrap().used = memory.clock;
                assert!(memory.bytes <= MEMORY_LIMIT);
            }
            assert_eq!(memory.kept.len(), fits);
            assert_eq!(memory.bytes, fits * (size.0 * size.1 * 3) as usize);
            assert!(memory.kept.contains_key("399") && !memory.kept.contains_key("1"));
            memory.keep("399".to_owned(), size, &picture(size));
            assert_eq!(memory.kept.len(), fits, "counted twice");
        }
    }

    /// No worker: the tests look at the queue.
    fn idle_covers(folder: &Folder) -> Covers {
        let covers = Covers::new(&COVERS, Some(folder.covers()), None, |_| {});
        covers.start.take();
        covers
    }

    fn waiting(covers: &Covers) -> Vec<u32> {
        let queue = covers.shared.lock();
        assert_eq!(queue.jobs.len(), covers.memory.borrow().waiting.len());
        queue.jobs.iter().map(|job| job.id).collect()
    }

    #[test]
    fn the_queue_is_short_and_starts_with_the_newest() {
        let folder = Folder::new("queue");
        let covers = idle_covers(&folder);
        for id in 0..40 {
            assert!(covers.get(&cover(id)).is_none());
            assert!(covers.get(&cover(id)).is_none(), "asked twice");
        }
        assert_eq!(waiting(&covers), (8..40).rev().collect::<Vec<_>>());
        covers.keep_only(&[10, 12, 99]);
        assert_eq!(waiting(&covers), [12, 10]);
        // A dropped one can be asked for again.
        covers.get(&cover(3));
        assert_eq!(waiting(&covers), [3, 12, 10]);
    }

    #[test]
    fn results_reach_the_memory() {
        let folder = Folder::new("results");
        let covers = idle_covers(&folder);
        let done = |id, size, outcome| Done {
            id,
            key: job(id).key,
            size,
            outcome,
        };
        covers.get(&cover(1));
        covers.finished(done(1, (60, 90), Outcome::Loaded(picture((60, 90)))));
        assert!(covers.get(&cover(1)).is_some());
        covers.get(&cover(2));
        covers.finished(done(2, (60, 90), Outcome::Missing));
        covers.shared.lock().jobs.clear();
        assert!(covers.get(&cover(2)).is_none());
        assert_eq!(waiting(&covers), [0; 0], "asked again for a missing one");

        // Another screen needs other pixels.
        covers.set_scale(2.0);
        assert!(covers.get(&cover(1)).is_none());
        assert_eq!(covers.shared.lock().jobs[0].size, (120, 180));

        // A result from before the sign-out is dropped.
        covers.wipe();
        covers.finished(done(1, (120, 180), Outcome::Loaded(picture((120, 180)))));
        assert!(covers.memory.borrow().kept.is_empty());
    }

    #[test]
    fn signing_out_deletes_the_folder() {
        let folder = Folder::new("wipe");
        let path = put(&folder.covers(), 1, "jpg", JPEG);
        // Left over from a wipe that was cut off.
        let trash = folder.0.join("covers.old");
        put(&trash, 2, "jpg", JPEG);
        let (post, results) = channel();
        let covers = Covers::new(&COVERS, Some(folder.covers()), None, move |done| {
            post.send(done).unwrap();
        });
        covers.get(&cover(1));
        let done = results.recv_timeout(Duration::from_secs(20)).unwrap();
        covers.finished(done);
        assert!(covers.get(&cover(1)).is_some());
        assert!(!trash.exists());

        covers.wipe();
        // The worker does things in order, so an answer means that the wipe is over.
        covers.get(&cover(1));
        let done = results.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(done.outcome, Outcome::Missing));
        assert!(!path.exists() && !folder.covers().exists() && !trash.exists());
        covers.stop();
    }

    #[test]
    fn nothing_to_wipe_starts_no_thread() {
        let folder = Folder::new("no-wipe");
        let covers = Covers::new(&COVERS, Some(folder.covers()), None, |_| {});
        covers.wipe();
        assert_eq!(covers.shared.started.load(Relaxed), 0);
    }

    fn avatars(fetch: Option<Fetch>) -> (Covers, Receiver<Done>) {
        let (post, results) = channel();
        let covers = Covers::new(&AVATARS, None, fetch, move |done| {
            let _ = post.send(done);
        });
        (covers, results)
    }

    #[test]
    fn pictures_of_friends_stay_in_memory() {
        let (fetch, addresses) = server(good);
        let (covers, results) = avatars(fetch);
        assert!(covers.avatar(&[0; 20]).is_none());
        assert_eq!(covers.shared.started.load(Relaxed), 0, "zeros mean none");

        let number: [u8; 20] = std::array::from_fn(|n| n as u8 + 1);
        assert!(covers.avatar(&number).is_none());
        let done = results.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(done.id, avatar_id(&number));
        // Our picture has 300 x 450 pixels, which is more than any of these can have.
        assert!(matches!(done.outcome, Outcome::Missing));
        let want = "/0102030405060708090a0b0c0d0e0f1011121314_medium.jpg";
        assert_eq!(addresses.recv().unwrap(), want);
        covers.finished(done);
        assert!(covers.avatar(&number).is_none());
        assert!(
            addresses.try_recv().is_err(),
            "asked again for a broken one"
        );
        covers.wipe();
        covers.stop();
    }

    #[test]
    fn a_test_window_makes_its_pictures_up() {
        let (covers, results) = avatars(Some(made_up()));
        let mut seen = Vec::new();
        for first in [1, 2] {
            let mut number = [7; 20];
            number[0] = first * 16 + 3;
            covers.avatar(&number);
            covers.finished(results.recv_timeout(Duration::from_secs(20)).unwrap());
            let image = covers.avatar(&number).unwrap();
            seen.push(image.to_rgb8().unwrap().as_bytes().to_vec());
        }
        assert_ne!(seen[0], seen[1]);
        // The next user must not see them.
        covers.wipe();
        assert!(covers.memory.borrow().kept.is_empty());
        covers.stop();
    }
}
