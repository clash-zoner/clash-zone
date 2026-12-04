//! `cargo xtask i18n-check`: every key exists in every shipped language with the same
//! `%{placeholders}` as English, and every key the code names exists at all.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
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
            None => {
                for (key, value) in mapping {
                    let (Some(key), Value::Mapping(languages)) = (key.as_str(), value) else {
                        continue;
                    };
                    let entry = catalog.entry(key.to_owned()).or_default();
                    languages.iter().for_each(|(language, text)| {
                        if let Some(language) = language.as_str() {
                            entry.insert(language.to_owned(), text_of(text));
                        }
                    });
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
}
