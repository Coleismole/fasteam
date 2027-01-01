//! The chat with one friend: its lines, the text that is being sent, and what counts as seen.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hushwisp_ipc::{
    Line, LineKind, Presence, SayWhy, Secret, UiMsg, CHAT_COMPLETE, CHAT_FAILED, CHAT_OLDER,
    CHAT_RESET, MAY_ANNOUNCE, MAY_SAY,
};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::downloads::{Clock, SETTLE};
use crate::friends::harmless;
use crate::library::{clock_text, day_of, day_text};
use crate::{fonts, text, App, Chat, ChatRow, FriendItem, RowKind};

/// Longest text for the host, in bytes.
const MAX_TEXT: usize = 2_000;
/// Above this the width of a text is not measured: it fills its place anyway.
const WIDE: usize = 200;
/// The oldest lines go first. The host never loads as many.
const MAX_LINES: usize = 1_000;
/// Texts that were not sent, of all friends together.
const MAX_REFUSED: usize = 20;
/// The Korean input method ends its composition with Enter and then hands the same Enter on.
const SAME_KEY: Duration = Duration::from_millis(100);
/// How long the click that has opened a chat says that somebody is there.
const OPENED: Duration = Duration::from_secs(30);

/// Time and ordinal, which name a line and give the order.
type Key = (u32, u32);

/// A whole message.
struct Message {
    key: Key,
    from_me: bool,
    kind: LineKind,
    text: Secret,
}

/// A text of the user that the host has not returned as a line.
struct Own {
    request: u32,
    friend: u32,
    text: Secret,
    /// `None` while there is no answer.
    refused: Option<(SayWhy, i32)>,
    /// The newest line at that time. `None` while the history is not there: it comes before the text,
    /// and the first line that comes meanwhile after it.
    after: Option<Key>,
    /// The user has read the reason.
    read: bool,
}

/// Where the next part of a cut message belongs.
#[derive(Default, Clone, Copy)]
enum Rest {
    #[default]
    None,
    Of(Key),
    /// To a message that is there already.
    Double,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Older,
    /// Days since 1970.
    Day(i64),
    Message(Key),
    Own(u32),
}

#[derive(Default)]
struct Talk {
    friend: Option<u32>,
    messages: Vec<Message>,
    /// A new history that is not complete. Until then the last one stays.
    incoming: Option<Vec<Message>>,
    rest: Rest,
    own: Vec<Own>,
    last_request: u32,
    /// Whose text stands in the field.
    draft_of: Option<u32>,
    /// The answer to a `Look` or an `Older` is not complete.
    loading: bool,
    loading_older: bool,
    /// The oldest message when older ones were asked for.
    reading: Option<Key>,
    /// There is no history, or no older part of it.
    failed: bool,
    older_failed: bool,
    /// There are older messages on the server.
    older: bool,
    /// When the user has opened the page, until he gets its messages.
    opened: Option<Instant>,
    /// There is a message of the friend that `Seen` was not sent for.
    unseen: bool,
    /// When the page was shown, and when an input method has ended a composition.
    shown_at: Option<Instant>,
    composed_at: Option<Instant>,
    visible: bool,
    said: String,
    notice: &'static str,
    utc_offset_min: Option<i16>,
    /// Days since 1970, as the rows of the days show it.
    today: i64,
}

impl Talk {
    fn newest(&self) -> Key {
        self.messages.last().map_or((0, 0), |message| message.key)
    }

    fn newest_of_friend(&self) -> Key {
        let mut theirs = self.messages.iter().rev().filter(|m| !m.from_me);
        theirs.next().map_or((0, 0), |message| message.key)
    }

    fn find(&self, key: Key) -> Result<usize, usize> {
        self.messages.binary_search_by_key(&key, |m| m.key)
    }

    fn message(&self, key: Key) -> Option<&Message> {
        self.find(key).ok().map(|at| &self.messages[at])
    }

    fn sending(&self) -> bool {
        self.own.iter().any(|own| own.refused.is_none())
    }

    fn add(&mut self, line: Line) {
        let key = (line.time, line.ordinal);
        match self.rest {
            Rest::Of(first) => {
                if let Ok(at) = self.find(first) {
                    self.messages[at].text.push(line.text.as_bytes());
                }
            }
            Rest::Double => {}
            Rest::None => match self.find(key) {
                Ok(_) => self.rest = Rest::Double,
                Err(at) => {
                    let message = Message {
                        key,
                        from_me: line.from_me,
                        kind: line.kind,
                        text: line.text,
                    };
                    self.messages.insert(at, message);
                    self.rest = Rest::Of(key);
                }
            },
        }
        if !line.goes_on {
            self.rest = Rest::None;
        }
    }

    /// Whether the user has opened the page a moment ago and waits for its messages.
    fn just_opened(&mut self) -> bool {
        let old = |at| Clock::now().saturating_duration_since(at) >= OPENED;
        if self.opened.is_some_and(old) {
            self.end_opening();
        }
        self.opened.is_some()
    }

    /// From now on only an input of the user counts.
    fn end_opening(&mut self) {
        if self.opened.take().is_some() {
            self.unseen |= self.newest_of_friend() != (0, 0);
        }
    }

    /// The place of the texts that were written without a history.
    fn place_early(&mut self, after: Key) {
        let friend = self.friend;
        let early = |own: &&mut Own| Some(own.friend) == friend && own.after.is_none();
        let early = self.own.iter_mut().filter(early);
        early.for_each(|own| own.after = Some(after));
    }

    /// Takes lines of the open chat. If the friend has just written something, returns the line
    /// before it.
    fn take(&mut self, flags: u8, lines: Vec<Line>) -> Option<Key> {
        let before = self.newest_of_friend();
        let last = self.newest();
        let live = !self.loading;
        let opened = self.just_opened();
        if flags & CHAT_RESET != 0 {
            self.incoming = Some(Vec::new());
            self.rest = Rest::None;
            self.loading = true;
        }
        let shown = self.incoming.take();
        let shown = shown.map(|new| std::mem::replace(&mut self.messages, new));
        lines.into_iter().for_each(|line| self.add(line));
        if live && flags & CHAT_RESET == 0 {
            let first = self.messages.iter().map(|m| m.key).find(|key| *key > last);
            if let Some((time, ordinal)) = first {
                // Right before this line.
                self.place_early(match ordinal {
                    0 => (time.saturating_sub(1), u32::MAX),
                    _ => (time, ordinal - 1),
                });
            }
        }
        let surplus = self.messages.len().saturating_sub(MAX_LINES);
        self.messages.drain(..surplus);
        let failed = flags & CHAT_FAILED != 0;
        // The host says one or the other.
        if failed || flags & CHAT_COMPLETE != 0 {
            match self.loading {
                true => (self.failed, self.older_failed) = (failed, false),
                false => self.older_failed = failed,
            }
            if failed {
                // Better the last history than none.
                if let Some(shown) = shown {
                    self.messages = shown;
                    self.rest = Rest::None;
                }
            } else {
                self.older = flags & CHAT_OLDER != 0;
                self.place_early(self.newest());
            }
            self.loading = false;
            self.loading_older = false;
        } else if let Some(shown) = shown {
            self.incoming = Some(std::mem::replace(&mut self.messages, shown));
        }
        let new = self.newest_of_friend() > before;
        // What the user has opened himself is judged when it is complete.
        self.unseen |= new && !opened;
        (new && live && flags & CHAT_RESET == 0).then_some(before)
    }

    /// The end of the list is in sight, and with it why a text was not sent. Returns whether that
    /// was new.
    fn read(&mut self) -> bool {
        if !self.visible || self.loading {
            return false;
        }
        let friend = self.friend;
        let new = |own: &&mut Own| Some(own.friend) == friend && own.refused.is_some() && !own.read;
        let new = self.own.iter_mut().filter(new);
        new.map(|own| own.read = true).count() > 0
    }

    /// Whether to say that the newest line was seen. Only for an input of the user, or when the page
    /// that he has opened is complete.
    fn see(&mut self, at_end: bool) -> bool {
        let seen = self.visible && self.unseen && at_end && !self.loading && !self.failed;
        if seen {
            self.unseen = false;
        }
        seen
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.older && !self.messages.is_empty() {
            rows.push(Row::Older);
        }
        let offset = self.utc_offset_min.unwrap_or(0);
        let mut own = self
            .own
            .iter()
            .filter(|own| Some(own.friend) == self.friend);
        let mut next = own.next();
        let mut last_day = None;
        for message in &self.messages {
            while let Some(own_text) =
                next.filter(|own| own.after.is_some_and(|after| after < message.key))
            {
                rows.push(Row::Own(own_text.request));
                next = own.next();
            }
            let day = day_of(message.key.0.into(), offset);
            if last_day.replace(day) != Some(day) {
                rows.push(Row::Day(day));
            }
            rows.push(Row::Message(message.key));
        }
        rows.extend(next.into_iter().chain(own).map(|own| Row::Own(own.request)));
        rows
    }

    fn build(&self, row: Row, friend: &str) -> ChatRow {
        match row {
            Row::Older => ChatRow {
                kind: RowKind::Older,
                text: match self.loading_older {
                    true => text::LOADING_CHAT.into(),
                    false => text::LOAD_EARLIER.into(),
                },
                busy: self.loading_older,
                ..ChatRow::default()
            },
            Row::Day(day) => {
                let text: SharedString = day_text(day, self.today).into();
                ChatRow {
                    kind: RowKind::Day,
                    label: text.clone(),
                    text,
                    ..ChatRow::default()
                }
            }
            Row::Message(key) => {
                let Some(message) = self.message(key) else {
                    return ChatRow::default();
                };
                let text = match (message.kind, message.from_me) {
                    (LineKind::Invite, false) => text::INVITED.to_owned(),
                    (LineKind::Invite, true) => text::INVITED_BY_ME.to_owned(),
                    (LineKind::Text | LineKind::Other, _) => shown_text(&message.text),
                };
                let time = match self.utc_offset_min {
                    Some(offset) => clock_text(key.0, offset),
                    None => format!("{} UTC", clock_text(key.0, 0)),
                };
                let who = if message.from_me { "You" } else { friend };
                ChatRow {
                    kind: RowKind::Text,
                    label: format!("{who}, {time}: {text}").into(),
                    mine: message.from_me,
                    time: time.into(),
                    ..text_row(&text)
                }
            }
            Row::Own(request) => {
                let Some(own) = self.own.iter().find(|own| own.request == request) else {
                    return ChatRow::default();
                };
                let text = shown_text(&own.text);
                let state = match own.refused {
                    None => text::SENDING.to_owned(),
                    Some((why, code)) => text::said(why, code),
                };
                ChatRow {
                    kind: RowKind::Text,
                    label: format!("You: {text}. {state}").into(),
                    mine: true,
                    refused: own.refused.is_some(),
                    state: state.into(),
                    ..text_row(&text)
                }
            }
        }
    }

    /// Friends whose chat has a refusal that the user has not read.
    fn lost(&self) -> Vec<(u32, &'static str)> {
        let own = self.own.iter().rev().filter(|own| !own.read);
        own.filter_map(|own| Some((own.friend, text::said_short(own.refused?.0))))
            .collect()
    }
}

fn today(utc_offset_min: i16) -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    day_of(now.map_or(0, |now| now.as_secs()), utc_offset_min)
}

fn text_row(text: &str) -> ChatRow {
    ChatRow {
        font: fonts::family(text).into(),
        wide: text.len() > WIDE,
        text: text.into(),
        ..ChatRow::default()
    }
}

/// Without anything that could turn the text around it.
fn shown_text(text: &Secret) -> String {
    let text = String::from_utf8_lossy(text.as_bytes());
    let text = text.replace("\r\n", "\n").replace('\t', " ");
    text.chars().filter(|&c| c == '\n' || harmless(c)).collect()
}

/// What goes out: line ends as `\n`, no other control characters, nothing around it.
fn outgoing(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let good = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let text: String = text.chars().filter(good).collect();
    text.trim().to_owned()
}

/// The lines that Slint draws, built only when it does so.
#[derive(Default)]
pub struct Lines {
    talk: RefCell<Talk>,
    rows: RefCell<Vec<Row>>,
    friend_name: RefCell<String>,
    notify: ModelNotify,
}

impl Lines {
    /// Changes only the rows that are different, so that the list keeps its place. Returns where
    /// that was, how many rows have gone and how many have come.
    fn sync(&self) -> (usize, usize, usize) {
        let new = self.talk.borrow().rows();
        let old = self.rows.replace(new);
        let (at, gone, come) = {
            let new = self.rows.borrow();
            let same = |(a, b): &(&Row, &Row)| a == b;
            let start = old.iter().zip(new.iter()).take_while(same).count();
            let rest = old.len().min(new.len()) - start;
            let ends = old.iter().rev().zip(new.iter().rev());
            let end = ends.take(rest).take_while(same).count();
            (start, old.len() - start - end, new.len() - start - end)
        };
        if gone > 0 {
            self.notify.row_removed(at, gone);
        }
        if come > 0 {
            self.notify.row_added(at, come);
        }
        (at, gone, come)
    }

    fn redraw(&self, wanted: Row) {
        let row = self.rows.borrow().iter().position(|row| *row == wanted);
        if let Some(row) = row {
            self.notify.row_changed(row);
        }
    }

    /// The name stands in the label of every message.
    fn set_name(&self, name: &str) {
        if self.friend_name.replace(name.to_owned()) != name {
            (0..self.row_count()).for_each(|row| self.notify.row_changed(row));
        }
    }

    /// What was today can be yesterday by now.
    pub fn set_today(&self, today: i64) {
        let old = std::mem::replace(&mut self.talk.borrow_mut().today, today);
        if old != today {
            let is_day = |row: &Row| matches!(row, Row::Day(_));
            let days: Vec<Row> = self.rows.borrow().iter().copied().filter(is_day).collect();
            days.into_iter().for_each(|day| self.redraw(day));
        }
    }
}

impl Model for Lines {
    type Data = ChatRow;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<ChatRow> {
        let row = *self.rows.borrow().get(row)?;
        let friend = self.friend_name.borrow();
        Some(self.talk.borrow().build(row, &friend))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl App {
    pub fn connect_chat(self: &Rc<Self>) {
        let on = |f: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            }
        };
        let chat = self.window.global::<Chat>();
        chat.on_back(on(|app| {
            app.close_chat();
            app.refresh_content();
        }));
        chat.on_older(on(App::ask_older));
        chat.on_retry(on(|app| {
            if let Some(friend) = app.chat_friend() {
                app.chat_loads();
                app.link
                    .send(&UiMsg::Look(hushwisp_ipc::Look::Chat(friend)));
                app.show_chat();
            }
        }));
        chat.on_input(on(App::chat_input));
        chat.on_composed(on(|app| {
            app.lines.talk.borrow_mut().composed_at = Some(Clock::now());
        }));
        chat.on_send(on(App::say));
        chat.on_blank(|text| outgoing(&text).is_empty());
        let app = Rc::downgrade(self);
        chat.on_enter(move |repeat, composing| {
            let Some(app) = app.upgrade() else { return };
            let composed = app.lines.talk.borrow().composed_at;
            let now = Clock::now();
            let same = composed.is_some_and(|at| now.saturating_duration_since(at) < SAME_KEY);
            if !repeat && !composing && !same {
                app.say();
            }
        });
        let app = Rc::downgrade(self);
        chat.on_edited(move |text: SharedString| app.upgrade().is_none_or(|app| app.edited(&text)));
    }

    pub fn chat_friend(&self) -> Option<u32> {
        self.lines.talk.borrow().friend
    }

    pub fn utc_offset(&self) -> i16 {
        self.lines.talk.borrow().utc_offset_min.unwrap_or(0)
    }

    pub fn set_utc_offset(&self, minutes: i16) {
        let old = self.lines.talk.borrow_mut().utc_offset_min.replace(minutes);
        if old != Some(minutes) {
            // Every time and perhaps the days are different.
            *self.lines.rows.borrow_mut() = self.lines.talk.borrow().rows();
            self.lines.notify.reset();
        }
    }

    /// The user wants to see this chat.
    pub fn open_chat(&self, friend: u32) {
        let chat = self.window.global::<Chat>();
        {
            let mut talk = self.lines.talk.borrow_mut();
            talk.opened = Some(Clock::now());
            if talk.friend != Some(friend) {
                talk.friend = Some(friend);
                talk.messages.clear();
                talk.incoming = None;
                talk.rest = Rest::None;
                talk.loading = true;
                (talk.older, talk.older_failed) = (false, false);
                (talk.failed, talk.unseen) = (false, false);
                talk.notice = "";
                talk.said.clear();
                // Not shown yet, so that its first moment counts from now on.
                talk.visible = false;
                if talk.draft_of.replace(friend) != Some(friend) {
                    // It was meant for somebody else.
                    chat.set_text("".into());
                    chat.set_counter("".into());
                }
                drop(talk);
                chat.set_head(FriendItem {
                    name: text::UNKNOWN.into(),
                    letter: "?".into(),
                    ..FriendItem::default()
                });
                self.lines.friend_name.replace(text::UNKNOWN.to_owned());
                self.lines.sync();
                chat.set_at_end(true);
                // A new model makes a new page. Nothing of the last one is left in it: no focus, no
                // undo and no half composed word.
                let page = VecModel::from(vec![friend as i32]);
                chat.set_pages(ModelRc::new(page));
            }
        }
        // A double click must not go on to what stands on the new page.
        self.content.borrow_mut().moved_now();
        self.refresh_content();
        self.chat_opened();
    }

    pub fn close_chat(&self) {
        self.content.borrow_mut().moved_now();
        let mut talk = self.lines.talk.borrow_mut();
        talk.friend = None;
        talk.messages.clear();
        talk.incoming = None;
        talk.opened = None;
        talk.visible = false;
        talk.said.clear();
        drop(talk);
        self.lines.sync();
        let chat = self.window.global::<Chat>();
        chat.set_pages(ModelRc::default());
        chat.set_head(FriendItem::default());
    }

    /// Nothing of this user may be left.
    pub fn chat_ended(&self) {
        self.close_chat();
        let chat = self.window.global::<Chat>();
        chat.set_text("".into());
        chat.set_counter("".into());
        let mut talk = self.lines.talk.borrow_mut();
        *talk = Talk {
            last_request: talk.last_request,
            utc_offset_min: talk.utc_offset_min,
            ..Talk::default()
        };
    }

    /// The host was asked for the open chat.
    pub fn chat_loads(&self) {
        let mut talk = self.lines.talk.borrow_mut();
        talk.loading = true;
        talk.loading_older = false;
        (talk.failed, talk.older_failed) = (false, false);
    }

    /// The user has gone to the tab with the open chat.
    pub fn chat_tab_opened(&self) {
        {
            let mut talk = self.lines.talk.borrow_mut();
            talk.opened = talk.friend.map(|_| Clock::now());
        }
        self.chat_opened();
    }

    /// What comes after the next sign-in was not asked for by the user.
    pub fn chat_cut_off(&self) {
        self.lines.talk.borrow_mut().end_opening();
    }

    // ---- what the host sends ----

    pub fn set_chat(&self, friend: u32, flags: u8, lines: Vec<Line>) {
        if self.chat_friend() != Some(friend) {
            // From before the page has changed.
            return;
        }
        let chat = self.window.global::<Chat>();
        let (reading, oldest, loads) = {
            let talk = self.lines.talk.borrow();
            let reading = talk.reading.filter(|_| talk.loading_older);
            let loads = talk.incoming.is_some() || flags & CHAT_RESET != 0;
            (reading, talk.messages.first().map(|m| m.key), loads)
        };
        let news = self.lines.talk.borrow_mut().take(flags, lines);
        if let Some(before) = news {
            let mut talk = self.lines.talk.borrow_mut();
            let name = self.lines.friend_name.borrow();
            let new = talk.messages.iter();
            let new = new.filter(|m| !m.from_me && m.key > before);
            let new = new.map(|m| talk.build(Row::Message(m.key), &name).text);
            let mut said = format!("{name}: {}", new.collect::<Vec<_>>().join("\n"));
            if said == talk.said {
                // The same words once more. Without a difference nobody would hear them.
                said.push(' ');
            }
            talk.said = said;
        }
        // Another history. The place in it can be kept only if it begins with the same line.
        let other = {
            let talk = self.lines.talk.borrow();
            loads && !talk.loading && talk.messages.first().map(|m| m.key) != oldest
        };
        self.sync_rows();
        // A message in parts, and the button above that waits.
        let last = self.lines.talk.borrow().newest();
        self.lines.redraw(Row::Message(last));
        self.lines.redraw(Row::Older);
        if chat.get_at_end() || other {
            self.jump_to_end();
        } else if let Some(key) = reading {
            // What the user was reading stays in sight.
            let row = self.row_of(Row::Message(key));
            chat.set_keep_row(row.map_or(-1, |row| row as i32));
        }
        self.show_chat();
        self.chat_opened();
    }

    pub fn set_said(&self, request: u32, friend: u32, why: SayWhy, code: i32) {
        {
            let mut talk = self.lines.talk.borrow_mut();
            let mine =
                |own: &Own| (own.request, own.friend) == (request, friend) && own.refused.is_none();
            let Some(at) = talk.own.iter().position(mine) else {
                return;
            };
            if why == SayWhy::Sent {
                // The line of the host stands there already.
                talk.own.remove(at);
            } else {
                talk.own[at].refused = Some((why, code));
                if talk.own.len() > MAX_REFUSED {
                    talk.own.remove(0);
                }
            }
        }
        self.sync_rows();
        self.lines.redraw(Row::Own(request));
        if self.window.global::<Chat>().get_at_end() {
            self.jump_to_end();
        }
        self.show_chat();
    }

    /// The counts of unread messages are new. `old` is `None` if there were none before.
    pub fn chat_counted(&self, old: Option<&[(u32, u16)]>) {
        let Some(friend) = self.chat_friend() else {
            return;
        };
        let count = self.people.unread(friend).unwrap_or(0);
        let mut before = old.unwrap_or_default().iter();
        let before = before.find(|(id, _)| *id == friend).map_or(0, |of| of.1);
        {
            let mut talk = self.lines.talk.borrow_mut();
            let opened = talk.just_opened();
            talk.unseen |= count > before && !opened;
        }
        self.chat_opened();
    }

    // ---- what the user does ----

    /// The page that the user has opened is complete, or was so before.
    fn chat_opened(&self) {
        let online = self.state.borrow().online();
        let seen = {
            let mut talk = self.lines.talk.borrow_mut();
            let Some(friend) = talk.friend else {
                return;
            };
            if !online || !talk.visible || talk.loading || !talk.just_opened() {
                return;
            }
            talk.opened = None;
            // Without a count there may be something.
            let unread = self.people.unread(friend) != Some(0);
            talk.unseen |= unread && !talk.messages.is_empty();
            talk.see(self.window.global::<Chat>().get_at_end())
                .then_some(friend)
        };
        self.send_seen(seen);
    }

    /// A key, a click or the wheel inside of the page.
    fn chat_input(&self) {
        let (seen, read) = {
            let mut talk = self.lines.talk.borrow_mut();
            let at_end = self.window.global::<Chat>().get_at_end();
            let seen = talk.friend.filter(|_| talk.see(at_end));
            (seen, at_end && talk.read())
        };
        self.send_seen(seen);
        if read {
            self.show_chat();
        }
    }

    fn send_seen(&self, friend: Option<u32>) {
        if let Some(friend) = friend {
            self.link.send(&UiMsg::Seen { friend });
        }
    }

    fn ask_older(&self) {
        let friend = {
            let mut talk = self.lines.talk.borrow_mut();
            if talk.loading || talk.loading_older || !talk.older {
                return;
            }
            talk.loading_older = talk.friend.is_some();
            talk.reading = talk.messages.first().map(|message| message.key);
            talk.older_failed = false;
            talk.friend
        };
        if let Some(friend) = friend {
            self.link.send(&UiMsg::Older { friend });
            self.lines.redraw(Row::Older);
            self.show_chat();
        }
    }

    /// Whether the new text of the field is taken.
    fn edited(&self, text: &str) -> bool {
        let good = text.len() <= MAX_TEXT;
        self.lines.talk.borrow_mut().notice = if good { "" } else { text::TOO_LONG };
        if good {
            let chat = self.window.global::<Chat>();
            chat.set_counter(text::bytes_used(text.len()).into());
        }
        self.show_chat();
        good
    }

    /// Whether a text can go out at all, and what stands in place of the field if not.
    fn may_say(&self) -> Result<(), &'static str> {
        let social = self.doors.borrow().social;
        match social {
            None => Err(""),
            Some(social) if social.can & MAY_SAY == 0 => Err(text::SENDING_OFF),
            Some(social) => match social.own {
                Presence::Online | Presence::Invisible => Ok(()),
                // Without the choice it would be bad advice.
                _ if social.can & MAY_ANNOUNCE == 0 => Err(text::SENDING_OFF),
                _ => Err(text::CHOOSE_TO_CHAT),
            },
        }
    }

    /// Enter or the button Send. The only place where a text goes out, once for each call.
    fn say(&self) {
        let chat = self.window.global::<Chat>();
        let text = outgoing(&chat.get_text());
        let msg = {
            let mut talk = self.lines.talk.borrow_mut();
            let Some(friend) = talk.friend.filter(|_| talk.visible) else {
                return;
            };
            // Meant for the page that stood here a moment ago.
            let fresh = |at| Clock::now().saturating_duration_since(at) < SETTLE;
            if talk.shown_at.is_none_or(fresh) || talk.draft_of != Some(friend) {
                return;
            }
            if talk.sending() || text.is_empty() || self.may_say().is_err() {
                return;
            }
            if text.len() > MAX_TEXT {
                return;
            }
            talk.last_request = talk.last_request.wrapping_add(1);
            let request = talk.last_request;
            let complete = !talk.loading && !talk.failed;
            let after = complete.then(|| talk.newest());
            talk.own.push(Own {
                request,
                friend,
                text: Secret::from_vec(text.as_bytes().to_vec()),
                refused: None,
                after,
                read: false,
            });
            talk.notice = "";
            UiMsg::Say {
                request,
                friend,
                text: Secret::from_vec(text.into_bytes()),
            }
        };
        self.link.send(&msg);
        chat.set_text("".into());
        chat.set_counter("".into());
        self.sync_rows();
        self.jump_to_end();
        self.show_chat();
    }

    // ---- what the window shows ----

    /// Tells the page if the row that has the focus is gone.
    fn sync_rows(&self) {
        let (at, gone, come) = self.lines.sync();
        let chat = self.window.global::<Chat>();
        let Ok(inside) = usize::try_from(chat.get_inside()) else {
            return;
        };
        if inside >= at + gone {
            chat.set_inside((inside + come - gone) as i32);
        } else if inside >= at {
            chat.set_lost(chat.get_lost().wrapping_add(1));
        }
    }

    fn row_of(&self, wanted: Row) -> Option<usize> {
        self.lines
            .rows
            .borrow()
            .iter()
            .position(|row| *row == wanted)
    }

    fn jump_to_end(&self) {
        let chat = self.window.global::<Chat>();
        chat.set_at_end(true);
        chat.set_jump(chat.get_jump().wrapping_add(1));
    }

    pub fn show_chat_head(&self) {
        let Some(friend) = self.chat_friend() else {
            return;
        };
        // Somebody who is no friend any more keeps the name that he had.
        if let Some(head) = self.people.item(friend) {
            self.lines.set_name(&head.name);
            self.window.global::<Chat>().set_head(head);
        }
    }

    pub fn show_chat(&self) {
        let visible = self.sees_friends();
        let chat = self.window.global::<Chat>();
        self.show_chat_head();
        let offset = self.lines.talk.borrow().utc_offset_min;
        self.lines.set_today(today(offset.unwrap_or(0)));
        let field = self.may_say();
        let lost = {
            let mut talk = self.lines.talk.borrow_mut();
            let friend = talk.friend;
            let visible = visible && friend.is_some();
            if visible && !talk.visible {
                talk.shown_at = Some(Clock::now());
            }
            talk.visible = visible;
            if chat.get_at_end() {
                talk.read();
            }
            let empty = self.lines.row_count() == 0;
            chat.set_empty_text(match (empty, talk.loading, talk.failed) {
                (true, true, _) => text::LOADING_CHAT.into(),
                (true, false, true) => text::CHAT_FAILED.into(),
                (true, false, false) => text::NO_LINES.into(),
                (false, ..) => "".into(),
            });
            // About the text in the field.
            let about_text = field.is_ok() && !talk.notice.is_empty();
            // Without lines the button stands in the list, else beside its own notice only.
            let can_retry = talk.failed && !talk.loading && (empty || !about_text);
            if chat.get_can_retry() != can_retry {
                self.content.borrow_mut().moved_now();
            }
            chat.set_can_retry(can_retry);
            let failed = talk.older_failed || (talk.failed && !empty);
            chat.set_notice(match (about_text, failed) {
                (true, _) => talk.notice.into(),
                (false, true) => text::CHAT_FAILED.into(),
                (false, false) => "".into(),
            });
            chat.set_said(talk.said.as_str().into());
            chat.set_sending(talk.sending());
            talk.lost()
        };
        let no_field = field.err();
        if chat.get_has_field() != no_field.is_none() {
            self.content.borrow_mut().moved_now();
        }
        chat.set_has_field(no_field.is_none());
        chat.set_no_field(no_field.unwrap_or_default().into());
        self.set_lost_texts(lost);
    }
}
