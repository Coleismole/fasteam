//! The friends and chats of the mock. Everything is made up and in memory. Nothing leaves this
//! process but two counts in the file `sent`.

use crate::mock_apps::{mock_app, mock_app_id};
use crate::social::{clean, unsupported, Ask, Push, Reply, Session, Ticket};
use crate::{CoreError, CoreEvent, MockSpec};
use hushwisp_ipc::{
    FriendRow, Line, LineKind, Mood, Relation, Secret, Shown, SocialReach, MAY_ANNOUNCE, MAY_SAY,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockSocialReach {
    None,
    Read,
    /// Everything can be read, but nothing announced or sent.
    Link,
    Full,
}

/// What becomes of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockChat {
    Ok,
    Limited,
    NotFriend,
    Fail,
    /// It arrives, but there is no answer.
    Silent,
    /// The server returns another text.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockLink {
    Ok,
    Fail,
    /// Every third push is lost.
    Gap,
}

pub(crate) const MAX_FRIENDS: u32 = 2_500;
/// More of one friend cannot be shown.
pub(crate) const MAX_UNREAD: u32 = 999;

/// Far above the ids that Steam gives out.
const FIRST_ID: u32 = 4_000_000_000;

/// Id of a friend. They are counted from 1.
pub fn mock_friend_id(number: u32) -> u32 {
    FIRST_ID + number
}

/// Longest name on Steam's side, in bytes.
const LONG_NAME: usize = 128;
/// Of an answer.
const DELAY: Duration = Duration::from_millis(50);
const GIVE_UP: Duration = Duration::from_secs(30);
const MAX_OPEN: usize = 4;
const PAGE: usize = 50;
/// Messages per step, so that a long pause does not end in a flood.
const MAX_BURST: u32 = 1_000;
/// Seconds before the start at which the read part of every chat ends. Unread messages follow it.
const READ_PART: u32 = 3_600;

struct Message {
    time: u32,
    ordinal: u32,
    from_me: bool,
    kind: LineKind,
    text: Secret,
}

impl Message {
    fn line(&self) -> Line {
        Line {
            time: self.time,
            ordinal: self.ordinal,
            from_me: self.from_me,
            kind: self.kind,
            goes_on: false,
            text: copy(&self.text),
        }
    }
}

fn copy(text: &Secret) -> Secret {
    Secret::from_vec(text.as_bytes().to_vec())
}

#[derive(Clone, Copy)]
enum Event {
    News,
    ReadElsewhere,
    Request,
}

struct Open {
    ticket: u64,
    due: Instant,
    reply: Reply,
}

pub(crate) struct MockSocial {
    reach: MockSocialReach,
    friends: u32,
    chat: MockChat,
    link: MockLink,
    /// Changes of state per second.
    churn: u32,
    chat_every: Option<Duration>,
    quiet: bool,
    /// What still has to happen, and how long after the first sign-in.
    events: Vec<(Duration, Event)>,
    first_sign_in: Option<Instant>,
    /// Number of the friend whose request came while we were running.
    asks_us: Option<u32>,
    /// Counts of announced states and sent texts, for the tests.
    sent: Option<PathBuf>,
    started: u32,

    signed_in: bool,
    link_is_open: bool,
    /// Since when friends show a state, and how many changes there were since then.
    visible_since: Option<Instant>,
    changes: u64,
    /// All friends got or lost their state.
    changes_all: bool,
    /// How often the state of a friend has changed.
    moods: HashMap<u32, u32>,
    next_message: Option<Instant>,
    /// Counts pushes for `MockLink::Gap`.
    pushed: u32,
    waiting: Vec<Push>,
    /// By number of the friend, the oldest message first. Made when they are first needed.
    chats: HashMap<u32, Vec<Message>>,
    read_until: HashMap<u32, u32>,
    open: Vec<Open>,
    last_ticket: u64,
    /// The last try to open the link.
    #[cfg(feature = "attended")]
    allocated: Option<bool>,
    #[cfg(feature = "attended")]
    asked_sessions: bool,
}

impl MockSocial {
    pub fn new(spec: &MockSpec) -> Self {
        let events = [
            (spec.news_ms, Event::News),
            (spec.read_ms, Event::ReadElsewhere),
            (spec.request_ms, Event::Request),
        ];
        let events = events.into_iter().filter(|(ms, _)| *ms != 0);
        let mut social = Self {
            reach: spec.social,
            friends: spec.friends,
            chat: spec.chat,
            link: spec.link,
            churn: spec.friend_churn,
            chat_every: match spec.chat_every_ms {
                0 => None,
                ms => Some(Duration::from_millis(ms.into())),
            },
            quiet: spec.quiet,
            events: events
                .map(|(ms, event)| (Duration::from_millis(ms.into()), event))
                .collect(),
            first_sign_in: None,
            asks_us: None,
            sent: spec.folder().map(|folder| folder.join("sent")),
            started: unix_now(),
            signed_in: false,
            link_is_open: false,
            visible_since: None,
            changes: 0,
            changes_all: false,
            moods: HashMap::new(),
            next_message: None,
            pushed: 0,
            waiting: Vec::new(),
            chats: HashMap::new(),
            read_until: HashMap::new(),
            open: Vec::new(),
            last_ticket: 0,
            #[cfg(feature = "attended")]
            allocated: None,
            #[cfg(feature = "attended")]
            asked_sessions: false,
        };
        if social.friends > 0 {
            let unread = spec.offline_msgs;
            let first = social.started - unread;
            let chat = social.chat_of(1);
            chat.extend((0..unread).map(|k| Message {
                time: first + k,
                ordinal: 0,
                from_me: false,
                kind: LineKind::Text,
                text: Secret::from_vec(format!("Offline message {}", k + 1).into_bytes()),
            }));
        }
        social
    }

    pub fn reach(&self) -> SocialReach {
        match self.reach {
            MockSocialReach::None => SocialReach::None,
            MockSocialReach::Read => SocialReach::Read,
            MockSocialReach::Link | MockSocialReach::Full => SocialReach::Full,
        }
    }

    pub fn can(&self) -> u8 {
        match self.reach {
            MockSocialReach::Full => MAY_ANNOUNCE | MAY_SAY,
            _ => 0,
        }
    }

    fn needs(&self, reach: SocialReach) -> Result<(), CoreError> {
        if self.reach() as u8 >= reach as u8 {
            Ok(())
        } else {
            Err(unsupported())
        }
    }

    /// The number of a friend. `None` if it is not one of ours.
    fn number(&self, id: u32) -> Option<u32> {
        let number = id.checked_sub(FIRST_ID)?;
        (1..=self.friends).contains(&number).then_some(number)
    }

    /// Everything that ends with a sign-in.
    pub fn signed_out(&mut self) {
        self.signed_in = false;
        self.visible_since = None;
        self.link_close();
        for open in &mut self.open {
            open.due = Instant::now();
            open.reply = Reply::Lost;
        }
    }

    pub fn step(&mut self, signed_in: bool, on: &mut dyn FnMut(CoreEvent)) {
        if self.reach == MockSocialReach::None {
            return;
        }
        let now = Instant::now();
        if signed_in && !self.signed_in {
            self.signed_in = true;
            self.next_message = self.chat_every.map(|every| now + every);
            on(CoreEvent::FriendsChanged);
        } else if !signed_in && self.signed_in {
            self.signed_out();
        }
        if !self.signed_in {
            return;
        }
        self.happen(now, on);
        if self.friends == 0 {
            self.hint(on);
            return;
        }
        if std::mem::take(&mut self.changes_all) {
            on(CoreEvent::FriendsChanged);
        }
        if let Some(since) = self.visible_since {
            let due = since.elapsed().as_millis() as u64 * u64::from(self.churn) / 1000;
            for n in self.changes..due {
                let number = 1 + (n % u64::from(self.friends)) as u32;
                *self.moods.entry(number).or_default() += 1;
                on(CoreEvent::FriendChanged(mock_friend_id(number)));
            }
            self.changes = due.max(self.changes);
        }
        self.receive(now);
        self.hint(on);
    }

    fn hint(&self, on: &mut dyn FnMut(CoreEvent)) {
        if !self.waiting.is_empty() {
            on(CoreEvent::LinkMessage);
        }
    }

    /// The events that are due by now. As with Steam, what is pushed without a link is lost, but
    /// the server still knows it.
    fn happen(&mut self, now: Instant, on: &mut dyn FnMut(CoreEvent)) {
        let since = now - *self.first_sign_in.get_or_insert(now);
        let due: Vec<_> = self.events.extract_if(.., |e| e.0 <= since).collect();
        for (_, event) in due {
            let push = match event {
                Event::News => {
                    on(CoreEvent::News);
                    Push::News
                }
                Event::ReadElsewhere if self.friends == 0 => continue,
                Event::ReadElsewhere => {
                    let time = self.chat_of(1).last().map_or(0, |message| message.time);
                    self.read_until.insert(1, time);
                    let friend = mock_friend_id(1);
                    Push::Read { friend, time }
                }
                Event::Request => {
                    self.friends += 1;
                    self.asks_us = Some(self.friends);
                    on(CoreEvent::FriendsChanged);
                    continue;
                }
            };
            if self.link_is_open {
                self.waiting.push(push);
            }
        }
    }

    /// New messages of friend 1.
    fn receive(&mut self, now: Instant) {
        let (Some(every), Some(mut next)) = (self.chat_every, self.next_message) else {
            return;
        };
        let mut count = 0;
        while next <= now && count < MAX_BURST {
            count += 1;
            next += every;
            let text = format!("New message {}", self.chat_of(1).len());
            let line = self.add(1, false, text.as_bytes());
            if !self.link_is_open {
                continue;
            }
            self.pushed += 1;
            let is_lost = self.link == MockLink::Gap && self.pushed.is_multiple_of(3);
            self.waiting.push(match is_lost {
                true => Push::Gap,
                false => Push::Message {
                    friend: mock_friend_id(1),
                    line,
                    quiet: self.quiet,
                },
            });
        }
        self.next_message = Some(next.max(now));
    }

    /// Stores a message that is sent right now.
    fn add(&mut self, number: u32, from_me: bool, text: &[u8]) -> Line {
        let now = unix_now();
        let chat = self.chat_of(number);
        // The clock of the PC may go back, the order of a chat may not.
        let (time, ordinal) = match chat.last() {
            Some(last) if last.time >= now => (last.time, last.ordinal + 1),
            _ => (now, 0),
        };
        let message = Message {
            time,
            ordinal,
            from_me,
            kind: LineKind::Text,
            text: Secret::from_vec(text.to_vec()),
        };
        let line = message.line();
        chat.push(message);
        line
    }

    fn chat_of(&mut self, number: u32) -> &mut Vec<Message> {
        let end = self.started - READ_PART;
        self.read_until.entry(number).or_insert(end);
        self.chats
            .entry(number)
            .or_insert_with(|| old_messages(number, end))
    }

    pub fn friends(&self, out: &mut Vec<u32>) -> Result<Option<()>, CoreError> {
        self.needs(SocialReach::Read)?;
        out.clear();
        if !self.signed_in {
            return Ok(None);
        }
        out.extend((1..=self.friends).map(mock_friend_id));
        Ok(Some(()))
    }

    pub fn friend(&self, id: u32, with: &mut dyn FnMut(&FriendRow)) -> Result<(), CoreError> {
        self.needs(SocialReach::Read)?;
        let number = self.number(id).filter(|_| self.signed_in);
        match number {
            Some(number) if self.asks_us == Some(number) => {
                mock_friend(number, None, &mut |row| {
                    let relation = Relation::Incoming;
                    with(&FriendRow { relation, ..*row });
                });
            }
            Some(number) => {
                let changes = self.moods.get(&number).copied().unwrap_or(0);
                let shift = self.visible_since.map(|_| changes);
                mock_friend(number, shift, with);
            }
            None => with(&FriendRow {
                id,
                relation: Relation::None,
                mood: Mood::Offline,
                app: 0,
                avatar: [0; 20],
                name: "",
                nick: "",
                game: "",
            }),
        }
        Ok(())
    }

    /// `at_call` runs directly before the call of a real core would.
    pub fn link_open(&mut self, at_call: &dyn Fn()) -> Result<bool, CoreError> {
        self.needs(SocialReach::Full)?;
        if !self.signed_in {
            return Ok(false);
        }
        if !self.link_is_open {
            at_call();
        }
        self.link_is_open = self.link != MockLink::Fail;
        #[cfg(feature = "attended")]
        {
            self.allocated = Some(self.link_is_open);
        }
        Ok(self.link_is_open)
    }

    /// What a live test would see if all went well.
    #[cfg(feature = "attended")]
    pub fn probe(&self) -> crate::SocialProbe {
        crate::SocialProbe {
            allocated: self.allocated,
            buffer_intact: self.allocated.filter(|&ok| ok),
            sessions_result: self.asked_sessions.then_some(1),
            sessions_read: self.asked_sessions.then_some(true),
            own_state: Some(0),
            ..Default::default()
        }
    }

    pub fn link_close(&mut self) {
        self.link_is_open = false;
        self.waiting.clear();
    }

    pub fn announce(&mut self, state: Shown) -> Result<bool, CoreError> {
        self.needs(SocialReach::Full)?;
        if self.can() & MAY_ANNOUNCE == 0 || !self.link_is_open || state == Shown::Nothing {
            return Ok(false);
        }
        self.count_sent(1, 0);
        let is_visible = state != Shown::Offline;
        if is_visible != self.visible_since.is_some() {
            self.visible_since = is_visible.then(Instant::now);
            self.changes = 0;
            self.changes_all = true;
        }
        Ok(true)
    }

    /// Adds to the counts of announced states and sent texts. They go on over several processes,
    /// so that a test can see whether a successor has sent something again. The host makes the
    /// folder; without it nobody is interested.
    fn count_sent(&self, states: u32, texts: u32) {
        let Some(path) = &self.sent else {
            return;
        };
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let count = |name: &str| -> u32 {
            old.lines()
                .find_map(|line| line.strip_prefix(name)?.parse().ok())
                .unwrap_or(0)
        };
        let states = states + count("states=");
        let texts = texts + count("texts=");
        let _ = std::fs::write(path, format!("states={states}\ntexts={texts}\n"));
    }

    pub fn ask(&mut self, ask: Ask, at_say: &dyn Fn()) -> Result<Option<Ticket>, CoreError> {
        self.needs(SocialReach::Full)?;
        if !self.signed_in || self.open.len() >= MAX_OPEN {
            return Ok(None);
        }
        #[cfg(feature = "attended")]
        {
            self.asked_sessions |= matches!(ask, Ask::Sessions);
        }
        let reply = match ask {
            Ask::Sessions => Some(Reply::Sessions(self.sessions())),
            Ask::History { friend, before } => Some(self.history(friend, before)),
            Ask::Say { friend, text } => {
                if self.can() & MAY_SAY == 0 {
                    return Ok(None);
                }
                self.count_sent(0, 1);
                at_say();
                self.say(friend, &text)
            }
        };
        self.last_ticket += 1;
        self.open.push(Open {
            ticket: self.last_ticket,
            due: Instant::now() + if reply.is_some() { DELAY } else { GIVE_UP },
            reply: reply.unwrap_or(Reply::Lost),
        });
        Ok(Some(Ticket(self.last_ticket)))
    }

    fn sessions(&self) -> Vec<Session> {
        let mut sessions: Vec<_> = self
            .chats
            .iter()
            .filter_map(|(&number, chat)| {
                let read = self.read_until.get(&number).copied().unwrap_or(0);
                let unread = chat.iter().filter(|m| !m.from_me && m.time > read).count();
                (unread > 0).then_some(Session {
                    friend: mock_friend_id(number),
                    unread: unread.min(MAX_UNREAD as usize) as u16,
                })
            })
            .collect();
        sessions.sort_unstable_by_key(|s| s.friend);
        sessions
    }

    fn history(&mut self, friend: u32, before: Option<(u32, u32)>) -> Reply {
        let Some(number) = self.number(friend) else {
            return Reply::Failed { code: 15 };
        };
        let chat = self.chat_of(number);
        let end = before.map_or(chat.len(), |before| {
            chat.partition_point(|m| (m.time, m.ordinal) < before)
        });
        let start = end.saturating_sub(PAGE);
        Reply::History {
            lines: chat[start..end].iter().map(Message::line).collect(),
            more: start > 0,
        }
    }

    /// `None`: no answer.
    fn say(&mut self, friend: u32, text: &Secret) -> Option<Reply> {
        let code = match self.chat {
            MockChat::Limited => 84,
            MockChat::NotFriend => 15,
            MockChat::Fail => 10,
            MockChat::Ok | MockChat::Silent | MockChat::Changed => 1,
        };
        let number = match self.number(friend) {
            Some(number) if code == 1 => number,
            Some(_) => return Some(Reply::Failed { code }),
            None => return Some(Reply::Failed { code: 15 }),
        };
        let mut text = copy(text);
        if self.chat == MockChat::Changed {
            text.push(b" (changed)");
        }
        let line = self.add(number, true, text.as_bytes());
        (self.chat != MockChat::Silent).then_some(Reply::Said {
            time: line.time,
            ordinal: line.ordinal,
            text: (self.chat == MockChat::Changed).then_some(text),
        })
    }

    pub fn answer(&mut self, ticket: &Ticket) -> Result<Option<Reply>, CoreError> {
        self.needs(SocialReach::Full)?;
        let Some(at) = self.open.iter().position(|open| open.ticket == ticket.0) else {
            return Ok(Some(Reply::Lost));
        };
        if Instant::now() < self.open[at].due {
            return Ok(None);
        }
        Ok(Some(self.open.remove(at).reply))
    }

    pub fn forget(&mut self, ticket: &Ticket) {
        self.open.retain(|open| open.ticket != ticket.0);
    }

    pub fn mark_read(&mut self, friend: u32, time: u32) -> Result<(), CoreError> {
        self.needs(SocialReach::Full)?;
        if self.can() & MAY_SAY == 0 || !self.signed_in {
            return Ok(());
        }
        if let Some(number) = self.number(friend) {
            self.chat_of(number);
            let read = self.read_until.entry(number).or_default();
            *read = time.max(*read);
        }
        Ok(())
    }

    pub fn pushes(&mut self, on: &mut dyn FnMut(Push)) -> Result<(), CoreError> {
        self.needs(SocialReach::Full)?;
        self.waiting.drain(..).for_each(on);
        Ok(())
    }
}

fn unix_now() -> u32 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs() as u32)
}

/// What was said before the start, up to `end`. Friend 1 has more than two pages, others less.
fn old_messages(number: u32, end: u32) -> Vec<Message> {
    let count = match number {
        1 => 120,
        n => n % 4 * 3,
    };
    let message = |k: u32| {
        let (kind, text) = match k % 10 {
            3 => (LineKind::Text, "One line\nand another one".to_owned()),
            5 => (LineKind::Invite, String::new()),
            6 => (LineKind::Text, "https://example.com/page?a=1".to_owned()),
            7 => (
                LineKind::Text,
                "\u{30c6}\u{30b9}\u{30c8} \u{1f600}".to_owned(),
            ),
            8 => (LineKind::Other, "Something of another kind".to_owned()),
            // Longer than a frame to the window.
            0 if number == 2 => (LineKind::Text, "A long message. ".repeat(400)),
            _ => (LineKind::Text, format!("Sample message {}", k + 1)),
        };
        Message {
            time: end - (count - 1 - k) * 1_800,
            ordinal: 0,
            from_me: k % 3 == 1,
            kind,
            text: Secret::from_vec(text.into_bytes()),
        }
    };
    (0..count).map(message).collect()
}

/// What the mock knows about one friend. Every special case occurs within the first 50.
///
/// `shift`: how often the state has changed. `None` while friends show no state.
fn mock_friend(number: u32, shift: Option<u32>, with: &mut dyn FnMut(&FriendRow)) {
    let n = number;
    let relation = match n % 50 {
        24 => Relation::Incoming,
        25 => Relation::Outgoing,
        _ => Relation::Friend,
    };
    let name = match n % 50 {
        20 => String::new(),
        21 => {
            let long = format!("Endless Person {n} {}", "and so on ".repeat(30));
            long[..LONG_NAME].to_owned()
        }
        // The window takes 128 bytes, and the last character lies across that border.
        22 => {
            let long = format!("Person {n} with a face {}", "-".repeat(LONG_NAME));
            format!("{}\u{1f600}", &long[..LONG_NAME - 2])
        }
        23 => format!("\u{202e}Turned\u{2066} Person\u{200f} {n}"),
        _ => match n % 10 {
            1 => format!("\u{dc}bungsperson\u{2122} {n}"),
            2 => format!("\u{30c6}\u{30b9}\u{30c8}\u{306e}\u{4f8b} {n}"), // kana
            3 => format!("\u{c2dc}\u{d5d8} \u{c608}\u{c81c} {n}"),        // hangul
            4 => format!("\u{6d4b}\u{8bd5}\u{793a}\u{4f8b} {n}"),         // other Han
            5 => format!("\u{41f}\u{440}\u{438}\u{43c}\u{435}\u{440} {n}"),
            _ => format!("Sample Person {n}"),
        },
    };
    let name = clean(name.as_bytes(), false);
    let nick = match n % 9 {
        4 => format!("Nickname {n}"),
        _ => String::new(),
    };
    let mut avatar = [0; 20];
    if n % 7 != 3 {
        avatar[0] = 1;
        avatar[16..].copy_from_slice(&n.wrapping_mul(0x9E37_79B9).to_be_bytes());
    }

    let mut mood = Mood::Offline;
    let (mut app, mut game) = (0, String::new());
    if let (Some(shift), Relation::Friend) = (shift, relation) {
        let state = n.wrapping_add(shift);
        mood = match state % 8 {
            1 | 2 => Mood::Online,
            3 => Mood::Away,
            5 => Mood::Busy,
            6 => Mood::Snooze,
            _ => Mood::Offline,
        };
        match state % 16 {
            2 => {
                app = mock_app_id(n % 40);
                mock_app(app, &mut |row| game = row.name.to_owned());
            }
            10 => game = format!("Game from elsewhere {n}"),
            _ => {}
        }
    }
    with(&FriendRow {
        id: mock_friend_id(n),
        relation,
        mood,
        app,
        avatar,
        name: str::from_utf8(name.as_bytes()).unwrap_or_default(),
        nick: &nick,
        game: &game,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::unique_id;

    /// A mock without a core around it, and its folder.
    struct Test {
        social: MockSocial,
        folder: PathBuf,
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Test {
        fn new(extra: &str) -> Self {
            let spec = MockSpec::parse(&format!("id={}{extra}", unique_id())).unwrap();
            let folder = spec.folder().unwrap();
            std::fs::create_dir_all(&folder).unwrap();
            let social = MockSocial::new(&spec);
            Self { social, folder }
        }

        /// Signed in and with an open link.
        fn ready(extra: &str) -> Self {
            let mut test = Self::new(extra);
            test.step();
            assert_eq!(test.social.link_open(&|| {}), Ok(true));
            test
        }

        /// Friends that have changed. 0 stands for the whole list.
        fn step(&mut self) -> Vec<u32> {
            let mut changed = Vec::new();
            self.social.step(true, &mut |event| match event {
                CoreEvent::FriendChanged(id) => changed.push(id),
                CoreEvent::FriendsChanged => changed.push(0),
                _ => {}
            });
            changed
        }

        fn sent(&self) -> String {
            std::fs::read_to_string(self.folder.join("sent")).unwrap_or_default()
        }

        fn ask(&mut self, ask: Ask) -> Reply {
            let ticket = self.social.ask(ask, &|| {}).unwrap().unwrap();
            assert!(self.social.answer(&ticket).unwrap().is_none(), "too fast");
            std::thread::sleep(DELAY);
            self.social.answer(&ticket).unwrap().unwrap()
        }

        fn page(&mut self, friend: u32, before: Option<(u32, u32)>) -> (Vec<Line>, bool) {
            let friend = mock_friend_id(friend);
            match self.ask(Ask::History { friend, before }) {
                Reply::History { lines, more } => (lines, more),
                _ => panic!("another answer"),
            }
        }

        fn unread(&mut self) -> Vec<(u32, u16)> {
            match self.ask(Ask::Sessions) {
                Reply::Sessions(list) => list.iter().map(|s| (s.friend, s.unread)).collect(),
                _ => panic!("another answer"),
            }
        }
    }

    fn say(friend: u32) -> Ask {
        Ask::Say {
            friend: mock_friend_id(friend),
            text: Secret::from_vec(b"Hi".to_vec()),
        }
    }

    #[test]
    fn the_first_fifty_friends_hold_every_special_case() {
        let mut names = Vec::new();
        let mut relations = [0; 4];
        let mut moods = [0; 5];
        let (mut pictures, mut nicks, mut games, mut foreign) = (0, 0, 0, 0);
        for n in 1..=50 {
            mock_friend(n, Some(0), &mut |row| {
                assert_eq!(row.id, mock_friend_id(n));
                assert!(!row.name.contains(['\u{202e}', '\u{2066}', '\u{200f}']));
                names.push(row.name.to_owned());
                relations[row.relation as usize] += 1;
                moods[row.mood as usize] += 1;
                pictures += u32::from(row.avatar != [0; 20]);
                nicks += u32::from(!row.nick.is_empty());
                games += u32::from(row.app != 0);
                foreign += u32::from(row.app == 0 && !row.game.is_empty());
            });
            mock_friend(n, None, &mut |row| {
                assert!(row.mood == Mood::Offline && row.app == 0 && row.game.is_empty());
            });
        }
        assert_eq!(relations, [0, 48, 1, 1]);
        assert!(moods.iter().all(|&count| count > 0));
        assert!((1..50).contains(&pictures) && nicks > 0 && games > 0 && foreign > 0);
        assert!(names.iter().any(|name| name.is_empty()));
        assert!(names.iter().any(|name| name.len() == LONG_NAME));
        // An emoji across the border of what the window takes.
        assert!(names
            .iter()
            .any(|name| name.len() > LONG_NAME && !name.is_char_boundary(LONG_NAME)));
        assert!(names.iter().any(|name| name.starts_with("Turned Person")));
        for script in ['\u{30c6}', '\u{c2dc}', '\u{6d4b}', '\u{dc}', '\u{41f}'] {
            assert!(names.iter().any(|name| name.starts_with(script)));
        }
    }

    #[test]
    fn the_list_needs_a_sign_in_and_states_need_an_announcement() {
        let mut test = Test::new(",friends=2500");
        let mut ids = vec![1];
        assert_eq!(test.social.friends(&mut ids), Ok(None));
        assert_eq!(test.step(), [0]);
        assert_eq!(test.social.friends(&mut ids), Ok(Some(())));
        assert_eq!(ids.len(), 2_500);
        assert!(ids[0] == mock_friend_id(1) && ids[2_499] == mock_friend_id(2_500));

        let online = |test: &Test| {
            let mut mood = Mood::Offline;
            let row = |row: &FriendRow| mood = row.mood;
            test.social.friend(mock_friend_id(1), &mut { row }).unwrap();
            mood == Mood::Online
        };
        assert_eq!(test.social.announce(Shown::Online), Ok(false), "no link");
        assert_eq!(test.social.link_open(&|| {}), Ok(true));
        assert!(!online(&test));
        assert_eq!(test.social.announce(Shown::Nothing), Ok(false));
        assert_eq!(test.sent(), "");
        assert_eq!(test.social.announce(Shown::Invisible), Ok(true));
        assert!(online(&test) && test.step() == [0]);
        assert_eq!(test.social.announce(Shown::Away), Ok(true));
        assert!(online(&test) && test.step().is_empty());
        assert_eq!(test.social.announce(Shown::Offline), Ok(true));
        assert!(!online(&test) && test.step() == [0]);
        assert_eq!(test.sent(), "states=3\ntexts=0\n");

        for id in [0, mock_friend_id(0), mock_friend_id(2_501), u32::MAX] {
            let mut gone = false;
            let row = &mut |row: &FriendRow| gone = row.relation == Relation::None;
            test.social.friend(id, row).unwrap();
            assert!(gone);
        }
    }

    #[test]
    fn states_change_as_often_as_wanted() {
        let mut test = Test::ready(",friends=10,friend_churn=1000");
        std::thread::sleep(Duration::from_millis(20));
        assert!(test.step().is_empty(), "nothing is announced");
        test.social.announce(Shown::Online).unwrap();
        let start = Instant::now();
        assert_eq!(test.step()[0], 0);
        std::thread::sleep(Duration::from_millis(50));
        let changed = test.step();
        let most = start.elapsed().as_millis() as usize + 1;
        assert!((49..=most).contains(&changed.len()), "{}", changed.len());
        assert!(changed.iter().all(|&id| test.social.number(id).is_some()));
    }

    #[test]
    fn pages_of_a_chat_fit_together() {
        let mut test = Test::ready(",friends=5,offline_msgs=7");
        let mut before = None;
        let mut all = Vec::new();
        for want in [(50, true), (50, true), (27, false)] {
            let (lines, more) = test.page(1, before);
            assert_eq!((lines.len(), more), want);
            before = Some((lines[0].time, lines[0].ordinal));
            all.splice(0..0, lines.iter().map(|l| (l.time, l.ordinal)));
        }
        assert!(all.is_sorted_by(|a, b| a < b));
        assert!(test.page(1, before).0.is_empty());
        let (lines, _) = test.page(2, None);
        assert!(lines[0].text.as_bytes().len() > 4_096);
        // Not one of ours.
        let friend = mock_friend_id(6);
        let answer = test.ask(Ask::History {
            friend,
            before: None,
        });
        assert!(matches!(answer, Reply::Failed { code: 15 }));

        assert_eq!(test.unread(), [(mock_friend_id(1), 7)]);
        let newest = all.last().unwrap().0;
        test.social
            .mark_read(mock_friend_id(1), newest - 2)
            .unwrap();
        assert_eq!(test.unread(), [(mock_friend_id(1), 2)]);
        test.social.mark_read(mock_friend_id(1), newest).unwrap();
        assert_eq!(test.unread(), []);
    }

    #[test]
    fn every_fate_of_a_text() {
        for (name, code) in [("limited", 84), ("not-friend", 15), ("fail", 10)] {
            let mut test = Test::ready(&format!(",friends=3,chat={name}"));
            let answer = test.ask(say(3));
            assert!(matches!(answer, Reply::Failed { code: c } if c == code));
            assert_eq!(test.sent(), "states=0\ntexts=1\n");
            assert_eq!(test.page(3, None).0.len(), 9);
        }
        for (name, want, returned) in [
            ("ok", "Hi", None),
            ("changed", "Hi (changed)", Some("Hi (changed)")),
        ] {
            let mut test = Test::ready(&format!(",friends=3,chat={name}"));
            let Reply::Said {
                time,
                ordinal,
                text,
            } = test.ask(say(3))
            else {
                panic!("{name}");
            };
            let text = text.as_ref().map(|text| text.as_bytes());
            assert_eq!(text, returned.map(str::as_bytes));
            let (lines, _) = test.page(3, None);
            let line = lines.last().unwrap();
            assert!((line.time, line.ordinal, line.from_me) == (time, ordinal, true));
            assert_eq!(line.text.as_bytes(), want.as_bytes());
            // A stranger gets nothing.
            assert!(matches!(test.ask(say(4)), Reply::Failed { code: 15 }));
        }

        let mut test = Test::ready(",friends=3,chat=silent");
        let ticket = test.social.ask(say(3), &|| {}).unwrap().unwrap();
        std::thread::sleep(DELAY * 2);
        assert!(test.social.answer(&ticket).unwrap().is_none());
        assert_eq!(test.page(3, None).0.len(), 10);
        // The sign-in is lost.
        test.social.step(false, &mut |_| {});
        assert!(matches!(test.social.answer(&ticket), Ok(Some(Reply::Lost))));
        assert!(test.social.ask(say(3), &|| {}).unwrap().is_none());
        assert_eq!(test.sent(), "states=0\ntexts=1\n");
    }

    #[test]
    fn four_requests_at_a_time() {
        let mut test = Test::ready(",friends=1");
        let tickets: Vec<_> = (0..4)
            .map(|_| test.social.ask(Ask::Sessions, &|| {}).unwrap().unwrap())
            .collect();
        assert!(test.social.ask(say(1), &|| {}).unwrap().is_none());
        assert_eq!(test.sent(), "");
        test.social.forget(&tickets[0]);
        assert!(test.social.ask(say(1), &|| {}).unwrap().is_some());
    }

    #[test]
    fn pushes_need_the_link_and_some_are_lost() {
        let mut test = Test::new(",friends=2,chat_every_ms=5,link=gap");
        test.step();
        std::thread::sleep(Duration::from_millis(20));
        test.step();
        test.social.pushes(&mut |_| panic!("no link")).unwrap();
        assert!(test.unread()[0].1 > 0, "but the server has it");

        assert_eq!(test.social.link_open(&|| {}), Ok(true));
        std::thread::sleep(Duration::from_millis(40));
        let mut hints = 0;
        let hint = &mut |e| hints += u32::from(matches!(e, CoreEvent::LinkMessage));
        test.social.step(true, hint);
        assert_eq!(hints, 1);
        let mut seen = Vec::new();
        let mut last = (0, 0);
        test.social
            .pushes(&mut |push| {
                seen.push(matches!(push, Push::Gap));
                if let Push::Message { friend, line, .. } = push {
                    assert!(friend == mock_friend_id(1) && !line.from_me);
                    assert!((line.time, line.ordinal) > last);
                    last = (line.time, line.ordinal);
                }
            })
            .unwrap();
        assert!(seen.len() >= 6);
        for (i, is_gap) in seen.iter().enumerate() {
            assert_eq!(*is_gap, i % 3 == 2);
        }
        test.social.pushes(&mut |_| panic!("again")).unwrap();
        test.social.link_close();
        std::thread::sleep(Duration::from_millis(10));
        test.step();
        test.social.pushes(&mut |_| panic!("closed")).unwrap();
    }

    #[test]
    fn a_quiet_message() {
        for quiet in [false, true] {
            let extra = format!(",friends=1,chat_every_ms=5,quiet={}", u8::from(quiet));
            let mut test = Test::ready(&extra);
            std::thread::sleep(Duration::from_millis(20));
            test.step();
            let mut seen = 0;
            test.social
                .pushes(&mut |push| match push {
                    Push::Message { quiet: is, .. } => {
                        assert_eq!(is, quiet);
                        seen += 1;
                    }
                    _ => panic!("another push"),
                })
                .unwrap();
            assert!(seen > 0);
        }
    }

    #[test]
    fn single_events_come_once_and_when_they_are_due() {
        let mut test = Test::ready(",friends=3,offline_msgs=4,news_ms=30,read_ms=30,request_ms=30");
        assert_eq!(test.unread(), [(mock_friend_id(1), 4)]);
        std::thread::sleep(Duration::from_millis(40));
        let (mut news, mut lists, mut hints) = (0, 0, 0);
        for _ in 0..2 {
            test.social.step(true, &mut |event| match event {
                CoreEvent::News => news += 1,
                CoreEvent::FriendsChanged => lists += 1,
                CoreEvent::LinkMessage => hints += 1,
                _ => {}
            });
        }
        assert_eq!((news, lists, hints), (1, 1, 2));
        let (mut read, mut news) = (None, 0);
        test.social
            .pushes(&mut |push| match push {
                Push::Read { friend, time } => read = Some((friend, time)),
                Push::News => news += 1,
                _ => panic!("another push"),
            })
            .unwrap();
        let newest = test.page(1, None).0.last().unwrap().time;
        assert_eq!((read, news), (Some((mock_friend_id(1), newest)), 1));
        assert_eq!(test.unread(), []);

        let mut ids = Vec::new();
        test.social.friends(&mut ids).unwrap();
        assert_eq!(ids.len(), 4);
        test.social.announce(Shown::Online).unwrap();
        test.social
            .friend(ids[3], &mut |row| {
                assert!(row.relation == Relation::Incoming && row.mood == Mood::Offline);
            })
            .unwrap();
    }

    #[test]
    fn events_do_not_need_friends_or_a_link() {
        let mut test = Test::new(",news_ms=1,read_ms=1,request_ms=1");
        test.step();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(test.step(), [0]);
        assert_eq!(test.social.link_open(&|| {}), Ok(true));
        test.social.pushes(&mut |_| panic!("no link")).unwrap();
        assert!(test.step().is_empty());
    }

    #[test]
    fn less_reach_means_errors_and_a_shut_gate_does_not() {
        let mut test = Test::new(",friends=3,social=none");
        assert!(test.step().is_empty() && test.social.reach() == SocialReach::None);
        assert!(test.social.friends(&mut Vec::new()).is_err());
        assert!(test.social.friend(1, &mut |_| {}).is_err());

        let mut test = Test::new(",friends=3,social=read");
        test.step();
        assert!(test.social.reach() == SocialReach::Read);
        assert_eq!(test.social.friends(&mut Vec::new()), Ok(Some(())));
        assert!(test.social.link_open(&|| {}).is_err());
        assert!(test.social.announce(Shown::Online).is_err());
        assert!(test.social.ask(Ask::Sessions, &|| {}).is_err());
        assert!(test.social.mark_read(mock_friend_id(1), 1).is_err());
        assert!(test.social.pushes(&mut |_| {}).is_err());

        let mut test = Test::ready(",friends=3,social=link,offline_msgs=2");
        assert!(test.social.reach() == SocialReach::Full && test.social.can() == 0);
        assert_eq!(test.social.announce(Shown::Online), Ok(false));
        assert!(test.social.ask(say(1), &|| {}).unwrap().is_none());
        test.social.mark_read(mock_friend_id(1), u32::MAX).unwrap();
        assert_eq!(test.unread(), [(mock_friend_id(1), 2)]);
        assert_eq!(test.sent(), "");

        let mut test = Test::new(",link=fail");
        test.step();
        assert_eq!(test.social.link_open(&|| {}), Ok(false));
    }

    #[test]
    fn counts_go_on_in_the_next_process() {
        let mut test = Test::ready(",friends=3");
        test.social.announce(Shown::Online).unwrap();
        test.social.ask(say(1), &|| {}).unwrap();
        let folder = test.folder.clone();
        let id = folder.file_name().unwrap().to_str().unwrap();
        let spec = format!("id={},friends=3", id.strip_prefix("mock-").unwrap());
        let mut next = MockSocial::new(&MockSpec::parse(&spec).unwrap());
        next.step(true, &mut |_| {});
        next.link_open(&|| {}).unwrap();
        next.announce(Shown::Online).unwrap();
        assert_eq!(test.sent(), "states=2\ntexts=1\n");
    }
}
