//! Loads new versions of hushwisp from the page of its releases. Closed off from `Client`: only GET,
//! only three paths, no header of ours, and redirects only to hosts of GitHub.
//!
//! What arrives is not trusted. `hushwisp-update` checks it.

use std::time::{Duration, Instant};

use hushwisp_ipc::{brand, Release};

use crate::winhttp::{Connection, Request, CANCELLED, REDIRECT_REFUSED, TIMED_OUT};
use crate::{collect, path_ok, NetError, TOTAL_LIMIT};

/// GitHub needs two today.
const MAX_REDIRECTS: usize = 4;
/// Without a single byte.
const SILENCE_MS: u32 = 30_000;
const LOAD_LIMIT: Duration = Duration::from_secs(30 * 60);
const PIECE: usize = 32 * 1024;
const OK: u16 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    /// `update.txt` of the newest release.
    Text,
    /// `update.txt.sig` of the newest release.
    Signature,
    Setup(Release),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    Net(NetError),
    /// HTTP status. 404: there is no such file.
    Status(u16),
}

impl From<NetError> for LoadError {
    fn from(e: NetError) -> Self {
        LoadError::Net(e)
    }
}

impl File {
    fn address(self) -> Option<Address> {
        let end = match self {
            File::Text => "latest/download/update.txt".to_owned(),
            File::Signature => "latest/download/update.txt.sig".to_owned(),
            File::Setup([a, b, c]) => {
                let version = format!("{a}.{b}.{c}");
                format!("download/v{version}/{}-{version}-setup.exe", brand::PRODUCT)
            }
        };
        Address::parse(&format!("{}{end}", brand::RELEASES))
    }
}

/// The whole file, or an error if it is longer than `max`.
pub fn fetch(file: File, max: usize) -> Result<Vec<u8>, LoadError> {
    fetch_from(file, max, &connect)
}

/// Hands the file on in pieces. `take` returns false to stop.
pub fn download(file: File, take: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), LoadError> {
    download_from(file, take, &connect, LOAD_LIMIT)
}

type Connect<'a> = &'a dyn Fn(&Address) -> Result<Connection, NetError>;

fn connect(address: &Address) -> Result<Connection, NetError> {
    Connection::new(&address.host, false)
}

fn fetch_from(file: File, max: usize, connect: Connect) -> Result<Vec<u8>, LoadError> {
    let deadline = Instant::now() + TOTAL_LIMIT;
    follow(file, connect, deadline, &mut |request| {
        let body = collect(request.content_length(), max, deadline, |buf| {
            request.read(buf)
        })?;
        Ok(body.as_bytes().to_vec())
    })
}

fn download_from(
    file: File,
    take: &mut dyn FnMut(&[u8]) -> bool,
    connect: Connect,
    limit: Duration,
) -> Result<(), LoadError> {
    let deadline = Instant::now() + limit;
    follow(file, connect, deadline, &mut |request| {
        let mut piece = vec![0; PIECE];
        loop {
            let got = request.read(&mut piece)?;
            if got == 0 {
                return Ok(());
            }
            if !take(&piece[..got]) {
                return Err(NetError::Os(CANCELLED));
            }
            if Instant::now() >= deadline {
                return Err(NetError::Os(TIMED_OUT));
            }
        }
    })
}

/// Goes to where the file really is, and reads it there.
fn follow<T>(
    file: File,
    connect: Connect,
    deadline: Instant,
    read: &mut dyn FnMut(&mut Request) -> Result<T, NetError>,
) -> Result<T, LoadError> {
    let refused = || NetError::Os(REDIRECT_REFUSED);
    let mut address = file.address().ok_or(NetError::BadPath)?;
    for _ in 0..=MAX_REDIRECTS {
        let connection = connect(&address)?;
        let mut request = connection.request("GET", address.path.as_bytes())?;
        request.wait_for_data(SILENCE_MS)?;
        request.send("", &[])?;
        if Instant::now() >= deadline {
            return Err(NetError::Os(TIMED_OUT).into());
        }
        match request.status()? {
            OK => return Ok(read(&mut request)?),
            301 | 302 | 303 | 307 | 308 => {
                let to = request.location().ok_or_else(refused)?;
                address = address.redirect(&to).ok_or_else(refused)?;
            }
            status => return Err(LoadError::Status(status)),
        }
    }
    Err(refused().into())
}

/// Always `https` on the usual port. No `Debug`: one from a redirect holds a key.
struct Address {
    host: String,
    path: String,
}

impl Address {
    fn parse(text: &str) -> Option<Self> {
        let (scheme, rest) = text.split_once("://")?;
        let (host, path) = rest.split_at(rest.find('/')?);
        let host = host.to_ascii_lowercase();
        // A user name or a port has a character that no host has.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
        let good = scheme.eq_ignore_ascii_case("https")
            && host.bytes().all(plain)
            && is_github(&host)
            && path_ok(path.as_bytes())
            && !path.contains('#');
        good.then(|| Self {
            host,
            path: path.to_owned(),
        })
    }

    fn redirect(&self, to: &str) -> Option<Self> {
        // On the same host. Two slashes would name another one.
        if to.starts_with('/') && !to.starts_with("//") {
            return Self::parse(&format!("https://{}{to}", self.host));
        }
        Self::parse(to)
    }
}

/// The first host sends us on to another one, and GitHub may rename that.
fn is_github(host: &str) -> bool {
    let sub = host.strip_suffix(".githubusercontent.com");
    host == "github.com" || sub.is_some_and(|name| !name.is_empty() && !name.starts_with('.'))
}

#[cfg(test)]
mod tests {
    //! Nothing here leaves this PC: every host is a server inside the test.

    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    /// Answers the requests one after the other, and returns what each one asked for.
    fn with_server<T>(
        answers: &[Vec<u8>],
        ask: impl FnOnce(Connect) -> T,
    ) -> (T, Vec<(String, String)>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let hosts = Mutex::new(Vec::new());
        let connect = |address: &Address| {
            hosts.lock().unwrap().push(address.host.clone());
            Connection::local(port)
        };
        std::thread::scope(|scope| {
            let serve = scope.spawn(|| {
                let mut asked = Vec::new();
                for answer in answers {
                    let (mut stream, _) = server.accept().unwrap();
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        let mut byte = [0];
                        if stream.read_exact(&mut byte).is_err() {
                            return asked;
                        }
                        request.push(byte[0]);
                    }
                    asked.push(String::from_utf8(request).unwrap());
                    let _ = stream.write_all(answer);
                }
                asked
            });
            let result = ask(&connect);
            // If fewer requests came than answers were ready, this ends the wait.
            let mut asked = Vec::new();
            for _ in 0..answers.len() {
                if serve.is_finished() {
                    break;
                }
                let _ = std::net::TcpStream::connect(("127.0.0.1", port));
                std::thread::sleep(Duration::from_millis(20));
            }
            asked.extend(serve.join().unwrap());
            let hosts = hosts.lock().unwrap().clone();
            (result, hosts.into_iter().zip(asked).collect())
        })
    }

    fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out =
            format!("HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n").into_bytes();
        out.extend(body);
        out
    }

    fn to(address: &str) -> Vec<u8> {
        answer("302 Found", &format!("Location: {address}\r\n"), b"")
    }

    fn good(body: &[u8]) -> Vec<u8> {
        let length = format!("Content-Length: {}\r\n", body.len());
        answer("200 OK", &length, body)
    }

    const REFUSED: LoadError = LoadError::Net(NetError::Os(REDIRECT_REFUSED));

    #[test]
    fn the_three_paths() {
        let path = |file: File| {
            let address = file.address().unwrap();
            format!("{} {}", address.host, address.path)
        };
        let base = "github.com /Coleismole/hushwisp/releases";
        let latest = format!("{base}/latest/download/update.txt");
        assert_eq!(path(File::Text), latest);
        assert_eq!(path(File::Signature), format!("{latest}.sig"));
        assert_eq!(
            path(File::Setup([0, 6, 1])),
            format!("{base}/download/v0.6.1/hushwisp-0.6.1-setup.exe")
        );
    }

    #[test]
    fn redirects_of_github_are_followed() {
        let answers = [
            to("https://github.com/a/b?c=%2F"),
            to("/d"),
            to("HTTPS://Release-Assets.githubusercontent.com/e?sig=1&x=2"),
            good(b"text"),
        ];
        let (got, asked) = with_server(&answers, |c| fetch_from(File::Text, 10, c));
        assert_eq!(got.unwrap(), b"text");
        let hosts: Vec<_> = asked.iter().map(|(host, _)| host.as_str()).collect();
        let assets = "release-assets.githubusercontent.com";
        assert_eq!(hosts, ["github.com", "github.com", "github.com", assets]);
        assert!(asked[3].1.starts_with("GET /e?sig=1&x=2 HTTP/1.1\r\n"));
        for (_, request) in &asked {
            let request = request.to_lowercase();
            assert!(request.contains("user-agent: hushwisp/"));
            for header in ["cookie", "authorization", "referer"] {
                assert!(!request.contains(header), "{request}");
            }
        }
    }

    #[test]
    fn other_redirects_are_refused() {
        for bad in [
            "http://github.com/a",
            "https://example.org/a",
            "https://github.com.example.org/a",
            "https://xgithubusercontent.com/a",
            "https://.githubusercontent.com/a",
            "https://githubusercontent.com/a",
            "https://github.com:8443/a",
            "https://github.com:443/a",
            "https://user@github.com/a",
            "https://github.com@example.org/a",
            "https://github.com\\example.org/a",
            "https://github.com",
            "//example.org/a",
            "a",
            "file:///C:/a",
        ] {
            let (got, asked) = with_server(&[to(bad)], |c| fetch_from(File::Text, 10, c));
            assert_eq!((got, asked.len()), (Err(REFUSED), 1), "{bad}");
        }
        let (got, _) = with_server(&[answer("302 Found", "", b"")], |c| {
            fetch_from(File::Text, 10, c)
        });
        assert_eq!(got, Err(REFUSED), "no address");
    }

    #[test]
    fn four_redirects_are_enough() {
        let hop = || to("https://github.com/a");
        let (got, _) = with_server(&[hop(), hop(), hop(), hop(), good(b"x")], |c| {
            fetch_from(File::Text, 10, c)
        });
        assert_eq!(got.unwrap(), b"x");
        let (got, asked) = with_server(&[hop(), hop(), hop(), hop(), hop(), good(b"x")], |c| {
            fetch_from(File::Text, 10, c)
        });
        assert_eq!((got, asked.len()), (Err(REFUSED), 5));
    }

    #[test]
    fn a_server_that_sends_too_much_too_little_or_nothing() {
        let ask = |answer: Vec<u8>| with_server(&[answer], |c| fetch_from(File::Text, 4, c)).0;
        assert_eq!(ask(good(b"four")).unwrap(), b"four");
        let too_big = Err(LoadError::Net(NetError::TooBig));
        assert_eq!(ask(good(b"fives")), too_big);
        assert_eq!(ask(answer("200 OK", "", b"fives")), too_big);
        let short = answer("200 OK", "Content-Length: 4\r\n", b"th");
        assert!(matches!(ask(short), Err(LoadError::Net(NetError::Os(_)))));
        assert!(matches!(
            ask(Vec::new()),
            Err(LoadError::Net(NetError::Os(_)))
        ));
        let missing = answer("404 Not Found", "Content-Length: 1\r\n", b"x");
        assert_eq!(ask(missing), Err(LoadError::Status(404)));
    }

    #[test]
    fn a_download_comes_in_pieces_and_can_be_stopped() {
        let body: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
        let file = File::Setup([0, 6, 0]);
        let load = |stop_at: usize, limit: Duration| {
            let mut got: Vec<u8> = Vec::new();
            let (end, _) = with_server(&[good(&body)], |c| {
                let mut take = |piece: &[u8]| {
                    got.extend(piece);
                    got.len() < stop_at
                };
                download_from(file, &mut take, c, limit)
            });
            (end, got)
        };
        let (end, got) = load(usize::MAX, LOAD_LIMIT);
        assert!(end.is_ok() && got == body);
        let (end, got) = load(1000, LOAD_LIMIT);
        assert_eq!(end, Err(LoadError::Net(NetError::Os(CANCELLED))));
        assert!(got.len() < 1000 + PIECE);
        let (end, _) = load(usize::MAX, Duration::ZERO);
        assert_eq!(end, Err(LoadError::Net(NetError::Os(TIMED_OUT))));
    }
}
