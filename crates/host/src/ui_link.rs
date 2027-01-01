//! The window process and the two pipes to it.
//!
//! The process handle decides that the window is gone, not the end of a pipe: another child of
//! this process could hold a copy of a pipe end.

use std::io::{self, PipeReader, PipeWriter};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hushwisp_ipc::{read_ui, write_host, HostMsg, LibraryLoad, UiMsg, BUILD_ID, PROTO};
use hushwisp_log::{log, Os, Pid};
use windows_sys::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::core_thread::Shared;
use crate::social::Out;
use crate::spawn;

/// Posted to the main window when `receive` has something.
pub const WM_UI: u32 = WM_APP + 2;

/// More than this many unsent messages means that the window hangs.
const QUEUE: usize = 16;

/// One item of the queue. A library counts as one, or its many frames would look like a hang.
pub enum Outgoing {
    Msg(HostMsg),
    Load(LibraryLoad),
    /// Whatever there is to say about downloads when it is this item's turn.
    Content,
    /// The same for friends: a list, a history or a burst of lines counts as one, too.
    Many,
}

pub enum Incoming {
    Msg(UiMsg),
    /// The window sent something malformed.
    Broken,
}

pub struct UiLink {
    process: OwnedHandle,
    pub pid: u32,
    /// The window has said hello.
    pub greeted: bool,
    /// The window has sent a password, and its toolkit may keep copies of it.
    pub knows_password: bool,
    /// The window was told to end, so that a fresh one can take its place.
    pub refreshing: bool,
    to_ui: Option<SyncSender<Outgoing>>,
    from_ui: Option<Receiver<Incoming>>,
    threads: Vec<JoinHandle<()>>,
}

impl UiLink {
    /// Starts the window and sends our hello.
    pub fn open(hwnd: HWND, instance: Option<&str>, shared: &'static Shared) -> io::Result<Self> {
        let number = shared.new_window();
        let (ui_stdin, to_ui_pipe) = io::pipe()?;
        let (from_ui_pipe, ui_stdout) = io::pipe()?;
        let mut args = vec!["--link".to_owned()];
        args.extend(instance.map(|name| format!("--instance={name}")));
        let child = spawn::start_linked("hushwisp-ui.exe", &args, ui_stdin, ui_stdout, None)?;
        log!(Info, "ui.started", pid = Pid(child.pid));

        let (to_ui, outgoing) = sync_channel(QUEUE);
        let (incoming, from_ui) = sync_channel(QUEUE);
        let mut link = Self {
            process: child.process,
            pid: child.pid,
            greeted: false,
            knows_password: false,
            refreshing: false,
            to_ui: Some(to_ui),
            from_ui: Some(from_ui),
            threads: Vec::new(),
        };
        let hwnd = hwnd as isize;
        // If a thread cannot start, dropping `link` also ends the window.
        link.spawn("fs-ui-tx", move || {
            write_loop(
                to_ui_pipe,
                outgoing,
                || shared.fetch(number),
                || shared.fetch_social(number),
            );
        })?;
        link.spawn("fs-ui-rx", move || read_loop(from_ui_pipe, incoming, hwnd))?;
        link.send(Outgoing::Msg(HostMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
            mock: instance.is_some(),
        }));
        Ok(link)
    }

    fn spawn(&mut self, name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
        let thread = thread::Builder::new().name(name.to_owned()).spawn(run)?;
        self.threads.push(thread);
        Ok(())
    }

    pub fn process(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    /// False if the window no longer takes messages.
    pub fn send(&self, item: Outgoing) -> bool {
        self.to_ui
            .as_ref()
            .is_some_and(|tx| tx.try_send(item).is_ok())
    }

    pub fn receive(&self) -> Option<Incoming> {
        self.from_ui.as_ref()?.try_recv().ok()
    }

    /// `None` while the process runs.
    pub fn exit_code(&self) -> Option<u32> {
        self.exited_within(Duration::ZERO).then(|| {
            let mut code = 0;
            unsafe { GetExitCodeProcess(self.process(), &mut code) };
            code
        })
    }

    /// The process handle reports the end.
    pub fn terminate(&self) {
        unsafe { TerminateProcess(self.process(), 1) };
    }

    pub fn exited_within(&self, limit: Duration) -> bool {
        unsafe { WaitForSingleObject(self.process(), limit.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

/// Ends the window if it still runs, and both threads.
impl Drop for UiLink {
    fn drop(&mut self) {
        match self.exit_code() {
            Some(code) => log!(Info, "ui.exited", code = Os(code)),
            None => {
                self.terminate();
                let gone = self.exited_within(Duration::from_secs(1));
                log!(Warn, "ui.terminated", gone = gone);
            }
        }
        // Both threads stop on a closed channel or a broken pipe.
        self.to_ui = None;
        self.from_ui = None;
        end_threads(&mut self.threads);
    }
}

/// For threads that only read or write a pipe.
pub fn end_threads(threads: &mut Vec<JoinHandle<()>>) {
    for thread in threads.drain(..) {
        // A cancel is lost if the thread is not inside a read or write yet, so repeat it.
        for _ in 0..50 {
            if thread.is_finished() {
                break;
            }
            unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
            thread::sleep(Duration::from_millis(2));
        }
        if thread.is_finished() {
            let _ = thread.join();
        } else {
            log!(Warn, "ui.thread_stuck");
        }
    }
}

fn write_loop(
    mut pipe: PipeWriter,
    messages: Receiver<Outgoing>,
    content: impl Fn() -> Vec<HostMsg>,
    social: impl Fn() -> Vec<Out>,
) {
    for item in messages {
        let sent = match item {
            Outgoing::Msg(msg) => write_host(&mut pipe, &msg),
            Outgoing::Load(load) => load.write_to(&mut pipe),
            Outgoing::Content => content()
                .iter()
                .try_for_each(|msg| write_host(&mut pipe, msg)),
            Outgoing::Many => social().iter().try_for_each(|item| match item {
                Out::Msg(msg) => write_host(&mut pipe, msg),
                Out::List(load) | Out::Lines(load, _) => load.write_to(&mut pipe),
            }),
        };
        if sent.is_err() {
            return;
        }
    }
}

fn read_loop(mut pipe: PipeReader, messages: SyncSender<Incoming>, hwnd: isize) {
    loop {
        let item = match read_ui(&mut pipe) {
            Ok(Some(msg)) => Incoming::Msg(msg),
            Err(hushwisp_ipc::ReadError::Protocol) => Incoming::Broken,
            // The process handle reports what this means.
            Ok(None) | Err(hushwisp_ipc::ReadError::Io(_)) => return,
        };
        let last = matches!(item, Incoming::Broken);
        if messages.send(item).is_err() {
            return;
        }
        unsafe { PostMessageW(hwnd as HWND, WM_UI, 0, 0) };
        if last {
            return;
        }
    }
}
