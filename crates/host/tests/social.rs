//! Friends, chat, the state of the user and web views, with a mock core and a window and a web
//! program that are played by this program.

#![allow(clippy::print_stdout)] // says what could not be measured

mod common;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Instant;

use common::web::*;
use common::window::{self, *};
use common::{holds, message, wait_for, Mock, Proc, LONG, MENU_QUIT, MENU_RESUME};
use hushwisp_auth::{MockService, Session, Vault};
use hushwisp_core::mock_friend_id as friend;
use hushwisp_ipc::{
    control, friend_rows, CoreState, Denial, HostMsg, LinkState, Logon, Look, Note, Notify, Own,
    Page, ParkReason, Presence, SayWhy, Show, Shown, Social, SocialReach, Stage, UiMsg, WebState,
    WebWhy, CHAT_COMPLETE, CHAT_FAILED, CHAT_OLDER, CHAT_RESET, ROWS_LAST, ROWS_NO_LIST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_ENDSESSION;

// --- What the window knows ---

/// Time, ordinal, from the user himself, text.
type Text = (u32, u32, bool, String);

trait Sees {
    fn social(&self) -> Option<Social>;
    fn wait_social(&self, what: &str, check: impl Fn(&Social) -> bool) -> Social;
    fn unread(&self) -> Vec<(u32, u16)>;
    fn wait_unread(&self, want: &[(u32, u16)]);
    /// Number of rows of every complete list, `None` for "no list".
    fn lists(&self) -> Vec<Option<usize>>;
    fn chat(&self) -> (Vec<Text>, u8);
    fn wait_chat(&self, what: &str, check: impl Fn(&[Text], u8) -> bool) -> Vec<Text>;
    fn say(&self, to: u32, text: &str) -> u32;
    fn said(&self, request: u32) -> Vec<(u8, i32)>;
    fn wait_said(&self, request: u32) -> (u8, i32);
    fn look(&self, look: Look);
    fn choose(&self, state: Presence);
    fn open(&self, page: Page, id: u32);
}

impl Sees for Window {
    fn social(&self) -> Option<Social> {
        self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::Social(social) => Some(social),
            _ => None,
        })
    }

    #[track_caller]
    fn wait_social(&self, what: &str, check: impl Fn(&Social) -> bool) -> Social {
        wait_for(what, LONG, || self.social().filter(&check))
    }

    fn unread(&self) -> Vec<(u32, u16)> {
        let last = self.messages().into_iter().rev().find_map(|msg| match msg {
            HostMsg::Unread(unread) => Some(unread),
            _ => None,
        });
        last.unwrap_or_default()
    }

    #[track_caller]
    fn wait_unread(&self, want: &[(u32, u16)]) {
        wait_for("unread", LONG, || (self.unread() == want).then_some(()));
    }

    fn lists(&self) -> Vec<Option<usize>> {
        let mut found = Vec::new();
        let mut open = 0;
        for msg in self.messages() {
            if let HostMsg::FriendRows { flags, rows } = msg {
                open += friend_rows(rows.as_bytes()).unwrap().count();
                if flags & ROWS_LAST != 0 {
                    let some = flags & ROWS_NO_LIST == 0;
                    found.push(some.then_some(std::mem::take(&mut open)));
                }
            }
        }
        found
    }

    /// The lines as a window keeps them, and the flags of the last end of a load.
    fn chat(&self) -> (Vec<Text>, u8) {
        let mut all: Vec<Text> = Vec::new();
        let mut end = 0;
        for msg in self.messages() {
            let HostMsg::Chat { flags, lines, .. } = msg else {
                continue;
            };
            if flags & CHAT_RESET != 0 {
                all.clear();
            }
            if flags & (CHAT_COMPLETE | CHAT_FAILED) != 0 {
                end = flags;
            }
            for line in lines {
                let text = String::from_utf8(line.text.as_bytes().to_vec()).unwrap();
                all.push((line.time, line.ordinal, line.from_me, text));
            }
        }
        (all, end)
    }

    #[track_caller]
    fn wait_chat(&self, what: &str, check: impl Fn(&[Text], u8) -> bool) -> Vec<Text> {
        wait_for(what, LONG, || {
            let (lines, end) = self.chat();
            check(&lines, end).then_some(lines)
        })
    }

    fn say(&self, to: u32, text: &str) -> u32 {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let request = LAST.fetch_add(1, SeqCst) + 1;
        self.send(&UiMsg::Say {
            request,
            friend: to,
            text: secret(text),
        });
        request
    }

    fn said(&self, wanted: u32) -> Vec<(u8, i32)> {
        let answer = |msg| match msg {
            HostMsg::Said {
                request, why, code, ..
            } if request == wanted => Some((why as u8, code)),
            _ => None,
        };
        self.messages().into_iter().filter_map(answer).collect()
    }

    #[track_caller]
    fn wait_said(&self, request: u32) -> (u8, i32) {
        wait_for("fate of a text", 2 * LONG, || self.said(request).pop())
    }

    fn look(&self, look: Look) {
        self.send(&UiMsg::Look(look));
    }

    fn choose(&self, state: Presence) {
        self.send(&UiMsg::Own(Own::State(state)));
    }

    fn open(&self, page: Page, id: u32) {
        self.send(&UiMsg::Web { page, id });
    }
}

const SENT: u8 = SayWhy::Sent as u8;
const OFF: u8 = SayWhy::Off as u8;
const SIGNED_OUT: u8 = SayWhy::SignedOut as u8;
const UNKNOWN: u8 = SayWhy::Unknown as u8;

/// Announced states and sent texts of this mock, over all its processes.
fn sent(mock: &Mock) -> (u32, u32) {
    let text = fs::read_to_string(mock.data().join("sent")).unwrap_or_default();
    let number = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name));
        line.map_or(0, |number| number.parse().unwrap())
    };
    (number("states="), number("texts="))
}

fn query(mock: &Mock) -> usize {
    mock.send(message(control::MSG_QUERY), control::QUERY_SOCIAL)
        .expect("answer") as usize
}

fn settings_file(mock: &Mock) -> std::path::PathBuf {
    mock.data().join("settings.bin")
}

/// The stored choice of a state, `None` without a file.
fn stored(mock: &Mock) -> Option<u8> {
    fs::read(settings_file(mock)).ok().map(|data| data[5])
}

/// Before the start.
fn store(mock: &Mock, own: Presence, keep: bool) {
    fs::create_dir_all(mock.data()).unwrap();
    let data = [b"FSE1", &[1, own as u8, 1, keep.into()][..]].concat();
    fs::write(settings_file(mock), data).unwrap();
}

/// Signed in, with a window and an open link.
#[track_caller]
fn begin(extra: &str) -> (Mock, Proc, Window) {
    let mock = product(&format!(",signed_in=1{extra}"));
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.wait_social("link", |s| s.link == LinkState::Ready);
    (mock, host, window)
}

/// The same with an announced state that does not depend on who uses this PC meanwhile.
#[track_caller]
fn begin_invisible(extra: &str) -> (Mock, Proc, Window) {
    let all = begin(&format!(",presence=invisible{extra}"));
    let announced = |s: &Social| s.shown == Shown::Invisible;
    all.2.wait_social("announced", announced);
    all
}

fn wait_risk_gone(mock: &Mock) {
    wait_for("mark to go", LONG, || {
        (!risk_file(mock).exists()).then_some(())
    });
}

// --- State ---

fn without_a_choice_nothing_is_announced() {
    for takeover in [false, true] {
        let (mock, host, window) = begin(",friends=50,offline_msgs=3,chat_every_ms=700");
        let social = window.social().unwrap();
        assert!(social.own == Presence::Unset && social.shown == Shown::Nothing);
        assert!(social.reach == SocialReach::Full && social.can == 3);
        window.look(Look::Friends);
        wait_for("list", LONG, || {
            (window.lists() == [Some(50)]).then_some(())
        });
        window.look(Look::Chat(friend(1)));
        window.wait_chat("history", |lines, end| {
            lines.len() >= 50 && end & CHAT_OLDER != 0
        });
        assert_eq!(window.wait_said(window.say(friend(1), "Hi")), (OFF, 0));
        window.send(&UiMsg::Seen { friend: friend(1) });
        assert_eq!(query(&mock) & control::SOCIAL_ANNOUNCED, 0);
        if takeover {
            let (steam, parked) = take_over(&mock, &host, "unset");
            drop(steam);
            mock.resume_after_steam();
            mock.wait_state("signed in", |s| s.logon == Logon::In);
            std::thread::sleep(2 * SECOND);
            assert!(parked.alive());
        }
        mock.quit();
        assert_eq!(sent(&mock), (0, 0), "{takeover}");
        assert!(!settings_file(&mock).exists() && !risk_file(&mock).exists());
        mock.assert_logs_clean();
    }
}

fn a_choice_to_hide_is_sent_at_once() {
    let (mock, _host, window) = begin("");
    window.choose(Presence::Online);
    window.choose(Presence::Invisible);
    window.wait_social("invisible", |s| s.shown == Shown::Invisible);
    // The first one was sent, or replaced while it waited.
    assert!((1..=2).contains(&sent(&mock).0));
    assert_eq!(stored(&mock), Some(Presence::Invisible as u8));

    window.choose(Presence::Online);
    std::thread::sleep(2 * SECOND);
    let social = window.social().unwrap();
    assert!(social.own == Presence::Online && social.shown == Shown::Invisible);
    let seen = |s: &Social| matches!(s.shown, Shown::Online | Shown::Away | Shown::Snooze);
    window.wait_social("online", seen);
    let begin = Instant::now();
    window.choose(Presence::Offline);
    window.wait_social("offline", |s| s.shown == Shown::Offline);
    assert!(begin.elapsed() < 2 * SECOND);
    assert_ne!(query(&mock) & control::SOCIAL_ANNOUNCED, 0);
    let before = sent(&mock).0;
    mock.quit();
    assert_eq!(sent(&mock).0, before, "he is offline already");

    // Stored, and nothing is said about it.
    let _host = mock.start_ready(&["--tray"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    std::thread::sleep(3 * SECOND);
    assert_eq!(sent(&mock).0, before);
    mock.quit();
    mock.assert_logs_clean();
}

fn who_says_goodbye() {
    for (how, states) in [
        ("quit", 2),
        ("sign-out", 2),
        ("takeover", 1),
        ("session", 1),
    ] {
        let (mock, host, window) = begin_invisible("");
        assert_eq!(sent(&mock), (1, 0));
        match how {
            "quit" => {
                window.send(&UiMsg::Quit);
                assert_eq!(host.exit_code(LONG), Some(0));
            }
            "sign-out" => {
                window.send(&UiMsg::SignOut);
                window.wait_note(Stage::Out, Note::None);
                let social = window.wait_social("nothing", |s| s.shown == Shown::Nothing);
                assert!(social.own == Presence::Unset && social.link == LinkState::Off);
                assert_eq!(query(&mock), 0);
            }
            "takeover" => drop(take_over(&mock, &host, how)),
            _ => {
                assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0));
                assert_eq!(host.exit_code(LONG), Some(0));
            }
        }
        assert_eq!(sent(&mock), (states, 0), "{how}");
        assert!(!mock.host_log_has("host.watchdog"));
    }
}

fn the_choice_is_used_at_the_next_start() {
    let mock = product(",signed_in=1");
    store(&mock, Presence::Invisible, false);
    let host = signed_in_tray(&mock);
    wait_for("announced", LONG, || (sent(&mock).0 == 1).then_some(()));
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    assert_eq!(sent(&mock), (2, 0));

    // Neither used nor changed.
    let host = mock.start_ready(&["--tray", "--no-announce"]);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    mock.show();
    let window = wait_window(&mock, None);
    let social = window.wait_social("link", |s| s.link == LinkState::Ready);
    assert!(social.can & 1 == 0 && social.own == Presence::Unset);
    window.choose(Presence::Online);
    std::thread::sleep(2 * SECOND);
    let steam = mock.start_fake_steam();
    let parked = mock.wait_parked(&host, ParkReason::StockSteam, LONG);
    drop(steam);
    assert!(parked.command_line().contains("--no-announce"));
    mock.menu(MENU_RESUME);
    mock.wait_state("signed in", |s| s.logon == Logon::In);
    std::thread::sleep(3 * SECOND);
    mock.quit();
    assert_eq!(sent(&mock), (2, 0));
    assert_eq!(stored(&mock), Some(Presence::Invisible as u8));
}

/// Of somebody else, with the right form.
fn other_session(expires: u64) -> Session {
    let own = MockService::session();
    let steam_id = own.steam_id + 1;
    let base64 = |data: &[u8]| {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for part in data.chunks(3) {
            let bits = (0..3).fold(0u32, |all, i| {
                all << 8 | u32::from(part.get(i).copied().unwrap_or(0))
            });
            for i in 0..=part.len() {
                out.push(ALPHABET[(bits >> (18 - 6 * i) & 63) as usize].into());
            }
        }
        out
    };
    let payload =
        format!(r#"{{"iss":"steam","sub":"{steam_id}","aud":["web","client"],"exp":{expires}}}"#);
    let parts = [r#"{"typ":"JWT","alg":"none"}"#, &payload, "nothing"];
    let token = parts.map(|part| base64(part.as_bytes())).join(".") + "\0";
    Session {
        steam_id,
        account: secret("someone_else\0"),
        token: secret(&token),
        expires,
    }
}

const LATER: u64 = 4_000_000_000;

fn a_choice_belongs_to_one_account() {
    // Sign out, a refused, an expired and a damaged sign-in, and none at all.
    for how in ["sign-out", "refused", "expired", "damaged"] {
        let mut mock = product("");
        store(&mock, Presence::Online, false);
        let vault = Vault::new(mock.data());
        match how {
            "refused" => mock.set(",signed_in=1,logon=26"),
            "expired" => vault.save(&other_session(1)).unwrap(),
            "damaged" => fs::write(session_file(&mock), "FSS1 nothing").unwrap(),
            _ => mock.set(",signed_in=1"),
        }
        let (_host, window) = start(&mock);
        if how == "sign-out" {
            window.wait_stage(Stage::In);
            window.send(&UiMsg::SignOut);
            window.wait_note(Stage::Out, Note::None);
        } else {
            window.wait_note(Stage::Out, Note::SavedInvalid);
        }
        assert_eq!(stored(&mock), Some(Presence::Unset as u8), "{how}");
        window.wait_social(how, |s| s.own == Presence::Unset);
        mock.quit();
    }

    // The last one was held, and somebody else signs in.
    let mut mock = product(",logon=5");
    store(&mock, Presence::Online, true);
    fs::create_dir_all(kept_folder(&mock).join("EBWebView")).unwrap();
    let vault = Vault::new(mock.data());
    vault.save(&other_session(LATER)).unwrap();
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Held, Note::Rejected);
    assert_eq!(
        stored(&mock),
        Some(Presence::Online as u8),
        "held is not gone"
    );
    assert!(kept_folder(&mock).exists());
    mock.quit();
    mock.set(",logon=1");
    fs::write(risk_file(&mock), [1]).unwrap(); // stays held
    let _host = mock.start_ready(&[]);
    let window = wait_window(&mock, Some(&window));
    window.wait_note(Stage::Held, Note::Interrupted);
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    let social = window.wait_social("reset", |s| s.own == Presence::Unset);
    assert!(!social.keep);
    wait_for("old web sign-in to go", LONG, || {
        (!kept_folder(&mock).exists()).then_some(())
    });
    std::thread::sleep(2 * SECOND);
    assert_eq!(sent(&mock), (0, 0));
    mock.quit();

    // The same one again keeps his choice.
    let mock = product("");
    store(&mock, Presence::Invisible, false);
    let vault = Vault::new(mock.data());
    vault.save(&MockService::session()).unwrap();
    fs::write(risk_file(&mock), [1]).unwrap();
    let (_host, window) = start(&mock);
    window.wait_note(Stage::Held, Note::Interrupted);
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    window.wait_social("announced", |s| s.shown == Shown::Invisible);
    mock.quit();
}

/// Another program can read it but nobody can write or delete it.
fn block(path: &std::path::Path) -> File {
    let mut options = OpenOptions::new();
    options.read(true).share_mode(1).open(path).unwrap()
}

fn a_choice_that_cannot_be_forgotten_stops_a_new_sign_in() {
    let mock = product(",signed_in=1");
    store(&mock, Presence::Invisible, false);
    let (_host, window) = start(&mock);
    window.wait_social("announced", |s| s.shown == Shown::Invisible);
    let reader = block(&settings_file(&mock));
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    assert!(!session_file(&mock).exists());
    let states = sent(&mock).0;
    window.send(&UiMsg::StartQr);
    window.wait_note(Stage::Out, Note::NotStored);
    assert!(!session_file(&mock).exists());
    assert_eq!(sent(&mock).0, states);
    drop(reader);
    window.send(&UiMsg::StartQr);
    window.wait_stage(Stage::In);
    assert_eq!(stored(&mock), Some(Presence::Unset as u8));
    std::thread::sleep(2 * SECOND);
    assert_eq!(sent(&mock).0, states);
    mock.quit();
}

// --- List ---

fn a_long_list_and_a_slow_window() {
    let mock = product(",signed_in=1,presence=invisible,friends=2500,friend_churn=2000");
    set_kind(&mock, "sleepy");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.look(Look::Friends);
    wait_for("list", 6 * LONG, || {
        window.lists().contains(&Some(2_500)).then_some(())
    });
    assert_ne!(query(&mock) & control::SOCIAL_LIST, 0);
    std::thread::sleep(5 * SECOND);
    assert!(window.proc.alive() && !mock.host_log_has("ui.hangs"));

    let (mock, _host, window) = begin_invisible(",friends=2500,friend_churn=2000");
    window.look(Look::Friends);
    wait_for("list", LONG, || (!window.lists().is_empty()).then_some(()));
    let before = window.lists().len();
    std::thread::sleep(6 * SECOND);
    let more = window.lists().len() - before;
    assert!((2..=4).contains(&more), "{more} lists in 6 s");
    window.look(Look::Nothing);
    std::thread::sleep(2 * SECOND);
    let quiet = window.messages().len();
    std::thread::sleep(3 * SECOND);
    assert_eq!(window.messages().len(), quiet, "nobody looks");
    mock.quit();
}

fn single_rows() {
    let (mock, _host, window) = begin_invisible(",friends=300,friend_churn=5");
    window.look(Look::Friends);
    let rows = || {
        let is = |msg: &HostMsg| matches!(msg, HostMsg::Friend(_));
        window.messages().iter().filter(|msg| is(msg)).count()
    };
    wait_for("rows", LONG, || (rows() >= 10).then_some(()));
    // One when it looked, and one because everybody has got a state.
    assert!(window.lists().len() <= 2);
    mock.quit();
}

/// The sign-in is there, but there is no list for the window.
fn less_reach() {
    let mock = product(",signed_in=1,friends=20,social=read,presence=online");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    let social = window.wait_social("reach", |s| s.reach == SocialReach::Read);
    assert!(social.can == 0 && social.link == LinkState::Off);
    window.look(Look::Chat(friend(1)));
    window.wait_chat("refusal", |_, end| end == CHAT_RESET | CHAT_FAILED);
    wait_for("list", LONG, || {
        (window.lists() == [Some(20)]).then_some(())
    });
    assert_eq!(window.wait_said(window.say(friend(1), "Hi")), (OFF, 0));
    mock.quit();

    let mock = product(",signed_in=1,friends=20,social=none,presence=online");
    let (_host, window) = start(&mock);
    window.wait_stage(Stage::In);
    window.look(Look::Friends);
    std::thread::sleep(3 * SECOND);
    assert!(window.lists().is_empty());
    assert!(window.social().unwrap().reach == SocialReach::None);
    mock.quit();

    // The gates are shut: chats can be read, and nothing goes out.
    let mock = product(",signed_in=1,friends=20,social=link,presence=online,offline_msgs=2");
    let (_host, window) = start(&mock);
    window.wait_social("link", |s| s.link == LinkState::Ready && s.can == 0);
    window.wait_unread(&[(friend(1), 2)]);
    window.look(Look::Chat(friend(1)));
    window.wait_chat("history", |lines, _| lines.len() == 50);
    assert_eq!(window.wait_said(window.say(friend(1), "Hi")), (OFF, 0));
    window.choose(Presence::Online);
    std::thread::sleep(2 * SECOND);
    mock.quit();
    assert_eq!(sent(&mock), (0, 0));

    let mock = product(",signed_in=1,friends=20,link=fail,presence=online");
    let (_host, window) = start(&mock);
    window.wait_social("no link", |s| s.link == LinkState::Failed);
    assert_eq!(count(&mock, "social.link ok=false"), 1);
    // "Try again" is the same order once more, and is answered each time.
    for n in 1..=2 {
        window.look(Look::Chat(friend(1)));
        wait_for("refusal", LONG, || {
            let failed = |msg: &&HostMsg| matches!(msg, HostMsg::Chat { flags, .. } if *flags == CHAT_RESET | CHAT_FAILED);
            (window.messages().iter().filter(failed).count() == n).then_some(())
        });
    }
    assert_eq!(
        window.wait_said(window.say(friend(1), "Hi")),
        (SIGNED_OUT, 0)
    );
    mock.quit();
    assert_eq!(sent(&mock), (0, 0));
}

// --- Chat ---

fn a_chat() {
    let (mock, _host, window) = begin_invisible(",friends=5,offline_msgs=7");
    window.wait_unread(&[(friend(1), 7)]);
    window.look(Look::Chat(friend(1)));
    let lines = window.wait_chat("history", |_, end| {
        end == CHAT_RESET | CHAT_COMPLETE | CHAT_OLDER
    });
    assert_eq!(lines.len(), 50);
    assert!(lines.is_sorted_by(|a, b| (a.0, a.1) < (b.0, b.1)));
    assert_ne!(query(&mock) & control::SOCIAL_CHAT, 0);
    for want in [100, 127] {
        window.send(&UiMsg::Older { friend: friend(1) });
        window.wait_chat("older lines", |lines, _| lines.len() == want);
    }
    window.wait_chat("the beginning", |_, end| end == CHAT_COMPLETE);
    window.send(&UiMsg::Older { friend: friend(1) });

    let request = window.say(friend(1), "Hello");
    assert_eq!(window.wait_said(request), (SENT, 0));
    // The line first, then its fate.
    let messages = window.messages();
    let own = |msg: &HostMsg| match msg {
        HostMsg::Chat { lines, .. } => lines.iter().any(|l| l.text.as_bytes() == b"Hello"),
        _ => false,
    };
    let fate = |msg: &HostMsg| matches!(msg, HostMsg::Said { .. });
    assert!(messages.iter().position(own).unwrap() < messages.iter().position(fate).unwrap());
    assert_eq!(count(&mock, "social.said result=1 "), 1);

    window.wait_unread(&[(friend(1), 7)]);
    window.send(&UiMsg::Seen { friend: friend(1) });
    window.wait_unread(&[]);
    // Also for the server.
    window.look(Look::Friends);
    window.send(&UiMsg::Seen { friend: friend(1) });
    assert_eq!(query(&mock) & control::SOCIAL_REQUEST, 0);

    // A long text and a very short one, to a friend whose chat is not open.
    std::thread::sleep(SECOND);
    let request = window.say(friend(3), &"\u{e4}".repeat(1_000));
    assert_eq!(window.wait_said(request), (SENT, 0));
    // One per second.
    std::thread::sleep(SECOND);
    let requests = [window.say(friend(3), "a"), window.say(friend(3), "b")];
    assert_eq!(window.wait_said(requests[0]), (SENT, 0));
    assert_eq!(window.wait_said(requests[1]), (SayWhy::TooFast as u8, 0));
    std::thread::sleep(SECOND);
    assert_eq!(
        window.wait_said(window.say(friend(77), "a")),
        (SayWhy::NotFriend as u8, 0)
    );
    assert_eq!(sent(&mock), (1, 3));
    // Friend 24 has only asked to be one.
    mock.quit();
    mock.assert_logs_clean();
}

fn new_messages() {
    let (mock, _host, window) = begin_invisible(",friends=3,chat_every_ms=1500");
    let counted = |least| {
        wait_for("count", LONG, || {
            window
                .unread()
                .first()
                .filter(|(_, n)| *n >= least)
                .copied()
        })
    };
    assert_eq!(counted(2).0, friend(1));
    let is_line = |msg: &HostMsg| matches!(msg, HostMsg::Chat { .. });
    assert!(!window.messages().iter().any(is_line), "its chat is closed");
    window.look(Look::Chat(friend(1)));
    window.wait_chat("history", |lines, _| !lines.is_empty());
    let before = window.chat().0.len();
    let lines = window.wait_chat("new lines", |lines, _| lines.len() >= before + 2);
    assert!(lines.is_sorted_by(|a, b| (a.0, a.1) < (b.0, b.1)));
    let count = window.unread()[0].1;
    counted(count + 1);
    // Another chat gets none of them.
    window.look(Look::Chat(friend(2)));
    window.wait_chat("other history", |lines, _| {
        lines
            .iter()
            .any(|line| line.3.starts_with("A long message"))
    });
    let before = window.chat().0.len();
    std::thread::sleep(4 * SECOND);
    assert_eq!(window.chat().0.len(), before);

    // Notices of both kinds are allowed here. That nothing breaks is all that can be seen.
    window.send(&UiMsg::Own(Own::Notices(Notify::Name)));
    window.wait_social("notices", |s| s.notify == Notify::Name);
    std::thread::sleep(6 * SECOND);
    window.send(&UiMsg::Own(Own::Notices(Notify::Off)));
    window.wait_social("no notices", |s| s.notify == Notify::Off);
    mock.quit();
    mock.assert_logs_clean();
}

/// What happens on the user's other devices, and what is no message.
fn news_and_other_devices() {
    let extra = ",friends=3,offline_msgs=4,read_ms=4000,news_ms=4000,request_ms=4000,quiet=1";
    let (mock, _host, window) = begin_invisible(extra);
    window.wait_unread(&[(friend(1), 4)]);
    window.look(Look::Friends);
    wait_for("list", LONG, || {
        (window.lists().last()? == &Some(3)).then_some(())
    });
    window.wait_unread(&[]);
    window.wait_social("news", |s| s.news);
    // Somebody new on the list.
    wait_for("list", LONG, || {
        (window.lists().last()? == &Some(4)).then_some(())
    });
    // The page about them switches the mark off.
    let web = open_view(&mock, &window, Page::News, 0);
    window.wait_social("no news", |s| !s.news);
    std::thread::sleep(2 * SECOND);
    assert!(!window.social().unwrap().news);
    web.order("close");
    mock.quit();
}

fn a_gap_is_filled() {
    let (mock, _host, window) = begin_invisible(",friends=3,chat_every_ms=800,link=gap");
    window.look(Look::Chat(friend(1)));
    wait_for("gaps", LONG, || {
        (count(&mock, "social.gap") >= 2).then_some(())
    });
    let new = |text: &str| -> Option<usize> { text.strip_prefix("New message ")?.parse().ok() };
    window.wait_chat("every message", |lines, _| {
        let numbers: Vec<_> = lines.iter().filter_map(|line| new(&line.3)).collect();
        numbers.len() >= 6 && numbers.windows(2).all(|pair| pair[1] == pair[0] + 1)
    });
    mock.quit();
}

/// Hundreds of lines while the window sleeps.
fn a_flood_of_messages() {
    let mock = product(",signed_in=1,presence=invisible,friends=2,chat_every_ms=2");
    set_kind(&mock, "sleepy");
    let (_host, window) = start(&mock);
    window.look(Look::Chat(friend(1)));
    wait_for("lines", 3 * LONG, || {
        (!window.chat().0.is_empty()).then_some(())
    });
    std::thread::sleep(8 * SECOND);
    assert!(window.proc.alive() && !mock.host_log_has("ui.hangs"));
    let (lines, _) = window.chat();
    assert!(lines.is_sorted_by(|a, b| (a.0, a.1) < (b.0, b.1)));
}

/// Exactly one text goes out, whatever becomes of it.
fn every_fate_of_a_text() {
    for (chat, want) in [
        ("ok", (SENT, 0)),
        ("changed", (SENT, 0)),
        ("limited", (SayWhy::Limited as u8, 84)),
        ("not-friend", (SayWhy::NotFriend as u8, 15)),
        ("fail", (SayWhy::Failed as u8, 10)),
        ("silent", (UNKNOWN, 0)),
    ] {
        let (mock, _host, window) = begin_invisible(&format!(",friends=3,chat={chat}"));
        window.look(Look::Chat(friend(3)));
        window.wait_chat("history", |_, end| end & CHAT_COMPLETE != 0);
        let request = window.say(friend(3), "Hi");
        if chat == "silent" {
            wait_for("open request", LONG, || {
                (query(&mock) & control::SOCIAL_REQUEST != 0).then_some(())
            });
            std::thread::sleep(SECOND);
            let next = window.say(friend(3), "Hi again");
            assert_eq!(window.wait_said(next), (SayWhy::TooFast as u8, 0));
        }
        assert_eq!(window.wait_said(request), want, "{chat}");
        std::thread::sleep(SECOND);
        assert_eq!(window.said(request).len(), 1, "{chat}");
        assert_eq!(sent(&mock), (1, 1), "{chat}");
        if chat == "changed" {
            let own = |line: &Text| line.2 && line.3 == "Hi (changed)";
            assert!(window.chat().0.iter().any(own));
        }
        if chat == "limited" {
            let next = window.say(friend(3), "Hi again");
            assert_eq!(window.wait_said(next), (SayWhy::Limited as u8, 0));
            assert_eq!(sent(&mock), (1, 1));
        }
        mock.quit();
        mock.assert_logs_clean();
    }
}

fn a_lost_connection_with_an_open_text() {
    let (mock, _host, window) = begin_invisible(",friends=3,chat=silent,kick=3");
    window.look(Look::Chat(friend(3)));
    let request = window.say(friend(3), "Hi");
    assert_eq!(window.wait_said(request), (UNKNOWN, 0));
    let social = window.wait_social("lost", |s| s.link == LinkState::Off);
    assert!(social.shown == Shown::Nothing && social.own == Presence::Invisible);
    assert_eq!(
        window.wait_said(window.say(friend(3), "Hi")),
        (SIGNED_OUT, 0)
    );
    assert_eq!(sent(&mock), (1, 1));
    // It comes back by itself, with the state but without the text.
    wait_for("second logon", 80 * SECOND, || {
        (count(&mock, "core.log_on") == 2).then_some(())
    });
    window.wait_social("announced", |s| s.shown == Shown::Invisible);
    assert_eq!(sent(&mock), (2, 1));
}

fn a_killed_window_with_an_open_text() {
    let (mock, _host, window) = begin_invisible(",friends=3,chat=silent");
    window.look(Look::Chat(friend(3)));
    let request = window.say(friend(3), "Hi");
    wait_for("text", LONG, || (sent(&mock).1 == 1).then_some(()));
    window.proc.kill();
    mock.wait_state("ready", |s| s.state == CoreState::Ready);
    wait_for("end of the window", LONG, || {
        mock.host_log_has("ui.exited").then_some(())
    });
    mock.show();
    let next = wait_window(&mock, Some(&window));
    next.wait_social("greeting", |s| s.shown == Shown::Invisible);
    assert_eq!(query(&mock) & control::SOCIAL_CHAT, 0);
    std::thread::sleep(2 * SECOND);
    assert!(next.said(request).is_empty());
    assert_eq!(sent(&mock), (1, 1));
    mock.quit();
    assert_eq!(sent(&mock), (2, 1));
}

/// A text that waits in the same moment is dropped, or sent once.
fn a_text_and_an_end_in_the_same_tick() {
    for how in ["quit", "sign-out", "takeover", "session", "close"] {
        for silent in [false, true] {
            let chat = if silent { "silent" } else { "ok" };
            let (mock, host, window) = begin_invisible(&format!(",friends=3,chat={chat}"));
            window.look(Look::Chat(friend(3)));
            window.wait_chat("history", |_, end| end & CHAT_COMPLETE != 0);
            let steam = (how == "takeover").then(|| mock.start_fake_steam());
            let request = window.say(friend(3), "Hi");
            let begin = Instant::now();
            match how {
                "quit" => window.send(&UiMsg::Quit),
                "sign-out" => window.send(&UiMsg::SignOut),
                "session" => assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0)),
                "close" => window.close(),
                _ => {}
            }
            match how {
                "sign-out" => {
                    window.wait_note(Stage::Out, Note::None);
                    let (why, _) = window.wait_said(request);
                    let texts = sent(&mock).1;
                    match why {
                        SIGNED_OUT => assert_eq!(texts, 0),
                        _ => assert!(texts == 1 && why == if silent { UNKNOWN } else { SENT }),
                    }
                }
                "close" => std::thread::sleep(2 * SECOND),
                "takeover" => {
                    wait_for("core to close", TAKEOVER, || {
                        mock.host_log_has("core.closed").then_some(())
                    });
                    assert!(begin.elapsed() < 5 * SECOND, "{:?}", begin.elapsed());
                    mock.wait_parked(&host, ParkReason::StockSteam, LONG);
                }
                _ => assert_eq!(host.exit_code(LONG), Some(0)),
            }
            assert!(sent(&mock).1 <= 1, "{how}");
            assert!(window.said(request).len() <= 1);
            assert!(!mock.host_log_has("host.watchdog"));
            let texts = sent(&mock).1;
            drop(steam);
            if mock.window().is_some() {
                mock.quit();
            }
            // Never in another process.
            let _host = signed_in_or_out(&mock);
            std::thread::sleep(2 * SECOND);
            assert_eq!(sent(&mock).1, texts, "{how}");
        }
    }
}

fn signed_in_or_out(mock: &Mock) -> Proc {
    mock.start_ready(&["--tray"])
}

/// A Quit waits 2 s for the fate of a text, a takeover does not.
fn ends_with_open_requests() {
    let (mock, host, window) = begin_invisible(",friends=3,chat=silent");
    let request = window.say(friend(3), "Hi");
    wait_for("text", LONG, || (sent(&mock).1 == 1).then_some(()));
    let begin = Instant::now();
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));
    let took = begin.elapsed();
    assert!((2 * SECOND..5 * SECOND).contains(&took), "{took:?}");
    assert_eq!(window.said(request), [(UNKNOWN, 0)]);
    assert_eq!(sent(&mock), (2, 1));

    let (mock, host, window) = begin_invisible(",friends=3,chat=silent");
    window.say(friend(3), "Hi");
    window.look(Look::Chat(friend(1)));
    wait_for("text", LONG, || (sent(&mock).1 == 1).then_some(()));
    let (_steam, _parked) = take_over(&mock, &host, "open text");
    let (ms, done) = log_off(&mock);
    assert!(done && ms < 1_000, "{ms}");
    assert_eq!(sent(&mock), (1, 1));
}

fn killed_inside_each_group_of_calls() {
    for hang in ["friends", "link", "say"] {
        let mut mock = product(&format!(
            ",signed_in=1,presence=invisible,friends=5,hang={hang}"
        ));
        let (host, window) = start(&mock);
        window.wait_stage(Stage::In);
        match hang {
            "friends" => window.look(Look::Friends),
            "say" => {
                window.wait_social("announced", |s| s.shown == Shown::Invisible);
                // The mark for the calls before this one has to be another one.
                wait_risk_gone(&mock);
                window.say(friend(3), "Hi");
            }
            _ => {}
        }
        wait_for("mark", LONG, || {
            (fs::read(risk_file(&mock)).ok()? == [5]).then_some(())
        });
        wait_stuck(&mock);
        host.kill();
        let before = sent(&mock);
        mock.set(",hang=none");

        let _host = mock.start_ready(&[]);
        let next = wait_window(&mock, Some(&window));
        next.wait_stage(Stage::In);
        next.look(Look::Friends);
        std::thread::sleep(2 * SECOND);
        let social = next.social().unwrap();
        assert!(
            social.reach == SocialReach::None && social.can == 0,
            "{hang}"
        );
        assert_eq!(count(&mock, "social.blocked"), 1);
        assert_eq!(sent(&mock), before);
        assert!(!risk_file(&mock).exists() && next.lists().is_empty());
        mock.quit();
        let _host = signed_in_tray(&mock);
        wait_for("next try", LONG, || {
            (sent(&mock).0 == before.0 + 1).then_some(())
        });
        mock.quit();
    }
}

fn windows_leak_nothing() {
    let (mock, host, first) = begin_invisible(",friends=100,friend_churn=10");
    first.close();
    let mut last = first;
    let mut handles = 0;
    for n in 0..50 {
        mock.show();
        let window = wait_window(&mock, Some(&last));
        window.look(if n % 2 == 0 {
            Look::Friends
        } else {
            Look::Chat(friend(1))
        });
        wait_for("list", LONG, || (!window.lists().is_empty()).then_some(()));
        window.close();
        wait_for("end of the window", LONG, || {
            (count(&mock, " ui.exited ") == n + 2).then_some(())
        });
        last = window;
        if n == 9 {
            std::thread::sleep(SECOND);
            handles = host.handles();
        }
    }
    // A leak would be one for each of the 40 windows since. Windows itself opens a few now and then:
    // over 200 windows the number stayed the same but for 2.
    wait_for("leak check", LONG, || {
        (host.handles() <= handles + 8).then_some(())
    });
    assert_eq!(
        query(&mock) & (control::SOCIAL_LIST | control::SOCIAL_CHAT),
        0
    );
    mock.quit();
}

/// With the link, and nothing else to do.
fn the_tray_stays_quiet() {
    let mock = product(",signed_in=1,friends=300,friend_churn=5,presence=invisible");
    let _host = signed_in_tray(&mock);
    wait_for("announced", LONG, || (sent(&mock).0 == 1).then_some(()));
    wait_risk_gone(&mock);
    let want = control::SOCIAL_LINK_READY | control::SOCIAL_ANNOUNCED;
    assert_eq!(query(&mock), want);
    let before = mock.core_wakes();
    std::thread::sleep(11 * SECOND);
    let wakes = mock.core_wakes() - before;
    assert!((8..=11).contains(&wakes), "{wakes} in 11 s");
    mock.quit();
}

/// As in the benchmark, but the window does not answer.
fn an_open_chat_stays_quiet() {
    let extra = ",apps=20,friends=300,friend_churn=5,chat_every_ms=5000";
    let (mock, _host, window) = begin_invisible(extra);
    window.look(Look::Chat(friend(1)));
    window.wait_chat("history", |_, end| end & CHAT_COMPLETE != 0);
    wait_risk_gone(&mock);
    let before = mock.wakes();
    std::thread::sleep(20 * SECOND);
    let after = mock.wakes();
    let (main, core) = (after.0 - before.0, after.1 - before.1);
    println!("an_open_chat_stays_quiet: fs-main {main}, fs-core {core} in 20 s");
    assert!(main + core <= 100, "{main} and {core} in 20 s");
    mock.quit();
}

// --- Web program ---

#[track_caller]
fn wait_web_state(window: &Window, state: WebState, why: WebWhy) {
    let what = format!("web state {}", state as u8);
    wait_for(&what, LONG, || {
        window
            .social()
            .filter(|s| s.web == state && s.web_why == why)
            .map(drop)
    });
}

#[track_caller]
fn open_view(mock: &Mock, window: &Window, page: Page, id: u32) -> Web {
    forget_web(mock);
    window.open(page, id);
    let web = wait_web(mock);
    let state = match page {
        Page::Cart => WebState::Payment,
        _ => WebState::Open,
    };
    wait_web_state(window, state, WebWhy::None);
    web
}

#[track_caller]
fn wait_no_view(mock: &Mock) {
    wait_for("no view", LONG, || {
        (query(mock) & control::SOCIAL_WEB == 0).then_some(())
    });
    assert!(!web_folder(mock).exists());
}

fn gone(proc: &Proc) {
    assert!(proc.exit_code(LONG).is_some());
}

fn a_view() {
    std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--nothing");
    std::env::set_var("WebView2_Release_Channel", "1");
    // No sign-in, and it goes on without a window.
    let mock = product(",friends=3");
    let (host, window) = start(&mock);
    let web = open_view(&mock, &window, Page::StoreApp, 10);
    web.wait_seen("private open:2:10 ");
    assert!(!web.environment().to_uppercase().contains("WEBVIEW2_"));
    let line = web.proc.command_line();
    let end = format!("--link --instance={}", mock.instance());
    assert!(line.ends_with(&end), "{line}");
    assert_ne!(query(&mock) & control::SOCIAL_WEB, 0);
    window.open(Page::Market, 0);
    web.wait_seen("open:6:0 focus ");
    // Only to the front: the page must not be loaded again.
    window.send(&UiMsg::WebFront);
    web.wait_seen("open:6:0 focus focus ");
    // A door loads its page, also the last one: the user may have gone on from there.
    window.open(Page::Market, 0);
    web.wait_seen("focus focus open:6:0 focus ");
    window.close();
    std::thread::sleep(SECOND);
    assert!(web.proc.alive());

    // It opens our window at the right place.
    web.order("friends");
    let next = wait_window(&mock, Some(&window));
    next.wait("place", |msg| *msg == HostMsg::Show(Show::Friends));
    web.order("game");
    std::thread::sleep(SECOND);
    let shows = |msg: &&HostMsg| matches!(msg, HostMsg::Show(_));
    let first = next.messages().iter().filter(shows).count();
    std::thread::sleep(2 * SECOND);
    web.order("game");
    next.wait("game", |msg| *msg == HostMsg::Show(Show::Game(10)));
    assert!(next.messages().iter().filter(shows).count() > first || first == 2);
    // Closed by the user.
    web.order("close");
    wait_web_state(&next, WebState::Closed, WebWhy::None);
    wait_no_view(&mock);
    assert!(mock.host_log_has("web.ended code=0 "));
    assert!(mock.host_log_has("web.wiped ok=true "));
    mock.quit();
    assert_eq!(host.exit_code(LONG), Some(0));
    mock.assert_logs_clean();
}

fn views_that_fail() {
    for (kind, order, why) in [
        ("wrong", "", WebWhy::Protocol),
        ("", "crash", WebWhy::Crashed),
        ("", "fail", WebWhy::NoRuntime),
        ("child", "crash", WebWhy::Crashed),
        ("silent", "", WebWhy::Protocol),
    ] {
        let mock = product("");
        set_web_kind(&mock, kind);
        let (_host, window) = start(&mock);
        forget_web(&mock);
        window.open(Page::Store, 0);
        // The one with the wrong number can be gone before anybody looks.
        let web = (kind != "wrong").then(|| wait_web(&mock));
        if let Some(web) = web.as_ref().filter(|_| !order.is_empty()) {
            wait_web_state(&window, WebState::Open, WebWhy::None);
            web.order(order);
        }
        wait_web_state(&window, WebState::Failed, why);
        web.iter().for_each(|web| gone(&web.proc));
        wait_no_view(&mock);
        let child = web
            .as_ref()
            .filter(|_| kind == "child")
            .and_then(Web::child);
        assert!(child.is_none_or(|child| child.exit_code(SECOND).is_some()));
        wait_web_state(&window, WebState::Failed, why);
        // Another click is another try.
        set_web_kind(&mock, "");
        let web = open_view(&mock, &window, Page::Store, 0);
        assert!(web.proc.alive());
        mock.quit();
        gone(&web.proc);
        assert!(!web_folder(&mock).exists());
        mock.assert_logs_clean();
    }
}

/// Every process of the view and its folder are gone after each kind of end.
fn ends_with_a_view() {
    for how in [
        "quit",
        "sign-out",
        "takeover",
        "watchdog",
        "session",
        "kill",
        "stubborn-quit",
        "stubborn-sign-out",
    ] {
        let hang = match how {
            "watchdog" => ",close_hang=1",
            _ => "",
        };
        let mock = product(&format!(",signed_in=1,friends=3{hang}"));
        let kind = match how.starts_with("stubborn") {
            true => "child stubborn",
            false => "child",
        };
        set_web_kind(&mock, kind);
        let (host, window) = start(&mock);
        window.wait_stage(Stage::In);
        let web = open_view(&mock, &window, Page::Store, 0);
        let child = web.child().unwrap();
        assert!(web_folder(&mock).exists() && child.alive());
        match how {
            "quit" | "stubborn-quit" => {
                window.send(&UiMsg::Quit);
                assert_eq!(host.exit_code(LONG), Some(0));
            }
            "session" => {
                assert_eq!(mock.send(WM_ENDSESSION, 1), Some(0));
                assert_eq!(host.exit_code(LONG), Some(0));
            }
            "sign-out" | "stubborn-sign-out" => {
                window.send(&UiMsg::SignOut);
                window.wait_note(Stage::Out, Note::None);
                wait_no_view(&mock);
            }
            "kill" => {
                host.kill();
                gone(&web.proc);
                gone(&child);
                assert!(web_folder(&mock).exists());
                let _host = mock.start_ready(&["--tray"]);
                wait_no_view(&mock);
            }
            _ => {
                let _steam = mock.start_fake_steam();
                mock.wait_parked(&host, ParkReason::StockSteam, LONG);
                assert_eq!(mock.host_log_has("host.watchdog"), how == "watchdog");
                wait_no_view(&mock);
            }
        }
        gone(&web.proc);
        // Windows counts it out of the job a moment before its handle says so.
        assert!(child.exit_code(SECOND).is_some(), "{how}");
        assert!(!web_folder(&mock).exists(), "{how}");
        if mock.window().is_some() {
            mock.quit();
        }
        mock.assert_logs_clean();
    }
}

fn a_payment_page_is_not_ended_by_us() {
    // Held, and a lost connection, change nothing.
    for (kick, stage) in [(6, Stage::Held), (3, Stage::In)] {
        let mock = product(&format!(",signed_in=1,kick={kick}"));
        let (host, window) = start(&mock);
        let web = open_view(&mock, &window, Page::Cart, 0);
        mock.wait_state("out", |s| s.logon == Logon::Out);
        window.wait_stage(stage);
        std::thread::sleep(SECOND);
        assert!(web.proc.alive());
        let denied = |n| {
            wait_for("denial", LONG, || {
                (window.denials(Denial::Payment) == n).then_some(())
            });
        };
        window.send(&UiMsg::SignOut);
        denied(1);
        window.send(&UiMsg::Quit);
        denied(2);
        mock.menu(MENU_QUIT);
        denied(3);
        assert_eq!(count(&mock, "host.quit_denied why=payment"), 2);
        assert_eq!(window.view().map(|view| view.stage), Some(stage));

        // A takeover is never denied, and the Quit from before does not count.
        let _steam = mock.start_fake_steam();
        let parked = mock.wait_parked(&host, ParkReason::StockSteam, LONG);
        gone(&web.proc);
        wait_no_view(&mock);

        // While parked.
        let window = wait_window(&mock, Some(&window));
        window.wait_social("greeting", |_| true);
        let web = open_view(&mock, &window, Page::Cart, 0);
        let quit = mock.start(&["--quit"]);
        assert_eq!(quit.exit_code(LONG), Some(3));
        assert!(parked.alive() && web.proc.alive());
        assert_eq!(window.denials(Denial::Payment), 1);
        // The payment is over.
        web.order("store");
        wait_web_state(&window, WebState::Open, WebWhy::None);
        mock.quit();
        gone(&web.proc);
        assert!(!web_folder(&mock).exists());
    }
}

/// Nothing but `Focus` goes out, and the mark for news stays until its page is really open.
fn a_payment_page_is_not_replaced() {
    let (mock, _host, window) = begin(",news_ms=1000");
    window.wait_social("news", |s| s.news);
    let web = open_view(&mock, &window, Page::Cart, 0);
    web.wait_seen("open:3:0 ");
    window.open(Page::News, 0);
    web.wait_seen("open:3:0 focus ");
    window.send(&UiMsg::WebFront);
    web.wait_seen("open:3:0 focus focus ");
    window.open(Page::Store, 0);
    web.wait_seen("open:3:0 focus focus focus ");
    let social = window.social().unwrap();
    assert!(social.news && social.web == WebState::Payment);

    // A click that waits and comes to nothing.
    let reader = block(&web_folder(&mock).join("EBWebView").join("Cookies"));
    web.order("close");
    wait_web_state(&window, WebState::Failed, WebWhy::Disk);
    window.open(Page::News, 0);
    wait_web_state(&window, WebState::Starting, WebWhy::None);
    wait_web_state(&window, WebState::Failed, WebWhy::Disk);
    assert!(window.social().unwrap().news);
    // And one that waits and is opened.
    forget_web(&mock);
    window.open(Page::News, 0);
    wait_web_state(&window, WebState::Starting, WebWhy::None);
    drop(reader);
    wait_web(&mock).wait_seen("open:10:0 ");
    window.wait_social("no news", |s| !s.news);
    mock.quit();
}

fn a_folder_in_use_blocks_the_next_view() {
    let mock = product("");
    let (_host, window) = start(&mock);
    let web = open_view(&mock, &window, Page::Store, 0);
    let reader = block(&web_folder(&mock).join("EBWebView").join("Cookies"));
    web.order("close");
    wait_web_state(&window, WebState::Failed, WebWhy::Disk);
    assert!(mock.host_log_has("web.wiped ok=false "));
    assert_ne!(query(&mock) & control::SOCIAL_WEB, 0);
    forget_web(&mock);
    window.open(Page::Store, 0);
    wait_web_state(&window, WebState::Starting, WebWhy::None);
    wait_web_state(&window, WebState::Failed, WebWhy::Disk);
    // The newest click counts, as soon as the way is free.
    window.open(Page::Store, 0);
    window.open(Page::Market, 0);
    wait_web_state(&window, WebState::Starting, WebWhy::None);
    drop(reader);
    let web = wait_web(&mock);
    web.wait_seen("open:6:0 ");
    assert!(!web.seen().contains("open:1:0"));
    mock.quit();
}

fn a_kept_web_sign_in() {
    let (mock, host, window) = begin("");
    assert!(!window.social().unwrap().keep);
    window.send(&UiMsg::Own(Own::KeepWeb(true)));
    window.wait_social("switch", |s| s.keep);
    let web = open_view(&mock, &window, Page::Store, 0);
    web.wait_seen("kept ");
    web.order("close");
    wait_no_view(&mock);
    assert!(kept_folder(&mock).exists());
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));
    assert!(kept_folder(&mock).exists(), "also after a Quit");

    let _host = mock.start_ready(&[]);
    let window = wait_window(&mock, Some(&window));
    window.wait_social("switch", |s| s.keep);
    let web = open_view(&mock, &window, Page::Store, 0);
    // Switched off while it is open, and on again too early.
    window.send(&UiMsg::Own(Own::KeepWeb(false)));
    window.wait_social("switch", |s| !s.keep);
    window.send(&UiMsg::Own(Own::KeepWeb(true)));
    std::thread::sleep(SECOND);
    assert!(!window.social().unwrap().keep && kept_folder(&mock).exists());
    web.order("close");
    wait_for("kept folder to go", LONG, || {
        (!kept_folder(&mock).exists()).then_some(())
    });

    window.send(&UiMsg::Own(Own::KeepWeb(true)));
    window.wait_social("switch", |s| s.keep);
    let web = open_view(&mock, &window, Page::Store, 0);
    window.wait_stage(Stage::In);
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    gone(&web.proc);
    wait_for("kept folder to go", LONG, || {
        (!kept_folder(&mock).exists()).then_some(())
    });
    assert!(!window.social().unwrap().keep);
    mock.quit();
    mock.assert_logs_clean();
}

/// Its own window, with no browser in it.
fn the_real_web_program() {
    let mock = product_with_real_web(",signed_in=1");
    let (host, window) = start(&mock);
    window.wait_stage(Stage::In);
    for page in [Page::Store, Page::Market] {
        window.open(page, 0);
        wait_web_state(&window, WebState::Open, WebWhy::None);
    }
    window.open(Page::Cart, 0);
    wait_web_state(&window, WebState::Payment, WebWhy::None);
    window.send(&UiMsg::SignOut);
    wait_for("denial", LONG, || {
        (window.denials(Denial::Payment) == 1).then_some(())
    });
    // We never leave that page. The user does.
    window.open(Page::Store, 0);
    std::thread::sleep(SECOND);
    let web = window.social().unwrap().web;
    assert!(web == WebState::Payment);
    close_real_view(&mock);
    wait_web_state(&window, WebState::Closed, WebWhy::None);
    wait_no_view(&mock);
    window.open(Page::Store, 0);
    wait_web_state(&window, WebState::Open, WebWhy::None);
    window.send(&UiMsg::SignOut);
    window.wait_note(Stage::Out, Note::None);
    wait_web_state(&window, WebState::Closed, WebWhy::None);
    wait_no_view(&mock);
    window.open(Page::Store, 0);
    wait_web_state(&window, WebState::Open, WebWhy::None);
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));
    assert_eq!(count(&mock, "web.ended code=0 "), 3);
    assert!(!web_folder(&mock).exists());
    mock.assert_logs_clean();
}

/// The browser part of Windows with a page that is built in. Nothing is loaded from anywhere.
fn the_real_browser() {
    let mock = product_with_real_web(",web=selftest");
    let (host, window) = start(&mock);
    window.open(Page::Store, 0);
    let state = wait_for("browser", 2 * LONG, || {
        window
            .social()
            .map(|s| (s.web, s.web_why))
            .filter(|(web, _)| !matches!(web, WebState::Starting | WebState::Closed))
    });
    // On GitHub's machines the browser does not find our window on the hidden desktop of the tests
    // (error 1400). There the benchmark opens the same page through the host, on the normal one.
    let hidden = std::env::var_os("GITHUB_ACTIONS").is_some()
        && state == (WebState::Failed, WebWhy::Create)
        && mock
            .log("web.log")
            .contains("web.create_failed code=2147943800");
    if hidden || state == (WebState::Failed, WebWhy::NoRuntime) {
        println!("the_real_browser: NOT MEASURED on this machine");
    } else {
        let (web, why) = (state.0 as u8, state.1 as u8);
        assert!(
            state == (WebState::Open, WebWhy::None),
            "state {web}, why {why}"
        );
        assert!(web_folder(&mock).exists());
    }
    window.send(&UiMsg::Quit);
    assert_eq!(host.exit_code(LONG), Some(0));
    assert!(!web_folder(&mock).exists());
    mock.assert_logs_clean();
}

// --- Privacy ---

fn nothing_about_friends_leaves_the_pipe() {
    let nanos = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_nanos();
    let marker = format!("zqtext{nanos:x}");
    let (mock, host, window) = begin_invisible(",friends=20,chat_every_ms=900,offline_msgs=2");
    window.look(Look::Friends);
    wait_for("list", LONG, || (!window.lists().is_empty()).then_some(()));
    let mut secrets = vec![marker.clone().into_bytes(), b"New message 1".to_vec()];
    for msg in window.messages() {
        if let HostMsg::FriendRows { rows, .. } = msg {
            for row in friend_rows(rows.as_bytes()).unwrap() {
                for text in [row.name, row.nick] {
                    if text.len() >= 8 {
                        secrets.push(text.as_bytes().to_vec());
                    }
                }
                secrets.push(row.id.to_string().into_bytes());
                if row.avatar != [0; 20] {
                    let hex: String = row.avatar.iter().map(|b| format!("{b:02x}")).collect();
                    secrets.push(hex.into_bytes());
                    secrets.push(row.avatar.to_vec());
                }
            }
        }
    }
    assert!(secrets.len() > 40);
    window.look(Look::Chat(friend(1)));
    window.wait_chat("history", |lines, _| lines.len() >= 50);
    assert_eq!(window.wait_said(window.say(friend(1), &marker)), (SENT, 0));
    window.wait_chat("own line", |lines, _| {
        lines.iter().any(|line| line.3 == marker)
    });
    window.send(&UiMsg::Own(Own::Notices(Notify::Name)));
    let web = open_view(&mock, &window, Page::Profile, friend(1));
    std::thread::sleep(6 * SECOND);

    let session = MockService::session();
    let token = session.token.as_bytes().strip_suffix(b"\0").unwrap();
    let token = token.rsplit(|b| *b == b'.').next().unwrap();
    assert!(!web.proc.memory_holds(&[token]) && !window.proc.memory_holds(&[token]));
    let lines = host.command_line() + &window.proc.command_line() + &web.proc.command_line();
    let outside = lines + &web.environment();
    window.close();
    mock.quit();

    let mut folders = vec![mock.data()];
    let mut files = 0;
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let data = fs::read(&path).unwrap();
            files += 1;
            for (i, secret) in secrets.iter().enumerate() {
                assert!(!holds(&data, secret), "text {i} in {:?}", path.file_name());
            }
        }
    }
    assert!(files >= 3);
    for (i, secret) in secrets.iter().enumerate() {
        assert!(!holds(outside.as_bytes(), secret), "text {i}");
    }
    mock.assert_logs_clean();
}

// --- Attended build ---

#[cfg(feature = "attended")]
mod scripts {
    use super::*;

    fn run(mock: &Mock, name: &str) -> String {
        let host = mock.start(&[&format!("--social-test={name}")]);
        assert_eq!(host.exit_code(6 * LONG), Some(0), "{name}");
        mock.log("host.log")
    }

    pub fn social_scripts() {
        for (name, lines) in [
            (
                "friends",
                &["probe.social.shares name=", "probe.social.states changed="][..],
            ),
            (
                "link",
                &[
                    "probe.social.sessions result=1 read=true",
                    "allocated=yes",
                    "buffer_intact=yes",
                    "probe.social.link ms=",
                    "own_state_same=true",
                ],
            ),
        ] {
            let mock = product(",signed_in=1,friends=20,chat_every_ms=300");
            store(&mock, Presence::Online, false);
            let log = run(&mock, name);
            assert!(!log.contains("probe.social.stopped"), "{log}");
            for line in lines {
                assert!(log.contains(line), "{line}\n{log}");
            }
            assert_eq!(sent(&mock), (0, 0));
            assert_eq!(count(&mock, " ui.started "), 0);
            assert_eq!(stored(&mock), Some(Presence::Online as u8));
            mock.assert_logs_clean();
        }
        let mock = product("");
        assert!(run(&mock, "link").contains("probe.social.stopped why=sign-in"));
        let mock = product(",signed_in=1,social=read");
        assert!(run(&mock, "link").contains("probe.social.stopped why=reach"));
    }

    pub fn the_script_for_web_pages() {
        let mock = product("");
        let log = run(&mock, "web");
        assert!(!log.contains("probe.social.stopped"), "{log}");
        assert_eq!(log.matches("expected=true").count(), 18);
        assert_eq!(log.matches("all_in_job=true").count(), 18);
        assert_eq!(log.matches("probe.social.web_gone").count(), 2);
        assert!(log.contains("probe.social.web_kill"));
        assert!(!log.contains("core.ready"));
        assert!(web_folder(&mock).exists(), "the next start deletes it");
        let _host = mock.start_ready(&["--tray"]);
        wait_no_view(&mock);
        mock.quit();
        mock.assert_logs_clean();
    }

    pub fn the_script_for_a_takeover() {
        let mock = product(",signed_in=1,friends=20");
        let host = mock.start(&["--social-test=handover"]);
        wait_for("script", 2 * LONG, || {
            mock.host_log_has("probe.social.ready").then_some(())
        });
        let web = wait_web(&mock);
        mock.show();
        let second = mock.start(&["--social-test=friends"]);
        assert_eq!(second.exit_code(LONG), Some(4));
        let (_steam, parked) = take_over(&mock, &host, "handover");
        gone(&web.proc);
        wait_no_view(&mock);
        let line = parked.command_line();
        assert!(!line.contains("social-test") && line.contains("--no-announce"));
        assert_eq!(count(&mock, " ui.started "), 0);
        assert_eq!(sent(&mock), (0, 0));
    }

    /// The owner uses the window as always, but nobody new signs in.
    pub fn tests_without_a_script() {
        let mock = product(",signed_in=1,friends=3,presence=invisible");
        let _host = mock.start_ready(&["--social-test=chat"]);
        let window = wait_window(&mock, None);
        window.wait_social("announced", |s| s.shown == Shown::Invisible);
        assert_eq!(window.wait_said(window.say(friend(3), "Hi")), (SENT, 0));
        window.send(&UiMsg::SignOut);
        window.wait_note(Stage::Out, Note::None);
        window.send(&UiMsg::StartQr);
        wait_for("denial", LONG, || {
            (window.denials(Denial::NotNow) == 1).then_some(())
        });
        mock.quit();
    }
}

// --- Main ---

fn main() {
    if window::play_part() {
        return;
    }
    macro_rules! cases {
        ($($name:path),* $(,)?) => { [$((stringify!($name), $name as fn())),*] };
    }
    #[cfg(feature = "attended")]
    let attended = cases![
        scripts::the_script_for_web_pages,
        scripts::social_scripts,
        scripts::the_script_for_a_takeover,
        scripts::tests_without_a_script,
    ];
    #[cfg(not(feature = "attended"))]
    let attended: [Case; 0] = [];
    // The longest ones first, so that they do not have to be waited for alone.
    let cases = cases![
        a_lost_connection_with_an_open_text,
        a_text_and_an_end_in_the_same_tick,
        ends_with_a_view,
        a_payment_page_is_not_ended_by_us,
        killed_inside_each_group_of_calls,
        every_fate_of_a_text,
        views_that_fail,
        a_long_list_and_a_slow_window,
        windows_leak_nothing,
        less_reach,
        a_choice_belongs_to_one_account,
        a_folder_in_use_blocks_the_next_view,
        a_payment_page_is_not_replaced,
        without_a_choice_nothing_is_announced,
        a_choice_to_hide_is_sent_at_once,
        who_says_goodbye,
        the_choice_is_used_at_the_next_start,
        a_choice_that_cannot_be_forgotten_stops_a_new_sign_in,
        single_rows,
        a_chat,
        new_messages,
        news_and_other_devices,
        a_gap_is_filled,
        a_flood_of_messages,
        a_killed_window_with_an_open_text,
        ends_with_open_requests,
        the_tray_stays_quiet,
        an_open_chat_stays_quiet,
        a_view,
        a_kept_web_sign_in,
        the_real_web_program,
        the_real_browser,
        nothing_about_friends_leaves_the_pipe,
    ];
    window::run_all(cases.into_iter().chain(attended).collect());
}
