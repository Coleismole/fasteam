//! Sign-in to Steam, and the saved sign-in of this Windows user.
//!
//! Nothing here logs or puts into an error a name, a password, a code or a token. This crate
//! writes all `auth.*` log events itself.

mod flow;
mod mock;
mod proto;
mod rsa;
#[cfg(test)]
mod testing;
mod token;
mod vault;
mod web;

use hushwisp_ipc::Secret;

pub use flow::{revoke, run, Input, Pace, Start, Step};
pub use mock::MockService;
pub use vault::{Risk, Vault, VaultError};
pub use web::WebService;

/// What the core needs to sign in. No `Debug`.
pub struct Session {
    pub steam_id: u64,
    /// Ends with one NUL.
    pub account: Secret,
    /// Ends with one NUL.
    pub token: Secret,
    /// Unix seconds, 0 unknown.
    pub expires: u64,
}

impl Session {
    /// `account` and `token` without a NUL.
    fn new(steam_id: u64, account: &[u8], token: &[u8], expires: u64) -> Self {
        let with_nul = |text: &[u8]| {
            let mut out = Secret::with_capacity(text.len() + 1);
            out.push(text);
            out.push(&[0]);
            out
        };
        Session {
            steam_id,
            account: with_nul(account),
            token: with_nul(token),
            expires,
        }
    }

    fn account_bytes(&self) -> &[u8] {
        without_nul(&self.account)
    }

    fn token_bytes(&self) -> &[u8] {
        without_nul(&self.token)
    }

    /// The account name without the NUL, for the window.
    pub fn account_text(&self) -> String {
        String::from_utf8_lossy(self.account_bytes()).into_owned()
    }

    /// Whole days until `expires`, -1 unknown. `now` in Unix seconds.
    pub fn days_left(&self, now: u64) -> i16 {
        if self.expires == 0 {
            return -1;
        }
        let days = self.expires.saturating_sub(now) / (24 * 60 * 60);
        i16::try_from(days).unwrap_or(i16::MAX)
    }
}

fn without_nul(text: &Secret) -> &[u8] {
    let bytes = text.as_bytes();
    bytes.strip_suffix(&[0]).unwrap_or(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    QrBegin,
    PasswordKey,
    PasswordBegin,
    Code,
    Poll,
    Revoke,
}

impl Method {
    /// For the log.
    fn code(self) -> &'static str {
        match self {
            Method::QrBegin => "qr-begin",
            Method::PasswordKey => "password-key",
            Method::PasswordBegin => "password-begin",
            Method::Code => "code",
            Method::Poll => "poll",
            Method::Revoke => "revoke",
        }
    }
}

/// No `Debug`: the body can hold a token.
pub struct Answer {
    pub eresult: i32,
    pub body: Secret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallError {
    /// OS error.
    Offline(u32),
    /// OS error.
    Tls(u32),
    /// Status other than 200.
    Http(u16),
    Malformed,
}

/// Valve's sign-in service, or something that plays it.
pub trait Service {
    fn call(&mut self, method: Method, message: &Secret) -> Result<Answer, CallError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_end_with_one_nul_for_the_core_only() {
        let session = Session::new(1, "n\u{e4}me".as_bytes(), b"a.b.c", 0);
        assert_eq!(session.account.as_bytes(), "n\u{e4}me\0".as_bytes());
        assert_eq!(session.token.as_bytes(), b"a.b.c\0");
        assert_eq!(session.account_text(), "n\u{e4}me");
        assert_eq!(session.token_bytes(), b"a.b.c");
    }

    #[test]
    fn days_left_counts_whole_days() {
        const DAY: u64 = 86_400;
        for (expires, now, want) in [
            (0, 0, -1),
            (0, 5, -1),
            (DAY, 0, 1),
            (DAY, 1, 0),
            (DAY, DAY, 0),
            (DAY, 9 * DAY, 0),
            (200 * DAY + 5, 0, 200),
            (u64::MAX, 0, i16::MAX),
        ] {
            let session = Session::new(1, b"a", b"b", expires);
            assert_eq!(session.days_left(now), want, "{expires} {now}");
        }
    }
}
