//! Plays the service for tests and for the mock host. It never opens a connection.
//!
//! It reads the requests like the real service would, so a wrong client id, request id, SteamID
//! or code type ends the attempt with an error.

use hushwisp_ipc::Secret;

use crate::proto::{self, put_bytes, put_int};
use crate::{flow, Answer, CallError, Method, Service, Session};

/// Written in hex, so that no file holds a SteamID.
pub const STEAM_ID: u64 = 0x0110_0001_0000_0007;
const ACCOUNT: &[u8] = b"mock-user";
const REQUEST_ID: &[u8] = b"mock-request";
const FIRST_CLIENT_ID: u64 = 1001;
const KEY_TIMESTAMP: u64 = 1234;
const KEY_BYTES: usize = 256;
/// Seconds. Long enough to see each step in the window.
const INTERVAL: f32 = 0.25;
const TOKEN_DAYS: u64 = 200;

const NO_NETWORK: u32 = 12007;

const OK: i32 = 1;
const BAD_PASSWORD: i32 = 5;
const INVALID: i32 = 8;
const DECLINED: i32 = 9;
const EXPIRED: i32 = 27;
const WRONG_EMAIL_CODE: i32 = 65;
const RATE_LIMIT: i32 = 84;
const WRONG_APP_CODE: i32 = 88;

const GUARD_NONE: u64 = 1;
const GUARD_EMAIL_CODE: u64 = 2;
const GUARD_APP_CODE: u64 = 3;
const GUARD_PHONE: u64 = 4;

/// What happens after a click on the QR code or on "Sign in".
#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    /// Both ways work. A password needs no confirmation.
    Ok,
    /// As `Ok`, but the QR code changes twice before it is scanned.
    QrRotate,
    /// Declined on the phone.
    Declined,
    /// The service gives up waiting.
    Expired,
    // In the next four, the QR code is shown and never scanned.
    BadPassword,
    /// Any code from the e-mail is right.
    Email,
    /// Any code from the app is right. The phone does not answer.
    AppAndPhone,
    /// The first code from the app is wrong, any second one is right.
    WrongOnce,
    // In the rest, both ways fail.
    Limited,
    Agreement,
    Garbage,
    Offline,
}

const NAMES: [(&str, Scenario); 12] = [
    ("ok", Scenario::Ok),
    ("qr-rotate", Scenario::QrRotate),
    ("declined", Scenario::Declined),
    ("expired", Scenario::Expired),
    ("bad-password", Scenario::BadPassword),
    ("email", Scenario::Email),
    ("app-and-phone", Scenario::AppAndPhone),
    ("wrong-once", Scenario::WrongOnce),
    ("limited", Scenario::Limited),
    ("agreement", Scenario::Agreement),
    ("garbage", Scenario::Garbage),
    ("offline", Scenario::Offline),
];

pub struct MockService {
    scenario: Scenario,
    account: Secret,
    client_id: u64,
    password: bool,
    polls: u32,
    codes: u32,
    code_accepted: bool,
}

type Reply = Result<(i32, Secret), CallError>;

impl MockService {
    /// `None` for an unknown scenario. The names are those of the mock key `signin`.
    pub fn new(scenario: &str) -> Option<Self> {
        let (_, scenario) = NAMES.iter().find(|(name, _)| *name == scenario)?;
        Some(MockService {
            scenario: *scenario,
            account: Secret::with_capacity(0),
            client_id: 0,
            password: false,
            polls: 0,
            codes: 0,
            code_accepted: false,
        })
    }

    /// A made-up session, as if saved by an earlier sign-in. The part of the token behind the last
    /// dot is the same in all mock sessions, so a test can search for it.
    pub fn session() -> Session {
        let expires = expiry();
        Session::new(STEAM_ID, ACCOUNT, &token(expires), expires)
    }

    fn begin(&mut self, account: &[u8], password: bool) {
        self.account = Secret::from_vec(account.to_vec());
        self.client_id = FIRST_CLIENT_ID;
        self.password = password;
        self.polls = 0;
        self.codes = 0;
        self.code_accepted = false;
    }

    fn qr_begin(&mut self) -> Reply {
        self.begin(ACCOUNT, false);
        let mut out = Secret::with_capacity(128);
        put_int(&mut out, 1, self.client_id);
        put_bytes(&mut out, 2, address(self.client_id).as_bytes());
        put_bytes(&mut out, 3, REQUEST_ID);
        put_interval(&mut out, 4);
        Ok((OK, out))
    }

    fn password_key(&self) -> Reply {
        // Made up and odd. Nobody knows its factors, and nobody needs them.
        let mut state = 7u32;
        let mut modulus = String::with_capacity(KEY_BYTES * 2);
        for i in 0..KEY_BYTES {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let byte = (state >> 16) as u8 | if i == 0 { 0x80 } else { 0 };
            let byte = byte | u8::from(i + 1 == KEY_BYTES);
            modulus.push_str(&format!("{byte:02x}"));
        }
        let mut out = Secret::with_capacity(600);
        put_bytes(&mut out, 1, modulus.as_bytes());
        put_bytes(&mut out, 2, b"010001");
        put_int(&mut out, 3, KEY_TIMESTAMP);
        Ok((OK, out))
    }

    fn password_begin(&mut self, message: &Secret) -> Reply {
        let (mut account, mut encrypted, mut timestamp) = (&b""[..], 0, 0);
        proto::read(message.as_bytes(), |field, value| {
            match field {
                2 => account = value.bytes()?,
                3 => encrypted = value.bytes()?.len(),
                4 => timestamp = value.int()?,
                _ => {}
            }
            Some(())
        })
        .ok_or(CallError::Malformed)?;
        let base64_len = KEY_BYTES.div_ceil(3) * 4;
        if account.is_empty() || encrypted != base64_len || timestamp != KEY_TIMESTAMP {
            return failed(INVALID);
        }
        self.begin(account, true);

        let mut out = Secret::with_capacity(256);
        let guards: &[(u64, &str)] = match self.scenario {
            Scenario::BadPassword => return failed(BAD_PASSWORD),
            Scenario::Agreement => {
                put_bytes(&mut out, 7, b"https://example.com/agreement");
                return Ok((OK, out));
            }
            Scenario::Declined | Scenario::Expired => &[(GUARD_PHONE, "")],
            Scenario::Email => &[(GUARD_EMAIL_CODE, "example.com")],
            Scenario::AppAndPhone => &[(GUARD_APP_CODE, ""), (GUARD_PHONE, "")],
            Scenario::WrongOnce => &[(GUARD_APP_CODE, "")],
            _ => &[(GUARD_NONE, "")],
        };
        put_int(&mut out, 1, self.client_id);
        put_bytes(&mut out, 2, REQUEST_ID);
        put_interval(&mut out, 3);
        for (kind, text) in guards {
            let mut guard = Secret::with_capacity(32);
            put_int(&mut guard, 1, *kind);
            put_bytes(&mut guard, 2, text.as_bytes());
            put_bytes(&mut out, 4, guard.as_bytes());
        }
        put_int(&mut out, 5, STEAM_ID);
        Ok((OK, out))
    }

    fn code(&mut self, message: &Secret) -> Reply {
        let (mut client_id, mut steam_id, mut code, mut kind) = (0, 0, &b""[..], 0);
        proto::read(message.as_bytes(), |field, value| {
            match field {
                1 => client_id = value.int()?,
                2 => steam_id = value.fixed64()?,
                3 => code = value.bytes()?,
                4 => kind = value.int()?,
                _ => {}
            }
            Some(())
        })
        .ok_or(CallError::Malformed)?;
        if client_id != self.client_id || steam_id != STEAM_ID || code.is_empty() {
            return failed(INVALID);
        }
        let (wanted, wrong) = match self.scenario {
            Scenario::Email => (GUARD_EMAIL_CODE, WRONG_EMAIL_CODE),
            _ => (GUARD_APP_CODE, WRONG_APP_CODE),
        };
        self.codes += 1;
        if kind != wanted || self.scenario == Scenario::WrongOnce && self.codes == 1 {
            return failed(wrong);
        }
        self.code_accepted = true;
        failed(OK)
    }

    fn poll(&mut self, message: &Secret) -> Reply {
        let (mut client_id, mut request_id) = (0, &b""[..]);
        proto::read(message.as_bytes(), |field, value| {
            match field {
                1 => client_id = value.int()?,
                2 => request_id = value.bytes()?,
                _ => {}
            }
            Some(())
        })
        .ok_or(CallError::Malformed)?;
        if client_id != self.client_id || request_id != REQUEST_ID {
            return failed(INVALID);
        }

        self.polls += 1;
        let mut out = Secret::with_capacity(1024);
        let seen_at = match self.scenario {
            Scenario::Ok | Scenario::QrRotate if self.password => return self.signed_in(),
            Scenario::Email | Scenario::AppAndPhone | Scenario::WrongOnce if self.password => {
                if self.code_accepted {
                    return self.signed_in();
                }
                return Ok((OK, out));
            }
            Scenario::Agreement => {
                put_bytes(&mut out, 8, b"https://example.com/agreement");
                return Ok((OK, out));
            }
            Scenario::QrRotate if self.polls <= 2 => {
                self.client_id += 1;
                put_int(&mut out, 1, self.client_id);
                put_bytes(&mut out, 2, address(self.client_id).as_bytes());
                return Ok((OK, out));
            }
            Scenario::QrRotate => 3,
            Scenario::Ok | Scenario::Declined => 2,
            Scenario::Expired if self.polls > 2 => return failed(EXPIRED),
            _ => return Ok((OK, out)),
        };
        if self.polls > seen_at {
            return match self.scenario {
                Scenario::Declined => failed(DECLINED),
                _ => self.signed_in(),
            };
        }
        put_int(&mut out, 5, u64::from(self.polls == seen_at));
        Ok((OK, out))
    }

    fn signed_in(&self) -> Reply {
        let mut out = Secret::with_capacity(1024);
        put_bytes(&mut out, 3, &token(expiry()));
        put_bytes(&mut out, 4, b"mock-access-token");
        put_bytes(&mut out, 6, self.account.as_bytes());
        put_bytes(&mut out, 7, b"mock-guard-data");
        Ok((OK, out))
    }
}

impl Service for MockService {
    fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError> {
        let begins = matches!(method, Method::QrBegin | Method::PasswordBegin);
        let reply = match self.scenario {
            Scenario::Offline => Err(CallError::Offline(NO_NETWORK)),
            // A field that announces more bytes than there are.
            Scenario::Garbage => Ok((OK, Secret::from_vec(vec![0x0A, 0x7F, 0x01]))),
            Scenario::Limited if begins => failed(RATE_LIMIT),
            _ => match method {
                Method::QrBegin => self.qr_begin(),
                Method::PasswordKey => self.password_key(),
                Method::PasswordBegin => self.password_begin(message),
                Method::Code => self.code(message),
                Method::Poll => self.poll(message),
                Method::Revoke => failed(OK),
            },
        };
        reply.map(|(eresult, body)| Answer { eresult, body })
    }
}

/// A result without content.
fn failed(eresult: i32) -> Reply {
    Ok((eresult, Secret::with_capacity(0)))
}

fn address(client_id: u64) -> String {
    format!("https://s.team/q/1/{client_id}")
}

fn put_interval(out: &mut Secret, field: u32) {
    proto::varint(out, u64::from(field) << 3 | 5);
    out.push(&INTERVAL.to_le_bytes());
}

fn expiry() -> u64 {
    flow::unix_now() + TOKEN_DAYS * 24 * 60 * 60
}

/// Has the form of a real one and an invalid signature. Put together here, so that no file holds
/// anything that looks like a token.
fn token(expires: u64) -> Vec<u8> {
    let payload =
        format!(r#"{{"iss":"steam","sub":"{STEAM_ID}","aud":["web","client"],"exp":{expires}}}"#);
    token_with(&payload)
}

pub fn token_with(payload: &str) -> Vec<u8> {
    let header = br#"{"typ":"JWT","alg":"none"}"#;
    let parts = [header, payload.as_bytes(), b"signature of a mock token"];
    parts.map(base64url).join(&b'.')
}

/// URL alphabet, no padding.
pub fn base64url(data: &[u8]) -> Vec<u8> {
    let text = proto::base64(data);
    let text = text.as_bytes().iter().filter(|&&c| c != b'=');
    text.map(|c| match c {
        b'+' => b'-',
        b'/' => b'_',
        c => *c,
    })
    .collect()
}
