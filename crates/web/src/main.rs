//! `fasteam-web.exe`: will show Steam's web pages. So far it only checks its arguments.
//!
//! The host starts this process with a pipe on stdin and stdout. Nothing else may print.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::process::ExitCode;

// Nothing calls them yet. Without this cargo warns about the manifest.
use {fasteam_ipc as _, fasteam_log as _, webview2_com as _, windows as _};

const EXIT_BAD_ARGS: u8 = 2;

#[cfg_attr(test, derive(Debug, PartialEq))]
struct Args {
    instance: Option<String>,
    /// A page that is built in, instead of those of Steam.
    selftest: bool,
}

/// `None` also without `--link`: only the host can start this program.
fn parse_args(args: impl Iterator<Item = String>) -> Option<Args> {
    let mut link = false;
    let mut out = Args {
        instance: None,
        selftest: false,
    };
    for arg in args {
        match arg.split_once('=') {
            None if arg == "--link" => link = true,
            None if arg == "--selftest" => out.selftest = true,
            Some(("--instance", name)) if !name.is_empty() => out.instance = Some(name.to_owned()),
            _ => return None,
        }
    }
    (link && (out.instance.is_some() || !out.selftest)).then_some(out)
}

fn main() -> ExitCode {
    fasteam_net::keep_heap_out_of_crash_reports();
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect();
    match args.and_then(|args| parse_args(args.into_iter())) {
        Some(_) => ExitCode::SUCCESS,
        None => EXIT_BAD_ARGS.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &str) -> Option<Args> {
        parse_args(args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn arguments() {
        let args = |instance: Option<&str>, selftest| {
            Some(Args {
                instance: instance.map(str::to_owned),
                selftest,
            })
        };
        assert_eq!(parse("--link"), args(None, false));
        let mock = args(Some("mock-a1"), false);
        assert_eq!(parse("--link --instance=mock-a1"), mock);
        let test = args(Some("mock-a1"), true);
        assert_eq!(parse("--selftest --instance=mock-a1 --link"), test);
        for bad in [
            "",
            "--instance=mock-a1",
            "--selftest --instance=mock-a1",
            "--link --selftest",
            "--link --instance=",
            "--link --instance",
            "--link=1",
            "--link --selftest=1 --instance=mock-a1",
            "--link https://example.com/",
            "--Link",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
