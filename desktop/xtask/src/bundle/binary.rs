//! The release executable: one `cargo build` per architecture, joined with `lipo`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use super::{EXECUTABLE, MINIMUM_MACOS, tool};

pub const ARM: &str = "aarch64-apple-darwin";
pub const INTEL: &str = "x86_64-apple-darwin";

/// Builds the executable for both architectures, or for this machine only when `native`, and returns
/// the files built.
pub fn compile(native: bool, target_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let wanted = triples(native, env::consts::ARCH)?;
    let missing = missing_targets(&wanted, &sysroot()?);
    if !missing.is_empty() {
        return Err(missing_target_message(&missing));
    }
    for triple in &wanted {
        tool(&format!("build {triple}"), &mut build_command(crate::cargo(), triple, target_dir))?;
    }
    Ok(wanted.iter().map(|t| built_binary(target_dir, t)).collect())
}

/// Puts what [`compile`] built at `out`, as one (universal, if there are two) executable.
pub fn join(built: &[PathBuf], out: &Path) -> Result<(), String> {
    if let [only] = built {
        fs::copy(only, out).map_err(|e| format!("could not copy {}: {e}", only.display()))?;
    } else {
        tool("lipo", Command::new("lipo").arg("-create").args(built).arg("-output").arg(out))?;
    }
    tool("lipo -info", Command::new("lipo").arg("-info").arg(out))
}

/// The target triples to build, for a machine of architecture `arch`.
pub fn triples(native: bool, arch: &str) -> Result<Vec<&'static str>, String> {
    if !native {
        return Ok(vec![ARM, INTEL]);
    }
    match arch {
        "aarch64" => Ok(vec![ARM]),
        "x86_64" => Ok(vec![INTEL]),
        other => Err(format!("no macOS target for {other}")),
    }
}

/// The sysroot of the toolchain that builds the workspace.
fn sysroot() -> Result<PathBuf, String> {
    let output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .current_dir(crate::workspace_root())
        .output()
        .map_err(|e| format!("could not run rustc: {e}"))?;
    if !output.status.success() {
        return Err(format!("rustc --print sysroot failed ({})", output.status));
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
}

/// The targets in `wanted` whose standard library is not in `sysroot`.
pub fn missing_targets<'a>(wanted: &[&'a str], sysroot: &Path) -> Vec<&'a str> {
    wanted
        .iter()
        .copied()
        .filter(|triple| !sysroot.join("lib/rustlib").join(triple).join("lib").is_dir())
        .collect()
}

pub fn missing_target_message(missing: &[&str]) -> String {
    format!(
        "Rust target not installed: run `rustup target add {}` in desktop/, or pass --native to build \
         for this machine only",
        missing.join(" ")
    )
}

pub fn build_command(mut cargo: Command, triple: &str, target_dir: &Path) -> Command {
    cargo
        .args(["build", "--release", "--package", "synth-app", "--bin", EXECUTABLE, "--target", triple])
        .arg("--target-dir")
        .arg(target_dir)
        .env("MACOSX_DEPLOYMENT_TARGET", MINIMUM_MACOS);
    cargo
}

pub fn built_binary(target_dir: &Path, triple: &str) -> PathBuf {
    target_dir.join(triple).join("release").join(EXECUTABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn builds_both_architectures_unless_native() {
        assert_eq!(triples(false, "aarch64").expect("universal"), [ARM, INTEL]);
        assert_eq!(triples(true, "aarch64").expect("native"), [ARM]);
        assert_eq!(triples(true, "x86_64").expect("native"), [INTEL]);
        assert!(triples(true, "riscv64").is_err());
    }

    #[test]
    fn reports_targets_missing_from_the_sysroot_with_the_command_to_add_them() {
        let sysroot = std::env::temp_dir().join(format!("xtask-sysroot-{}", std::process::id()));
        std::fs::create_dir_all(sysroot.join("lib/rustlib").join(ARM).join("lib")).expect("dirs");
        assert_eq!(missing_targets(&[ARM, INTEL], &sysroot), [INTEL]);
        std::fs::remove_dir_all(sysroot).expect("removed");

        let message = missing_target_message(&[INTEL]);
        assert!(message.contains("rustup target add x86_64-apple-darwin"), "{message}");
        assert!(message.contains("--native"), "{message}");
    }

    #[test]
    fn builds_the_release_binary_for_macos_11() {
        let cmd = build_command(Command::new("cargo"), INTEL, Path::new("/ws/target"));
        let args: Vec<&OsStr> = cmd.get_args().collect();
        let expected = [
            "build",
            "--release",
            "--package",
            "synth-app",
            "--bin",
            "synth-lab",
            "--target",
            "x86_64-apple-darwin",
            "--target-dir",
            "/ws/target",
        ];
        assert_eq!(args, expected);
        assert!(
            cmd.get_envs().any(|(k, v)| k == "MACOSX_DEPLOYMENT_TARGET" && v == Some(OsStr::new("11.0")))
        );
        assert_eq!(
            built_binary(Path::new("/ws/target"), INTEL),
            Path::new("/ws/target/x86_64-apple-darwin/release/synth-lab")
        );
    }
}
