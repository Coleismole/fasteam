//! The `fs-auth` thread: one sign-in attempt, or one goodbye to Valve, at a time.
//!
//! A cancelled attempt ends only when its running request returns. The next one waits for that, so
//! there are never two.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hushwisp_auth::{
    CallError, Input, MockService, Pace, Service, Session, Start, Step, WebService,
};
use hushwisp_core::Mode;
use hushwisp_ipc::Note;
use hushwisp_log::{log, EResult};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the main window. WPARAM is one of the two below. (`WM_APP + 3` is the tray icon.)
pub const WM_AUTH: u32 = WM_APP + 4;
/// `receive` has something.
pub const STEP: usize = 0;
/// The thread is about to end.
pub const ENDED: usize = 1;

const PACE: Pace = Pace {
    min: Duration::from_secs(1),
    max: Duration::from_secs(30),
    limit: Duration::from_secs(10 * 60),
};
const MOCK_PACE: Pace = Pace {
    min: Duration::from_millis(50),
    max: Duration::from_millis(250),
    ..PACE
};

/// Who answers. A mock host has no way to make a `WebService`.
#[derive(Clone, Copy)]
enum Server {
    Web,
    Mock(&'static str),
}

impl Server {
    fn connect(self) -> Result<Box<dyn Service>, CallError> {
        match self {
            Server::Web => Ok(Box::new(WebService::new()?)),
            Server::Mock(scenario) => match MockService::new(scenario) {
                Some(service) => Ok(Box::new(service)),
                None => Err(CallError::Malformed),
            },
        }
    }

    fn pace(self) -> Pace {
        match self {
            Server::Web => PACE,
            Server::Mock(_) => MOCK_PACE,
        }
    }
}

enum Job {
    Attempt {
        start: Start,
        input: Receiver<Input>,
        steps: Sender<Step>,
    },
    Revoke(Session),
}

/// The attempt that counts. Dropping it cancels the attempt, and a result that arrives later is
/// dropped with its secrets wiped.
struct Attempt {
    number: u32,
    input: Sender<Input>,
    steps: Receiver<Step>,
}

pub struct SignIn {
    hwnd: HWND,
    server: Server,
    thread: Option<JoinHandle<()>>,
    waiting: VecDeque<Job>,
    attempt: Option<Attempt>,
    last_number: u32,
}

impl SignIn {
    pub fn new(hwnd: HWND, mode: &Mode) -> Self {
        Self {
            hwnd,
            server: match mode {
                Mode::Real => Server::Web,
                Mode::Mock(spec) => Server::Mock(spec.signin),
            },
            thread: None,
            waiting: VecDeque::new(),
            attempt: None,
            last_number: 0,
        }
    }

    /// Replaces a running attempt. Returns the number of the new one.
    pub fn start(&mut self, start: Start) -> io::Result<u32> {
        self.cancel();
        // 0 means "no attempt" in the messages.
        self.last_number = self.last_number.checked_add(1).unwrap_or(1);
        let (input, input_rx) = channel();
        let (steps, steps_rx) = channel();
        self.attempt = Some(Attempt {
            number: self.last_number,
            input,
            steps: steps_rx,
        });
        self.waiting.push_back(Job::Attempt {
            start,
            input: input_rx,
            steps,
        });
        self.next_job().inspect_err(|_| self.cancel())?;
        Ok(self.last_number)
    }

    /// Asks Valve once to forget this sign-in. Nobody waits for the answer.
    pub fn revoke(&mut self, session: Session) {
        self.waiting.push_back(Job::Revoke(session));
        if let Err(e) = self.next_job() {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            log!(Warn, "auth.revoke_failed", code = hushwisp_log::Os(code));
        }
    }

    pub fn cancel(&mut self) {
        self.attempt = None;
        self.waiting.retain(|job| matches!(job, Job::Revoke(_)));
    }

    /// Number of the attempt that counts.
    pub fn number(&self) -> Option<u32> {
        self.attempt.as_ref().map(|attempt| attempt.number)
    }

    pub fn input(&self, input: Input) {
        if let Some(attempt) = &self.attempt {
            // A thread that is just ending has already sent its last step.
            let _ = attempt.input.send(input);
        }
    }

    pub fn receive(&self) -> Option<Step> {
        self.attempt.as_ref()?.steps.try_recv().ok()
    }

    /// After `ENDED`.
    pub fn thread_ended(&mut self) -> io::Result<()> {
        if let Some(thread) = self.thread.take() {
            // Posting the message was the last thing it did.
            let _ = thread.join();
        }
        self.next_job()
    }

    fn next_job(&mut self) -> io::Result<()> {
        if self.thread.is_some() {
            return Ok(());
        }
        let Some(job) = self.waiting.pop_front() else {
            return Ok(());
        };
        let (server, hwnd) = (self.server, self.hwnd as isize);
        let thread = thread::Builder::new()
            .name("fs-auth".to_owned())
            .spawn(move || {
                run(server, job, hwnd);
                post(hwnd, ENDED);
            })?;
        self.thread = Some(thread);
        Ok(())
    }
}

fn post(hwnd: isize, what: usize) {
    unsafe { PostMessageW(hwnd as HWND, WM_AUTH, what, 0) };
}

fn run(server: Server, job: Job, hwnd: isize) {
    match job {
        Job::Attempt {
            start,
            input,
            steps,
        } => {
            let mut on = |step| {
                // Fails for a cancelled attempt. The step is wiped then.
                if steps.send(step).is_ok() {
                    post(hwnd, STEP);
                }
            };
            match server.connect() {
                Ok(mut service) => {
                    hushwisp_auth::run(service.as_mut(), start, &input, &server.pace(), &mut on);
                }
                Err(error) => {
                    let (note, code) = no_service(error);
                    on(Step::Failed { note, code });
                }
            }
        }
        Job::Revoke(session) => {
            let result = server
                .connect()
                .and_then(|mut service| hushwisp_auth::revoke(service.as_mut(), &session));
            match result {
                Ok(result) => log!(Info, "auth.revoked", result = EResult(result)),
                Err(error) => {
                    let (note, code) = no_service(error);
                    let note = hushwisp_log::Code(note.code());
                    log!(
                        Warn,
                        "auth.revoke_failed",
                        note = note,
                        code = EResult(code)
                    );
                }
            }
        }
    }
}

fn no_service(error: CallError) -> (Note, i32) {
    match error {
        CallError::Offline(code) => (Note::NoNetwork, code as i32),
        CallError::Tls(code) => (Note::Tls, code as i32),
        CallError::Http(status) => (Note::ServiceDown, status.into()),
        CallError::Malformed => (Note::BadAnswer, 0),
    }
}
