//! `cargo xtask <task>`: project tasks that need more than one cargo command.
//!
//! - `check`: what CI runs and what "done" means for every task (plan 4.2): rustfmt, clippy with
//!   warnings as errors, the workspace tests, the help content check, and `cargo deny` when it is
//!   installed.
//! - `check-content`: validates `content/help/` at the repository root (shared with the JS app)
//!   against the registry and the factory presets, as `npm run content` does (plan R1.8). Warnings
//!   are printed; any error fails.
//! - `bundle`: the macOS app and disk image, optionally signed and notarised (see [`bundle`], plan
//!   R8.1 and R8.2).
//! - `render-presets`: renders every factory preset and "Try this" patch to a WAV file in
//!   `target/preset-renders/` for A/B listening against the JS app (plan milestone M1).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

mod bundle;
mod render;

const USAGE: &str = "usage: cargo xtask <task>

tasks:
  check           fmt, clippy -D warnings, tests, check-content, cargo deny
  check-content   validate content/help/ (help entries, glossary, \"Try this\" patches)
  bundle [--native] [--sign <identity>] [--notarise]
                  build Synth Lab.app and its .dmg in target/bundle/ (macOS; universal binary
                  unless --native; signed ad-hoc unless --sign; see RELEASING.md)
  render-presets  render factory presets and \"Try this\" patches to WAV in target/preset-renders/";

fn main() -> ExitCode {
    match env::args().nth(1).as_deref() {
        Some("check") => check(),
        Some("check-content") => {
            if check_content() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Some("render-presets") => {
            let out = workspace_root().join("target/preset-renders");
            match render::render_presets(&repo_root(), &out) {
                Ok(n) => {
                    eprintln!("wrote {n} WAV files to {}", out.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("xtask: render-presets: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("bundle") => match bundle::parse(env::args().skip(2)).and_then(|o| bundle::run(&o)) {
            Ok(out) => {
                eprintln!("built {}\nbuilt {}", out.app.display(), out.dmg.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("xtask: bundle: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// The repository root, which holds the JS app and the shared `content/help/`.
fn repo_root() -> PathBuf {
    workspace_root().parent().expect("desktop/ lives inside the repository").to_path_buf()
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
        && run("tests", cargo().args(["test", "--workspace"]))
        && check_content();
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

/// Validates `content/help/` and prints warnings, errors and a summary. Returns whether it passed.
fn check_content() -> bool {
    eprintln!("==> check-content");
    let root = repo_root();
    let help = root.join("content/help");
    let presets_path = root.join("src/presets/factory-presets.json");
    let outcome = fs::read_to_string(&presets_path)
        .map_err(|e| format!("could not read {}: {e}", presets_path.display()))
        .and_then(|presets| synth_content::check_dir(&help, &presets).map_err(|e| e.to_string()));
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            eprintln!("xtask: check-content: {e}");
            return false;
        }
    };
    let report = &outcome.report;
    for w in &report.warnings {
        eprintln!("warning  {w}");
    }
    for e in &outcome.errors {
        eprintln!("error    {e}");
    }
    let sections =
        report.entries.iter().filter(|e| e.front.kind == synth_content::EntryKind::Section).count();
    eprintln!(
        "\nhelp content: {sections} section and {} control entries, {} glossary terms, {} warning(s), {} error(s)",
        report.entries.len() - sections,
        report.glossary.len(),
        report.warnings.len(),
        outcome.errors.len()
    );
    if outcome.errors.is_empty() {
        true
    } else {
        eprintln!(
            "\n{} content error(s). The build needs an entry for every control and section; see content/help/.",
            outcome.errors.len()
        );
        false
    }
}
