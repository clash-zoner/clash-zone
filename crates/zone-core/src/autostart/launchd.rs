//! The macOS LaunchAgent property list.
//!
//! The agent runs the app at login in the graphical session only (`LimitLoadToSessionType` of
//! `Aqua`) and is not kept alive, so quitting the app really quits it. [`parse`] reads back the
//! `ProgramArguments` array of the files [`render`] writes.

use std::path::{Path, PathBuf};

use super::{AutostartError, Launch};

/// The agent that runs `launch`, labelled `label`: launchd keeps one agent per label.
pub(super) fn render(launch: &Launch, label: &str) -> Result<String, AutostartError> {
    let argv = launch.argv()?;
    // XML 1.0 cannot carry these control characters at all, not even escaped.
    let unwritable = argv.iter().find(|arg| {
        arg.chars()
            .any(|c| matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}'))
    });
    match unwritable {
        Some(arg) => Err(AutostartError::Unrepresentable((*arg).to_owned())),
        None => {
            let items: String = argv
                .iter()
                .map(|arg| {
                    let escaped = arg
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace('"', "&quot;")
                        .replace('\'', "&apos;")
                        .replace('\r', "&#13;");
                    format!("    <string>{escaped}</string>\n")
                })
                .collect();
            Ok(format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{items}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
</dict>
</plist>
"#
            ))
        }
    }
}

pub(super) fn parse(path: &Path, contents: &str) -> Result<Launch, AutostartError> {
    let malformed = || AutostartError::Malformed {
        path: path.to_owned(),
    };
    let array = contents
        .split_once("<key>ProgramArguments</key>")
        .and_then(|(_, rest)| rest.split_once("<array>"))
        .and_then(|(_, rest)| rest.split_once("</array>"))
        .map(|(array, _)| array)
        .ok_or_else(malformed)?;
    let argv: Vec<String> = array
        .split("<string>")
        .skip(1)
        .map(|item| {
            item.split_once("</string>").map(|(text, _)| {
                text.replace("&#13;", "\r")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&")
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(malformed)?;
    let (executable, args) = argv.split_first().ok_or_else(malformed)?;
    Ok(Launch {
        executable: PathBuf::from(executable),
        args: args.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        BuildFlavor,
        autostart::{Autostart, AutostartRoot},
    };

    /// The label is the flavor's app id, so a debug build's agent is not the installed app's.
    #[test]
    fn writes_a_launch_agent_that_runs_at_login() {
        let dir = tempfile::tempdir().unwrap();
        let autostart =
            Autostart::launch_agent(AutostartRoot::At(dir.path().to_owned()), BuildFlavor::Debug)
                .unwrap();
        let launch = Launch {
            executable: PathBuf::from("/Applications/Clash Zone.app/Contents/MacOS/clash-zone"),
            args: vec!["--minimized".to_owned(), "a&b<c>".to_owned()],
        };
        autostart.enable(&launch).unwrap();
        assert_eq!(
            std::fs::read_to_string(autostart.entry_path()).unwrap(),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>io.github.clash_zoner.ClashZone.dev</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/Clash Zone.app/Contents/MacOS/clash-zone</string>
    <string>--minimized</string>
    <string>a&amp;b&lt;c&gt;</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
</dict>
</plist>
"#
        );
    }

    #[test]
    fn characters_xml_cannot_hold_are_rejected() {
        let launch = Launch {
            executable: PathBuf::from("/usr/bin/clash-zone"),
            args: vec!["bell\u{7}".to_owned()],
        };
        assert!(matches!(
            render(&launch, crate::APP_ID),
            Err(AutostartError::Unrepresentable(_))
        ));
    }

    #[test]
    fn a_plist_without_program_arguments_is_malformed() {
        let error = parse(Path::new("x.plist"), "<plist><dict></dict></plist>").unwrap_err();
        assert!(matches!(error, AutostartError::Malformed { .. }));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, cases: 256, ..ProptestConfig::default() })]

        #[test]
        fn any_representable_arguments_survive_a_round_trip(
            executable in "[^\\x00-\\x08\\x0b\\x0c\\x0e-\\x1f]*",
            args in prop::collection::vec("[^\\x00-\\x08\\x0b\\x0c\\x0e-\\x1f]*", 0..4),
        ) {
            let launch = Launch { executable: PathBuf::from(executable), args };
            let rendered = render(&launch, crate::APP_ID).unwrap();
            prop_assert_eq!(parse(Path::new("x.plist"), &rendered).unwrap(), launch);
        }
    }
}
