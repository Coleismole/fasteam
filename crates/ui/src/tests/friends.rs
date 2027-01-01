//! The tabs Friends and Store and the chat. The host and all people are made up here.

use fasteam_ipc::{
    FriendRow, Line as ChatLine, LineKind as Written, LinkState, Look, Mood, Notify, Own,
    Page as WebPage, Presence, Relation, SayWhy, Show, Shown, Social, SocialReach, WebState,
    WebWhy, CHAT_COMPLETE, CHAT_FAILED, CHAT_OLDER, CHAT_RESET, MAY_ANNOUNCE, MAY_SAY,
};
use slint::platform::InternalEvent;
use slint::LogicalPosition;

use super::*;
use crate::friends::{sorted, Friend};

const ONLINE: Social = Social {
    reach: SocialReach::Full,
    can: MAY_ANNOUNCE | MAY_SAY,
    own: Presence::Online,
    shown: Shown::Online,
    link: LinkState::Ready,
    ..Social::START
};
const LONG: &str = "An Endless Made-up Name That Goes On and On Until It Has Reached the Last of \
                    the One Hundred Twenty Eight Bytes It May Have";

fn friend(id: u32, name: &str) -> FriendRow<'_> {
    FriendRow {
        id,
        relation: Relation::Friend,
        mood: Mood::Online,
        app: 0,
        avatar: std::array::from_fn(|n| (id as u8).wrapping_mul(37).wrapping_add(n as u8 * 11) | 1),
        name,
        nick: "",
        game: "",
    }
}

fn line(time: u32, from_me: bool, text: &str) -> ChatLine {
    ChatLine {
        time,
        ordinal: 0,
        from_me,
        kind: Written::Text,
        goes_on: false,
        text: Secret::from_vec(text.as_bytes().to_vec()),
    }
}

fn now() -> u32 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.unwrap().as_secs() as u32
}

/// One row for everything that can look different.
fn all_kinds() -> Vec<FriendRow<'static>> {
    let plain = |id, name, mood| FriendRow {
        mood,
        ..friend(id, name)
    };
    vec![
        FriendRow {
            relation: Relation::Incoming,
            mood: Mood::Offline,
            ..friend(1, "Quiet Heron")
        },
        FriendRow {
            app: 1,
            ..friend(2, "Marble Fox")
        },
        FriendRow {
            app: 990_001,
            game: "Lantern Harbour: The Long Winter, Director's Edition",
            mood: Mood::Away,
            ..friend(3, LONG)
        },
        FriendRow {
            game: "A game from elsewhere",
            nick: "Tea",
            ..friend(4, "Copper Teapot")
        },
        FriendRow {
            app: 990_002,
            ..friend(5, "Tin Whistle")
        },
        plain(6, "\u{98a8}\u{306e}\u{65c5}\u{4eba}", Mood::Online),
        plain(
            7,
            "\u{bc14}\u{b78c}\u{c758} \u{c5ec}\u{d589}\u{c790}",
            Mood::Busy,
        ),
        plain(8, "\u{98ce}\u{4e4b}\u{65c5}\u{4eba}", Mood::Away),
        plain(
            9,
            "\u{41f}\u{440}\u{438}\u{43c}\u{435}\u{440}",
            Mood::Snooze,
        ),
        FriendRow {
            avatar: [0; 20],
            ..plain(10, "", Mood::Offline)
        },
        plain(11, "\u{1f98a} Paper Kite \u{1f3ae}", Mood::Offline),
        plain(12, "Sleepy Badger", Mood::Offline),
        plain(
            13,
            "\u{645}\u{62b}\u{627}\u{644} \u{202e}abc",
            Mood::Offline,
        ),
        FriendRow {
            relation: Relation::Outgoing,
            ..plain(14, "Velvet Comet", Mood::Offline)
        },
    ]
}

impl Test {
    fn social(&self, social: Social) {
        self.event(Event::Social(social));
    }

    fn people(&self, rows: &[FriendRow]) {
        let friends = rows.iter().map(Friend::new).collect();
        self.event(Event::Friends(Some(sorted(friends))));
    }

    fn person(&self, row: &FriendRow) {
        self.event(Event::Friend(Friend::new(row)));
    }

    fn unread(&self, counts: &[(u32, u16)]) {
        self.event(Event::Unread(counts.to_vec()));
    }

    fn chat(&self, friend: u32, flags: u8, lines: Vec<ChatLine>) {
        self.event(Event::Chat {
            friend,
            flags,
            lines,
        });
    }

    fn said(&self, request: u32, friend: u32, why: SayWhy) {
        self.event(Event::Said {
            request,
            friend,
            why,
            code: if why == SayWhy::Failed { 2 } else { 0 },
        });
    }

    fn load_pictures(&self) {
        while let Ok(done) = self.avatars.recv_timeout(Duration::from_millis(300)) {
            let id = done.id;
            self.app.people.pictures().finished(done);
            self.app.picture_done(id);
        }
        self.settle();
    }

    fn names(&self) -> Vec<String> {
        let people = &self.app.people;
        (0..people.row_count())
            .map(|row| people.row_data(row).unwrap().name.into())
            .collect()
    }

    fn lines(&self) -> Vec<String> {
        let lines = &self.app.lines;
        let row = |row| lines.row_data(row).unwrap();
        (0..lines.row_count())
            .map(row)
            .map(|row| match row.state.as_str() {
                "" => row.text.into(),
                state => format!("{} | {state}", row.text),
            })
            .collect()
    }

    fn chat_open(&self) -> bool {
        self.app.window.global::<Chat>().get_pages().row_count() == 1
    }

    fn field(&self) -> SharedString {
        self.app.window.global::<Chat>().get_text()
    }

    /// The texts that were sent since the last call. Everything else is dropped.
    fn texts(&self) -> Vec<(u32, u32, String)> {
        let sent = self.sent().into_iter().filter_map(|msg| match msg {
            UiMsg::Say {
                request,
                friend,
                text,
            } => {
                let text = String::from_utf8(text.as_bytes().to_vec()).unwrap();
                Some((request, friend, text))
            }
            _ => None,
        });
        sent.collect()
    }

    fn row(&self, index: usize) -> ElementHandle {
        let items = self.with_role(AccessibleRole::ListItem);
        let found = items
            .into_iter()
            .find(|i| i.accessible_item_index() == Some(index));
        found.unwrap()
    }

    fn mouse(&self, at: LogicalPosition, button: PointerEventButton, down: bool) {
        self.screen.dispatch_event(match down {
            true => WindowEvent::PointerPressed {
                position: at,
                button,
            },
            false => WindowEvent::PointerReleased {
                position: at,
                button,
            },
        });
    }

    /// The input method shows `text`, or hands it over as the result.
    #[allow(clippy::missing_transmute_annotations)] // The type has no name here.
    fn compose(&self, text: &str, result: bool) {
        let mut event = default_of(InternalEvent::Key);
        // SAFETY: the type is a `repr(u8)` enum of the pinned Slint version, in which 2 and 3 are
        // `UpdateComposition` and `CommitComposition`. It has no public name.
        event.event_type = unsafe { std::mem::transmute::<u8, _>(if result { 3 } else { 2 }) };
        match result {
            true => event.key_event.text = text.into(),
            false => event.preedit_text = text.into(),
        }
        self.screen.dispatch_event(WindowEvent::internal(event));
    }

    fn has_label(&self, role: AccessibleRole, label: &str) -> bool {
        self.find(role, label).is_some()
    }
}

/// For a type that cannot be named here.
fn default_of<T: Default, R>(_: impl Fn(T) -> R) -> T {
    T::default()
}

/// A signed-in window with a game, on the tab Friends.
fn start(name: &str) -> Test {
    let test = Test::new(name);
    test.library(variety());
    test.social(ONLINE);
    test.unread(&[]);
    test.control("2");
    test.sent();
    test
}

/// The same with an open chat with `Marble Fox`, whose messages are there.
fn chatting(name: &str) -> Test {
    let test = start(name);
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    test.chat(
        2,
        CHAT_RESET | CHAT_COMPLETE,
        vec![line(1_000, false, "hello"), line(1_060, true, "hi there")],
    );
    test.sent();
    test
}

// ---- pictures, in the order of `views` ----

pub fn reading(t: &Test) {
    t.event(Event::Downloads(downloads::no_job()));
    t.event(Event::Social(ONLINE));
    t.control("2");
}

pub fn first_choice(t: &Test) {
    t.social(Social {
        own: Presence::Unset,
        shown: Shown::Nothing,
        ..ONLINE
    });
    let hidden: Vec<_> = all_kinds()
        .into_iter()
        .map(|row| FriendRow {
            mood: Mood::Offline,
            app: 0,
            game: "",
            ..row
        })
        .collect();
    t.people(&hidden);
    t.load_pictures();
}

pub fn many_states(t: &Test) {
    t.social(ONLINE);
    t.people(&all_kinds());
    t.unread(&[(2, 3), (12, 120)]);
    t.press(Key::DownArrow);
    t.press(Key::DownArrow);
    t.load_pictures();
}

pub fn open_menu(t: &Test) {
    let row = t.row(1);
    let at = row.absolute_position();
    let at = LogicalPosition::new(at.x + 100.0, at.y + 20.0);
    t.mouse(at, PointerEventButton::Right, true);
    t.mouse(at, PointerEventButton::Right, false);
}

pub fn open_own_menu(t: &Test) {
    t.press(Key::Escape);
    let own = t.find(AccessibleRole::Combobox, "How your friends see you");
    t.click(&own.unwrap());
}

pub fn end_of_list(t: &Test) {
    t.press(Key::Escape);
    let friends = t.app.window.global::<Friends>();
    let row = t.app.people.row_count() as i32 - 1;
    friends.invoke_select(row);
    // The page is made again, as after a chat.
    t.control("6");
    t.control("2");
    t.social(Social {
        own: Presence::Online,
        shown: Shown::Snooze,
        notify: Notify::Name,
        ..ONLINE
    });
    t.load_pictures();
}

pub fn read_only(t: &Test) {
    t.press(Key::Home);
    t.social(Social {
        reach: SocialReach::Read,
        can: 0,
        ..Social::START
    });
}

pub fn no_reach(t: &Test) {
    t.social(Social {
        reach: SocialReach::None,
        ..Social::START
    });
    t.people(&[]);
}

pub fn no_list(t: &Test) {
    t.social(Social {
        shown: Shown::Invisible,
        own: Presence::Invisible,
        ..ONLINE
    });
    t.event(Event::Friends(None));
}

pub fn chat_loading(t: &Test) {
    t.social(ONLINE);
    t.people(&all_kinds());
    t.unread(&[]);
    t.event(Event::Show(Show::Chat(2)));
}

fn conversation() -> Vec<ChatLine> {
    let now = now();
    let day = 86_400;
    let mut lines = vec![
        line(now - 3 * day, false, "Did you see the new harbour level?"),
        line(now - 3 * day + 60, true, "Not yet. Tonight?"),
        line(now - day, false, "\u{6628}\u{65e5}\u{306f}\u{697d}\u{3057}\u{304b}\u{3063}\u{305f}\u{ff01}\u{307e}\u{305f}\u{904a}\u{307c}\u{3046}\u{3002}"),
        line(now - day + 30, true, "\u{b0b4}\u{c77c} \u{b610} \u{d574}\u{c694} \u{1f44b}"),
        line(now - day + 60, false, "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}! \u{647}\u{630}\u{627} \u{646}\u{635}"),
        line(now - 900, false, &"This one is long, because somebody had a lot to say about it. ".repeat(9)),
        line(now - 840, true, &"SoIsThisOneButWithoutAnySpaces".repeat(9)),
        line(now - 700, true, "One\nTwo\nThree"),
        line(now - 600, false, "https://example.com/a-link-is-plain-text"),
        line(now - 60, false, "See you there."),
    ];
    lines.push(ChatLine {
        kind: Written::Invite,
        ..line(now - 30, false, "")
    });
    lines
}

pub fn chat_long(t: &Test) {
    t.chat(2, CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE, conversation());
    t.load_pictures();
}

pub fn chat_top(t: &Test) {
    (0..9).for_each(|_| t.press(Key::PageUp));
}

pub fn chat_field(t: &Test) {
    (0..9).for_each(|_| t.press(Key::PageDown));
    *t.clipboard.borrow_mut() = Some("Several lines\r\nare fine. ".repeat(76));
    t.control("v");
}

pub fn chat_sending(t: &Test) {
    let chat = t.app.window.global::<Chat>();
    chat.set_text("Around eight?".into());
    t.press(Key::Return);
}

pub fn chat_refused(t: &Test) {
    let sent = t.texts();
    t.said(sent[0].0, 2, SayWhy::Unknown);
    for (text, why) in [
        ("Hello?", SayWhy::Failed),
        ("Hm.", SayWhy::Limited),
        ("Ah.", SayWhy::TooFast),
        ("Bye.", SayWhy::NotFriend),
        ("Well.", SayWhy::SignedOut),
    ] {
        t.write(text);
        t.press(Key::Return);
        let sent = t.texts();
        t.said(sent[0].0, 2, why);
    }
}

pub fn chat_too_long(t: &Test) {
    t.write("This stays.");
    *t.clipboard.borrow_mut() = Some("x".repeat(2_000));
    t.control("v");
}

pub fn chat_no_choice(t: &Test) {
    t.social(Social {
        own: Presence::Offline,
        shown: Shown::Nothing,
        ..ONLINE
    });
}

pub fn chat_off(t: &Test) {
    t.social(Social { can: 0, ..ONLINE });
}

pub fn chat_failed(t: &Test) {
    t.social(ONLINE);
    t.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    t.event(Event::Show(Show::Chat(12)));
    t.chat(12, CHAT_RESET | CHAT_FAILED, Vec::new());
}

/// A message that was pushed stands beside the failure.
pub fn chat_retry(t: &Test) {
    t.chat(12, 0, vec![line(now() - 60, false, "Are you there?")]);
}

pub fn store_closed(t: &Test) {
    t.press(Key::Escape);
    t.control("4");
    t.social(Social {
        news: true,
        ..ONLINE
    });
}

pub fn store_open(t: &Test) {
    t.social(Social {
        web: WebState::Open,
        keep: true,
        ..ONLINE
    });
}

pub fn store_ask(t: &Test) {
    let keep = t.find(AccessibleRole::Switch, "Stay signed in on these pages");
    t.click(&keep.unwrap());
}

pub fn store_payment(t: &Test) {
    t.press(Key::Return);
    t.social(Social {
        web: WebState::Payment,
        ..ONLINE
    });
}

pub fn store_paying(t: &Test) {
    t.click(&t.button("Community"));
}

fn failed(t: &Test, web_why: WebWhy) {
    t.social(Social {
        web: WebState::Failed,
        web_why,
        ..ONLINE
    });
}

pub fn store_no_runtime(t: &Test) {
    failed(t, WebWhy::NoRuntime);
}

pub fn store_disk(t: &Test) {
    failed(t, WebWhy::Disk);
}

pub fn store_denied(t: &Test) {
    t.event(Event::Denied(Denial::Payment));
    assert!(t.has_text("A payment page is open. Finish or close it first."));
}

// ---- the list ----

#[test]
fn the_list_has_its_order() {
    let test = start("friends-order");
    test.people(&all_kinds());
    let arab = "\u{645}\u{62b}\u{627}\u{644} abc";
    let want = [
        "Quiet Heron",
        LONG,
        "Marble Fox",
        "Tea",
        "Tin Whistle",
        "\u{98a8}\u{306e}\u{65c5}\u{4eba}",
        "\u{41f}\u{440}\u{438}\u{43c}\u{435}\u{440}",
        "\u{bc14}\u{b78c}\u{c758} \u{c5ec}\u{d589}\u{c790}",
        "\u{98ce}\u{4e4b}\u{65c5}\u{4eba}",
        "\u{1f98a} Paper Kite \u{1f3ae}",
        "Sleepy Badger",
        arab,
        "Unknown",
        "Velvet Comet",
    ];
    assert_eq!(test.names(), want);
    let state = |row| -> String { test.app.people.row_data(row).unwrap().state.into() };
    assert_eq!(state(0), text::request(Relation::Incoming));
    assert_eq!(
        state(1),
        "Playing Lantern Harbour: The Long Winter, Director's Edition"
    );
    // The name of the game comes from the library of this window first.
    assert_eq!(state(2), "Playing Amber Orchard");
    assert_eq!(state(3), "Playing A game from elsewhere");
    assert_eq!(state(4), "Playing a game");
    assert_eq!(state(5), "Online");

    // Unread messages come before those who play.
    test.unread(&[(12, 2), (10, 1)]);
    assert_eq!(
        test.names()[..4],
        ["Quiet Heron", "Sleepy Badger", "Unknown", LONG]
    );
    assert!(test.has_label(AccessibleRole::ListItem, "Sleepy Badger, offline, 2 unread"));
    assert!(test.has_label(
        AccessibleRole::ListItem,
        "Marble Fox, online, playing Amber Orchard"
    ));
    assert!(test.has_label(AccessibleRole::Tab, "Friends (3)"));
    test.unread(&[]);
    assert!(test.has_label(AccessibleRole::Tab, "Friends"));

    // One row takes the place of the old one, and `None` takes it away.
    test.person(&FriendRow {
        mood: Mood::Away,
        ..friend(2, "Marble Fox")
    });
    assert_eq!(state(5), "Away");
    assert_eq!(test.names()[5], "Marble Fox");
    test.person(&FriendRow {
        relation: Relation::None,
        ..friend(2, "")
    });
    assert_eq!(test.names().len(), 13);

    // Name and nickname can be searched, and the search does not see accents.
    test.control("f");
    test.write("t\u{e9}a");
    assert_eq!(test.names(), ["Tea"]);
    test.write(" zz");
    assert!(test.names().is_empty());
    assert!(test.has_text(text::NO_FRIEND_MATCH));
}

#[test]
fn empty_lists_say_why() {
    let test = start("friends-empty");
    assert!(test.has_text(text::READING_FRIENDS));
    test.event(Event::Friends(None));
    assert!(test.has_text("Steam has not loaded your friends list yet."));
    test.people(&[]);
    assert!(test.has_text("No friends yet."));
    test.social(Social {
        reach: SocialReach::None,
        ..Social::START
    });
    assert!(test.has_text("The friends list cannot be read with this Steam version."));
    assert!(!test.has_text("No friends yet."));
    // The web chat is still a way.
    test.click(&test.button("Open Steam's web chat"));
    let web = UiMsg::Web {
        page: WebPage::Chat,
        id: 0,
    };
    assert!(test.sent() == [web]);
}

#[test]
fn the_selection_stays_with_its_friend() {
    let test = start("friends-selection");
    let names: Vec<String> = (1..=60).map(|n| format!("Friend {n:02}")).collect();
    let mut rows: Vec<FriendRow> = (1..).zip(&names).map(|(id, n)| friend(id, n)).collect();
    test.people(&rows);
    let current = || {
        let row = test.app.window.global::<Friends>().get_current();
        (row >= 0).then(|| test.names()[row as usize].clone())
    };
    for _ in 0..5 {
        test.press(Key::DownArrow);
    }
    assert_eq!(current().as_deref(), Some("Friend 05"));
    // Others go away, and it moves up.
    for row in &mut rows[..3] {
        row.mood = Mood::Offline;
        test.person(row);
    }
    assert_eq!(current().as_deref(), Some("Friend 05"));
    assert_eq!(test.app.window.global::<Friends>().get_current(), 1);
    test.people(&rows);
    assert_eq!(current().as_deref(), Some("Friend 05"));

    // Far down, into a chat and back again: the same row in sight.
    test.press(Key::End);
    let last = current();
    test.press(Key::Return);
    assert!(test.chat_open());
    test.press(Key::Escape);
    assert!(!test.chat_open());
    assert_eq!(current(), last);
    let selected = |i: &ElementHandle| i.accessible_item_selected() == Some(true);
    let items = test.with_role(AccessibleRole::ListItem);
    assert!(items.iter().any(selected), "not in sight");
    assert!(items.len() < 20, "{} rows exist", items.len());
}

#[test]
fn a_click_never_hits_who_has_just_come() {
    let test = start("friends-aim");
    test.people(&[friend(1, "Ada"), friend(2, "Bea"), friend(3, "Cleo")]);
    let current = || test.app.window.global::<Friends>().get_current();
    let at = |row: usize| {
        let at = test.row(row).absolute_position();
        LogicalPosition::new(at.x + 120.0, at.y + 20.0)
    };
    test.click(&test.row(1));
    assert_eq!(current(), 1);

    test.hurry.set(true);
    // Bea leaves, and Cleo stands where the user wants to click.
    test.person(&FriendRow {
        mood: Mood::Offline,
        ..friend(2, "Bea")
    });
    assert_eq!(test.names(), ["Ada", "Cleo", "Bea"]);
    let place = at(1);
    for _ in 0..2 {
        test.mouse(place, PointerEventButton::Left, true);
        test.mouse(place, PointerEventButton::Left, false);
        test.settle();
    }
    assert_eq!(current(), 2, "still Bea");
    assert!(!test.chat_open());
    // Nobody has moved in the first row.
    test.click(&test.row(0));
    assert_eq!(current(), 0);
    test.hurry.set(false);
    test.settle();
    test.click(&test.row(1));
    assert_eq!(current(), 1);

    // The button is down when the rows change.
    let place = at(2);
    test.mouse(place, PointerEventButton::Left, true);
    test.person(&friend(4, "Aaron"));
    test.mouse(place, PointerEventButton::Left, false);
    test.settle();
    assert_eq!(test.names(), ["Aaron", "Ada", "Cleo", "Bea"]);
    assert_eq!(current(), 2, "still Cleo");
}

#[test]
fn a_click_at_the_end_of_a_shorter_list_hits_nobody_else() {
    let test = start("friends-aim-end");
    let names: Vec<String> = (1..=60).map(|n| format!("Friend {n:02}")).collect();
    let rows: Vec<FriendRow> = (1..).zip(&names).map(|(id, n)| friend(id, n)).collect();
    test.people(&rows);
    test.press(Key::End);
    let current = || test.app.window.global::<Friends>().get_current();
    let row = test.row(56).absolute_position();
    let place = LogicalPosition::new(row.x + 120.0, row.y + 20.0);
    test.hurry.set(true);
    // The last one goes, and all others move down by a row.
    test.person(&FriendRow {
        relation: Relation::None,
        ..rows[59]
    });
    for _ in 0..2 {
        test.mouse(place, PointerEventButton::Left, true);
        test.mouse(place, PointerEventButton::Left, false);
        test.settle();
    }
    assert_eq!(current(), -1);
    assert!(!test.chat_open());
}

#[test]
fn a_screen_reader_does_not_open_who_has_just_come() {
    let test = start("friends-aim-reader");
    test.people(&[friend(1, "Ada"), friend(2, "Bea")]);
    // A click long ago.
    test.click(&test.row(1));
    test.person(&friend(3, "Aaron"));
    test.hurry.set(true);
    test.person(&friend(4, "Aaa"));
    test.row(0).invoke_accessible_default_action();
    test.settle();
    assert!(!test.chat_open());
    test.hurry.set(false);
    test.settle();
    test.row(0).invoke_accessible_default_action();
    test.settle();
    assert_eq!(test.app.chat_friend(), Some(4));
}

#[test]
fn ways_into_a_chat_and_out() {
    let test = start("friends-open");
    test.people(&all_kinds());
    test.settle();
    assert!(!test.enabled_button("Chat"), "nobody is selected");
    let look = |look| [UiMsg::Look(look)];
    // Enter.
    (0..3).for_each(|_| test.press(Key::DownArrow));
    assert!(test.sent().is_empty());
    test.press(Key::Return);
    assert!(test.sent() == look(Look::Chat(2)));
    test.click(&test.button("Back"));
    assert!(test.sent() == look(Look::Friends));
    // The button.
    test.click(&test.button("Chat"));
    assert!(test.sent() == look(Look::Chat(2)));
    test.press(Key::Escape);
    test.sent();
    // A double click.
    let row = test.row(3);
    row.mock_single_click(PointerEventButton::Left);
    assert!(!test.chat_open());
    row.mock_single_click(PointerEventButton::Left);
    test.settle();
    assert!(test.sent() == look(Look::Chat(4)));
    // Another tab and back.
    test.control("6");
    assert!(test.sent() == look(Look::Nothing));
    test.control("2");
    assert!(test.sent() == look(Look::Chat(4)));
    test.press(Key::Escape);
    test.sent();

    // Somebody who is no friend yet has a page, but no chat.
    test.press(Key::Home);
    assert!(!test.enabled_button("Chat"));
    let requests = || UiMsg::Web {
        page: WebPage::Requests,
        id: 0,
    };
    test.press(Key::Return);
    assert!(!test.chat_open());
    assert!(test.sent() == [requests()]);
    test.settle();
    test.click(&test.button("Open in web view"));
    assert!(test.sent() == [requests()]);
}

impl Test {
    fn enabled_button(&self, label: &str) -> bool {
        self.button(label).accessible_enabled() == Some(true)
    }
}

#[test]
fn the_menu_of_a_row() {
    let test = start("friends-row-menu");
    test.people(&all_kinds());
    test.settle();
    let open = |row: usize| {
        let at = test.row(row).absolute_position();
        let at = LogicalPosition::new(at.x + 60.0, at.y + 20.0);
        test.mouse(at, PointerEventButton::Right, true);
        test.mouse(at, PointerEventButton::Right, false);
        test.settle();
    };
    open(2);
    // It stays with the friend, even if the row goes elsewhere while it is open.
    test.unread(&[(12, 1)]);
    test.press(Key::DownArrow);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    let profile = UiMsg::Web {
        page: WebPage::Profile,
        id: 2,
    };
    assert!(test.sent() == [profile]);
    // With the keyboard.
    test.press(Key::Menu);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::Look(Look::Chat(2))]);
}

#[test]
fn a_name_that_nobody_can_see_is_missing() {
    let test = start("friends-invisible");
    let names = [
        "\u{200b}",
        "\u{3164}",
        "\u{2800}",
        "\u{feff}\u{200d}",
        "\u{ad} \u{e0020}",
    ];
    let mut rows: Vec<FriendRow> = (1..).zip(names).map(|(id, n)| friend(id, n)).collect();
    rows.push(FriendRow {
        nick: "\u{200b}",
        ..friend(9, "a\u{200d}b")
    });
    test.people(&rows);
    let mut want = vec!["a\u{200d}b"];
    want.extend([text::UNKNOWN; 5]);
    assert_eq!(test.names(), want);
}

#[test]
fn hostile_names_stay_in_their_row() {
    let test = start("friends-hostile");
    let names = [
        "\u{202e}drow\u{202c} \u{2066}a\u{2069}\u{200f}",
        "one\r\ntwo\nthree\u{2028}four\u{85}five",
        "\t \u{200e}",
        "Z\u{334}\u{321}\u{35a}\u{324}\u{35f}\u{353}\u{31e}\u{30d}\u{34b}\u{300}\u{343}algo\u{0}\u{7f}",
        "\u{fdfd}\u{fdfd}\u{fdfd}\u{fdfd}\u{fdfd}\u{fdfd}\u{fdfd}\u{fdfd}",
    ];
    let mut rows: Vec<FriendRow> = (1..).zip(names).map(|(id, n)| friend(id, n)).collect();
    for row in &mut rows {
        row.game = row.name;
    }
    test.people(&rows);
    test.unread(&[(1, 999)]);
    assert_eq!(test.names()[0], "drow a");
    assert!(test
        .names()
        .contains(&"one  two three four five".to_owned()));
    assert!(test.names().contains(&text::UNKNOWN.to_owned()));
    for item in test.with_role(AccessibleRole::ListItem) {
        assert_eq!(item.size().height, 48.0);
        let label = item.accessible_label().unwrap();
        assert!(label.chars().all(crate::friends::harmless), "{label}");
    }
    test.shot("friends-hostile");
}

#[test]
fn few_friends_exist_as_rows() {
    let test = start("friends-many");
    let names: Vec<String> = (0..2_500).map(|n| format!("Somebody {n}")).collect();
    let rows: Vec<FriendRow> = (1..).zip(&names).map(|(id, n)| friend(id, n)).collect();
    test.people(&rows);
    for key in [Key::Home, Key::PageDown, Key::End, Key::PageUp] {
        test.press(key);
        let count = test.with_role(AccessibleRole::ListItem).len();
        assert!((5..=20).contains(&count), "{count} rows");
    }
}

// ---- the own state ----

#[test]
fn no_state_is_chosen_for_the_user() {
    let test = start("friends-unset");
    test.social(Social {
        own: Presence::Unset,
        shown: Shown::Nothing,
        ..ONLINE
    });
    assert!(test.has_text("fasteam shows nothing about you. Choose how your friends see you."));
    assert!(!test.has_label(AccessibleRole::Combobox, "How your friends see you"));
    // Whatever key comes first, it is none for a state.
    for key in [Key::Return, Key::Space, Key::DownArrow, Key::UpArrow] {
        test.press(key);
    }
    test.press(Key::Escape);
    assert!(test.sent().is_empty());
    for (label, state) in [
        ("Online", Presence::Online),
        ("Invisible", Presence::Invisible),
        ("Offline", Presence::Offline),
    ] {
        let button = test.button(label);
        assert_ne!(button.accessible_checked(), Some(true));
        test.click(&button);
        assert!(test.sent() == [UiMsg::Own(Own::State(state))]);
    }
}

#[test]
fn a_state_changes_only_by_a_choice() {
    let test = start("friends-state");
    let own = || {
        test.find(AccessibleRole::Combobox, "How your friends see you")
            .unwrap()
    };
    assert_eq!(own().accessible_value().as_deref(), Some("Online"));
    // The wheel above it, and the arrow keys on it, choose nothing.
    test.click(&own());
    test.press(Key::Escape);
    own().scroll(0.0, -120.0);
    test.press(Key::DownArrow);
    assert!(test.sent().is_empty());
    // The arrow keys in the menu do not either, before Enter.
    test.click(&own());
    test.press(Key::DownArrow);
    test.press(Key::DownArrow);
    assert!(test.sent().is_empty());
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::Own(Own::State(Presence::Invisible))]);
    // It shows what the host says.
    assert_eq!(own().accessible_value().as_deref(), Some("Online"));
    test.social(Social {
        own: Presence::Invisible,
        shown: Shown::Invisible,
        ..ONLINE
    });
    assert_eq!(own().accessible_value().as_deref(), Some("Invisible"));
    assert!(test.has_text("Invisible. fasteam shows you as offline."));

    let notices = test.find(AccessibleRole::Combobox, "Notices").unwrap();
    assert_eq!(
        notices.accessible_value().as_deref(),
        Some("Without a name")
    );
    test.click(&notices);
    (0..3).for_each(|_| test.press(Key::DownArrow));
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::Own(Own::Notices(Notify::Name))]);
}

#[test]
fn shut_gates_offer_neither_a_choice_nor_a_field() {
    let test = chatting("friends-shut");
    test.social(Social { can: 0, ..ONLINE });
    assert!(test.has_text(text::SENDING_OFF));
    assert!(test
        .with_role(AccessibleRole::TextInput)
        .iter()
        .all(|f| f.size().height == 0.0 || f.accessible_label().as_deref() == Some("Search")));
    // Not even if something calls it.
    let chat = test.app.window.global::<Chat>();
    chat.set_text("x".into());
    chat.invoke_send();
    chat.invoke_enter(false, false);
    assert!(test.texts().is_empty());
    test.press(Key::Escape);
    assert!(
        test.with_role(AccessibleRole::Combobox).len() == 1,
        "notices"
    );
    for label in ["Online", "Invisible", "Offline"] {
        assert!(test.find(AccessibleRole::Button, label).is_none());
    }

    // Without a choice of the user there is no field either.
    for own in [Presence::Unset, Presence::Offline] {
        test.social(Social {
            own,
            shown: Shown::Nothing,
            ..ONLINE
        });
        test.event(Event::Show(Show::Chat(2)));
        assert!(test.has_text("Choose Online or Invisible to chat."));
        chat.set_text("x".into());
        chat.invoke_send();
        assert!(test.texts().is_empty());
        // And the page can still be left.
        test.press(Key::Escape);
        assert!(!test.chat_open());
    }
}

// ---- sending ----

#[test]
fn enter_sends_once() {
    let test = chatting("chat-enter");
    test.write("one");
    let enter = SharedString::from(Key::Return);
    test.screen.dispatch_event(WindowEvent::KeyPressed {
        text: enter.clone(),
    });
    assert_eq!(test.texts(), [(1, 2, "one".to_owned())]);
    assert_eq!(test.field(), "");
    assert_eq!(test.lines().last().unwrap(), "one | Sending...");
    // The key is held down, and the answer comes meanwhile.
    let hold = || {
        for _ in 0..5 {
            test.screen.dispatch_event(WindowEvent::KeyPressRepeated {
                text: enter.clone(),
            });
        }
    };
    hold();
    test.chat(2, 0, vec![line(2_000, true, "one!")]);
    test.said(1, 2, SayWhy::Sent);
    assert_eq!(test.lines().last().unwrap(), "one!");
    test.app.window.global::<Chat>().set_text("two".into());
    hold();
    assert!(test.texts().is_empty(), "sent by a held key");
    test.screen
        .dispatch_event(WindowEvent::KeyReleased { text: enter });
    test.press(Key::Return);
    assert_eq!(test.texts(), [(2, 2, "two".to_owned())]);

    // One at a time. The field can be used meanwhile.
    test.write("three");
    test.press(Key::Return);
    assert!(!test.enabled_button("Send"));
    assert!(test.texts().is_empty());
    assert_eq!(test.field(), "three");
    test.said(2, 2, SayWhy::Sent);
    test.click(&test.button("Send"));
    assert_eq!(test.texts(), [(3, 2, "three".to_owned())]);
    // The focus is in the field again.
    test.said(3, 2, SayWhy::Sent);
    test.write("4");
    assert_eq!(test.field(), "4");
}

#[test]
fn shift_enter_and_pasted_lines_do_not_send() {
    let test = chatting("chat-lines");
    test.write("a");
    let shift = SharedString::from(Key::Shift);
    test.screen.dispatch_event(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    test.press(Key::Return);
    test.screen
        .dispatch_event(WindowEvent::KeyReleased { text: shift });
    test.write("b");
    assert_eq!(test.field(), "a\nb");
    for ends in ["c\r\nd\r\n", "e\rf\r", "g\nh\n", "\n"] {
        *test.clipboard.borrow_mut() = Some(ends.to_owned());
        test.control("v");
    }
    // Enter with another key is none of ours.
    test.control(&SharedString::from(Key::Return));
    assert!(test.texts().is_empty());
    test.press(Key::Return);
    let want = "a\nbc\nd\ne\nf\ng\nh";
    assert_eq!(test.texts(), [(1, 2, want.to_owned())]);

    // Nothing but space is no text.
    test.said(1, 2, SayWhy::Sent);
    test.write("  ");
    test.press(Key::Return);
    assert!(test.texts().is_empty());
}

#[test]
fn an_enter_of_an_input_method_does_not_send() {
    let test = chatting("chat-ime");
    test.write("a");
    test.compose("\u{306b}", false);
    test.press(Key::Return);
    assert!(test.texts().is_empty(), "sent in the middle of a word");
    // The Korean one hands the same Enter on.
    test.compose("", false);
    test.compose("\u{b0b4}", true);
    test.screen.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    test.screen.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    assert!(test.texts().is_empty(), "sent by the end of a word");
    assert_eq!(test.field(), "a\u{b0b4}");
    test.settle();
    test.press(Key::Return);
    assert_eq!(test.texts(), [(1, 2, "a\u{b0b4}".to_owned())]);
}

#[test]
fn nothing_goes_out_in_the_first_half_second() {
    let test = chatting("chat-early");
    test.hurry.set(true);
    let try_both = || {
        test.app.window.global::<Chat>().set_text("secret".into());
        test.press(Key::Return);
        test.click(&test.button("Send"));
        test.app.window.global::<Chat>().invoke_send();
        test.texts().is_empty()
    };
    // Another chat, a chat from the list, and the same chat after another tab.
    test.event(Event::Show(Show::Chat(12)));
    assert!(try_both());
    test.press(Key::Escape);
    test.event(Event::Show(Show::Chat(2)));
    assert!(try_both());
    test.control("4");
    test.control("2");
    assert!(try_both());
    mock_elapsed_time(Duration::from_millis(500));
    test.press(Key::Return);
    assert_eq!(test.texts(), [(1, 2, "secret".to_owned())]);
}

#[test]
fn a_text_never_goes_to_somebody_else() {
    let test = chatting("chat-other");
    test.write("for the fox");
    test.compose("\u{306b}", false);
    test.event(Event::Show(Show::Chat(12)));
    assert_eq!(test.field(), "");
    // Undo does not bring it back, and the open word is gone.
    test.control("z");
    test.press(Key::Return);
    assert!(test.texts().is_empty());
    assert_eq!(test.field(), "");

    // The button was pressed in one chat and let go in the next one.
    test.write("for the badger");
    let send = test.button("Send");
    let (at, size) = (send.absolute_position(), send.size());
    let at = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
    test.mouse(at, PointerEventButton::Left, true);
    test.event(Event::Show(Show::Chat(2)));
    test.app.window.global::<Chat>().set_text("x".into());
    test.settle();
    test.mouse(at, PointerEventButton::Left, false);
    test.settle();
    assert!(test.texts().is_empty());

    // The same chat once more keeps what was begun.
    test.app.window.global::<Chat>().set_text("begun".into());
    test.press(Key::Escape);
    test.event(Event::Show(Show::Chat(2)));
    assert_eq!(test.field(), "begun");
    test.press(Key::Return);
    assert_eq!(test.texts(), [(1, 2, "begun".to_owned())]);
}

#[test]
fn a_long_text_is_refused_as_a_whole() {
    let test = chatting("chat-limit");
    let paste = |text: String| {
        *test.clipboard.borrow_mut() = Some(text);
        test.control("v");
    };
    test.write("ab");
    test.press(Key::LeftArrow);
    paste("x".repeat(1_999));
    assert_eq!(test.field(), "ab");
    assert!(test.has_text(text::TOO_LONG));
    // The cursor stands where it was.
    test.write("-");
    assert_eq!(test.field(), "a-b");
    assert!(!test.has_text(text::TOO_LONG));
    // Bytes count, not characters.
    paste("\u{e4}".repeat(900));
    assert!(test.has_text("1,803 of 2,000 bytes"));
    paste("y".repeat(197));
    assert!(test.has_text("2,000 of 2,000 bytes"));
    test.write("z");
    assert_eq!(test.field().len(), 2_000);
    test.press(Key::Return);
    let sent = test.texts();
    assert_eq!(sent[0].2.len(), 2_000);
    assert_eq!(test.field(), "");
    assert!(!test.has_text("2,000 of 2,000 bytes"));
}

#[test]
fn a_refused_text_stays_with_its_reason() {
    let test = chatting("chat-refused");
    let whys = (1..=u8::MAX).filter_map(SayWhy::from_u8);
    for (request, why) in (1..).zip(whys) {
        test.write("again");
        test.press(Key::Return);
        assert_eq!(test.texts(), [(request, 2, "again".to_owned())]);
        // Of another request, or of another friend: not for this one.
        test.said(request + 1, 2, why);
        test.said(request, 3, why);
        assert_eq!(test.lines().last().unwrap(), "again | Sending...");
        test.said(request, 2, why);
        let code = if why == SayWhy::Failed { 2 } else { 0 };
        let want = format!("again | {}", text::said(why, code));
        assert_eq!(test.lines().last().unwrap(), &want);
        assert_eq!(test.field(), "", "it does not go back into the field");
    }
    assert!(test.find(AccessibleRole::Button, "Send again").is_none());
    let copies = test.with_role(AccessibleRole::Button);
    let copy = copies
        .iter()
        .rfind(|b| b.accessible_label().as_deref() == Some("Copy"));
    test.click(copy.unwrap());
    assert_eq!(test.clipboard.borrow().as_deref(), Some("again"));
    assert!(test.texts().is_empty());
    // New lines come after it, those from before stand above it.
    test.chat(2, 0, vec![line(5_000, false, "later")]);
    let lines = test.lines();
    assert_eq!(lines.last().unwrap(), "later");
    assert_eq!(lines[1..3], ["hello", "hi there"]);
    assert_eq!(lines.len(), 4 + 7);

    // Whoever has left the chat reads it in the list.
    test.write("lost");
    test.press(Key::Return);
    test.press(Key::Escape);
    test.said(8, 2, SayWhy::Unknown);
    let fox = test.names().iter().position(|n| n == "Marble Fox").unwrap();
    let state = |row| -> String { test.app.people.row_data(row).unwrap().state.into() };
    assert_eq!(state(fox), "Your last message may not have arrived");
    // Not before the messages are there, and with them the text.
    test.event(Event::Show(Show::Chat(2)));
    test.press(Key::Escape);
    assert_eq!(state(fox), "Your last message may not have arrived");
    test.event(Event::Show(Show::Chat(2)));
    test.chat(
        2,
        CHAT_RESET | CHAT_COMPLETE,
        vec![line(1_000, false, "hello")],
    );
    test.press(Key::Escape);
    assert_eq!(state(fox), "Playing Amber Orchard");
}

#[test]
fn a_text_from_before_the_history_stands_at_its_end() {
    let test = start("chat-before");
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    test.write("early");
    test.press(Key::Return);
    assert_eq!(test.texts(), [(1, 2, "early".to_owned())]);
    // A load that has failed says nothing about the place.
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.said(1, 2, SayWhy::Limited);
    let history = || (0..50).map(|n| line(1_000 + n, false, "old"));
    test.chat(2, CHAT_RESET, history().take(30).collect());
    test.chat(2, CHAT_COMPLETE, history().skip(30).collect());
    let refused = format!("early | {}", text::said(SayWhy::Limited, 0));
    assert_eq!(test.lines().len(), 52);
    assert_eq!(test.lines().last(), Some(&refused));
    let label = format!("You: early. {}", text::said(SayWhy::Limited, 0));
    let row = test.find(AccessibleRole::ListItem, &label).unwrap();
    assert!(row.absolute_position().y < test.size.1 as f32 - 60.0);
    // What comes later stands below it.
    test.chat(2, 0, vec![line(5_000, false, "later")]);
    assert_eq!(test.lines()[51..], [refused, "later".to_owned()]);
}

#[test]
fn send_waits_for_the_end_of_a_word() {
    let test = chatting("chat-ime-send");
    test.write("ab");
    assert!(test.enabled_button("Send"));
    test.compose("\u{b0b4}", false);
    assert!(!test.enabled_button("Send"));
    test.click(&test.button("Send"));
    assert!(test.texts().is_empty(), "sent a part");
    test.compose("", false);
    test.compose("\u{b0b4}", true);
    test.settle();
    test.click(&test.button("Send"));
    assert_eq!(test.texts(), [(1, 2, "ab\u{b0b4}".to_owned())]);
    test.said(1, 2, SayWhy::Sent);
    // Nothing would go out.
    test.write("  ");
    assert!(!test.enabled_button("Send"));
    test.write("x");
    assert!(test.enabled_button("Send"));
}

// ---- keys ----

impl Test {
    /// Key by key to a button, and a key on it.
    fn press_after(&self, step: Key, count: usize, key: Key) {
        (0..count).for_each(|_| self.press(step));
        self.press(key);
    }

    /// The keys of `key` while it is held down for a while.
    fn hold(&self, key: Key) {
        for _ in 0..5 {
            let text = key.into();
            self.screen
                .dispatch_event(WindowEvent::KeyPressRepeated { text });
            self.settle();
        }
        let text = key.into();
        self.screen
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn push(&self, key: Key) {
        let text = key.into();
        self.screen.dispatch_event(WindowEvent::KeyPressed { text });
        self.settle();
    }
}

#[test]
fn the_keys_work_after_a_choice_of_the_state() {
    let test = start("focus-choice");
    let unset = Social {
        own: Presence::Unset,
        shown: Shown::Nothing,
        ..ONLINE
    };
    test.social(unset);
    test.people(&all_kinds());
    // Notices, web chat, the tabs, and the first choice.
    test.press_after(Key::Tab, 4, Key::Return);
    assert!(test.sent() == [UiMsg::Own(Own::State(Presence::Online))]);
    test.social(ONLINE);
    let current = || test.app.window.global::<Friends>().get_current();
    test.press(Key::DownArrow);
    assert_eq!(current(), 0);
    // The menu goes away, too.
    test.press_after(Key::Tab, 4, Key::Tab);
    test.press(Key::Backtab);
    test.social(Social { can: 0, ..ONLINE });
    test.press(Key::DownArrow);
    assert_eq!(current(), 1);
    test.control("6");
    assert_eq!(test.tab(), Tab::About);
}

#[test]
fn the_keys_work_after_a_request_is_gone() {
    let test = start("focus-request");
    test.people(&all_kinds());
    test.sent();
    // The button of the row in sight stands before the list itself.
    test.press(Key::DownArrow);
    test.press(Key::Backtab);
    test.press(Key::Return);
    let requests = UiMsg::Web {
        page: WebPage::Requests,
        id: 0,
    };
    assert!(test.sent() == [requests]);
    test.person(&friend(1, "Quiet Heron"));
    test.press(Key::End);
    assert_eq!(test.app.window.global::<Friends>().get_current(), 13);
    test.control("6");
    assert_eq!(test.tab(), Tab::About);
}

#[test]
fn the_keys_work_after_a_button_of_the_chat() {
    let test = chatting("focus-chat");
    let one = |flags| test.chat(2, flags | CHAT_COMPLETE, vec![line(5_000, false, "x")]);
    one(CHAT_RESET | CHAT_OLDER);
    test.press_after(Key::Backtab, 2, Key::Return);
    assert!(test.sent().contains(&UiMsg::Older { friend: 2 }));
    one(0);
    test.write("a");
    assert_eq!(test.field(), "", "nobody has gone to the field");
    test.press(Key::Escape);
    assert!(!test.chat_open(), "after the older ones");

    test.event(Event::Show(Show::Chat(12)));
    test.chat(12, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.sent();
    test.press_after(Key::Backtab, 1, Key::Return);
    assert!(test.sent() == [UiMsg::Look(Look::Chat(12))]);
    test.chat(12, CHAT_RESET | CHAT_COMPLETE, Vec::new());
    test.write("b");
    assert_eq!(test.field(), "", "nobody has gone to the field");
    test.press(Key::Escape);
    assert!(!test.chat_open(), "after a second try");
}

/// Runs `test` for each case, in a thread of its own: each has one window.
fn each<T: Send + 'static, const N: usize>(cases: [T; N], test: fn(T)) {
    for case in cases {
        std::thread::spawn(move || test(case)).join().unwrap();
    }
}

/// Lines that fill more than the page.
fn many_lines(from: u32) -> Vec<ChatLine> {
    (from..from + 40).map(|n| line(n, false, "old")).collect()
}

impl Test {
    /// A text that was refused stands last, and the focus is on its button.
    fn on_copy(&self) {
        self.write("no");
        self.press(Key::Return);
        self.said(1, 2, SayWhy::Failed);
        self.write("half a dra");
        self.press(Key::Backtab);
        *self.clipboard.borrow_mut() = None;
        self.press(Key::Return);
        assert_eq!(self.clipboard.borrow().as_deref(), Some("no"));
        self.sent();
    }
}

#[test]
fn a_second_enter_on_load_earlier_never_sends_the_draft() {
    // With a few messages the button stays in sight, with many the place of the user does.
    each([("older-few", 1), ("older-many", 40)], |(name, count)| {
        let test = chatting(name);
        let start = CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE;
        test.chat(2, start, vec![line(5_000, false, "x")]);
        test.write("half a dra");
        test.press_after(Key::Backtab, 2, Key::Return);
        assert!(test.sent().contains(&UiMsg::Older { friend: 2 }));
        let older = many_lines(4_000).into_iter().take(count).collect();
        test.chat(2, CHAT_OLDER | CHAT_COMPLETE, older);
        test.press(Key::Return);
        let sent = test.sent();
        let say = |m: &UiMsg| matches!(m, UiMsg::Say { .. });
        assert!(!sent.iter().any(say), "{name}: sent the draft");
        let again = sent.contains(&UiMsg::Older { friend: 2 });
        assert_eq!(again, count == 1, "{name}");
        assert_eq!(test.field(), "half a dra");
        test.press(Key::Escape);
        assert!(!test.chat_open(), "{name}: the keyboard is dead");
    });
}

#[test]
fn an_enter_for_copy_never_sends_the_draft() {
    let test = chatting("copy-draft");
    test.on_copy();
    test.chat(2, 0, vec![line(9_000, false, "news")]);
    test.press(Key::Return);
    assert!(test.texts().is_empty(), "sent the draft");
    assert_eq!(test.field(), "half a dra");
    test.press(Key::Escape);
    assert!(!test.chat_open());
}

#[test]
fn an_enter_for_try_again_never_sends_the_draft() {
    let test = chatting("retry-draft");
    test.write("half a dra");
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.press_after(Key::Backtab, 1, Key::Return);
    assert!(test.sent().contains(&UiMsg::Look(Look::Chat(2))));
    test.press(Key::Return);
    test.press(Key::Space);
    assert!(test.texts().is_empty(), "sent the draft");
    assert_eq!(test.field(), "half a dra");
    test.press(Key::Escape);
    assert!(!test.chat_open());
}

#[test]
fn what_happens_in_the_list_leaves_the_field_alone() {
    let test = chatting("typing");
    test.on_copy();
    // The row with the button moves down, then the user goes back to the field.
    test.chat(2, 0, vec![line(1_030, false, "between")]);
    test.click(
        &test
            .find(AccessibleRole::TextInput, "Message to Marble Fox")
            .unwrap(),
    );
    test.write("f");
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.write("t");
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, many_lines(5_000));
    test.chat(2, 0, many_lines(6_000));
    test.write("!");
    assert_eq!(test.field().len(), "half a draft!".len());
}

#[test]
fn a_field_that_comes_back_does_not_take_the_focus() {
    let test = chatting("field-gone");
    let field = |there: bool| {
        let can = if there { ONLINE.can } else { 0 };
        test.social(Social { can, ..ONLINE });
    };
    test.write("a");
    test.press(Key::Return);
    test.said(1, 2, SayWhy::Failed);
    test.write("c");
    test.press_after(Key::Backtab, 1, Key::Return);
    field(false);
    field(true);
    test.sent();
    test.press(Key::Return);
    assert!(test.texts().is_empty(), "meant for the button");
    assert_eq!(test.field(), "c");
    // From the field itself.
    test.press(Key::Tab);
    field(false);
    test.write("x");
    field(true);
    assert_eq!(test.field(), "c");
    test.press(Key::Escape);
    assert!(!test.chat_open(), "the keyboard is dead");
}

#[test]
fn a_field_that_goes_away_leaves_the_tabs_alone() {
    let test = chatting("field-tabs");
    test.press_after(Key::Backtab, 4, Key::RightArrow);
    test.social(Social { can: 0, ..ONLINE });
    test.press(Key::Return);
    assert_eq!(test.tab(), Tab::Downloads);
}

#[test]
fn the_keys_work_after_a_reload_without_the_row_of_the_focus() {
    each([0, 50], |from| {
        let test = chatting(&format!("row-gone-{from}"));
        let lines = |from: u32| (from..100).map(|n| line(60_000 + n, false, "some words"));
        test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines(0).collect());
        (0..4).for_each(|_| test.press(Key::PageUp));
        let rows = test.with_role(AccessibleRole::ListItem).into_iter();
        let mut at = rows.map(|row| row.absolute_position());
        let at = at.find(|at| at.y > 200.0).unwrap();
        let at = |x| LogicalPosition::new(at.x + x, at.y + 18.0);
        test.mouse(at(36.0), PointerEventButton::Left, true);
        let moved = WindowEvent::PointerMoved { position: at(90.0) };
        test.screen.dispatch_event(moved);
        test.mouse(at(90.0), PointerEventButton::Left, false);
        test.settle();
        let copied = || {
            *test.clipboard.borrow_mut() = None;
            test.control("c");
            test.clipboard.borrow().is_some()
        };
        assert!(copied());
        test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines(from).collect());
        assert_eq!(copied(), from == 0, "a row that stays keeps its selection");
        test.press(Key::Escape);
        assert!(!test.chat_open(), "the keyboard is dead");
    });
}

#[test]
fn page_up_from_copy_keeps_the_keyboard() {
    each([1, 2, 3], |pages| {
        let test = chatting(&format!("copy-page-{pages}"));
        test.chat(2, CHAT_RESET | CHAT_COMPLETE, many_lines(1_000));
        test.on_copy();
        test.press_after(Key::PageUp, pages, Key::Return);
        assert!(test.texts().is_empty());
        assert!(!test.app.window.global::<Chat>().get_at_end());
        test.press_after(Key::PageDown, pages, Key::Escape);
        assert!(!test.chat_open(), "dead after {pages} pages");
    });
}

#[test]
fn the_wheel_keeps_a_selection_that_is_in_sight() {
    let test = chatting("wheel-select");
    let mut lines = many_lines(1_000);
    lines.push(line(2_000, false, "select me please"));
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines);
    let row = test.row(test.app.lines.row_count() - 1);
    let row = row.absolute_position();
    let from = LogicalPosition::new(row.x + 36.0, row.y + 18.0);
    let to = LogicalPosition::new(row.x + 90.0, row.y + 18.0);
    test.mouse(from, PointerEventButton::Left, true);
    let moved = WindowEvent::PointerMoved { position: to };
    test.screen.dispatch_event(moved);
    test.mouse(to, PointerEventButton::Left, false);
    let copied = |turn: f32| {
        test.screen.dispatch_event(WindowEvent::PointerScrolled {
            position: to,
            delta_x: 0.0,
            delta_y: turn,
        });
        test.settle();
        *test.clipboard.borrow_mut() = None;
        test.control("c");
        test.clipboard.borrow().is_some()
    };
    assert!(copied(20.0), "one notch");
    assert!(!copied(900.0), "out of sight");
    test.press(Key::Escape);
    assert!(!test.chat_open(), "the keyboard is dead");
}

#[test]
fn a_failed_reload_keeps_the_messages() {
    let test = chatting("reload-failed");
    let before = test.lines();
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    assert_eq!(test.lines(), before);
    assert!(test.has_text(text::CHAT_FAILED));
    test.button("Try again");
    // Also if a part had come.
    test.chat(2, CHAT_RESET, vec![line(3_000, false, "part")]);
    test.chat(2, CHAT_FAILED, Vec::new());
    assert_eq!(test.lines(), before);
    test.chat(2, 0, vec![line(9_000, false, "live")]);
    assert_eq!(test.lines().last().unwrap(), "live");
    test.write("a");
    assert_eq!(test.seen(), 0, "something may be missing");
}

#[test]
fn earlier_messages_after_a_failed_reload_do_not_load_for_ever() {
    let test = chatting("older-reload-failed");
    let start = CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE;
    test.chat(2, start, vec![line(1_000, false, "x")]);
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.sent();
    test.click(&test.button("Load earlier messages"));
    assert!(test.sent().contains(&UiMsg::Older { friend: 2 }));
    test.chat(2, CHAT_FAILED, Vec::new());
    assert!(test.enabled_button("Load earlier messages"));
    assert!(test.has_text(text::CHAT_FAILED));
    test.click(&test.button("Try again"));
    assert!(test.sent().contains(&UiMsg::Look(Look::Chat(2))));
}

#[test]
fn a_refused_text_without_a_history_keeps_its_place() {
    let test = start("refused-place");
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    test.chat(2, 0, vec![line(1_000, false, "one")]);
    std::thread::sleep(Duration::from_millis(600));
    test.write("two");
    test.press(Key::Return);
    test.said(1, 2, SayWhy::Limited);
    test.chat(2, 0, vec![line(1_010, true, "three")]);
    test.chat(2, 0, vec![line(1_020, false, "four")]);
    let two = format!("two | {}", text::said(SayWhy::Limited, 0));
    let want = ["one", &two, "three", "four"];
    assert_eq!(test.lines()[1..], want);
    let history = [(1_000, "one"), (1_010, "three"), (1_020, "four")];
    let history = history.map(|(time, text)| line(time, false, text));
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, history.into());
    assert_eq!(test.lines()[1..], want);
}

#[test]
fn try_again_stands_only_beside_its_own_reason() {
    let test = chatting("retry-long");
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    let retry = || test.find(AccessibleRole::Button, "Try again").is_some();
    assert!(retry());
    let field = test.find(AccessibleRole::TextInput, "Message to Marble Fox");
    field.unwrap().set_accessible_value("x".repeat(2_001));
    test.settle();
    assert!(test.has_text(text::TOO_LONG));
    assert!(!retry());
    assert_eq!(test.field(), "", "too long, and the first one on this page");
    test.write("a");
    assert!(test.has_text(text::CHAT_FAILED));
    assert!(retry());
}

#[test]
fn the_keys_work_after_a_row_with_a_button_has_scrolled_away() {
    let test = chatting("focus-copy");
    test.write("no");
    test.press(Key::Return);
    test.said(1, 2, SayWhy::Failed);
    let many = (0..60).map(|n| line(5_000 + n, false, "x")).collect();
    test.press(Key::Backtab);
    *test.clipboard.borrow_mut() = None;
    test.press(Key::Return);
    assert_eq!(test.clipboard.borrow().as_deref(), Some("no"));
    test.chat(2, 0, many);
    test.write("a");
    assert_eq!(test.field(), "", "nobody has gone to the field");
    test.press(Key::Escape);
    assert!(!test.chat_open());
}

#[test]
fn the_keys_work_after_the_web_window_has_closed() {
    let test = start("focus-front");
    test.control("4");
    let web = |web| test.social(Social { web, ..ONLINE });
    web(WebState::Open);
    test.sent();
    // Before the first of the tabs stands the last button of the page.
    test.press_after(Key::Backtab, 2, Key::Return);
    assert!(test.sent() == [UiMsg::WebFront]);
    web(WebState::Closed);
    test.control("6");
    assert_eq!(test.tab(), Tab::About);
}

#[test]
fn a_held_key_does_not_press_what_comes_under_it() {
    let test = start("held");
    test.people(&all_kinds());
    // Without a field Back has the focus.
    test.social(Social { can: 0, ..ONLINE });
    (0..3).for_each(|_| test.press(Key::DownArrow));
    test.push(Key::Return);
    test.hold(Key::Return);
    assert!(test.chat_open(), "closed by the key that has opened it");
    test.press(Key::Return);
    assert!(!test.chat_open());

    // The tab Store, and its first button.
    test.press_after(Key::Tab, 3, Key::RightArrow);
    test.press(Key::RightArrow);
    test.sent();
    test.push(Key::Return);
    assert_eq!(test.tab(), Tab::Store);
    test.hold(Key::Return);
    let pages = || {
        let sent = test.sent().into_iter();
        sent.filter(|m| matches!(m, UiMsg::Web { .. })).count()
    };
    assert_eq!(pages(), 0);
    for key in [Key::Return, Key::Space] {
        test.push(key);
        test.hold(key);
        assert_eq!(pages(), 1);
    }
}

// ---- reading ----

#[test]
fn lines_are_ordered_and_shown_once() {
    let test = chatting("chat-order");
    let day = 86_400;
    let part = |goes_on, text| ChatLine {
        goes_on,
        ..line(3 * day, false, text)
    };
    // In parts, over two frames, with a double in between.
    test.chat(
        2,
        0,
        vec![line(1_060, true, "hi there"), part(true, "first ")],
    );
    test.chat(2, 0, vec![part(true, "second "), part(false, "third")]);
    test.chat(2, 0, vec![part(true, "first "), part(false, "once more")]);
    test.chat(
        2,
        0,
        vec![
            ChatLine {
                ordinal: 1,
                ..line(1_000, true, "between")
            },
            ChatLine {
                kind: Written::Invite,
                ..line(3 * day + 5, false, "")
            },
        ],
    );
    let want = [
        "1 Jan 1970",
        "hello",
        "between",
        "hi there",
        "4 Jan 1970",
        "first second third",
        "Invited you to a game. fasteam cannot start games.",
    ];
    assert_eq!(test.lines(), want);
    assert!(test.has_label(AccessibleRole::ListItem, "Marble Fox, 00:16: hello"));
    assert!(test.has_label(AccessibleRole::ListItem, "You, 00:17: hi there"));
    // Not for this chat.
    test.chat(3, 0, vec![line(9 * day, false, "elsewhere")]);
    assert_eq!(test.lines(), want);
    // A new start drops all.
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, Vec::new());
    assert!(test.lines().is_empty());
    assert!(test.has_text(text::NO_LINES));
}

#[test]
fn text_from_others_cannot_turn_ours() {
    let test = chatting("chat-hostile");
    let bad = "\u{202e}abc\u{2066}\u{0}\u{7}\r\ndef\tg";
    test.chat(2, 0, vec![line(5_000, false, bad)]);
    assert_eq!(test.lines().last().unwrap(), "abc\ndef g");
}

#[test]
fn earlier_messages_come_by_a_click() {
    let test = chatting("chat-older");
    let lines =
        |from: u32| (from..from + 50).map(|n| line(n * 60, n % 3 == 0, &format!("line {n}")));
    test.chat(
        2,
        CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE,
        lines(1_000).collect(),
    );
    let shown = |label: &str| {
        let items = test.with_role(AccessibleRole::ListItem);
        items.into_iter().find(|i| {
            let (at, size) = (i.absolute_position(), i.size());
            i.accessible_label().is_some_and(|l| l.ends_with(label))
                && at.y >= 80.0
                && at.y + size.height <= test.size.1 as f32
        })
    };
    assert!(shown(": line 1049").is_some(), "starts at the end");
    // A new line, and the end is still in sight.
    test.chat(2, 0, vec![line(1_050 * 60, false, "line 1050")]);
    assert!(shown(": line 1050").is_some());

    (0..9).for_each(|_| test.press(Key::PageUp));
    assert!(shown(": line 1000").is_some());
    // Now a new line moves nothing.
    test.chat(2, 0, vec![line(1_051 * 60, false, "line 1051")]);
    assert!(shown(": line 1000").is_some());
    test.sent();
    test.click(&test.button("Load earlier messages"));
    assert!(test.sent() == [UiMsg::Older { friend: 2 }]);
    assert!(!test.enabled_button("Loading messages..."));
    test.chat(2, 0, lines(900).collect());
    test.chat(2, CHAT_COMPLETE, lines(950).collect());
    assert_eq!(test.lines().len(), 1 + 152, "a day and no button");
    assert!(shown(": line 1000").is_some(), "lost the place");
    assert!(test
        .find(AccessibleRole::Button, "Load earlier messages")
        .is_none());
    // Only the visible ones exist.
    let count = test.with_role(AccessibleRole::ListItem).len();
    assert!(count < 40, "{count} rows");
}

#[test]
fn a_failed_history_can_be_asked_for_again() {
    let test = start("chat-failed");
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    assert!(test.sent() == [UiMsg::Look(Look::Chat(2))]);
    assert!(test.has_text(text::LOADING_CHAT));
    test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
    assert!(test.has_text(text::CHAT_FAILED));
    test.click(&test.button("Try again"));
    assert!(test.sent() == [UiMsg::Look(Look::Chat(2))]);
    test.chat(
        2,
        CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE,
        vec![line(1, false, "x")],
    );
    // Older ones fail: the button is still there.
    test.click(&test.button("Load earlier messages"));
    test.chat(2, CHAT_FAILED, Vec::new());
    assert!(test.enabled_button("Load earlier messages"));
    assert!(test.has_text(text::CHAT_FAILED));
}

#[test]
fn a_message_of_any_size_can_be_drawn() {
    let test = chatting("chat-size");
    let long = "\u{e4}bc ".repeat(3_270);
    test.chat(2, 0, vec![line(5_000, false, &long)]);
    test.chat(2, 0, vec![line(5_001, false, &"W".repeat(16_384))]);
    test.chat(2, 0, vec![line(5_002, false, &"\n".repeat(16_000))]);
    test.shot("chat-size");
    (0..20).for_each(|_| test.press(Key::PageUp));
    test.shot("chat-size-up");
    (0..80).for_each(|_| test.press(Key::PageDown));
    test.chat(2, 0, vec![line(5_003, false, "end")]);
    assert_eq!(test.lines().last().unwrap(), "end");
}

#[test]
fn a_new_line_is_said_aloud_and_a_new_state_is_not() {
    let test = chatting("chat-aloud");
    let said = || test.app.window.global::<Chat>().get_said();
    assert_eq!(said(), "");
    test.chat(2, 0, vec![line(5_000, false, "news")]);
    assert_eq!(said(), "Marble Fox: news");
    let live = test.find(AccessibleRole::Text, "Marble Fox: news").unwrap();
    assert_eq!(
        live.accessible_live_region(),
        Some(AccessibleLiveness::Polite)
    );
    test.person(&FriendRow {
        mood: Mood::Away,
        ..friend(2, "Marble Fox")
    });
    assert_eq!(said(), "Marble Fox: news");
    let polite = |e: &ElementHandle| e.accessible_live_region() == Some(AccessibleLiveness::Polite);
    let live: Vec<_> = test.all().into_iter().filter(polite).collect();
    let about_state = |e: &ElementHandle| e.accessible_label().is_some_and(|l| l.contains("away"));
    assert!(!live.iter().any(about_state));
    // One of ours from another device is no news.
    test.chat(2, 0, vec![line(5_001, true, "mine")]);
    assert_eq!(said(), "Marble Fox: news");
}

#[test]
fn every_new_line_is_said_aloud() {
    let test = chatting("chat-aloud-all");
    let said = || test.app.window.global::<Chat>().get_said();
    test.chat(
        2,
        0,
        vec![line(5_000, false, "one"), line(5_001, false, "two")],
    );
    assert_eq!(said(), "Marble Fox: one\ntwo");
    test.chat(2, 0, vec![line(5_002, false, "ok")]);
    let first = said();
    test.chat(2, 0, vec![line(5_003, false, "ok")]);
    assert_ne!(said(), first, "a screen reader sees no change");
    assert_eq!(said().trim(), first.trim());
}

#[test]
fn a_name_that_comes_later_stands_in_the_lines() {
    let test = start("chat-name");
    test.event(Event::Show(Show::Chat(2)));
    test.chat(
        2,
        CHAT_RESET | CHAT_COMPLETE,
        vec![line(1_000, false, "hello")],
    );
    assert!(test.has_label(AccessibleRole::ListItem, "Unknown, 00:16: hello"));
    test.people(&all_kinds());
    assert!(test.has_label(AccessibleRole::ListItem, "Marble Fox, 00:16: hello"));
}

#[test]
fn today_ends_at_midnight() {
    let test = chatting("chat-midnight");
    test.chat(2, 0, vec![line(now(), false, "x")]);
    let today = i64::from(now()) / 86_400;
    let has = |label| test.has_label(AccessibleRole::ListItem, label);
    assert!(has("Today"));
    // As it was drawn a day ago, when this was not today.
    test.app.lines.set_today(today - 1);
    test.settle();
    assert!(!has("Today"));
    test.write("a");
    assert!(has("Today"));
}

#[test]
fn a_failed_history_stays_failed_beside_other_lines() {
    let test = start("chat-failed-line");
    test.people(&all_kinds());
    // Also without a field.
    for social in [ONLINE, Social { can: 0, ..ONLINE }] {
        test.social(social);
        test.event(Event::Show(Show::Chat(2)));
        test.chat(2, CHAT_RESET | CHAT_FAILED, Vec::new());
        test.chat(2, 0, vec![line(5_000, false, "pushed")]);
        assert!(test.has_text(text::CHAT_FAILED));
        test.sent();
        test.click(&test.button("Try again"));
        assert!(test.sent().contains(&UiMsg::Look(Look::Chat(2))));
        assert!(!test.has_text(text::CHAT_FAILED));
        let history = vec![line(4_000, false, "x"), line(5_000, false, "pushed")];
        test.chat(2, CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE, history);
        assert!(test.find(AccessibleRole::Button, "Try again").is_none());
        test.click(&test.button("Load earlier messages"));
        test.chat(2, CHAT_FAILED, Vec::new());
        assert!(test.has_text(text::CHAT_FAILED));
        assert!(test.find(AccessibleRole::Button, "Try again").is_none());
        test.press(Key::Escape);
    }
}

#[test]
fn a_reload_keeps_the_place() {
    let test = chatting("chat-place");
    let lines = |to: u32| (0..to).map(|n| line(60_000 + n * 60, false, &format!("line {n}")));
    let load = |to: u32| {
        test.chat(2, CHAT_RESET, lines(to).take(30).collect());
        test.chat(2, CHAT_COMPLETE, lines(to).skip(30).collect());
    };
    load(60);
    (0..2).for_each(|_| test.press(Key::PageUp));
    let place = || {
        let items = test.with_role(AccessibleRole::ListItem).into_iter();
        let mut items = items.filter(|i| i.accessible_label().unwrap().ends_with(": line 30"));
        items.next().map(|i| i.absolute_position().y)
    };
    let before = place();
    assert!(before.is_some());
    load(62);
    assert_eq!(place(), before);
    // Another beginning has no such place.
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines(62).skip(5).collect());
    assert!(test.app.window.global::<Chat>().get_at_end());
}

// ---- what counts as seen ----

impl Test {
    fn seen(&self) -> usize {
        let sent = self.sent().into_iter();
        sent.filter(|m| matches!(m, UiMsg::Seen { .. })).count()
    }

    fn connection(&self, there: bool) {
        self.ready(if there { Logon::In } else { Logon::Connecting });
        self.stage(if there { Stage::In } else { Stage::Connecting });
    }
}

#[test]
fn a_reconnect_without_a_library_reads_nothing() {
    let test = Test::new("seen-no-library");
    test.connection(true);
    test.social(ONLINE);
    test.unread(&[]);
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    let load = |time| {
        let lines = vec![line(time, false, "x")];
        test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines);
    };
    load(1_000);
    test.sent();
    test.connection(false);
    test.connection(true);
    test.unread(&[(2, 1)]);
    load(5_000);
    assert_eq!(test.seen(), 0, "nobody was there");
    test.write("a");
    assert_eq!(test.seen(), 1);
}

#[test]
fn an_opened_chat_is_not_new_for_ever() {
    let test = chatting("seen-later");
    let load = |time| {
        test.unread(&[(2, 1)]);
        let lines = vec![line(time, false, "x")];
        test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines);
    };
    for (wait, seen) in [(3_600, 0), (5, 1)] {
        test.press(Key::Escape);
        test.unread(&[]);
        test.connection(false);
        test.event(Event::Show(Show::Chat(2)));
        mock_elapsed_time(Duration::from_secs(wait));
        test.connection(true);
        load(5_000);
        assert_eq!(test.seen(), seen, "after {wait} s");
        test.write("a");
        assert_eq!(test.seen(), 1 - seen);
    }
    // The connection is lost while the messages are on their way.
    test.press(Key::Escape);
    test.event(Event::Show(Show::Chat(2)));
    test.connection(false);
    test.connection(true);
    load(6_000);
    assert_eq!(test.seen(), 0);
}

#[test]
fn an_opened_chat_does_not_wait_for_the_counts() {
    let test = Test::new("seen-no-counts");
    test.library(variety());
    test.social(ONLINE);
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    let lines = vec![line(1_000, false, "x")];
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, lines);
    assert_eq!(test.seen(), 1, "opened by the user");
    test.chat(2, 0, vec![line(5_000, false, "later")]);
    test.unread(&[(2, 1)]);
    assert_eq!(test.seen(), 0, "nobody was there");
    test.write("a");
    assert_eq!(test.seen(), 1);
}

#[test]
fn older_messages_that_fail_do_not_keep_new_ones_unread() {
    let test = chatting("seen-older");
    let lines = vec![line(1_000, false, "x")];
    test.chat(2, CHAT_RESET | CHAT_OLDER | CHAT_COMPLETE, lines);
    test.click(&test.button("Load earlier messages"));
    test.chat(2, CHAT_FAILED, Vec::new());
    test.chat(2, 0, vec![line(5_000, false, "new")]);
    test.unread(&[(2, 1)]);
    assert_eq!(test.seen(), 0);
    test.write("a");
    assert_eq!(test.seen(), 1);
}

#[test]
fn seen_needs_the_user() {
    let test = start("chat-seen");
    test.people(&all_kinds());
    test.unread(&[(2, 1)]);
    let seen = || {
        let sent = test.sent();
        let count = sent
            .iter()
            .filter(|m| **m == UiMsg::Seen { friend: 2 })
            .count();
        assert!(!sent
            .iter()
            .any(|m| matches!(m, UiMsg::Seen { friend } if *friend != 2)));
        count
    };
    // Opened by the user: once, when the messages are there.
    test.event(Event::Show(Show::Chat(2)));
    assert_eq!(seen(), 0);
    let many = (0..60).map(|n| line(1_000 + n, false, "x")).collect();
    test.chat(2, CHAT_RESET | CHAT_COMPLETE, many);
    assert_eq!(seen(), 1);
    test.unread(&[]);
    test.write("a");
    assert_eq!(seen(), 0, "nothing is new");

    // Nobody is there.
    for n in 0..3 {
        test.chat(2, 0, vec![line(5_000 + n, false, "are you there?")]);
        test.unread(&[(2, n as u16 + 1)]);
    }
    test.settle();
    test.chat(
        2,
        CHAT_RESET | CHAT_COMPLETE,
        vec![line(5_010, false, "hello?")],
    );
    assert_eq!(seen(), 0, "seen by nobody");
    // A key, a click, the wheel.
    test.write("b");
    assert_eq!(seen(), 1);
    let new = |time| {
        test.chat(2, 0, vec![line(time, false, "x")]);
        assert_eq!(seen(), 0);
    };
    new(6_000);
    let list = test.find(AccessibleRole::List, "Messages").unwrap();
    test.click(&list);
    assert_eq!(seen(), 1);
    let many = (0..60).map(|n| line(7_000 + n, false, "x")).collect();
    test.chat(2, 0, many);
    assert_eq!(seen(), 0);
    list.scroll(0.0, 400.0);
    test.settle();
    // Scrolled away from the newest line.
    new(8_000);
    test.write("c");
    assert_eq!(seen(), 0, "the newest line is out of sight");
    list.scroll(0.0, -90_000.0);
    test.settle();
    assert_eq!(seen(), 1);

    // Another device has read it, and a line of ours is not new to us.
    test.chat(2, 0, vec![line(9_000, true, "mine")]);
    test.write("d");
    assert_eq!(seen(), 0);
}

#[test]
fn a_reconnect_asks_again_and_reads_nothing_by_itself() {
    let test = chatting("chat-again");
    test.write("begun");
    test.ready(Logon::Connecting);
    test.stage(Stage::Connecting);
    test.sent();
    test.ready(Logon::In);
    test.stage(Stage::In);
    assert!(test.sent() == [UiMsg::Look(Look::Chat(2))]);
    test.unread(&[(2, 4)]);
    test.chat(
        2,
        CHAT_RESET | CHAT_COMPLETE,
        vec![line(1_000, false, "hello"), line(9_000, false, "new")],
    );
    assert!(test.sent().is_empty(), "nobody has looked");
    assert_eq!(test.field(), "begun");
    test.write(" ");
    assert!(test.sent() == [UiMsg::Seen { friend: 2 }]);
}

#[test]
fn the_host_hears_which_page_is_shown() {
    let test = Test::new("friends-look");
    test.library(variety());
    test.social(ONLINE);
    assert!(test.sent().is_empty());
    let look = |look| [UiMsg::Look(look)];
    test.control("2");
    assert!(test.sent() == look(Look::Friends));
    test.control("5");
    assert!(test.sent() == look(Look::Nothing));
    test.control("6");
    assert!(test.sent().is_empty());
    test.control("2");
    test.sent();
    // It was told so, and nobody looks any more when the connection is back.
    test.ready(Logon::Connecting);
    test.stage(Stage::Connecting);
    test.control("6");
    assert!(test.sent().is_empty());
    test.ready(Logon::In);
    test.stage(Stage::In);
    assert!(test.sent() == look(Look::Nothing));
}

#[test]
fn nothing_is_left_after_a_sign_out() {
    ends_with(Stage::Out);
}

#[test]
fn nothing_is_left_of_a_held_sign_in() {
    ends_with(Stage::Held);
}

fn ends_with(stage: Stage) {
    let test = chatting(&format!("friends-end-{}", stage.code()));
    test.unread(&[(2, 3)]);
    test.write("private");
    test.press(Key::Return);
    test.write("more");
    test.load_pictures();
    test.app.window.global::<Friends>().set_search("fox".into());
    test.stage(Stage::Leaving);
    test.stage(stage);
    assert!(!test.chat_open());
    assert!(test.names().is_empty() && test.lines().is_empty());
    assert_eq!(test.field(), "");
    assert_eq!(test.app.window.global::<Friends>().get_search(), "");
    assert!(test.has_label(AccessibleRole::Tab, "Friends"));
    let texts = test.all().into_iter().filter_map(|e| e.accessible_label());
    assert!(texts
        .into_iter()
        .all(|t| !t.contains("Fox") && !t.contains("private")));
    // The tab shows the way in.
    assert!(test.has_text("Sign in first."));
    // An answer that comes late changes nothing.
    test.said(1, 2, SayWhy::Unknown);
    test.library(variety());
    test.people(&all_kinds());
    test.event(Event::Show(Show::Chat(2)));
    assert_eq!(test.lines().len(), 0);
}

/// Live test S-1: without a state of ours the core calls everybody offline.
#[test]
fn nobody_is_called_offline_while_nothing_is_announced() {
    const UNKNOWN: &str = "Ada, state not known";
    let test = start("friends-blind");
    test.control("2");
    let with = |shown| {
        test.social(Social { shown, ..ONLINE });
        test.people(&[FriendRow {
            mood: Mood::Offline,
            ..friend(1, "Ada")
        }]);
    };
    for (shown, known) in [
        (Shown::Nothing, false),
        (Shown::Online, true),
        (Shown::Offline, false),
        (Shown::Invisible, true),
    ] {
        with(shown);
        let row = if known { "Ada, offline" } else { UNKNOWN };
        assert!(test.has_label(AccessibleRole::ListItem, row), "{row}");
    }
    // The rows follow without a new list.
    test.social(Social {
        shown: Shown::Nothing,
        ..ONLINE
    });
    assert!(test.has_label(AccessibleRole::ListItem, UNKNOWN));
}

// ---- the web window ----

#[test]
fn every_door_opens_its_page() {
    let test = start("store-doors");
    test.control("4");
    test.sent();
    let web = |page, id| [UiMsg::Web { page, id }];
    for (label, page) in [
        ("Store", WebPage::Store),
        ("Cart", WebPage::Cart),
        ("Community", WebPage::Community),
        ("Market", WebPage::Market),
        ("Workshop", WebPage::Workshop),
        ("Support", WebPage::Support),
        ("Steam news", WebPage::News),
    ] {
        // A double click asks once.
        let button = test.button(label);
        button.mock_single_click(PointerEventButton::Left);
        button.mock_single_click(PointerEventButton::Left);
        assert!(test.sent() == web(page, 0), "{label}");
        test.settle();
    }
    assert!(test
        .find(AccessibleRole::Button, "Bring to front")
        .is_none());
    test.social(Social {
        web: WebState::Open,
        ..ONLINE
    });
    assert!(test.has_text("A web window is open."));
    test.click(&test.button("Bring to front"));
    assert!(test.sent() == [UiMsg::WebFront], "loads nothing");
    test.social(Social {
        web: WebState::Payment,
        ..ONLINE
    });
    assert!(test.has_text("A payment page is open. Close it before you quit."));
    // It would leave the payment page.
    assert!(test
        .find(AccessibleRole::Button, "Bring to front")
        .is_none());

    // The host only shows that page then, and here stands why.
    let why = text::denied(Denial::Payment);
    assert!(!test.has_text(why));
    test.click(&test.button("Community"));
    assert!(test.sent() == web(WebPage::Community, 0));
    assert!(test.has_text(why));
    test.social(ONLINE);
    assert!(!test.has_text(why), "it is closed");
    test.social(Social {
        web: WebState::Payment,
        ..ONLINE
    });

    // From the web window: the page of a game, and nothing starts by itself.
    test.event(Event::Show(Show::Game(3)));
    assert_eq!(test.tab(), Tab::Games);
    assert!(test.has_text("State: Not installed"));
    assert!(test.sent() == [UiMsg::Watch(fasteam_ipc::Watch::App(3))]);
    test.click(&test.button("Store page"));
    assert!(test.sent() == web(WebPage::StoreApp, 3));
    assert!(test.has_text(why));
    test.click(&test.button("Workshop"));
    assert!(test.sent() == web(WebPage::Workshop, 3));
    // Of a game that he does not have.
    test.event(Event::Show(Show::Game(77)));
    assert!(test.find(AccessibleRole::Button, "Store page").is_none());
    test.event(Event::Show(Show::Friends));
    assert_eq!(test.tab(), Tab::Friends);
}

#[test]
fn the_last_page_is_forgotten_with_the_user() {
    let test = start("store-next-user");
    test.control("4");
    test.sent();
    test.hurry.set(true);
    let click = || {
        test.button("Store").invoke_accessible_default_action();
        let sent = test.sent().into_iter();
        sent.filter(|m| matches!(m, UiMsg::Web { .. })).count()
    };
    assert_eq!((click(), click()), (1, 0));
    test.stage(Stage::Out);
    assert_eq!(click(), 1);
}

#[test]
fn a_kept_sign_in_is_a_choice() {
    let test = start("store-keep");
    test.control("4");
    test.sent();
    let switch = || {
        test.find(AccessibleRole::Switch, "Stay signed in on these pages")
            .unwrap()
    };
    let keep = |keep| [UiMsg::Own(Own::KeepWeb(keep))];
    let state = |keep| {
        test.social(Social { keep, ..ONLINE });
        assert_eq!(switch().accessible_checked(), Some(keep));
    };
    state(false);
    test.click(&switch());
    assert!(test.sent() == keep(true));
    // The host could not do it.
    test.social(Social {
        keep: false,
        news: true,
        ..ONLINE
    });
    assert_eq!(switch().accessible_checked(), Some(false));
    state(true);
    test.click(&switch());
    assert!(test.sent().is_empty(), "asks first");
    assert!(test.has_text("This deletes the sign-in for these pages from this PC."));
    assert_eq!(switch().accessible_checked(), Some(true), "still on");
    // Cancel has the focus.
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.click(&switch());
    test.click(&test.button("Switch off"));
    assert!(test.sent() == keep(false));
    state(false);
}

#[test]
fn the_store_works_without_a_sign_in() {
    let test = Test::new("store-parked");
    test.event(Event::State(Snapshot {
        state: CoreState::Parked,
        park: ParkReason::StockSteam,
        ..Snapshot::START
    }));
    test.control("4");
    test.click(&test.button("Store"));
    let store = UiMsg::Web {
        page: WebPage::Store,
        id: 0,
    };
    assert!(test.sent() == [store]);
}
