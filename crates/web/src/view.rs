//! The browser part of Windows, with every rule of ours attached before the first page opens.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use hushwisp_ipc::WebWhy;
use hushwisp_log::{log, Code};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, E_FAIL, E_POINTER, HWND, RECT};
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::rules::{is_this_pc, Address, Guard, Verdict};

/// The page of `--selftest`. Such a name exists nowhere, and we answer for it ourselves.
pub const SELFTEST: &str = "https://hushwisp.invalid/";
const SELFTEST_PAGE: &[u8] = include_bytes!("selftest.html");

/// Patterns that catch every address of this PC. They also catch others, so each request is
/// checked again by `is_this_pc`.
const LOCAL: [&str; 5] = [
    "*://localhost*",
    "*://*.localhost*",
    "*://127.*",
    "*://0.0.0.0*",
    "*://[::*",
];

pub enum Event {
    Ready(View),
    /// It could not be made, or not with all settings. With the number of Windows.
    Failed(u32),
    /// Another page is open. The guard already knows it.
    Opened,
    /// A navigation was stopped.
    Refused(Verdict),
    /// The page could not be loaded.
    NotLoaded {
        bad_certificate: bool,
    },
    /// A file was not downloaded. `None` if the browser of the user could not get it either.
    Download(Option<Address>),
    /// The part that shows the page has stopped.
    PageStopped,
    /// The whole browser has stopped.
    Crashed,
    /// The browser has ended after `close`.
    Gone,
    /// The Tab key leaves the page.
    OutOfPage {
        forward: bool,
    },
    History,
}

#[derive(Clone)]
struct Ears {
    guard: Rc<RefCell<Guard>>,
    selftest: bool,
    on: fn(Event),
    /// Where the page is going, and the last host with a bad certificate.
    going: Rc<RefCell<(String, String)>>,
}

pub struct View {
    controller: ICoreWebView2Controller,
    page: ICoreWebView2,
    /// Without it nobody would tell us that the browser has ended.
    _env: ICoreWebView2Environment,
}

/// `None` if Windows has the browser part.
pub fn missing() -> Option<WebWhy> {
    let mut version = PWSTR::null();
    // SAFETY: the answer is taken over and freed by `take_pwstr`.
    let result =
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    let found = !take_pwstr(version).is_empty();
    match result {
        Ok(()) if found => None,
        Err(e) if e.code() != ERROR_FILE_NOT_FOUND.to_hresult() => Some(WebWhy::Create),
        _ => Some(WebWhy::NoRuntime),
    }
}

/// Makes the view. The answer is `Ready` or `Failed`, once.
pub fn start(
    window: HWND,
    folder: &Path,
    keep: bool,
    selftest: bool,
    guard: Rc<RefCell<Guard>>,
    on: fn(Event),
) {
    let ears = Ears {
        guard,
        selftest,
        on,
        going: Rc::default(),
    };
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: nobody else knows the object yet. Crash reports then stay in our folder.
    unsafe { options.set_is_custom_crash_reporting_enabled(true) };
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let made =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
            let made = result
                .and_then(|()| env.ok_or_else(|| E_POINTER.into()))
                .and_then(|env| make_controller(window, &env, keep, ears));
            if let Err(e) = made {
                on(failed(&e));
            }
            Ok(())
        }));
    // SAFETY: the strings outlive the call, the objects are counted.
    let started = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(folder),
            &options,
            &made,
        )
    };
    if let Err(e) = started {
        on(failed(&e));
    }
}

fn failed(error: &windows::core::Error) -> Event {
    Event::Failed(error.code().0 as u32)
}

fn make_controller(
    window: HWND,
    env: &ICoreWebView2Environment,
    keep: bool,
    ears: Ears,
) -> Result<()> {
    let on = ears.on;
    // SAFETY: calls on counted objects, on the thread that made them.
    unsafe {
        let gone = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
            on(Event::Gone);
            Ok(())
        }));
        let env5: ICoreWebView2Environment5 = env.cast()?;
        env5.add_BrowserProcessExited(&gone, &mut 0)?;

        let env10: ICoreWebView2Environment10 = env.cast()?;
        let options = env10.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(!keep)?;
        let made = CreateCoreWebView2ControllerCompletedHandler::create({
            let env = env.clone();
            Box::new(move |result, controller| {
                let made = result
                    .and_then(|()| controller.ok_or_else(|| E_POINTER.into()))
                    .and_then(|controller| make_view(&env, controller, keep, &ears));
                on(match made {
                    Ok(view) => Event::Ready(view),
                    Err(e) => failed(&e),
                });
                Ok(())
            })
        });
        env10.CreateCoreWebView2ControllerWithOptions(window, &options, &made)
    }
}

fn make_view(
    env: &ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    keep: bool,
    ears: &Ears,
) -> Result<View> {
    // SAFETY: calls on counted objects, on the thread that made them.
    let page = unsafe { controller.CoreWebView2()? };
    let _env = env.clone();
    let view = View {
        controller,
        page,
        _env,
    };
    let ready = view
        .set_up(keep)
        .and_then(|()| view.listen(ears))
        .and_then(|()| view.watch_requests(env, ears));
    if ready.is_err() {
        view.close();
    }
    ready.map(|()| view)
}

/// A text that the browser gives away. Empty if it does not, which no rule allows.
fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut text = PWSTR::null();
    let result = get(&mut text);
    let text = take_pwstr(text);
    result.map(|()| text).unwrap_or_default()
}

fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut value = BOOL::default();
    get(&mut value).is_ok() && value.as_bool()
}

fn host_of(address: &str) -> String {
    Address::parse(address).map_or(String::new(), |a| a.host().to_owned())
}

impl Ears {
    fn refuse(&self, address: &str, verdict: Verdict) {
        if self.selftest {
            selftest_refused(address);
        }
        (self.on)(Event::Refused(verdict));
    }
}

// SAFETY of the whole block: every call goes to a counted object of the browser part, on the thread
// that made it, and all strings and out values outlive their calls.
impl View {
    pub fn go(&self, address: &str) {
        // It fails only if the address has no form at all, and then nothing is opened.
        let _ = unsafe { self.page.Navigate(&HSTRING::from(address)) };
    }

    pub fn back(&self) {
        let _ = unsafe { self.page.GoBack() };
    }

    pub fn reload(&self) {
        let _ = unsafe { self.page.Reload() };
    }

    pub fn can_go_back(&self) -> bool {
        flag(|v| unsafe { self.page.CanGoBack(v) })
    }

    pub fn place(&self, area: RECT) {
        unsafe {
            let _ = self.controller.SetBounds(area);
            // Menus and questions of the browser follow the window.
            let _ = self.controller.NotifyParentWindowPositionChanged();
        }
    }

    pub fn focus(&self, forward: bool) {
        let from = match forward {
            true => COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT,
            false => COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
        };
        let _ = unsafe { self.controller.MoveFocus(from) };
    }

    pub fn close(&self) {
        let _ = unsafe { self.controller.Close() };
    }

    /// Everything that is off, or must be on. No page opens if one of them cannot be set.
    fn set_up(&self, keep: bool) -> Result<()> {
        unsafe {
            let s = self.page.Settings()?;
            s.SetIsWebMessageEnabled(false)?;
            s.SetAreHostObjectsAllowed(false)?;
            s.SetAreDevToolsEnabled(false)?;
            s.SetAreDefaultContextMenusEnabled(false)?;
            s.SetIsStatusBarEnabled(false)?;
            s.SetIsBuiltInErrorPageEnabled(false)?;
            let s3: ICoreWebView2Settings3 = s.cast()?;
            s3.SetAreBrowserAcceleratorKeysEnabled(false)?;
            let s4: ICoreWebView2Settings4 = s.cast()?;
            s4.SetIsPasswordAutosaveEnabled(false)?;
            s4.SetIsGeneralAutofillEnabled(false)?;
            let s8: ICoreWebView2Settings8 = s.cast()?;
            s8.SetIsReputationCheckingRequired(true)?;

            // Otherwise a sign-in could stay on the disk although nobody asked for it.
            let page: ICoreWebView2_13 = self.page.cast()?;
            let profile = page.Profile()?;
            let mut private = BOOL::default();
            profile.IsInPrivateModeEnabled(&mut private)?;
            if private.as_bool() == keep {
                return Err(E_FAIL.into());
            }
            self.controller.SetIsVisible(true)
        }
    }

    fn listen(&self, ears: &Ears) -> Result<()> {
        self.listen_to_navigation(ears)?;
        self.listen_to_page(ears)?;
        if ears.selftest {
            self.listen_in_vain()?;
        }
        self.refuse_the_rest(ears)
    }

    fn listen_to_navigation(&self, ears: &Ears) -> Result<()> {
        let page = &self.page;
        unsafe {
            let e = ears.clone();
            page.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let to = text(|v| args.Uri(v));
                    let click = flag(|v| args.IsUserInitiated(v));
                    let verdict = match e.selftest && to == SELFTEST {
                        true => Verdict::Allow,
                        false => e.guard.borrow().page(&to, click),
                    };
                    if verdict == Verdict::Allow {
                        *e.going.borrow_mut() = (host_of(&to), String::new());
                    } else {
                        args.SetCancel(true)?;
                        e.refuse(&to, verdict);
                    }
                    Ok(())
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            page.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let to = text(|v| args.Uri(v));
                    let click = flag(|v| args.IsUserInitiated(v));
                    let verdict = e.guard.borrow().frame(&to, click);
                    if verdict != Verdict::Allow {
                        args.SetCancel(true)?;
                        e.refuse(&to, verdict);
                    }
                    Ok(())
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            page.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    // First of all, and without a window: so none opens.
                    args.SetHandled(true)?;
                    let to = text(|v| args.Uri(v));
                    let click = flag(|v| args.IsUserInitiated(v));
                    let verdict = match e.guard.borrow().page(&to, click) {
                        Verdict::Allow => Verdict::Go(to.clone()),
                        other => other,
                    };
                    e.refuse(&to, verdict);
                    Ok(())
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            let page18: ICoreWebView2_18 = page.cast()?;
            page18.add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    let to = text(|v| args.Uri(v));
                    let click = flag(|v| args.IsUserInitiated(v));
                    let verdict = e.guard.borrow().external(&to, click);
                    e.refuse(&to, verdict);
                    Ok(())
                })),
                &mut 0,
            )
        }
    }

    fn listen_to_page(&self, ears: &Ears) -> Result<()> {
        let page = &self.page;
        let on = ears.on;
        unsafe {
            let e = ears.clone();
            page.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |page, _| {
                    let Some(page) = page else { return Ok(()) };
                    let address = text(|v| page.Source(v));
                    e.guard.borrow_mut().opened(&address);
                    if e.selftest && address.ends_with('\\') {
                        let ok = e.guard.borrow().shown().is_some();
                        log!(Info, "web.selftest", step = Code("host"), ok = ok);
                    }
                    on(Event::Opened);
                    Ok(())
                })),
                &mut 0,
            )?;
            // A new load of the same address does not change the source.
            page.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                    on(Event::Opened);
                    Ok(())
                })),
                &mut 0,
            )?;
            page.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                    on(Event::History);
                    Ok(())
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            page.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    if flag(|v| args.IsSuccess(v)) {
                        return Ok(());
                    }
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                    let _ = args.WebErrorStatus(&mut status);
                    let bad_certificate = {
                        let going = e.going.borrow();
                        !going.0.is_empty() && going.0 == going.1
                    };
                    // That is what a navigation looks like that we or the user have stopped.
                    if bad_certificate || status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
                    {
                        on(Event::NotLoaded { bad_certificate });
                    }
                    Ok(())
                })),
                &mut 0,
            )?;

            page.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED;
                    let _ = args.ProcessFailedKind(&mut kind);
                    match kind {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            on(Event::Crashed);
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                            on(Event::PageStopped);
                        }
                        // The browser starts the others again by itself.
                        _ => {}
                    }
                    Ok(())
                })),
                &mut 0,
            )?;

            self.controller.add_MoveFocusRequested(
                &MoveFocusRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT;
                    let _ = args.Reason(&mut reason);
                    let forward = reason != COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS;
                    on(Event::OutOfPage { forward });
                    args.SetHandled(true)
                })),
                &mut 0,
            )
        }
    }

    /// Downloads, permissions, prompts, bad certificates and pictures of the screen.
    fn refuse_the_rest(&self, ears: &Ears) -> Result<()> {
        let page = &self.page;
        let on = ears.on;
        unsafe {
            let selftest = ears.selftest;
            let page4: ICoreWebView2_4 = page.cast()?;
            page4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                    if selftest {
                        log!(Info, "web.selftest", step = Code("download"), ok = true);
                    }
                    let from = args.DownloadOperation().map(|d| text(|v| d.Uri(v)));
                    on(Event::Download(Address::parse(&from.unwrap_or_default())));
                    Ok(())
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            page.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                    let _ = args.PermissionKind(&mut kind);
                    let origin = text(|v| args.Uri(v));
                    let ask = kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                        && e.guard.borrow().may_ask_for_microphone(&origin);
                    if ask {
                        // The browser asks, and asks again the next time.
                        let args: ICoreWebView2PermissionRequestedEventArgs3 = args.cast()?;
                        if args.SetSavesInProfile(false).is_ok() {
                            return Ok(());
                        }
                    }
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)
                })),
                &mut 0,
            )?;

            let page5: ICoreWebView2_5 = page.cast()?;
            page5.add_ClientCertificateRequested(
                &ClientCertificateRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    args.SetHandled(true)
                })),
                &mut 0,
            )?;
            let page10: ICoreWebView2_10 = page.cast()?;
            page10.add_BasicAuthenticationRequested(
                &BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)
                })),
                &mut 0,
            )?;

            let e = ears.clone();
            let page14: ICoreWebView2_14 = page.cast()?;
            page14.add_ServerCertificateErrorDetected(
                &ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
                    e.going.borrow_mut().1 = host_of(&text(|v| args.RequestUri(v)));
                    Ok(())
                })),
                &mut 0,
            )?;

            // Not a permission for the browser, but one for us.
            let page27: ICoreWebView2_27 = page.cast()?;
            page27.add_ScreenCaptureStarting(
                &ScreenCaptureStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetCancel(true)?;
                    args.SetHandled(true)
                })),
                &mut 0,
            )
        }
    }

    /// Nothing from a page may arrive in this program.
    fn listen_in_vain(&self) -> Result<()> {
        let heard = WebMessageReceivedEventHandler::create(Box::new(|_, _| {
            log!(Error, "web.selftest", step = Code("messages"), ok = false);
            Ok(())
        }));
        unsafe { self.page.add_WebMessageReceived(&heard, &mut 0) }
    }

    /// Keeps pages away from this PC, where stock Steam may be listening.
    fn watch_requests(&self, env: &ICoreWebView2Environment, ears: &Ears) -> Result<()> {
        unsafe {
            let page22: ICoreWebView2_22 = self.page.cast()?;
            let own = format!("{SELFTEST}*");
            for pattern in LOCAL.into_iter().chain(ears.selftest.then_some(&*own)) {
                page22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &HSTRING::from(pattern),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?;
            }
            let (env, selftest) = (env.clone(), ears.selftest);
            self.page.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let request = args.Request()?;
                    let to = text(|v| request.Uri(v));
                    let answer = if is_this_pc(&to) {
                        if selftest {
                            log!(Info, "web.selftest", step = Code("stopped"), ok = true);
                        }
                        Some((403, "Cache-Control: no-store", &b""[..]))
                    } else if let (true, Some(path)) = (selftest, to.strip_prefix(SELFTEST)) {
                        Some(selftest_answer(path))
                    } else {
                        None
                    };
                    let Some((status, headers, body)) = answer else {
                        return Ok(());
                    };
                    let body = SHCreateMemStream(Some(body));
                    let reason = HSTRING::from("Answered by hushwisp");
                    let headers = HSTRING::from(headers);
                    let answer =
                        env.CreateWebResourceResponse(body.as_ref(), status, &reason, &headers)?;
                    args.SetResponse(&answer)
                })),
                &mut 0,
            )
        }
    }
}

/// Status, headers and body for an address below `SELFTEST`.
fn selftest_answer(path: &str) -> (i32, &'static str, &'static [u8]) {
    if let Some(report) = path.strip_prefix("report/") {
        selftest_report(report);
        return (204, "", b"");
    }
    match path {
        "" => (200, "Content-Type: text/html; charset=utf-8", SELFTEST_PAGE),
        "file" => (
            200,
            "Content-Type: application/octet-stream\r\nContent-Disposition: attachment",
            b"x",
        ),
        "away" => (302, "Location: http://127.0.0.1:47061/", b""),
        _ => (404, "", b""),
    }
}

/// What the page itself has found out: `<step>/1` or `<step>/0`.
fn selftest_report(report: &str) {
    const STEPS: [&str; 8] = [
        "loaded", "messages", "local", "redirect", "socket", "location", "notices", "done",
    ];
    let (name, ok) = report.split_once('/').unwrap_or((report, ""));
    if let Some(step) = STEPS.into_iter().find(|step| *step == name) {
        log!(Info, "web.selftest", step = Code(step), ok = ok == "1");
    }
}

/// The addresses of the built-in page that must have been stopped.
fn selftest_refused(address: &str) {
    const STOPPED: [(&str, &str); 6] = [
        ("hushwisp-selftest:frame", "frame"),
        ("hushwisp-selftest:nested", "nested"),
        ("http://plain.invalid/", "plain"),
        ("hushwisp-selftest:page", "scheme"),
        ("https://other.invalid/", "elsewhere"),
        ("https://window.invalid/", "window"),
    ];
    let known = STOPPED.into_iter().find(|(known, _)| *known == address);
    let step = known.map_or("unknown", |(_, step)| step);
    log!(
        Info,
        "web.selftest",
        step = Code(step),
        ok = known.is_some()
    );
}
