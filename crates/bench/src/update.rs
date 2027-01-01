//! The scenario `upd-after` of SPEC 12.4 (Phase 6): the mock host looks for an update, loads a part
//! of it, and is stopped. The keys of the window do what a user would do.

use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use hushwisp_ipc::brand;

use crate::budgets::MB;
use crate::host::{wait_for, Host, Tab, ENTER, TAB};
use crate::sample::Reading;

/// Text, signature and key of the test of `hushwisp-update` with a file of the real `ssh-keygen`. The
/// secret key was deleted right after signing. The hash in it fits no file, which nobody sees,
/// because the loading never gets to its end. Our own version must stay below this one.
const TEXT: &str = "hushwisp-update 1
version 0.6.0
date 2027-02-01
commit 0123456789abcdef0123456789abcdef01234567
file hushwisp-0.6.0-setup.exe
size 13631488
sha256 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
end
";
const SIGNATURE: &str = "-----BEGIN SSH SIGNATURE-----
U1NIU0lHAAAAAQAAAGgAAAATZWNkc2Etc2hhMi1uaXN0cDI1NgAAAAhuaXN0cDI1NgAAAE
EEfMeD+qaK+2CjJG7SkOWl4JCwo+qhAoOuZ/DmtZr6isSSLh8iWsWxgWVKIedHmxtUDqpi
8Pfmjat7zMxxcRunSgAAAA5mYXN0ZWFtLXVwZGF0ZQAAAAAAAAAGc2hhNTEyAAAAYwAAAB
NlY2RzYS1zaGEyLW5pc3RwMjU2AAAASAAAACAsnzRmphM/ZOmx2SEX7Hhq+Tq9ycQZ1Ofa
RZcEwoRTeAAAACATIosk3dhvm/UQTD4nauCmffSmpSwlc9WbFf7tIK3zPQ==
-----END SSH SIGNATURE-----
";
const KEY: &str = "7cc783faa68afb60a3246ed290e5a5e090b0a3eaa10283ae67f0e6b59afa8ac4922e1f225ac5b181654a21e7479b1b540eaa62f0f7e68dab7bcccc71711ba74a";
const SETUP: &str = "hushwisp-0.6.0-setup.exe";
const SETUP_BYTES: u64 = 13_631_488;
/// For each piece of 64 KB, so that the loading takes 20 s.
const PIECE_MS: u32 = 100;

/// From the start of the tab Settings to the first button of the line about the update, and from
/// Cancel in the question to Update. A test of the window presses the same keys.
const TO_LINE: usize = 6;
/// The window ignores what is pressed right after something has moved.
const PAUSE: Duration = Duration::from_secs(1);
const LIMIT: Duration = Duration::from_secs(10);
/// How long the loading is watched.
const WATCHED: Duration = Duration::from_secs(5);

/// Puts an update where the mock looks for it. Returns what its settings need.
pub fn publish(folder: &Path) -> Result<String, String> {
    let path = folder.to_str().filter(|path| !path.contains([',', '"']));
    let path = path.ok_or("the folder for the made-up update has a name that no mock can take")?;
    let write = || -> io::Result<()> {
        fs::create_dir_all(folder)?;
        fs::write(folder.join("update.txt"), TEXT)?;
        fs::write(folder.join("update.txt.sig"), SIGNATURE)?;
        fs::File::create(folder.join(SETUP))?.set_len(SETUP_BYTES)
    };
    write().map_err(|e| format!("cannot make the update: {e}"))?;
    Ok(format!(
        ",update={path},update_key={KEY},update_ms={PIECE_MS}"
    ))
}

/// Looks, loads for some seconds and cancels. Returns by how many MB the host grew meanwhile.
/// `data` is the folder of the mock.
pub fn look_and_cancel(host: &Host, data: &Path) -> Result<f64, String> {
    let private = || -> Result<f64, String> {
        let reading = Reading::take()?;
        let process = reading.by_pid(host.pid()).ok_or("the host ended")?;
        Ok(process.private_bytes as f64 / MB)
    };
    let before = private()?;
    let log = data.join("logs").join("host.log");
    // Nothing else tells from outside what the host does. These lines hold no more than that.
    let times = |state: &str| {
        let log = fs::read_to_string(&log).unwrap_or_default();
        let line = format!(" update.state state={state} ");
        log.lines().filter(|found| found.contains(&line)).count()
    };
    let wait = |state: &str, count: usize| {
        let missing = format!("the update did not get to the state {state}");
        wait_for(LIMIT, || (times(state) >= count).then_some(())).ok_or(missing)
    };
    let press = |tabs: usize| -> Result<(), String> {
        std::thread::sleep(PAUSE);
        for _ in 0..tabs {
            host.press(&[TAB])?;
        }
        host.press(&[ENTER])
    };
    host.open_tab(Tab::About)?;
    press(1)?;
    wait("found", 1)?;
    host.open_tab(Tab::Settings)?;
    press(TO_LINE)?;
    press(TO_LINE)?;
    wait("loading", 1)?;
    let end = Instant::now() + WATCHED;
    let mut most = before;
    while Instant::now() < end {
        most = most.max(private()?);
        std::thread::sleep(Duration::from_millis(100));
    }
    host.open_tab(Tab::About)?;
    host.open_tab(Tab::Settings)?;
    press(TO_LINE)?;
    wait("found", 2)?;
    let left = data.join("pc").join(brand::DATA_FOLDER).join("update");
    let clean = || match fs::read_dir(&left) {
        Ok(mut entries) => entries.next().is_none().then_some(()),
        Err(_) => Some(()),
    };
    wait_for(LIMIT, clean).ok_or("the part that was loaded is still there")?;
    Ok(most - before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_version_is_still_below() {
        let minor = |text: &str| text.split('.').nth(1).and_then(|n| n.parse::<u16>().ok());
        let own = env!("CARGO_PKG_VERSION");
        assert!(own.starts_with("0.") && minor(own) < minor("0.6.0"));
    }

    #[test]
    fn it_is_the_golden_file_of_the_other_crate() {
        // Git may have changed the line ends.
        let golden = include_str!("../../update/tests/check.rs").replace("\r\n", "\n");
        assert!(golden.contains(TEXT) && golden.contains(SIGNATURE));
    }
}
