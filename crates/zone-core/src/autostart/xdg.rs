//! The XDG autostart `.desktop` entry.
//!
//! `Exec` is encoded per the Desktop Entry specification, which stacks two layers. First the
//! command line: arguments are separated by spaces, an argument with a reserved character is
//! wrapped in double quotes with `"`, `` ` ``, `$` and `\` backslash-escaped inside, and `%` is
//! written `%%` because `%` starts a field code. Then the value as a whole: `\` is written `\\`
//! and control whitespace as `\n`, `\t` and `\r`.

use std::{collections::HashMap, path::Path, path::PathBuf};

use super::{APP_NAME, AutostartError, Launch};

const GROUP: &str = "Desktop Entry";

/// Characters that force an argument to be quoted.
const RESERVED: &[char] = &[
    ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')',
    '`',
];

pub(super) fn render(launch: &Launch) -> Result<String, AutostartError> {
    let command_line = launch
        .argv()?
        .into_iter()
        .map(|arg| {
            let arg = arg.replace('%', "%%");
            // Any whitespace is quoted, not just the reserved ASCII kind: a parser trims it from
            // the ends of the line, which would eat it from an unquoted last argument.
            match arg.is_empty() || arg.contains(RESERVED) || arg.contains(char::is_whitespace) {
                true => {
                    let escaped: String = arg
                        .chars()
                        .flat_map(|c| match c {
                            '"' | '`' | '$' | '\\' => [Some('\\'), Some(c)],
                            plain => [None, Some(plain)],
                        })
                        .flatten()
                        .collect();
                    format!("\"{escaped}\"")
                }
                false => arg,
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let exec = command_line
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r");
    Ok(format!(
        "[{GROUP}]\nType=Application\nVersion=1.0\nName={APP_NAME}\nExec={exec}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    ))
}

/// The launch an entry describes; `None` when the user switched the entry off, either with
/// `Hidden=true` or, as GNOME Tweaks does, `X-GNOME-Autostart-enabled=false`.
pub(super) fn parse(path: &Path, contents: &str) -> Result<Option<Launch>, AutostartError> {
    let mut group = "";
    let mut keys: HashMap<&str, &str> = HashMap::new();
    for line in contents.lines().map(str::trim) {
        match (
            line.strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']')),
            line.split_once('='),
        ) {
            (Some(name), _) => group = name,
            (None, Some((key, value))) if group == GROUP => {
                keys.entry(key.trim()).or_insert(value.trim());
            }
            (None, Some(_) | None) => {}
        }
    }
    let malformed = || AutostartError::Malformed {
        path: path.to_owned(),
    };
    let switched_off = keys.get("Hidden") == Some(&"true")
        || keys.get("X-GNOME-Autostart-enabled") == Some(&"false");
    match (switched_off, keys.get("Exec")) {
        (true, _) => Ok(None),
        (false, None) => Err(malformed()),
        (false, Some(exec)) => {
            let argv = split_command_line(&unescape_value(exec));
            let (executable, args) = argv.split_first().ok_or_else(malformed)?;
            Ok(Some(Launch {
                executable: PathBuf::from(executable),
                args: args.to_vec(),
            }))
        }
    }
}

/// Undoes the value layer: `\s`, `\n`, `\t`, `\r` and `\\`.
fn unescape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(match chars.next() {
                Some('s') => ' ',
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(other) => other,
                None => '\\',
            }),
            plain => out.push(plain),
        }
    }
    out
}

/// Undoes the command-line layer. Field codes such as `%U` are dropped, as a launcher does when
/// it has nothing to substitute.
fn split_command_line(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut token: Option<String> = None;
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', _) => {
                quoted = !quoted;
                token.get_or_insert_default();
            }
            ('\\', true) => token
                .get_or_insert_default()
                .push(chars.next().unwrap_or('\\')),
            // `%%` is a literal `%`; any other `%x` is a field code and adds nothing.
            ('%', _) => chars
                .next()
                .filter(|next| *next == '%')
                .into_iter()
                .for_each(|literal| token.get_or_insert_default().push(literal)),
            (' ' | '\t' | '\n', false) => args.extend(token.take()),
            (plain, _) => token.get_or_insert_default().push(plain),
        }
    }
    args.extend(token);
    args
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        BuildFlavor,
        autostart::{Autostart, AutostartRoot},
    };

    #[test]
    fn writes_a_desktop_entry_with_a_quoted_exec_line() {
        let dir = tempfile::tempdir().unwrap();
        let autostart = Autostart::xdg(
            AutostartRoot::At(dir.path().to_owned()),
            BuildFlavor::Release,
        )
        .unwrap();
        let launch = Launch {
            executable: PathBuf::from("/opt/clash zone/clash-zone"),
            args: vec![
                "--title".to_owned(),
                "50% \"off\"".to_owned(),
                "--flag".to_owned(),
            ],
        };
        autostart.enable(&launch).unwrap();
        assert_eq!(
            std::fs::read_to_string(autostart.entry_path()).unwrap(),
            "[Desktop Entry]\n\
             Type=Application\n\
             Version=1.0\n\
             Name=Clash Zone\n\
             Exec=\"/opt/clash zone/clash-zone\" --title \"50%% \\\\\"off\\\\\"\" --flag\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        );
    }

    #[test]
    fn an_entry_the_desktop_switched_off_is_disabled_until_enabled_again() {
        let dir = tempfile::tempdir().unwrap();
        let autostart = Autostart::xdg(
            AutostartRoot::At(dir.path().to_owned()),
            BuildFlavor::Release,
        )
        .unwrap();
        let launch = Launch {
            executable: PathBuf::from("/usr/bin/clash-zone"),
            args: vec![],
        };
        autostart.enable(&launch).unwrap();
        let tweaked = std::fs::read_to_string(autostart.entry_path())
            .unwrap()
            .replace(
                "X-GNOME-Autostart-enabled=true",
                "X-GNOME-Autostart-enabled=false",
            );
        std::fs::write(autostart.entry_path(), tweaked).unwrap();
        let switched_off = autostart.query().unwrap();
        autostart.enable(&launch).unwrap();
        assert_eq!(
            (switched_off, autostart.query().unwrap()),
            (None, Some(launch))
        );
    }

    #[test]
    fn field_codes_from_a_foreign_entry_are_dropped() {
        let contents =
            "[Desktop Entry]\nExec=clash-zone --open %U\n[Desktop Action x]\nExec=other\n";
        assert_eq!(
            parse(Path::new("x.desktop"), contents).unwrap(),
            Some(Launch {
                executable: PathBuf::from("clash-zone"),
                args: vec!["--open".to_owned()],
            })
        );
    }

    #[test]
    fn an_entry_without_exec_is_malformed() {
        let error = parse(Path::new("x.desktop"), "[Desktop Entry]\nName=x\n").unwrap_err();
        assert!(matches!(error, AutostartError::Malformed { .. }));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, cases: 256, ..ProptestConfig::default() })]

        #[test]
        fn any_command_line_survives_a_round_trip(
            executable in "[^\\x00]*",
            args in prop::collection::vec("[^\\x00]*", 0..4),
        ) {
            let launch = Launch { executable: PathBuf::from(executable), args };
            let rendered = render(&launch).unwrap();
            prop_assert_eq!(parse(Path::new("x.desktop"), &rendered).unwrap(), Some(launch));
        }
    }
}
