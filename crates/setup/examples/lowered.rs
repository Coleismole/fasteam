//! Runs a program without admin rights and passes its exit code on. For `tools/install-test.ps1`: on
//! the machines of GitHub everything has admin rights, and then the setup starts no hushwisp.
//!
//! `lowered <program> [arguments]`, arguments without spaces.
#![allow(dead_code)] // the setup uses the rest

#[path = "../src/hook.rs"]
mod hook;
#[path = "../src/rights.rs"]
mod rights;
#[path = "../src/wide.rs"]
mod wide;

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let program = args.next().expect("a program");
    let line = args.fold(format!("\"{program}\""), |line, arg| line + " " + &arg);
    let code = rights::run_lowered(&PathBuf::from(program), &wide::wide(line)).expect("a start");
    std::process::exit(code as i32);
}
