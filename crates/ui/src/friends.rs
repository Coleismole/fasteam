//! The tab Friends without the chat, the tab Store, and every other button that opens a page of
//! Steam in the web window.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use hushwisp_ipc::{
    FriendRow, Look, Mood, Notify, Own, Page as WebPage, Presence, Relation, Show, Shown, Social,
    SocialReach, UiMsg, WebState, MAY_ANNOUNCE,
};
use slint::{ComponentHandle, Model, ModelNotify, ModelTracker};

use crate::covers::{avatar_id, Covers};
use crate::downloads::{Clock, SETTLE};
use crate::library::{compare_names, first_letter, fold, Games};
use crate::{fonts, text, App, FriendItem, Friends, Main, Tab, Web};

/// Somebody with a row. No `Debug`: all of it is about a person.
pub struct Friend {
    pub id: u32,
    pub relation: Relation,
    mood: Mood,
    app: u32,
    avatar: [u8; 20],
    name: String,
    nick: String,
    game: String,
    /// The shown name as the order sees it, and both names as the search sees them.
    order: String,
    search: String,
}

impl Friend {
    pub fn new(row: &FriendRow) -> Self {
        let (name, nick) = (one_line(row.name), one_line(row.nick));
        let mut search = String::new();
        fold(&nick, &mut search);
        // A line end is no sign that somebody can search for.
        search.push('\n');
        fold(&name, &mut search);
        let mut friend = Friend {
            id: row.id,
            relation: row.relation,
            mood: row.mood,
            app: row.app,
            avatar: row.avatar,
            game: one_line(row.game),
            name,
            nick,
            order: String::new(),
            search,
        };
        // Empty if there is no name, so that these come last.
        let name = if friend.nick.is_empty() {
            &friend.name
        } else {
            &friend.nick
        };
        let mut order = String::new();
        fold(name, &mut order);
        friend.order = order;
        friend
    }

    pub fn shown_name(&self) -> &str {
        match (self.nick.as_str(), self.name.as_str()) {
            ("", "") => text::UNKNOWN,
            ("", name) => name,
            (nick, _) => nick,
        }
    }

    fn plays(&self) -> bool {
        self.app != 0 || !self.game.is_empty()
    }

    /// Place of its part of the list.
    fn group(&self, unread: u16) -> u8 {
        match (self.relation, self.mood) {
            (Relation::Incoming, _) => 0,
            (Relation::Friend, _) if unread > 0 => 1,
            (Relation::Friend, _) if self.plays() => 2,
            (Relation::Friend, Mood::Online) => 3,
            (Relation::Friend, Mood::Away | Mood::Busy | Mood::Snooze) => 4,
            (Relation::Friend, Mood::Offline) => 5,
            (Relation::Outgoing | Relation::None, _) => 6,
        }
    }
}

/// A name in one line that keeps the direction of the text around it. The core has done the same,
/// but this window draws what it gets.
fn one_line(text: &str) -> String {
    let space = |c: char| if c.is_whitespace() { ' ' } else { c };
    let text: String = text.chars().map(space).filter(|&c| harmless(c)).collect();
    match text.chars().any(visible) {
        true => text.trim().to_owned(),
        // As if there were no name. Nobody can hide behind it.
        false => String::new(),
    }
}

/// Not a character that is drawn as nothing. They stay beside others, which can need them.
fn visible(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(c, '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}'
            | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// No control character and no mark that turns the direction of what follows.
pub fn harmless(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// By name, a missing one last.
fn in_order(a: &Friend, b: &Friend) -> std::cmp::Ordering {
    let missing = |friend: &Friend| friend.order.is_empty();
    (missing(a).cmp(&missing(b)))
        .then_with(|| compare_names(&a.order, &b.order))
        .then(a.id.cmp(&b.id))
}

/// Puts a whole list into the order that `People` needs.
pub fn sorted(mut friends: Vec<Friend>) -> Vec<Friend> {
    friends.retain(|friend| friend.relation != Relation::None);
    friends.sort_by(in_order);
    friends
}

/// A row of the list as it stands on the screen.
struct Place {
    id: u32,
    relation: Relation,
    /// Since when this friend stands here.
    since: Instant,
    /// Position in `People::friends`.
    at: usize,
}

/// The friends list. Builds a row only when Slint draws it.
pub struct People {
    /// By name. `None` until the host has sent them.
    friends: RefCell<Option<Vec<Friend>>>,
    /// The core has no list.
    missing: Cell<bool>,
    /// We announce nothing, so Steam does not tell the states of friends.
    blind: Cell<bool>,
    places: RefCell<Vec<Place>>,
    /// `None` until the host has said it.
    unread: RefCell<Option<Vec<(u32, u16)>>>,
    /// What stands in place of the state: a text that was not sent.
    lost_texts: RefCell<Vec<(u32, &'static str)>>,
    /// Outlives a new list and a search that hides it.
    selected: Cell<Option<u32>>,
    pictures: Rc<Covers>,
    games: Rc<Games>,
    notify: ModelNotify,
}

impl People {
    pub fn new(pictures: Rc<Covers>, games: Rc<Games>) -> Self {
        People {
            friends: RefCell::default(),
            missing: Cell::default(),
            blind: Cell::new(true),
            places: RefCell::default(),
            unread: RefCell::default(),
            lost_texts: RefCell::default(),
            selected: Cell::default(),
            pictures,
            games,
            notify: ModelNotify::default(),
        }
    }

    pub fn pictures(&self) -> &Covers {
        &self.pictures
    }

    fn clear(&self) {
        *self.friends.borrow_mut() = None;
        *self.unread.borrow_mut() = None;
        self.lost_texts.borrow_mut().clear();
        self.missing.set(false);
        self.selected.set(None);
        self.pictures.wipe();
    }

    /// `false` if there is no list to put it into.
    fn set_friend(&self, friend: Friend) -> bool {
        let mut friends = self.friends.borrow_mut();
        let Some(friends) = friends.as_mut() else {
            return false;
        };
        friends.retain(|old| old.id != friend.id);
        if friend.relation != Relation::None {
            let at = friends.partition_point(|old| in_order(old, &friend).is_lt());
            friends.insert(at, friend);
        }
        true
    }

    pub fn unread(&self, id: u32) -> Option<u16> {
        let unread = self.unread.borrow();
        let mut counts = unread.as_ref()?.iter();
        Some(
            counts
                .find(|(friend, _)| *friend == id)
                .map_or(0, |of| of.1),
        )
    }

    fn all_unread(&self) -> u32 {
        let unread = self.unread.borrow();
        let counts = unread.iter().flatten();
        counts.map(|(_, count)| u32::from(*count)).sum()
    }

    /// Puts the rows into their order. Rows that stay are not drawn again, except for `changed`.
    /// Returns whether a button may have moved.
    fn arrange(&self, search: &str, changed: Option<u32>) -> bool {
        let new = self.order(search);
        let now = Clock::now();
        let mut old = self.places.borrow_mut();
        let (before, after) = (old.len(), new.len());
        let mut dirty = Vec::new();
        let mut requests = false;
        let mut places = Vec::with_capacity(after);
        for (row, (id, relation, at)) in new.into_iter().enumerate() {
            let same = old
                .get(row)
                .filter(|p| (p.id, p.relation) == (id, relation));
            if same.is_none() || changed == Some(id) {
                dirty.push(row);
            }
            let was = old
                .get(row)
                .map_or(Relation::Friend, |place| place.relation);
            requests |= was != relation;
            places.push(Place {
                id,
                relation,
                since: same.map_or(now, |place| place.since),
                at,
            });
        }
        *old = places;
        drop(old);
        // Slint reads rows while it is told, so everything is in its place by now.
        if after < before {
            self.notify.row_removed(after, before - after);
        }
        for row in dirty.into_iter().filter(|row| *row < before) {
            self.notify.row_changed(row);
        }
        if after > before {
            self.notify.row_added(before, after - before);
        }
        // At its end a shorter list moves down, also the rows that keep their number.
        requests || after < before
    }

    fn order(&self, search: &str) -> Vec<(u32, Relation, usize)> {
        let friends = self.friends.borrow();
        let friends = friends.as_deref().unwrap_or_default();
        let mut query = String::new();
        fold(search, &mut query);
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut rows: Vec<(u8, usize)> = friends
            .iter()
            .enumerate()
            .filter(|(_, friend)| words.iter().all(|word| friend.search.contains(word)))
            .map(|(at, friend)| (friend.group(self.unread(friend.id).unwrap_or(0)), at))
            .collect();
        // Inside of a group they stay in the order of `friends`.
        rows.sort();
        let row = |(_, at): (u8, usize)| (friends[at].id, friends[at].relation, at);
        rows.into_iter().map(row).collect()
    }

    fn row_of(&self, id: u32) -> Option<usize> {
        self.places.borrow().iter().position(|place| place.id == id)
    }

    fn redraw(&self, wanted: impl Fn(&Friend) -> bool) {
        let rows: Vec<usize> = {
            let (friends, places) = (self.friends.borrow(), self.places.borrow());
            let friends = friends.as_deref().unwrap_or_default();
            let rows = places.iter().enumerate();
            rows.filter(|(_, place)| wanted(&friends[place.at]))
                .map(|(row, _)| row)
                .collect()
        };
        for row in rows {
            self.notify.row_changed(row);
        }
    }

    /// Selects a row, unless another friend has stood there a moment before `pressed`.
    fn select(&self, row: usize, pressed: Instant) -> bool {
        let places = self.places.borrow();
        let steady = |place: &&Place| pressed.saturating_duration_since(place.since) >= SETTLE;
        let place = places.get(row).filter(steady);
        if let Some(place) = place {
            self.selected.set(Some(place.id));
        }
        place.is_some()
    }

    /// The selected friend, if the list shows it.
    fn selected(&self) -> Option<(u32, Relation)> {
        let places = self.places.borrow();
        let place = places.iter().find(|p| Some(p.id) == self.selected.get())?;
        Some((place.id, place.relation))
    }

    /// Only these rows can be seen.
    fn scrolled(&self, first: usize, count: usize) {
        let (friends, places) = (self.friends.borrow(), self.places.borrow());
        let friends = friends.as_deref().unwrap_or_default();
        // Slint creates a row a little before it can be seen.
        let rows = places.iter().skip(first.saturating_sub(2)).take(count + 4);
        let wanted: Vec<u32> = rows.map(|p| avatar_id(&friends[p.at].avatar)).collect();
        self.pictures.keep_only(&wanted);
    }

    pub fn games_changed(&self) {
        self.redraw(|friend| friend.app != 0);
    }

    /// The row of a friend, whether the list shows it or not.
    pub fn item(&self, id: u32) -> Option<FriendItem> {
        let friends = self.friends.borrow();
        let friend = friends.as_ref()?.iter().find(|friend| friend.id == id)?;
        Some(self.build(friend))
    }

    fn mood(&self, mood: Mood) -> &'static str {
        text::mood(mood, self.blind.get())
    }

    fn build(&self, friend: &Friend) -> FriendItem {
        let name = friend.shown_name();
        let lost = self.lost_texts.borrow();
        let lost = lost.iter().find(|(id, _)| *id == friend.id);
        let state = match friend.relation {
            Relation::Friend if friend.plays() => {
                let known = self.games.name(friend.app).filter(|_| friend.app != 0);
                text::playing(&known.unwrap_or_else(|| friend.game.clone()))
            }
            Relation::Friend => self.mood(friend.mood).to_owned(),
            relation => text::request(relation).to_owned(),
        };
        let unread = self.unread(friend.id).unwrap_or(0);
        let mut label = match (friend.relation, friend.mood) {
            // Somebody can be busy or away in a game.
            (Relation::Friend, mood) if friend.plays() => {
                let playing = state.replacen("Playing", "playing", 1);
                format!("{name}, {}, {playing}", self.mood(mood).to_lowercase())
            }
            (Relation::Friend, mood) => format!("{name}, {}", self.mood(mood).to_lowercase()),
            _ => format!("{name}. {state}"),
        };
        if unread > 0 {
            label += &format!(", {unread} unread");
        }
        let state = match lost {
            Some((_, lost)) => {
                label += &format!(". {lost}");
                (*lost).to_owned()
            }
            None => state,
        };
        let picture = self.pictures.avatar(&friend.avatar);
        FriendItem {
            font: fonts::family(name).into(),
            state_font: fonts::family(&state).into(),
            letter: first_letter(name).into(),
            name: name.into(),
            state: state.into(),
            label: label.into(),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            unread: unread.into(),
            request: friend.relation != Relation::Friend,
            here: friend.relation == Relation::Friend && friend.mood != Mood::Offline,
        }
    }
}

impl Model for People {
    type Data = FriendItem;

    fn row_count(&self) -> usize {
        self.places.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<FriendItem> {
        let at = self.places.borrow().get(row)?.at;
        let friends = self.friends.borrow();
        Some(self.build(friends.as_ref()?.get(at)?))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// What the window knows besides the rows.
pub struct Doors {
    pub social: Option<Social>,
    /// What the host heard last about the page that is shown.
    looked: Look,
    /// It was told so during this connection.
    told: bool,
    /// The last page that was asked for, and when.
    web: Option<(WebPage, u32, Instant)>,
}

impl Default for Doors {
    fn default() -> Self {
        Doors {
            social: None,
            looked: Look::Nothing,
            told: false,
            web: None,
        }
    }
}

impl App {
    pub fn connect_friends(self: &Rc<Self>) {
        let on = |f: fn(&App)| {
            let app = Rc::downgrade(self);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app);
                }
            }
        };

        let friends = self.window.global::<Friends>();
        friends.on_filter_edited(on(|app| app.arrange(None)));
        let app = Rc::downgrade(self);
        friends.on_clicked(move |row| {
            app.upgrade().is_some_and(|app| {
                let (press, calm) = {
                    let content = app.content.borrow();
                    (content.press(), content.calm())
                };
                let good = calm && app.people.select(row as usize, press);
                app.show_friends();
                good
            })
        });
        let app = Rc::downgrade(self);
        friends.on_select(move |row| {
            if let Some(app) = app.upgrade() {
                // A key, which has no place on the screen.
                app.people.select(row as usize, Clock::now() + SETTLE);
                app.show_friends();
            }
        });
        friends.on_open(on(|app| match app.people.selected() {
            Some((id, Relation::Friend)) if app.reach() == Some(SocialReach::Full) => {
                app.open_chat(id);
            }
            Some((_, Relation::Incoming | Relation::Outgoing)) => {
                app.open_web(WebPage::Requests, 0);
            }
            _ => {}
        }));
        friends.on_open_profile(on(|app| {
            if let Some((id, _)) = app.people.selected() {
                app.open_web(WebPage::Profile, id);
            }
        }));
        friends.on_open_requests(on(|app| app.open_web(WebPage::Requests, 0)));
        friends.on_open_web_chat(on(|app| app.open_web(WebPage::Chat, 0)));
        let app = Rc::downgrade(self);
        friends.on_scrolled(move |first, count| {
            if let Some(app) = app.upgrade() {
                let pictures = app.people.pictures();
                pictures.set_scale(app.window.window().scale_factor());
                let (first, count) = (first.max(0) as usize, count.max(0) as usize);
                app.people.scrolled(first, count);
            }
        });
        let app = Rc::downgrade(self);
        friends.on_choose_state(move |state| {
            // Never `Unset`: that is no choice.
            let state = u8::try_from(state).ok().and_then(Presence::from_u8);
            let state = state.filter(|state| *state != Presence::Unset);
            if let (Some(app), Some(state)) = (app.upgrade(), state) {
                app.link.send(&UiMsg::Own(Own::State(state)));
            }
        });
        let app = Rc::downgrade(self);
        friends.on_choose_notices(move |notify| {
            let notify = u8::try_from(notify).ok().and_then(Notify::from_u8);
            if let (Some(app), Some(notify)) = (app.upgrade(), notify) {
                app.link.send(&UiMsg::Own(Own::Notices(notify)));
            }
        });

        let web = self.window.global::<Web>();
        web.on_store(on(|app| app.open_web(WebPage::Store, 0)));
        web.on_cart(on(|app| app.open_web(WebPage::Cart, 0)));
        web.on_community(on(|app| app.open_web(WebPage::Community, 0)));
        web.on_market(on(|app| app.open_web(WebPage::Market, 0)));
        web.on_workshop(on(|app| app.open_web(WebPage::Workshop, 0)));
        web.on_inventory(on(|app| app.open_web(WebPage::Inventory, 0)));
        web.on_support(on(|app| app.open_web(WebPage::Support, 0)));
        web.on_news_page(on(|app| app.open_web(WebPage::News, 0)));
        web.on_app_store(on(|app| app.open_app_page(WebPage::StoreApp)));
        web.on_app_workshop(on(|app| app.open_app_page(WebPage::Workshop)));
        web.on_to_front(on(|app| {
            app.link.send(&UiMsg::WebFront);
        }));
        let app = Rc::downgrade(self);
        web.on_set_keep(move |keep| {
            if let Some(app) = app.upgrade() {
                app.link.send(&UiMsg::Own(Own::KeepWeb(keep)));
            }
        });
    }

    fn open_app_page(&self, page: WebPage) {
        let app = self.content.borrow().page();
        if let Some(id @ 1..) = app {
            self.open_web(page, id);
        }
    }

    pub fn open_web(&self, page: WebPage, id: u32) {
        let mut doors = self.doors.borrow_mut();
        let now = Clock::now();
        // The second click of a double click would load the page again.
        let twice = doors.web.is_some_and(|(last, of, at)| {
            (last, of) == (page, id) && now.saturating_duration_since(at) < SETTLE
        });
        if !twice {
            doors.web = Some((page, id, now));
            self.link.send(&UiMsg::Web { page, id });
        }
        let paying = doors.social.is_some_and(|s| s.web == WebState::Payment);
        drop(doors);
        if paying {
            // The host only brings that page to the front.
            self.state.borrow_mut().set_paying(true);
            self.refresh();
        }
    }

    pub fn web_state(&self) -> WebState {
        let social = self.doors.borrow().social;
        social.map_or(WebState::Closed, |social| social.web)
    }

    pub fn reach(&self) -> Option<SocialReach> {
        self.doors.borrow().social.map(|social| social.reach)
    }

    // ---- what the host sends ----

    pub fn set_social(&self, social: Social) {
        self.doors.borrow_mut().social = Some(social);
        // Only here: until the host answers, the switch shows what was clicked.
        self.window.global::<Web>().set_keep(social.keep);
        let blind = matches!(social.shown, Shown::Nothing | Shown::Offline);
        if self.people.blind.replace(blind) != blind {
            self.people.redraw(|friend| friend.mood == Mood::Offline);
            self.show_chat_head();
        }
        self.show_friends();
        let unset = social.can & MAY_ANNOUNCE != 0 && social.own == Presence::Unset;
        let asks = self.state.borrow_mut().set_unset(unset);
        if asks {
            self.refresh();
        }
        if social.web != WebState::Payment && self.state.borrow_mut().set_paying(false) {
            self.refresh();
        }
    }

    /// `None`: the core has no list.
    pub fn set_friends(&self, friends: Option<Vec<Friend>>) {
        self.people.missing.set(friends.is_none());
        let rows = self.people.row_count();
        *self.people.friends.borrow_mut() = friends;
        self.arrange(None);
        // Rows that stand where they stood can have a new state.
        if rows > 0 {
            self.people.redraw(|_| true);
        }
    }

    pub fn set_friend(&self, friend: Friend) {
        let id = friend.id;
        if self.people.set_friend(friend) {
            self.arrange(Some(id));
        }
    }

    pub fn set_unread(&self, unread: Vec<(u32, u16)>) {
        let old = self.people.unread.replace(Some(unread));
        self.arrange(None);
        self.people.redraw(|friend| {
            let before = old.iter().flatten().find(|(id, _)| *id == friend.id);
            before.map_or(0, |of| of.1) != self.people.unread(friend.id).unwrap_or(0)
        });
        self.chat_counted(old.as_deref());
    }

    /// The host wants a page to be open: the user has clicked on a notice, or in the web window.
    pub fn show_what(&self, show: Show) {
        let main = self.window.global::<Main>();
        match show {
            Show::Friends => {
                self.close_chat();
                main.set_tab(Tab::Friends);
            }
            Show::Chat(friend) => {
                main.set_tab(Tab::Friends);
                self.open_chat(friend);
            }
            Show::Game(app) => {
                self.state.borrow_mut().decide_later();
                main.set_tab(Tab::Games);
                self.open_game(app);
            }
            Show::Downloads => main.set_tab(Tab::Downloads),
            Show::Games => main.set_tab(Tab::Games),
        }
        self.window.window().set_minimized(false);
        self.refresh();
    }

    pub fn picture_done(&self, id: u32) {
        self.people.redraw(|friend| avatar_id(&friend.avatar) == id);
        self.show_chat_head();
    }

    /// Nothing of this user may be left. What the host says about the web window stays.
    pub fn friends_ended(&self) {
        self.people.clear();
        self.chat_ended();
        {
            let mut doors = self.doors.borrow_mut();
            doors.told = false;
            // It can hold the number of a friend.
            doors.web = None;
        }
        let friends = self.window.global::<Friends>();
        friends.set_search("".into());
        friends.set_scroll_y(0.0);
        self.arrange(None);
    }

    pub fn set_lost_texts(&self, lost: Vec<(u32, &'static str)>) {
        let old = self.people.lost_texts.replace(lost);
        let of = |list: &[(u32, &'static str)], id| list.iter().find(|l| l.0 == id).map(|l| l.1);
        self.people
            .redraw(|f| of(&old, f.id) != of(&self.people.lost_texts.borrow(), f.id));
    }

    // ---- what the window shows ----

    fn arrange(&self, changed: Option<u32>) {
        let search = self.window.global::<Friends>().get_search();
        if self.people.arrange(&search, changed) {
            self.content.borrow_mut().moved_now();
        }
        self.show_friends();
    }

    pub fn show_friends(&self) {
        let friends = self.window.global::<Friends>();
        let social = self.doors.borrow().social;
        let shown = social.unwrap_or(Social::START);

        let own = match social {
            Some(social) => text::own_state(&social),
            None => "",
        };
        let can_choose = shown.can & MAY_ANNOUNCE != 0;
        let reach = social.map_or("", |social| text::social_reach(social.reach));
        if (friends.get_own() != own)
            || friends.get_can_choose() != can_choose
            || friends.get_reach() != reach
        {
            self.content.borrow_mut().moved_now();
        }
        friends.set_own(own.into());
        friends.set_can_choose(can_choose);
        friends.set_state(shown.own as i32);
        friends.set_reach(reach.into());
        friends.set_notices(shown.notify as i32);
        friends.set_can_list(shown.reach != SocialReach::None);

        let selected = self.people.selected();
        let row = selected.and_then(|(id, _)| self.people.row_of(id));
        friends.set_current(row.map_or(-1, |row| row as i32));
        let is_friend = matches!(selected, Some((_, Relation::Friend)));
        friends.set_can_chat(is_friend && shown.reach == SocialReach::Full);
        let count = self.people.friends.borrow().as_ref().map(Vec::len);
        friends.set_empty_text(match (self.people.row_count(), count) {
            (1.., _) => "".into(),
            _ if shown.reach == SocialReach::None => "".into(),
            (_, None) if self.people.missing.get() => text::NO_FRIENDS_LIST.into(),
            (_, None) => text::READING_FRIENDS.into(),
            (_, Some(0)) => text::NO_FRIENDS.into(),
            (_, Some(_)) => text::NO_FRIEND_MATCH.into(),
        });
        friends.set_unread(match self.people.all_unread() {
            0 => "".into(),
            unread @ ..=999 => format!("{unread}").into(),
            _ => "999+".into(),
        });

        let web = self.window.global::<Web>();
        web.set_status(text::web(shown.web, shown.web_why).into());
        web.set_failed(shown.web == WebState::Failed);
        web.set_can_front(shown.web == WebState::Open);
        web.set_news(shown.news);
        self.show_chat();
    }

    /// Tells the host which page about friends is shown, if it does not know it yet.
    pub fn refresh_look(&self) {
        let main = self.window.global::<Main>();
        let (online, signed_in) = {
            let state = self.state.borrow();
            (state.listening() && state.online(), state.signed_in())
        };
        let mut doors = self.doors.borrow_mut();
        if !online {
            // It hears it again after the next `In`.
            if std::mem::take(&mut doors.told) {
                self.chat_cut_off();
            }
            return;
        }
        let look = match self.chat_friend() {
            _ if main.get_tab() != Tab::Friends || !signed_in => Look::Nothing,
            Some(friend) => Look::Chat(friend),
            None => Look::Friends,
        };
        let known = look == doors.looked && (doors.told || look == Look::Nothing);
        doors.told = true;
        doors.looked = look;
        drop(doors);
        if !known {
            if let Look::Chat(_) = look {
                self.chat_loads();
            }
            self.link.send(&UiMsg::Look(look));
        }
    }

    /// The tab Friends is shown, and a user is signed in.
    pub fn sees_friends(&self) -> bool {
        self.window.global::<Main>().get_tab() == Tab::Friends && self.state.borrow().signed_in()
    }
}
