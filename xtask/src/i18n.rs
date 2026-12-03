//! `cargo xtask i18n-check`: every key exists in every shipped language, and every key the code
//! names exists at all.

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

/// key → the languages that translate it.
pub type Catalog = BTreeMap<String, BTreeSet<String>>;

/// Read every rust-i18n v2 file (`_version: 2`, key → language → text) in `dir`.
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
        for (key, value) in mapping {
            let (Some(key), Value::Mapping(languages)) = (key.as_str(), value) else {
                continue;
            };
            let entry = catalog.entry(key.to_owned()).or_default();
            languages
                .keys()
                .filter_map(Value::as_str)
                .for_each(|language| {
                    entry.insert(language.to_owned());
                });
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

/// Problems to fix: keys missing a language, and keys the code uses that no file defines.
pub fn problems(catalog: &Catalog, used: &BTreeSet<String>, languages: &[&str]) -> Vec<String> {
    let incomplete = catalog.iter().filter_map(|(key, present)| {
        let missing: Vec<_> = languages
            .iter()
            .filter(|language| !present.contains(**language))
            .copied()
            .collect();
        match missing.is_empty() {
            true => None,
            false => Some(format!("{key}: missing {}", missing.join(", "))),
        }
    });
    let undefined = used
        .iter()
        .filter(|key| !catalog.contains_key(*key))
        .map(|key| format!("{key}: used in code but not translated"));
    incomplete.chain(undefined).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_missing_languages_and_undefined_keys() {
        let dir = std::env::temp_dir().join(format!("xtask-i18n-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("a.yml"),
            "_version: 2\nnav.home:\n  en: Home\n  zh-CN: 首页\nnav.logs:\n  en: Logs\n",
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
            problems(&catalog, &used, &["en", "zh-CN"]),
            vec![
                "nav.logs: missing zh-CN".to_owned(),
                "nav.gone: used in code but not translated".to_owned(),
            ]
        );
    }
}
