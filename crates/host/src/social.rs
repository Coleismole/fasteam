//! Friends and chat: the queue between the window and `fs-core`, and the rules. No Windows calls
//! and no clock of its own, so that every rule can be tested in a table. The calls are in
//! `friends`.
//!
//! Nothing here has a `Debug`: all of it says something about people.

use std::collections::{HashMap, HashSet, VecDeque};
use std::mem::take;
use std::time::{Duration, Instant};

use hushwisp_core::Session;
use hushwisp_ipc::{
    HostMsg, Line, LinkState, Look, Presence, SayWhy, Secret, Shown, Social, SocialLoad, WebState,
    WebWhy,
};

/// More texts and reading marks than this are not kept.
const MAX_ORDERS: usize = 8;
/// A window that has not fetched this many lines gets the chat again as a whole.
const MAX_LINES: usize = 200;
/// Longest text to a friend, in bytes.
pub const MAX_TEXT: usize = 2_000;

// --- The desk ---

/// Something that the window wants.
pub enum Order {
    Look(Look),
    State(Presence),
    Say {
        request: u32,
        friend: u32,
        text: Secret,
        at: Instant,
    },
    Seen(u32),
    Older(u32),
}

/// Something for the window.
pub enum Out {
    Msg(HostMsg),
    /// A whole friends list.
    List(SocialLoad),
    /// Lines of the open chat, and how many.
    Lines(SocialLoad, usize),
}

/// What `fs-core` has not heard yet.
#[derive(Default)]
pub struct News {
    pub opened: bool,
    pub closed: bool,
}

/// Between the window and `fs-core`. Everything but the picture belongs to the current window and
/// goes with it. Texts are wiped when they are dropped.
pub struct SocialDesk {
    /// Number of the current window.
    window: u32,
    open: bool,
    /// The core takes orders.
    working: bool,
    news: News,
    orders: VecDeque<Order>,
    out: Vec<Out>,
    /// An item in the queue to the window will fetch `out`.
    announced: bool,
    state: Social,
    unread: Vec<(u32, u16)>,
    /// This window was given a complete list.
    list_sent: bool,
    pub chat_open: bool,
    pub request_open: bool,
}

impl Default for SocialDesk {
    fn default() -> Self {
        Self {
            window: 0,
            open: false,
            working: false,
            news: News::default(),
            orders: VecDeque::new(),
            out: Vec::new(),
            announced: false,
            state: Social::START,
            unread: Vec::new(),
            list_sent: false,
            chat_open: false,
            request_open: false,
        }
    }
}

pub fn said(request: u32, friend: u32, why: SayWhy, code: i32) -> HostMsg {
    HostMsg::Said {
        request,
        friend,
        why,
        code,
    }
}

impl SocialDesk {
    pub fn new_window(&mut self, number: u32) {
        self.close();
        self.window = number;
    }

    pub fn open(&mut self) {
        self.open = true;
        self.news = News {
            opened: true,
            closed: false,
        };
        self.post(HostMsg::Social(self.state));
        self.post(HostMsg::Unread(self.unread.clone()));
    }

    pub fn close(&mut self) {
        self.orders.clear();
        self.out.clear();
        self.announced = false;
        self.list_sent = false;
        self.chat_open = false;
        if take(&mut self.open) {
            self.news = News {
                opened: false,
                closed: true,
            };
        }
    }

    /// An order that makes an older one pointless takes its place.
    pub fn put(&mut self, order: Order) {
        if !self.open {
            return;
        }
        if !self.working {
            return self.refuse(order);
        }
        let orders = &mut self.orders;
        match &order {
            Order::Look(_) => {
                orders.retain(|old| !matches!(old, Order::Look(_) | Order::Older(_)));
            }
            Order::State(_) => orders.retain(|old| !matches!(old, Order::State(_))),
            Order::Older(_) => orders.retain(|old| !matches!(old, Order::Older(_))),
            Order::Seen(friend) => {
                orders.retain(|old| !matches!(old, Order::Seen(f) if f == friend));
            }
            Order::Say { .. } => {}
        }
        // At most one of each other kind waits, and none of those may get lost.
        let counted = |order: &Order| matches!(order, Order::Say { .. } | Order::Seen(_));
        if counted(&order) && orders.iter().filter(|old| counted(old)).count() >= MAX_ORDERS {
            if let Order::Say {
                request, friend, ..
            } = order
            {
                self.post(said(request, friend, SayWhy::TooFast, 0));
            }
            return;
        }
        orders.push_back(order);
    }

    fn refuse(&mut self, order: Order) {
        match order {
            Order::Say {
                request, friend, ..
            } => self.post(said(request, friend, SayWhy::SignedOut, 0)),
            // The window shows its choice already, so it has to hear that nothing came of it.
            Order::State(_) => self.repeat_state(),
            _ => {}
        }
    }

    /// Drops what waits. Texts get their answer. Returns a choice of the user: that one must
    /// not get lost, or an older one would come back at the next start.
    pub fn refuse_all(&mut self) -> Option<Presence> {
        let mut choice = None;
        for order in take(&mut self.orders) {
            match order {
                Order::State(state) => choice = Some(state),
                order => self.refuse(order),
            }
        }
        choice
    }

    /// As `refuse_all`, for a connection that may come back: what the window looks at still
    /// counts.
    pub fn refuse_texts(&mut self) {
        for order in take(&mut self.orders) {
            match order {
                Order::Look(_) | Order::State(_) => self.orders.push_back(order),
                order => self.refuse(order),
            }
        }
    }

    pub fn set_working(&mut self, working: bool) {
        self.working = working;
    }

    pub fn news(&mut self) -> News {
        take(&mut self.news)
    }

    pub fn window(&self) -> u32 {
        self.window
    }

    pub fn has_order(&self, ready: impl Fn(&Order) -> bool) -> bool {
        self.orders.iter().any(ready)
    }

    /// The first one that can be done now. A choice of the user comes before everything else.
    pub fn next_order(&mut self, ready: impl Fn(&Order) -> bool) -> Option<Order> {
        let choice = |order: &Order| matches!(order, Order::State(_));
        let at =
            (self.orders.iter().position(choice)).or_else(|| self.orders.iter().position(ready))?;
        self.orders.remove(at)
    }

    /// True if something has changed.
    pub fn change(&mut self, change: impl FnOnce(&mut Social)) -> bool {
        let old = self.state;
        change(&mut self.state);
        let changed = self.state != old;
        if changed {
            self.repeat_state();
        }
        changed
    }

    pub fn repeat_state(&mut self) {
        self.post(HostMsg::Social(self.state));
    }

    /// True if something has changed.
    pub fn set_unread(&mut self, unread: Vec<(u32, u16)>) -> bool {
        if self.unread == unread {
            return false;
        }
        self.unread.clone_from(&unread);
        self.post(HostMsg::Unread(unread));
        true
    }

    /// For a window that has dropped its counts.
    pub fn repeat_unread(&mut self) {
        self.post(HostMsg::Unread(self.unread.clone()));
    }

    pub fn has_unread(&self) -> bool {
        !self.unread.is_empty()
    }

    pub fn post(&mut self, msg: HostMsg) {
        if !self.open {
            return;
        }
        // Complete pictures only. An answer never takes the place of another.
        let same = |old: &Out| match (&msg, old) {
            (HostMsg::Social(_), Out::Msg(HostMsg::Social(_)))
            | (HostMsg::Unread(_), Out::Msg(HostMsg::Unread(_))) => true,
            (HostMsg::Friend(new), Out::Msg(HostMsg::Friend(old))) => {
                new.as_bytes().get(..4) == old.as_bytes().get(..4)
            }
            _ => false,
        };
        match self.out.iter_mut().find(|old| same(old)) {
            Some(old) => *old = Out::Msg(msg),
            None => self.out.push(Out::Msg(msg)),
        }
    }

    /// Dropped if that window is gone.
    pub fn answer(&mut self, window: u32, msg: HostMsg) {
        if window == self.window {
            self.post(msg);
        }
    }

    /// Takes the place of every row that has not been fetched yet.
    ///
    /// True for the first complete one of this window.
    pub fn post_list(&mut self, window: u32, list: SocialLoad, complete: bool) -> bool {
        if !self.open || window != self.window {
            return false;
        }
        self.out
            .retain(|old| !matches!(old, Out::List(_) | Out::Msg(HostMsg::Friend(_))));
        self.out.push(Out::List(list));
        let first = complete && !self.list_sent;
        self.list_sent |= complete;
        first
    }

    /// `reset`: the window gets all lines again and drops those that it has. False if too many
    /// wait: then the chat has to be sent again as a whole.
    pub fn post_lines(
        &mut self,
        window: u32,
        lines: SocialLoad,
        count: usize,
        reset: bool,
    ) -> bool {
        if !self.open || window != self.window {
            return true;
        }
        let waiting: usize = (self.out.iter())
            .map(|old| match old {
                Out::Lines(_, count) => *count,
                _ => 0,
            })
            .sum();
        let fits = reset || waiting + count <= MAX_LINES;
        if reset || !fits {
            self.out.retain(|old| !matches!(old, Out::Lines(..)));
        }
        if fits {
            self.out.push(Out::Lines(lines, count));
        }
        fits
    }

    /// True if an item has to be put into the queue to the window.
    pub fn announce(&mut self) -> bool {
        let new = self.open && !self.announced && !self.out.is_empty();
        self.announced |= new;
        new
    }

    /// For the writer of that window.
    pub fn fetch(&mut self, window: u32) -> Vec<Out> {
        if window != self.window || !self.open {
            return Vec::new();
        }
        self.announced = false;
        take(&mut self.out)
    }

    /// The bits of `QUERY_SOCIAL` that this knows.
    pub fn query(&self) -> usize {
        use hushwisp_ipc::control::*;
        let bit = |on: bool, bit: usize| if on { bit } else { 0 };
        bit(self.list_sent, SOCIAL_LIST)
            | bit(self.chat_open, SOCIAL_CHAT)
            | bit(self.state.link == LinkState::Ready, SOCIAL_LINK_READY)
            | bit(self.request_open, SOCIAL_REQUEST)
            | bit(self.state.shown != Shown::Nothing, SOCIAL_ANNOUNCED)
    }

    /// Of the web view.
    pub fn set_web(&mut self, web: WebState, why: WebWhy) -> bool {
        self.change(|s| (s.web, s.web_why) = (web, why))
    }
}

// --- What others see ---

const AWAY: Duration = Duration::from_secs(5 * 60);
const SNOOZE: Duration = Duration::from_secs(2 * 60 * 60);
const STATE_PAUSE: Duration = Duration::from_secs(5);
const STATE_WINDOW: Duration = Duration::from_secs(5 * 60);
const STATES: usize = 10;

/// Decides which state is announced and when.
pub struct OwnState {
    choice: Presence,
    shown: Shown,
    /// The user has chosen, and nothing was sent since.
    chosen: bool,
    /// When something was sent, for the limits. They hold over several sign-ins.
    sent: VecDeque<Instant>,
}

impl OwnState {
    pub fn new(choice: Presence) -> Self {
        Self {
            choice,
            shown: Shown::Nothing,
            chosen: false,
            sent: VecDeque::new(),
        }
    }

    pub fn choice(&self) -> Presence {
        self.choice
    }

    pub fn shown(&self) -> Shown {
        self.shown
    }

    pub fn choose(&mut self, choice: Presence) {
        self.choice = choice;
        self.chosen = true;
    }

    /// The choice does not count any more, and nobody has made another one.
    pub fn reset(&mut self) {
        self.choice = Presence::Unset;
        self.chosen = false;
    }

    /// Only then it matters how long nobody has used the PC.
    pub fn needs_idle(&self) -> bool {
        self.choice == Presence::Online
    }

    /// What has to be sent now, and whether it is the first since the sign-in. Asked while the
    /// link is ready.
    pub fn due(&mut self, idle: Duration, now: Instant) -> Option<(Shown, bool)> {
        let want = match self.choice {
            Presence::Unset => return None,
            Presence::Online if idle >= SNOOZE => Shown::Snooze,
            Presence::Online if idle >= AWAY => Shown::Away,
            Presence::Online => Shown::Online,
            Presence::Invisible => Shown::Invisible,
            Presence::Offline if self.shown == Shown::Nothing => return None,
            Presence::Offline => Shown::Offline,
        };
        if want == self.shown {
            self.chosen = false;
            return None;
        }
        // Being seen too long is worse than one message too many.
        let hides = matches!(want, Shown::Invisible | Shown::Offline);
        if !(hides && self.chosen) && !self.has_room(now) {
            return None;
        }
        Some((want, self.shown == Shown::Nothing))
    }

    fn has_room(&mut self, now: Instant) -> bool {
        while self
            .sent
            .front()
            .is_some_and(|at| *at + STATE_WINDOW <= now)
        {
            self.sent.pop_front();
        }
        let rested = self.sent.back().is_none_or(|at| *at + STATE_PAUSE <= now);
        rested && self.sent.len() < STATES
    }

    pub fn sent(&mut self, shown: Shown, now: Instant) {
        self.shown = shown;
        self.chosen = false;
        self.sent.push_back(now);
    }

    /// The sign-in is lost. Valve forgets the state as well.
    pub fn lost(&mut self) {
        self.shown = Shown::Nothing;
    }

    /// Before a Quit or a sign-out.
    pub fn needs_goodbye(&self) -> bool {
        !matches!(self.shown, Shown::Nothing | Shown::Offline)
    }
}

// --- Unread messages ---

const MAX_COUNTED: usize = 255;
const MAX_UNREAD: u16 = 999;

#[derive(Default)]
struct Unread {
    count: u16,
    /// Of the last message, 0 if unknown.
    last: u32,
    /// How many of them came since the server was asked.
    new: u16,
}

#[derive(Default)]
pub struct Counts(HashMap<u32, Unread>);

impl Counts {
    pub fn add(&mut self, friend: u32, time: u32) {
        if self.0.len() >= MAX_COUNTED && !self.0.contains_key(&friend) {
            return;
        }
        let unread = self.0.entry(friend).or_default();
        unread.count = (unread.count + 1).min(MAX_UNREAD);
        unread.new = (unread.new + 1).min(MAX_UNREAD);
        unread.last = unread.last.max(time);
    }

    /// The server is asked now.
    pub fn asked(&mut self) {
        self.0.values_mut().for_each(|unread| unread.new = 0);
    }

    /// Its answer. It may or may not know the messages that came since then.
    pub fn answered(&mut self, sessions: &[Session]) {
        let mut old = take(&mut self.0);
        let known = sessions.iter().map(|s| (s.friend, s.unread));
        let fresh: Vec<_> = (old.iter())
            .filter(|(_, unread)| unread.new > 0)
            .map(|(friend, unread)| (*friend, unread.new))
            .collect();
        for (friend, count) in known.chain(fresh) {
            if count == 0 || (self.0.len() >= MAX_COUNTED && !self.0.contains_key(&friend)) {
                continue;
            }
            let unread = self.0.entry(friend).or_insert_with(|| Unread {
                count: 0,
                ..old.remove(&friend).unwrap_or_default()
            });
            unread.count = unread.count.max(count).min(MAX_UNREAD);
        }
    }

    /// Somebody has read this chat up to this time.
    pub fn read(&mut self, friend: u32, time: u32) {
        if self
            .0
            .get(&friend)
            .is_some_and(|unread| time >= unread.last)
        {
            self.0.remove(&friend);
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn list(&self) -> Vec<(u32, u16)> {
        let mut list: Vec<_> = self.0.iter().map(|(id, u)| (*id, u.count)).collect();
        list.sort_unstable();
        list
    }
}

// --- The open chat ---

/// Lines that a chat holds at most, by loading older ones.
const MAX_HISTORY: usize = 500;

/// The chat that the window shows.
pub struct Chat {
    pub friend: u32,
    pub window: u32,
    /// The window has the newest lines.
    pub loaded: bool,
    /// Came before that.
    early: Vec<Line>,
    /// The newest lines could not be loaded, so nothing waits for them.
    pub failed: bool,
    /// Time and ordinal of what the window has.
    shown: HashSet<(u32, u32)>,
    /// Of the oldest and the newest line.
    ends: Option<((u32, u32), (u32, u32))>,
    more: bool,
}

/// Puts lines in order and drops those that the window has.
fn arrange(shown: &mut HashSet<(u32, u32)>, mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by_key(|line| (line.time, line.ordinal));
    lines.retain(|line| shown.insert((line.time, line.ordinal)));
    lines
}

impl Chat {
    pub fn new(friend: u32, window: u32) -> Self {
        Self {
            friend,
            window,
            loaded: false,
            early: Vec::new(),
            failed: false,
            shown: HashSet::new(),
            ends: None,
            more: false,
        }
    }

    /// The history has to be loaded again. New lines wait for it from now on.
    pub fn reload(&mut self) {
        *self = Self::new(self.friend, self.window);
    }

    fn take_in(&mut self, lines: Vec<Line>) -> Vec<Line> {
        let lines = arrange(&mut self.shown, lines);
        if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
            let (first, last) = ((first.time, first.ordinal), (last.time, last.ordinal));
            let (oldest, newest) = self.ends.unwrap_or((first, last));
            self.ends = Some((oldest.min(first), newest.max(last)));
        }
        lines
    }

    /// The newest page, with what has come meanwhile.
    pub fn first_page(&mut self, mut lines: Vec<Line>, more: bool) -> Vec<Line> {
        lines.append(&mut self.early);
        self.loaded = true;
        self.failed = false;
        self.more = more;
        self.take_in(lines)
    }

    /// There is no newest page. Returns what has waited for it: a text that was sent must not
    /// vanish.
    pub fn first_page_failed(&mut self) -> Vec<Line> {
        self.failed = true;
        let early = std::mem::take(&mut self.early);
        self.take_in(early)
    }

    pub fn older_page(&mut self, lines: Vec<Line>, more: bool) -> Vec<Line> {
        // A page without a new line would be asked for again and again.
        let lines = self.take_in(lines);
        self.more = more && !lines.is_empty();
        lines
    }

    /// Whether the window may ask for older lines.
    pub fn has_older(&self) -> bool {
        self.loaded && self.more && self.shown.len() < MAX_HISTORY
    }

    pub fn oldest(&self) -> Option<(u32, u32)> {
        self.ends.map(|(oldest, _)| oldest)
    }

    /// Time of the newest line that the window has.
    pub fn newest(&self) -> Option<u32> {
        self.ends.map(|(_, (time, _))| time)
    }

    /// What of these the window may get now.
    pub fn new_lines(&mut self, lines: Vec<Line>) -> Vec<Line> {
        if !self.loaded && !self.failed {
            self.early.extend(lines);
            return Vec::new();
        }
        self.take_in(lines)
    }
}

// --- Texts to friends ---

const MINUTE: Duration = Duration::from_secs(60);
const PER_FRIEND: usize = 10;
const PER_MINUTE: usize = 20;
/// Between two texts.
const SAY_PAUSE: Duration = Duration::from_secs(1);

/// Our own limits. The core has none on this path.
#[derive(Default)]
pub struct SayLimits {
    /// Time and friend.
    sent: VecDeque<(Instant, u32)>,
    limited: Option<Instant>,
}

impl SayLimits {
    /// `at`: when the user has pressed the key.
    pub fn check(&mut self, friend: u32, at: Instant) -> Result<(), SayWhy> {
        if self.limited.is_some_and(|until| at < until) {
            return Err(SayWhy::Limited);
        }
        while self
            .sent
            .front()
            .is_some_and(|(old, _)| *old + MINUTE <= at)
        {
            self.sent.pop_front();
        }
        let rested = (self.sent.back()).is_none_or(|(old, _)| *old + SAY_PAUSE <= at);
        let to_friend = self.sent.iter().filter(|(_, to)| *to == friend).count();
        if !rested || to_friend >= PER_FRIEND || self.sent.len() >= PER_MINUTE {
            return Err(SayWhy::TooFast);
        }
        Ok(())
    }

    pub fn sent(&mut self, friend: u32, at: Instant) {
        self.sent.push_back((at, friend));
    }

    /// Valve limits us.
    pub fn limited(&mut self, now: Instant) {
        self.limited = Some(now + MINUTE);
    }
}

/// What Valve's answer to a text means. The number is an EResult.
pub fn say_why(code: i32) -> SayWhy {
    match code {
        15 => SayWhy::NotFriend,
        84 => SayWhy::Limited,
        _ => SayWhy::Failed,
    }
}

/// Says what the user must have chosen and what is announced for a text to go out.
pub fn may_speak(choice: Presence, shown: Shown) -> bool {
    matches!(choice, Presence::Online | Presence::Invisible) && shown != Shown::Nothing
}

// --- Marks for what was read ---

const READ_PAUSE: Duration = Duration::from_secs(2);

/// At most one mark per friend and pause. The last one is not lost.
#[derive(Default)]
pub struct ReadMarks {
    waiting: HashMap<u32, u32>,
    sent: HashMap<u32, Instant>,
}

impl ReadMarks {
    pub fn want(&mut self, friend: u32, time: u32) {
        let old = self.waiting.entry(friend).or_default();
        *old = time.max(*old);
    }

    pub fn due(&mut self, now: Instant) -> Option<(u32, u32)> {
        self.sent.retain(|_, at| *at + READ_PAUSE > now);
        let friend = *(self.waiting.keys()).find(|friend| !self.sent.contains_key(friend))?;
        let time = self.waiting.remove(&friend)?;
        self.sent.insert(friend, now);
        Some((friend, time))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

// --- Notices ---

const NOTICE_PAUSE: Duration = Duration::from_secs(5);

/// What a balloon is about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// How many, and from whom if they are all from one friend.
    Messages(u32, Option<u32>),
    Request,
    /// The list is done. With the app that came last, and whether one has failed.
    Downloads(u32, bool),
}

#[derive(Default)]
pub struct Notices {
    messages: Option<(u32, Option<u32>)>,
    request: bool,
    downloads: Option<(u32, bool)>,
    last: Option<Instant>,
    /// Received requests at the last look. `None`: not looked at since the sign-in.
    requests: Option<u32>,
}

impl Notices {
    pub fn message(&mut self, friend: u32) {
        self.messages = Some(match self.messages {
            None => (1, Some(friend)),
            Some((count, from)) => (count + 1, from.filter(|from| *from == friend)),
        });
    }

    pub fn requests(&mut self, count: u32) {
        self.request |= self.requests.is_some_and(|old| count > old);
        self.requests = Some(count);
    }

    pub fn downloads(&mut self, app: u32, failed: bool) {
        self.downloads = Some((app, failed));
    }

    /// The user wants none.
    pub fn drop_waiting(&mut self) {
        self.messages = None;
        self.request = false;
        self.downloads = None;
    }

    /// The end of a sign-in.
    pub fn clear(&mut self) {
        self.drop_waiting();
        self.requests = None;
    }

    /// The next one, if it is time.
    pub fn due(&mut self, now: Instant) -> Option<Notice> {
        if self.last.is_some_and(|last| now < last + NOTICE_PAUSE) {
            return None;
        }
        let notice = match self.messages.take() {
            Some((count, from)) => Notice::Messages(count, from),
            None if take(&mut self.request) => Notice::Request,
            None => {
                let (app, failed) = self.downloads.take()?;
                Notice::Downloads(app, failed)
            }
        };
        self.last = Some(now);
        Some(notice)
    }
}

/// `name`: only if the user allows it, and if it is about one friend or game.
pub fn notice_text(notice: Notice, name: Option<&str>) -> Secret {
    let text = match (notice, name) {
        (Notice::Request, _) => "New friend request".to_owned(),
        (Notice::Downloads(_, true), _) => "A download needs your attention".to_owned(),
        (Notice::Downloads(..), Some(name)) if !name.is_empty() => {
            format!("{name} has been downloaded")
        }
        (Notice::Downloads(..), _) => "Downloads have finished".to_owned(),
        (Notice::Messages(_, Some(_)), Some(name)) if !name.is_empty() => {
            format!("New message from {name}")
        }
        (Notice::Messages(1, _), _) => "New message".to_owned(),
        (Notice::Messages(count, _), _) => format!("{count} new messages"),
    };
    Secret::from_vec(text.into_bytes())
}

/// What a click on a balloon opens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Only the window.
    None,
    Chat(u32),
    Friends,
    Downloads,
}

impl Target {
    /// Another notice has come before the click.
    pub fn and(self, notice: Notice) -> Self {
        let new = match notice {
            Notice::Messages(_, Some(friend)) => Target::Chat(friend),
            Notice::Downloads(..) => Target::Downloads,
            _ => Target::Friends,
        };
        match self {
            Target::None => new,
            old if old == new => new,
            Target::Downloads => Target::None,
            _ if new == Target::Downloads => Target::None,
            _ => Target::Friends,
        }
    }
}

// --- The friends list ---

const LIST_PAUSE: Duration = Duration::from_secs(2);
/// Between two hand-overs of single rows. Each one wakes three threads and the window.
const CHANGES_PAUSE: Duration = Duration::from_secs(2);
const COUNT_PAUSE: Duration = Duration::from_secs(10);
const LIST_PATIENCE: Duration = Duration::from_secs(30);
/// Above this many changes the whole list is cheaper.
const MAX_CHANGES: usize = 32;

/// Decides when the list, or single rows of it, have to be read.
#[derive(Default)]
pub struct ListPlan {
    /// A window looks at the list.
    pub watched: bool,
    due: Option<Instant>,
    /// Until when we do not say that there is no list.
    patience: Option<Instant>,
    last: Option<Instant>,
    changed: Vec<u32>,
    /// When rows were last handed over.
    handed: Option<Instant>,
}

impl ListPlan {
    /// A window wants the list.
    pub fn look(&mut self, now: Instant) {
        self.watched = true;
        self.due = Some(now);
        self.patience = Some(now + LIST_PATIENCE);
        self.changed.clear();
    }

    pub fn look_away(&mut self) {
        *self = Self {
            last: self.last,
            ..Self::default()
        };
    }

    /// One row. Dropped if nobody looks.
    pub fn row_changed(&mut self, friend: u32, now: Instant) {
        if !self.watched || self.changed.contains(&friend) {
            return;
        }
        self.changed.push(friend);
        if self.changed.len() > MAX_CHANGES {
            self.all_changed(false, now);
        }
    }

    /// `counts`: the number of requests is of interest even if nobody looks.
    pub fn all_changed(&mut self, counts: bool, now: Instant) {
        let pause = match self.watched {
            true => LIST_PAUSE,
            false if counts => COUNT_PAUSE,
            false => return,
        };
        self.changed.clear();
        let at = self.last.map_or(now, |last| now.max(last + pause));
        self.due.get_or_insert(at);
    }

    pub fn is_due(&self, now: Instant) -> bool {
        self.due.is_some_and(|due| due <= now)
    }

    pub fn begun(&mut self, now: Instant) {
        self.due = None;
        self.patience = None;
        self.last = Some(now);
        self.changed.clear();
    }

    /// The core has no list yet. True if the window has to hear of it now.
    pub fn no_list(&mut self, now: Instant) -> bool {
        let patient = self.watched && self.patience.is_some_and(|until| now < until);
        if patient {
            return false;
        }
        self.due = None;
        self.watched && self.patience.take().is_some()
    }

    /// Rows to read. None while the whole list is about to be read, or soon after the last ones.
    pub fn take_changed(&mut self, now: Instant) -> Vec<u32> {
        let rested = self.handed.is_none_or(|at| at + CHANGES_PAUSE <= now);
        if self.due.is_some() || self.changed.is_empty() || !rested {
            return Vec::new();
        }
        self.handed = Some(now);
        take(&mut self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hushwisp_ipc::{pack_friend, FriendList, FriendRow, LineKind, Mood, Relation};

    const SECOND: Duration = Duration::from_secs(1);
    const NONE: Duration = Duration::ZERO;

    fn text(bytes: &[u8]) -> Secret {
        Secret::from_vec(bytes.to_vec())
    }

    fn line(time: u32, ordinal: u32) -> Line {
        Line {
            time,
            ordinal,
            from_me: false,
            kind: LineKind::Text,
            goes_on: false,
            text: text(b"x"),
        }
    }

    fn times(lines: &[Line]) -> Vec<(u32, u32)> {
        lines.iter().map(|l| (l.time, l.ordinal)).collect()
    }

    // --- The desk ---

    fn say(request: u32) -> Order {
        Order::Say {
            request,
            friend: 5,
            text: text(b"Hi"),
            at: Instant::now(),
        }
    }

    fn open_desk() -> SocialDesk {
        let mut desk = SocialDesk::default();
        desk.set_working(true);
        desk.new_window(1);
        desk.open();
        assert_eq!(desk.fetch(1).len(), 2, "the state and the unread ones");
        desk
    }

    /// Requests and reasons of all answers.
    fn answers(desk: &mut SocialDesk, window: u32) -> Vec<(u32, u8)> {
        let answer = |out| match out {
            Out::Msg(HostMsg::Said { request, why, .. }) => Some((request, why as u8)),
            _ => None,
        };
        desk.fetch(window).into_iter().filter_map(answer).collect()
    }

    fn list() -> SocialLoad {
        FriendList::new().finish()
    }

    fn row(id: u32) -> HostMsg {
        HostMsg::Friend(pack_friend(&FriendRow {
            id,
            relation: Relation::Friend,
            mood: Mood::Online,
            app: 0,
            avatar: [0; 20],
            name: "",
            nick: "",
            game: "",
        }))
    }

    #[test]
    fn the_newest_look_counts_and_a_choice_comes_first() {
        let mut desk = open_desk();
        desk.put(Order::Look(Look::Friends));
        desk.put(say(1));
        desk.put(Order::Older(5));
        desk.put(Order::Look(Look::Chat(6)));
        desk.put(Order::State(Presence::Online));
        desk.put(Order::State(Presence::Invisible));
        let all = |_: &Order| true;
        assert!(matches!(
            desk.next_order(all),
            Some(Order::State(Presence::Invisible))
        ));
        // A text that has to wait does not hold up the rest.
        let no_text = |order: &Order| !matches!(order, Order::Say { .. });
        let next = desk.next_order(no_text);
        assert!(matches!(next, Some(Order::Look(Look::Chat(6)))));
        assert!(!desk.has_order(no_text) && desk.next_order(no_text).is_none());
        assert!(matches!(desk.next_order(all), Some(Order::Say { .. })));
        assert!(desk.next_order(all).is_none());
    }

    #[test]
    fn the_ninth_text_is_refused_and_no_choice_is_lost() {
        let mut desk = open_desk();
        for n in 1..=9 {
            desk.put(say(n));
        }
        desk.put(Order::Look(Look::Friends));
        desk.put(Order::State(Presence::Offline));
        assert_eq!(answers(&mut desk, 1), [(9, SayWhy::TooFast as u8)]);
        desk.refuse_texts();
        let refused = SayWhy::SignedOut as u8;
        assert_eq!(answers(&mut desk, 1).len(), 8);
        assert!(desk.has_order(|order| matches!(order, Order::Look(_))));
        desk.put(say(10));
        assert!(desk.refuse_all() == Some(Presence::Offline));
        assert_eq!(answers(&mut desk, 1), [(10, refused)]);
        assert!(!desk.has_order(|_| true));
        // Nobody takes orders any more.
        desk.set_working(false);
        desk.put(say(11));
        assert_eq!(answers(&mut desk, 1), [(11, refused)]);
    }

    #[test]
    fn nothing_reaches_another_window() {
        let mut desk = open_desk();
        desk.put(say(1));
        desk.post(row(1));
        desk.close();
        assert!(!desk.has_order(|_| true) && desk.news().closed);
        desk.put(say(2));
        desk.new_window(2);
        desk.put(say(3));
        assert!(!desk.has_order(|_| true), "no hello yet");
        desk.open();
        assert_eq!(desk.fetch(2).len(), 2);
        desk.answer(1, said(1, 5, SayWhy::Sent, 0));
        assert!(!desk.post_list(1, list(), true));
        assert!(desk.post_lines(1, list(), 5, false));
        assert!(!desk.announce() && desk.fetch(2).is_empty());
        assert_eq!(desk.query(), 0);
        desk.answer(2, said(2, 5, SayWhy::Sent, 0));
        assert!(desk.announce() && !desk.announce() && desk.fetch(1).is_empty());
        assert_eq!(desk.fetch(2).len(), 1);
    }

    #[test]
    fn newer_pictures_replace_older_ones() {
        let mut desk = open_desk();
        for id in [1, 2, 1] {
            desk.post(row(id));
        }
        assert!(desk.set_unread(vec![(1, 1)]) && desk.set_unread(vec![(1, 2)]));
        assert!(!desk.set_unread(vec![(1, 2)]));
        assert!(desk.change(|s| s.news = true) && !desk.change(|s| s.news = true));
        assert_eq!(desk.fetch(1).len(), 4);
        desk.post(row(1));
        assert!(!desk.post_list(1, list(), false) && desk.post_list(1, list(), true));
        assert!(!desk.post_list(1, list(), true));
        desk.post(row(2));
        let out = desk.fetch(1);
        assert!(matches!(out[..], [Out::List(_), Out::Msg(_)]));
        assert_eq!(desk.query(), hushwisp_ipc::control::SOCIAL_LIST);
    }

    #[test]
    fn a_slow_window_gets_the_chat_again_as_a_whole() {
        let mut desk = open_desk();
        assert!(desk.post_lines(1, list(), 50, true));
        for _ in 0..3 {
            assert!(desk.post_lines(1, list(), 50, false));
        }
        assert!(!desk.post_lines(1, list(), 1, false));
        assert!(desk.fetch(1).is_empty());
        assert!(desk.post_lines(1, list(), 10, false) && desk.post_lines(1, list(), 50, true));
        assert_eq!(desk.fetch(1).len(), 1);
    }

    // --- What others see ---

    /// Sends what is due and returns it.
    fn next(own: &mut OwnState, idle: Duration, now: Instant) -> Option<(Shown, bool)> {
        let due = own.due(idle, now);
        if let Some((shown, _)) = due {
            own.sent(shown, now);
        }
        due
    }

    #[test]
    fn every_row_of_the_table_for_the_own_state() {
        let now = Instant::now();
        let hours = 3600 * SECOND;
        for (choice, idle, want) in [
            (Presence::Unset, NONE, None),
            (Presence::Unset, 9 * hours, None),
            (Presence::Offline, NONE, None),
            (Presence::Invisible, 9 * hours, Some(Shown::Invisible)),
            (Presence::Online, NONE, Some(Shown::Online)),
            (Presence::Online, 299 * SECOND, Some(Shown::Online)),
            (Presence::Online, 300 * SECOND, Some(Shown::Away)),
            (Presence::Online, 2 * hours, Some(Shown::Snooze)),
        ] {
            // Stored, at a sign-in.
            let mut own = OwnState::new(choice);
            assert!(next(&mut own, idle, now) == want.map(|shown| (shown, true)));
            assert!(next(&mut own, idle, now + 60 * SECOND).is_none(), "once");
            assert!(own.shown() == want.unwrap_or(Shown::Nothing));
            assert_eq!(own.needs_goodbye(), want.is_some());
            // A reconnect.
            own.lost();
            assert!(own.shown() == Shown::Nothing && !own.needs_goodbye());
            let later = now + 60 * SECOND;
            assert!(next(&mut own, idle, later) == want.map(|shown| (shown, true)));
            // Nobody knows the choice any more.
            own.reset();
            assert!(next(&mut own, idle, later + 60 * SECOND).is_none());
        }
    }

    #[test]
    fn idle_and_back() {
        let start = Instant::now();
        let at = |s: u32| start + s * SECOND;
        let mut own = OwnState::new(Presence::Online);
        assert!(own.needs_idle());
        let mut step = |idle: u32, s: u32| next(&mut own, idle * SECOND, at(s)).map(|due| due.0);
        assert!(step(0, 0) == Some(Shown::Online));
        assert!(step(300, 300) == Some(Shown::Away));
        assert!(step(301, 301).is_none());
        assert!(step(0, 302).is_none(), "too soon");
        assert!(step(3, 305) == Some(Shown::Online));
        assert!(step(7200, 8000) == Some(Shown::Snooze));
    }

    #[test]
    fn a_choice_to_hide_never_waits() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let mut own = OwnState::new(Presence::Unset);
        own.choose(Presence::Online);
        assert!(next(&mut own, NONE, now) == Some((Shown::Online, true)));
        own.choose(Presence::Invisible);
        assert!(next(&mut own, NONE, now + ms(1)) == Some((Shown::Invisible, false)));
        own.choose(Presence::Online);
        assert!(next(&mut own, NONE, now + ms(2)).is_none());
        assert!(own.shown() == Shown::Invisible, "not shown yet");
        // The newest one wins.
        own.choose(Presence::Offline);
        assert!(next(&mut own, NONE, now + ms(3)) == Some((Shown::Offline, false)));
        own.choose(Presence::Online);
        assert!(next(&mut own, NONE, now + 6 * SECOND).is_some());

        // Ten in five minutes.
        let mut own = OwnState::new(Presence::Online);
        for n in 0..10 {
            let idle = if n % 2 == 0 { NONE } else { 300 * SECOND };
            assert!(next(&mut own, idle, now + n * 6 * SECOND).is_some());
        }
        let late = now + 100 * SECOND;
        assert!(next(&mut own, NONE, late).is_none());
        own.choose(Presence::Invisible);
        assert!(next(&mut own, NONE, late).is_some());
        own.choose(Presence::Online);
        assert!(next(&mut own, NONE, late + 60 * SECOND).is_none());
        assert!(next(&mut own, NONE, now + 400 * SECOND).is_some());
    }

    #[test]
    fn offline_is_sent_once_and_only_after_something_else() {
        let now = Instant::now();
        let mut own = OwnState::new(Presence::Unset);
        own.choose(Presence::Offline);
        assert!(next(&mut own, NONE, now).is_none());
        own.choose(Presence::Online);
        assert!(next(&mut own, NONE, now).is_some());
        own.choose(Presence::Offline);
        assert!(next(&mut own, NONE, now) == Some((Shown::Offline, false)));
        own.choose(Presence::Offline);
        assert!(next(&mut own, NONE, now).is_none() && !own.needs_goodbye());
        own.lost();
        assert!(
            next(&mut own, NONE, now + 60 * SECOND).is_none(),
            "after a reconnect"
        );
    }

    // --- Counts ---

    fn session(friend: u32, unread: u16) -> Session {
        Session { friend, unread }
    }

    #[test]
    fn counts_grow_and_are_cleared() {
        let mut counts = Counts::default();
        counts.answered(&[session(1, 3), session(2, 0), session(3, 5000)]);
        assert_eq!(counts.list(), [(1, 3), (3, 999)]);
        counts.add(1, 100);
        counts.add(4, 50);
        counts.add(3, 100);
        assert_eq!(counts.list(), [(1, 4), (3, 999), (4, 1)]);
        counts.read(1, 99);
        counts.read(4, 50);
        counts.read(9, 50);
        assert_eq!(counts.list(), [(1, 4), (3, 999)]);

        // What came between the question and the answer is counted once.
        counts.asked();
        counts.add(1, 101);
        counts.add(5, 101);
        counts.answered(&[session(1, 5)]);
        assert_eq!(counts.list(), [(1, 5), (5, 1)]);
        counts.read(1, 100);
        assert_eq!(counts.list()[0], (1, 5), "the last message is newer");
        counts.clear();
        for friend in 1..=300 {
            counts.add(friend, 1);
        }
        assert_eq!(counts.list().len(), MAX_COUNTED);
        counts.answered(&(1..=300).map(|n| session(n, 1)).collect::<Vec<_>>());
        assert_eq!(counts.list().len(), MAX_COUNTED);
    }

    // --- Chat ---

    #[test]
    fn lines_are_in_order_and_shown_once() {
        let mut chat = Chat::new(5, 1);
        assert!(chat.new_lines(vec![line(9, 0), line(8, 1)]).is_empty());
        assert!(!chat.has_older() && chat.newest().is_none());
        let page = chat.first_page(vec![line(7, 0), line(8, 1), line(8, 0)], true);
        assert_eq!(times(&page), [(7, 0), (8, 0), (8, 1), (9, 0)]);
        assert!(chat.has_older() && chat.oldest() == Some((7, 0)) && chat.newest() == Some(9));
        let new = chat.new_lines(vec![line(10, 1), line(9, 0), line(10, 0), line(10, 1)]);
        assert_eq!(times(&new), [(10, 0), (10, 1)]);
        let older = chat.older_page(vec![line(5, 0), line(6, 0), line(7, 0)], true);
        assert_eq!(times(&older), [(5, 0), (6, 0)]);
        assert!(chat.oldest() == Some((5, 0)) && chat.newest() == Some(10));
        assert!(chat.older_page(vec![line(5, 0)], true).is_empty());
        assert!(!chat.has_older(), "nothing new, so no end");
        chat.reload();
        assert!(!chat.loaded && chat.friend == 5 && chat.newest().is_none());

        // Without a history nothing waits for it, and "Try again" brings everything once.
        assert!(chat.new_lines(vec![line(11, 0)]).is_empty());
        assert_eq!(times(&chat.first_page_failed()), [(11, 0)]);
        assert_eq!(times(&chat.new_lines(vec![line(12, 0)])), [(12, 0)]);
        assert!(!chat.has_older() && chat.newest() == Some(12));
        chat.reload();
        let page = chat.first_page(vec![line(11, 0), line(12, 0)], false);
        assert_eq!(times(&page), [(11, 0), (12, 0)]);

        let mut chat = Chat::new(5, 1);
        chat.first_page((1_000..1_499).map(|t| line(t, 0)).collect(), true);
        assert!(chat.has_older());
        chat.older_page(vec![line(1, 0)], true);
        assert!(!chat.has_older(), "500 lines");
    }

    // --- Texts ---

    #[test]
    fn limits_for_texts() {
        let start = Instant::now();
        let at = |s: u32| start + s * SECOND;
        let mut limits = SayLimits::default();
        let mut ask = |friend, s| {
            let result = limits.check(friend, at(s));
            if result.is_ok() {
                limits.sent(friend, at(s));
            }
            result.map_err(|why| why as u8)
        };
        let fast = Err(SayWhy::TooFast as u8);
        assert_eq!((ask(1, 0), ask(2, 0), ask(1, 1)), (Ok(()), fast, Ok(())));
        for s in 2..10 {
            assert_eq!(ask(1, s), Ok(()));
        }
        assert_eq!(ask(1, 10), fast, "ten to one friend");
        for s in 11..21 {
            assert_eq!(ask(2 + s % 5, s), Ok(()));
        }
        assert_eq!(ask(9, 30), fast, "twenty in all");
        assert_eq!(ask(1, 60), Ok(()));
        limits.limited(at(70));
        assert!(limits.check(3, at(129)) == Err(SayWhy::Limited));
        assert!(limits.check(3, at(131)).is_ok());
    }

    #[test]
    fn who_may_speak_and_what_answers_mean() {
        use Presence::*;
        for (choice, shown, may) in [
            (Unset, Shown::Online, false),
            (Offline, Shown::Offline, false),
            (Online, Shown::Nothing, false),
            (Online, Shown::Away, true),
            (Invisible, Shown::Invisible, true),
        ] {
            assert_eq!(may_speak(choice, shown), may);
        }
        for (code, why) in [
            (15, SayWhy::NotFriend),
            (84, SayWhy::Limited),
            (2, SayWhy::Failed),
            (0, SayWhy::Failed),
        ] {
            assert!(say_why(code) == why);
        }
    }

    #[test]
    fn marks_wait_and_the_last_one_counts() {
        let now = Instant::now();
        let mut marks = ReadMarks::default();
        marks.want(1, 10);
        assert_eq!(marks.due(now), Some((1, 10)));
        marks.want(1, 12);
        marks.want(1, 11);
        marks.want(2, 5);
        assert_eq!(marks.due(now + SECOND), Some((2, 5)));
        assert_eq!(marks.due(now + SECOND), None);
        assert_eq!(marks.due(now + 2 * SECOND), Some((1, 12)));
        marks.want(1, 13);
        marks.clear();
        assert_eq!(marks.due(now + 9 * SECOND), None);
    }

    // --- Notices ---

    #[test]
    fn notices_come_together_and_name_only_one_friend() {
        let now = Instant::now();
        let mut notices = Notices::default();
        assert!(notices.due(now).is_none());
        notices.message(1);
        assert!(notices.due(now) == Some(Notice::Messages(1, Some(1))));
        notices.message(1);
        notices.message(1);
        assert!(notices.due(now + 4 * SECOND).is_none());
        assert!(notices.due(now + 5 * SECOND) == Some(Notice::Messages(2, Some(1))));
        for friend in [1, 2, 1] {
            notices.message(friend);
        }
        assert!(notices.due(now + 10 * SECOND) == Some(Notice::Messages(3, None)));
        notices.message(1);
        notices.drop_waiting();
        assert!(notices.due(now + 20 * SECOND).is_none());

        // Requests: never at the first look after a sign-in.
        notices.requests(2);
        assert!(notices.due(now + 30 * SECOND).is_none());
        notices.requests(1);
        assert!(notices.due(now + 30 * SECOND).is_none());
        notices.requests(2);
        assert!(notices.due(now + 30 * SECOND) == Some(Notice::Request));
        notices.clear();
        notices.requests(9);
        assert!(notices.due(now + 60 * SECOND).is_none());
    }

    #[test]
    fn texts_of_notices() {
        let one = Notice::Messages(1, Some(1));
        for (notice, name, want) in [
            (one, None, "New message"),
            (one, Some("Ann"), "New message from Ann"),
            (one, Some(""), "New message"),
            (Notice::Messages(4, Some(1)), None, "4 new messages"),
            (
                Notice::Messages(4, Some(1)),
                Some("Ann"),
                "New message from Ann",
            ),
            (Notice::Messages(4, None), Some("Ann"), "4 new messages"),
            (Notice::Request, Some("Ann"), "New friend request"),
            (Notice::Downloads(1, false), None, "Downloads have finished"),
            (
                Notice::Downloads(1, false),
                Some("A"),
                "A has been downloaded",
            ),
            (
                Notice::Downloads(1, true),
                Some("A"),
                "A download needs your attention",
            ),
        ] {
            assert_eq!(notice_text(notice, name).as_bytes(), want.as_bytes());
        }
    }

    #[test]
    fn what_a_click_opens() {
        let from = |friend| Notice::Messages(1, Some(friend));
        let after = |notices: &[Notice]| notices.iter().fold(Target::None, |t, n| t.and(*n));
        assert!(after(&[]) == Target::None);
        assert!(after(&[from(1), from(1)]) == Target::Chat(1));
        assert!(after(&[from(1), from(2), from(2)]) == Target::Friends);
        assert!(after(&[Notice::Messages(2, None), from(1)]) == Target::Friends);
        assert!(after(&[Notice::Request]) == Target::Friends);
        assert!(after(&[from(1), Notice::Request]) == Target::Friends);
    }

    // --- The list ---

    #[test]
    fn single_rows_or_the_whole_list() {
        let now = Instant::now();
        let mut plan = ListPlan::default();
        plan.row_changed(1, now);
        plan.all_changed(false, now);
        assert!(
            !plan.is_due(now) && plan.take_changed(now).is_empty(),
            "nobody looks"
        );
        plan.look(now);
        assert!(plan.is_due(now));
        plan.begun(now);
        for id in [1, 2, 1] {
            plan.row_changed(id, now);
        }
        assert_eq!(plan.take_changed(now), [1, 2], "the first ones at once");
        for id in 0..32 {
            plan.row_changed(id, now);
        }
        assert!(plan.take_changed(now + SECOND).is_empty(), "too soon");
        assert_eq!(plan.take_changed(now + 2 * SECOND).len(), 32);
        for id in 0..33 {
            plan.row_changed(id, now);
        }
        assert!(plan.take_changed(now + 9 * SECOND).is_empty());
        assert!(!plan.is_due(now + SECOND) && plan.is_due(now + 2 * SECOND));

        // Only to count requests.
        plan.begun(now);
        plan.look_away();
        plan.all_changed(true, now);
        assert!(!plan.watched && !plan.is_due(now + 9 * SECOND));
        assert!(plan.is_due(now + 10 * SECOND));
    }

    #[test]
    fn a_missing_list_is_reported_once_after_a_while() {
        let now = Instant::now();
        let mut plan = ListPlan::default();
        plan.look(now);
        assert!(!plan.no_list(now) && plan.is_due(now));
        assert!(!plan.no_list(now + 29 * SECOND));
        assert!(plan.no_list(now + 30 * SECOND));
        assert!(!plan.is_due(now + 99 * SECOND));
        plan.all_changed(true, now + 40 * SECOND);
        assert!(plan.is_due(now + 40 * SECOND));
        assert!(!plan.no_list(now + 40 * SECOND));
    }
}
