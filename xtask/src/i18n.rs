//! `cargo xtask i18n-check`: every key exists in every shipped language with the same
//! `%{placeholders}` as English, and every key the code names exists at all. The same holds for
//! the kit's widget strings, from the kit itself or from the app's `locales/kit/`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_yaml_ng::{Mapping, Value};

/// The languages the interface ships in (`zone-gui/src/locale.rs`).
pub const LOCALES: [&str; 14] = [
    "en", "zh-CN", "zh-TW", "ja", "ko", "ru", "de", "es", "pt", "tr", "id", "fa", "ar", "tt",
];

/// The language every other one is checked against.
const SOURCE: &str = "en";

/// key → language → text.
pub type Catalog = BTreeMap<String, BTreeMap<String, String>>;

fn text_of(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| serde_yaml_ng::to_string(value).unwrap_or_default())
}

/// Read every rust-i18n file in `dir`: `_version: 2` files map key → language → text, and a file
/// named after one language (`ja.yml`) holds that language's text by key, nested or dotted.
pub fn catalog(dir: &Path) -> Result<Catalog, String> {
    let mut catalog = Catalog::new();
    let mut files: Vec<_> = fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "yml"))
        .collect();
    files.sort();
    for file in files {
        let text =
            fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
        let mapping: Mapping = serde_yaml_ng::from_str(&text)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let language = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| LOCALES.contains(stem));
        match language {
            Some(language) => {
                let mut pending: Vec<(String, Value)> = mapping
                    .into_iter()
                    .filter_map(|(key, value)| Some((key.as_str()?.to_owned(), value)))
                    .collect();
                while let Some((key, value)) = pending.pop() {
                    match value {
                        Value::Mapping(nested) => {
                            pending.extend(nested.into_iter().filter_map(|(inner, value)| {
                                Some((format!("{key}.{}", inner.as_str()?), value))
                            }))
                        }
                        value => {
                            catalog
                                .entry(key)
                                .or_default()
                                .insert(language.to_owned(), text_of(&value));
                        }
                    }
                }
            }
            // As rust-i18n reads `_version: 2`: a mapping's text values are languages, and its
            // mapping values nest keys (the kit's `Calendar: week.0: en: Su`).
            None => {
                let mut pending = vec![(String::new(), mapping)];
                while let Some((prefix, mapping)) = pending.pop() {
                    for (key, value) in mapping {
                        let (Some(key), Value::Mapping(children)) = (key.as_str(), value) else {
                            continue;
                        };
                        let key = match prefix.as_str() {
                            "" => key.to_owned(),
                            prefix => format!("{prefix}.{key}"),
                        };
                        for (language, text) in &children {
                            match (language.as_str(), text) {
                                (Some(_), Value::Mapping(_)) | (None, _) => {}
                                (Some(language), text) => {
                                    catalog
                                        .entry(key.clone())
                                        .or_default()
                                        .insert(language.to_owned(), text_of(text));
                                }
                            }
                        }
                        pending.push((key, children));
                    }
                }
            }
        }
    }
    catalog.remove("_version");
    Ok(catalog)
}

/// The literal keys in `t!("…")` calls under `dir`.
pub fn used_keys(dir: &Path) -> Result<BTreeSet<String>, String> {
    let mut keys = BTreeSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        match path.is_dir() {
            true => pending.extend(
                fs::read_dir(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?
                    .filter_map(Result::ok)
                    .map(|entry| entry.path()),
            ),
            false if path.extension().is_some_and(|extension| extension == "rs") => {
                let text = fs::read_to_string(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                // `t!(` only where it starts a macro name, not inside `format!(` and the like.
                keys.extend(text.match_indices("t!(\"").filter_map(|(at, call)| {
                    let starts_name = text[..at]
                        .chars()
                        .next_back()
                        .is_none_or(|before| !(before.is_alphanumeric() || before == '_'));
                    match starts_name {
                        true => text[at + call.len()..].split('"').next().map(str::to_owned),
                        false => None,
                    }
                }));
            }
            false => {}
        }
    }
    Ok(keys)
}

/// The `%{name}` placeholders in a translation.
fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split("%{")
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
        .collect()
}

/// Problems to fix: keys missing a language, translations whose placeholders differ from
/// English, and keys the code uses that no file defines.
pub fn problems(catalog: &Catalog, used: &BTreeSet<String>, languages: &[&str]) -> Vec<String> {
    let incomplete = catalog.iter().filter_map(|(key, texts)| {
        let missing: Vec<_> = languages
            .iter()
            .filter(|language| !texts.contains_key(**language))
            .copied()
            .collect();
        match missing.is_empty() {
            true => None,
            false => Some(format!("{key}: missing {}", missing.join(", "))),
        }
    });
    let mismatched = catalog.iter().flat_map(|(key, texts)| {
        let expected = texts.get(SOURCE).map(|text| placeholders(text));
        texts
            .iter()
            .filter(move |(language, text)| {
                expected
                    .as_ref()
                    .is_some_and(|expected| *expected != placeholders(text))
                    && languages.contains(&language.as_str())
            })
            .map(move |(language, _)| {
                format!("{key}: {language} placeholders differ from {SOURCE}")
            })
    });
    let undefined = used
        .iter()
        .filter(|key| !catalog.contains_key(*key))
        .map(|key| format!("{key}: used in code but not translated"));
    incomplete.chain(mismatched).chain(undefined).collect()
}

/// The key the app's `locales/kit/` files hold the kit's strings under: the namespace
/// `rust_i18n::extend!(gpui_component)` reads (`zone-gui/src/locale.rs`).
const KIT_NAMESPACE: &str = "gpui_component";

/// The kit's locale for a shipped language, where the two differ (`Locale::kit_code`).
fn kit_locale(language: &str) -> &str {
    match language {
        "pt" => "pt-BR",
        other => other,
    }
}

/// Runs a tool and returns its standard output.
fn stdout_of(program: &str, args: &[&str], workspace: &Path) -> Result<Vec<u8>, String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(workspace)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    match output.status.success() {
        true => Ok(output.stdout),
        false => Err(format!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )),
    }
}

/// The kit's (gpui-component's) `locales` directory, wherever cargo unpacked it.
///
/// The metadata is limited to this host's packages, which a build has already downloaded.
pub fn kit_locales(workspace: &Path) -> Result<PathBuf, String> {
    let tool = |variable: &str, default: &str| std::env::var(variable).unwrap_or(default.into());
    let version = stdout_of(&tool("RUSTC", "rustc"), &["-vV"], workspace)?;
    let host = String::from_utf8_lossy(&version)
        .lines()
        .find_map(|line| line.strip_prefix("host: ").map(str::to_owned))
        .ok_or("rustc -vV names no host")?;
    let metadata = stdout_of(
        &tool("CARGO", "cargo"),
        &[
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            &host,
        ],
        workspace,
    )?;
    let metadata: serde_json::Value =
        serde_json::from_slice(&metadata).map_err(|error| format!("cargo metadata: {error}"))?;
    metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|package| package["name"] == "gpui-component")
        .and_then(|package| package["manifest_path"].as_str())
        .and_then(|manifest| Path::new(manifest).parent())
        .map(|package| package.join("locales"))
        .ok_or_else(|| "gpui-component is not a dependency".to_owned())
}

/// Problems with the kit's widget strings: a kit key some shipped language lacks, counting the
/// kit's own translations and the app's `locales/kit/` ones (`ours`); a text whose placeholders
/// differ from the kit's English; and a key in `ours` the kit does not have.
pub fn kit_problems(kit: &Catalog, ours: &Catalog, languages: &[&str]) -> Vec<String> {
    let prefix = format!("{KIT_NAMESPACE}.");
    let supplied: BTreeMap<&str, &BTreeMap<String, String>> = ours
        .iter()
        .filter_map(|(key, texts)| Some((key.strip_prefix(&prefix)?, texts)))
        .collect();
    // The text a language shows: the app's where it supplies one, else the kit's own.
    let shown = |key: &str, language: &str| {
        supplied
            .get(key)
            .and_then(|texts| texts.get(language))
            .or_else(|| kit.get(key)?.get(kit_locale(language)))
    };
    let english: Vec<(&String, &String)> = kit
        .iter()
        .filter_map(|(key, texts)| Some((key, texts.get(SOURCE)?)))
        .collect();
    let incomplete = english.iter().filter_map(|(key, _)| {
        let missing: Vec<_> = languages
            .iter()
            .filter(|language| shown(key, language).is_none())
            .copied()
            .collect();
        match missing.is_empty() {
            true => None,
            false => Some(format!("{prefix}{key}: missing {}", missing.join(", "))),
        }
    });
    let mismatched = english.iter().flat_map(|(key, source)| {
        languages
            .iter()
            .filter(|language| {
                shown(key, language).is_some_and(|text| placeholders(text) != placeholders(source))
            })
            .map(|language| format!("{prefix}{key}: {language} placeholders differ from {SOURCE}"))
            .collect::<Vec<_>>()
    });
    let unknown = ours
        .keys()
        .filter(|key| {
            key.strip_prefix(&prefix)
                .is_none_or(|key| !kit.get(key).is_some_and(|texts| texts.contains_key(SOURCE)))
        })
        .map(|key| format!("{key}: not a kit key"));
    incomplete.chain(mismatched).chain(unknown).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_missing_languages_placeholders_and_undefined_keys() {
        let dir = std::env::temp_dir().join(format!("xtask-i18n-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("a.yml"),
            "_version: 2\nnav.home:\n  en: Home\n  zh-CN: 首页\nnav.logs:\n  en: Logs\n\
             core.running:\n  en: \"Core %{version}\"\n  zh-CN: \"内核 %{version}\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("ja.yml"),
            "nav:\n  home: ホーム\nnav.logs: ログ\ncore.running: \"コア %{versio}\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("code.rs"),
            "t!(\"nav.home\"); t!(\"nav.gone\", x = 1); format!(\"{x} B\");",
        )
        .unwrap();
        let catalog = catalog(&dir).unwrap();
        let used = used_keys(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            problems(&catalog, &used, &["en", "zh-CN", "ja"]),
            vec![
                "nav.logs: missing zh-CN".to_owned(),
                "core.running: ja placeholders differ from en".to_owned(),
                "nav.gone: used in code but not translated".to_owned(),
            ]
        );
    }

    /// Every text of one or two calls of a macro ending in `t!`, with every kind of text before
    /// each: only `t!` itself, not `format!` or another name ending in `t`, names a key. What
    /// decides is the one character before `t`, from the call's own prefix, the separator or the
    /// call before, so two calls cover every case.
    #[test]
    fn only_a_t_macro_names_a_key_whatever_comes_before_it() {
        let dir = std::env::temp_dir().join(format!("xtask-i18n-scan-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let prefixes: &[&str] = &["", " ", "::", "rust_i18n::", "forma", "x9", "_"];
        let separators: &[&str] = &["", " ", ";", "\n", "("];
        let call = |prefix: &str, key: &str| format!("{prefix}t!(\"{key}\", n = 1)");
        // Whether a `t!` after `prefix`, which follows `before`, starts a macro name.
        let names = |prefix: &str, before: Option<char>| {
            prefix
                .chars()
                .next_back()
                .or(before)
                .is_none_or(|before| !(before.is_alphanumeric() || before == '_'))
        };
        let mut expected = BTreeSet::new();
        let texts = prefixes.iter().flat_map(|first| {
            std::iter::once((*first, None)).chain(separators.iter().flat_map(move |separator| {
                prefixes
                    .iter()
                    .map(move |second| (*first, Some((*separator, *second))))
            }))
        });
        for (at, (first, then)) in texts.enumerate() {
            let (a, b) = (format!("k{at}.a"), format!("k{at}.b"));
            let text = match then {
                None => call(first, &a),
                Some((separator, second)) => {
                    // The second call follows the separator, or the first call's `)`.
                    let before = separator.chars().next_back().or(Some(')'));
                    if names(second, before) {
                        expected.insert(b.clone());
                    }
                    format!("{}{separator}{}", call(first, &a), call(second, &b))
                }
            };
            if names(first, None) {
                expected.insert(a);
            }
            fs::write(dir.join(format!("{at}.rs")), text).unwrap();
        }
        let used = used_keys(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(used, expected);
    }

    #[test]
    fn checks_the_kit_strings_counting_the_kits_own_translations() {
        let dir = std::env::temp_dir().join(format!("xtask-i18n-kit-{}", std::process::id()));
        let (kit, ours) = (dir.join("kit"), dir.join("ours"));
        fs::create_dir_all(&kit).unwrap();
        fs::create_dir_all(&ours).unwrap();
        fs::write(
            kit.join("ui.yml"),
            "_version: 2\nDialog:\n  ok:\n    en: OK\n    ja: OK\n    pt-BR: OK\n  cancel:\n    \
             en: Cancel\n    pt-BR: Cancelar\nTable:\n  SortBy:\n    en: \"Sort by %{column}\"\n    \
             ja: \"%{column} で並べ替え\"\n    pt-BR: \"Ordenar por %{column}\"\n",
        )
        .unwrap();
        fs::write(
            ours.join("ko.yml"),
            "gpui_component:\n  Dialog:\n    ok: 확인\n  Table:\n    SortBy: \"%{col} 기준 정렬\"\n  \
             Gone: 없음\n",
        )
        .unwrap();
        fs::write(
            ours.join("ja.yml"),
            "gpui_component:\n  Dialog:\n    cancel: キャンセル\n",
        )
        .unwrap();
        let (kit, ours) = (catalog(&kit).unwrap(), catalog(&ours).unwrap());
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            kit_problems(&kit, &ours, &["en", "ja", "ko", "pt"]),
            vec![
                "gpui_component.Dialog.cancel: missing ko".to_owned(),
                "gpui_component.Table.SortBy: ko placeholders differ from en".to_owned(),
                "gpui_component.Gone: not a kit key".to_owned(),
            ]
        );
    }
}
