//! Code signing with macOS's `codesign`. Always with the hardened runtime, which notarisation
//! requires, and ad-hoc unless `--sign` names an identity (Apple silicon will not run an unsigned
//! binary). No entitlements: the app only plays audio and opens the files it is given.

use std::path::Path;
use std::process::Command;

/// The `codesign` identity that means "ad-hoc".
pub const ADHOC: &str = "-";

/// Signs the bundle (one executable, so there is nothing nested to sign first), replacing the
/// linker's signature.
pub fn sign_command(app: &Path, identity: &str) -> Command {
    // An ad-hoc signature has no certificate for Apple's timestamp server to vouch for.
    let timestamp = if identity == ADHOC { "--timestamp=none" } else { "--timestamp" };
    let mut cmd = Command::new("codesign");
    cmd.args(["--force", "--options", "runtime", timestamp, "--sign", identity]).arg(app);
    cmd
}

/// Signs the disk image, which Gatekeeper checks when it is opened. Only with a real identity.
pub fn dmg_command(dmg: &Path, identity: &str) -> Command {
    let mut cmd = Command::new("codesign");
    cmd.args(["--force", "--timestamp", "--sign", identity]).arg(dmg);
    cmd
}

pub fn verify_command(app: &Path) -> Command {
    let mut cmd = Command::new("codesign");
    cmd.args(["--verify", "--deep", "--strict"]).arg(app);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_with_the_hardened_runtime_and_a_secure_timestamp() {
        let app = Path::new("/out/Synth Lab.app");
        let sign = sign_command(app, "Developer ID Application: A Person (TEAM123456)");
        assert_eq!(sign.get_program(), "codesign");
        assert_eq!(
            sign.get_args().collect::<Vec<_>>(),
            [
                "--force",
                "--options",
                "runtime",
                "--timestamp",
                "--sign",
                "Developer ID Application: A Person (TEAM123456)",
                "/out/Synth Lab.app"
            ]
        );
    }

    #[test]
    fn signs_ad_hoc_with_the_hardened_runtime_and_no_timestamp() {
        let sign = sign_command(Path::new("/out/a.app"), ADHOC);
        assert_eq!(
            sign.get_args().collect::<Vec<_>>(),
            ["--force", "--options", "runtime", "--timestamp=none", "--sign", "-", "/out/a.app"]
        );
    }

    #[test]
    fn signs_the_disk_image_without_the_runtime_option() {
        let sign = dmg_command(Path::new("/out/a.dmg"), "ABC123");
        assert_eq!(sign.get_program(), "codesign");
        assert_eq!(
            sign.get_args().collect::<Vec<_>>(),
            ["--force", "--timestamp", "--sign", "ABC123", "/out/a.dmg"]
        );
    }

    #[test]
    fn verifies_the_bundle_strictly() {
        let app = Path::new("/out/Synth Lab.app");
        let verify = verify_command(app);
        assert_eq!(
            verify.get_args().collect::<Vec<_>>(),
            ["--verify", "--deep", "--strict", "/out/Synth Lab.app"]
        );
    }
}
