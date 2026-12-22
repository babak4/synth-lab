//! Notarisation: Apple checks the disk image, and the ticket it issues is stapled to it, so
//! Gatekeeper accepts a downloaded copy.
//!
//! The credentials are secrets: nothing here prints a command line, and whatever `notarytool` says
//! is redacted before it is printed.

use std::fmt;
use std::path::Path;
use std::process::Command;

use super::tool;

const PROFILE: &str = "NOTARY_PROFILE";
const APPLE_ID: &str = "APPLE_ID";
const TEAM_ID: &str = "APPLE_TEAM_ID";
const PASSWORD_VAR: &str = "APPLE_APP_PASSWORD";

/// How `notarytool` signs in.
pub enum Credentials {
    /// A keychain profile made with `xcrun notarytool store-credentials`.
    Profile(String),
    AppleId {
        apple_id: String,
        team_id: String,
        password: String,
    },
}

impl Credentials {
    /// Reads `NOTARY_PROFILE`, or else `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD`, through
    /// `var`. An empty variable counts as unset.
    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        if let Some(profile) = var(PROFILE) {
            return Ok(Credentials::Profile(profile));
        }
        match (var(APPLE_ID), var(TEAM_ID), var(PASSWORD_VAR)) {
            (Some(apple_id), Some(team_id), Some(password)) => {
                Ok(Credentials::AppleId { apple_id, team_id, password })
            }
            (apple_id, team_id, password) => {
                let missing: Vec<&str> = [(APPLE_ID, apple_id), (TEAM_ID, team_id), (PASSWORD_VAR, password)]
                    .into_iter()
                    .filter_map(|(name, value)| value.is_none().then_some(name))
                    .collect();
                Err(format!(
                    "--notarise needs credentials: set {PROFILE} to a notarytool keychain profile, or set \
                     {APPLE_ID}, {TEAM_ID} and {PASSWORD_VAR} (missing: {})",
                    missing.join(", ")
                ))
            }
        }
    }

    fn add_to(&self, cmd: &mut Command) {
        match self {
            Credentials::Profile(profile) => {
                cmd.args(["--keychain-profile", profile]);
            }
            // `notarytool` takes the password only as an argument (or typed at a prompt).
            Credentials::AppleId { apple_id, team_id, password } => {
                cmd.args(["--apple-id", apple_id, "--team-id", team_id, "--password", password]);
            }
        }
    }

    /// `text` with the password and the Apple ID blanked out.
    fn redact(&self, text: &str) -> String {
        match self {
            Credentials::Profile(_) => text.to_owned(),
            Credentials::AppleId { apple_id, password, .. } => {
                text.replace(password, "***").replace(apple_id, "***")
            }
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Credentials::Profile(_) => "Credentials::Profile(..)",
            Credentials::AppleId { .. } => "Credentials::AppleId(..)",
        })
    }
}

/// Submits `dmg`, waits for Apple's verdict, staples the ticket and checks that Gatekeeper takes it.
pub fn run(dmg: &Path, credentials: &Credentials) -> Result<(), String> {
    eprintln!("==> notarytool submit (waits for Apple, often several minutes)");
    let (succeeded, reply) = captured(&mut submit_command(dmg, credentials), credentials)?;
    let submitted = submission(&reply);
    if !(succeeded && submitted.as_ref().is_some_and(|(_, status)| status == "Accepted")) {
        // The log says which file Apple refused, and why.
        if let Some((id, _)) = submitted {
            eprintln!("==> notarytool log");
            captured(&mut log_command(&id, credentials), credentials)?;
        }
        return Err("notarisation failed; see notarytool's output above".to_owned());
    }
    tool("stapler staple", &mut staple_command(dmg))?;
    tool("stapler validate", &mut validate_command(dmg))?;
    tool("spctl --assess", &mut assess_command(dmg))
}

/// Runs a `notarytool` command, prints what it said (redacted) and returns whether it succeeded with
/// its standard output.
fn captured(cmd: &mut Command, credentials: &Credentials) -> Result<(bool, String), String> {
    let output = cmd.output().map_err(|e| format!("could not run xcrun notarytool: {e}"))?;
    let stdout = credentials.redact(&String::from_utf8_lossy(&output.stdout));
    let stderr = credentials.redact(&String::from_utf8_lossy(&output.stderr));
    eprint!("{stderr}{stdout}");
    if !stdout.ends_with('\n') {
        eprintln!();
    }
    Ok((output.status.success(), stdout))
}

/// The submission's id and status, from `notarytool submit --output-format json`.
fn submission(reply: &str) -> Option<(String, String)> {
    let reply: serde_json::Value = serde_json::from_str(reply).ok()?;
    Some((reply.get("id")?.as_str()?.to_owned(), reply.get("status")?.as_str()?.to_owned()))
}

fn notarytool(subcommand: &str) -> Command {
    let mut cmd = Command::new("xcrun");
    cmd.args(["notarytool", subcommand]);
    cmd
}

pub fn submit_command(dmg: &Path, credentials: &Credentials) -> Command {
    let mut cmd = notarytool("submit");
    cmd.arg(dmg);
    credentials.add_to(&mut cmd);
    cmd.args(["--wait", "--output-format", "json"]);
    cmd
}

pub fn log_command(id: &str, credentials: &Credentials) -> Command {
    let mut cmd = notarytool("log");
    cmd.arg(id);
    credentials.add_to(&mut cmd);
    cmd
}

pub fn staple_command(dmg: &Path) -> Command {
    let mut cmd = Command::new("xcrun");
    cmd.args(["stapler", "staple"]).arg(dmg);
    cmd
}

pub fn validate_command(dmg: &Path) -> Command {
    let mut cmd = Command::new("xcrun");
    cmd.args(["stapler", "validate"]).arg(dmg);
    cmd
}

pub fn assess_command(dmg: &Path) -> Command {
    let mut cmd = Command::new("spctl");
    cmd.args(["--assess", "--type", "open", "--context", "context:primary-signature", "--verbose=2"])
        .arg(dmg);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    const PASSWORD: &str = "abcd-efgh-ijkl-mnop";

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
    }

    fn apple_id() -> Credentials {
        let vars = [
            ("APPLE_ID", "a@example.com"),
            ("APPLE_TEAM_ID", "TEAM123456"),
            ("APPLE_APP_PASSWORD", PASSWORD),
        ];
        Credentials::from_env(env(&vars)).expect("credentials")
    }

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().map(|a| a.to_str().expect("utf-8")).collect()
    }

    #[test]
    fn prefers_a_keychain_profile() {
        let vars = [("NOTARY_PROFILE", "synth"), ("APPLE_ID", "a@example.com")];
        let credentials = Credentials::from_env(env(&vars)).expect("credentials");
        assert_eq!(
            args(&submit_command(Path::new("/out/a.dmg"), &credentials)),
            [
                "notarytool",
                "submit",
                "/out/a.dmg",
                "--keychain-profile",
                "synth",
                "--wait",
                "--output-format",
                "json"
            ]
        );
    }

    #[test]
    fn takes_an_apple_id_when_there_is_no_profile() {
        let cmd = log_command("1234", &apple_id());
        assert_eq!(cmd.get_program(), "xcrun");
        assert_eq!(
            args(&cmd),
            [
                "notarytool",
                "log",
                "1234",
                "--apple-id",
                "a@example.com",
                "--team-id",
                "TEAM123456",
                "--password",
                PASSWORD
            ]
        );
    }

    #[test]
    fn names_each_missing_variable_and_treats_empty_as_missing() {
        // CI hands a secret that is not set to the step as an empty string.
        let vars = [("NOTARY_PROFILE", ""), ("APPLE_ID", "a@example.com"), ("APPLE_TEAM_ID", "")];
        let error = Credentials::from_env(env(&vars)).expect_err("incomplete");
        assert!(error.contains("missing: APPLE_TEAM_ID, APPLE_APP_PASSWORD"), "{error}");
        assert!(!error.contains("a@example.com"), "{error}");
    }

    #[test]
    fn never_shows_the_password_or_the_apple_id() {
        let credentials = apple_id();
        let debug = format!("{credentials:?}");
        assert!(!debug.contains(PASSWORD) && !debug.contains("a@example.com"), "{debug}");
        let echoed = format!("Error: bad arguments: --apple-id a@example.com --password {PASSWORD}");
        assert_eq!(credentials.redact(&echoed), "Error: bad arguments: --apple-id *** --password ***");
    }

    #[test]
    fn staples_then_asks_gatekeeper_about_the_disk_image() {
        let dmg = Path::new("/out/a.dmg");
        assert_eq!(args(&staple_command(dmg)), ["stapler", "staple", "/out/a.dmg"]);
        assert_eq!(args(&validate_command(dmg)), ["stapler", "validate", "/out/a.dmg"]);
        let assess = assess_command(dmg);
        assert_eq!(assess.get_program(), "spctl");
        assert_eq!(
            args(&assess),
            [
                "--assess",
                "--type",
                "open",
                "--context",
                "context:primary-signature",
                "--verbose=2",
                "/out/a.dmg"
            ]
        );
    }

    #[test]
    fn only_an_accepted_submission_passes() {
        let accepted = r#"{"id":"1234","status":"Accepted","message":"Processing complete"}"#;
        assert_eq!(submission(accepted), Some(("1234".to_owned(), "Accepted".to_owned())));
        let invalid = r#"{"id":"1234","status":"Invalid"}"#;
        assert_eq!(submission(invalid), Some(("1234".to_owned(), "Invalid".to_owned())));
        assert_eq!(submission("Error: HTTP status code: 401"), None);
    }
}
