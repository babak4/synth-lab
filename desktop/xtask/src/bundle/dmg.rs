//! The disk image: the app beside a link to `/Applications`, to drag it onto.

use std::path::Path;
use std::process::Command;
use std::{fs, io};

use super::{APP_BUNDLE, APP_NAME, tool};

/// Builds `dmg` from `app`, using `staging` (removed afterwards) for the contents of the image.
pub fn build(app: &Path, staging: &Path, dmg: &Path) -> Result<(), String> {
    let failed = |e: io::Error| format!("{}: {e}", staging.display());
    super::remove_dir(staging)?;
    fs::create_dir_all(staging).map_err(failed)?;
    tool("copy app", Command::new("ditto").arg(app).arg(staging.join(APP_BUNDLE)))?;
    tool(
        "link Applications",
        Command::new("ln").args(["-s", "/Applications"]).arg(staging.join("Applications")),
    )?;
    tool("hdiutil create", &mut create_command(staging, dmg))?;
    tool("hdiutil verify", Command::new("hdiutil").arg("verify").arg(dmg))?;
    super::remove_dir(staging)
}

pub fn create_command(staging: &Path, dmg: &Path) -> Command {
    let mut cmd = Command::new("hdiutil");
    cmd.args(["create", "-volname", APP_NAME, "-srcfolder"])
        .arg(staging)
        .args(["-fs", "HFS+", "-format", "UDZO", "-ov"])
        .arg(dmg);
    cmd
}

pub fn file_name(version: &str) -> String {
    format!("Synth-Lab-{version}.dmg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_compressed_image_of_the_staging_folder() {
        let cmd = create_command(Path::new("/out/dmg"), Path::new("/out/a.dmg"));
        assert_eq!(cmd.get_program(), "hdiutil");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "create",
                "-volname",
                "Synth Lab",
                "-srcfolder",
                "/out/dmg",
                "-fs",
                "HFS+",
                "-format",
                "UDZO",
                "-ov",
                "/out/a.dmg"
            ]
        );
        assert_eq!(file_name("1.2.3"), "Synth-Lab-1.2.3.dmg");
    }
}
