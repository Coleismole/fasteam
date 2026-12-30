//! `fasteam-ui.exe`: shows the state of the host and passes on the two buttons.
//!
//! The host starts this process with a pipe on stdin and stdout. Nothing else may print.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::io;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::thread;

use fasteam_ipc::{
    read_host, write_ui, CoreState, Denial, HostMsg, ParkReason, ReadError, Snapshot, Trust, UiMsg,
    BUILD_ID, PROTO,
};
use fasteam_log::{log, Code, Os, Proc};
use slint::{CloseRequestResponse, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Weak};

const EXIT_BAD_ARGS: u8 = 2;
const EXIT_MISMATCH: u8 = 4;

/// Set before the event loop is asked to end.
static EXIT: AtomicU8 = AtomicU8::new(0);

slint::slint! {
    #[edition = "1.19"]
    import { AboutSlint, Button, TabWidget } from "std-widgets.slint";

    export component MainWindow inherits Window {
        in property <image> app-icon;
        in property <string> app-title;
        in property <string> status-tab;
        in property <string> about-tab;
        in property <string> version-text;
        in property <string> notice-text;
        in property <string> test-text;
        in property <string> resume-text;
        in property <string> quit-text;
        in property <string> restart-text;

        in property <bool> mock;
        in property <string> state-text;
        in property <string> detail-text;
        in property <bool> can-resume;
        // The host is gone, so only a restart makes sense.
        in property <bool> lost;

        callback resume();
        callback quit();
        callback restart();

        title: app-title;
        icon: app-icon;
        min-width: 480px;
        max-width: 480px;
        min-height: 320px;
        max-height: 320px;

        VerticalLayout {
            if mock: Rectangle {
                height: 26px;
                background: #b45309;
                Text {
                    text: test-text;
                    color: white;
                    font-weight: 700;
                    accessible-role: text;
                }
            }
            TabWidget {
                Tab {
                    title: status-tab;
                    VerticalLayout {
                        padding: 20px;
                        spacing: 10px;
                        Text {
                            text: state-text;
                            font-size: 18px;
                            font-weight: 600;
                            wrap: word-wrap;
                        }
                        Text {
                            text: detail-text;
                            wrap: word-wrap;
                            vertical-stretch: 1;
                        }
                        HorizontalLayout {
                            spacing: 8px;
                            alignment: end;
                            if can-resume && !lost: Button {
                                text: resume-text;
                                primary: true;
                                clicked => { root.resume(); }
                                init => { self.focus(); }
                            }
                            if lost: Button {
                                text: restart-text;
                                primary: true;
                                clicked => { root.restart(); }
                                init => { self.focus(); }
                            }
                            if !lost: Button {
                                text: quit-text;
                                clicked => { root.quit(); }
                            }
                        }
                    }
                }
                Tab {
                    title: about-tab;
                    VerticalLayout {
                        padding: 16px;
                        spacing: 4px;
                        alignment: start;
                        Text {
                            text: app-title;
                            font-size: 18px;
                            font-weight: 600;
                        }
                        Text { text: version-text; }
                        Text {
                            text: notice-text;
                            wrap: word-wrap;
                        }
                        AboutSlint { }
                    }
                }
            }
        }
    }
}

/// All text of the window.
mod text {
    pub const TITLE: &str = "fasteam";
    pub const STATUS_TAB: &str = "Status";
    pub const ABOUT_TAB: &str = "About";
    pub const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));
    pub const NOTICE: &str = "Unofficial. Not affiliated with or endorsed by Valve.";
    pub const TEST_MODE: &str = "TEST MODE";
    pub const RESUME: &str = "Resume";
    pub const QUIT: &str = "Quit";
    pub const RESTART: &str = "Restart";

    pub const STARTING: &str = "Starting Steam core";
    pub const READY: &str = "Steam core running, not signed in";
    pub const WAITING_FOR_GAME: &str = "Waiting for a running game to close";
    pub const STOPPING: &str = "Closing Steam core";
    pub const STOCK_STEAM: &str =
        "Paused because Steam was opened. Close Steam, then choose Resume";
    pub const NO_INSTALL: &str = "Steam is not installed for this user";
    pub const REFUSED: &str = "This Steam version is not supported";
    pub const BUSY: &str = "Another user or program is using this Steam install";
    pub const FAILED: &str = "The core could not start";
    pub const LOST: &str = "The core has stopped";

    pub const TRUST_TESTED: &str = "This Steam version was tested with fasteam.";
    pub const TRUST_COMPATIBLE: &str =
        "This Steam version is new to fasteam but passed all checks.";
    pub const DENIED_GAME: &str = "A game is running. Close it first, then quit.";
    pub const DENIED_NOW: &str = "That is not possible right now.";
    pub const RESTART_FAILED: &str = "fasteam could not be started.";
}

fn state_text(s: &Snapshot) -> String {
    let with_code = |text: &str| format!("{text} (code {})", s.detail);
    match s.state {
        CoreState::Starting => text::STARTING.into(),
        CoreState::Ready => text::READY.into(),
        CoreState::Stopping if s.games > 0 => text::WAITING_FOR_GAME.into(),
        CoreState::Stopping => text::STOPPING.into(),
        CoreState::Parked => match s.park {
            ParkReason::StockSteam => text::STOCK_STEAM.into(),
            ParkReason::NoInstall => text::NO_INSTALL.into(),
            ParkReason::Refused => with_code(text::REFUSED),
            ParkReason::Busy => text::BUSY.into(),
            ParkReason::Failed | ParkReason::None => with_code(text::FAILED),
        },
    }
}

fn detail_text(s: &Snapshot) -> &'static str {
    match (s.state, s.trust) {
        (CoreState::Ready, Trust::Tested) => text::TRUST_TESTED,
        (CoreState::Ready, Trust::Compatible) => text::TRUST_COMPATIBLE,
        _ => "",
    }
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
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect();
    let Some(args) = args.and_then(|args| parse_args(args.into_iter())) else {
        return EXIT_BAD_ARGS.into();
    };
    if !args.link {
        return match start_host(None) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    fasteam_log::init(Proc::Ui, args.instance.as_deref());
    match run(args.instance) {
        Ok(()) => {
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

fn run(instance: Option<String>) -> Result<(), slint::PlatformError> {
    let window = MainWindow::new()?;
    window.set_app_icon(app_icon());
    window.set_app_title(text::TITLE.into());
    window.set_status_tab(text::STATUS_TAB.into());
    window.set_about_tab(text::ABOUT_TAB.into());
    window.set_version_text(text::VERSION.into());
    window.set_notice_text(text::NOTICE.into());
    window.set_test_text(text::TEST_MODE.into());
    window.set_resume_text(text::RESUME.into());
    window.set_quit_text(text::QUIT.into());
    window.set_restart_text(text::RESTART.into());

    window.on_resume(|| send(UiMsg::Resume));
    window.on_quit(|| send(UiMsg::Quit));
    window.on_restart({
        let window = window.as_weak();
        move || match start_host(instance.as_deref()) {
            Ok(()) => end(0),
            Err(_) => {
                if let Some(window) = window.upgrade() {
                    window.set_detail_text(text::RESTART_FAILED.into());
                }
            }
        }
    });
    window.window().on_close_requested(|| {
        end(0);
        CloseRequestResponse::HideWindow
    });

    let weak = window.as_weak();
    thread::Builder::new()
        .name("fs-win-rx".to_owned())
        .spawn(move || read_loop(&weak))
        .map_err(|e| slint::PlatformError::from(e.to_string()))?;
    // The window appears with the first state, not empty.
    slint::run_event_loop_until_quit()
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

fn end(code: u8) {
    EXIT.store(code, SeqCst);
    // Fails only if the loop has already ended.
    let _ = slint::quit_event_loop();
}

/// Only called on the UI thread. An error means that the host is gone, which the reader reports.
fn send(msg: UiMsg) {
    let _ = write_ui(&mut io::stdout().lock(), &msg);
}

/// Runs on `fs-win-rx` until the host says goodbye or is gone.
fn read_loop(window: &Weak<MainWindow>) {
    let mut stdin = io::stdin().lock();
    let mut greeted = false;
    loop {
        match read_host(&mut stdin) {
            Ok(Some(HostMsg::Hello { proto, build, mock })) if !greeted => {
                greeted = true;
                let same = (proto, build) == (PROTO, BUILD_ID);
                post(window, move |window| {
                    // Also on a mismatch, so that the host sees it, too.
                    send(UiMsg::Hello {
                        proto: PROTO,
                        build: BUILD_ID,
                    });
                    window.set_mock(mock);
                    if !same {
                        end(EXIT_MISMATCH);
                    }
                });
                if !same {
                    log!(Error, "ui.mismatch");
                    return;
                }
            }
            Ok(Some(HostMsg::State(snapshot))) if greeted => {
                log!(Info, "ui.state", state = Code(snapshot.state.code()));
                post(window, move |window| show_state(window, &snapshot));
            }
            Ok(Some(HostMsg::Focus)) if greeted => post(window, |window| {
                window.window().set_minimized(false);
            }),
            Ok(Some(HostMsg::Denied(denial))) if greeted => post(window, move |window| {
                window.set_detail_text(match denial {
                    Denial::GamesRunning => text::DENIED_GAME.into(),
                    Denial::NotNow => text::DENIED_NOW.into(),
                });
            }),
            Ok(Some(HostMsg::Bye(_))) if greeted => {
                post(window, |_| end(0));
                return;
            }
            Ok(Some(_)) | Err(ReadError::Protocol) => {
                log!(Error, "ui.protocol_error");
                post(window, |_| end(EXIT_MISMATCH));
                return;
            }
            Ok(None) | Err(ReadError::Io(_)) => {
                log!(Warn, "ui.host_lost");
                post(window, show_lost);
                return;
            }
        }
    }
}

fn post(window: &Weak<MainWindow>, f: impl FnOnce(&MainWindow) + Send + 'static) {
    // Fails only if the window is closing.
    let _ = window.upgrade_in_event_loop(move |window| f(&window));
}

fn show_state(window: &MainWindow, snapshot: &Snapshot) {
    window.set_state_text(state_text(snapshot).into());
    window.set_detail_text(detail_text(snapshot).into());
    window.set_can_resume(snapshot.state == CoreState::Parked);
    show(window);
}

fn show_lost(window: &MainWindow) {
    window.set_state_text(text::LOST.into());
    window.set_detail_text("".into());
    window.set_lost(true);
    show(window);
}

fn show(window: &MainWindow) {
    if !window.window().is_visible() && window.show().is_err() {
        log!(Error, "ui.show_failed");
        end(1);
    }
}

/// A test window must never start the real core, so it asks for a mock with the same name.
///
/// The new host inherits copies of our two pipe ends and keeps them unused. That is harmless: the
/// other ends are gone, and it passes only listed handles on.
fn start_host(instance: Option<&str>) -> io::Result<()> {
    let mut exe: PathBuf = std::env::current_exe()?;
    exe.set_file_name("fasteam.exe");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(state: CoreState, park: ParkReason, detail: u16, games: u16) -> Snapshot {
        Snapshot {
            state,
            park,
            detail,
            games,
            ..Snapshot::START
        }
    }

    #[test]
    fn state_table() {
        use CoreState::*;
        let none = ParkReason::None;
        let cases = [
            (snapshot(Starting, none, 0, 0), "Starting Steam core"),
            (
                snapshot(Ready, none, 0, 0),
                "Steam core running, not signed in",
            ),
            (
                snapshot(Stopping, none, 0, 2),
                "Waiting for a running game to close",
            ),
            (snapshot(Stopping, none, 0, 0), "Closing Steam core"),
            (
                snapshot(Parked, ParkReason::StockSteam, 0, 0),
                "Paused because Steam was opened. Close Steam, then choose Resume",
            ),
            (
                snapshot(Parked, ParkReason::NoInstall, 0, 0),
                "Steam is not installed for this user",
            ),
            (
                snapshot(Parked, ParkReason::Refused, 5, 0),
                "This Steam version is not supported (code 5)",
            ),
            (
                snapshot(Parked, ParkReason::Busy, 0, 0),
                "Another user or program is using this Steam install",
            ),
            (
                snapshot(Parked, ParkReason::Failed, 1450, 0),
                "The core could not start (code 1450)",
            ),
        ];
        for (snapshot, expected) in cases {
            assert_eq!(state_text(&snapshot), expected);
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
}
