# Releasing the macOS app

A release is a universal `Synth Lab.app` in a `.dmg`, signed with a Developer ID, notarised by Apple and stapled. `cargo xtask bundle` builds it; `.github/workflows/desktop-release.yml` does the same on CI.

## One-time setup (by the owner)

1. Join the [Apple Developer Program](https://developer.apple.com/programs/) (paid).
2. Create a **Developer ID Application** certificate (Xcode → Settings → Accounts → Manage Certificates, or the developer website). Only the account holder can. An "Apple Development" certificate will not do.
3. In Keychain Access, export that certificate **with its private key** as a `.p12` file and give it a password. Base64-encode it: `base64 -i DeveloperID.p12 | pbcopy`. Keep the file somewhere safe, not in the repository.
4. Create an [app-specific password](https://support.apple.com/102654) for your Apple ID, for notarisation.
5. Find your Team ID on the developer website under Membership details.
6. In the GitHub repository, under Settings → Secrets and variables → Actions, add:

| Secret | Value |
|---|---|
| `MACOS_CERTIFICATE_P12` | the base64 text from step 3 |
| `MACOS_CERTIFICATE_PASSWORD` | the `.p12` password |
| `APPLE_ID` | your Apple ID (email address) |
| `APPLE_TEAM_ID` | the ten-character Team ID |
| `APPLE_APP_PASSWORD` | the app-specific password |

## Releasing

1. Set the version in `desktop/Cargo.toml` (`[workspace.package]`), and merge it with the "Desktop (Rust)" check green. That check runs on Linux, so also run `make desktop-check` on a Mac. The disk image takes its name and version from there, not from the tag.
2. Tag that commit and push the tag: `git tag desktop-v0.1.0 && git push origin desktop-v0.1.0`.
3. The workflow drafts a GitHub release with the `.dmg` attached (also kept as a run artifact). Download it on a Mac, open it, drag the app to Applications and start it: Gatekeeper should not complain. **Play a note in the signed build before publishing the draft release** (press a letter key such as `Q`, or click a key on the on-screen keyboard): audio under the hardened runtime has not been verified. Then publish the draft.

A tag pushed without all the secrets fails and names the missing ones. A manual run (Actions → Desktop release (macOS) → Run workflow) signs and notarises without drafting a release, or, without the secrets, uploads `Synth-Lab-<version>-unsigned.dmg`. That one is only ad-hoc signed, so macOS blocks a downloaded copy.

## Releasing from your own Mac

The certificate and its private key must be in your keychain. Store the notarisation credentials once (`notarytool` asks for the app-specific password, so it stays out of your shell history):

```sh
xcrun notarytool store-credentials synth-lab --apple-id you@example.com --team-id TEAMID1234
```

Then, in `desktop/`:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
NOTARY_PROFILE=synth-lab cargo xtask bundle --sign "Developer ID Application: Your Name (TEAMID1234)" --notarise
```

Before you hand the `.dmg` to anyone, open the app from it and play a note, as above.

`security find-identity -v -p codesigning` lists the identities. Instead of `NOTARY_PROFILE` you can set `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD`; `notarytool` then receives the password as a command-line argument, which other processes on the Mac can see while it runs.

## What gets signed

The app is signed with the hardened runtime and needs no entitlements: it plays audio and opens the files you give it, nothing that the runtime restricts. The ticket is stapled to the `.dmg`; the app copied out of it is checked by Gatekeeper online the first time it starts.
