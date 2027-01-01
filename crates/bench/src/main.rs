//! The benchmark gate of SPEC 9 (Phase 1), 10 (Phase 2), 11 (Phase 3), 12 (Phase 4) and
//! 12.4 (Phase 6). Exit codes: 0 pass, 1 over budget or a broken `pe` rule, 2 invalid measurement or wrong use.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod budgets;
mod covers;
mod effect;
mod host;
mod pe;
mod sample;
mod scenario;
mod update;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use budgets::{CoreKind, Metric};
use effect::Measured;
use scenario::{Options, Outcome, Report};

const USAGE: &str = "\
hushwisp-bench run --dir <folder> --core mock|real [--signed-in | --friends] [--announced]
                  [--mock-extra <k=v,..>]
                  [--expect-fail private|commit|cpu|wakes] [--json <file>]
hushwisp-bench window-effect --dir <folder> [--json <file>]   (starts Valve's core)
hushwisp-bench no-steam --dir <folder>
hushwisp-bench pe <exe>...";

enum Command {
    Run {
        options: Options,
        json: Option<PathBuf>,
    },
    WindowEffect {
        dir: PathBuf,
        json: Option<PathBuf>,
    },
    NoSteam {
        dir: PathBuf,
    },
    Pe(Vec<PathBuf>),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match parse(&args) {
        None => Err(USAGE.to_owned()),
        Some(Command::Run { options, json }) => run(&options, json.as_deref()),
        Some(Command::WindowEffect { dir, json }) => window_effect(&dir, json.as_deref()),
        Some(Command::NoSteam { dir }) => scenario::no_steam(&dir).map(|park| {
            println!("no-steam: parked with {} and quit as expected", park.code());
            true
        }),
        Some(Command::Pe(files)) => check_files(&files),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(why) => {
            eprintln!("{why}");
            ExitCode::from(2)
        }
    }
}

fn parse(args: &[String]) -> Option<Command> {
    let (command, rest) = args.split_first()?;
    if command == "pe" {
        let files = rest.iter().map(PathBuf::from).collect();
        return (!rest.is_empty()).then_some(Command::Pe(files));
    }
    let (mut dir, mut core, mut mock_extra, mut expect_fail, mut json) =
        (None, None, None, None, None);
    let mut rest = rest.to_vec();
    let count = rest.len();
    let mut take = |flag: &str| {
        let before = rest.len();
        rest.retain(|arg| arg != flag);
        rest.len() < before
    };
    let (signed_in, friends) = (take("--signed-in"), take("--friends"));
    let announced = take("--announced");
    let (pairs, odd) = rest.as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    for [option, value] in pairs {
        match option.as_str() {
            "--dir" => dir = Some(PathBuf::from(value)),
            "--core" if value == "mock" => core = Some(CoreKind::Mock),
            "--core" if value == "real" => core = Some(CoreKind::Real),
            // It becomes part of a command line, so nothing that would need quoting.
            "--mock-extra" if !value.contains([' ', '"', '\t']) => mock_extra = Some(value.clone()),
            "--expect-fail" => expect_fail = Some(Metric::from_name(value)?),
            "--json" => json = Some(PathBuf::from(value)),
            _ => return None,
        }
    }
    let dir = dir?;
    match command.as_str() {
        "run" => {
            let core = core?;
            // Both options belong to the mock only.
            if core == CoreKind::Real && (mock_extra.is_some() || expect_fail.is_some()) {
                return None;
            }
            // The friends of the mock are made up. Announcing needs somebody who is signed in.
            if friends && (signed_in || core == CoreKind::Real)
                || announced && !(signed_in && core == CoreKind::Real)
            {
                return None;
            }
            let options = Options {
                dir,
                core,
                signed_in,
                friends,
                announced,
                mock_extra,
                expect_fail,
            };
            Some(Command::Run { options, json })
        }
        // It has no `--core`, because it only makes sense with the real one.
        "window-effect" if core.is_none() && rest.len() == count && mock_extra.is_none() => {
            expect_fail
                .is_none()
                .then_some(Command::WindowEffect { dir, json })
        }
        "no-steam" if count == 2 => Some(Command::NoSteam { dir }),
        _ => None,
    }
}

fn run(options: &Options, json: Option<&Path>) -> Result<bool, String> {
    let report = scenario::run(options)?;
    print!("{}", to_table(options.core, &report));
    write_json(json, || to_json(options.core, &report))?;
    let failed: Vec<Metric> = report
        .outcomes
        .iter()
        .flat_map(|o| o.failed.iter().copied())
        .collect();
    Ok(match options.expect_fail {
        None => failed.is_empty(),
        Some(metric) => {
            let seen = failed.contains(&metric);
            let verdict = if seen { "was caught" } else { "was NOT caught" };
            println!("expected failure of {}: {verdict}", metric.name());
            seen
        }
    })
}

fn write_json(path: Option<&Path>, text: impl Fn() -> String) -> Result<(), String> {
    let written = path.map_or(Ok(()), |path| std::fs::write(path, text()));
    written.map_err(|e| format!("cannot write the JSON file: {e}"))
}

fn window_effect(dir: &Path, json: Option<&Path>) -> Result<bool, String> {
    let phases = effect::run(dir)?;
    print!("{}", effect_table(&phases));
    write_json(json, || effect_json(&phases))?;
    Ok(true)
}

fn check_files(files: &[PathBuf]) -> Result<bool, String> {
    let root = std::env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
    let system32 = PathBuf::from(root).join("System32");
    let mut good = true;
    for file in files {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let program = pe::Program::of(&name).ok_or(format!("{name} is none of our programs"))?;
        let bytes = std::fs::read(file).map_err(|e| format!("cannot read {name}: {e}"))?;
        let broken = pe::check(&bytes, program, &|dll| system32.join(dll).is_file());
        good &= broken.is_empty();
        println!("{name}: {}", if broken.is_empty() { "ok" } else { "FAIL" });
        for line in broken {
            println!("  {line}");
        }
    }
    Ok(good)
}

fn to_table(core: CoreKind, report: &Report) -> String {
    let mut out = match core {
        CoreKind::Mock => "Mock core: our own overhead only, without Valve's code\n".to_owned(),
        CoreKind::Real => "Real core\n".to_owned(),
    };
    out += "scenario        private MB  commit MB  CPU %   wakes/s loop  switches/s ours  all threads  failed\n";
    for o in &report.outcomes {
        let t = &o.totals;
        out += &format!(
            "{:<15} {:>10.2} {:>10.2} {:>6.3} {:>14.2} {:>16.2} {:>12.2}  {}\n",
            o.scenario.name(),
            t.private_mb,
            t.commit_mb,
            t.cpu_pct_cycles,
            t.wakes_loop,
            t.wakes_threads,
            t.switches_all,
            failed_names(o).join(" "),
        );
    }
    for scenario in &report.not_measured {
        let why = "NOT MEASURED, this PC has no WebView2 runtime";
        out += &format!("{}: {why}\n", scenario.name());
    }
    for o in &report.outcomes {
        if let Some(mb) = o.loading_mb {
            out += &format!(
                "{}: the host had {mb:.2} MB more while it was loading (max {})\n",
                o.scenario.name(),
                budgets::LOADING_MB
            );
        }
        if let Some(ms) = o.ms_to_library {
            out += &format!(
                "{}: the library was there after {ms} ms\n",
                o.scenario.name()
            );
        }
    }
    out
}

fn effect_table(phases: &[Measured]) -> String {
    let mut out = "Real core, signed out\n".to_owned();
    out += "phase                    CPU %  CPU % host  wakes/s loop  switches/s all\n";
    for m in phases {
        let t = &m.window.totals;
        out += &format!(
            "{:<23} {:>6.3} {:>11.3} {:>13.2} {:>15.2}\n",
            m.phase.name(),
            t.cpu_pct_cycles,
            m.window.host_cpu_pct,
            t.wakes_loop,
            t.switches_all
        );
    }
    out += "busiest threads of hushwisp.exe, switches/s\n";
    for m in phases {
        let threads: Vec<String> = m
            .host_threads
            .iter()
            .take(6)
            .map(|(name, rate)| format!("{name} {rate:.1}"))
            .collect();
        out += &format!("  {}: {}\n", m.phase.name(), threads.join(", "));
    }
    out
}

fn failed_names(o: &Outcome) -> Vec<&'static str> {
    o.failed.iter().map(|m| m.name()).collect()
}

/// The first lines of every result.
fn json_head(core: CoreKind) -> String {
    format!(
        "{{\n  \"tool_version\": \"{}\",\n  \"commit\": \"{}\",\n  \"windows_build\": \"{}\",\n  \
         \"core\": \"{}\",\n",
        env!("CARGO_PKG_VERSION"),
        option_env!("HUSHWISP_BUILD").unwrap_or("local"),
        windows_build(),
        core.name()
    )
}

/// Thread names come from `report_name`, so they need no escaping either.
fn json_rates<'a>(rates: impl Iterator<Item = (&'a str, f64)>) -> String {
    let pairs: Vec<String> = rates
        .map(|(name, v)| format!("\"{name}\": {v:.3}"))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

fn effect_json(phases: &[Measured]) -> String {
    let phases: Vec<String> = phases
        .iter()
        .map(|m| {
            let (w, t) = (&m.window, &m.window.totals);
            format!(
                "    \"{}\": {{\n      \"seconds\": {:.2}, \"private_mb\": {:.3}, \
                 \"commit_mb\": {:.3}, \"cpu_pct_cycles\": {:.4}, \"host_cpu_pct\": {:.4}, \
                 \"switches_all\": {:.3}, \"wakes_loop\": {:.3},\n      \
                 \"host_threads\": {}\n    }}",
                m.phase.name(),
                w.seconds,
                t.private_mb,
                t.commit_mb,
                t.cpu_pct_cycles,
                w.host_cpu_pct,
                t.switches_all,
                t.wakes_loop,
                json_rates(m.host_threads.iter().map(|(name, v)| (name.as_str(), *v)))
            )
        })
        .collect();
    format!(
        "{}  \"phases\": {{\n{}\n  }}\n}}\n",
        json_head(CoreKind::Real),
        phases.join(",\n")
    )
}

/// Every value is a number or one of our own fixed words, so nothing needs escaping. No paths,
/// process ids or user names.
fn to_json(core: CoreKind, report: &Report) -> String {
    let totals = |t: &budgets::Totals| {
        format!(
            "\"private_mb\": {:.3}, \"commit_mb\": {:.3}, \"cpu_pct_cycles\": {:.4}, \
             \"cpu_pct_times\": {:.4}, \"wakes_threads\": {:.3}, \"switches_all\": {:.3}, \
             \"wakes_loop\": {:.3}",
            t.private_mb,
            t.commit_mb,
            t.cpu_pct_cycles,
            t.cpu_pct_times,
            t.wakes_threads,
            t.switches_all,
            t.wakes_loop
        )
    };
    let finite = |v: &f64| v.is_finite();
    let limit = |v: Option<f64>| {
        v.filter(finite)
            .map_or("null".to_owned(), |v| v.to_string())
    };
    let scenarios: Vec<String> = report
        .outcomes
        .iter()
        .map(|o| {
            let windows: Vec<String> = o
                .windows
                .iter()
                .map(|w| {
                    format!(
                        "        {{ \"seconds\": {:.2}, {}, \"threads\": {} }}",
                        w.seconds,
                        totals(&w.totals),
                        json_rates(w.switches_by_name().into_iter())
                    )
                })
                .collect();
            let l = &o.limits;
            let failed: Vec<String> = failed_names(o).iter().map(|n| format!("\"{n}\"")).collect();
            format!(
                "    \"{}\": {{\n      {},\n      \"logon\": \"{}\", \"ms_to_library\": {}, \"loading_mb\": {},\n      \"windows\": [\n{}\n      ],\n      \
                 \"limits\": {{ \"private_mb\": {}, \"commit_mb\": {}, \"cpu_pct\": {}, \
                 \"wakes_threads\": {}, \"switches_all\": {}, \"wakes_loop\": {} }},\n      \"failed\": [{}]\n    }}",
                o.scenario.name(),
                totals(&o.totals),
                o.logon.code(),
                o.ms_to_library.map_or("null".to_owned(), |ms| ms.to_string()),
                limit(o.loading_mb),
                windows.join(",\n"),
                limit(Some(l.private_mb)),
                limit(Some(l.commit_mb)),
                limit(l.cpu_pct),
                limit(l.wakes_threads),
                limit(l.switches_all),
                limit(l.wakes_loop),
                failed.join(", ")
            )
        })
        .collect();
    let not_measured: Vec<String> = report
        .not_measured
        .iter()
        .map(|scenario| format!("\"{}\"", scenario.name()))
        .collect();
    format!(
        "{}  \"trust\": \"{}\",\n  \"not_measured\": [{}],\n  \"scenarios\": {{\n{}\n  }}\n}}\n",
        json_head(core),
        report.trust.code(),
        not_measured.join(", "),
        scenarios.join(",\n")
    )
}

fn windows_build() -> String {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: plain data with its size set, as the call requires.
    unsafe {
        let mut v: OSVERSIONINFOW = std::mem::zeroed();
        v.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut v);
        format!(
            "{}.{}.{}",
            v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepted(line: &str) -> bool {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&args).is_some()
    }

    #[test]
    fn command_line() {
        for good in [
            "run --dir x --core mock",
            "run --core real --dir x --json out.json",
            "run --dir x --core mock --mock-extra spin_pct=5 --expect-fail cpu",
            "run --signed-in --dir x --core real --json out.json",
            "run --dir x --core mock --mock-extra churn=1 --expect-fail cpu --signed-in",
            "run --dir x --core mock --friends --mock-extra friend_churn=2000 --expect-fail cpu",
            "run --dir x --core real --signed-in --announced",
            "window-effect --dir x",
            "window-effect --json out.json --dir x",
            "no-steam --dir x",
            "pe a.exe b.exe",
        ] {
            assert!(accepted(good), "{good}");
        }
        for bad in [
            "",
            "run",
            "run --dir x",
            "run --dir x --core fake",
            "run --dir x --core mock --expect-fail ram",
            "run --dir x --core real --mock-extra games=1",
            "run --dir --signed-in x",
            "run --dir x --core mock --signed-in --friends",
            "run --dir x --core real --friends",
            "run --dir x --core real --announced",
            "run --dir x --core mock --signed-in --announced",
            "window-effect --dir x --friends",
            "no-steam --dir x --announced",
            "window-effect",
            "window-effect --dir x --core mock",
            "window-effect --dir x --signed-in",
            "window-effect --dir x --expect-fail cpu",
            "no-steam --dir x --signed-in",
            "run --dir x --core mock --json",
            "no-steam",
            "no-steam --dir x --core real",
            "pe",
            "help",
        ] {
            assert!(!accepted(bad), "{bad}");
        }
    }
}
