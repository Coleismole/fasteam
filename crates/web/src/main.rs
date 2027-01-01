//! `hushwisp-web.exe`: shows Steam's web pages in a window of their own.
//!
//! The host starts this process with a pipe on stdin and stdout. Nothing else may print. It opens
//! no page by itself and ends with its window. The host deletes its folder.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod pages;
mod rules;
mod view;
mod window;

use std::cell::{Cell, OnceCell, RefCell};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::thread;

use hushwisp_ipc::{
    brand, read_to_web, write_from_web, FromWeb, Page, ToWeb, WebState, WebWhy, BUILD_ID, PROTO,
};
use hushwisp_log::{log, Code, Os, Proc};
use windows::core::{w, HSTRING};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use rules::{Address, Guard, Verdict};
use view::View;
use window::{Button, Mailbox, Window};

const EXIT_FAILED: u8 = 1;
const EXIT_BAD_ARGS: u8 = 2;
const EXIT_MISMATCH: u8 = 4;

thread_local! {
    static APP: OnceCell<App> = const { OnceCell::new() };
}

#[cfg_attr(test, derive(Debug, PartialEq))]
struct Args {
    instance: Option<String>,
    /// A page that is built in, instead of those of Steam.
    selftest: bool,
}

/// `None` also without `--link`: only the host can start this program.
fn parse_args(args: impl Iterator<Item = String>) -> Option<Args> {
    let mut link = false;
    let mut out = Args {
        instance: None,
        selftest: false,
    };
    for arg in args {
        match arg.split_once('=') {
            None if arg == "--link" => link = true,
            None if arg == "--selftest" => out.selftest = true,
            Some(("--instance", name)) if !name.is_empty() => out.instance = Some(name.to_owned()),
            _ => return None,
        }
    }
    (link && (out.instance.is_some() || !out.selftest)).then_some(out)
}

fn main() -> ExitCode {
    hushwisp_net::keep_heap_out_of_crash_reports();
    // They can add arguments to the browser, such as one that opens it for every other program.
    for (name, _) in std::env::vars_os() {
        if browser_setting(&name.to_string_lossy()) {
            std::env::remove_var(name);
        }
    }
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
    hushwisp_log::init(Proc::Web, args.instance.as_deref());
    let code = run(args);
    log!(Info, "web.end", code = Os(code.into()));
    // Neither a return, because the reader thread may still wait on stdin, nor a normal exit: when
    // the browser is slow to end, its DLL sometimes hangs for seconds in there.
    // SAFETY: a plain call on this process. The log and the pipe keep nothing back.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code.into()) };
    ExitCode::FAILURE
}

fn browser_setting(variable: &str) -> bool {
    variable.to_ascii_uppercase().starts_with("WEBVIEW2_")
}

fn run(args: Args) -> u8 {
    // A test window must not end up behind the button of a real one.
    if args.instance.is_none() && !hushwisp_log::set_app_id(brand::APP_ID) {
        log!(Warn, "web.no_app_id");
    }
    let Ok(to_host) = io::stdout().as_handle().try_clone_to_owned() else {
        return EXIT_FAILED;
    };
    let to_host = Link(RefCell::new(to_host.into()));
    let keep = match greet(&mut io::stdin().lock(), &to_host) {
        Ok(keep) => keep,
        Err(code) => return code,
    };
    let real = args.instance.is_none() || args.selftest;
    if let Some(why) = real.then(view::missing).flatten() {
        to_host.failed(why);
        return EXIT_FAILED;
    }
    let name = if keep { "web-kept" } else { "web" };
    let folder = hushwisp_log::data_dir(args.instance.as_deref()).map(|dir| dir.join(name));
    // SAFETY: the first use of COM on this thread, which keeps it to its end.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let window = Window::new(args.instance.is_some(), on_window);
    let (Some(folder), true, Ok(window)) = (folder, com.is_ok(), window) else {
        to_host.failed(WebWhy::Create);
        return EXIT_FAILED;
    };

    let mailbox = window.mailbox();
    let handle = window.handle();
    let app = App {
        to_host,
        window,
        look: match (args.selftest, real) {
            (true, _) => Look::Selftest,
            (_, true) => Look::Real,
            (_, false) => Look::Nothing,
        },
        view: RefCell::default(),
        guard: Rc::default(),
        note: RefCell::default(),
        wanted: RefCell::default(),
        licence: RefCell::default(),
        next: RefCell::default(),
        reported: Cell::default(),
        closing: Cell::default(),
        code: Cell::default(),
    };
    let (look, guard) = (app.look, app.guard.clone());
    APP.with(|slot| slot.set(app).is_ok());
    let reader = thread::Builder::new().name("fs-web-rx".to_owned());
    if reader.spawn(move || read_loop(mailbox)).is_err() {
        return EXIT_FAILED;
    }
    match look {
        // The host has rules about the folder, and its tests need one.
        Look::Nothing => made_up(&folder),
        _ => view::start(
            handle,
            &folder,
            keep,
            look == Look::Selftest,
            guard,
            on_view,
        ),
    }
    with_app(|app| {
        app.window.run();
        app.code.get()
    })
    .unwrap_or(EXIT_FAILED)
}

/// The first message each way. `Ok` holds whether the folder stays.
fn greet(from_host: &mut impl Read, to_host: &Link) -> Result<bool, u8> {
    let Ok(Some(ToWeb::Hello {
        proto, build, keep, ..
    })) = read_to_web(from_host)
    else {
        log!(Error, "web.no_greeting");
        return Err(EXIT_MISMATCH);
    };
    // Also on a mismatch, so that the host sees it, too.
    to_host.send(&FromWeb::Hello {
        proto: PROTO,
        build: BUILD_ID,
    });
    if (proto, build) != (PROTO, BUILD_ID) {
        log!(Error, "web.mismatch");
        return Err(EXIT_MISMATCH);
    }
    Ok(keep)
}

/// Runs on `fs-web-rx` until the host says goodbye, is gone or sends something malformed.
fn read_loop(window: Mailbox) {
    let mut stdin = io::stdin().lock();
    loop {
        match read_to_web(&mut stdin) {
            Ok(Some(ToWeb::Open { page, id })) => window.open(page, id),
            Ok(Some(ToWeb::Licence(page))) => window.licence(page.app, page.id),
            Ok(Some(ToWeb::Focus)) => window.focus(),
            Ok(Some(ToWeb::Bye)) | Ok(None) => break,
            Ok(Some(ToWeb::Hello { .. })) | Err(_) => {
                log!(Warn, "web.host_lost");
                break;
            }
        }
    }
    window.bye();
}

fn made_up(folder: &Path) {
    let file: PathBuf = folder.join("made-up");
    let made = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(file, "test"));
    log!(Info, "web.made_up", ok = made.is_ok());
}

struct Link(RefCell<File>);

impl Link {
    /// An error means that the host is gone, which the reader reports.
    fn send(&self, msg: &FromWeb) {
        let _ = write_from_web(&mut *self.0.borrow_mut(), msg);
    }

    fn failed(&self, why: WebWhy) {
        log!(Error, "web.failed", why = Code(why.code()));
        self.send(&FromWeb::State {
            state: WebState::Failed,
            why,
        });
    }
}

/// What the window holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Real,
    /// The real browser part with a page that is built in.
    Selftest,
    /// No browser part at all.
    Nothing,
}

struct App {
    to_host: Link,
    window: Window,
    look: Look,
    /// Empty until the browser part is ready.
    view: RefCell<Option<View>>,
    guard: Rc<RefCell<Guard>>,
    note: RefCell<Note>,
    /// The page that the host asked for last, until it can be opened.
    wanted: RefCell<Option<Wanted>>,
    /// The licence that was opened last, until its page is there.
    licence: RefCell<Option<(u32, Address)>>,
    /// An address that a page asked for and the rules allow.
    next: RefCell<Option<String>>,
    reported: Cell<Option<WebState>>,
    closing: Cell<bool>,
    code: Cell<u8>,
}

enum Wanted {
    Page(Page, u32),
    /// With its app.
    Licence(u32, String),
}

/// About the last thing that did not work. It goes with the next page.
#[derive(Default)]
struct Note {
    text: String,
    /// What the button Open in browser opens in place of the page.
    offer: Option<Address>,
}

/// `None` only before the app exists.
fn with_app<T>(f: impl FnOnce(&App) -> T) -> Option<T> {
    APP.with(|app| app.get().map(f))
}

fn on_window(event: window::Event) {
    with_app(|app| app.on_window(event));
}

fn on_view(event: view::Event) {
    with_app(|app| app.on_view(event));
}

impl App {
    fn on_window(&self, event: window::Event) {
        use window::Event as E;
        match event {
            E::Open(..) | E::Licence(..) | E::Focus if self.closing.get() => {}
            // The host has the same rule, but it may not have heard yet that a payment has begun.
            E::Open(..) | E::Licence(..) if self.guard.borrow().payment() => self.window.show(),
            E::Open(page, id) => self.want(Wanted::Page(page, id)),
            E::Licence(app, id) => self.want(Wanted::Licence(app, id)),
            E::Focus => self.window.show(),
            E::Bye | E::Close => self.close(),
            E::TimeUp => {
                if self.closing.get() {
                    log!(Warn, "web.browser_stays");
                    window::quit();
                }
            }
            E::Moved => self.arrange(),
            E::Rescaled => {
                self.window.set_font();
                self.arrange();
            }
            E::IntoPage { forward } => self.with_view(|view| view.focus(forward)),
            E::Later => {
                let next = self.next.borrow_mut().take();
                if let Some(address) = next {
                    self.with_view(|view| view.go(&address));
                }
            }
            E::Click(Button::Back) => self.with_view(View::back),
            E::Click(Button::Reload) => self.with_view(View::reload),
            E::Click(Button::Browser) => self.open_outside(),
        }
    }

    fn on_view(&self, event: view::Event) {
        use view::Event as E;
        match event {
            E::Ready(view) if self.closing.get() => view.close(),
            E::Ready(view) => {
                *self.view.borrow_mut() = Some(view);
                self.arrange();
                if self.window.has_focus() {
                    self.with_view(|view| view.focus(true));
                }
                self.open_wanted();
            }
            E::Failed(code) => {
                log!(Error, "web.create_failed", code = Os(code));
                self.fail(WebWhy::Create);
            }
            E::Crashed => self.fail(WebWhy::Crashed),
            E::Gone => {
                if self.closing.get() {
                    window::quit();
                }
            }
            E::Opened => {
                self.set_note(String::new(), None);
                self.report();
            }
            E::History => self.refresh(),
            E::Refused(verdict) => self.refused(verdict),
            E::NotLoaded { bad_certificate } => {
                let text = match bad_certificate {
                    true => "The security certificate of this host is not valid. The page was not opened.",
                    false => "The page could not be loaded. Check your connection, then press Reload.",
                };
                self.set_note(text.to_owned(), None);
            }
            E::Download(file) => {
                let text = match file {
                    Some(_) => {
                        "hushwisp does not download files from pages. Your browser can do it."
                    }
                    None => "hushwisp does not download files from pages.",
                };
                self.set_note(text.to_owned(), file);
            }
            E::PageStopped => {
                self.set_note("The page has stopped. Press Reload.".to_owned(), None);
            }
            E::OutOfPage { forward } => {
                if !self.window.focus_strip(forward) {
                    self.with_view(|view| view.focus(forward));
                }
            }
        }
    }

    fn with_view(&self, f: impl FnOnce(&View)) {
        if let Some(view) = self.view.borrow().as_ref() {
            f(view);
        }
    }

    fn want(&self, wanted: Wanted) {
        self.window.show();
        *self.wanted.borrow_mut() = Some(wanted);
        self.open_wanted();
    }

    fn open_wanted(&self) {
        if self.look != Look::Nothing && self.view.borrow().is_none() {
            return;
        }
        let Some(wanted) = self.wanted.take() else {
            return;
        };
        let address = match &wanted {
            Wanted::Page(page, id) => pages::address(*page, *id),
            Wanted::Licence(_, id) => pages::licence(id),
        };
        *self.licence.borrow_mut() = match &wanted {
            Wanted::Page(..) => None,
            Wanted::Licence(app, _) => Address::parse(&address).map(|address| (*app, address)),
        };
        match self.look {
            Look::Real => self.with_view(|view| view.go(&address)),
            Look::Selftest => self.with_view(|view| view.go(view::SELFTEST)),
            Look::Nothing => {
                self.set_note("TEST MODE. There is no page here.".to_owned(), None);
            }
        }
        if self.look != Look::Real {
            // So the rules of the host about a payment can be tested.
            self.say_state(match wanted {
                Wanted::Page(Page::Cart, _) => WebState::Payment,
                _ => WebState::Open,
            });
            self.say_licence(|_| true);
        } else if self.reported.get().is_none() {
            self.say_state(WebState::Open);
        }
    }

    /// Tells the host about the page that is open.
    fn report(&self) {
        if self.look == Look::Real {
            self.say_state(match self.guard.borrow().payment() {
                true => WebState::Payment,
                false => WebState::Open,
            });
            let guard = self.guard.borrow();
            self.say_licence(|wanted| guard.shown().is_some_and(|page| page.is_page(wanted)));
        }
    }

    /// Once, when the page of the licence is there: only then can the user accept it.
    fn say_licence(&self, is_open: impl FnOnce(&Address) -> bool) {
        let mut licence = self.licence.borrow_mut();
        if let Some((app, _)) = licence.take_if(|(_, address)| is_open(address)) {
            self.to_host.send(&FromWeb::Licence(app));
        }
    }

    fn say_state(&self, state: WebState) {
        if self.reported.replace(Some(state)) != Some(state) {
            let why = WebWhy::None;
            self.to_host.send(&FromWeb::State { state, why });
        }
    }

    fn refused(&self, verdict: Verdict) {
        match verdict {
            Verdict::Allow | Verdict::Cancel => {}
            Verdict::Offer(to) => {
                let host = to.host();
                let text = format!("{host} does not belong to Steam. It was not opened here.");
                self.set_note(text, Some(to));
            }
            Verdict::Go(address) => {
                // Not from within the event that has just stopped another navigation.
                *self.next.borrow_mut() = Some(address);
                self.window.later();
            }
            Verdict::Show(show) => self.to_host.send(&FromWeb::Page(show)),
            Verdict::NeedsSteam => {
                let text = "This needs Steam. hushwisp did not start it.";
                self.set_note(text.to_owned(), None);
            }
        }
    }

    fn set_note(&self, text: String, offer: Option<Address>) {
        *self.note.borrow_mut() = Note { text, offer };
        self.refresh();
    }

    fn refresh(&self) {
        let guard = self.guard.borrow();
        let note = self.note.borrow();
        let mut lines = Vec::new();
        let host = guard.shown().map_or("", Address::host);
        lines.extend(guard.warning());
        if !note.text.is_empty() {
            lines.push(note.text.clone());
        }
        let back = self.view.borrow().as_ref().is_some_and(View::can_go_back);
        self.window.enable(Button::Back, back);
        let open = guard.shown().is_some();
        self.window.enable(Button::Reload, open);
        let outside = guard.outside(note.offer.as_ref()).is_some();
        self.window.enable(Button::Browser, outside);
        self.window.set_texts(host, &lines.join("\n"));
    }

    fn arrange(&self) {
        self.window.arrange();
        let area = self.window.page_area();
        self.with_view(|view| view.place(area));
    }

    /// Only from a click on our own button.
    fn open_outside(&self) {
        let guard = self.guard.borrow();
        let note = self.note.borrow();
        let Some(address) = guard.outside(note.offer.as_ref()) else {
            return;
        };
        // A test must not open anything in the browser of whoever runs it.
        if self.look != Look::Real {
            return;
        }
        let address = HSTRING::from(address.as_str());
        // SAFETY: the strings outlive the call. The address is https and was checked.
        unsafe { ShellExecuteW(None, w!("open"), &address, None, None, SW_SHOWNORMAL) };
    }

    fn fail(&self, why: WebWhy) {
        if self.closing.get() {
            return;
        }
        self.to_host.failed(why);
        self.code.set(EXIT_FAILED);
        self.closing.set(true);
        window::quit();
    }

    /// Ends the browser first, so that the host can delete its folder.
    fn close(&self) {
        if self.closing.replace(true) {
            return;
        }
        self.window.hide();
        let timer = self.window.start_close_timer();
        // Without a view there is no page yet. If one is being made, the end of this process and
        // the job of the host stop it.
        match self.view.borrow().as_ref() {
            Some(view) if timer => view.close(),
            _ => window::quit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &str) -> Option<Args> {
        parse_args(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn an_order_during_a_payment() {
        let nobody = File::options().write(true).open("NUL").unwrap();
        let app = App {
            to_host: Link(RefCell::new(nobody)),
            window: Window::new(true, |_| {}).unwrap(),
            look: Look::Nothing,
            view: RefCell::default(),
            guard: Rc::default(),
            note: RefCell::default(),
            wanted: RefCell::default(),
            licence: RefCell::default(),
            next: RefCell::default(),
            reported: Cell::default(),
            closing: Cell::default(),
            code: Cell::default(),
        };
        let open = || {
            app.on_window(window::Event::Open(Page::Store, 0));
            app.reported.take()
        };
        let checkout = "https://checkout.steampowered.com/checkout/";
        for page in [checkout, "https://pay.example/"] {
            app.guard.borrow_mut().opened(page);
            assert!(open().is_none() && app.wanted.borrow().is_none());
        }
        let store = "https://store.steampowered.com/";
        app.guard.borrow_mut().opened(store);
        assert!(open() == Some(WebState::Open));
    }

    #[test]
    fn variables_of_the_browser() {
        assert!(browser_setting("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"));
        assert!(browser_setting("WebView2_User_Data_Folder"));
        assert!(!browser_setting("PATH") && !browser_setting("MY_WEBVIEW2_X"));
    }

    #[test]
    fn arguments() {
        let args = |instance: Option<&str>, selftest| {
            Some(Args {
                instance: instance.map(str::to_owned),
                selftest,
            })
        };
        assert_eq!(parse("--link"), args(None, false));
        let mock = args(Some("mock-a1"), false);
        assert_eq!(parse("--link --instance=mock-a1"), mock);
        let test = args(Some("mock-a1"), true);
        assert_eq!(parse("--selftest --instance=mock-a1 --link"), test);
        for bad in [
            "",
            "--instance=mock-a1",
            "--selftest --instance=mock-a1",
            "--link --selftest",
            "--link --instance=",
            "--link --instance",
            "--link=1",
            "--link --selftest=1 --instance=mock-a1",
            "--link https://example.com/",
            "--Link",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
