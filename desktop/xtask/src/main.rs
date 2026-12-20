//! `cargo xtask <task>`: project tasks that need more than one cargo command.
//!
//! - `check`: what CI runs and what "done" means for every task (plan 4.2): rustfmt, clippy with
//!   warnings as errors, the workspace tests, and `cargo deny` when it is installed.
//!   Later tasks add `check-content` (R1.8) and `golden-update` (R2.1) here.

use std::env;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    if env::args().nth(1).as_deref() == Some("check") {
        check()
    } else {
        eprintln!(
            "usage: cargo xtask <task>\n\ntasks:\n  check   fmt, clippy -D warnings, tests, cargo deny"
        );
        ExitCode::FAILURE
    }
}

/// The workspace root: the parent of this crate's directory.
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

fn cargo() -> Command {
    let mut cmd = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()));
    cmd.current_dir(workspace_root());
    cmd
}

fn run(name: &str, cmd: &mut Command) -> bool {
    eprintln!("==> {name}");
    match cmd.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            eprintln!("xtask: {name} failed ({status})");
            false
        }
        Err(e) => {
            eprintln!("xtask: could not run {name}: {e}");
            false
        }
    }
}

fn has_cargo_deny() -> bool {
    cargo().args(["deny", "--version"]).output().is_ok_and(|o| o.status.success())
}

fn check() -> ExitCode {
    let mut ok = run("rustfmt", cargo().args(["fmt", "--all", "--", "--check"]))
        && run("clippy", cargo().args(["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]))
        && run("tests", cargo().args(["test", "--workspace"]));
    if ok {
        if has_cargo_deny() {
            ok = run("cargo deny", cargo().args(["deny", "check"]));
        } else if env::var_os("CI").is_some() {
            eprintln!("xtask: cargo deny is not installed; CI must install it");
            ok = false;
        } else {
            eprintln!("==> cargo deny skipped (install with `cargo install cargo-deny --locked`)");
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
