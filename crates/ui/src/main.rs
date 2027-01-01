//! `hushwisp-ui.exe`: shows the state of the host, the sign-in, the library, friends and chats.
//!
//! The host starts this process with a pipe on stdin and stdout. Nothing else may print.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod chat;
mod covers;
mod downloads;
mod fonts;
mod friends;
mod library;
mod link;
mod play;
#[cfg(test)]
mod tests;
mod text;
mod update;
mod view;
mod welcome;

use std::cell::{OnceCell, RefCell};
use std::io;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::thread;

use hushwisp_ipc::{brand, Secret, Stage, UiMsg};
use hushwisp_log::{log, Os, Proc};
use qrcode::{Color, EcLevel, QrCode};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, PlatformError, Rgb8Pixel, Rgba8Pixel,
    SharedPixelBuffer, SharedString, VecModel,
};

use covers::Covers;
use downloads::Content;
use friends::{Doors, People};
use library::{Filter, Games, Show, Sort, Table};
use link::{Event, Link};
use update::Upkeep;
use view::{Offer, State};

slint::slint! {
    #[edition = "1.19"]
    export {
        Aim, Ask, AskPlace, Chat, ChatRow, DlcItem, Downloads, ExtraView, Fold, FriendItem,
        Friends, Game, GameRow, GoalItem, Job, Library, LicenceItem, Line, LineKind, Main,
        MainWindow, MenuChoice, Page, Palette, PlayAsk, PlayView, RowKind, RunView, SignIn, Tab,
        ThisPc, UnsavedItem, Updates, Web
    } from "ui/main.slint";
}

const EXIT_BAD_ARGS: u8 = 2;
const EXIT_MISMATCH: u8 = 4;

/// Sign-in by password against the real service is not proven yet, so only a mock and the attended
/// build show it.
const PASSWORD_SIGN_IN: bool = cfg!(feature = "attended");

/// Limits of a message to the host, in bytes.
const MAX_ACCOUNT: usize = 64;
const MAX_PASSWORD: usize = 245;
const MAX_CODE: usize = 16;

/// Set before the event loop is asked to end.
static EXIT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    /// Set on the UI thread only, so that the other threads can reach it through the event loop.
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

struct Args {
    link: bool,
    instance: Option<String>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Option<Args> {
    let mut out = Args {
        link: false,
        instance: None,
    };
    for arg in args {
        match arg.split_once('=') {
            None if arg == "--link" => out.link = true,
            Some(("--instance", name)) if !name.is_empty() => out.instance = Some(name.to_owned()),
            _ => return None,
        }
    }
    // An instance is only known to the host that started us.
    (out.link || out.instance.is_none()).then_some(out)
}

fn main() -> ExitCode {
    hushwisp_net::keep_heap_out_of_crash_reports();
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect();
    // The setup asks this of a new version before it closes the old one.
    if args.as_deref().is_some_and(|args| args == ["--version"]) {
        return ExitCode::SUCCESS;
    }
    let Some(args) = args.and_then(|args| parse_args(args.into_iter())) else {
        return EXIT_BAD_ARGS.into();
    };
    if !args.link {
        return match start_host(None) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    hushwisp_log::init(Proc::Ui, args.instance.as_deref());
    // The benchmark tool looks for this name to keep the attended build out of the package.
    #[cfg(feature = "attended")]
    log!(Warn, "ui.attended");
    match run(args.instance) {
        Ok(()) => {
            APP.with(|app| {
                if let Some(app) = app.get() {
                    app.games.covers().stop();
                    app.people.pictures().stop();
                }
            });
            let code = EXIT.load(SeqCst);
            log!(Info, "ui.end", code = Os(code.into()));
            // Not a return: the reader thread may still wait on stdin.
            std::process::exit(code.into());
        }
        Err(_) => {
            log!(Error, "ui.no_window");
            ExitCode::FAILURE
        }
    }
}

/// A test window must never contact anybody.
fn fetch_for(instance: Option<&str>) -> Option<covers::Fetch> {
    instance
        .is_none()
        .then(|| covers::download(&covers::COVERS))
}

/// The same for the pictures of friends, which are made up there.
fn fetch_avatars_for(instance: Option<&str>) -> covers::Fetch {
    match instance {
        Some(_) => covers::made_up(),
        None => covers::download(&covers::AVATARS),
    }
}

fn run(instance: Option<String>) -> Result<(), PlatformError> {
    // A test window must not end up behind the button of a real one.
    if instance.is_none() && !hushwisp_log::set_app_id(brand::APP_ID) {
        log!(Warn, "ui.no_app_id");
    }
    let failed = |e: io::Error| PlatformError::from(e.to_string());
    let fetch = fetch_for(instance.as_deref());
    let folder = hushwisp_log::data_dir(instance.as_deref()).map(|dir| dir.join("covers"));
    let covers = Covers::new(&covers::COVERS, folder, fetch, |done| {
        to_window(move |app| {
            let id = done.id;
            app.games.covers().finished(done);
            app.games.row_changed(id);
            app.refresh_content();
        });
    });
    let fetch = fetch_avatars_for(instance.as_deref());
    // No folder: the number of a picture names a person, so it never gets to the disk.
    let avatars = Covers::new(&covers::AVATARS, None, Some(fetch), |done| {
        to_window(move |app| {
            let id = done.id;
            app.people.pictures().finished(done);
            app.picture_done(id);
        });
    });
    let app = App::new(Link::stdout().map_err(failed)?, covers, avatars, instance)?;
    APP.with(|slot| slot.set(app).is_ok());

    thread::Builder::new()
        .name("fs-win-rx".to_owned())
        .spawn(|| {
            link::read_loop(&mut io::stdin().lock(), |event| {
                to_window(move |app| app.handle(event));
            });
        })
        .map_err(failed)?;
    // The window appears with the first state, not empty.
    slint::run_event_loop_until_quit()
}

/// Runs `f` on the UI thread.
fn to_window(f: impl FnOnce(&App) + Send + 'static) {
    // Fails only if the window is closing.
    let _ = slint::invoke_from_event_loop(move || {
        APP.with(|app| {
            if let Some(app) = app.get() {
                f(app);
            }
        });
    });
}

fn end(code: u8) {
    EXIT.store(code, SeqCst);
    // Fails only if the loop has already ended.
    let _ = slint::quit_event_loop();
}

struct App {
    window: MainWindow,
    state: RefCell<State>,
    games: Rc<Games>,
    play: Rc<play::Games>,
    content: RefCell<Content>,
    /// The tab Downloads. Empty while nobody sees it.
    downloads: Rc<VecModel<Line>>,
    /// The open chat.
    lines: Rc<chat::Lines>,
    people: Rc<People>,
    upkeep: RefCell<Upkeep>,
    doors: RefCell<Doors>,
    link: Link,
    instance: Option<String>,
    /// The address in the QR code that is shown.
    qr_address: RefCell<String>,
}

impl App {
    fn new(
        link: Link,
        covers: Covers,
        avatars: Covers,
        instance: Option<String>,
    ) -> Result<Rc<Self>, PlatformError> {
        let games = Rc::new(Games::new(Rc::new(covers)));
        let window = MainWindow::new()?;
        let app = Rc::new_cyclic(|app| App {
            window,
            play: play::Games::new(App::play_hooks(app)),
            state: RefCell::new(State::new()),
            people: Rc::new(People::new(Rc::new(avatars), games.clone())),
            games,
            content: RefCell::default(),
            lines: Rc::default(),
            downloads: Rc::default(),
            upkeep: RefCell::default(),
            doors: RefCell::default(),
            link,
            instance,
            qr_address: RefCell::default(),
        });
        let window = &app.window;
        window.global::<Main>().set_icon(app_icon());
        window.global::<Main>().set_version(text::VERSION.into());
        window.global::<Main>().set_build(text::build().into());
        window
            .global::<Library>()
            .set_rows(ModelRc::from(app.games.clone()));
        window
            .global::<Friends>()
            .set_rows(ModelRc::from(app.people.clone()));
        window
            .global::<Chat>()
            .set_rows(ModelRc::from(app.lines.clone()));
        app.connect();
        app.connect_content();
        app.connect_friends();
        app.connect_chat();
        app.connect_updates();
        app.connect_play();
        app.refresh();
        Ok(app)
    }

    fn connect(self: &Rc<Self>) {
        /// Wraps a method for a callback, which must not keep the app alive.
        fn on<A>(app: &Rc<App>, f: impl Fn(&App, A) + 'static) -> impl Fn(A) + 'static {
            let app: Weak<App> = Rc::downgrade(app);
            move |arg| {
                if let Some(app) = app.upgrade() {
                    f(&app, arg);
                }
            }
        }

        let main = self.window.global::<Main>();
        let act = on(self, |app, msg: UiMsg| app.act(&msg));
        let act = Rc::new(act);
        let send = |msg: fn() -> UiMsg| {
            let act = act.clone();
            move || act(msg())
        };
        main.on_resume(send(|| UiMsg::Resume));
        main.on_quit(send(|| UiMsg::Quit));
        let restart = on(self, |app, ()| app.restart());
        main.on_restart(move || restart(()));

        let sign_in = self.window.global::<SignIn>();
        sign_in.on_start_qr(send(|| UiMsg::StartQr));
        let saved = on(self, |app, ()| app.saved());
        sign_in.on_saved(move || saved(()));
        sign_in.on_sign_out(send(|| UiMsg::SignOut));
        let again = on(self, |app, ()| {
            app.state.borrow_mut().sign_in_again();
            app.refresh();
        });
        sign_in.on_sign_in_again(move || again(()));
        let start = on(self, |app, (account, password): (_, _)| {
            app.start_password(account, password);
        });
        sign_in.on_start_password(move |account, password| start((account, password)));
        let code = on(self, |app, code| app.send_code(code));
        sign_in.on_send_code(code);
        let cancel = on(self, |app, ()| {
            let attempt = app.state.borrow().auth.attempt;
            app.link.send(&UiMsg::CancelSignIn { attempt });
        });
        sign_in.on_cancel(move || cancel(()));
        sign_in.on_clean_code(|text: SharedString| clean_code(&text).into());

        let library = self.window.global::<Library>();
        let filter = on(self, |app, ()| {
            app.games.apply(&app.filter());
            app.refresh_library();
        });
        library.on_filter_edited(move || filter(()));
        library.on_select(on(self, |app, row: i32| {
            app.games.select(row as usize);
            app.refresh_library();
        }));
        let scrolled = on(self, |app, (first, count): (i32, i32)| {
            // The window may have moved to another screen since the last load.
            let scale = app.window.window().scale_factor();
            app.games.covers().set_scale(scale);
            app.games
                .scrolled(first.max(0) as usize, count.max(0) as usize);
        });
        library.on_scrolled(move |first, count| scrolled((first, count)));

        self.window.window().on_close_requested(|| {
            end(0);
            CloseRequestResponse::HideWindow
        });
    }

    fn handle(&self, event: Event) {
        match event {
            Event::Hello { mock, same } => {
                // Also on a mismatch, so that the host sees it, too.
                self.link.hello();
                self.window.global::<Main>().set_mock(mock);
                let sign_in = self.window.global::<SignIn>();
                sign_in.set_password_form(mock || PASSWORD_SIGN_IN);
                if !same {
                    end(EXIT_MISMATCH);
                }
                return;
            }
            Event::Bye => return end(0),
            Event::Broken => return end(EXIT_MISMATCH),
            Event::Focus => return self.window.window().set_minimized(false),

            Event::State(snapshot) => self.state.borrow_mut().set_snapshot(snapshot),
            Event::Denied(denial) => {
                self.upkeep.borrow_mut().accepted = false;
                let mut state = self.state.borrow_mut();
                state.set_why_saving(self.play.why_saving());
                state.set_denied(denial);
            }
            Event::Auth(view) => {
                let signed_out = view.stage == Stage::Out;
                // A new sign-in has succeeded, perhaps in the place of a held one.
                let replaced = view.stage == Stage::Connecting
                    && view::in_attempt(self.state.borrow().auth.stage);
                if self.state.borrow_mut().set_auth(view) {
                    self.set_table(None);
                    self.content.borrow_mut().sign_in_ended();
                    self.play.sign_in_ended();
                    self.games.set_jobs(Vec::new());
                    self.window.global::<Library>().set_scroll_y(0.0);
                    self.friends_ended();
                }
                if signed_out || replaced {
                    // The next user must not see what this one looked for.
                    self.window.global::<Library>().set_search("".into());
                    self.games.covers().wipe();
                    self.friends_ended();
                }
            }
            Event::Gap(gap) => {
                if self.state.borrow_mut().set_gap(gap) {
                    self.set_table(None);
                }
            }
            Event::Library(table) => {
                self.state.borrow_mut().set_library(table.unknown);
                self.set_utc_offset(table.utc_offset_min);
                self.set_table(Some(*table));
                // The names of what friends play come from it.
                self.people.games_changed();
            }
            Event::Downloads(picture) => return self.set_picture(picture),
            Event::Folders(folders) => return self.set_folders(folders),
            Event::App(info) => return self.set_info(info),
            Event::RowState { id, flags } => return self.set_row_state(id, flags),
            Event::Done { request, why, code } => return self.set_done(request, why, code),
            Event::Social(social) => return self.set_social(social),
            Event::Friends(friends) => return self.set_friends(friends),
            Event::Friend(friend) => return self.set_friend(friend),
            Event::Unread(counts) => return self.set_unread(counts),
            Event::Chat {
                friend,
                flags,
                lines,
            } => return self.set_chat(friend, flags, lines),
            Event::Said {
                request,
                friend,
                why,
                code,
            } => return self.set_said(request, friend, why, code),
            Event::Show(show) => return self.show_what(show),
            Event::Update(update) => return self.set_update(update),
            Event::Pc(pc) => return self.set_pc(pc),
            Event::Play(msg) => return self.set_play(msg),
            Event::Lost => {
                self.state.borrow_mut().set_lost();
                self.play.lost();
                self.window.global::<Main>().set_tab(Tab::Games);
            }
        }
        self.refresh();
        // The first state or the loss of the host. Until then there is nothing to show.
        if !self.window.window().is_visible() && self.window.show().is_err() {
            log!(Error, "ui.show_failed");
            end(1);
        }
    }

    /// A click. All but two kinds are answered with a new view or a denial, and until then a
    /// second one does nothing. A password above all must be sent only once.
    fn act(&self, msg: &UiMsg) {
        let answered = !matches!(msg, UiMsg::Resume | UiMsg::Quit);
        {
            let mut state = self.state.borrow_mut();
            if answered && state.busy {
                return;
            }
            state.acted();
            state.busy |= answered;
        }
        self.link.send(msg);
        self.refresh();
    }

    /// The button about the saved sign-in.
    fn saved(&self) {
        let offer = self.state.borrow().offer();
        match offer {
            Offer::Nothing => {}
            Offer::TryAgain | Offer::UseSaved => self.act(&UiMsg::UseSaved),
            Offer::SignOut => self.act(&UiMsg::SignOut),
        }
    }

    fn restart(&self) {
        match start_host(self.instance.as_deref()) {
            Ok(()) => end(0),
            Err(_) => {
                self.state.borrow_mut().restart_failed = true;
                self.refresh();
            }
        }
    }

    fn start_password(&self, account: SharedString, password: SharedString) {
        let account = account.trim();
        if account.is_empty() || password.is_empty() {
            return;
        }
        if account.len() > MAX_ACCOUNT || password.len() > MAX_PASSWORD {
            self.state.borrow_mut().password_too_long();
            return self.refresh();
        }
        self.act(&UiMsg::StartPassword {
            account: account.to_owned(),
            password: Secret::from_vec(password.as_bytes().to_vec()),
        });
    }

    fn send_code(&self, code: SharedString) {
        let (attempt, kind) = {
            let state = self.state.borrow();
            (state.auth.attempt, state.code_kind())
        };
        let code = clean_code(&code);
        if let (false, Some(kind)) = (code.is_empty(), kind) {
            let code = Secret::from_vec(code.into_bytes());
            self.act(&UiMsg::GuardCode {
                attempt,
                kind,
                code,
            });
        }
    }

    fn filter(&self) -> Filter {
        let library = self.window.global::<Library>();
        Filter {
            search: library.get_search().into(),
            show: match library.get_show() {
                1 => Show::Installed,
                2 => Show::NotInstalled,
                _ => Show::All,
            },
            sort: match library.get_sort() {
                1 => Sort::LastPlayed,
                2 => Sort::Playtime,
                _ => Sort::Name,
            },
            extras: library.get_extras(),
        }
    }

    fn set_table(&self, table: Option<Table>) {
        self.games
            .covers()
            .set_scale(self.window.window().scale_factor());
        self.games.set_table(table, &self.filter());
        self.content.borrow_mut().moved_now();
        self.refresh_library();
    }

    fn refresh_library(&self) {
        use slint::Model;
        let library = self.window.global::<Library>();
        library.set_current(self.games.selected_row().map_or(-1, |row| row as i32));
        library.set_empty_text(match (self.games.row_count(), self.games.total()) {
            (1.., _) => "".into(),
            (0, 0) if self.games.unknown() > 0 => text::NO_DETAILS.into(),
            (0, 0) => text::NO_GAMES.into(),
            (0, _) if !library.get_search().is_empty() => text::NO_MATCH.into(),
            (0, _) => text::NOTHING_HERE.into(),
        });
    }

    fn refresh(&self) {
        let state = self.state.borrow();
        let main = self.window.global::<Main>();
        main.set_title(state.title().into());
        main.set_detail(state.detail().into());
        main.set_can_resume(state.can_resume());
        main.set_lost(state.lost());
        let (notice, offer) = state.notice();
        if main.get_notice() != notice {
            // It stands above everything else.
            self.content.borrow_mut().moved_now();
        }
        main.set_notice(notice.into());
        main.set_notice_for_games(state.notice_for_games());
        main.set_notice_button(offer.label().into());
        main.set_core(state.core().into());
        main.set_trust(state.trust().into());
        main.set_signed_in(state.signed_in());

        let sign_in = self.window.global::<SignIn>();
        sign_in.set_busy(state.busy);
        sign_in.set_saved_button(state.offer().label().into());
        sign_in.set_seen(state.auth.seen);
        sign_in.set_guard_text(state.guard().into());
        sign_in.set_code_entry(state.code_kind().is_some());
        sign_in.set_account_title(state.account_title().into());
        sign_in.set_connection(state.connection().into());
        sign_in.set_expiry(state.expiry().into());
        sign_in.set_can_sign_out(state.can_sign_out());
        if state.auth.stage == Stage::In {
            sign_in.set_account("".into());
        }

        let page = state.page();
        let address = match page {
            Page::Qr => state.auth.url.as_str(),
            _ => "",
        };
        if *self.qr_address.borrow() != address {
            sign_in.set_qr(qr_image(address).unwrap_or_default());
            *self.qr_address.borrow_mut() = address.to_owned();
        }
        drop(state);
        self.refresh_content();
        // Last, so that a new page starts with the right content.
        main.set_page(page);
    }
}

/// What a guard code can hold: capitals and digits.
fn clean_code(text: &str) -> String {
    let mut code: String = text
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    code.truncate(MAX_CODE);
    code
}

/// One pixel per module, with the empty border of 4 modules that scanners need.
fn qr_image(address: &str) -> Option<Image> {
    const BORDER: usize = 4;
    if address.is_empty() {
        return None;
    }
    let code = QrCode::with_error_correction_level(address, EcLevel::M).ok()?;
    let width = code.width();
    let size = width + 2 * BORDER;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(size as u32, size as u32);
    let pixels = buffer.make_mut_slice();
    pixels.fill(Rgb8Pixel::new(255, 255, 255));
    for (at, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let (x, y) = (at % width + BORDER, at / width + BORDER);
            pixels[y * size + x] = Rgb8Pixel::new(0, 0, 0);
        }
    }
    Some(Image::from_rgb8(buffer))
}

/// The first picture of our own icon file: 32 x 32, uncompressed, BGRA, bottom row first.
/// Windows does not take the icon of the exe for the window by itself.
fn app_icon() -> Image {
    const SIZE: usize = 32;
    const ICO: &[u8] = include_bytes!("../../host/app.ico");
    // The first directory entry ends with the offset of its picture, which has a 40-byte header.
    let start = u32::from_le_bytes([ICO[18], ICO[19], ICO[20], ICO[21]]) as usize + 40;
    let pixels = &ICO[start..start + SIZE * SIZE * 4];

    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(SIZE as u32, SIZE as u32);
    let rows = pixels.as_chunks::<{ SIZE * 4 }>().0.iter().rev();
    for (to, from) in buffer
        .make_mut_slice()
        .iter_mut()
        .zip(rows.flat_map(|row| row.as_chunks::<4>().0))
    {
        *to = Rgba8Pixel::new(from[2], from[1], from[0], from[3]);
    }
    Image::from_rgba8(buffer)
}

/// A test window must never start the real core, so it asks for a mock with the same name.
///
/// The new host inherits copies of our two pipe ends and keeps them unused. That is harmless: the
/// other ends are gone, and it passes only listed handles on.
fn start_host(instance: Option<&str>) -> io::Result<()> {
    let mut exe: PathBuf = std::env::current_exe()?;
    exe.set_file_name("hushwisp.exe");
    let mut command = Command::new(&exe);
    if let Some(id) = instance {
        let id = id.strip_prefix("mock-").unwrap_or(id);
        command.arg(format!("--mock=id={id}"));
    }
    exe.pop();
    command
        .current_dir(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
