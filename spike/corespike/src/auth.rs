//! QR sign-in against Steam's own authentication service, as platform type "SteamClient".
//! The account owner approves it on their phone. There is deliberately no other way to sign in:
//! this program never reads a sign-in that the stock client saved.
//! Secrets are held in `Token`, which has no Debug/Display. Our buffers are wiped after use on a
//! best-effort basis; copies inside WinHTTP and Valve's core are outside our control.
use std::time::Duration;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::*;

pub struct Token {
    pub refresh: Vec<u8>, // NUL-terminated for the core
    pub account: Vec<u8>, // NUL-terminated for the core
    pub steam_id: u64,
}
impl Drop for Token {
    fn drop(&mut self) {
        wipe(&mut self.refresh);
        wipe(&mut self.account);
        self.steam_id = 0;
    }
}

/// Bytes that are wiped when dropped.
struct Secret(Vec<u8>);
impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(b: &mut [u8]) {
    for x in b {
        unsafe { std::ptr::write_volatile(x, 0) }
    }
}

/// DPAPI, bound to this Windows user. `seal` = true encrypts, false decrypts.
fn dpapi(mut data: Vec<u8>, seal: bool) -> Result<Vec<u8>, String> {
    let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() };
    let mut o = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let null = std::ptr::null_mut();
    let ok = unsafe {
        if seal {
            CryptProtectData(&i, std::ptr::null(), std::ptr::null(), null, std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        } else {
            CryptUnprotectData(&i, null.cast(), std::ptr::null(), null, std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut o)
        }
    };
    wipe(&mut data);
    if ok == 0 {
        return Err(format!("DPAPI error {}", unsafe { GetLastError() }));
    }
    unsafe {
        let s = std::slice::from_raw_parts_mut(o.pbData, o.cbData as usize);
        let v = s.to_vec();
        wipe(s);
        windows_sys::Win32::Foundation::LocalFree(o.pbData.cast());
        Ok(v)
    }
}

fn session_file() -> Result<std::path::PathBuf, String> {
    let d = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("no LOCALAPPDATA")?).join("fasteam-spike");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d.join("session.bin"))
}

impl Token {
    fn pack(&self) -> Vec<u8> {
        let mut v = self.steam_id.to_le_bytes().to_vec();
        v.extend_from_slice(&(self.account.len() as u32).to_le_bytes());
        v.extend_from_slice(&self.account);
        v.extend_from_slice(&self.refresh);
        v
    }
    fn unpack(v: &[u8]) -> Option<Self> {
        let n = u32::from_le_bytes(v.get(8..12)?.try_into().ok()?) as usize;
        let account = v.get(12..12usize.checked_add(n)?)?.to_vec();
        let refresh = v.get(12 + n..)?.to_vec();
        let ok = account.last() == Some(&0) && refresh.last() == Some(&0);
        ok.then_some(Self { refresh, account, steam_id: u64::from_le_bytes(v[..8].try_into().ok()?) })
    }
    /// Keep our own sign-in, encrypted for this Windows user.
    pub fn save(&self) -> Result<(), String> {
        std::fs::write(session_file()?, dpapi(self.pack(), true)?).map_err(|e| e.to_string())
    }
    /// The sign-in *we* saved earlier. Never the stock client's.
    pub fn load() -> Result<Self, String> {
        let mut v = dpapi(std::fs::read(session_file()?).map_err(|_| "no saved fasteam sign-in")?, false)?;
        let t = Self::unpack(&v).ok_or("saved sign-in is damaged");
        wipe(&mut v);
        Ok(t?)
    }
}
pub fn forget() -> Result<(), String> {
    std::fs::remove_file(session_file()?).map_err(|e| e.to_string())
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}
fn put_int(out: &mut Vec<u8>, f: u64, v: u64) {
    varint(out, f << 3);
    varint(out, v);
}
fn put_bytes(out: &mut Vec<u8>, f: u64, v: &[u8]) {
    varint(out, f << 3 | 2);
    varint(out, v.len() as u64);
    out.extend_from_slice(v);
}

enum Field<'a> {
    Int(u64),
    F32(f32),
    Bytes(&'a [u8]),
}

fn take_varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for s in (0..64).step_by(7) {
        let (&c, rest) = b.split_first()?;
        *b = rest;
        v |= ((c & 0x7F) as u64) << s;
        if c & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if n > b.len() {
        return None;
    }
    let (h, t) = b.split_at(n);
    *b = t;
    Some(h)
}
fn parse(mut b: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut out = vec![];
    while !b.is_empty() {
        let key = take_varint(&mut b)?;
        let f = match key & 7 {
            0 => Field::Int(take_varint(&mut b)?),
            1 => Field::Int(u64::from_le_bytes(take(&mut b, 8)?.try_into().ok()?)),
            2 => {
                let n = take_varint(&mut b)? as usize;
                Field::Bytes(take(&mut b, n)?)
            }
            5 => Field::F32(f32::from_le_bytes(take(&mut b, 4)?.try_into().ok()?)),
            _ => return None,
        };
        out.push((key >> 3, f));
    }
    Some(out)
}

fn b64(d: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in d.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(v >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}
fn unb64url(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// POST one protobuf request to the public Steam Web API over TLS (WinHTTP validates the certificate).
/// Errors carry the method name and status only, never request or response content.
fn call(method: &str, msg: &[u8]) -> Result<Secret, String> {
    let mut body = Secret(b"input_protobuf_encoded=".to_vec());
    for c in Secret(b64(msg).into_bytes()).0.iter() {
        match c {
            b'+' => body.0.extend_from_slice(b"%2B"),
            b'/' => body.0.extend_from_slice(b"%2F"),
            b'=' => body.0.extend_from_slice(b"%3D"),
            c => body.0.push(*c),
        }
    }
    let body = &mut body.0;
    unsafe {
        let s = WinHttpOpen(w("Mozilla/5.0").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
        let c = WinHttpConnect(s, w("api.steampowered.com").as_ptr(), 443, 0);
        let path = w(&format!("/IAuthenticationService/{method}/v1/"));
        let r = WinHttpOpenRequest(c, w("POST").as_ptr(), path.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        let close = || {
            for h in [r, c, s] {
                if !h.is_null() {
                    WinHttpCloseHandle(h);
                }
            }
        };
        let hdr = w("Content-Type: application/x-www-form-urlencoded");
        let sent = !r.is_null()
            && WinHttpSendRequest(r, hdr.as_ptr(), u32::MAX, body.as_mut_ptr().cast(), body.len() as u32, body.len() as u32, 0) != 0
            && WinHttpReceiveResponse(r, std::ptr::null_mut()) != 0;
        if !sent {
            let e = format!("{method}: network error {}", GetLastError());
            close();
            return Err(e);
        }
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut code as *mut u32).cast(), &mut n, std::ptr::null_mut());
        let (mut er, mut n) = ([0u16; 16], 32u32);
        let have = WinHttpQueryHeaders(r, WINHTTP_QUERY_CUSTOM, w("x-eresult").as_ptr(), er.as_mut_ptr().cast(), &mut n, std::ptr::null_mut()) != 0;
        let eresult = if have { String::from_utf16_lossy(&er[..n as usize / 2]) } else { "?".into() };
        // Sized up front so that growing never leaves an unwiped copy behind.
        let mut out = Secret(Vec::with_capacity(65536));
        let mut buf = [0u8; 4096];
        loop {
            let mut got = 0u32;
            if WinHttpReadData(r, buf.as_mut_ptr().cast(), 4096, &mut got) == 0 || got == 0 || out.0.len() + got as usize > 65536 {
                break;
            }
            out.0.extend_from_slice(&buf[..got as usize]);
        }
        wipe(&mut buf);
        close();
        if code != 200 || eresult != "1" {
            return Err(format!("{method}: HTTP {code}, eresult {eresult}"));
        }
        Ok(out)
    }
}

struct Session {
    client_id: u64,
    request_id: Vec<u8>,
    interval: f32,
    url: String,
}

fn begin() -> Result<Session, String> {
    let mut dev = vec![];
    put_bytes(&mut dev, 1, b"fasteam (spike)");
    put_int(&mut dev, 2, 1); // k_EAuthTokenPlatformType_SteamClient
    put_int(&mut dev, 3, 20); // EOSType: Windows 11
    let mut req = vec![];
    put_bytes(&mut req, 1, b"fasteam (spike)");
    put_int(&mut req, 2, 1);
    put_bytes(&mut req, 3, &dev);
    let r = call("BeginAuthSessionViaQR", &req)?;
    let mut s = Session { client_id: 0, request_id: vec![], interval: 5.0, url: String::new() };
    for f in parse(&r.0).ok_or("BeginAuthSessionViaQR: malformed response")? {
        match f {
            (1, Field::Int(v)) => s.client_id = v,
            (2, Field::Bytes(b)) => s.url = String::from_utf8_lossy(b).into(),
            (3, Field::Bytes(b)) => s.request_id = b.to_vec(),
            (4, Field::F32(v)) => s.interval = v.clamp(1.0, 30.0),
            _ => {}
        }
    }
    let ok = s.url.starts_with("https://s.team/q/") && !s.request_id.is_empty();
    ok.then_some(s).ok_or("no QR challenge in the response".into())
}

fn show(url: &str) -> Result<(), String> {
    let q = qrcode::QrCode::new(url).map_err(|e| e.to_string())?;
    let (n, c) = (q.width() as i32, q.to_colors());
    let dark = |x: i32, y: i32| x >= 0 && y >= 0 && x < n && y < n && c[(y * n + x) as usize] == qrcode::Color::Dark;
    println!("\nScan with the Steam mobile app (Steam Guard, then the QR scanner):\n");
    for y in (-2..n + 2).step_by(2) {
        let row: String = (-2..n + 2)
            .map(|x| match (dark(x, y), dark(x, y + 1)) {
                (false, false) => '\u{2588}',
                (false, true) => '\u{2580}',
                (true, false) => '\u{2584}',
                _ => ' ',
            })
            .collect();
        println!("  \x1b[97;40m{row}\x1b[0m");
    }
    Ok(())
}

enum Poll {
    Token(Token),
    NewCode(u64, String),
    Pending,
}

fn poll(s: &Session) -> Result<Poll, String> {
    let mut req = vec![];
    put_int(&mut req, 1, s.client_id);
    put_bytes(&mut req, 2, &s.request_id);
    let r = call("PollAuthSessionStatus", &req)?;
    let (mut id, mut url) = (0, String::new());
    let with_nul = |b: &[u8]| {
        let mut v = Vec::with_capacity(b.len() + 1);
        v.extend_from_slice(b);
        v.push(0);
        v
    };
    let mut t = Token { refresh: vec![], account: vec![], steam_id: 0 };
    for f in parse(&r.0).ok_or("PollAuthSessionStatus: malformed response")? {
        match f {
            (1, Field::Int(v)) => id = v,
            (2, Field::Bytes(b)) => url = String::from_utf8_lossy(b).into(),
            (3, Field::Bytes(b)) => t.refresh = with_nul(b),
            (6, Field::Bytes(b)) => t.account = with_nul(b),
            _ => {}
        }
    }
    if t.refresh.len() > 1 && t.account.len() > 1 {
        t.steam_id = subject(&t.refresh[..t.refresh.len() - 1]).ok_or("sign-in token has no SteamID")?;
        return Ok(Poll::Token(t));
    }
    Ok(if id != 0 { Poll::NewCode(id, url) } else { Poll::Pending })
}

/// The SteamID is the JWT's `sub` claim.
fn subject(jwt: &[u8]) -> Option<u64> {
    let payload = Secret(unb64url(std::str::from_utf8(jwt).ok()?.split('.').nth(1)?)?);
    std::str::from_utf8(&payload.0).ok()?.split("\"sub\"").nth(1)?.split('"').nth(1)?.parse().ok()
}

/// Show a QR code and wait until the account owner approves it on their phone.
/// `tick` keeps Valve's core running meanwhile and returns false to cancel.
pub fn qr_login(mut tick: impl FnMut() -> bool) -> Result<Token, String> {
    let mut s = begin()?;
    show(&s.url)?;
    for _ in 0..120 {
        let next = std::time::Instant::now() + Duration::from_secs_f32(s.interval);
        while std::time::Instant::now() < next {
            if !tick() {
                return Err("QR sign-in cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match poll(&s) {
            Err(e) => println!("{e}; retrying"),
            Ok(Poll::Token(t)) => return Ok(t),
            Ok(Poll::NewCode(id, url)) => {
                s.client_id = id;
                if !url.is_empty() {
                    s.url = url;
                    show(&s.url)?;
                }
            }
            Ok(Poll::Pending) => {}
        }
    }
    Err("QR sign-in timed out".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for n in 0..70usize {
            let d: Vec<u8> = (0..n).map(|i| (i * 37 + n) as u8).collect();
            assert_eq!(unb64url(&b64(&d)).unwrap(), d);
        }
    }

    #[test]
    fn protobuf_round_trip_and_truncation() {
        let mut m = vec![];
        put_int(&mut m, 1, 1 << 60);
        put_bytes(&mut m, 2, b"abc");
        let f = parse(&m).unwrap();
        assert!(matches!(f[0], (1, Field::Int(v)) if v == 1 << 60));
        assert!(matches!(f[1], (2, Field::Bytes(b"abc"))));
        for cut in 1..5 {
            assert!(parse(&m[..m.len() - cut]).is_none());
        }
    }

    #[test]
    fn saved_session_is_encrypted_and_round_trips() {
        let t = Token { refresh: b"fake-refresh-value\0".to_vec(), account: b"someone\0".to_vec(), steam_id: 42 };
        let sealed = dpapi(t.pack(), true).unwrap();
        assert!(!sealed.windows(12).any(|w| w == b"fake-refresh"));
        let u = Token::unpack(&dpapi(sealed.clone(), false).unwrap()).unwrap();
        assert!(u.refresh == t.refresh && u.account == t.account && u.steam_id == 42);
        let mut bad = sealed;
        let n = bad.len() / 2;
        bad[n] ^= 1;
        assert!(dpapi(bad, false).is_err());
        assert!(Token::unpack(&[1, 2, 3]).is_none());
    }

    #[test]
    fn steam_id_comes_from_the_subject_claim() {
        let jwt = format!("h.{}.s", b64(br#"{"iss":"steam","sub":"76561190000000000","aud":["client"]}"#).trim_end_matches('='));
        assert_eq!(subject(jwt.as_bytes()), Some(76561190000000000));
        assert_eq!(subject(b"not a token"), None);
    }
}
