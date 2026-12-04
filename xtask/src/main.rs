//! Project automation: `cargo xtask <task>`.

mod e2e;
mod i18n;
mod memcmp;
mod tla;

use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: cargo xtask i18n-check
       cargo xtask memcmp LABEL --match TEXT [--exclude TEXT]... [--seconds N]
       cargo xtask e2e
       cargo xtask tla";

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn i18n_check() -> Result<(), String> {
    let gui = workspace().join("crates/zone-gui");
    let catalog = i18n::catalog(&gui.join("locales"))?;
    let used = i18n::used_keys(&gui.join("src"))?;
    let kit = i18n::catalog(&i18n::kit_locales(&workspace())?)?;
    let ours = i18n::catalog(&gui.join("locales/kit"))?;
    let problems: Vec<_> = i18n::problems(&catalog, &used, &i18n::LOCALES)
        .into_iter()
        .chain(i18n::kit_problems(&kit, &ours, &i18n::LOCALES))
        .collect();
    match problems.as_slice() {
        [] => {
            println!(
                "{} keys and {} kit keys, all in {} languages",
                catalog.len(),
                kit.len(),
                i18n::LOCALES.len()
            );
            Ok(())
        }
        problems => Err(format!(
            "{} problems:\n{}",
            problems.len(),
            problems.join("\n")
        )),
    }
}

fn memcmp(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let label = args.next().ok_or("memcmp needs a label")?;
    let mut target = memcmp::Target {
        matching: String::new(),
        excluding: Vec::new(),
        seconds: 30,
    };
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--match" => target.matching = value,
            "--exclude" => target.excluding.push(value),
            "--seconds" => {
                target.seconds = value
                    .parse()
                    .map_err(|_| format!("bad --seconds {value}"))?;
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    match target.matching.is_empty() {
        true => Err("memcmp needs --match".into()),
        false => {
            println!("| app | median PSS | peak PSS | median RSS | CPU | wakeups |");
            println!("|---|---|---|---|---|---|");
            println!("{}", memcmp::run(&label, &target)?);
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let outcome = match args.next().as_deref() {
        Some("i18n-check") => i18n_check(),
        Some("memcmp") => memcmp(args),
        Some("e2e") => e2e::run(&workspace()),
        Some("tla") => tla::run(&workspace()),
        _ => Err(USAGE.into()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
