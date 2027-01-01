//! The native window: a strip of our own on top, and below it the place for the page.
//!
//! What stands in the strip never comes from a page, except for the name of its host.

use std::cell::Cell;
use std::mem::size_of;
use std::sync::{Mutex, PoisonError};

use hushwisp_ipc::Page;
use windows::core::{w, Error, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, DrawTextW, GetDC, GetMonitorInfoW, GetSysColorBrush,
    MonitorFromWindow, ReleaseDC, SelectObject, SetBkMode, COLOR_BTNFACE, DT_CALCRECT,
    DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const TITLE: PCWSTR = w!("hushwisp - Steam pages");
const CLASS: PCWSTR = w!("hushwisp.web");
/// All sizes are for 96 dpi.
const SIZE: (i32, i32) = (1100, 760);
const MIN_SIZE: (i32, i32) = (480, 320);
const GAP: i32 = 8;
const BUTTON_HEIGHT: i32 = 28;
const BUTTON_WIDTHS: [i32; 3] = [64, 72, 140];
const LABELS: [PCWSTR; 3] = [w!("Back"), w!("Reload"), w!("Open in browser")];

/// After this time the process ends even if the browser does not.
const CLOSE_LIMIT_MS: u32 = 2_000;
const TIMER: usize = 1;

const FROM_HOST: u32 = WM_APP;
const LATER: u32 = WM_APP + 1;
const FOCUS: usize = 0;
const BYE: usize = usize::MAX;
/// The LPARAM is the app, and `LICENCE_ID` the rest.
const LICENCE: usize = usize::MAX - 1;
/// The licence that the host has asked for last.
static LICENCE_ID: Mutex<String> = Mutex::new(String::new());

/// The buttons, in the order of the Tab key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Back = 0,
    Reload = 1,
    Browser = 2,
}

const BUTTONS: [Button; 3] = [Button::Back, Button::Reload, Button::Browser];

pub enum Event {
    Click(Button),
    Open(Page, u32),
    Licence(u32, String),
    Focus,
    /// The host says goodbye or is gone.
    Bye,
    /// The user closes the window.
    Close,
    /// The place for the page has changed.
    Moved,
    /// The window is on a screen with another scale.
    Rescaled,
    /// The Tab key leaves the strip.
    IntoPage {
        forward: bool,
    },
    /// What `Window::later` asked for.
    Later,
    TimeUp,
}

thread_local! {
    static ON: Cell<Option<fn(Event)>> = const { Cell::new(None) };
}

fn emit(event: Event) {
    if let Some(on) = ON.get() {
        on(event);
    }
}

pub struct Window {
    window: HWND,
    buttons: [HWND; 3],
    host: HWND,
    note: HWND,
    font: Cell<HFONT>,
    /// Does not take the focus from somebody who works on this PC while a test runs.
    quiet: bool,
}

/// For the thread that reads from the host.
#[derive(Clone, Copy)]
pub struct Mailbox(HWND);

// SAFETY: a window handle is only a number. Posting to it is allowed from every thread.
unsafe impl Send for Mailbox {}

impl Mailbox {
    pub fn open(self, page: Page, id: u32) {
        self.post(page as usize, id);
    }

    pub fn licence(self, app: u32, id: String) {
        *LICENCE_ID.lock().unwrap_or_else(PoisonError::into_inner) = id;
        self.post(LICENCE, app);
    }

    pub fn focus(self) {
        self.post(FOCUS, 0);
    }

    pub fn bye(self) {
        self.post(BYE, 0);
    }

    fn post(self, what: usize, id: u32) {
        // SAFETY: the message carries no pointer. It fails only if the window is gone.
        let _ = unsafe {
            PostMessageW(
                Some(self.0),
                FROM_HOST,
                WPARAM(what),
                LPARAM(id as i32 as isize),
            )
        };
    }
}

impl Window {
    /// The window stays hidden until `show`.
    pub fn new(quiet: bool, on: fn(Event)) -> Result<Window> {
        // SAFETY: all strings and structures outlive the calls, and this thread owns the window.
        unsafe {
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES,
            });
            let module = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: module,
                hIcon: LoadIconW(Some(module), PCWSTR(1 as _))?,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(Error::from_thread());
            }
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                TITLE,
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                SIZE.0,
                SIZE.1,
                None,
                None,
                Some(module),
                None,
            )?;
            let child = |class, text, style: u32, id: usize| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                    0,
                    0,
                    0,
                    0,
                    Some(window),
                    Some(HMENU(id as _)),
                    Some(module),
                    None,
                )
            };
            // Such a text breaks anywhere, so that the end of a long name of a host is seen, too.
            const TEXT: u32 = 0x2000 | 0x80; // SS_EDITCONTROL | SS_NOPREFIX
            let button = |b: Button| {
                child(
                    w!("BUTTON"),
                    LABELS[b as usize],
                    WS_TABSTOP.0,
                    b as usize + 1,
                )
            };
            let this = Window {
                window,
                buttons: [
                    button(Button::Back)?,
                    button(Button::Reload)?,
                    button(Button::Browser)?,
                ],
                host: child(w!("STATIC"), PCWSTR::null(), TEXT, 0)?,
                note: child(w!("STATIC"), PCWSTR::null(), TEXT, 0)?,
                font: Cell::default(),
                quiet,
            };
            for button in BUTTONS {
                this.enable(button, false);
            }
            this.set_font();
            this.set_first_size();
            ON.set(Some(on));
            Ok(this)
        }
    }

    pub fn handle(&self) -> HWND {
        self.window
    }

    pub fn mailbox(&self) -> Mailbox {
        Mailbox(self.window)
    }

    /// Shows the window, or brings it to the front.
    pub fn show(&self) {
        // SAFETY: plain calls on our own window.
        unsafe {
            if self.quiet {
                let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
                return;
            }
            let how = if IsIconic(self.window).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(self.window, how);
            // If Windows refuses, it lets the button in the taskbar blink.
            let _ = SetForegroundWindow(self.window);
        }
    }

    pub fn hide(&self) {
        // SAFETY: a plain call on our own window.
        let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
    }

    /// Asks for `Event::Later`, after what is being handled now.
    pub fn later(&self) {
        // SAFETY: the message carries no pointer.
        let _ = unsafe { PostMessageW(Some(self.window), LATER, WPARAM(0), LPARAM(0)) };
    }

    /// Asks for `Event::TimeUp` when the browser has had its time to end.
    pub fn start_close_timer(&self) -> bool {
        // SAFETY: a plain call on our own window.
        unsafe { SetTimer(Some(self.window), TIMER, CLOSE_LIMIT_MS, None) != 0 }
    }

    pub fn enable(&self, button: Button, on: bool) {
        // SAFETY: a plain call on our own button.
        let _ = unsafe { EnableWindow(self.buttons[button as usize], on) };
    }

    /// The note may push the page down.
    pub fn set_texts(&self, host: &str, note: &str) {
        for (control, text) in [(self.host, host), (self.note, note)] {
            // SAFETY: the string outlives the call.
            let _ = unsafe { SetWindowTextW(control, &HSTRING::from(text)) };
        }
        emit(Event::Moved);
    }

    /// The window itself, not one of its buttons.
    pub fn has_focus(&self) -> bool {
        // SAFETY: a plain call.
        unsafe { GetFocus() == self.window }
    }

    /// Puts the focus on the first or last button that works. False if there is none.
    pub fn focus_strip(&self, first: bool) -> bool {
        let mut working = self.working();
        let target = if first {
            working.next()
        } else {
            working.next_back()
        };
        // SAFETY: a plain call on our own button.
        target.is_some_and(|button| unsafe { SetFocus(Some(button)) }.is_ok())
    }

    fn working(&self) -> impl DoubleEndedIterator<Item = HWND> + '_ {
        // SAFETY: a plain call on our own button.
        let works = |button: &HWND| unsafe { IsWindowEnabled(*button) }.as_bool();
        self.buttons.iter().copied().filter(works)
    }

    /// Where the page belongs.
    pub fn page_area(&self) -> RECT {
        let mut area = self.client();
        area.top = self.strip_height(&area).min(area.bottom);
        area
    }

    pub fn arrange(&self) {
        let area = self.client();
        let [back, reload, browser] = BUTTON_WIDTHS.map(|w| self.px(w));
        let (gap, height) = (self.px(GAP), self.px(BUTTON_HEIGHT));
        let text = self.text_area(&area);
        let (host, note) = self.text_heights(&area);
        // SAFETY: plain calls on our own controls.
        let place = |control, x, y, w: i32, h| unsafe {
            let _ = MoveWindow(control, x, y, w.max(0), h, true);
        };
        place(self.buttons[0], gap, gap, back, height);
        place(self.buttons[1], 2 * gap + back, gap, reload, height);
        let right = area.right - gap - browser;
        place(self.buttons[2], right, gap, browser, height);
        let row = host.max(height);
        let (left, width) = (text.left, text.right - text.left);
        place(self.host, left, gap + (row - host) / 2, width, host);
        place(self.note, gap, 2 * gap + row, area.right - 2 * gap, note);
    }

    fn text_area(&self, area: &RECT) -> RECT {
        let [back, reload, browser] = BUTTON_WIDTHS.map(|w| self.px(w));
        let gap = self.px(GAP);
        RECT {
            left: 4 * gap + back + reload,
            right: area.right - 2 * gap - browser,
            ..*area
        }
    }

    /// Of the host and the note, at this width.
    fn text_heights(&self, area: &RECT) -> (i32, i32) {
        let text = self.text_area(area);
        let note = self.text_height(self.note, area.right - 2 * self.px(GAP));
        (self.text_height(self.host, text.right - text.left), note)
    }

    fn strip_height(&self, area: &RECT) -> i32 {
        let gap = self.px(GAP);
        let (host, note) = self.text_heights(area);
        let row = gap + host.max(self.px(BUTTON_HEIGHT)) + gap;
        match note {
            0 => row,
            note => row + note + gap,
        }
    }

    fn text_height(&self, control: HWND, width: i32) -> i32 {
        let mut text = [0u16; 1024];
        // SAFETY: the buffer and the rectangle outlive the calls, and the context is given back.
        unsafe {
            let len = GetWindowTextW(control, &mut text) as usize;
            if len == 0 {
                return 0;
            }
            let mut area = RECT {
                right: width.max(1),
                ..Default::default()
            };
            let dc = GetDC(Some(self.window));
            let old = SelectObject(dc, self.font.get().into());
            let how = DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
            DrawTextW(dc, &mut text[..len], &mut area, how);
            SelectObject(dc, old);
            ReleaseDC(Some(self.window), dc);
            area.bottom
        }
    }

    fn client(&self) -> RECT {
        let mut area = RECT::default();
        // SAFETY: the rectangle outlives the call.
        let _ = unsafe { GetClientRect(self.window, &mut area) };
        area
    }

    fn px(&self, size: i32) -> i32 {
        scale(self.window, size)
    }

    /// The font of Windows for messages, in the size of this screen.
    pub fn set_font(&self) {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure outlives the calls; the old font is no longer used when it goes.
        unsafe {
            let _ = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&raw mut metrics).cast()),
                0,
                GetDpiForWindow(self.window),
            );
            let font = CreateFontIndirectW(&metrics.lfMessageFont);
            for control in self.buttons.into_iter().chain([self.host, self.note]) {
                let font = WPARAM(font.0 as usize);
                SendMessageW(control, WM_SETFONT, Some(font), Some(LPARAM(1)));
            }
            let old = self.font.replace(font);
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
    }

    /// In the middle of the screen, and not larger than it.
    fn set_first_size(&self) {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure outlives the call.
        unsafe {
            let monitor = MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let work = info.rcWork;
            let (w, h) = (work.right - work.left, work.bottom - work.top);
            let (width, height) = (self.px(SIZE.0).min(w), self.px(SIZE.1).min(h));
            let _ = SetWindowPos(
                self.window,
                None,
                work.left + (w - width) / 2,
                work.top + (h - height) / 2,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Tab moves between the buttons and the page, Enter presses. True if the key was used here.
    fn key(&self, msg: &MSG) -> bool {
        if msg.message != WM_KEYDOWN {
            return false;
        }
        // SAFETY: plain calls.
        let (focus, shift) = unsafe { (GetFocus(), GetKeyState(VK_SHIFT.0.into()) < 0) };
        let working: Vec<HWND> = self.working().collect();
        let at = working.iter().position(|&button| button == focus);
        match (at, msg.wParam.0 as u16) {
            (Some(at), key) if key == VK_RETURN.0 => {
                // A key that is held down counts once.
                if msg.lParam.0 & (1 << 30) == 0 {
                    // SAFETY: the message carries no pointer.
                    unsafe { SendMessageW(working[at], BM_CLICK, None, None) };
                }
                true
            }
            (at, key) if key == VK_TAB.0 && (at.is_some() || focus == self.window) => {
                let next = match (at, shift) {
                    (Some(at), false) => working.get(at + 1),
                    (Some(at), true) => at.checked_sub(1).and_then(|at| working.get(at)),
                    (None, _) => working.first(),
                };
                match next {
                    // SAFETY: a plain call on our own button.
                    Some(&button) => drop(unsafe { SetFocus(Some(button)) }),
                    None => emit(Event::IntoPage { forward: !shift }),
                }
                true
            }
            _ => false,
        }
    }

    /// Until `quit`.
    pub fn run(&self) {
        let mut msg = MSG::default();
        // SAFETY: the structure outlives the calls.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if !self.key(&msg) {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

pub fn quit() {
    // SAFETY: a plain call.
    unsafe { PostQuitMessage(0) };
}

fn scale(window: HWND, size: i32) -> i32 {
    // SAFETY: a plain call.
    size * unsafe { GetDpiForWindow(window) } as i32 / 96
}

unsafe extern "system" fn on_message(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        FROM_HOST => match wparam.0 {
            FOCUS => emit(Event::Focus),
            BYE => emit(Event::Bye),
            LICENCE => {
                let id = LICENCE_ID.lock().unwrap_or_else(PoisonError::into_inner);
                let id = id.clone();
                emit(Event::Licence(lparam.0 as u32, id));
            }
            page => {
                if let Some(page) = u8::try_from(page).ok().and_then(Page::from_u8) {
                    emit(Event::Open(page, lparam.0 as u32));
                }
            }
        },
        LATER => emit(Event::Later),
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let clicked = (wparam.0 >> 16) as u32 == BN_CLICKED;
            if let (true, Some(&button)) = (clicked, BUTTONS.get(id.wrapping_sub(1))) {
                emit(Event::Click(button));
            }
        }
        // Also after another program was in front. The keys belong to the page then.
        WM_SETFOCUS => emit(Event::IntoPage { forward: true }),
        WM_TIMER => emit(Event::TimeUp),
        WM_CLOSE => emit(Event::Close),
        WM_ENDSESSION if wparam.0 != 0 => emit(Event::Close),
        WM_SIZE | WM_MOVE => emit(Event::Moved),
        // The strip must not look like a part of the page.
        WM_CTLCOLORSTATIC => {
            // SAFETY: Windows gives us the context of the control.
            return unsafe {
                SetBkMode(HDC(wparam.0 as _), TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize)
            };
        }
        WM_GETMINMAXINFO => {
            // SAFETY: Windows passes a valid structure with this message.
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let (x, y) = MIN_SIZE;
            info.ptMinTrackSize = POINT {
                x: scale(window, x),
                y: scale(window, y),
            };
        }
        WM_DPICHANGED => {
            // SAFETY: Windows passes the rectangle that fits the new screen.
            let _ = unsafe {
                let area = &*(lparam.0 as *const RECT);
                let (w, h) = (area.right - area.left, area.bottom - area.top);
                let how = SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(window, None, area.left, area.top, w, h, how)
            };
            emit(Event::Rescaled);
        }
        // SAFETY: the arguments are passed on unchanged.
        _ => return unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
    LRESULT(0)
}
