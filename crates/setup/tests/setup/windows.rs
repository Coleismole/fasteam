//! The windows of the setup, clicked by messages on the hidden desktop.

use std::fs;
use std::mem::{size_of, zeroed};
use std::process::Child;

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Controls::{TDM_CLICK_BUTTON, TDM_CLICK_VERIFICATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetGUIThreadInfo, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, SendMessageTimeoutW, GUITHREADINFO, IDCANCEL,
    IDCLOSE, SMTO_NORMAL,
};

use crate::rig::{finish, names, wait, Pc};
use crate::{NEW, OLD};

/// The button that does something, as in `dialog.rs`.
const GO: i32 = 100;

struct Dialog(HWND);

unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> i32 {
    (*(list as *mut Vec<HWND>)).push(hwnd);
    1
}

fn text_of(hwnd: HWND) -> String {
    let mut text = [0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), 1024) };
    String::from_utf16_lossy(&text[..len as usize])
}

fn class_of(hwnd: HWND) -> String {
    let mut text = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, text.as_mut_ptr(), 64) };
    String::from_utf16_lossy(&text[..len as usize])
}

/// The visible task dialog of a program that has this button.
fn dialog(child: &mut Child, button: &str) -> Dialog {
    let mut found = None;
    wait(&format!("a window with '{button}'"), || {
        assert!(
            child.try_wait().unwrap().is_none(),
            "it ended without '{button}'"
        );
        let mut all: Vec<HWND> = Vec::new();
        unsafe { EnumWindows(Some(collect), &raw mut all as LPARAM) };
        found = all.into_iter().map(Dialog).find(|dialog| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(dialog.0, &mut pid) };
            pid == child.id()
                && unsafe { IsWindowVisible(dialog.0) } != 0
                && dialog.buttons().iter().any(|text| text == button)
        });
        found.is_some()
    });
    found.unwrap()
}

impl Dialog {
    fn children(&self) -> Vec<HWND> {
        let mut all: Vec<HWND> = Vec::new();
        unsafe { EnumChildWindows(self.0, Some(collect), &raw mut all as LPARAM) };
        all
    }

    /// Without the `&` that marks a key.
    fn buttons(&self) -> Vec<String> {
        let mut all = self.children();
        all.retain(|hwnd| class_of(*hwnd) == "Button");
        all.into_iter()
            .map(|hwnd| text_of(hwnd).replace('&', ""))
            .collect()
    }

    fn focus(&self) -> String {
        unsafe {
            let mut info: GUITHREADINFO = zeroed();
            info.cbSize = size_of::<GUITHREADINFO>() as u32;
            let thread = GetWindowThreadProcessId(self.0, std::ptr::null_mut());
            assert!(GetGUIThreadInfo(thread, &mut info) != 0);
            text_of(info.hwndFocus).replace('&', "")
        }
    }

    fn send(&self, message: i32, wparam: i32, lparam: isize) {
        let mut answer = 0;
        unsafe {
            SendMessageTimeoutW(
                self.0,
                message as u32,
                wparam as usize,
                lparam,
                SMTO_NORMAL,
                5000,
                &mut answer,
            )
        };
    }

    fn click(&self, button: i32) {
        self.send(TDM_CLICK_BUTTON, button, 0);
    }

    fn tick(&self) {
        self.send(TDM_CLICK_VERIFICATION, 1, 0);
    }
}

pub fn install() {
    let pc = Pc::new("win-install");
    let mut setup = pc.setup(OLD, "", &[]).spawn().unwrap();
    let window = dialog(&mut setup, "Install");
    assert_eq!(window.focus(), "Cancel");
    window.click(IDCANCEL);
    assert_eq!(finish(setup), 8);
    assert_eq!(names(&pc.pc()), ["Temp"], "nothing may be written");

    for (tick, wanted) in [(false, false), (true, true)] {
        let mut setup = pc.setup(OLD, "", &[]).spawn().unwrap();
        let window = dialog(&mut setup, "Install");
        if tick {
            window.tick();
        }
        window.click(GO);
        assert_eq!(finish(setup), 0);
        assert_eq!(pc.autostart().is_some(), wanted);
        assert_eq!(pc.trace().last().unwrap(), "0.5.0", "with its window");
        pc.wait_for_host();
        assert_eq!(pc.whole(), OLD);
    }
}

pub fn update() {
    let pc = Pc::new("win-update");
    assert_eq!(pc.install(OLD, &[]), 0);
    pc.start("--tray");
    pc.wait_for_host();
    // Progress that cannot be closed, then nothing more to click.
    let pause = ["PAUSE=checked"];
    let mut setup = pc
        .setup(NEW, "--update --then=tray", &pause)
        .spawn()
        .unwrap();
    let window = dialog(&mut setup, "Close");
    window.click(IDCLOSE);
    window.click(IDCANCEL);
    assert_eq!(finish(setup), 0);
    assert_eq!(pc.whole(), NEW);
    assert_eq!(pc.trace().last().unwrap(), "0.6.0 --tray");

    // An error stays on the screen until it was read.
    let mut setup = pc.setup(OLD, "--update --then=tray", &[]).spawn().unwrap();
    wait("the error", || {
        dialog(&mut setup, "Close").click(IDCLOSE);
        std::thread::sleep(std::time::Duration::from_millis(100));
        setup.try_wait().unwrap().is_some()
    });
    assert_eq!(finish(setup), 5);
    assert_eq!(pc.whole(), NEW);
    pc.quit();
    // Windows can hold the file of a program for a moment after its end.
    wait("the folder is gone", || {
        fs::remove_dir_all(pc.programs()).is_ok() || !pc.programs().exists()
    });
}

pub fn uninstall() {
    let pc = Pc::new("win-remove");
    assert_eq!(pc.install(OLD, &[]), 0);
    fs::write(pc.data().join("settings.bin"), "x").unwrap();
    let mut setup = pc.installed("--uninstall", &[]).spawn().unwrap();
    let window = dialog(&mut setup, "Remove");
    assert_eq!(window.focus(), "Cancel");
    window.click(IDCANCEL);
    assert_eq!(finish(setup), 8);
    assert_eq!(pc.whole(), OLD);
    pc.tidy();

    let mut setup = pc.installed("--uninstall", &[]).spawn().unwrap();
    let window = dialog(&mut setup, "Remove");
    window.tick();
    window.click(GO);
    wait("the last window", || {
        if pc.entry("DisplayName").is_none() {
            dialog(&mut setup, "Close").click(IDCLOSE);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        setup.try_wait().unwrap().is_some()
    });
    assert_eq!(finish(setup), 0);
    assert!(!pc.programs().exists() && !pc.data().exists());
}
