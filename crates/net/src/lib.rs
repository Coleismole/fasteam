//! HTTPS requests to Valve's sign-in service, to its two picture servers and, for updates of
//! hushwisp, to GitHub. To nothing else.
//!
//! This crate does no logging, and no error or type here can return a path: one of the paths
//! carries the account name.

mod crash;
pub mod updates;
mod winhttp;

use std::time::{Duration, Instant};

pub use crash::keep_heap_out_of_crash_reports;
use hushwisp_ipc::Secret;
use winhttp::{Connection, Request, Wiped, TIMED_OUT, WRONG_LENGTH};

/// The slowest answer that still counts: all time limits of the single steps together. Without it
/// a server that sends one byte now and then could hold a request open for hours. It ends the
/// reading of the body, at most one receive limit late. Headers that trickle in are only noticed
/// once they are complete: blocking WinHTTP has no limit for that.
const TOTAL_LIMIT: Duration = Duration::from_secs(30);

const FORM: &str = "Content-Type: application/x-www-form-urlencoded";

/// Valve's page with the installer of Steam. Only the browser of the user opens it.
pub const GET_STEAM: &str = "https://store.steampowered.com/about/";
/// Where the store shows licences, without the scheme and up to the id.
pub const LICENCES: &str = "store.steampowered.com/eula/";

/// The hosts of Valve. `updates` has its own way.
#[derive(Clone, Copy)]
pub enum Site {
    /// Sign-in requests.
    Api,
    /// Pictures of games.
    Covers,
    /// Pictures of friends.
    Avatars,
}

impl Site {
    const fn host(self) -> &'static str {
        match self {
            Site::Api => "api.steampowered.com",
            Site::Covers => "shared.steamstatic.com",
            Site::Avatars => "avatars.steamstatic.com",
        }
    }
}

/// One WinHTTP session and connection. Can move to another thread but not be shared.
pub struct Client {
    connection: Connection,
}

/// The whole answer, or none at all: never a cut one.
pub struct Reply {
    pub status: u16,
    /// Header `x-eresult`.
    pub eresult: Option<i32>,
    pub body: Secret,
}

/// Numbers only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    /// Windows or WinHTTP error code.
    Os(u32),
    /// As `Os`, but the reason is the certificate or the encryption.
    Tls(u32),
    /// The answer is longer than the caller allows.
    TooBig,
    BadPath,
}

impl Client {
    /// Contacts nobody yet.
    pub fn new(site: Site) -> Result<Client, NetError> {
        // WinHTTP may silently send a request again if a kept connection turns out to be dead.
        // A password must be sent once, so every sign-in request gets its own connection.
        let keep_alive = matches!(site, Site::Covers | Site::Avatars);
        let connection = Connection::new(site.host(), keep_alive)?;
        Ok(Client { connection })
    }

    /// `path` starts with '/' and is printable ASCII without spaces. It may include a query.
    pub fn get(&mut self, path: &Secret, max: usize) -> Result<Reply, NetError> {
        self.call("GET", path.as_bytes(), None, max)
    }

    /// `path` as for `get`. `body` is already encoded as a form.
    pub fn post_form(&mut self, path: &str, body: &Secret, max: usize) -> Result<Reply, NetError> {
        self.call("POST", path.as_bytes(), Some(body), max)
    }

    fn call(
        &mut self,
        verb: &str,
        path: &[u8],
        form: Option<&Secret>,
        max: usize,
    ) -> Result<Reply, NetError> {
        if !path_ok(path) {
            return Err(NetError::BadPath);
        }
        let deadline = Instant::now() + TOTAL_LIMIT;
        let mut request = self.connection.request(verb, path)?;
        match form {
            Some(body) => request.send(FORM, body.as_bytes())?,
            None => request.send("", &[])?,
        }
        if Instant::now() >= deadline {
            return Err(NetError::Os(TIMED_OUT));
        }
        read_reply(&mut request, max, deadline)
    }
}

fn read_reply(request: &mut Request<'_>, max: usize, deadline: Instant) -> Result<Reply, NetError> {
    let status = request.status()?;
    let eresult = request.eresult();
    let length = request.content_length();
    let body = collect(length, max, deadline, |buf| request.read(buf))?;
    Ok(Reply {
        status,
        eresult,
        body,
    })
}

/// Nothing that could end the request line or leave the host.
fn path_ok(path: &[u8]) -> bool {
    path.starts_with(b"/") && path.iter().all(u8::is_ascii_graphic)
}

/// Reads until `read` returns 0. `announced` is the length from the header, if there was one.
fn collect(
    announced: Option<usize>,
    max: usize,
    deadline: Instant,
    mut read: impl FnMut(&mut [u8]) -> Result<usize, NetError>,
) -> Result<Secret, NetError> {
    if announced.is_some_and(|length| length > max) {
        return Err(NetError::TooBig);
    }
    let mut body = Secret::with_capacity(announced.unwrap_or(0));
    let mut chunk = Wiped(vec![0u8; 8192]);
    loop {
        let got = read(&mut chunk.0)?;
        if got == 0 {
            break;
        }
        if body.as_bytes().len() + got > max {
            return Err(NetError::TooBig);
        }
        body.push(&chunk.0[..got]);
        if Instant::now() >= deadline {
            return Err(NetError::Os(TIMED_OUT));
        }
    }
    if announced.is_some_and(|length| length != body.as_bytes().len()) {
        return Err(NetError::Os(WRONG_LENGTH));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    //! Nothing here leaves this PC: every call ends before that, uses a made-up reader, or talks to
    //! a server inside the test.

    use super::*;

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    /// Hands out `body` in pieces of at most `piece` bytes.
    fn feed(body: &[u8], piece: usize) -> impl FnMut(&mut [u8]) -> Result<usize, NetError> + '_ {
        let mut rest = body;
        move |buf| {
            let n = rest.len().min(piece).min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_client_belongs_to_one_thread_at_a_time() {
        fn is_send<T: Send>() {}
        is_send::<Client>();

        // Does not compile if `Client` is `Sync`: then both impls would match.
        trait AmbiguousIfSync<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousIfSync<()> for T {}
        impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
        <Client as AmbiguousIfSync<_>>::check();
    }

    #[test]
    fn bad_paths_are_refused() {
        let mut client = Client::new(Site::Api).unwrap();
        for bad in [
            "",
            "a",
            "https://example.com/",
            " /a",
            "/a b",
            "/a\0",
            "/a\r\nHost: x",
            "/a\t",
            "/\u{e9}",
            "/\x7f",
        ] {
            let secret = Secret::from_vec(bad.as_bytes().to_vec());
            assert_eq!(client.get(&secret, 10).err(), Some(NetError::BadPath));
            let post = client.post_form(bad, &secret, 10);
            assert_eq!(post.err(), Some(NetError::BadPath));
        }
        // Not UTF-8 at all.
        let secret = Secret::from_vec(vec![b'/', 0xff]);
        assert_eq!(client.get(&secret, 10).err(), Some(NetError::BadPath));
        assert!(path_ok(b"/a/b_c-d.jpg?t=1&x=%2B~"));
    }

    #[test]
    fn the_body_arrives_whole_in_any_pieces() {
        let body: Vec<u8> = (0..20_000u32).map(|n| n as u8).collect();
        for piece in [1, 7, 8192, 20_000] {
            for announced in [None, Some(body.len())] {
                let got = collect(announced, body.len(), later(), feed(&body, piece));
                assert_eq!(got.unwrap().as_bytes(), body);
            }
        }
        let empty = collect(None, 0, later(), feed(&[], 1));
        assert_eq!(empty.unwrap().as_bytes(), b"");
    }

    #[test]
    fn a_body_above_the_limit_is_an_error_and_never_cut() {
        for piece in [1, 10, 11] {
            let got = collect(None, 10, later(), feed(&[1; 11], piece));
            assert_eq!(got.err(), Some(NetError::TooBig));
        }
        // The header is enough. Nothing is read.
        let got = collect(Some(11), 10, later(), |_| panic!("was read"));
        assert_eq!(got.err(), Some(NetError::TooBig));
    }

    #[test]
    fn a_body_of_another_length_than_announced_is_an_error() {
        for announced in [9, 11] {
            let got = collect(Some(announced), 100, later(), feed(&[1; 10], 4));
            assert_eq!(got.err(), Some(NetError::Os(WRONG_LENGTH)));
        }
    }

    #[test]
    fn an_error_or_the_time_limit_ends_the_reading() {
        let mut good = feed(&[1; 10], 4);
        let mut calls = 0;
        let got = collect(None, 100, later(), |buf| {
            calls += 1;
            if calls == 3 {
                return Err(NetError::Tls(5));
            }
            good(buf)
        });
        assert_eq!((got.err(), calls), (Some(NetError::Tls(5)), 3));

        let mut calls = 0;
        let got = collect(None, 100, Instant::now(), |_| {
            calls += 1;
            Ok(1)
        });
        assert_eq!((got.err(), calls), (Some(NetError::Os(TIMED_OUT)), 1));
    }

    /// WinHTTP by itself would wait until the whole buffer is full.
    #[test]
    fn a_body_that_trickles_in_ends_at_the_time_limit() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let header = b"HTTP/1.1 200 OK\r\nx-eresult: 1\r\nConnection: close\r\n\r\n";
            stream.write_all(header).unwrap();
            for _ in 0..80 {
                if stream.write_all(b"x").is_err() {
                    return; // the client has left
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let connection = Connection::local(port).unwrap();
        let mut request = connection.request("GET", b"/").unwrap();
        request.send("", &[]).unwrap();
        let start = Instant::now();
        let got = read_reply(&mut request, 1000, start + Duration::from_secs(1));
        assert_eq!(got.err(), Some(NetError::Os(TIMED_OUT)));
        assert!(start.elapsed() < Duration::from_secs(4), "noticed too late");
        drop(request);
        drop(connection);
        serve.join().unwrap();
    }

    #[test]
    fn errors_show_numbers_only() {
        for (error, text) in [
            (NetError::Os(12002), "Os(12002)"),
            (NetError::Tls(12175), "Tls(12175)"),
            (NetError::TooBig, "TooBig"),
            (NetError::BadPath, "BadPath"),
        ] {
            assert_eq!(format!("{error:?}"), text);
        }
        assert!(size_of::<NetError>() <= 8, "holds more than a number");
    }
}
