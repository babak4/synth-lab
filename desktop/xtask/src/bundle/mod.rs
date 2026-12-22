//! `cargo xtask bundle [--native]` (plan R8.1): builds `target/bundle/Synth Lab.app` and
//! `target/bundle/Synth-Lab-<version>.dmg` with macOS's own tools. The steps are in the submodules;
//! their tests run anywhere, only the task itself needs macOS.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

mod binary;
mod dmg;
mod icon;
mod plist;
mod sign;

const APP_NAME: &str = "Synth Lab";
const APP_BUNDLE: &str = "Synth Lab.app";
const BUNDLE_ID: &str = "com.github.babak4.synth-lab";
const EXECUTABLE: &str = "synth-lab";
const ICON_NAME: &str = "AppIcon";
const MINIMUM_MACOS: &str = "11.0";
/// The workspace version, which the app and this crate share.
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub native: bool,
}

pub fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options { native: false };
    for arg in args {
        match arg.as_str() {
            "--native" => options.native = true,
            other => return Err(format!("unknown argument `{other}`; bundle takes only --native")),
        }
    }
    Ok(options)
}

/// Where the bundle task writes.
pub struct Layout {
    pub dir: PathBuf,
    pub app: PathBuf,
    pub dmg: PathBuf,
}

impl Layout {
    pub fn new(target_dir: &Path, version: &str) -> Self {
        let dir = target_dir.join("bundle");
        Layout { app: dir.join(APP_BUNDLE), dmg: dir.join(dmg::file_name(version)), dir }
    }
}

/// Builds, assembles, signs and packages the app.
pub fn run(options: &Options) -> Result<Layout, String> {
    if !cfg!(target_os = "macos") {
        return Err("bundle needs macOS (lipo, iconutil, codesign, hdiutil)".to_owned());
    }
    let target_dir = crate::workspace_root().join("target");
    let layout = Layout::new(&target_dir, VERSION);
    assemble(options, &target_dir, &layout)?;
    tool("codesign", &mut sign::sign_command(&layout.app, sign::ADHOC))?;
    tool("codesign --verify", &mut sign::verify_command(&layout.app))?;
    // Spotlight skips `.noindex` folders, so macOS does not register the staged copy of the app.
    dmg::build(&layout.app, &layout.dir.join("dmg-root.noindex"), &layout.dmg)?;
    Ok(layout)
}

/// Writes the unsigned `.app` from scratch.
fn assemble(options: &Options, target_dir: &Path, layout: &Layout) -> Result<(), String> {
    // Before the old bundle is removed, so a failed build leaves it alone.
    let built = binary::compile(options.native, target_dir)?;

    let contents = layout.app.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    remove_dir(&layout.app)?;
    let failed = |e: io::Error| format!("{}: {e}", layout.app.display());
    fs::create_dir_all(&macos).map_err(failed)?;
    fs::create_dir_all(&resources).map_err(failed)?;

    binary::join(&built, &macos.join(EXECUTABLE))?;

    let plist = contents.join("Info.plist");
    fs::write(&plist, plist::info_plist(VERSION)).map_err(failed)?;
    fs::write(contents.join("PkgInfo"), "APPL????").map_err(failed)?;
    tool("plutil -lint", Command::new("plutil").arg("-lint").arg(&plist))?;

    let iconset = layout.dir.join(format!("{ICON_NAME}.iconset"));
    eprintln!("==> draw icon");
    remove_dir(&iconset)?;
    icon::write_iconset(&iconset).map_err(|e| format!("{}: {e}", iconset.display()))?;
    let icns = resources.join(format!("{ICON_NAME}.icns"));
    tool(
        "iconutil",
        Command::new("iconutil").args(["--convert", "icns", "--output"]).arg(icns).arg(&iconset),
    )?;
    remove_dir(&iconset)
}

/// Runs one external command, failing with its name (never its arguments).
fn tool(name: &str, cmd: &mut Command) -> Result<(), String> {
    if crate::run(name, cmd) { Ok(()) } else { Err(format!("{name} failed")) }
}

/// Removes a build output directory, if it is there.
fn remove_dir(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn builds_a_universal_bundle_by_default() {
        assert_eq!(parse_strs(&[]), Ok(Options { native: false }));
        assert_eq!(parse_strs(&["--native"]), Ok(Options { native: true }));
    }

    #[test]
    fn rejects_an_argument_it_does_not_know() {
        let error = parse_strs(&["--nativ"]).expect_err("unknown");
        assert!(error.contains("--nativ") && error.contains("--native"), "{error}");
    }

    #[test]
    fn puts_the_app_and_the_dmg_in_target_bundle() {
        let layout = Layout::new(Path::new("/ws/target"), "1.2.3");
        assert_eq!(layout.app, Path::new("/ws/target/bundle/Synth Lab.app"));
        assert_eq!(layout.dmg, Path::new("/ws/target/bundle/Synth-Lab-1.2.3.dmg"));
    }
}
