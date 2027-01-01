//! The part of `fs-core` for friends, chat and the state of the user: the calls behind the rules of
//! `social`.
//!
//! A text goes out in one place only, `say`, and never twice.

use std::time::{Duration, Instant};

use hushwisp_auth::Risk;
use hushwisp_core::{Ask, Core, CoreError, ProcessWatch, Push, Reply, Ticket};
use hushwisp_ipc::{
    chat_load, pack_friend, FriendList, HostMsg, Line, LineKind, LinkState, Logon, Look, Notify,
    Presence, Relation, SayWhy, Secret, Shown, SocialReach, CHAT_COMPLETE, CHAT_FAILED, CHAT_OLDER,
    CHAT_RESET, MAY_ANNOUNCE, MAY_SAY,
};
use hushwisp_log::{log, Code, EResult, Os};

use super::{
    lock, ms_since, to_ms, unix_now, CoreThread, Phase, FAST_MS, FORCE_QUIT, RISK_LIMIT, SOCIAL,
    SOCIAL_CHANGED, SOCIAL_ENDED, SOCIAL_NOTICE, TAKEOVER,
};
use crate::account::CoreAuth;
use crate::social::{
    may_speak, notice_text, said, say_why, Chat, Counts, ListPlan, Notice, Notices, Order,
    OwnState, ReadMarks, SayLimits, MAX_TEXT,
};

/// While a chat is open or a request has no answer.
const CHAT_MS: u32 = 300;
/// Longest time without a step of the core.
const SLICE: Duration = Duration::from_millis(8);
/// Until we give up the link for this sign-in, or a history for which there is none.
const LINK_LIMIT: Duration = Duration::from_secs(10);
/// Between two histories that are loaded because messages were lost.
const RELOAD_PAUSE: Duration = Duration::from_secs(2);
/// A text must not go out long after the key was pressed.
const SAY_AGE: Duration = Duration::from_secs(10);
/// How long a Quit or a sign-out waits for the fate of a text.
const SAY_WAIT: Duration = Duration::from_secs(2);

/// Groups of calls. The first use of each has a mark in the vault.
const LIST: u32 = 1;
const LINK: u32 = 2;
const SESSIONS: u32 = 4;
const HISTORY: u32 = 8;
const SAY: u32 = 16;
const READ: u32 = 32;
const STATE: u32 = 64;

enum What {
    Sessions,
    History {
        /// The page before the oldest line, not the newest one.
        older: bool,
    },
    Say {
        window: u32,
        request: u32,
        friend: u32,
        text: Secret,
    },
}

struct Request {
    ticket: Ticket,
    what: What,
    since: Instant,
}

/// The list while it is read.
struct Reading {
    ids: Vec<u32>,
    next: usize,
    /// `None` if only the received requests are counted.
    rows: Option<FriendList>,
    requests: u32,
    since: Instant,
}

pub struct Friends {
    reach: SocialReach,
    can: u8,
    /// Neither use nor change the choice of the user, and announce nothing.
    no_announce: bool,
    /// Groups that this process has used.
    used: u32,
    /// The core is signed in, as far as this part has noticed.
    alive: bool,
    was_in: bool,
    link: LinkState,
    link_since: Option<Instant>,
    pub(super) own: OwnState,
    counts: Counts,
    /// Something has come since the window was told.
    news: bool,
    /// What it was told was for another account.
    news_over: bool,
    pub(super) notices: Notices,
    limits: SayLimits,
    marks: ReadMarks,
    plan: ListPlan,
    reading: Option<Reading>,
    chat: Option<Chat>,
    /// Since when the first page of the chat waits to be asked for.
    history_due: Option<Instant>,
    older_due: bool,
    /// One of the lines of the chat may be missing.
    reload_due: bool,
    reloaded: Option<Instant>,
    sessions_due: bool,
    requests: Vec<Request>,
}

impl Friends {
    pub fn new(choice: Presence, no_announce: bool) -> Self {
        Self {
            reach: SocialReach::None,
            can: 0,
            no_announce,
            used: 0,
            alive: false,
            was_in: false,
            link: LinkState::Off,
            link_since: None,
            own: OwnState::new(match no_announce {
                true => Presence::Unset,
                false => choice,
            }),
            counts: Counts::default(),
            news: false,
            news_over: false,
            notices: Notices::default(),
            limits: SayLimits::default(),
            marks: ReadMarks::default(),
            plan: ListPlan::default(),
            reading: None,
            chat: None,
            history_due: None,
            older_due: false,
            reload_due: false,
            reloaded: None,
            sessions_due: false,
            requests: Vec::new(),
        }
    }

    pub(super) fn say_is_open(&self) -> bool {
        let say = |request: &Request| matches!(request.what, What::Say { .. });
        self.requests.iter().any(say)
    }

    fn has_history(&self) -> bool {
        let history = |request: &Request| matches!(request.what, What::History { .. });
        self.requests.iter().any(history)
    }

    fn has_sessions(&self) -> bool {
        let sessions = |request: &Request| matches!(request.what, What::Sessions);
        self.requests.iter().any(sessions)
    }

    /// After every step of the core.
    pub(super) fn stepped(&mut self, seen: &super::Seen, counts_requests: bool) {
        let now = Instant::now();
        if seen.friends_changed {
            self.plan.all_changed(counts_requests, now);
        }
        for &friend in &seen.friends {
            self.plan.row_changed(friend, now);
        }
        self.news |= seen.news && self.was_in;
    }

    #[cfg(feature = "attended")]
    pub(super) fn link_state(&self) -> LinkState {
        self.link
    }

    fn close_chat(&mut self) {
        self.chat = None;
        self.history_due = None;
        self.older_due = false;
        self.reload_due = false;
    }
}

impl CoreThread {
    /// At the first step of the core. `blocked`: the last run ended inside one of these calls.
    pub(super) fn begin_social(&mut self, core: &dyn Core, blocked: bool) {
        let friends = &mut self.friends;
        if blocked {
            log!(Warn, "social.blocked");
        } else {
            friends.reach = core.social_reach();
            friends.can = core.social_can();
        }
        if friends.no_announce {
            friends.can &= !MAY_ANNOUNCE;
        }
        log!(Info, "social.reach", reach = Code(friends.reach.code()));
        self.publish_social();
    }

    /// The longest wait that friends and chat allow.
    pub(super) fn social_ms(&self) -> u32 {
        let friends = &self.friends;
        // The list is not read on while we stop.
        if (friends.reading.is_some() && self.is_online()) || self.has_social_orders() {
            return 0;
        }
        let ms = match friends.chat.is_some() || !friends.requests.is_empty() {
            true => CHAT_MS,
            false => u32::MAX,
        };
        #[cfg(feature = "attended")]
        let ms = self
            .social_script
            .as_ref()
            .map_or(ms, |script| ms.min(script.wait_ms()));
        ms
    }

    /// Whether an order of the window waits that can be done now.
    fn has_social_orders(&self) -> bool {
        lock(&self.shared.social).has_order(|order| self.can_do(order))
    }

    /// Whether this group of calls may be used now. The mark of another group is not touched.
    fn is_free_for(&self, group: u32) -> bool {
        self.friends.used & group == group
            || matches!(self.risk, None | Some((Risk::Social, _))) && !self.brake.on_trial()
    }

    fn can_do(&self, order: &Order) -> bool {
        match order {
            Order::Say { at, .. } => self.is_free_for(LIST | SAY) || at.elapsed() >= SAY_AGE,
            _ => true,
        }
    }

    /// The mark for the first use of this group in this process. False if that has to wait.
    fn begins_with(&mut self, group: u32) -> bool {
        if !self.is_free_for(group) {
            return false;
        }
        if self.friends.used & group != group {
            self.set_risk(Risk::Social);
            self.friends.used |= group;
        }
        true
    }

    #[cfg(feature = "attended")]
    pub(super) fn may_read_friends(&mut self) -> bool {
        self.begins_with(LIST)
    }

    fn is_alive(&self) -> bool {
        // While we stop for a sign-out, the fate of a text can still be learnt.
        let signed_in = matches!(self.phase, Phase::Wanted { .. } | Phase::Stopping { .. });
        self.friends.reach != SocialReach::None && signed_in && self.logon() == Logon::In
    }

    // --- Once per round ---

    pub(super) fn work_on_social(&mut self, core: &mut dyn Core) {
        let now = Instant::now();
        if let Some((Risk::Social, since)) = self.risk {
            if now >= since + RISK_LIMIT {
                self.clear_risk();
            }
        }
        self.follow_social_sign_in(core, now);
        // It only wakes us. What it is about lies on the desk.
        self.take(SOCIAL);
        if let Err(error) = self.social_round(core, now) {
            self.give_up_social(core, error);
        }
        self.publish_social();
    }

    fn follow_social_sign_in(&mut self, core: &mut dyn Core, now: Instant) {
        let alive = self.is_alive();
        if self.friends.alive && !alive {
            lock(&self.shared.social).refuse_texts();
            self.close_link(core);
        }
        if alive && !self.friends.alive && self.friends.reach == SocialReach::Full {
            self.friends.link = LinkState::Waiting;
            self.friends.link_since = Some(now);
        }
        self.friends.alive = alive;
        if self.logon() != Logon::In {
            self.friends.own.lost();
        }
        let is_in = self.shared.auth().is_in();
        if self.friends.was_in && !is_in {
            self.end_social_sign_in();
        }
        if is_in && !self.friends.was_in {
            // The window has dropped its counts with the last sign-in.
            lock(&self.shared.social).repeat_unread();
            self.post(SOCIAL_CHANGED);
        }
        self.friends.was_in = is_in;
    }

    /// Nothing about these friends is left for the next account.
    fn end_social_sign_in(&mut self) {
        // A choice in there was made for the account that is leaving.
        let _ = lock(&self.shared.social).refuse_all();
        let friends = &mut self.friends;
        friends.counts.clear();
        friends.notices.clear();
        friends.marks.clear();
        friends.news = false;
        friends.news_over = true;
        friends.reading = None;
        friends.plan.look_away();
        friends.close_chat();
        *lock(&self.shared.notice) = None;
        self.post(SOCIAL_ENDED);
    }

    /// The next order and the window that it is from. That a window has come or gone is heard in the
    /// same moment, or the first look of a new one could be taken for one of the last.
    fn next_social_order(&mut self) -> (Option<Order>, u32) {
        let (news, window, order) = {
            let mut desk = lock(&self.shared.social);
            let order = desk.next_order(|order| self.can_do(order));
            (desk.news(), desk.window(), order)
        };
        let friends = &mut self.friends;
        let other = friends.chat.as_ref().is_some_and(|c| c.window != window);
        if news.opened || news.closed || other {
            friends.plan.look_away();
            friends.reading = None;
            friends.close_chat();
        }
        (order, window)
    }

    fn social_round(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        let is_on = self.is_online() && self.friends.reach != SocialReach::None;
        self.open_link(core, now)?;
        if let (Some(order), window) = self.next_social_order() {
            self.do_order(core, order, window, now)?;
        }
        if is_on {
            self.read_friends(core, now)?;
        }
        self.ask_for_chats(core, now)?;
        self.follow_requests(core)?;
        if is_on {
            // Not while we stop: what comes then would be left for the next account.
            self.hear_pushes(core, now)?;
            self.read_changed(core, now)?;
            self.announce_state(core, now)?;
        }
        if self.friends.link == LinkState::Ready && self.is_free_for(READ) {
            if let Some((friend, time)) = self.friends.marks.due(now) {
                self.begins_with(READ);
                core.mark_read(friend, time)?;
            }
        }
        self.give_notice(core, now)
    }

    fn open_link(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        if self.friends.link != LinkState::Waiting || !self.begins_with(LINK) {
            return Ok(());
        }
        let since = self.friends.link_since.unwrap_or(now);
        if core.link_open()? {
            self.friends.link = LinkState::Ready;
            self.friends.sessions_due = true;
            log!(Info, "social.link", ok = true, ms = ms_since(since));
        } else if now >= since + LINK_LIMIT {
            self.friends.link = LinkState::Failed;
            log!(Warn, "social.link", ok = false, ms = ms_since(since));
        }
        Ok(())
    }

    // --- Orders of the window ---

    fn do_order(
        &mut self,
        core: &mut dyn Core,
        order: Order,
        window: u32,
        now: Instant,
    ) -> Result<(), CoreError> {
        match order {
            Order::Look(look) => self.look(core, look, window, now),
            Order::State(state) => self.choose(state),
            Order::Say {
                request,
                friend,
                text,
                at,
            } => return self.say(core, (window, request), friend, text, at),
            Order::Seen(friend) => {
                let chat = self.friends.chat.as_ref();
                let newest = chat.filter(|chat| chat.friend == friend);
                if let Some(time) = newest.and_then(Chat::newest) {
                    self.friends.counts.read(friend, time);
                    self.friends.marks.want(friend, time);
                }
            }
            Order::Older(friend) => {
                let Some(chat) = self.friends.chat.as_ref() else {
                    return Ok(());
                };
                if chat.friend != friend || self.friends.has_history() {
                    return Ok(());
                }
                if !chat.loaded {
                    // The answer to a history that is still to come ends the waiting, too.
                    if chat.failed {
                        self.send_lines(Vec::new(), CHAT_FAILED);
                    }
                    return Ok(());
                }
                match chat.has_older() {
                    true => self.friends.older_due = true,
                    false => self.send_lines(Vec::new(), CHAT_COMPLETE),
                }
            }
        }
        Ok(())
    }

    fn look(&mut self, core: &mut dyn Core, look: Look, window: u32, now: Instant) {
        // Its answer must not fill another chat.
        self.forget_history(core);
        let friends = &mut self.friends;
        friends.reading = None;
        friends.close_chat();
        if look == Look::Nothing {
            return friends.plan.look_away();
        }
        friends.plan.look(now);
        if let Look::Chat(friend) = look {
            friends.chat = Some(Chat::new(friend, window));
            friends.history_due = Some(now);
        }
    }

    fn choose(&mut self, state: Presence) {
        // A click for an account that is on its way out must not count for the next one.
        let auth = self.shared.auth();
        let counts = matches!(auth, CoreAuth::In { .. } | CoreAuth::Connecting(..));
        if !counts || self.friends.can & MAY_ANNOUNCE == 0 {
            lock(&self.shared.social).repeat_state();
            return self.post(SOCIAL_CHANGED);
        }
        self.shared.change_settings(|s| s.own = state);
        self.friends.own.choose(state);
    }

    /// The only place that sends a text. `window` is told what became of it.
    fn say(
        &mut self,
        core: &mut dyn Core,
        (window, request): (u32, u32),
        friend: u32,
        text: Secret,
        at: Instant,
    ) -> Result<(), CoreError> {
        let why = match self.why_not_say(core, friend, &text, at) {
            Ok(None) => {
                let copy = Secret::from_vec(text.as_bytes().to_vec());
                self.begins_with(LIST | SAY);
                match core.ask(Ask::Say { friend, text }) {
                    Ok(Some(ticket)) => {
                        self.friends.limits.sent(friend, at);
                        self.friends.requests.push(Request {
                            ticket,
                            what: What::Say {
                                window,
                                request,
                                friend,
                                text: copy,
                            },
                            since: Instant::now(),
                        });
                        return Ok(());
                    }
                    Ok(None) => Ok(SayWhy::SignedOut),
                    // It may have gone out before that.
                    Err(error) => Err((SayWhy::Unknown, error)),
                }
            }
            Ok(Some(why)) => Ok(why),
            Err(error) => Err((SayWhy::Failed, error)),
        };
        let (why, result) = match why {
            Ok(why) => (why, Ok(())),
            Err((why, error)) => (why, Err(error)),
        };
        lock(&self.shared.social).answer(window, said(request, friend, why, 0));
        self.post(SOCIAL_CHANGED);
        result
    }

    /// `None` if the text may go out.
    fn why_not_say(
        &mut self,
        core: &mut dyn Core,
        friend: u32,
        text: &Secret,
        at: Instant,
    ) -> Result<Option<SayWhy>, CoreError> {
        let friends = &self.friends;
        let speaks = |shown| may_speak(friends.own.choice(), shown);
        // Whether something is announced is asked last: without a connection nothing is.
        if friends.can & MAY_SAY == 0 || !speaks(Shown::Online) {
            return Ok(Some(SayWhy::Off));
        }
        if !self.is_online() || friends.link != LinkState::Ready {
            return Ok(Some(SayWhy::SignedOut));
        }
        if !speaks(friends.own.shown()) {
            return Ok(Some(SayWhy::Off));
        }
        let late = at.elapsed() >= SAY_AGE;
        if late || friends.say_is_open() || !self.begins_with(LIST) {
            return Ok(Some(SayWhy::TooFast));
        }
        let mut is_friend = false;
        core.friend(friend, &mut |row| {
            is_friend = row.relation == Relation::Friend;
        })?;
        if !is_friend {
            return Ok(Some(SayWhy::NotFriend));
        }
        let bytes = text.as_bytes();
        let valid = std::str::from_utf8(bytes).is_ok() && !bytes.contains(&0);
        if !valid || !(1..=MAX_TEXT).contains(&bytes.len()) {
            return Ok(Some(SayWhy::Failed));
        }
        Ok(self.friends.limits.check(friend, at).err())
    }

    // --- The list ---

    fn read_friends(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        if self.friends.reading.is_none() {
            if !self.friends.plan.is_due(now) || !self.begins_with(LIST) {
                return Ok(());
            }
            let mut ids = Vec::new();
            if core.friends(&mut ids)?.is_none() {
                if self.friends.plan.no_list(now) {
                    self.send_list(FriendList::missing(), false);
                }
                return Ok(());
            }
            self.friends.plan.begun(now);
            self.friends.reading = Some(Reading {
                ids,
                next: 0,
                rows: self.friends.plan.watched.then(FriendList::new),
                requests: 0,
                since: now,
            });
        }
        let Some(reading) = &mut self.friends.reading else {
            return Ok(());
        };
        let start = Instant::now();
        while let Some(&id) = reading.ids.get(reading.next) {
            core.friend(id, &mut |row| {
                reading.requests += u32::from(row.relation == Relation::Incoming);
                if let Some(rows) = reading.rows.as_mut() {
                    // Somebody who has gone since the list was asked for.
                    if row.relation != Relation::None {
                        rows.push(row);
                    }
                }
            })?;
            reading.next += 1;
            if start.elapsed() >= SLICE {
                break;
            }
        }
        if reading.next < reading.ids.len() {
            return Ok(());
        }
        let done = self.friends.reading.take();
        if let Some(done) = done {
            self.friends.notices.requests(done.requests);
            if let Some(rows) = done.rows {
                // Only the first one. The others would show when his friends come and go.
                if self.send_list(rows.finish(), true) {
                    log!(Info, "social.list", ms = to_ms(done.since.elapsed()));
                }
            }
        }
        Ok(())
    }

    /// True for the first complete one of a window.
    fn send_list(&mut self, list: hushwisp_ipc::SocialLoad, complete: bool) -> bool {
        let first = {
            let mut desk = lock(&self.shared.social);
            let window = desk.window();
            desk.post_list(window, list, complete)
        };
        self.post(SOCIAL_CHANGED);
        first
    }

    fn read_changed(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        if self.friends.reading.is_some() {
            return Ok(());
        }
        let changed = self.friends.plan.take_changed(now);
        if changed.is_empty() || !self.begins_with(LIST) {
            return Ok(());
        }
        for id in changed {
            let mut row = None;
            core.friend(id, &mut |found| row = Some(pack_friend(found)))?;
            if let Some(row) = row {
                lock(&self.shared.social).post(HostMsg::Friend(row));
            }
        }
        self.post(SOCIAL_CHANGED);
        Ok(())
    }

    // --- Requests and their answers ---

    fn ask_for_chats(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        let ready = self.is_online() && self.friends.link == LinkState::Ready;
        // The core has room for a few requests only, and a text needs some of it.
        let due = self.friends.sessions_due && !self.friends.has_sessions();
        if ready && due && self.begins_with(SESSIONS) {
            if let Some(ticket) = core.ask(Ask::Sessions)? {
                self.friends.sessions_due = false;
                self.friends.counts.asked();
                self.add_request(ticket, What::Sessions);
            }
        }
        if let Some(since) = self.friends.history_due {
            let friend = self.friends.chat.as_ref().map(|chat| chat.friend);
            let waits = self.is_online()
                && matches!(self.friends.link, LinkState::Waiting | LinkState::Ready)
                && now < since + LINK_LIMIT;
            if let Some(friend) = friend.filter(|_| ready && self.is_free_for(HISTORY)) {
                self.begins_with(HISTORY);
                self.friends.history_due = None;
                self.forget_history(core);
                let before = None;
                match core.ask(Ask::History { friend, before })? {
                    Some(ticket) => self.add_request(ticket, What::History { older: false }),
                    None => self.history_failed(),
                }
            } else if !waits {
                self.friends.history_due = None;
                self.history_failed();
            }
        }
        if std::mem::take(&mut self.friends.older_due) {
            let chat = self.friends.chat.as_ref();
            let Some((friend, before)) = chat.map(|chat| (chat.friend, chat.oldest())) else {
                return Ok(());
            };
            let ticket = match ready && before.is_some() {
                true => core.ask(Ask::History { friend, before })?,
                false => None,
            };
            match ticket {
                Some(ticket) => self.add_request(ticket, What::History { older: true }),
                None => self.send_lines(Vec::new(), CHAT_FAILED),
            }
        }
        Ok(())
    }

    fn add_request(&mut self, ticket: Ticket, what: What) {
        self.friends.requests.push(Request {
            ticket,
            what,
            since: Instant::now(),
        });
    }

    /// Of a chat that is not open any more, or is loaded again.
    fn forget_history(&mut self, core: &mut dyn Core) {
        let requests = std::mem::take(&mut self.friends.requests);
        for request in requests {
            match request.what {
                What::History { .. } => core.forget(request.ticket),
                _ => self.friends.requests.push(request),
            }
        }
    }

    /// Looks for answers.
    fn follow_requests(&mut self, core: &mut dyn Core) -> Result<(), CoreError> {
        // The answer to a chat that was closed is of no use.
        if self.friends.chat.is_none() || self.friends.history_due.is_some() {
            self.forget_history(core);
        }
        let mut i = 0;
        while let Some(request) = self.friends.requests.get(i) {
            match core.answer(&request.ticket)? {
                None => i += 1,
                Some(reply) => {
                    let request = self.friends.requests.remove(i);
                    self.answered(request, reply);
                }
            }
        }
        Ok(())
    }

    fn answered(&mut self, request: Request, reply: Reply) {
        let failed = |code| match request.what {
            // It names nobody, but how often texts fail is told by `social.said`.
            What::Say { .. } => {}
            What::Sessions => log!(
                Warn,
                "social.failed",
                op = Code("sessions"),
                code = EResult(code)
            ),
            What::History { .. } => log!(
                Warn,
                "social.failed",
                op = Code("history"),
                code = EResult(code)
            ),
        };
        let code = match &reply {
            Reply::Failed { code } => *code,
            _ => 0,
        };
        if matches!(reply, Reply::Failed { .. } | Reply::Lost) {
            failed(code);
        }
        match (request.what, reply) {
            // Not for an account that is leaving.
            (What::Sessions, Reply::Sessions(sessions)) if self.friends.was_in => {
                self.friends.counts.answered(&sessions);
            }
            (What::Sessions, _) => {}
            (What::History { older }, Reply::History { lines, more }) => {
                let Some(chat) = &mut self.friends.chat else {
                    return;
                };
                let (lines, reset) = match older {
                    true => (chat.older_page(lines, more), 0),
                    false => (chat.first_page(lines, more), CHAT_RESET),
                };
                let older = if chat.has_older() { CHAT_OLDER } else { 0 };
                self.send_lines(lines, reset | CHAT_COMPLETE | older);
            }
            (What::History { older: true }, _) => self.send_lines(Vec::new(), CHAT_FAILED),
            (What::History { older: false }, _) => self.history_failed(),
            (
                What::Say {
                    window,
                    request: number,
                    friend,
                    text,
                },
                reply,
            ) => {
                let (why, code) = match reply {
                    Reply::Said {
                        time,
                        ordinal,
                        text: changed,
                    } => {
                        self.show_own_line(window, friend, time, ordinal, changed.unwrap_or(text));
                        (SayWhy::Sent, 0)
                    }
                    Reply::Failed { code } => (say_why(code), code),
                    _ => (SayWhy::Unknown, 0),
                };
                if why == SayWhy::Limited {
                    self.friends.limits.limited(Instant::now());
                }
                let result = match why {
                    SayWhy::Sent => 1,
                    _ => code,
                };
                log!(
                    Info,
                    "social.said",
                    result = EResult(result),
                    ms = ms_since(request.since)
                );
                lock(&self.shared.social).answer(window, said(number, friend, why, code));
                self.post(SOCIAL_CHANGED);
            }
        }
    }

    /// Before the `Said` of this text, so that the window can put the one in place of the other.
    fn show_own_line(&mut self, window: u32, friend: u32, time: u32, ordinal: u32, text: Secret) {
        let open = |chat: &&mut Chat| chat.friend == friend && chat.window == window;
        let Some(chat) = self.friends.chat.as_mut().filter(open) else {
            return;
        };
        let line = Line {
            // Without a time from the server it would stand in front of everything.
            time: if time == 0 { unix_now() as u32 } else { time },
            ordinal,
            from_me: true,
            kind: LineKind::Text,
            goes_on: false,
            text,
        };
        let lines = chat.new_lines(vec![line]);
        self.send_new_lines(lines);
    }

    fn send_new_lines(&mut self, lines: Vec<Line>) {
        if !lines.is_empty() {
            self.send_lines(lines, 0);
        }
    }

    fn history_failed(&mut self) {
        self.send_lines(Vec::new(), CHAT_RESET | CHAT_FAILED);
        if let Some(chat) = &mut self.friends.chat {
            let lines = chat.first_page_failed();
            self.send_new_lines(lines);
        }
    }

    /// To the window with the open chat.
    fn send_lines(&mut self, lines: Vec<Line>, flags: u8) {
        let Some(chat) = &mut self.friends.chat else {
            return;
        };
        let Some(load) = chat_load(chat.friend, flags, &lines) else {
            // The core hands out only texts that a window takes.
            return;
        };
        // After a failed load the window keeps its lines, so those that wait are still of use.
        let reset = flags & (CHAT_RESET | CHAT_FAILED) == CHAT_RESET;
        let fits = lock(&self.shared.social).post_lines(chat.window, load, lines.len(), reset);
        if !fits {
            chat.reload();
            self.friends.history_due = Some(Instant::now());
        }
        self.post(SOCIAL_CHANGED);
    }

    // --- What the server sends by itself ---

    fn hear_pushes(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        if self.friends.link != LinkState::Ready {
            return Ok(());
        }
        let mut lines = Vec::new();
        let mut gap = false;
        let in_front = self.friends.chat.is_some() && self.shared.window_in_front();
        let friends = &mut self.friends;
        core.pushes(&mut |push| match push {
            Push::Message {
                friend,
                line,
                quiet,
            } => {
                let is_open = friends.chat.as_ref().is_some_and(|c| c.friend == friend);
                if !line.from_me {
                    friends.counts.add(friend, line.time);
                    if !quiet && !(is_open && in_front) {
                        friends.notices.message(friend);
                    }
                }
                if is_open {
                    lines.push(line);
                }
            }
            Push::Read { friend, time } => friends.counts.read(friend, time),
            Push::News => friends.news = true,
            Push::Gap => gap = true,
        })?;
        if let Some(chat) = &mut self.friends.chat {
            let lines = chat.new_lines(lines);
            self.send_new_lines(lines);
        }
        if gap {
            log!(Warn, "social.gap");
            self.friends.sessions_due = true;
            self.friends.reload_due = self.friends.chat.is_some();
        }
        let friends = &mut self.friends;
        let rested = friends.reloaded.is_none_or(|at| at + RELOAD_PAUSE <= now);
        if friends.reload_due && rested {
            friends.reload_due = false;
            friends.reloaded = Some(now);
            if let Some(chat) = &mut friends.chat {
                chat.reload();
                friends.history_due = Some(now);
            }
        }
        Ok(())
    }

    fn announce_state(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        let friends = &mut self.friends;
        if friends.can & MAY_ANNOUNCE == 0 || friends.link != LinkState::Ready {
            return Ok(());
        }
        let idle = match friends.own.needs_idle() {
            true => idle_time(),
            false => Duration::ZERO,
        };
        let Some((state, first)) = friends.own.due(idle, now) else {
            return Ok(());
        };
        if self.begins_with(STATE) && core.announce(state, first)? {
            self.friends.own.sent(state, now);
        }
        Ok(())
    }

    fn give_notice(&mut self, core: &mut dyn Core, now: Instant) -> Result<(), CoreError> {
        let allowed = self.shared.settings().notify;
        // A script shows nothing.
        #[cfg(feature = "attended")]
        let allowed = self.social_script.as_ref().map_or(allowed, |_| Notify::Off);
        if allowed == Notify::Off {
            self.friends.notices.drop_waiting();
            return Ok(());
        }
        let Some(notice) = self.friends.notices.due(now) else {
            return Ok(());
        };
        let mut name = None;
        if let (Notice::Messages(_, Some(friend)), Notify::Name) = (notice, allowed) {
            if self.is_online() && self.begins_with(LIST) {
                core.friend(friend, &mut |row| {
                    let shown = if row.nick.is_empty() {
                        row.name
                    } else {
                        row.nick
                    };
                    name = Some(Secret::from_vec(shown.as_bytes().to_vec()));
                })?;
            }
        }
        if let (Notice::Downloads(app, false), Notify::Name) = (notice, allowed) {
            core.read_app(app, &mut |row| {
                name = Some(Secret::from_vec(row.name.as_bytes().to_vec()));
            })?;
        }
        let name = name
            .as_ref()
            .and_then(|n| std::str::from_utf8(n.as_bytes()).ok());
        *lock(&self.shared.notice) = Some((notice, notice_text(notice, name)));
        self.post(SOCIAL_NOTICE);
        Ok(())
    }

    // --- For the window ---

    fn publish_social(&mut self) {
        let friends = &mut self.friends;
        let news = std::mem::take(&mut friends.news);
        let over = std::mem::take(&mut friends.news_over);
        let changed = {
            let mut desk = lock(&self.shared.social);
            desk.chat_open = friends.chat.is_some();
            desk.request_open = !friends.requests.is_empty();
            let state = desk.change(|s| {
                s.reach = friends.reach;
                s.can = friends.can;
                s.own = friends.own.choice();
                s.shown = friends.own.shown();
                s.link = friends.link;
                // `fs-main` switches it off as well.
                s.news = news || (s.news && !over);
            });
            let unread = desk.set_unread(friends.counts.list());
            state || unread
        };
        if changed {
            self.post(SOCIAL_CHANGED);
        }
    }

    // --- Ends ---

    /// The core did something that it must not. Only friends and chat end with it.
    fn give_up_social(&mut self, core: &mut dyn Core, error: CoreError) {
        match error {
            CoreError::Os { op, code } => {
                log!(Error, "social.failed", op = Code(op), code = Os(code));
            }
            _ => log!(Error, "social.failed", op = Code(error.park().code())),
        }
        self.friends.reach = SocialReach::None;
        self.friends.can = 0;
        self.close_link(core);
        self.friends.link = LinkState::Failed;
        self.friends.alive = false;
        self.friends.plan.look_away();
        self.friends.reading = None;
        self.friends.close_chat();
    }

    /// Nothing is asked and heard any more. Whoever waits for an answer gets one.
    fn close_link(&mut self, core: &mut dyn Core) {
        for request in std::mem::take(&mut self.friends.requests) {
            if let What::Say {
                window,
                request: number,
                friend,
                ..
            } = request.what
            {
                log!(
                    Info,
                    "social.said",
                    result = EResult(0),
                    ms = ms_since(request.since)
                );
                let answer = said(number, friend, SayWhy::Unknown, 0);
                lock(&self.shared.social).answer(window, answer);
            }
            core.forget(request.ticket);
        }
        let waits = |chat: &Chat| !chat.loaded && !chat.failed;
        let waits = self.friends.chat.as_ref().is_some_and(waits);
        if waits || self.friends.older_due {
            self.friends.history_due = None;
            self.friends.older_due = false;
            match waits {
                true => self.history_failed(),
                false => self.send_lines(Vec::new(), CHAT_FAILED),
            }
        }
        core.link_close();
        self.friends.link = LinkState::Off;
        self.friends.link_since = None;
        self.friends.sessions_due = false;
        self.friends.reading = None;
        self.friends.marks.clear();
        self.post(SOCIAL_CHANGED);
    }

    /// Before every log-off. `goodbye`: the user leaves, so his friends must not see him any
    /// longer. Nobody waits for that.
    pub(super) fn end_social(&mut self, core: &mut dyn Core, goodbye: bool) {
        let choice = lock(&self.shared.social).refuse_all();
        if let Some(choice) = choice {
            self.choose(choice);
        }
        let can = self.is_alive() && self.friends.link == LinkState::Ready;
        if goodbye && can && self.friends.own.needs_goodbye() {
            if let Err(error) = core.announce(Shown::Offline, false) {
                log!(Error, "social.failed", op = Code(error.park().code()));
            }
        }
        self.close_link(core);
        self.friends.own.lost();
        self.friends.alive = false;
        self.publish_social();
    }

    pub(super) fn follow_requests_to_the_end(&mut self, core: &mut dyn Core) {
        if let Err(error) = self.follow_requests(core) {
            self.give_up_social(core, error);
        }
    }

    /// At a Quit the user should learn what became of his text. Stock Steam does not wait for it.
    pub(super) fn wait_for_say(
        &mut self,
        core: &mut dyn Core,
        since: Instant,
        watch: &mut ProcessWatch,
    ) {
        while self.friends.say_is_open() {
            let left = SAY_WAIT.saturating_sub(since.elapsed());
            if left.is_zero() || self.is_urgent(watch) {
                return;
            }
            self.wait(FAST_MS.min(left.as_millis() as u32 + 1));
            if self.step(core).is_err() {
                return;
            }
            self.follow_requests_to_the_end(core);
        }
    }

    /// Stock Steam starts, or Windows ends the session.
    pub(super) fn is_urgent(&self, watch: &mut ProcessWatch) -> bool {
        self.bits & (FORCE_QUIT | TAKEOVER) != 0 || watch.poll()
    }

    /// The same for a sign-out, which is a state and not a loop.
    pub(super) fn say_holds_up(&self, since: Instant) -> bool {
        self.friends.say_is_open() && since.elapsed() < SAY_WAIT
    }
}

/// How long nobody has used keyboard or mouse.
fn idle_time() -> Duration {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return Duration::ZERO;
    }
    let ms = unsafe { GetTickCount() }.wrapping_sub(info.dwTime);
    Duration::from_millis(ms.into())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Rig, FAILURE};
    use super::super::{CONTENT, LIB_ON, SIGN_OUT};
    use super::*;
    use hushwisp_core::CoreEvent;
    use hushwisp_ipc::{Act, Reach};

    const MARK: Option<&[u8]> = Some(&[5]);

    /// Signed in, with a greeted window and an open link, and the mark for all that still set.
    fn rig(name: &str, choice: Presence) -> Rig {
        let mut rig = Rig::new(&format!("social-{name}"), Reach::Change);
        rig.core.social = SocialReach::Full;
        rig.thread.friends.own = OwnState::new(choice);
        rig.thread.begin_content(&mut rig.core);
        let shared = rig.thread.shared;
        shared.new_window();
        shared.open_window();
        rig.thread.wait(0);
        rig.tick(vec![]);
        rig.tick(vec![CoreEvent::Logon(Logon::In)]);
        rig.tick(vec![]);
        rig.tick(vec![]);
        assert!(rig.thread.friends.link == LinkState::Ready);
        rig
    }

    fn put(rig: &mut Rig, order: Order) {
        rig.thread.shared.order(order);
        rig.thread.wait(0);
    }

    fn say(at: Instant) -> Order {
        Order::Say {
            request: 1,
            friend: 5,
            text: Secret::from_vec(b"Hi".to_vec()),
            at,
        }
    }

    fn fate(rig: &Rig) -> Option<u8> {
        let shared = rig.thread.shared;
        let out = shared.fetch_social(shared.social(|desk| desk.window()));
        out.into_iter().find_map(|item| match item {
            crate::social::Out::Msg(HostMsg::Said { why, .. }) => Some(why as u8),
            _ => None,
        })
    }

    #[test]
    fn an_error_costs_only_friends_and_chat() {
        let mut rig = rig("error", Presence::Invisible);
        assert!(rig.core.states == [Shown::Invisible]);
        rig.core.link = Err(FAILURE);
        put(&mut rig, say(Instant::now()));
        rig.tick(vec![]);
        // Nobody knows whether it went out.
        assert_eq!(fate(&rig), Some(SayWhy::Unknown as u8));
        assert_eq!(rig.core.texts, 1);
        let friends = &rig.thread.friends;
        assert!(friends.reach == SocialReach::None && friends.link == LinkState::Failed);
        // Still announced, and the window must go on saying so.
        assert!(friends.own.shown() == Shown::Invisible);
        put(&mut rig, say(Instant::now()));
        put(&mut rig, Order::Look(Look::Friends));
        for _ in 0..3 {
            rig.tick(vec![]);
        }
        assert_eq!(fate(&rig), Some(SayWhy::Off as u8));
        assert!(rig.core.texts == 1 && rig.thread.shared.auth().is_in());
        assert!(!rig.thread.content.off);
        rig.tick(vec![CoreEvent::Logon(Logon::Out)]);
        assert!(rig.thread.friends.own.shown() == Shown::Nothing);
    }

    #[test]
    fn the_mark_of_other_calls_is_never_overwritten() {
        for risk in [Risk::SignIn, Risk::Library, Risk::SignOut, Risk::Content] {
            let mut rig = rig("other-mark", Presence::Invisible);
            assert_eq!(rig.risk().as_deref(), MARK);
            // Neither the list nor a text was asked for yet.
            rig.thread.set_risk(risk);
            let mark = [risk as u8];
            put(&mut rig, say(Instant::now()));
            put(&mut rig, Order::Look(Look::Friends));
            rig.thread.work_on_social(&mut rig.core);
            rig.thread.work_on_social(&mut rig.core);
            assert_eq!(rig.risk().as_deref(), Some(&mark[..]));
            assert_eq!((fate(&rig), rig.core.texts), (None, 0), "it waits");
            // But not in a busy loop.
            assert_ne!(rig.thread.social_ms(), 0);
            let old = Instant::now().checked_sub(SAY_AGE).unwrap();
            let _ = lock(&rig.thread.shared.social).refuse_all();
            put(&mut rig, say(old));
            assert_eq!(rig.thread.social_ms(), 0);
            rig.thread.work_on_social(&mut rig.core);
            assert_eq!(
                (fate(&rig), rig.core.texts),
                (Some(SayWhy::SignedOut as u8), 0)
            );
            rig.thread.work_on_social(&mut rig.core);
            assert_eq!(rig.risk().as_deref(), Some(&mark[..]));
        }
    }

    #[test]
    fn a_text_that_is_too_old_is_not_sent() {
        let mut rig = rig("old", Presence::Invisible);
        let old = Instant::now().checked_sub(SAY_AGE).unwrap();
        put(&mut rig, say(old));
        rig.tick(vec![]);
        assert_eq!(
            (fate(&rig), rig.core.texts),
            (Some(SayWhy::TooFast as u8), 0)
        );
    }

    #[test]
    fn the_mark_for_friends_gives_way_and_ends() {
        let mut rig = rig("gives-way", Presence::Unset);
        assert_eq!(rig.risk().as_deref(), MARK);
        // A click on a download does not wait for it.
        let change = crate::desk::Change {
            request: 1,
            act: Act::Pause,
            app: 0,
            arg: 0,
        };
        assert!(lock(&rig.thread.shared.desk).put(change).is_ok());
        assert!(rig.thread.has_clicks());
        rig.tick(vec![]);
        assert!(!rig.thread.has_clicks());
        rig.thread.bits |= LIB_ON | CONTENT;
        rig.core.owned = Vec::new();
        assert!(rig.tick(vec![]).contains(&"library"));

        // After 10 s it goes.
        rig.thread.set_risk(Risk::Social);
        let old = Instant::now().checked_sub(RISK_LIMIT).unwrap();
        rig.thread.risk = Some((Risk::Social, old));
        rig.tick(vec![]);
        assert_eq!(rig.risk(), None);
        rig.tick(vec![]);
        assert_eq!(rig.risk(), None, "every group was used before");
    }

    #[test]
    fn goodbye_comes_before_the_log_off_and_only_if_he_was_seen() {
        for (choice, states) in [
            (Presence::Unset, &[][..]),
            (Presence::Offline, &[]),
            (Presence::Invisible, &[Shown::Invisible, Shown::Offline]),
        ] {
            let mut rig = rig("goodbye", choice);
            rig.thread.bits |= SIGN_OUT;
            // Too late: this choice is for an account that has left.
            put(&mut rig, Order::State(Presence::Online));
            let calls = rig.tick(vec![]);
            assert!(calls.contains(&"log-off"));
            for _ in 0..3 {
                rig.tick(vec![]);
            }
            assert!(rig.core.states == states);
            assert!(rig.thread.shared.settings().own == Presence::Unset);
            assert!(rig.thread.friends.own.choice() == Presence::Unset);
        }
    }

    #[test]
    fn a_choice_that_waits_at_the_end_is_kept() {
        let mut rig = rig("last-choice", Presence::Invisible);
        put(&mut rig, Order::State(Presence::Offline));
        rig.thread.end_social(&mut rig.core, true);
        assert!(rig.thread.shared.settings().own == Presence::Offline);
        assert!(rig.core.states == [Shown::Invisible, Shown::Offline]);
    }

    fn message(friend: u32) -> Push {
        let text = Secret::from_vec(b"x".to_vec());
        Push::Message {
            friend,
            line: line(text),
            quiet: false,
        }
    }

    fn line(text: Secret) -> Line {
        Line {
            time: 100,
            ordinal: 0,
            from_me: false,
            kind: LineKind::Text,
            goes_on: false,
            text,
        }
    }

    /// Numbers of the open requests of this kind.
    fn open(rig: &Rig, kind: fn(&Ask) -> bool) -> Vec<u64> {
        let open = rig.core.open.iter().filter(|(_, ask)| kind(ask));
        open.map(|(id, _)| *id).collect()
    }

    fn is_history(ask: &Ask) -> bool {
        matches!(ask, Ask::History { .. })
    }

    fn is_sessions(ask: &Ask) -> bool {
        matches!(ask, Ask::Sessions)
    }

    fn has_news(rig: &Rig) -> bool {
        let mut news = false;
        rig.thread.shared.social(|desk| {
            desk.change(|s| news = s.news);
        });
        news
    }

    #[test]
    fn what_comes_during_a_sign_out_is_not_kept() {
        let mut rig = rig("late", Presence::Invisible);
        rig.core.gives_tickets = true;
        rig.tick(vec![]);
        put(&mut rig, say(Instant::now()));
        rig.tick(vec![]);
        rig.thread.bits |= SIGN_OUT;
        rig.tick(vec![]);
        assert!(matches!(rig.thread.phase, Phase::Stopping { .. }));
        rig.core.pushed = vec![message(77), Push::News];
        let sessions = open(&rig, is_sessions)[0];
        let unread = vec![hushwisp_core::Session {
            friend: 78,
            unread: 2,
        }];
        rig.core.replies.push((sessions, Reply::Sessions(unread)));
        let text = open(&rig, |ask| matches!(ask, Ask::Say { .. }))[0];
        rig.tick(vec![CoreEvent::News]);
        // The fate of the text is still learnt.
        let sent = Reply::Said {
            time: 1,
            ordinal: 0,
            text: None,
        };
        rig.core.replies.push((text, sent));
        rig.tick(vec![]);
        assert_eq!(fate(&rig), Some(SayWhy::Sent as u8));
        rig.tick(vec![]);
        rig.tick(vec![CoreEvent::Logon(Logon::Out)]);
        rig.tick(vec![]);
        assert!(matches!(rig.thread.phase, Phase::Idle));
        assert_eq!(rig.thread.friends.counts.list(), []);
        assert!(!rig.thread.shared.social(|desk| desk.has_unread()));
        assert!(!has_news(&rig) && rig.thread.shared.take_notice().is_none());
    }

    #[test]
    fn a_choice_that_waits_is_not_stored_for_the_next_account() {
        let mut rig = rig("forgotten-choice", Presence::Invisible);
        put(&mut rig, Order::State(Presence::Online));
        rig.tick(vec![CoreEvent::ConnectFailed {
            result: 27,
            retrying: Some(false),
        }]);
        assert!(!rig.thread.shared.auth().is_in());
        assert!(rig.thread.shared.settings().own == Presence::Unset);
        assert!(rig.thread.friends.own.choice() == Presence::Unset);
    }

    #[test]
    fn gaps_do_not_use_up_the_requests() {
        let mut rig = rig("gaps", Presence::Invisible);
        rig.core.gives_tickets = true;
        put(&mut rig, Order::Look(Look::Chat(5)));
        rig.tick(vec![]);
        let gap = |rig: &mut Rig| {
            rig.core.pushed.push(Push::Gap);
            rig.tick(vec![]);
            rig.tick(vec![]);
            let histories = open(rig, is_history);
            assert_eq!((open(rig, is_sessions).len(), histories.len()), (1, 1));
            histories[0]
        };
        let first = gap(&mut rig);
        for _ in 0..8 {
            assert_eq!(gap(&mut rig), first, "it has time to be answered");
        }
        // The last gap is not forgotten.
        let sessions = open(&rig, is_sessions)[0];
        rig.core
            .replies
            .push((sessions, Reply::Sessions(Vec::new())));
        rig.thread.friends.reloaded = Instant::now().checked_sub(RELOAD_PAUSE);
        for _ in 0..3 {
            rig.tick(vec![]);
        }
        assert!(open(&rig, is_history)[0] > first && open(&rig, is_sessions)[0] > sessions);
    }

    #[test]
    fn an_old_history_never_fills_another_chat() {
        let mut rig = rig("other-chat", Presence::Invisible);
        rig.core.gives_tickets = true;
        put(&mut rig, Order::Look(Look::Chat(5)));
        rig.tick(vec![]);
        let old = open(&rig, is_history)[0];
        // Now it cannot be asked for, and the answer to the last one is there.
        rig.thread.friends.link = LinkState::Off;
        let lines = vec![line(Secret::from_vec(b"x".to_vec()))];
        rig.core
            .replies
            .push((old, Reply::History { lines, more: false }));
        put(&mut rig, Order::Look(Look::Chat(6)));
        rig.tick(vec![]);
        let chat = rig.thread.friends.chat.as_ref().unwrap();
        assert!(chat.friend == 6 && !chat.loaded);
    }

    #[test]
    fn a_failed_history_holds_no_lines_back() {
        let mut rig = rig("failed-history", Presence::Invisible);
        rig.core.gives_tickets = true;
        put(&mut rig, Order::Look(Look::Chat(5)));
        rig.tick(vec![]);
        let newest = |rig: &Rig| rig.thread.friends.chat.as_ref().unwrap().newest();
        rig.core.pushed.push(Push::Message {
            friend: 5,
            line: line(Secret::from_vec(b"x".to_vec())),
            quiet: false,
        });
        rig.tick(vec![]);
        assert_eq!(newest(&rig), None, "it waits for the history");
        let history = open(&rig, is_history)[0];
        let failed = Reply::Failed { code: 2 };
        rig.core.replies.push((history, failed));
        rig.tick(vec![]);
        assert!(newest(&rig).is_some());
    }

    /// What waits for the window about its chat: the number of lines of each item.
    fn chat_items(rig: &Rig) -> Vec<usize> {
        let shared = rig.thread.shared;
        let out = shared.fetch_social(shared.social(|desk| desk.window()));
        let lines = out.into_iter().filter_map(|item| match item {
            crate::social::Out::Lines(_, count) => Some(count),
            _ => None,
        });
        lines.collect()
    }

    /// An open chat whose history has failed.
    fn failed_chat(name: &str) -> Rig {
        let mut rig = rig(name, Presence::Invisible);
        rig.core.gives_tickets = true;
        put(&mut rig, Order::Look(Look::Chat(5)));
        rig.tick(vec![]);
        // The history is on its way, and its answer is enough.
        put(&mut rig, Order::Older(5));
        rig.tick(vec![]);
        assert_eq!(chat_items(&rig), []);
        let history = open(&rig, is_history)[0];
        let failed = Reply::Failed { code: 2 };
        rig.core.replies.push((history, failed));
        rig.tick(vec![]);
        assert_eq!(chat_items(&rig), [0]);
        rig
    }

    #[test]
    fn older_lines_without_a_history_get_an_answer() {
        let mut rig = failed_chat("older-failed");
        put(&mut rig, Order::Older(6));
        rig.tick(vec![]);
        assert_eq!(chat_items(&rig), [], "another chat");
        put(&mut rig, Order::Older(5));
        rig.tick(vec![]);
        assert_eq!(chat_items(&rig), [0]);
        assert_eq!(open(&rig, is_history).len(), 0);
    }

    #[test]
    fn a_failed_load_drops_no_line_that_waits() {
        for (reload, items) in [(false, vec![1]), (true, vec![1, 0])] {
            let mut rig = failed_chat(&format!("line-waits-{reload}"));
            rig.core.pushed.push(message(5));
            rig.tick(vec![]);
            // The window has not fetched it when the connection goes.
            if reload {
                rig.thread.friends.chat.as_mut().unwrap().reload();
            }
            rig.thread.close_link(&mut rig.core);
            assert_eq!(chat_items(&rig), items);
        }
    }

    #[test]
    fn a_new_sign_in_repeats_the_counts() {
        let mut rig = rig("repeat", Presence::Unset);
        let shared = rig.thread.shared;
        let unread = || {
            let out = shared.fetch_social(shared.social(|desk| desk.window()));
            let is = |item: &&crate::social::Out| matches!(item, crate::social::Out::Msg(HostMsg::Unread(list)) if list.is_empty());
            out.iter().filter(is).count()
        };
        unread();
        rig.tick(vec![]);
        assert_eq!(unread(), 0);
        rig.thread
            .set_auth(CoreAuth::Out(hushwisp_ipc::Note::None, 0));
        rig.thread.work_on_social(&mut rig.core);
        unread();
        rig.tick(vec![]);
        assert!(shared.auth().is_in());
        assert_eq!(unread(), 1, "empty and unchanged");
    }

    #[test]
    fn seen_without_anything_unread_is_harmless() {
        let mut rig = rig("seen", Presence::Invisible);
        rig.core.gives_tickets = true;
        rig.thread.friends.sessions_due = true;
        // No chat is open.
        put(&mut rig, Order::Seen(5));
        rig.tick(vec![]);
        assert_eq!(rig.core.read, []);
        // It has no line yet, and the counts are still being asked for.
        put(&mut rig, Order::Look(Look::Chat(5)));
        rig.tick(vec![]);
        put(&mut rig, Order::Seen(5));
        rig.tick(vec![]);
        put(&mut rig, Order::Seen(6));
        rig.tick(vec![]);
        assert_eq!(rig.core.read, []);
        // It has one, but still nobody knows what is unread.
        let lines = vec![line(Secret::from_vec(b"x".to_vec()))];
        let history = open(&rig, is_history)[0];
        let reply = Reply::History { lines, more: false };
        rig.core.replies.push((history, reply));
        rig.tick(vec![]);
        put(&mut rig, Order::Seen(5));
        rig.tick(vec![]);
        assert_eq!(rig.core.read, [(5, 100)]);
        assert_eq!(rig.thread.friends.counts.list(), []);
        // The counts of others stay.
        let unread = |friend, unread| hushwisp_core::Session { friend, unread };
        let sessions = open(&rig, is_sessions)[0];
        let reply = Reply::Sessions(vec![unread(5, 0), unread(6, 2)]);
        rig.core.replies.push((sessions, reply));
        rig.tick(vec![]);
        put(&mut rig, Order::Seen(5));
        rig.tick(vec![]);
        assert_eq!(rig.thread.friends.counts.list(), [(6, 2)]);
        let friends = &rig.thread.friends;
        assert!(friends.reach == SocialReach::Full && friends.link == LinkState::Ready);
    }
}
