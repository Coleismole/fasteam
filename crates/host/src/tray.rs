//! Tray icon, its menu and its balloons.

use std::mem::{size_of, zeroed};
use std::ptr::null;

use hushwisp_ipc::{CoreState, ParkReason, RunStep, Snapshot};
use hushwisp_log::log;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP,
    NIF_TIP, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4, QUNS_ACCEPTS_NOTIFICATIONS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetSystemMetrics, LoadImageW,
    PostMessageW, SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenu, HICON, IMAGE_ICON,
    MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

use crate::spawn::wide;
use crate::PRODUCT;

/// Posted by the shell for clicks on the icon.
pub const WM_TRAY: u32 = WM_APP + 3;

// Menu commands, sent as WM_COMMAND.
pub const OPEN: usize = 1;
pub const RESUME: usize = 2;
pub const QUIT: usize = 3;
pub const GAMES: usize = 4;
pub const FRIENDS: usize = 5;
pub const DOWNLOADS: usize = 6;
pub const STORE: usize = 7;

const ICON_ID: u32 = 1;
/// Number of the icon in `app.rc`.
const ICON_RESOURCE: usize = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    mock: bool,
    tip: Tip,
}

/// The text about the core, and whether there are unread messages.
type Tip = (&'static str, bool);

impl Tray {
    pub fn new(hwnd: HWND, mock: bool, snapshot: &Snapshot) -> Self {
        // The small size for this display. The shell would scale any other size.
        let icon = unsafe {
            LoadImageW(
                GetModuleHandleW(null()),
                ICON_RESOURCE as *const u16,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                0,
            )
        };
        let tray = Self {
            hwnd,
            icon,
            mock,
            tip: (tip(snapshot, false, 0, RunStep::Idle), false),
        };
        tray.add();
        tray
    }

    /// Also called when the taskbar was created again and has lost our icon.
    pub fn add(&self) {
        let mut data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = self.icon;
        self.set_tip(&mut data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let added = unsafe {
            Shell_NotifyIconW(NIM_ADD, &data) != 0 && Shell_NotifyIconW(NIM_SETVERSION, &data) != 0
        };
        if !added {
            log!(Warn, "tray.add_failed");
        }
    }

    /// `downloads` as for `QUERY_DOWNLOADS`.
    pub fn update(
        &mut self,
        snapshot: &Snapshot,
        signed_in: bool,
        downloads: u32,
        unread: bool,
        run: RunStep,
    ) {
        let tip = (
            tip(snapshot, signed_in, downloads, run),
            unread && signed_in,
        );
        if tip == self.tip {
            return;
        }
        self.tip = tip;
        let mut data = self.data(NIF_TIP | NIF_SHOWTIP);
        self.set_tip(&mut data);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    pub fn balloon(&self, text: &str, warning: bool) {
        let mut data = self.data(NIF_INFO);
        copy(&mut data.szInfoTitle, PRODUCT);
        copy(&mut data.szInfo, text);
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// About a message or a friend. Windows holds it back while the user wants no disturbance.
    pub fn notice(&self, text: &str) {
        let mut data = self.data(NIF_INFO);
        copy(&mut data.szInfoTitle, PRODUCT);
        copy(&mut data.szInfo, text);
        data.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
        data.hBalloonIcon = self.icon;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        // It can hold the name of a friend.
        data.szInfo.fill(0);
        std::hint::black_box(&data);
    }

    pub fn remove(&self) {
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data(0)) };
    }

    fn data(&self, flags: u32) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = ICON_ID;
        data.uFlags = flags;
        data
    }

    fn set_tip(&self, data: &mut NOTIFYICONDATAW) {
        let test = if self.mock { " (TEST MODE)" } else { "" };
        let (text, unread) = self.tip;
        let unread = if unread { UNREAD } else { "" };
        copy(
            &mut data.szTip,
            &format!("{PRODUCT}{test} - {text}{unread}"),
        );
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.icon) };
    }
}

const UNREAD: &str = ", new messages";

/// Whether Windows says that this is a moment for a balloon.
pub fn accepts_notices() -> bool {
    let mut state = 0;
    let result = unsafe { SHQueryUserNotificationState(&mut state) };
    result >= 0 && state == QUNS_ACCEPTS_NOTIFICATIONS
}

/// Copies as many whole characters as fit, always with a terminating zero.
fn copy(target: &mut [u16], text: &str) {
    let mut room = target.len() - 1;
    let mut to = target.iter_mut();
    for c in text.chars() {
        if c.len_utf16() > room {
            break;
        }
        room -= c.len_utf16();
        for unit in c.encode_utf16(&mut [0; 2]) {
            if let Some(to) = to.next() {
                *to = *unit;
            }
        }
    }
}

/// Never names the account or a game.
fn tip(snapshot: &Snapshot, signed_in: bool, downloads: u32, run: RunStep) -> &'static str {
    match (snapshot.state, snapshot.park) {
        (CoreState::Starting, _) => "Starting",
        (CoreState::Ready, _) if signed_in => match (run, downloads) {
            (RunStep::Running, _) => "Running, signed in, a game is running",
            (RunStep::Saving, _) => "Running, signed in, saving",
            (_, 0) => "Running, signed in",
            (_, 1) => "Running, signed in, downloads paused",
            _ => "Running, signed in, downloading",
        },
        (CoreState::Ready, _) => "Running, not signed in",
        (CoreState::Stopping, _) if snapshot.games > 0 => "Waiting for a running game to close",
        (CoreState::Stopping, _) if run == RunStep::Saving => "Saving, then closing",
        (CoreState::Stopping, _) => "Closing",
        (CoreState::Parked, ParkReason::StockSteam) => "Paused because Steam was opened",
        (CoreState::Parked, ParkReason::NoInstall) => "Steam is not installed",
        (CoreState::Parked, ParkReason::Refused) => "This Steam version is not supported",
        (CoreState::Parked, ParkReason::Busy) => "This Steam install is in use",
        (CoreState::Parked, ParkReason::Welcome) => "Not started yet",
        (CoreState::Parked, ParkReason::Failed | ParkReason::None) => "The core could not start",
    }
}

/// Shows the menu and returns when it is closed. The choice arrives as WM_COMMAND.
///
/// Messages are handled meanwhile, so the caller must not hold a borrow of the app state.
pub fn show_menu(hwnd: HWND, at: POINT, resume: bool) {
    unsafe {
        let menu = CreatePopupMenu();
        for (id, text) in [
            (OPEN, "Open"),
            (GAMES, "Games"),
            (FRIENDS, "Friends"),
            (DOWNLOADS, "Downloads"),
            (STORE, "Store"),
        ] {
            AppendMenuW(menu, MF_STRING, id, wide(text).as_ptr());
        }
        if resume {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        if resume {
            AppendMenuW(menu, MF_STRING, RESUME, wide("Resume").as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, QUIT, wide("Quit").as_ptr());
        SetMenuDefaultItem(menu, OPEN as u32, 0);
        // Without these two calls the menu does not close on a click elsewhere.
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_keeps_a_terminating_zero() {
        let mut buffer = [9u16; 4];
        buffer[3] = 0;
        copy(&mut buffer, "abcdef");
        assert_eq!(buffer, [97, 98, 99, 0]);
        // The two halves of a character stay together.
        for (text, want) in [
            ("ab\u{1f600}", [97, 98, 0, 0]),
            ("a\u{1f600}b", [97, 0xd83d, 0xde00, 0]),
        ] {
            let mut buffer = [0u16; 4];
            copy(&mut buffer, text);
            assert_eq!(buffer, want);
        }
    }

    #[test]
    fn longest_tip_fits() {
        let max = 128 - 1 - PRODUCT.len() - " (TEST MODE) - ".len() - UNREAD.len();
        for state in (0..4).filter_map(CoreState::from_u8) {
            for park in (0..7).filter_map(ParkReason::from_u8) {
                let snapshot = Snapshot {
                    state,
                    park,
                    games: 1,
                    ..Snapshot::START
                };
                for signed_in in [false, true] {
                    for downloads in 0..=2 {
                        for run in (0..8).filter_map(RunStep::from_u8) {
                            assert!(tip(&snapshot, signed_in, downloads, run).len() <= max);
                        }
                    }
                }
            }
        }
    }
}
