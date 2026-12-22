//! The bundle's `Info.plist`.

use super::{APP_NAME, BUNDLE_ID, EXECUTABLE, ICON_NAME, MINIMUM_MACOS};

const COPYRIGHT: &str = "Copyright © 2026 Synth Lab contributors.";

pub fn info_plist(version: &str) -> String {
    let version = version.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let strings = [
        ("CFBundleDevelopmentRegion", "en-GB"),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleIdentifier", BUNDLE_ID),
        ("CFBundleName", APP_NAME),
        ("CFBundleDisplayName", APP_NAME),
        ("CFBundleExecutable", EXECUTABLE),
        ("CFBundleIconFile", ICON_NAME),
        ("CFBundleShortVersionString", &version),
        ("CFBundleVersion", &version),
        ("LSMinimumSystemVersion", MINIMUM_MACOS),
        ("LSApplicationCategoryType", "public.app-category.music"),
        ("NSHumanReadableCopyright", COPYRIGHT),
    ]
    .map(|(key, value)| format!("\t<key>{key}</key>\n\t<string>{value}</string>\n"))
    .concat();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
{strings}	<key>NSHighResolutionCapable</key>
	<true/>
{DOCUMENT_TYPES}</dict>
</plist>
"#
    )
}

/// Project files are `*.synthlab.json`. macOS matches a file's type by its last extension only, so
/// the app can only claim JSON as a whole: `Alternate` offers it under "Open With" without ever
/// making it the default for JSON files.
const DOCUMENT_TYPES: &str = "\t<key>CFBundleDocumentTypes</key>
\t<array>
\t\t<dict>
\t\t\t<key>CFBundleTypeName</key>
\t\t\t<string>Synth Lab project</string>
\t\t\t<key>CFBundleTypeRole</key>
\t\t\t<string>Editor</string>
\t\t\t<key>LSHandlerRank</key>
\t\t\t<string>Alternate</string>
\t\t\t<key>LSItemContentTypes</key>
\t\t\t<array>
\t\t\t\t<string>public.json</string>
\t\t\t</array>
\t\t</dict>
\t</array>
";

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of<'a>(xml: &'a str, key: &str) -> &'a str {
        let after = xml.split_once(&format!("<key>{key}</key>")).unwrap_or_else(|| panic!("no key {key}")).1;
        after.trim_start().lines().next().expect("a value after the key")
    }

    #[test]
    fn names_the_app_and_takes_the_version_it_is_given() {
        let xml = info_plist("1.2.3");
        for (key, value) in [
            ("CFBundleIdentifier", "<string>com.github.babak4.synth-lab</string>"),
            ("CFBundleName", "<string>Synth Lab</string>"),
            ("CFBundleDisplayName", "<string>Synth Lab</string>"),
            ("CFBundleExecutable", "<string>synth-lab</string>"),
            ("CFBundleIconFile", "<string>AppIcon</string>"),
            ("CFBundlePackageType", "<string>APPL</string>"),
            ("CFBundleShortVersionString", "<string>1.2.3</string>"),
            ("CFBundleVersion", "<string>1.2.3</string>"),
            ("LSMinimumSystemVersion", "<string>11.0</string>"),
            ("LSApplicationCategoryType", "<string>public.app-category.music</string>"),
            ("NSHighResolutionCapable", "<true/>"),
        ] {
            assert_eq!(value_of(&xml, key), value, "{key}");
        }
        assert_eq!(
            value_of(&xml, "NSHumanReadableCopyright"),
            "<string>Copyright © 2026 Synth Lab contributors.</string>"
        );
    }

    #[test]
    fn is_only_an_alternate_editor_for_json() {
        let xml = info_plist("1.2.3");
        assert_eq!(value_of(&xml, "CFBundleTypeRole"), "<string>Editor</string>");
        assert_eq!(value_of(&xml, "LSHandlerRank"), "<string>Alternate</string>");
        let types = xml.split_once("<key>LSItemContentTypes</key>").expect("content types").1;
        let types = types.split_once("</array>").expect("an array").0;
        assert_eq!(types.matches("<string>").count(), 1);
        assert!(types.contains("<string>public.json</string>"));
    }

    #[test]
    fn escapes_xml_in_the_version() {
        assert!(info_plist("1<&>").contains("<string>1&lt;&amp;&gt;</string>"));
    }
}
