//! One sign-in attempt from the click to the token.

use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fasteam_ipc::{
    AuthView, CodeKind, Note, Secret, Stage, WAY_APP_CODE, WAY_EMAIL_CODE, WAY_EMAIL_LINK,
    WAY_PHONE,
};
use fasteam_log::{log, Code, Count, EResult, Ms, Os};

use crate::proto::{self, Guard, Key, PasswordBegun, Polled, QrBegun};
use crate::rsa::{PublicKey, RsaError};
use crate::{token, Answer, CallError, Method, Service, Session};

const QR_ADDRESS: &[u8] = b"https://s.team/q/";
const MAX_ADDRESS: usize = 200;
const MAX_HINT: usize = 64;
/// If the service does not name an interval.
const DEFAULT_INTERVAL: f32 = 5.0;
/// Polls in a row that may fail before the attempt ends.
const MAX_RETRIES: u32 = 5;
const MAX_CODES: u32 = 5;

const OK: i32 = 1;
/// The service already has this code.
const DUPLICATE: i32 = 29;

pub enum Start {
    Qr,
    Password { account: String, password: Secret },
}

pub enum Input {
    Code { kind: CodeKind, code: Secret },
    Cancel,
}

pub enum Step {
    /// `attempt` is always 0 here. Only the host knows the number.
    View(AuthView),
    Done(Session),
    Failed {
        note: Note,
        code: i32,
    },
}

/// The product uses 1 s, 30 s and 10 min.
#[derive(Clone, Copy)]
pub struct Pace {
    /// Shortest time between two polls.
    pub min: Duration,
    /// Longest time between two polls.
    pub max: Duration,
    /// For the whole attempt.
    pub limit: Duration,
}

/// Blocks until `Done`, `Failed` or `Cancel`. A closed channel is a `Cancel`. Sends exactly one last
/// step, none after `Cancel`.
pub fn run(
    service: &mut dyn Service,
    start: Start,
    input: &Receiver<Input>,
    pace: &Pace,
    on: &mut dyn FnMut(Step),
) {
    let mut attempt = Attempt {
        service,
        inbox: Inbox {
            input,
            code: None,
            cancelled: false,
        },
        pace,
        deadline: Instant::now() + pace.limit,
        view: AuthView {
            attempt: 0,
            stage: Stage::Working,
            note: Note::None,
            code: 0,
            ways: 0,
            seen: false,
            expires_days: -1,
            url: String::new(),
            hint: String::new(),
            account: String::new(),
        },
        on,
    };
    match attempt.run(start) {
        Ok(session) => {
            log!(Info, "auth.end", note = Code("none"), code = EResult(0));
            (attempt.on)(Step::Done(session));
        }
        Err(End::Failed(note, code)) => {
            log!(
                Info,
                "auth.end",
                note = Code(note.code()),
                code = EResult(code)
            );
            (attempt.on)(Step::Failed { note, code });
        }
        Err(End::Cancelled) => log!(Info, "auth.end", note = Code("cancelled")),
    }
}

/// Asks Valve to forget our token. Returns the EResult.
pub fn revoke(service: &mut dyn Service, session: &Session) -> Result<i32, CallError> {
    let message = proto::revoke(session.token_bytes());
    logged_call(service, Method::Revoke, &message).map(|answer| answer.eresult)
}

fn logged_call(
    service: &mut dyn Service,
    method: Method,
    message: &Secret,
) -> Result<Answer, CallError> {
    let start = Instant::now();
    let answer = service.call(method, message);
    let ms = Ms(u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX));
    let name = Code(method.code());
    match &answer {
        Ok(answer) => {
            let eresult = EResult(answer.eresult);
            log!(
                Info,
                "auth.call",
                method = name,
                http = Count(200),
                eresult = eresult,
                ms = ms
            );
        }
        Err(CallError::Http(status)) => {
            let http = Count(u32::from(*status));
            log!(Warn, "auth.call", method = name, http = http, ms = ms);
        }
        Err(CallError::Offline(code)) => {
            log!(Warn, "auth.call", method = name, os = Os(*code), ms = ms);
        }
        Err(CallError::Tls(code)) => {
            log!(Warn, "auth.call", method = name, tls = Os(*code), ms = ms);
        }
        Err(CallError::Malformed) => {
            log!(Warn, "auth.call", method = name, malformed = true, ms = ms);
        }
    }
    answer
}

/// Why an attempt ends without a session.
enum End {
    Failed(Note, i32),
    Cancelled,
}

const BAD_ANSWER: End = End::Failed(Note::BadAnswer, 0);

/// Where in the attempt a result came up. The same number can mean different things.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Begin,
    Code,
    Poll,
}

/// What a result other than "go on" means. Wrong codes and repeated polls are handled before.
fn verdict(at: At, result: Result<i32, CallError>) -> End {
    let (note, code) = match (at, result) {
        (At::Begin, Ok(5)) => (Note::BadPassword, 5),
        (_, Ok(27)) => (Note::Expired, 27),
        (At::Poll, Ok(9)) => (Note::Declined, 9),
        (_, Ok(r @ (84 | 87))) => (Note::Limited, r),
        (_, Ok(43)) => (Note::Disabled, 43),
        (At::Begin | At::Code, Ok(20)) => (Note::ServiceDown, 20),
        // Also while polling, so that the host makes the user wait before the next attempt.
        (_, Err(CallError::Http(429))) => (Note::Limited, 429),
        (_, Err(CallError::Http(s @ 500..=599))) => (Note::ServiceDown, i32::from(s)),
        (At::Begin | At::Poll, Err(CallError::Offline(e))) => (Note::NoNetwork, e as i32),
        (At::Begin, Err(CallError::Tls(e))) => (Note::Tls, e as i32),
        (_, Err(CallError::Malformed)) => (Note::BadAnswer, 0),
        (_, Ok(r)) => (Note::Other, r),
        (_, Err(CallError::Http(s))) => (Note::Other, i32::from(s)),
        (_, Err(CallError::Offline(e) | CallError::Tls(e))) => (Note::Other, e as i32),
    };
    End::Failed(note, code)
}

/// What the host sends while the attempt runs.
struct Inbox<'a> {
    input: &'a Receiver<Input>,
    /// Arrived while a call was running. Only the newest one counts.
    code: Option<(CodeKind, Secret)>,
    cancelled: bool,
}

impl Inbox<'_> {
    fn put(&mut self, input: Input) {
        match input {
            Input::Code { kind, code } => self.code = Some((kind, code)),
            Input::Cancel => self.cancelled = true,
        }
    }

    /// Takes everything that is waiting, without blocking.
    fn check(&mut self) -> Result<(), End> {
        while !self.cancelled {
            match self.input.try_recv() {
                Ok(input) => self.put(input),
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => self.cancelled = true,
            }
        }
        Err(End::Cancelled)
    }

    /// The next code, or `None` once it is `until`.
    fn wait(&mut self, until: Instant) -> Result<Option<(CodeKind, Secret)>, End> {
        loop {
            self.check()?;
            if self.code.is_some() {
                return Ok(self.code.take());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.input.recv_timeout(left) {
                Ok(input) => self.put(input),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.cancelled = true,
            }
        }
    }
}

/// What the service calls an authentication session.
struct Pending {
    client_id: u64,
    request_id: Secret,
    /// Known after a password.
    steam_id: Option<u64>,
    interval: Duration,
    /// Nothing is left to confirm, so there is nothing to wait for.
    poll_now: bool,
}

struct Attempt<'a> {
    service: &'a mut dyn Service,
    inbox: Inbox<'a>,
    pace: &'a Pace,
    deadline: Instant,
    /// What the window shows at the moment.
    view: AuthView,
    on: &'a mut dyn FnMut(Step),
}

impl Attempt<'_> {
    fn run(&mut self, start: Start) -> Result<Session, End> {
        let kind = match start {
            Start::Qr => "qr",
            Start::Password { .. } => "password",
        };
        log!(Info, "auth.begin", kind = Code(kind));
        self.show();
        let pending = match start {
            Start::Qr => self.begin_qr()?,
            Start::Password { account, password } => {
                self.begin_password(&Secret::from_vec(account.into_bytes()), password)?
            }
        };
        self.wait_for_token(pending)
    }

    fn show(&mut self) {
        (self.on)(Step::View(self.view.clone()));
    }

    /// One request. The inner error is the one of the service.
    fn ask(&mut self, method: Method, message: &Secret) -> Result<Result<Answer, CallError>, End> {
        self.inbox.check()?;
        let answer = logged_call(self.service, method, message);
        // The answer to a cancelled attempt is of no use to anybody.
        self.inbox.check()?;
        if let Ok(answer) = &answer {
            let field = match method {
                Method::PasswordBegin | Method::Code => Some(7),
                Method::Poll => Some(8),
                Method::QrBegin | Method::PasswordKey | Method::Revoke => None,
            };
            let body = answer.body.as_bytes();
            if field.is_some_and(|field| proto::has_agreement(body, field) == Some(true)) {
                return Err(End::Failed(Note::Agreement, 0));
            }
        }
        Ok(answer)
    }

    /// A request that must succeed. It is never sent twice.
    fn begin(&mut self, method: Method, message: &Secret) -> Result<Secret, End> {
        match self.ask(method, message)? {
            Ok(answer) if answer.eresult == OK => Ok(answer.body),
            other => Err(verdict(At::Begin, other.map(|answer| answer.eresult))),
        }
    }

    fn begin_qr(&mut self) -> Result<Pending, End> {
        let body = self.begin(Method::QrBegin, &proto::qr_begin())?;
        let begun = QrBegun::read(body.as_bytes()).ok_or(BAD_ANSWER)?;
        let pending = self.pending(begun.client_id, begun.request_id, begun.interval)?;
        self.show_qr(begun.url)?;
        Ok(pending)
    }

    fn begin_password(&mut self, account: &Secret, password: Secret) -> Result<Pending, End> {
        let account = account.as_bytes();
        let body = self.begin(Method::PasswordKey, &proto::password_key(account))?;
        let key = Key::read(body.as_bytes()).ok_or(BAD_ANSWER)?;
        let public = PublicKey::new(key.modulus, key.exponent).map_err(|_| BAD_ANSWER)?;
        log!(Info, "auth.key", bits = Count(public.bits() as u32));
        let encrypted = public.encrypt(&password).map_err(|e| match e {
            RsaError::TooLong => End::Failed(Note::BadPassword, 0),
            RsaError::BadKey => BAD_ANSWER,
        })?;
        drop(password);

        let encrypted = proto::base64(&encrypted);
        let message = proto::password_begin(account, encrypted.as_bytes(), key.timestamp);
        let body = self.begin(Method::PasswordBegin, &message)?;
        let begun = PasswordBegun::read(body.as_bytes()).ok_or(BAD_ANSWER)?;
        if begun.steam_id == 0 {
            return Err(End::Failed(Note::BadPassword, 0));
        }
        let mut pending = self.pending(begun.client_id, begun.request_id, begun.interval)?;
        pending.steam_id = Some(begun.steam_id);
        pending.poll_now = self.show_guards(&begun.guards)?;
        Ok(pending)
    }

    fn pending(&self, client_id: u64, request_id: &[u8], interval: f32) -> Result<Pending, End> {
        if client_id == 0 || request_id.is_empty() {
            return Err(BAD_ANSWER);
        }
        // Also for NaN. The upper limit only keeps the conversion from failing.
        let seconds = if interval > 0.0 {
            interval.min(3600.0)
        } else {
            DEFAULT_INTERVAL
        };
        let interval = Duration::from_secs_f32(seconds);
        Ok(Pending {
            client_id,
            request_id: Secret::from_vec(request_id.to_vec()),
            steam_id: None,
            interval: interval.min(self.pace.max).max(self.pace.min),
            poll_now: false,
        })
    }

    fn show_qr(&mut self, address: &[u8]) -> Result<(), End> {
        let good = address.starts_with(QR_ADDRESS)
            && address.len() <= MAX_ADDRESS
            && address.iter().all(u8::is_ascii_graphic);
        if !good {
            return Err(BAD_ANSWER);
        }
        self.view.stage = Stage::Qr;
        self.view.url = String::from_utf8_lossy(address).into_owned();
        // Nobody has scanned the new code yet.
        self.view.seen = false;
        self.show();
        Ok(())
    }

    /// Shows how the user can confirm the sign-in. True if that is not needed.
    fn show_guards(&mut self, guards: &[Guard]) -> Result<bool, End> {
        // As a number whose bit n stands for type n.
        let types = guards.iter().filter(|g| g.kind < 32);
        let types = types.fold(0, |bits, g| bits | 1 << g.kind);
        log!(Info, "auth.guard", types = Count(types));

        if guards.is_empty() || guards.iter().any(|g| g.kind == 1) {
            return Ok(true);
        }
        for guard in guards {
            self.view.ways |= match guard.kind {
                2 => WAY_EMAIL_CODE,
                3 => WAY_APP_CODE,
                4 => WAY_PHONE,
                5 => WAY_EMAIL_LINK,
                _ => 0,
            };
            if matches!(guard.kind, 2 | 5) && self.view.hint.is_empty() {
                self.view.hint = hint(guard.text);
            }
        }
        if self.view.ways == 0 {
            return Err(End::Failed(Note::UnsupportedGuard, 0));
        }
        self.view.stage = Stage::Guard;
        self.show();
        Ok(false)
    }

    /// Polls and passes on codes until there is a token.
    fn wait_for_token(&mut self, mut pending: Pending) -> Result<Session, End> {
        let mut next = Instant::now();
        if !pending.poll_now {
            next += pending.interval;
        }
        let mut failures = 0;
        let mut codes = 0;
        loop {
            let code = self.inbox.wait(next.min(self.deadline))?;
            if Instant::now() >= self.deadline {
                return Err(End::Failed(Note::Expired, 0));
            }
            if let Some((kind, code)) = code {
                if codes < MAX_CODES && self.takes(kind) {
                    codes += 1;
                    if self.send_code(&pending, kind, &code, codes == MAX_CODES)? {
                        next = Instant::now();
                    }
                }
                continue;
            }

            let message = proto::poll(pending.client_id, pending.request_id.as_bytes());
            let answer = self.ask(Method::Poll, &message)?;
            next = Instant::now() + pending.interval;
            match answer {
                Ok(answer) if answer.eresult == OK => {
                    failures = 0;
                    let polled = Polled::read(answer.body.as_bytes()).ok_or(BAD_ANSWER)?;
                    if let Some(session) = self.polled(&mut pending, &polled)? {
                        return Ok(session);
                    }
                }
                Err(CallError::Offline(_) | CallError::Http(500..=599))
                    if failures < MAX_RETRIES =>
                {
                    failures += 1;
                }
                other => return Err(verdict(At::Poll, other.map(|answer| answer.eresult))),
            }
        }
    }

    /// Whether the service offered to take such a code.
    fn takes(&self, kind: CodeKind) -> bool {
        let way = match kind {
            CodeKind::Email => WAY_EMAIL_CODE,
            CodeKind::App => WAY_APP_CODE,
        };
        self.view.ways & way != 0
    }

    /// True if the code was accepted.
    fn send_code(
        &mut self,
        pending: &Pending,
        kind: CodeKind,
        code: &Secret,
        last: bool,
    ) -> Result<bool, End> {
        // Codes are only asked for after a password, and then the SteamID is known.
        let steam_id = pending.steam_id.unwrap_or(0);
        let message = proto::code(pending.client_id, steam_id, code.as_bytes(), kind as u8);
        let result = self.ask(Method::Code, &message)?;
        let (accepted, note, code) = match result.map(|answer| answer.eresult) {
            Ok(OK | DUPLICATE) => (true, Note::None, 0),
            Ok(r @ (65 | 88)) if last => return Err(End::Failed(Note::BadCode, r)),
            Ok(r @ (65 | 88)) => (false, Note::BadCode, r),
            other => return Err(verdict(At::Code, other)),
        };
        // Also if the view looks the same: the window waits for an answer to its code.
        self.view.note = note;
        self.view.code = code;
        self.show();
        Ok(accepted)
    }

    /// Takes over what a successful poll says. The session, if there is a token.
    fn polled(&mut self, pending: &mut Pending, polled: &Polled) -> Result<Option<Session>, End> {
        if !polled.token.is_empty() {
            let session = check_session(polled, pending.steam_id).ok_or(BAD_ANSWER)?;
            return Ok(Some(session));
        }
        if polled.client_id != 0 {
            pending.client_id = polled.client_id;
        }
        if self.view.stage == Stage::Qr
            && !polled.url.is_empty()
            && polled.url != self.view.url.as_bytes()
        {
            self.show_qr(polled.url)?;
        }
        if polled.seen && !self.view.seen {
            self.view.seen = true;
            // Without a question on the screen there is nothing to update.
            if self.view.stage != Stage::Working {
                self.show();
            }
        }
        Ok(None)
    }
}

fn check_session(polled: &Polled, steam_id: Option<u64>) -> Option<Session> {
    let claims = token::check(polled.token, steam_id, unix_now())?;
    // Valve's core has the last word, so a surprise here is only noted.
    log!(Info, "auth.audience", client = claims.client);
    token::account_ok(polled.account).then(|| {
        Session::new(
            claims.steam_id,
            polled.account,
            polled.token,
            claims.expires,
        )
    })
}

/// The domain of the e-mail address. Dropped if it is anything else: half a domain helps nobody.
fn hint(text: &[u8]) -> String {
    let good = text.len() <= MAX_HINT && text.iter().all(u8::is_ascii_graphic);
    let text = if good { text } else { b"" };
    String::from_utf8_lossy(text).into_owned()
}

pub fn unix_now() -> u64 {
    // A clock before 1970 makes every token look valid. Valve's core will refuse it then.
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs())
}

#[cfg(test)]
mod tests;
