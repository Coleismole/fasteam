//! Tests of the whole window, drawn into memory. Nothing appears on the screen, and the host is a
//! pipe that the test reads.
//!
//! With `HUSHWISP_SHOTS=<folder>` every view is also written there as a picture.

mod downloads;
mod friends;
mod play;
mod updates;

use std::cell::Cell;
use std::fs;
use std::io::PipeReader;
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    cover_key, read_ui, AuthView, CodeKind, CoreState, Denial, Kind, LibGap, Logon, Note,
    ParkReason, Row, Snapshot, Stage, Trust, BUILD_ID, INSTALLED, INSTALL_KNOWN, MINUTES_KNOWN,
    PLAYED_KNOWN, PROTO, UPDATE_NEEDED, WAY_APP_CODE, WAY_EMAIL_CODE, WAY_EMAIL_LINK, WAY_PHONE,
};
use i_slint_backend_testing::{
    get_mocked_time, mock_elapsed_time, AccessibleLiveness, AccessibleRole, ElementHandle,
    ElementQuery,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Clipboard, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{Model, PhysicalSize, SharedString};

use super::*;
use crate::covers::tests::{Folder, JPEG};
use crate::library::TableBuilder;

const SMALL: (u32, u32) = (640, 480);
const LARGE: (u32, u32) = (960, 640);

/// The time of the window, which only the tests move on.
pub struct Clock;

impl Clock {
    pub fn now() -> Instant {
        thread_local! {
            static START: Instant = Instant::now();
        }
        START.with(|start| *start) + Duration::from_millis(get_mocked_time())
    }
}

struct Screen {
    window: Rc<MinimalSoftwareWindow>,
    clipboard: Rc<RefCell<Option<String>>>,
}

impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(get_mocked_time())
    }

    fn set_clipboard_text(&self, text: &str, _: Clipboard) {
        *self.clipboard.borrow_mut() = Some(text.to_owned());
    }

    fn clipboard_text(&self, _: Clipboard) -> Option<String> {
        self.clipboard.borrow().clone()
    }
}

struct Test {
    app: Rc<App>,
    screen: Rc<MinimalSoftwareWindow>,
    clipboard: Rc<RefCell<Option<String>>>,
    host: RefCell<PipeReader>,
    /// Results of the cover worker.
    covers: std::sync::mpsc::Receiver<covers::Done>,
    /// The same for the pictures of friends.
    avatars: std::sync::mpsc::Receiver<covers::Done>,
    size: (u32, u32),
    scale: f32,
    folder: Folder,
    /// As fast as the host answers, not a second later.
    hurry: Cell<bool>,
}

impl Test {
    /// One per test: Slint keeps its platform per thread, and each test has a thread of its own.
    fn new(name: &str) -> Self {
        Self::start(name, true)
    }

    fn start(name: &str, mock: bool) -> Self {
        let folder = Folder::new(name);
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clipboard = Rc::default();
        slint::platform::set_platform(Box::new(Screen {
            window: screen.clone(),
            clipboard: Rc::clone(&clipboard),
        }))
        .unwrap();
        let (host, pipe) = io::pipe().unwrap();
        let (post, results) = std::sync::mpsc::channel();
        let place = Some(folder.0.join("covers"));
        let store = Covers::new(&covers::COVERS, place, None, move |done| {
            let _ = post.send(done);
        });
        let (post, avatars) = std::sync::mpsc::channel();
        let made_up = Some(covers::made_up());
        let faces = Covers::new(&covers::AVATARS, None, made_up, move |done| {
            let _ = post.send(done);
        });
        let link = Link::new(OwnedHandle::from(pipe).into());
        let app = App::new(link, store, faces, None).unwrap();
        let mut test = Test {
            app,
            screen,
            clipboard,
            host: RefCell::new(host),
            covers: results,
            avatars,
            size: LARGE,
            scale: 1.0,
            folder,
            hurry: Cell::new(false),
        };
        test.resize(LARGE, 1.0);
        test.app.handle(Event::Hello { mock, same: true });
        assert_eq!(test.sent().len(), 1, "says hello");
        test
    }

    fn resize(&mut self, size: (u32, u32), scale: f32) {
        (self.size, self.scale) = (size, scale);
        self.screen.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        let pixels = |n: u32| (n as f32 * scale) as u32;
        self.screen
            .set_size(PhysicalSize::new(pixels(size.0), pixels(size.1)));
        self.settle();
    }

    /// Draws until nothing changes any more. That takes a second, or 10 ms in a hurry.
    fn settle(&self) -> Vec<Rgb8Pixel> {
        let size = self.screen.size();
        let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
        let step = if self.hurry.get() { 2 } else { 200 };
        for _ in 0..5 {
            mock_elapsed_time(Duration::from_millis(step));
            self.screen.request_redraw();
            self.screen.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, size.width as usize);
            });
        }
        pixels
    }

    fn event(&self, event: Event) {
        self.app.handle(event);
        self.settle();
    }

    fn ready(&self, logon: Logon) {
        self.event(Event::State(Snapshot {
            state: CoreState::Ready,
            trust: Trust::Tested,
            logon,
            ..Snapshot::START
        }));
    }

    fn auth(&self, change: impl FnOnce(&mut AuthView)) {
        let mut view = State::new().auth;
        view.attempt = 7;
        change(&mut view);
        self.event(Event::Auth(view));
    }

    fn stage(&self, stage: Stage) {
        self.auth(|view| view.stage = stage);
    }

    fn library(&self, table: Table) {
        self.ready(Logon::In);
        self.auth(|view| {
            view.stage = Stage::In;
            view.account = "made_up_name".to_owned();
        });
        self.event(Event::Library(Box::new(table)));
    }

    /// Everything the window has sent since the last call.
    fn sent(&self) -> Vec<UiMsg> {
        // The pipe has no way to look, so a mark ends the reading.
        self.app.link.send(&UiMsg::Hello { proto: 0, build: 0 });
        let mut host = self.host.borrow_mut();
        let mut out = Vec::new();
        loop {
            match read_ui(&mut *host).unwrap().unwrap() {
                UiMsg::Hello { proto: 0, build: 0 } => return out,
                msg => out.push(msg),
            }
        }
    }

    fn all(&self) -> Vec<ElementHandle> {
        ElementQuery::from_root(&self.app.window).find_all()
    }

    fn with_role(&self, role: AccessibleRole) -> Vec<ElementHandle> {
        ElementQuery::from_root(&self.app.window)
            .match_accessible_role(role)
            .find_all()
    }

    fn labels(&self, role: AccessibleRole) -> Vec<String> {
        let label = |e: &ElementHandle| e.accessible_label().unwrap_or_default().into();
        self.with_role(role).iter().map(label).collect()
    }

    fn find(&self, role: AccessibleRole, label: &str) -> Option<ElementHandle> {
        self.with_role(role)
            .into_iter()
            .find(|e| e.accessible_label().is_some_and(|text| text == label))
    }

    fn button(&self, label: &str) -> ElementHandle {
        self.find(AccessibleRole::Button, label)
            .unwrap_or_else(|| panic!("no button {label}"))
    }

    fn click(&self, element: &ElementHandle) {
        element.mock_single_click(PointerEventButton::Left);
        self.settle();
    }

    fn press(&self, text: impl Into<SharedString>) {
        let text = text.into();
        self.screen
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.screen
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.settle();
    }

    fn control(&self, key: &str) {
        let text: SharedString = Key::Control.into();
        self.screen
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.press(key);
        self.screen
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn write(&self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    fn has_text(&self, text: &str) -> bool {
        self.labels(AccessibleRole::Text).iter().any(|t| t == text)
    }

    fn tab(&self) -> Tab {
        self.app.window.global::<Main>().get_tab()
    }

    fn rows(&self) -> Vec<String> {
        let games = &self.app.games;
        (0..games.row_count())
            .map(|row| games.row_data(row).unwrap().name.into())
            .collect()
    }

    /// Waits for the worker until all requested covers are there.
    fn load_covers(&self) {
        while let Ok(done) = self.covers.recv_timeout(Duration::from_millis(500)) {
            let id = done.id;
            self.app.games.covers().finished(done);
            self.app.games.row_changed(id);
        }
        self.settle();
    }

    /// Checks what can be checked without eyes, and writes a picture if asked.
    fn shot(&self, name: &str) {
        let pixels = self.settle();
        let first = pixels[0];
        assert!(pixels.iter().any(|p| *p != first), "{name} is empty");

        let bounds = (self.size.0 as f32 + 0.5, self.size.1 as f32 + 0.5);
        for element in self.all() {
            let role = element.accessible_role();
            // Rows and what scrolls with a page may lie outside.
            use AccessibleRole::*;
            let checked = matches!(
                role,
                Some(Button | Tab | TextInput | Checkbox | Combobox | RadioButton | Text)
            );
            if checked {
                let (at, size) = (element.absolute_position(), element.size());
                // These pages scroll.
                let scrolls = [
                    "game-",
                    "downloads-",
                    "friends-",
                    "chat-",
                    "store-",
                    "welcome-",
                    "settings",
                    "about",
                ]
                .iter()
                .any(|page| name.starts_with(page));
                let inside = at.x >= 0.0
                    && at.x + size.width <= bounds.0
                    && (scrolls || (at.y >= 0.0 && at.y + size.height <= bounds.1));
                let label = element.accessible_label().unwrap_or_default();
                assert!(inside, "{name}: '{label}' is cut off at {at:?} {size:?}");
            }
        }

        if let Some(folder) = std::env::var_os("HUSHWISP_SHOTS") {
            let size = self.screen.size();
            let mut out = format!("P6 {} {} 255\n", size.width, size.height).into_bytes();
            out.extend(pixels.iter().flat_map(|p| [p.r, p.g, p.b]));
            fs::create_dir_all(&folder).unwrap();
            fs::write(Path::new(&folder).join(format!("{name}.ppm")), out).unwrap();
        }
    }
}

const ALL_KNOWN: u8 = INSTALL_KNOWN | MINUTES_KNOWN | PLAYED_KNOWN;

fn row(id: u32, name: &str) -> Row<'_> {
    Row {
        id,
        kind: Kind::Game,
        flags: ALL_KNOWN,
        minutes: id % 9000 * 37 % 9000,
        last_played: 0,
        art_time: 5,
        name,
        art: "a_600.jpg",
    }
}

fn many(count: u32) -> Table {
    let mut table = TableBuilder::default();
    for id in 1..=count {
        table.push(&row(id, &format!("Made-up Game {id}")));
    }
    table.finish(0, 0)
}

/// One row for everything that can look different.
fn variety() -> Table {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as u32;
    let mut table = TableBuilder::default();
    let long = "A Very Long Made-up Name That Goes On and On: The Complete Director's Collection \
                with Every Extra Chapter Ever Imagined, Remastered Again";
    let rows = [
        ("Amber Orchard", ALL_KNOWN | INSTALLED, 744, now),
        (
            long,
            ALL_KNOWN | INSTALLED | UPDATE_NEEDED,
            72_240,
            now - 86_400,
        ),
        ("Copper Tide 2", ALL_KNOWN, 35, now - 40 * 86_400),
        ("Copper Tide 10", 0, 0, 0),
        (
            "\u{98a8}\u{306e}\u{65c5}\u{4eba}\u{3068}\u{661f}",
            ALL_KNOWN,
            0,
            0,
        ),
        (
            "\u{98ce}\u{4e4b}\u{65c5}\u{4eba}\u{4e0e}\u{661f}\u{8fb0}",
            ALL_KNOWN,
            90,
            1,
        ),
        (
            "\u{bc14}\u{b78c}\u{c758} \u{c5ec}\u{d589}\u{c790}",
            ALL_KNOWN,
            61,
            86_400,
        ),
        (
            "\u{41f}\u{440}\u{438}\u{43c}\u{435}\u{440} \u{2122} \u{e9}\u{df}",
            ALL_KNOWN,
            1,
            now,
        ),
    ];
    for (id, (name, flags, minutes, last_played)) in (1..).zip(rows) {
        table.push(&Row {
            flags,
            minutes,
            last_played,
            ..row(id, name)
        });
    }
    table.finish(3, 0)
}

type Steps = Box<dyn Fn(&Test)>;

/// Every picture name with the steps to get there.
fn views(test: &Test) -> Vec<(&'static str, Steps)> {
    let covers = test.folder.0.join("covers");
    let shots = std::env::var_os("HUSHWISP_SHOTS").map(|dir| Path::new(&dir).join("covers"));
    vec![
        ("welcome-top", Box::new(updates::welcome)),
        ("welcome-no-steam", Box::new(updates::welcome_no_steam)),
        ("welcome-end", Box::new(updates::welcome_end)),
        (
            "starting",
            Box::new(|t| t.event(Event::State(Snapshot::START))),
        ),
        (
            "parked",
            Box::new(|t| {
                t.event(Event::State(Snapshot {
                    state: CoreState::Parked,
                    park: ParkReason::StockSteam,
                    ..Snapshot::START
                }));
            }),
        ),
        (
            "not-verified",
            Box::new(|t| {
                t.event(Event::State(Snapshot {
                    state: CoreState::Parked,
                    park: ParkReason::Refused,
                    detail: 9,
                    ..Snapshot::START
                }));
            }),
        ),
        (
            "sign-in",
            Box::new(|t| {
                t.ready(Logon::Out);
                t.stage(Stage::Out);
            }),
        ),
        (
            "sign-in-note",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::Out;
                    v.note = Note::Agreement;
                });
            }),
        ),
        ("working", Box::new(|t| t.stage(Stage::Working))),
        (
            "qr",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::Qr;
                    v.url = "https://s.team/q/1/1234567890123456789".to_owned();
                });
            }),
        ),
        (
            "guard-app",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::Guard;
                    v.ways = WAY_APP_CODE | WAY_PHONE;
                    v.note = Note::BadCode;
                    v.code = 88;
                });
            }),
        ),
        (
            "guard-email",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::Guard;
                    v.ways = WAY_EMAIL_CODE;
                    v.hint = "example.com".to_owned();
                });
                t.write("ab12c");
            }),
        ),
        (
            "guard-link",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::Guard;
                    v.ways = WAY_EMAIL_LINK;
                });
            }),
        ),
        (
            "held",
            Box::new(|t| {
                // Not after a failed attempt.
                t.stage(Stage::Connecting);
                t.auth(|v| {
                    v.stage = Stage::Held;
                    v.note = Note::UsedElsewhere;
                    v.code = 6;
                });
            }),
        ),
        (
            "held-again",
            Box::new(|t| t.click(&t.button("Sign in again"))),
        ),
        (
            "library",
            Box::new(move |t| {
                fs::create_dir_all(&covers).unwrap();
                for id in [1, 2, 3, 5, 7] {
                    let own = shots.as_ref().map(|dir| dir.join(format!("{id}.jpg")));
                    let jpeg = own.and_then(|path| fs::read(path).ok());
                    let name = format!("{}.jpg", cover_key(id, "a_600.jpg", 5));
                    fs::write(covers.join(name), jpeg.as_deref().unwrap_or(JPEG)).unwrap();
                }
                t.library(variety());
                t.press(Key::DownArrow);
                t.load_covers();
            }),
        ),
        (
            "library-menu",
            Box::new(|t| t.click(&t.find(AccessibleRole::Combobox, "Show").unwrap())),
        ),
        (
            "library-no-match",
            Box::new(|t| {
                t.press(Key::Escape);
                t.control("f");
                t.write("zzz");
            }),
        ),
        (
            "library-offline",
            Box::new(|t| {
                (0..3).for_each(|_| t.press(Key::Backspace));
                t.press(Key::Return);
                t.press(Key::End);
                t.stage(Stage::Connecting);
            }),
        ),
        ("game-other", Box::new(downloads::plain_game)),
        ("game-installed", Box::new(downloads::installed_game)),
        (
            "game-ask-uninstall",
            Box::new(|t| t.click(&t.button("Uninstall"))),
        ),
        ("game-ask-install", Box::new(downloads::ask_install)),
        ("game-job", Box::new(downloads::game_with_job)),
        ("game-play-gate", Box::new(play::shut_gate)),
        ("game-play-ready", Box::new(play::ready)),
        ("game-play-ways", Box::new(play::ways)),
        ("game-launch-text", Box::new(play::launch_text)),
        ("game-goals", Box::new(play::goals)),
        ("game-licence", Box::new(play::licence)),
        ("game-strip-run", Box::new(play::running)),
        ("game-strip-stop", Box::new(play::ask_stop)),
        ("game-strip-unsaved", Box::new(play::not_saved)),
        ("game-strip-again", Box::new(play::ask_again)),
        ("game-menu", Box::new(play::menu)),
        ("game-menu-closed", Box::new(play::menu_end)),
        ("downloads-jobs", Box::new(downloads::all_jobs)),
        ("downloads-refused", Box::new(downloads::refused)),
        ("downloads-ask", Box::new(|t| t.click(&t.button("Remove")))),
        ("downloads-end", Box::new(downloads::end_of_list)),
        ("downloads-held", Box::new(downloads::held)),
        ("downloads-empty", Box::new(downloads::empty)),
        ("downloads-no-core", Box::new(downloads::no_core)),
        ("friends-reading", Box::new(friends::reading)),
        ("friends-first-choice", Box::new(friends::first_choice)),
        ("friends-list", Box::new(friends::many_states)),
        ("friends-menu", Box::new(friends::open_menu)),
        ("friends-own-menu", Box::new(friends::open_own_menu)),
        ("friends-end", Box::new(friends::end_of_list)),
        ("friends-read-only", Box::new(friends::read_only)),
        ("friends-no-reach", Box::new(friends::no_reach)),
        ("friends-no-list", Box::new(friends::no_list)),
        ("chat-loading", Box::new(friends::chat_loading)),
        ("chat-long", Box::new(friends::chat_long)),
        ("chat-top", Box::new(friends::chat_top)),
        ("chat-field", Box::new(friends::chat_field)),
        ("chat-sending", Box::new(friends::chat_sending)),
        ("chat-refused", Box::new(friends::chat_refused)),
        ("chat-too-long", Box::new(friends::chat_too_long)),
        ("chat-no-choice", Box::new(friends::chat_no_choice)),
        ("chat-off", Box::new(friends::chat_off)),
        ("chat-failed", Box::new(friends::chat_failed)),
        ("chat-retry", Box::new(friends::chat_retry)),
        ("store-closed", Box::new(friends::store_closed)),
        ("store-open", Box::new(friends::store_open)),
        ("store-ask", Box::new(friends::store_ask)),
        ("store-payment", Box::new(friends::store_payment)),
        ("store-paying", Box::new(friends::store_paying)),
        ("store-no-runtime", Box::new(friends::store_no_runtime)),
        ("store-disk", Box::new(friends::store_disk)),
        ("store-denied", Box::new(friends::store_denied)),
        (
            "account",
            Box::new(|t| {
                t.auth(|v| {
                    v.stage = Stage::In;
                    v.account = "made_up_name".to_owned();
                    v.expires_days = 9;
                });
                t.control("5");
            }),
        ),
        ("account-ask-quit", Box::new(downloads::ask_quit)),
        (
            "account-ask",
            Box::new(|t| {
                t.press(Key::Return);
                t.event(Event::Downloads(downloads::no_job()));
                t.click(&t.button("Sign out"));
            }),
        ),
        (
            "account-signed-out",
            Box::new(|t| {
                t.stage(Stage::Leaving);
                t.ready(Logon::Out);
                t.stage(Stage::Out);
            }),
        ),
        ("downloads-signed-out", Box::new(|t| t.control("3"))),
        ("friends-signed-out", Box::new(|t| t.control("2"))),
        ("about", Box::new(|t| t.control("6"))),
        ("settings", Box::new(updates::settings)),
        ("settings-found", Box::new(updates::found)),
        ("settings-ask", Box::new(updates::ask)),
        ("settings-not-installed", Box::new(updates::not_installed)),
        ("settings-loading", Box::new(updates::loading)),
        ("settings-not-closed", Box::new(updates::not_closed)),
        ("settings-not-signed", Box::new(updates::not_signed)),
        ("about-look", Box::new(updates::about)),
        ("about-result", Box::new(updates::about_result)),
        ("announce", Box::new(updates::announce)),
        ("announce-later", Box::new(updates::announce_later)),
        ("tabs-again", Box::new(updates::end)),
        ("lost", Box::new(|t| t.event(Event::Lost))),
    ]
}

fn every_view(name: &str, size: (u32, u32), scale: f32, dark: bool) {
    let mut test = Test::new(name);
    use slint::language::ColorScheme;
    test.app
        .window
        .global::<Palette>()
        .set_color_scheme(match dark {
            true => ColorScheme::Dark,
            false => ColorScheme::Light,
        });
    test.resize(size, scale);
    for (view, steps) in views(&test) {
        steps(&test);
        test.shot(&format!("{view}-{name}"));
    }
}

#[test]
fn views_small_light() {
    every_view("640-light", SMALL, 1.0, false);
}

#[test]
fn views_small_dark() {
    every_view("640-dark", SMALL, 1.0, true);
}

#[test]
fn views_large_light() {
    every_view("960-light", LARGE, 1.0, false);
}

#[test]
fn views_large_dark() {
    every_view("960-dark", LARGE, 1.0, true);
}

#[test]
fn views_at_double_size() {
    every_view("640-light-200", SMALL, 2.0, false);
}

#[test]
fn views_at_double_size_dark() {
    every_view("960-dark-200", LARGE, 2.0, true);
}

#[test]
fn qr_sign_in() {
    let test = Test::new("qr");
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    // Opening the window asks for nothing.
    assert!(test.sent().is_empty());
    // The button has the focus.
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::StartQr]);
    test.press(Key::Return);
    assert!(test.sent().is_empty(), "sent twice");

    test.auth(|v| {
        v.stage = Stage::Qr;
        v.url = "https://s.team/q/1/2".to_owned();
    });
    let code = test.find(AccessibleRole::Image, "QR code for the Steam app");
    let size = code.unwrap().size();
    let modules = 25.0 + 8.0;
    assert_eq!(size.width, size.height);
    assert_eq!(size.width % modules, 0.0, "modules of different sizes");
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::CancelSignIn { attempt: 7 }]);
    test.auth(|v| {
        v.stage = Stage::Qr;
        v.seen = true;
        v.url = "https://s.team/q/1/2".to_owned();
    });
    assert!(test.has_text(text::SEEN));
    test.stage(Stage::Working);
    assert_eq!(*test.app.qr_address.borrow(), "");
}

/// The picture must be the code and nothing else: a scanner reads it from this.
#[test]
fn qr_picture() {
    let address = "https://s.team/q/1/2";
    let buffer = qr_image(address).unwrap().to_rgb8().unwrap();
    let code = QrCode::with_error_correction_level(address, EcLevel::M).unwrap();
    let size = code.width() + 8;
    assert_eq!(buffer.width() as usize, size);
    for (at, pixel) in buffer.as_slice().iter().enumerate() {
        let (x, y) = (at % size, at / size);
        let inside = (4..size - 4).contains(&x) && (4..size - 4).contains(&y);
        let dark = inside && code[(x - 4, y - 4)] == Color::Dark;
        assert_eq!(pixel.r, if dark { 0 } else { 255 });
    }
    assert!(qr_image("").is_none());
    // The longest address that a message can hold.
    assert!(qr_image(&"x".repeat(200)).is_some());
}

fn password_page(name: &str) -> Test {
    let test = Test::new(name);
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    let account = test
        .find(AccessibleRole::TextInput, "Account name")
        .unwrap();
    test.click(&account);
    test.write(" someone ");
    test.press(Key::Tab);
    test
}

#[test]
fn a_password_is_sent_once_and_cleared() {
    let test = password_page("password");
    test.write("p\u{e4}ss wo");
    let mut asked = Vec::new();
    for _ in 0..3 {
        test.press(Key::Return);
        asked.extend(test.sent());
    }
    let want = UiMsg::StartPassword {
        account: "someone".to_owned(),
        password: Secret::from_vec("p\u{e4}ss wo".as_bytes().to_vec()),
    };
    assert!(asked == [want]);

    // A refusal comes back to an empty field, and undo does not fill it.
    test.event(Event::Denied(Denial::NotNow));
    assert!(test.has_text(text::denied(Denial::NotNow)));
    test.control("z");
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    // The account name stays, so only the password has to be typed again.
    test.write("x");
    test.press(Key::Return);
    assert_eq!(test.sent().len(), 1);
}

#[test]
fn a_new_view_clears_the_password() {
    let test = password_page("password-view");
    test.write("secret");
    test.stage(Stage::Working);
    test.stage(Stage::Out);
    let field = test.find(AccessibleRole::TextInput, "Password").unwrap();
    test.click(&field);
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.write("secret");
    // Also by the tab that shows the same page.
    test.control("3");
    let field = test.find(AccessibleRole::TextInput, "Password").unwrap();
    test.click(&field);
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.control("1");
    let field = test.find(AccessibleRole::TextInput, "Password").unwrap();
    test.click(&field);
    test.press(Key::Return);
    assert!(test.sent().is_empty());
}

#[test]
fn the_password_field_tells_nothing() {
    let test = password_page("password-tells");
    let secret = "abc";
    for (at, c) in secret.char_indices() {
        test.press(c);
        for element in test.all() {
            let texts = [
                element.accessible_value(),
                element.accessible_label(),
                element.accessible_description(),
                element.accessible_placeholder_text(),
            ];
            for text in texts.into_iter().flatten() {
                assert!(!text.starts_with(&secret[..=at]), "told by {text}");
            }
        }
    }
    let field = test.find(AccessibleRole::TextInput, "Password").unwrap();
    assert_eq!(field.accessible_value(), None);

    // Copy and cut do nothing, paste works.
    test.control("a");
    test.control("c");
    test.control("x");
    assert_eq!(*test.clipboard.borrow(), None);
    *test.clipboard.borrow_mut() = Some("def".to_owned());
    test.control("v");
    test.press(Key::Return);
    let sent = test.sent();
    let [UiMsg::StartPassword { password, .. }] = sent.as_slice() else {
        panic!("not sent");
    };
    assert_eq!(password.as_bytes(), b"def");
}

#[test]
fn a_password_that_cannot_be_sent_is_refused_here() {
    let test = password_page("password-long");
    *test.clipboard.borrow_mut() = Some("x".repeat(MAX_PASSWORD + 1));
    test.control("v");
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    assert!(test.has_text(text::note(Note::BadPassword)));
    *test.clipboard.borrow_mut() = Some("x".repeat(MAX_PASSWORD));
    test.control("v");
    test.press(Key::Return);
    assert_eq!(test.sent().len(), 1);
}

#[test]
fn a_real_host_gets_no_password_form() {
    let test = Test::start("no-form", false);
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    assert_eq!(PASSWORD_SIGN_IN, cfg!(feature = "attended"));
    let fields = test.with_role(AccessibleRole::TextInput).len();
    assert_eq!(fields, if PASSWORD_SIGN_IN { 2 } else { 0 });
    assert!(!test.has_text("TEST MODE"));
    test.shot("sign-in-qr-only");
}

#[test]
fn guard_codes() {
    let test = Test::new("guard");
    test.ready(Logon::Out);
    for (ways, kind) in [
        (WAY_APP_CODE, CodeKind::App),
        (WAY_EMAIL_CODE, CodeKind::Email),
    ] {
        let guard = |note| {
            test.auth(|v| {
                v.stage = Stage::Guard;
                v.ways = ways;
                v.note = note;
            });
        };
        guard(Note::None);
        // The field has the focus, makes capitals and drops everything else.
        test.write("a b-1");
        assert!(test.sent().is_empty(), "sent before Enter");
        test.write("2c");
        test.press(Key::Return);
        test.press(Key::Return);
        let code = |text: &str| UiMsg::GuardCode {
            attempt: 7,
            kind,
            code: Secret::from_vec(text.as_bytes().to_vec()),
        };
        assert!(test.sent() == [code("AB12C")]);
        guard(Note::BadCode);
        assert!(test.has_text(text::note(Note::BadCode)));
        test.write("xyz");
        test.click(&test.button("Continue"));
        assert!(test.sent() == [code("XYZ")]);
        test.stage(Stage::Working);
    }
    test.auth(|v| {
        v.stage = Stage::Guard;
        v.ways = WAY_PHONE;
    });
    assert!(test.with_role(AccessibleRole::TextInput).is_empty());
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::CancelSignIn { attempt: 7 }]);
}

#[test]
fn held_sign_in() {
    let test = Test::new("held");
    test.ready(Logon::Out);
    test.stage(Stage::Held);
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::UseSaved]);
    test.stage(Stage::Held);
    test.click(&test.button("Sign in again"));
    assert!(test.sent().is_empty(), "only shows the page");
    test.click(&test.button("Use saved sign-in"));
    assert!(test.sent() == [UiMsg::UseSaved]);

    // After a failed attempt from there, Return must not use the old sign-in.
    test.stage(Stage::Working);
    test.auth(|v| {
        v.stage = Stage::Held;
        v.note = Note::BadPassword;
        v.code = 5;
    });
    assert!(test.has_text("The account name or password is not correct. (code 5)"));
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::StartQr]);

    test.stage(Stage::Leaving);
    test.auth(|v| {
        v.stage = Stage::Held;
        v.note = Note::NotRemoved;
        v.code = 32;
    });
    test.shot("held-not-removed");
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::SignOut]);
}

#[test]
fn a_waiting_sign_in_can_be_tried_now() {
    let test = Test::new("waiting");
    test.ready(Logon::Out);
    test.stage(Stage::Connecting);
    let labels = || test.labels(AccessibleRole::Button);
    assert_eq!(labels(), ["Quit"]);
    let wait = |stage| {
        test.auth(|v| {
            v.stage = stage;
            v.note = Note::NoNetwork;
            v.code = 3;
        });
    };
    wait(Stage::Connecting);
    test.shot("waiting");
    assert_eq!(labels(), ["Try again", "Quit"]);
    test.press(Key::Return);
    assert!(test.sent() == [UiMsg::UseSaved]);
    test.stage(Stage::Connecting);
    assert_eq!(labels(), ["Quit"]);

    // With a list on the screen, the button is in the notice.
    test.library(many(3));
    test.ready(Logon::Out);
    wait(Stage::In);
    test.shot("waiting-library");
    test.click(&test.button("Try again"));
    assert!(test.sent() == [UiMsg::UseSaved]);
    assert_eq!(test.rows().len(), 3);
}

/// B signs in on the page where the sign-in of A is held. Nothing of A may be left.
#[test]
fn a_new_sign_in_starts_clean() {
    let test = Test::new("replaced");
    let folder = test.folder.0.join("covers");
    let search = || test.app.window.global::<Library>().get_search();
    let used = || {
        test.library(many(3));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.jpg"), JPEG).unwrap();
        test.app
            .window
            .global::<Library>()
            .set_search("zebra".into());
    };
    for by in [Stage::Qr, Stage::Guard] {
        used();
        test.stage(Stage::Held);
        test.stage(Stage::Working);
        test.stage(by);
        assert_eq!(search(), "zebra", "not yet: it may still fail");
        test.stage(Stage::Connecting);
        assert_eq!(search(), "");
        assert!(!folder.exists());
    }
    // The same sign-in once more changes nothing.
    used();
    test.stage(Stage::Held);
    test.stage(Stage::Connecting);
    test.stage(Stage::In);
    assert_eq!(search(), "zebra");
    assert!(folder.exists());
}

#[test]
fn a_test_window_has_no_way_to_the_network() {
    assert!(fetch_for(Some("mock-a")).is_none());
    // Contacts nobody before it is called.
    assert!(fetch_for(None).is_some());
    let made = fetch_avatars_for(Some("mock-a"))("/0123_medium.jpg".to_owned());
    assert!(matches!(made, covers::Fetched::Made(_)));
}

#[test]
fn account_tab() {
    let test = Test::new("account");
    test.library(many(3));
    test.control("5");
    assert_eq!(test.tab(), Tab::Account);
    assert!(test.has_text("Signed in as made_up_name"));
    assert!(
        test.has_text("Quit hushwisp before you play. Cloud saves have not been tested with it.")
    );
    test.press(Key::Return);
    assert!(test.sent().is_empty(), "asks first");
    // The focus is on Cancel.
    test.press(Key::Return);
    assert!(test.sent().is_empty());
    test.press(Key::Return);
    test.click(&test.button("Sign out"));
    assert!(test.sent() == [UiMsg::SignOut]);
    test.stage(Stage::Leaving);
    test.stage(Stage::Out);
    assert!(test.has_text(text::SIGNED_OUT_HERE));
    assert_eq!(test.app.games.row_count(), 0);
    test.click(&test.button("Quit"));
    assert!(test.sent() == [UiMsg::Quit]);
}

#[test]
fn shortcuts_and_tabs() {
    let test = Test::new("tabs");
    test.event(Event::State(Snapshot::START));
    for (key, tab) in [
        ("7", Tab::Settings),
        ("6", Tab::About),
        ("5", Tab::Account),
        ("4", Tab::Store),
        ("3", Tab::Downloads),
        ("2", Tab::Friends),
        ("1", Tab::Games),
        ("6", Tab::About),
    ] {
        test.control(key);
        assert_eq!(test.tab(), tab);
    }
    test.click(&test.find(AccessibleRole::Tab, "Games").unwrap());
    assert_eq!(test.tab(), Tab::Games);
    // Without a library there is nothing to search.
    test.control("f");
    assert_eq!(test.tab(), Tab::Games);

    test.library(many(50));
    test.control("5");
    test.control("f");
    assert_eq!(test.tab(), Tab::Games);
    test.write("game 4");
    assert_eq!(test.rows().len(), 14);
    // The shortcuts work from inside a field, too.
    test.control("5");
    assert_eq!(test.tab(), Tab::Account);
    // The search is kept.
    test.control("1");
    assert_eq!(test.rows().len(), 14);
}

#[test]
fn few_rows_exist() {
    let mut test = Test::new("rows");
    test.library(many(2000));
    let items = |test: &Test| test.with_role(AccessibleRole::ListItem).len();
    for size in [SMALL, LARGE] {
        test.resize(size, 1.0);
        for key in [Key::Home, Key::PageDown, Key::End, Key::PageUp] {
            test.press(key);
            let count = items(&test);
            assert!((3..=20).contains(&count), "{count} rows");
        }
    }
}

#[test]
fn keys_and_selection() {
    let test = Test::new("keys");
    test.library(many(100));
    let list = &test.with_role(AccessibleRole::List)[0];
    assert_eq!(list.accessible_item_count(), Some(100));
    let selected = || -> Vec<usize> {
        let items = test.with_role(AccessibleRole::ListItem);
        let selected = items
            .iter()
            .filter(|i| i.accessible_item_selected() == Some(true));
        selected.filter_map(|i| i.accessible_item_index()).collect()
    };
    assert_eq!(selected(), [0; 0]);
    let page = 5;
    for (key, want) in [
        (Key::DownArrow, 0),
        (Key::DownArrow, 1),
        (Key::UpArrow, 0),
        (Key::UpArrow, 0),
        (Key::End, 99),
        (Key::DownArrow, 99),
        (Key::Home, 0),
        (Key::PageDown, page),
        (Key::PageUp, 0),
    ] {
        test.press(key);
        // A selected row exists only if it was scrolled into view.
        assert_eq!(selected(), [want], "{key:?}");
    }
    let third = &test.with_role(AccessibleRole::ListItem)[2];
    test.click(third);
    assert_eq!(selected(), [2]);
    assert!(test.sent().is_empty(), "one click only selects");

    // The same game stays selected in another order and after a reload.
    let name = test.rows()[2].clone();
    let current =
        || test.rows()[test.app.window.global::<Library>().get_current() as usize].clone();
    test.app.window.global::<Library>().set_sort(2);
    test.app.window.global::<Library>().invoke_filter_edited();
    assert_eq!(current(), name);
    test.event(Event::Library(Box::new(many(120))));
    assert_eq!(current(), name);
    // The list stays where it was, because it may be read again at any moment.
    test.press(Key::End);
    test.event(Event::Library(Box::new(many(120))));
    assert_eq!(selected(), [119]);
    test.press(Key::Home);
    let name = current();
    // It comes back after a filter that hides it.
    test.control("f");
    test.write("game 99");
    assert_eq!(test.app.window.global::<Library>().get_current(), -1);
    for _ in 0..7 {
        test.press(Key::Backspace);
    }
    assert_eq!(current(), name);
}

#[test]
fn library_controls() {
    let test = Test::new("controls");
    let mut table = TableBuilder::default();
    let known = |id, name, flags| Row {
        flags: ALL_KNOWN | flags,
        ..row(id, name)
    };
    table.push(&known(1, "Alpha", INSTALLED));
    table.push(&known(2, "Beta", 0));
    table.push(&Row {
        kind: Kind::Demo,
        ..known(3, "Gamma", INSTALLED)
    });
    table.push(&Row {
        kind: Kind::Application,
        ..known(4, "Paint Tool", 0)
    });
    test.library(table.finish(1, 0));
    assert_eq!(test.rows(), ["Alpha", "Beta", "Paint Tool"]);
    assert!(test.has_text("1 entry has no details yet."));

    let extras = test.find(AccessibleRole::Checkbox, "Include demos and tools");
    test.click(&extras.unwrap());
    assert_eq!(test.rows(), ["Alpha", "Beta", "Gamma", "Paint Tool"]);
    let show = test.find(AccessibleRole::Combobox, "Show").unwrap();
    test.click(&show);
    test.press(Key::DownArrow);
    test.press(Key::Return);
    assert_eq!(test.rows(), ["Alpha", "Gamma"]);
    assert_eq!(show.accessible_value().as_deref(), Some("Installed"));

    let empty = || test.app.window.global::<Library>().get_empty_text();
    test.control("f");
    test.write("beta");
    assert_eq!(empty(), text::NO_MATCH);
    let none = |unknown| Event::Library(Box::new(TableBuilder::default().finish(unknown, 0)));
    test.event(none(40));
    assert_eq!(empty(), text::NO_DETAILS);
    test.event(none(0));
    assert_eq!(empty(), text::NO_GAMES);

    // Whoever signs in next starts without the search of this user.
    let search = || test.app.window.global::<Library>().get_search();
    assert_eq!(search(), "beta");
    test.stage(Stage::Out);
    assert_eq!(search(), "");
}

#[test]
fn library_gaps() {
    let test = Test::new("gaps");
    test.ready(Logon::In);
    test.stage(Stage::In);
    assert!(test.has_text(text::READING));
    test.event(Event::Gap(LibGap::Unavailable));
    assert!(test.has_text(text::UNAVAILABLE));
    test.event(Event::Library(Box::new(many(5))));
    assert_eq!(test.rows().len(), 5);
    test.ready(Logon::Connecting);
    assert!(test.has_text(text::CONNECTION_LOST));
    assert_eq!(test.rows().len(), 5);
}

#[test]
fn covers_follow_the_visible_rows() {
    let test = Test::new("covers");
    let folder = test.folder.0.join("covers");
    fs::create_dir_all(&folder).unwrap();
    for id in 1..=200 {
        let name = format!("{}.jpg", cover_key(id, "a_600.jpg", 5));
        fs::write(folder.join(name), JPEG).unwrap();
    }
    test.library(many(200));
    test.load_covers();
    let shown = |row| test.app.games.row_data(row).unwrap().has_cover;
    assert!(shown(0) && shown(2));
    test.press(Key::End);
    test.load_covers();
    assert!(shown(199));
    // Nobody looked at these.
    assert!(!shown(100));

    test.stage(Stage::Leaving);
    test.stage(Stage::Out);
    test.app.games.covers().stop();
    assert!(!folder.exists(), "covers show what somebody owns");
}

#[test]
fn roles_and_labels() {
    let test = Test::new("roles");
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    let tabs = [
        "Games",
        "Friends",
        "Downloads",
        "Store",
        "Account",
        "About",
        "Settings",
    ];
    assert_eq!(test.labels(AccessibleRole::Tab), tabs);
    let fields = ["Account name", "Password"];
    assert_eq!(test.labels(AccessibleRole::TextInput), fields);

    test.auth(|v| {
        v.stage = Stage::Out;
        v.note = Note::Declined;
    });
    let notice = test.find(AccessibleRole::Text, text::note(Note::Declined));
    let live = notice.unwrap().accessible_live_region();
    assert_eq!(live, Some(AccessibleLiveness::Polite));

    test.library(variety());
    let rows = test.labels(AccessibleRole::ListItem);
    let known = "Amber Orchard. Installed. Playtime: 12.4 hours. Last played: Today.";
    let unknown = "Copper Tide 10. Unknown. Playtime: Unknown. Last played: Unknown.";
    for want in [known, unknown] {
        assert!(rows.iter().any(|label| label == want));
    }

    // Nothing that can be used is without a name.
    for tab in ["1", "2", "3", "4", "5", "6", "7"] {
        test.control(tab);
        for element in test.all() {
            let named = matches!(
                element.accessible_role(),
                Some(
                    AccessibleRole::Button
                        | AccessibleRole::Checkbox
                        | AccessibleRole::Combobox
                        | AccessibleRole::Image
                        | AccessibleRole::List
                        | AccessibleRole::RadioButton
                        | AccessibleRole::Tab
                        | AccessibleRole::TextInput
                )
            );
            let label = element.accessible_label().unwrap_or_default();
            assert!(
                !named || !label.is_empty(),
                "{:?}",
                element.accessible_role()
            );
        }
    }
}

#[test]
fn focus_order() {
    let test = Test::new("focus");
    test.ready(Logon::Out);
    test.stage(Stage::Out);
    // QR button, account, password, then the tabs. Without a text "Sign in" is off.
    const TO_TABS: usize = 3;
    test.press(Key::Tab);
    test.write("me");
    test.press(Key::Tab);
    test.write("pw");
    test.press(Key::Tab);
    test.press(Key::Space);
    let sent = test.sent();
    let [UiMsg::StartPassword { account, password }] = sent.as_slice() else {
        panic!("{} messages", sent.len());
    };
    assert_eq!((account.as_str(), password.as_bytes()), ("me", &b"pw"[..]));

    // A new page, with the focus on the QR button again.
    test.stage(Stage::Working);
    test.app.window.global::<SignIn>().set_account("".into());
    test.stage(Stage::Out);
    (0..TO_TABS).for_each(|_| test.press(Key::Tab));
    test.press(Key::RightArrow);
    assert_eq!(test.tab(), Tab::Games, "chosen only by Return");
    test.press(Key::Return);
    assert_eq!(test.tab(), Tab::Friends);
    assert!(test.sent().is_empty());
}

#[test]
fn a_lost_host_offers_a_restart() {
    let test = Test::new("lost");
    test.library(many(5));
    test.control("3");
    test.event(Event::Lost);
    assert_eq!(test.tab(), Tab::Games);
    assert!(test.has_text(text::LOST));
    assert_eq!(test.labels(AccessibleRole::Button), ["Restart"]);
}

#[test]
fn hello_carries_the_build() {
    let test = Test::new("hello");
    test.app.link.hello();
    let want = UiMsg::Hello {
        proto: PROTO,
        build: BUILD_ID,
    };
    assert!(test.sent() == [want]);
}

#[test]
fn codes_are_cleaned() {
    for (text, want) in [
        ("ab12c", "AB12C"),
        (" a-b\u{e9} ", "AB"),
        ("0123456789abcdefgh", "0123456789ABCDEF"),
        ("", ""),
    ] {
        assert_eq!(clean_code(text), want);
    }
}

#[test]
fn arguments() {
    let parse = |args: &[&str]| parse_args(args.iter().map(|s| s.to_string()));
    assert!(parse(&[]).is_some_and(|a| !a.link));
    assert!(parse(&["--link"]).is_some_and(|a| a.link && a.instance.is_none()));
    let both = parse(&["--link", "--instance=mock-a"]);
    assert_eq!(both.and_then(|a| a.instance).as_deref(), Some("mock-a"));
    for bad in ["x", "--link=1", "--instance", "--instance=", "--instance=a"] {
        assert!(parse(&[bad]).is_none(), "{bad}");
    }
}
