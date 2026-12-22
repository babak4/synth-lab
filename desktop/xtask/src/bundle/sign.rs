//! Code signing with macOS's `codesign`. Only ad-hoc signing so far: Apple silicon will not run an
//! unsigned binary.

use std::path::Path;
use std::process::Command;

/// The `codesign` identity that means "ad-hoc".
pub const ADHOC: &str = "-";

/// Signs the bundle (one executable, so there is nothing nested to sign first), replacing the
/// linker's signature.
pub fn sign_command(app: &Path, identity: &str) -> Command {
    let mut cmd = Command::new("codesign");
    cmd.args(["--force", "--sign", identity]).arg(app);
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
    fn signs_the_bundle_then_verifies_it_strictly() {
        let app = Path::new("/out/Synth Lab.app");
        let sign = sign_command(app, ADHOC);
        assert_eq!(sign.get_program(), "codesign");
        assert_eq!(sign.get_args().collect::<Vec<_>>(), ["--force", "--sign", "-", "/out/Synth Lab.app"]);
        let verify = verify_command(app);
        assert_eq!(
            verify.get_args().collect::<Vec<_>>(),
            ["--verify", "--deep", "--strict", "/out/Synth Lab.app"]
        );
    }
}
