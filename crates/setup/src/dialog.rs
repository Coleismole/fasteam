//! The windows. All of them are task dialogs of Windows.

use std::ffi::OsStr;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use hushwisp_ipc::brand;
use windows_sys::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON,
    TDCBF_CLOSE_BUTTON, TDF_CALLBACK_TIMER, TDF_SHOW_MARQUEE_PROGRESS_BAR,
    TDF_VERIFICATION_FLAG_CHECKED, TDM_CLICK_BUTTON, TDM_ENABLE_BUTTON,
    TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED, TDN_CREATED, TDN_TIMER, TD_ERROR_ICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, IDCANCEL, IDCLOSE};

use crate::wide::wide;

/// Number of our icon in `app.rc`.
const ICON: u16 = 1;
/// Number of the button that does something. The numbers of Windows are below 20.
pub const GO: i32 = 100;

pub struct Question<'a> {
    pub main: &'a str,
    pub text: &'a str,
    /// Text of the button that does it.
    pub button: &'a str,
    /// A box to tick, and whether it is ticked at first.
    pub tick: Option<(&'a str, bool)>,
}

/// Cancel has the focus. `None`: cancelled. Otherwise whether the box is ticked.
pub fn ask(question: &Question) -> Option<bool> {
    let button = wide(question.button);
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: GO,
        pszButtonText: button.as_ptr(),
    }];
    let tick = question.tick.map(|(text, _)| wide(text));
    let mut config = TASKDIALOGCONFIG {
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        cButtons: 1,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL,
        pszVerificationText: tick.as_ref().map_or(null(), |text| text.as_ptr()),
        ..Default::default()
    };
    if question.tick.is_some_and(|(_, ticked)| ticked) {
        config.dwFlags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    let (pressed, ticked) = show(config, question.main, question.text);
    (pressed == GO).then_some(ticked)
}

pub fn tell(bad: bool, main: &str, text: &str) {
    let mut config = TASKDIALOGCONFIG {
        dwCommonButtons: TDCBF_CLOSE_BUTTON,
        ..Default::default()
    };
    if bad {
        config.Anonymous1.pszMainIcon = TD_ERROR_ICON;
    }
    show(config, main, text);
}

/// Shows a window that the user cannot close while `work` runs on another thread.
pub fn while_working<T: Send>(main: &str, work: impl FnOnce() -> T + Send) -> T {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let out = work();
            done.store(true, SeqCst);
            out
        });
        let config = TASKDIALOGCONFIG {
            dwFlags: TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER,
            dwCommonButtons: TDCBF_CLOSE_BUTTON,
            pfCallback: Some(progress),
            lpCallbackData: &raw const done as isize,
            ..Default::default()
        };
        show(config, main, "");
        // If the window could not be shown, this waits for the work.
        match worker.join() {
            Ok(out) => out,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

unsafe extern "system" fn progress(
    hwnd: HWND,
    event: u32,
    _: WPARAM,
    _: LPARAM,
    data: isize,
) -> i32 {
    // Lives until `while_working` returns, and the window is gone by then.
    let done = (*(data as *const AtomicBool)).load(SeqCst);
    let send = |message: i32, wparam: usize, lparam: isize| {
        SendMessageW(hwnd, message as u32, wparam, lparam);
    };
    match event as i32 {
        TDN_CREATED => {
            send(TDM_ENABLE_BUTTON, IDCLOSE as usize, 0);
            send(TDM_SET_PROGRESS_BAR_MARQUEE, 1, 0);
        }
        TDN_TIMER if done => {
            send(TDM_ENABLE_BUTTON, IDCLOSE as usize, 1);
            send(TDM_CLICK_BUTTON, IDCLOSE as usize, 0);
        }
        TDN_BUTTON_CLICKED if !done => return S_FALSE, // stays open
        _ => {}
    }
    S_OK
}

/// The pressed button, 0 if the window could not be shown, and whether the box is ticked.
fn show(mut config: TASKDIALOGCONFIG, main: &str, text: &str) -> (i32, bool) {
    let title = wide(OsStr::new(brand::PRODUCT));
    let (main, text) = (wide(main), wide(text));
    config.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    config.pszWindowTitle = title.as_ptr();
    config.pszMainInstruction = main.as_ptr();
    config.pszContent = text.as_ptr();
    let (mut pressed, mut ticked) = (0, 0);
    unsafe {
        if config.Anonymous1.pszMainIcon.is_null() {
            config.hInstance = GetModuleHandleW(null());
            config.Anonymous1.pszMainIcon = ICON as usize as *const u16;
        }
        if TaskDialogIndirect(&config, &mut pressed, null_mut(), &mut ticked) != S_OK {
            pressed = 0;
        }
    }
    (pressed, ticked != 0)
}
