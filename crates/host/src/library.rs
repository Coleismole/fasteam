//! Reads the list of games on `fs-core`, in slices between the steps of the core.

use std::time::{Duration, Instant};

use hushwisp_core::{AppRead, Core, CoreError};
use hushwisp_ipc::{LibraryLoad, LoadBuilder};
use windows_sys::Win32::System::Time::{
    GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
};

/// Longest time without a step of the core.
const SLICE: Duration = Duration::from_millis(8);
/// Right after a sign-in the core may not know the games yet.
const EMPTY_LIMIT: Duration = Duration::from_secs(15);
/// Changes come in groups.
const QUIET: Duration = Duration::from_secs(2);
/// Shortest time from one reading to the next.
const PAUSE: Duration = Duration::from_secs(10);

pub enum LoadResult {
    Ready(LibraryLoad),
    Unavailable,
}

/// What one call of `work` achieved.
pub enum Work {
    /// Nothing to do now.
    None,
    /// Call again after the next step.
    More,
    /// Finished, after this time.
    Ready(LibraryLoad, Duration),
    Failed(Option<CoreError>),
}

/// Decides when to read, and reads.
#[derive(Default)]
pub struct Library {
    /// Reading is switched off for the whole process.
    blocked: bool,
    /// A window waits for the list.
    wanted: bool,
    job: Option<Job>,
    /// When to read next, whatever happens.
    due: Option<Instant>,
    /// First and last change since the last reading began.
    changed: Option<(Instant, Instant)>,
    started: Option<Instant>,
    /// Until when an empty list is not believed.
    empty_until: Option<Instant>,
    /// The one extra reading for apps without details was used.
    repeated: bool,
}

struct Job {
    ids: Vec<u32>,
    next: usize,
    builder: LoadBuilder,
    unknown: u32,
}

impl Library {
    pub fn new(blocked: bool) -> Self {
        Self {
            blocked,
            ..Self::default()
        }
    }

    pub fn block(&mut self) {
        self.blocked = true;
    }

    /// A new window: whatever an older one got does not count.
    pub fn start(&mut self, now: Instant) {
        *self = Self {
            wanted: true,
            due: Some(now),
            ..Self::new(self.blocked)
        };
    }

    pub fn stop(&mut self) {
        *self = Self::new(self.blocked);
    }

    /// The core is not signed in at the moment. Half a list is worth nothing.
    pub fn pause(&mut self, now: Instant) {
        if self.job.take().is_some() {
            self.due = Some(now);
        }
        self.empty_until = None;
    }

    pub fn changed(&mut self, now: Instant) {
        if self.wanted {
            let first = self.changed.map_or(now, |(first, _)| first);
            self.changed = Some((first, now));
        }
    }

    pub fn reading(&self) -> bool {
        self.job.is_some()
    }

    /// Whether the next `work` would ask the core for something.
    pub fn has_work(&self, now: Instant) -> bool {
        self.wanted && (self.reading() || self.is_due(now))
    }

    fn is_due(&self, now: Instant) -> bool {
        if self.due.is_some_and(|due| due <= now) {
            return true;
        }
        let rested = self.started.is_none_or(|start| start + PAUSE <= now);
        // Changes that never stop must not put off the reading for ever.
        self.changed
            .is_some_and(|(first, last)| last + QUIET <= now || first + PAUSE <= now)
            && rested
    }

    pub fn work(&mut self, core: &mut dyn Core, now: Instant) -> Work {
        if !self.has_work(now) {
            return Work::None;
        }
        if self.blocked {
            self.stop();
            return Work::Failed(None);
        }
        match self.read(core, now) {
            Ok(work) => work,
            Err(error) => {
                self.stop();
                Work::Failed(Some(error))
            }
        }
    }

    fn read(&mut self, core: &mut dyn Core, now: Instant) -> Result<Work, CoreError> {
        let mut job = match self.job.take() {
            Some(job) => job,
            None => {
                let mut ids = Vec::new();
                core.owned(&mut ids)?;
                let until = *self.empty_until.get_or_insert(now + EMPTY_LIMIT);
                if ids.is_empty() && now < until {
                    self.due = Some(now);
                    return Ok(Work::None);
                }
                self.due = None;
                self.changed = None;
                self.started = Some(now);
                Job {
                    ids,
                    next: 0,
                    builder: LoadBuilder::new(),
                    unknown: 0,
                }
            }
        };
        if !job.slice(core)? {
            self.job = Some(job);
            return Ok(Work::More);
        }
        self.empty_until = None;
        if job.unknown > 0 && !self.repeated {
            self.repeated = true;
            self.due = Some(now + PAUSE);
        }
        let took = self.started.map_or(Duration::ZERO, |start| start.elapsed());
        let load = job.builder.finish(job.unknown, utc_offset_min());
        Ok(Work::Ready(load, took))
    }
}

impl Job {
    /// True when all apps are read.
    fn slice(&mut self, core: &mut dyn Core) -> Result<bool, CoreError> {
        let start = Instant::now();
        while let Some(&id) = self.ids.get(self.next) {
            let mut fits = true;
            let read = core.read_app(id, &mut |row| fits = self.builder.push(row))?;
            if !fits {
                // Too much for one window. The rest is reported as missing instead of left out.
                self.unknown += (self.ids.len() - self.next) as u32;
                return Ok(true);
            }
            self.next += 1;
            self.unknown += u32::from(read == AppRead::NoInfo);
            if start.elapsed() >= SLICE {
                break;
            }
        }
        Ok(self.next >= self.ids.len())
    }
}

/// Minutes to add to UTC, for now.
fn utc_offset_min() -> i16 {
    let mut info: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let season = unsafe { GetTimeZoneInformation(&mut info) };
    offset(season, &info)
}

/// Windows counts the other way round: UTC = local time + bias.
fn offset(season: u32, info: &TIME_ZONE_INFORMATION) -> i16 {
    let extra = match season {
        TIME_ZONE_ID_INVALID => return 0,
        1 => info.StandardBias,
        2 => info.DaylightBias,
        // No daylight saving time in this zone.
        _ => 0,
    };
    i16::try_from(-(info.Bias + extra)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_core::{CloseReport, CoreEvent, Login};
    use hushwisp_ipc::{read_host, HostMsg, Kind, Row, Trust};

    /// Only the library calls do something. Apps divisible by 5 have no details, by 7 are of a
    /// kind that is not listed.
    #[derive(Default)]
    struct Fake {
        apps: u32,
        broken: bool,
        slow: bool,
        lists: u32,
    }

    impl Core for Fake {
        fn trust(&self) -> Trust {
            Trust::Unknown
        }
        fn signature_ms(&self) -> Option<u32> {
            None
        }
        #[cfg(feature = "attended")]
        fn check_modules(&self) -> Result<(), CoreError> {
            unreachable!()
        }
        #[cfg(feature = "attended")]
        fn probe(&mut self, _: Option<&std::ffi::CStr>) -> hushwisp_core::Probe {
            Default::default()
        }
        fn step(&mut self, _: &mut dyn FnMut(CoreEvent)) -> Result<(), CoreError> {
            Ok(())
        }
        fn games_running(&mut self) -> Result<u32, CoreError> {
            Ok(0)
        }
        fn begin_log_off(&mut self) -> Result<(), CoreError> {
            Ok(())
        }
        fn can_sign_in(&self) -> bool {
            true
        }
        fn log_on(&mut self, _: &Login) -> Result<i32, CoreError> {
            Ok(1)
        }
        fn owned(&mut self, out: &mut Vec<u32>) -> Result<(), CoreError> {
            self.lists += 1;
            out.extend(1..=self.apps);
            Ok(())
        }
        fn read_app(&mut self, id: u32, with: &mut dyn FnMut(&Row)) -> Result<AppRead, CoreError> {
            if self.broken {
                return Err(CoreError::Os { op: "x", code: 1 });
            }
            if self.slow {
                std::thread::sleep(Duration::from_millis(3));
            }
            if id % 5 == 0 {
                return Ok(AppRead::NoInfo);
            }
            if id % 7 == 0 {
                return Ok(AppRead::Skipped);
            }
            with(&Row {
                id,
                kind: Kind::Game,
                flags: 0,
                minutes: 0,
                last_played: 0,
                art_time: 0,
                name: "n",
                art: "",
            });
            Ok(AppRead::Listed)
        }
        fn close(self: Box<Self>) -> CloseReport {
            unreachable!()
        }
    }

    /// Works until something is finished. `None` if there is nothing to do.
    fn read(library: &mut Library, core: &mut Fake, now: Instant) -> Option<LibraryLoad> {
        loop {
            match library.work(core, now) {
                Work::More => {}
                Work::Ready(load, _) => return Some(load),
                Work::None => return None,
                Work::Failed(_) => panic!("failed"),
            }
        }
    }

    fn end_of(load: LibraryLoad) -> (u32, u32) {
        let mut bytes = Vec::new();
        load.write_to(&mut bytes).unwrap();
        let mut bytes = bytes.as_slice();
        loop {
            if let Some(HostMsg::LibEnd { count, unknown, .. }) = read_host(&mut bytes).unwrap() {
                return (count, unknown);
            }
        }
    }

    #[test]
    fn counts_and_the_one_extra_reading() {
        let now = Instant::now();
        let after = |secs| now + Duration::from_secs(secs);
        let mut core = Fake {
            apps: 35,
            ..Fake::default()
        };
        let mut library = Library::default();
        assert!(read(&mut library, &mut core, now).is_none(), "no window");
        library.start(now);
        // 7 without details (one of them is 35), 4 others of another kind.
        let load = read(&mut library, &mut core, now).unwrap();
        assert_eq!(end_of(load), (24, 7));
        assert!(read(&mut library, &mut core, after(9)).is_none());
        assert!(read(&mut library, &mut core, after(10)).is_some());
        assert!(read(&mut library, &mut core, after(100)).is_none());

        library.stop();
        library.changed(after(100));
        assert!(read(&mut library, &mut core, after(200)).is_none());
        library.start(after(200));
        assert!(read(&mut library, &mut core, after(200)).is_some());
    }

    #[test]
    fn an_empty_list_is_asked_again_for_a_while() {
        let now = Instant::now();
        let after = |secs| now + Duration::from_secs(secs);
        let mut core = Fake::default();
        let mut library = Library::default();
        library.start(now);
        for secs in [0, 1, 2, 14] {
            assert!(read(&mut library, &mut core, after(secs)).is_none());
            assert!(!library.reading());
        }
        assert_eq!(core.lists, 4);
        let load = read(&mut library, &mut core, after(15)).unwrap();
        assert_eq!(end_of(load), (0, 0));
        assert!(read(&mut library, &mut core, after(16)).is_none());
        assert_eq!(core.lists, 5);

        // As soon as something is there, no more waiting.
        library.start(after(20));
        assert!(read(&mut library, &mut core, after(20)).is_none());
        core.apps = 1;
        assert!(read(&mut library, &mut core, after(21)).is_some());
    }

    #[test]
    fn changes_are_collected() {
        let now = Instant::now();
        let ms = |n| now + Duration::from_millis(n);
        let mut core = Fake {
            apps: 3,
            ..Fake::default()
        };
        let mut library = Library::default();
        library.start(now);
        assert!(read(&mut library, &mut core, now).is_some());

        // Not within 10 s of the last reading.
        library.changed(ms(1_000));
        assert!(read(&mut library, &mut core, ms(9_900)).is_none());
        assert!(read(&mut library, &mut core, ms(10_000)).is_some());

        // Later: 2 s after the last one.
        library.changed(ms(30_000));
        library.changed(ms(31_000));
        assert!(read(&mut library, &mut core, ms(32_900)).is_none());
        assert!(read(&mut library, &mut core, ms(33_000)).is_some());

        // Without a pause between them: once per 10 s.
        let lists = core.lists;
        for tick in 100..150 {
            library.changed(ms(tick * 1_000));
            let _ = read(&mut library, &mut core, ms(tick * 1_000));
        }
        assert_eq!(core.lists - lists, 4);
    }

    #[test]
    fn long_readings_let_the_core_step() {
        let now = Instant::now();
        let mut core = Fake {
            apps: 12,
            slow: true,
            ..Fake::default()
        };
        let mut library = Library::default();
        library.start(now);
        assert!(matches!(library.work(&mut core, now), Work::More));
        assert!(library.reading() && library.has_work(now));

        // The sign-in is lost and comes back.
        library.pause(now);
        assert!(!library.reading() && library.has_work(now));
        assert!(read(&mut library, &mut core, now).is_some());
        assert_eq!(core.lists, 2);
        library.pause(now);
        assert!(!library.has_work(now), "the window has a list");
    }

    #[test]
    fn failures_end_it() {
        let now = Instant::now();
        let mut core = Fake {
            apps: 3,
            broken: true,
            ..Fake::default()
        };
        let mut library = Library::default();
        library.start(now);
        assert!(matches!(
            library.work(&mut core, now),
            Work::Failed(Some(_))
        ));
        library.changed(now);
        let later = now + Duration::from_secs(60);
        assert!(!library.has_work(later));

        core.broken = false;
        library.start(later);
        assert!(read(&mut library, &mut core, later).is_some());
        library.block();
        library.start(later);
        let lists = core.lists;
        assert!(matches!(library.work(&mut core, later), Work::Failed(None)));
        assert_eq!(core.lists, lists, "a blocked library asks nothing");
    }

    #[test]
    fn time_zones() {
        let mut info: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        info.Bias = 300;
        info.DaylightBias = -60;
        assert_eq!(offset(1, &info), -300);
        assert_eq!(offset(2, &info), -240);
        info.Bias = -330;
        assert_eq!(offset(0, &info), 330);
        assert_eq!(offset(TIME_ZONE_ID_INVALID, &info), 0);
        assert!((-12 * 60..=14 * 60).contains(&utc_offset_min()));
    }
}
