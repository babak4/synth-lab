//! `cargo xtask bundle [--native] [--sign <identity>] [--notarise]` (plan R8.1, R8.2): builds
//! `target/bundle/Synth Lab.app` and `target/bundle/Synth-Lab-<version>.dmg` with macOS's own tools.
//! The steps are in the submodules; their tests run anywhere, only the task itself needs macOS.
//! `desktop/RELEASING.md` covers signing and notarisation.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

mod binary;
mod dmg;
mod icon;
mod notarise;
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
    /// The `codesign` identity; [`sign::ADHOC`] unless `--sign` names one.
    pub sign: String,
    pub notarise: bool,
}

pub fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options { native: false, sign: sign::ADHOC.to_owned(), notarise: false };
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--native" => options.native = true,
            "--notarise" => options.notarise = true,
            "--sign" => {
                options.sign = args
                    .next()
                    .filter(|identity| !identity.is_empty() && !identity.starts_with("--"))
                    .ok_or("--sign needs an identity (`-` for ad-hoc)")?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}`; bundle takes --native, --sign <identity> and --notarise"
                ));
            }
        }
    }
    if options.notarise && options.sign == sign::ADHOC {
        return Err("--notarise needs --sign \"Developer ID Application: …\"; \
                    Apple does not notarise an ad-hoc signature"
            .to_owned());
    }
    // A native disk image has the same name as the universal one, so it must not look like a release.
    if options.notarise && options.native {
        return Err("--notarise builds a release, which is universal: drop --native".to_owned());
    }
    Ok(options)
}

/// The notarisation credentials, if `options` ask for notarisation.
fn credentials(
    options: &Options,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<notarise::Credentials>, String> {
    options.notarise.then(|| notarise::Credentials::from_env(var)).transpose()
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

/// Builds, assembles, signs and packages the app, and notarises the disk image if asked.
pub fn run(options: &Options) -> Result<Layout, String> {
    if !cfg!(target_os = "macos") {
        return Err("bundle needs macOS (lipo, iconutil, codesign, hdiutil)".to_owned());
    }
    // Before the build, which takes minutes.
    let notary = credentials(options, |name| env::var(name).ok())?;
    let target_dir = crate::workspace_root().join("target");
    let layout = Layout::new(&target_dir, VERSION);
    assemble(options, &target_dir, &layout)?;
    tool("codesign", &mut sign::sign_command(&layout.app, &options.sign))?;
    tool("codesign --verify", &mut sign::verify_command(&layout.app))?;
    // Spotlight skips `.noindex` folders, so macOS does not register the staged copy of the app.
    dmg::build(&layout.app, &layout.dir.join("dmg-root.noindex"), &layout.dmg)?;
    if options.sign != sign::ADHOC {
        tool("codesign dmg", &mut sign::dmg_command(&layout.dmg, &options.sign))?;
    }
    if let Some(credentials) = &notary {
        notarise::run(&layout.dmg, credentials)?;
    }
    Ok(layout)
}

/// Writes the unsigned `.app` from scratch, and removes the last disk image.
fn assemble(options: &Options, target_dir: &Path, layout: &Layout) -> Result<(), String> {
    // Before the old bundle is removed, so a failed build leaves it alone.
    let built = binary::compile(options.native, target_dir)?;
    for slice in &built {
        binary::verify_imports(slice)?;
    }

    let contents = layout.app.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    remove_dir(&layout.app)?;
    // So that a later step which fails does not leave the old image looking like its result.
    remove_file(&layout.dmg)?;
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

/// Removes a build output file, if it is there.
fn remove_file(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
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

    fn options(native: bool, sign: &str, notarise: bool) -> Options {
        Options { native, sign: sign.to_owned(), notarise }
    }

    #[test]
    fn builds_an_ad_hoc_universal_bundle_by_default() {
        assert_eq!(parse_strs(&[]), Ok(options(false, "-", false)));
        assert_eq!(parse_strs(&["--native"]), Ok(options(true, "-", false)));
    }

    #[test]
    fn takes_a_signing_identity_and_notarisation() {
        assert_eq!(
            parse_strs(&["--sign", "Developer ID Application: A (T)", "--notarise"]),
            Ok(options(false, "Developer ID Application: A (T)", true))
        );
    }

    #[test]
    fn sign_needs_an_identity() {
        for args in [&["--sign"][..], &["--sign", ""], &["--sign", "--notarise"]] {
            let error = parse_strs(args).expect_err("no identity");
            assert!(error.contains("--sign needs an identity"), "{args:?}: {error}");
        }
    }

    #[test]
    fn notarising_needs_a_real_identity_and_a_universal_build() {
        for args in [&["--notarise"][..], &["--notarise", "--sign", "-"]] {
            let error = parse_strs(args).expect_err("ad-hoc");
            assert!(error.contains("--notarise needs --sign"), "{args:?}: {error}");
        }
        let error = parse_strs(&["--native", "--sign", "ABC", "--notarise"]).expect_err("native");
        assert!(error.contains("--native"), "{error}");
    }

    #[test]
    fn notarising_without_credentials_fails_before_anything_is_built() {
        let asked = options(false, "ABC", true);
        let error = credentials(&asked, |_| None).expect_err("no credentials");
        assert!(error.contains("NOTARY_PROFILE") && error.contains("APPLE_APP_PASSWORD"), "{error}");
        assert!(credentials(&options(false, "-", false), |_| None).expect("not asked").is_none());
    }

    #[test]
    fn rejects_an_argument_it_does_not_know() {
        let error = parse_strs(&["--nativ"]).expect_err("unknown");
        assert!(error.contains("--nativ`") && error.contains("--native"), "{error}");
    }

    #[test]
    fn puts_the_app_and_the_dmg_in_target_bundle() {
        let layout = Layout::new(Path::new("/ws/target"), "1.2.3");
        assert_eq!(layout.app, Path::new("/ws/target/bundle/Synth Lab.app"));
        assert_eq!(layout.dmg, Path::new("/ws/target/bundle/Synth-Lab-1.2.3.dmg"));
    }
}
