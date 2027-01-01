//! Between the window and `fs-core`, for everything about downloads: clicks on the way in, messages
//! on the way out. `fs-main` also puts its pictures about updates here, so that they never pile up.
//! `fs-main` puts both through and never waits for either.

use std::collections::VecDeque;
use std::mem::take;

use hushwisp_ipc::{Act, HostMsg, PlayMsg, PlayOrder, PlayWhy, RunAct, Watch, Why, PART_FIRST};

/// More clicks than this are not kept.
pub const MAX_CHANGES: usize = 16;
/// The same for clicks about starting games and the page of a game.
const MAX_ORDERS: usize = 4;

/// A click. No `Debug`.
#[derive(Clone, Copy)]
pub struct Change {
    pub request: u32,
    pub act: Act,
    pub app: u32,
    pub arg: u32,
}

/// What `fs-core` has not heard yet.
#[derive(Default)]
pub struct News {
    /// A new window. It knows nothing.
    pub opened: bool,
    /// The window is gone.
    pub closed: bool,
    pub watch: Option<Watch>,
}

/// Everything in here belongs to the current window and goes with it.
#[derive(Default)]
pub struct Desk {
    /// Number of the current window.
    window: u32,
    /// It has said hello.
    open: bool,
    /// The core takes clicks.
    working: bool,
    news: News,
    changes: VecDeque<Change>,
    orders: VecDeque<PlayOrder>,
    out: Vec<HostMsg>,
    /// An item in the queue to the window will fetch `out` when its turn comes. Until then newer
    /// messages replace older ones, so a slow window never looks like one that hangs.
    announced: bool,
}

impl Desk {
    // --- fs-main and the writer ---

    /// Before the window starts. Returns its number.
    pub fn new_window(&mut self) -> u32 {
        self.close();
        self.window = self.window.wrapping_add(1);
        self.window
    }

    pub fn open(&mut self) {
        self.open = true;
        self.news = News {
            opened: true,
            ..News::default()
        };
    }

    /// True if there was a window.
    pub fn close(&mut self) -> bool {
        self.changes.clear();
        self.orders.clear();
        self.out.clear();
        self.announced = false;
        let was_open = take(&mut self.open);
        if was_open {
            self.news = News {
                closed: true,
                ..News::default()
            };
        }
        was_open
    }

    /// `Err` is the answer.
    pub fn put(&mut self, change: Change) -> Result<(), Why> {
        if !self.open || !self.working {
            return Err(Why::State);
        }
        if self.changes.len() >= MAX_CHANGES {
            return Err(Why::QueueFull);
        }
        self.changes.push_back(change);
        Ok(())
    }

    /// `Err` is the answer. Stock Steam can also be started while there is no core.
    pub fn put_order(&mut self, order: PlayOrder) -> Result<(), PlayWhy> {
        let in_steam = matches!(order, PlayOrder::Act { what, .. } if what == RunAct::InSteam);
        if !self.open || !self.working && !in_steam {
            return Err(PlayWhy::SignedOut);
        }
        if self.orders.len() >= MAX_ORDERS {
            return Err(PlayWhy::Busy);
        }
        self.orders.push_back(order);
        Ok(())
    }

    pub fn watch(&mut self, watch: Watch) {
        if self.open {
            self.news.watch = Some(watch);
        }
    }

    /// True if an item has to be put into the queue to the window.
    pub fn announce(&mut self) -> bool {
        let new = self.open && !self.announced && !self.out.is_empty();
        self.announced |= new;
        new
    }

    /// For the writer of that window.
    pub fn fetch(&mut self, window: u32) -> Vec<HostMsg> {
        if window != self.window || !self.open {
            return Vec::new();
        }
        self.announced = false;
        take(&mut self.out)
    }

    // --- fs-core ---

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_working(&mut self, working: bool) {
        self.working = working;
    }

    pub fn news(&mut self) -> News {
        take(&mut self.news)
    }

    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// With the number of its window, for the answer.
    pub fn next_change(&mut self) -> Option<(u32, Change)> {
        self.changes.pop_front().map(|change| (self.window, change))
    }

    pub fn has_orders(&self) -> bool {
        !self.orders.is_empty()
    }

    /// As `next_change`.
    pub fn next_order(&mut self) -> Option<(u32, PlayOrder)> {
        self.orders.pop_front().map(|order| (self.window, order))
    }

    /// How the run and the saves are now. Times of a conflict belong to the message before them, so
    /// all of it takes the place of all of the last one.
    pub fn post_run(&mut self, run: Vec<PlayMsg>) {
        let of_run = |msg: &HostMsg| {
            matches!(
                msg,
                HostMsg::Play(PlayMsg::Run { .. } | PlayMsg::Unsaved(_) | PlayMsg::Clash { .. })
            )
        };
        self.out.retain(|msg| !of_run(msg));
        if self.open {
            self.out.extend(run.into_iter().map(HostMsg::Play));
        }
    }

    /// All clicks get this answer. True if there were any.
    pub fn refuse_all(&mut self, why: Why) -> bool {
        let changes = take(&mut self.changes);
        for change in &changes {
            self.post(done(change, why, 0));
        }
        !changes.is_empty()
    }

    /// Dropped if that window is gone.
    pub fn answer(&mut self, window: u32, msg: HostMsg) {
        if window == self.window {
            self.post(msg);
        }
    }

    pub fn post(&mut self, msg: HostMsg) {
        if !self.open {
            return;
        }
        self.out.retain(|old| !begins_again(&msg, old));
        match self.out.iter_mut().find(|old| replaces(&msg, old)) {
            Some(old) => *old = msg,
            None => self.out.push(msg),
        }
    }
}

pub fn done(change: &Change, why: Why, code: u8) -> HostMsg {
    HostMsg::Done {
        request: change.request,
        app: change.app,
        why,
        code,
    }
}

/// Complete pictures only. An answer never takes the place of another.
fn replaces(new: &HostMsg, old: &HostMsg) -> bool {
    match (new, old) {
        (HostMsg::Downloads(_), HostMsg::Downloads(_))
        | (HostMsg::Folders(_), HostMsg::Folders(_))
        | (HostMsg::App(_), HostMsg::App(_))
        | (HostMsg::Update(_), HostMsg::Update(_))
        | (HostMsg::Pc(_), HostMsg::Pc(_)) => true,
        (HostMsg::RowState { id: new, .. }, HostMsg::RowState { id: old, .. }) => new == old,
        (HostMsg::Play(new), HostMsg::Play(old)) => matches!(
            (new, old),
            (PlayMsg::Play { .. }, PlayMsg::Play { .. })
                | (PlayMsg::LaunchText { .. }, PlayMsg::LaunchText { .. })
                | (PlayMsg::Licences { .. }, PlayMsg::Licences { .. })
        ),
        _ => false,
    }
}

/// The first part of a list makes all parts of the last one useless.
fn begins_again(new: &HostMsg, old: &HostMsg) -> bool {
    let (HostMsg::Play(new), HostMsg::Play(old)) = (new, old) else {
        return false;
    };
    match (new, old) {
        (PlayMsg::Goals { flags, .. }, PlayMsg::Goals { .. })
        | (PlayMsg::Extras { flags, .. }, PlayMsg::Extras { .. })
        | (PlayMsg::Groups { flags, .. }, PlayMsg::Groups { .. }) => flags & PART_FIRST != 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(request: u32) -> Change {
        Change {
            request,
            act: Act::Update,
            app: 7,
            arg: 0,
        }
    }

    fn row(id: u32, flags: u8) -> HostMsg {
        HostMsg::RowState { id, flags }
    }

    fn open_desk() -> (Desk, u32) {
        let mut desk = Desk::default();
        desk.set_working(true);
        let window = desk.new_window();
        desk.open();
        (desk, window)
    }

    #[test]
    fn clicks_keep_their_order_and_the_17th_is_refused() {
        let (mut desk, window) = open_desk();
        for n in 1..=16 {
            assert_eq!(desk.put(change(n)), Ok(()));
        }
        assert_eq!(desk.put(change(17)), Err(Why::QueueFull));
        let (from, first) = desk.next_change().unwrap();
        assert_eq!((from, first.request), (window, 1));
        assert_eq!(desk.put(change(18)), Ok(()));
        assert!(desk.refuse_all(Why::SignedOut) && !desk.has_changes());
        let answers = desk.fetch(window);
        assert_eq!(answers.len(), 16);
        assert!(answers.last() == Some(&done(&change(18), Why::SignedOut, 0)));
        assert!(!desk.refuse_all(Why::SignedOut));

        desk.set_working(false);
        assert_eq!(desk.put(change(19)), Err(Why::State));
    }

    #[test]
    fn orders_go_with_their_window() {
        let act = |what| PlayOrder::Act {
            request: 1,
            app: 7,
            what,
        };
        let (mut desk, window) = open_desk();
        for _ in 0..4 {
            assert_eq!(desk.put_order(act(RunAct::Stop)), Ok(()));
        }
        assert_eq!(desk.put_order(act(RunAct::Stop)), Err(PlayWhy::Busy));
        assert!(desk.next_order().is_some_and(|(from, _)| from == window));
        // No game may start long after its window was closed.
        desk.close();
        assert!(!desk.has_orders());
        assert_eq!(
            desk.put_order(act(RunAct::InSteam)),
            Err(PlayWhy::SignedOut)
        );
        desk.open();
        // Without a core, only stock Steam can start something.
        desk.set_working(false);
        assert_eq!(desk.put_order(act(RunAct::Stop)), Err(PlayWhy::SignedOut));
        assert_eq!(desk.put_order(act(RunAct::InSteam)), Ok(()));
    }

    /// Times of a conflict must never stand beside another message than their own.
    #[test]
    fn a_run_replaces_all_of_the_last_one() {
        let clash = |here| PlayMsg::Clash {
            app: 7,
            here,
            cloud: 9,
        };
        let (mut desk, window) = open_desk();
        desk.post_run(vec![PlayMsg::Unsaved(Vec::new()), clash(1)]);
        desk.post(row(7, 1));
        desk.post_run(vec![PlayMsg::Unsaved(Vec::new()), clash(2)]);
        let want = [
            row(7, 1),
            HostMsg::Play(PlayMsg::Unsaved(Vec::new())),
            HostMsg::Play(clash(2)),
        ];
        assert!(desk.fetch(window) == want);

        // The same for a list that begins again. Later parts stay together.
        let part = |flags| {
            HostMsg::Play(PlayMsg::Extras {
                app: 7,
                flags,
                dlc: Vec::new(),
            })
        };
        for flags in [PART_FIRST, 0, PART_FIRST, 2] {
            desk.post(part(flags));
        }
        assert!(desk.fetch(window) == [part(PART_FIRST), part(2)]);
    }

    #[test]
    fn nothing_reaches_another_window() {
        let (mut desk, old) = open_desk();
        desk.put(change(1)).unwrap();
        desk.put(change(2)).unwrap();
        let (from, taken) = desk.next_change().unwrap();
        desk.post(row(1, 0));
        assert!(desk.close() && !desk.close());
        assert!(desk.news().closed && !desk.has_changes());
        desk.post(row(2, 0));

        let new = desk.new_window();
        assert_eq!(desk.put(change(3)), Err(Why::State), "no hello yet");
        desk.watch(Watch::Downloads);
        desk.open();
        let news = desk.news();
        assert!(news.opened && news.watch.is_none());
        desk.answer(from, done(&taken, Why::None, 0));
        assert!(!desk.announce() && desk.fetch(new).is_empty());
        desk.answer(new, row(3, 0));
        assert!(desk.fetch(old).is_empty());
        assert_eq!(desk.fetch(new).len(), 1);
    }

    #[test]
    fn newer_pictures_replace_older_ones_until_they_are_fetched() {
        let (mut desk, window) = open_desk();
        assert!(!desk.announce(), "nothing to say");
        desk.post(row(1, 1));
        assert!(desk.announce() && !desk.announce());
        desk.post(HostMsg::Folders(Vec::new()));
        desk.post(row(2, 1));
        desk.post(row(1, 5));
        desk.post(HostMsg::Folders(Vec::new()));
        desk.post(done(&change(1), Why::None, 0));
        desk.post(done(&change(1), Why::None, 0));
        let out = desk.fetch(window);
        assert_eq!(out.len(), 5);
        assert!(out[0] == row(1, 5));
        assert!(!desk.announce());
        desk.post(row(1, 1));
        assert!(desk.announce(), "the next item");
    }
}
