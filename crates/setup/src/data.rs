//! The data of the user. Deleted only on request, and only what is known by name: other programs may
//! use names like `logs` or `covers`, too.

use std::io;
use std::path::Path;

use hushwisp_ipc::brand;
use hushwisp_log::{log, Os};

use crate::files;
use crate::journal::Version;
use crate::place::Place;

const FILES: [&str; 10] = [
    "session.bin",
    "session.tmp",
    "risk.bin",
    "settings.bin",
    "settings.tmp",
    "update.bin",
    "update.tmp",
    "play.bin",
    "play.tmp",
    "play.bad",
];
/// The second one is what a sign-out leaves for a moment.
const COVERS: [&str; 2] = ["covers", "covers.old"];
/// The browser part of Windows makes the content of these.
const BROWSER: [&str; 2] = ["web", "web-kept"];
const BROWSER_MARK: &str = "EBWebView";

/// `Ok(false)`: something that we do not know is left. An error: some of the data are still there, so
/// it has to be done again. The log ends here, but stays after an error.
pub fn remove(place: &Place) -> io::Result<bool> {
    match files::is_folder(&place.data)? {
        None => return Ok(true),
        Some(true) => {}
        Some(false) => return Ok(false),
    }
    if let Err(e) = remove_all_but_logs(place) {
        let code = e.raw_os_error().unwrap_or(0) as u32;
        log!(Error, "setup.data_left", code = Os(code));
        return Err(e);
    }
    hushwisp_log::close();
    unless_foreign(files::remove_known(&place.logs(), is_log))?;
    Ok(files::remove_empty(&place.data).is_ok())
}

/// Something else in the place of our data is not ours to delete and no reason to try again.
fn unless_foreign(done: io::Result<()>) -> io::Result<()> {
    use io::ErrorKind::{DirectoryNotEmpty, IsADirectory, NotADirectory};
    match done {
        Err(e) if [DirectoryNotEmpty, IsADirectory, NotADirectory].contains(&e.kind()) => Ok(()),
        other => other,
    }
}

/// Goes on after an error and returns the first one.
fn remove_all_but_logs(place: &Place) -> io::Result<()> {
    let folder = |name: &str| place.data.join(name);
    let mut result = Ok(());
    for name in FILES {
        result = result.and(unless_foreign(files::remove(&folder(name))));
    }
    for name in COVERS {
        let done = files::remove_known(&folder(name), is_cover);
        result = result.and(unless_foreign(done));
    }
    for name in BROWSER {
        result = result.and(remove_browser(&folder(name)));
    }
    result.and(remove_updates(place))
}

fn remove_browser(folder: &Path) -> io::Result<()> {
    if files::is_folder(folder)? != Some(true) {
        return Ok(());
    }
    let mark = folder.join(BROWSER_MARK);
    if files::is_folder(&mark)? != Some(true) {
        return unless_foreign(files::remove_empty(folder));
    }
    // The mark goes last. Without it a second try would take the rest for something foreign.
    let end = files::time_limit();
    let inside = files::empty_tree(&mark, None, end);
    inside.and(files::empty_tree(folder, Some(BROWSER_MARK), end))?;
    files::remove_tree(folder, end)
}

/// Setups that were loaded, each in a folder named like its version, and the result of the last one.
fn remove_updates(place: &Place) -> io::Result<()> {
    let folder = place.updates();
    if files::is_folder(&folder)? != Some(true) {
        return Ok(());
    }
    let mut result = Ok(());
    for name in files::names(&folder)? {
        if Version::parse(&name).is_some() {
            let setup = format!("{}-{name}-setup.exe", brand::PRODUCT);
            let done = files::remove_known(&folder.join(&name), |file| file == setup);
            result = result.and(unless_foreign(done));
        }
    }
    let known = [place.result(), place.result_draft()];
    let done = files::remove_known(&folder, |name| known.contains(&folder.join(name)));
    result.and(unless_foreign(done))
}

fn is_cover(name: &str) -> bool {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    name.split_once('.').is_some_and(|(key, ending)| {
        key.len() == 16 && key.bytes().all(hex) && ["jpg", "part", "404"].contains(&ending)
    })
}

fn is_log(name: &str) -> bool {
    let name = name.strip_suffix(".1").unwrap_or(name);
    ["host.log", "ui.log", "web.log", "setup.log"].contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        for good in [
            "0123456789abcdef.jpg",
            "0000000000000000.404",
            "ffffffffffffffff.part",
        ] {
            assert!(is_cover(good), "{good}");
        }
        for bad in [
            "",
            "a.jpg",
            "0123456789ABCDEF.jpg",
            "0123456789abcdef",
            "0123456789abcdef.png",
            "0123456789abcdef.jpg.jpg",
        ] {
            assert!(!is_cover(bad), "{bad}");
        }
        assert!(is_log("host.log") && is_log("setup.log.1"));
        assert!(!is_log("host.log.2") && !is_log("other.log") && !is_log("host.log.1.1"));
    }

    /// A later phase that keeps a new file must add it here.
    #[test]
    fn all_names_in_the_code_are_known() {
        let mut found = Vec::new();
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for part in ["auth", "host", "ui", "log", "web", "net"] {
            for entry in std::fs::read_dir(crates.join(part).join("src")).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|ending| ending == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap().replace('\r', "");
                    found.extend(names_in(&text));
                }
            }
        }
        for name in [
            "session.bin",
            "settings.bin",
            "web-kept",
            "covers",
            "logs",
            "ui.log",
        ] {
            assert!(
                found.iter().any(|n| n == name),
                "the search is broken: {name}"
            );
        }
        for name in found {
            let known = FILES.contains(&name.as_str())
                || COVERS.contains(&name.as_str())
                || BROWSER.contains(&name.as_str())
                || is_log(&name)
                || name == "logs"
                || name == "update";
            assert!(known, "{name} stays after uninstalling");
        }
    }

    /// Text that ends like one of our files, and constants and paths that name a folder of data.
    fn names_in(text: &str) -> Vec<String> {
        let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        let mut names = Vec::new();
        for line in code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            let folder = line.contains("FOLDER: &str") || line.contains("data_dir(");
            for (i, part) in line.split('"').enumerate() {
                let file = [".bin", ".tmp", ".log"]
                    .iter()
                    .any(|end| part.ends_with(end));
                if i % 2 == 1 && !part.contains(['{', '/', '\\', ' ']) && (folder || file) {
                    names.push(part.to_owned());
                }
            }
        }
        names
    }
}
