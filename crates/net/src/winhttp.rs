//! The few WinHTTP calls we need, in blocking form. All `unsafe` code for requests is here.

use std::ffi::c_void;
use std::hint::black_box;
use std::marker::PhantomData;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;

use crate::NetError;

pub const TIMED_OUT: u32 = ERROR_WINHTTP_TIMEOUT;
pub const WRONG_LENGTH: u32 = ERROR_WINHTTP_INVALID_SERVER_RESPONSE;
pub const REDIRECT_REFUSED: u32 = ERROR_WINHTTP_REDIRECT_FAILED;
pub const CANCELLED: u32 = ERROR_WINHTTP_OPERATION_CANCELLED;

const USER_AGENT: &str = concat!("hushwisp/", env!("CARGO_PKG_VERSION"));

const RESOLVE_MS: i32 = 5_000;
const CONNECT_MS: i32 = 5_000;
const SEND_MS: i32 = 10_000;
const RECEIVE_MS: i32 = 10_000;
/// More than any address that we accept.
const MAX_LOCATION: usize = 8192;

/// Overwritten when dropped: it held a path or a part of an answer.
pub struct Wiped<T: Copy + Default>(pub Vec<T>);

impl<T: Copy + Default> Drop for Wiped<T> {
    fn drop(&mut self) {
        self.0.fill(T::default());
        black_box(self.0.as_mut_slice());
    }
}

/// UTF-16 with a terminating zero.
fn wide(ascii: &[u8]) -> Wiped<u16> {
    // The exact size, because growing would leave a copy behind.
    let mut out = Vec::with_capacity(ascii.len() + 1);
    out.extend(ascii.iter().map(|&b| u16::from(b)));
    out.push(0);
    Wiped(out)
}

fn last_error() -> NetError {
    // SAFETY: no arguments, always allowed.
    classify(unsafe { GetLastError() })
}

fn classify(code: u32) -> NetError {
    match code {
        ERROR_WINHTTP_SECURE_FAILURE
        | ERROR_WINHTTP_SECURE_FAILURE_PROXY
        | ERROR_WINHTTP_SECURE_CHANNEL_ERROR
        | ERROR_WINHTTP_SECURE_CERT_DATE_INVALID
        | ERROR_WINHTTP_SECURE_CERT_CN_INVALID
        | ERROR_WINHTTP_SECURE_INVALID_CA
        | ERROR_WINHTTP_SECURE_INVALID_CERT
        | ERROR_WINHTTP_SECURE_CERT_REVOKED
        | ERROR_WINHTTP_SECURE_CERT_REV_FAILED
        | ERROR_WINHTTP_SECURE_CERT_WRONG_USAGE
        | ERROR_WINHTTP_CLIENT_AUTH_CERT_NEEDED
        | ERROR_WINHTTP_CLIENT_AUTH_CERT_NEEDED_PROXY => NetError::Tls(code),
        _ => NetError::Os(code),
    }
}

fn check(ok: i32) -> Result<(), NetError> {
    if ok == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

struct Handle(*mut c_void);

// SAFETY: a WinHTTP handle is not tied to the thread that made it.
unsafe impl Send for Handle {}

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, NetError> {
        if raw.is_null() {
            Err(last_error())
        } else {
            Ok(Handle(raw))
        }
    }

    fn set(&self, option: u32, value: u32) -> Result<(), NetError> {
        // SAFETY: open handle, and a live integer of the given size.
        check(unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), 4) })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: open, and closed only here.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub struct Connection {
    // Closed in this order: a child before its parent.
    connection: Handle,
    _session: Handle,
    /// For `WinHttpOpenRequest`.
    flags: u32,
    keep_alive: bool,
}

impl Connection {
    pub fn new(host: &str, keep_alive: bool) -> Result<Self, NetError> {
        Self::open(
            host,
            INTERNET_DEFAULT_HTTPS_PORT,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            WINHTTP_FLAG_SECURE,
            keep_alive,
        )
    }

    /// To a server inside a test, without encryption and without asking for a proxy.
    #[cfg(test)]
    pub fn local(port: u16) -> Result<Self, NetError> {
        Self::open("127.0.0.1", port, WINHTTP_ACCESS_TYPE_NO_PROXY, 0, false)
    }

    fn open(
        host: &str,
        port: u16,
        proxy: u32,
        flags: u32,
        keep_alive: bool,
    ) -> Result<Self, NetError> {
        let agent = wide(USER_AGENT.as_bytes());
        // SAFETY: zero-terminated strings that outlive the call.
        let session =
            Handle::new(unsafe { WinHttpOpen(agent.0.as_ptr(), proxy, null(), null(), 0) })?;
        // SAFETY: open handle.
        check(unsafe {
            WinHttpSetTimeouts(session.0, RESOLVE_MS, CONNECT_MS, SEND_MS, RECEIVE_MS)
        })?;
        // The wait for the first header has its own limit, 90 s by default.
        session.set(WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, RECEIVE_MS as u32)?;

        let host = wide(host.as_bytes());
        // SAFETY: open handle and a zero-terminated string that outlives the call.
        let connection =
            Handle::new(unsafe { WinHttpConnect(session.0, host.0.as_ptr(), port, 0) })?;
        Ok(Connection {
            connection,
            _session: session,
            flags,
            keep_alive,
        })
    }

    /// Prepares a request. Nothing is sent yet.
    pub fn request(&self, verb: &str, path: &[u8]) -> Result<Request<'_>, NetError> {
        let verb = wide(verb.as_bytes());
        let path = wide(path);
        // SAFETY: open handle and zero-terminated strings that outlive the call.
        let handle = Handle::new(unsafe {
            WinHttpOpenRequest(
                self.connection.0,
                verb.0.as_ptr(),
                path.0.as_ptr(),
                null(),
                null(),
                null(),
                self.flags,
            )
        })?;
        let mut off =
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
        if !self.keep_alive {
            off |= WINHTTP_DISABLE_KEEP_ALIVE;
        }
        handle.set(WINHTTP_OPTION_DISABLE_FEATURE, off)?;
        handle.set(
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        )?;
        Ok(Request {
            handle,
            _connection: PhantomData,
        })
    }
}

pub struct Request<'a> {
    handle: Handle,
    _connection: PhantomData<&'a Connection>,
}

impl Request<'_> {
    /// Sends the request and waits for the headers of the answer.
    pub fn send(&mut self, header: &str, body: &[u8]) -> Result<(), NetError> {
        let header = wide(header.as_bytes());
        let header_len = header.0.len() as u32 - 1;
        let body_len = u32::try_from(body.len()).map_err(|_| NetError::TooBig)?;
        // SAFETY: open handle. WinHTTP only reads the two buffers, and has copied or sent them by
        // the time `WinHttpReceiveResponse` returns.
        unsafe {
            check(WinHttpSendRequest(
                self.handle.0,
                if header_len == 0 {
                    null()
                } else {
                    header.0.as_ptr()
                },
                header_len,
                if body.is_empty() {
                    null()
                } else {
                    body.as_ptr().cast()
                },
                body_len,
                body_len,
                0,
            ))?;
            check(WinHttpReceiveResponse(self.handle.0, null_mut()))
        }
    }

    pub fn status(&self) -> Result<u16, NetError> {
        let status = self.number(WINHTTP_QUERY_STATUS_CODE)?;
        u16::try_from(status).map_err(|_| NetError::Os(ERROR_WINHTTP_INVALID_SERVER_RESPONSE))
    }

    /// `None` if the server did not say it.
    pub fn content_length(&self) -> Option<usize> {
        self.number(WINHTTP_QUERY_CONTENT_LENGTH)
            .ok()
            .and_then(|length| usize::try_from(length).ok())
    }

    fn number(&self, what: u32) -> Result<u32, NetError> {
        let mut value = 0u32;
        let mut size = 4;
        // SAFETY: open handle, and a live integer of the given size.
        check(unsafe {
            WinHttpQueryHeaders(
                self.handle.0,
                what | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut value).cast(),
                &mut size,
                null_mut(),
            )
        })?;
        Ok(value)
    }

    /// Waits this long for the next piece of the answer. Before `send`.
    pub fn wait_for_data(&self, ms: u32) -> Result<(), NetError> {
        self.handle.set(WINHTTP_OPTION_RECEIVE_TIMEOUT, ms)
    }

    /// Where a redirect leads. `None` if the server did not say it, or too much.
    pub fn location(&self) -> Option<String> {
        let mut text = vec![0u16; MAX_LOCATION];
        let mut size = (text.len() * 2) as u32;
        // SAFETY: open handle, and a buffer of the given size in bytes.
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.handle.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                text.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        String::from_utf16(text.get(..size as usize / 2)?).ok()
    }

    /// Valve's result code. `None` if it is missing or not a number.
    pub fn eresult(&self) -> Option<i32> {
        let name = wide(b"x-eresult");
        let mut text = [0u16; 16];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: open handle, zero-terminated name, and a buffer of the given size in bytes.
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.handle.0,
                WINHTTP_QUERY_CUSTOM,
                name.0.as_ptr(),
                text.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        String::from_utf16(text.get(..size as usize / 2)?)
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Returns what has arrived so far, and waits only if that is nothing. 0 at the end of the body.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        let mut there = 0;
        // SAFETY: open handle, and a live integer.
        check(unsafe { WinHttpQueryDataAvailable(self.handle.0, &mut there) })?;
        if there == 0 {
            return Ok(0);
        }
        // Asked for more, `WinHttpReadData` would wait until the buffer is full.
        let room = u32::try_from(buf.len()).unwrap_or(u32::MAX).min(there);
        let mut got = 0;
        // SAFETY: open handle and a buffer of at least that size.
        check(unsafe { WinHttpReadData(self.handle.0, buf.as_mut_ptr().cast(), room, &mut got) })?;
        Ok(got as usize)
    }
}

#[cfg(test)]
mod tests {
    //! These prepare requests and ask WinHTTP what it would do. Nothing is sent.

    use super::*;

    fn number(handle: &Handle, option: u32) -> u32 {
        let mut value = 0u32;
        let mut size = 4;
        // SAFETY: open handle, and a live integer of the given size.
        let ok =
            unsafe { WinHttpQueryOption(handle.0, option, (&raw mut value).cast(), &mut size) };
        assert!(ok != 0, "option {option}: {:?}", last_error());
        value
    }

    fn url(request: &Request) -> String {
        let mut text = [0u16; 300];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: open handle, and a buffer of the given size in bytes.
        let ok = unsafe {
            WinHttpQueryOption(
                request.handle.0,
                WINHTTP_OPTION_URL,
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        assert!(ok != 0, "{:?}", last_error());
        let end = text.iter().position(|&c| c == 0).unwrap();
        String::from_utf16(&text[..end]).unwrap()
    }

    #[test]
    fn requests_go_to_the_fixed_host_over_https_with_the_path_unchanged() {
        for site in [crate::Site::Api, crate::Site::Covers, crate::Site::Avatars] {
            let connection = Connection::new(site.host(), true).unwrap();
            for path in ["/", "/a/B_c-d.jpg?t=1&x=%2B%2F%3D", "//example.com/x"] {
                let request = connection.request("GET", path.as_bytes()).unwrap();
                let want = format!("https://{}{path}", site.host());
                // Port 443 is the default, so WinHTTP may leave it out or not.
                assert_eq!(url(&request).replace(":443/", "/"), want);
            }
        }
    }

    #[test]
    fn time_limits_apply_to_every_request() {
        let connection = Connection::new("example.com", false).unwrap();
        let request = connection.request("GET", b"/").unwrap();
        for (option, want) in [
            (WINHTTP_OPTION_RESOLVE_TIMEOUT, 5_000),
            (WINHTTP_OPTION_CONNECT_TIMEOUT, 5_000),
            (WINHTTP_OPTION_SEND_TIMEOUT, 10_000),
            (WINHTTP_OPTION_RECEIVE_TIMEOUT, 10_000),
            (WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, 10_000),
        ] {
            assert_eq!(number(&request.handle, option), want, "option {option}");
        }
    }

    #[test]
    fn asking_for_an_answer_that_never_came_is_an_error() {
        let connection = Connection::new("example.com", false).unwrap();
        let mut request = connection.request("GET", b"/").unwrap();
        assert!(matches!(request.status(), Err(NetError::Os(1..))));
        assert!(matches!(request.read(&mut [0; 8]), Err(NetError::Os(1..))));
        assert_eq!((request.eresult(), request.content_length()), (None, None));
    }

    #[test]
    fn certificate_errors_are_told_apart() {
        for code in [12037, 12038, 12045, 12157, 12169, 12170, 12175] {
            assert_eq!(classify(code), NetError::Tls(code));
        }
        // Time limit, no such name, no connection, connection lost.
        for code in [12002, 12007, 12029, 12030] {
            assert_eq!(classify(code), NetError::Os(code));
        }
    }

    #[test]
    fn the_user_agent_is_ours() {
        assert_eq!(
            USER_AGENT.split_once('/'),
            Some(("hushwisp", env!("CARGO_PKG_VERSION")))
        );
    }

    #[test]
    fn wide_has_no_spare_room_for_copies() {
        let text = wide(b"/ab");
        assert_eq!(text.0, [47, 97, 98, 0]);
        assert_eq!(text.0.capacity(), 4);
    }
}
