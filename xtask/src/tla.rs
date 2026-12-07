//! `cargo xtask tla`: model-check the TLA+ specs in `specs/` with TLC (`tlc` from the devshell).
//!
//! Every `<Spec>.cfg` and `<Spec>.<variant>.cfg` there starts with what TLC must find:
//! `\* expect: pass`, or, for a configuration that models a fixed bug (or drops an assumption),
//! `\* expect: <Invariant>` for the invariant it must break or `\* expect: deadlock`. Anything else
//! fails the task: an invariant broken where none should be, a deadlock, or a bug model that no
//! longer shows its bug.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

/// What TLC finds for a configuration, or what its first line says it must find.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Pass,
    Violated(String),
    Deadlock,
    /// TLC stopped with this exit code for another reason, such as a parse error.
    Failed(i32),
}

impl Outcome {
    fn describe(&self) -> String {
        match self {
            Self::Pass => "no invariant broken, no deadlock".into(),
            Self::Violated(invariant) => format!("{invariant} violated"),
            Self::Deadlock => "deadlock".into(),
            Self::Failed(code) => format!("TLC failed with exit code {code}"),
        }
    }
}

/// The `\* expect:` line a configuration starts with.
fn expected(config: &Path) -> Result<Outcome, String> {
    let text =
        fs::read_to_string(config).map_err(|error| format!("{}: {error}", config.display()))?;
    let wanted = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("\\* expect:"))
        .map(str::trim)
        .ok_or_else(|| format!("{} does not start with `\\* expect: ...`", config.display()))?;
    Ok(match wanted {
        "pass" => Outcome::Pass,
        "deadlock" => Outcome::Deadlock,
        invariant => Outcome::Violated(invariant.to_owned()),
    })
}

/// Run TLC on one configuration; its spec is the file name up to the first dot.
fn check(specs: &Path, scratch: &Path, config: &Path) -> Result<(Outcome, String, String), String> {
    let name = config
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{} has no usable name", config.display()))?;
    let spec = specs.join(format!("{}.tla", name.split('.').next().unwrap_or(name)));
    let metadir = scratch.join(name);
    let output = Command::new("tlc")
        .arg("-workers")
        .arg("auto")
        .arg("-metadir")
        .arg(&metadir)
        // TLC looks the configuration up next to the spec.
        .arg("-config")
        .arg(name)
        .arg(&spec)
        .current_dir(specs)
        .output()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => "tlc is not on PATH; run this inside `nix develop`".to_owned(),
            _ => format!("could not run tlc: {error}"),
        })?;
    let _ = fs::remove_dir_all(&metadir);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let found = match output.status.code() {
        Some(0) => Outcome::Pass,
        Some(11) => Outcome::Deadlock,
        Some(12) => text
            .lines()
            .find_map(|line| {
                line.strip_prefix("Error: Invariant ")?
                    .strip_suffix(" is violated.")
            })
            .map_or(Outcome::Failed(12), |invariant| {
                Outcome::Violated(invariant.to_owned())
            }),
        code => Outcome::Failed(code.unwrap_or(-1)),
    };
    // "N states generated, M distinct states found, …" and "The depth of … is D."
    let number_before = |marker: &str| {
        text.lines()
            .find_map(|line| line.split_once(marker))
            .and_then(|(before, _)| before.rsplit([' ', ',']).find(|word| !word.is_empty()))
            .unwrap_or("?")
            .to_owned()
    };
    let depth = text
        .lines()
        .find_map(|line| line.strip_prefix("The depth of the complete state graph search is "))
        .map_or("?", |rest| rest.trim_end_matches('.'));
    let summary = format!(
        "{} distinct states, depth {depth}",
        number_before(" distinct states found")
    );
    Ok((found, summary, text))
}

pub fn run(workspace: &Path) -> Result<(), String> {
    let specs = workspace.join("specs");
    let scratch = workspace.join("target/tla");
    let mut configs: Vec<PathBuf> = fs::read_dir(&specs)
        .map_err(|error| format!("{}: {error}", specs.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "cfg"))
        .collect();
    configs.sort();
    let started = Instant::now();
    let failures = configs
        .iter()
        .map(|config| {
            let name = config
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            let name = name.unwrap_or_default();
            let wanted = expected(config)?;
            let (found, summary, text) = check(&specs, &scratch, config)?;
            match found == wanted {
                true => {
                    println!("ok    {name}: {} ({summary})", found.describe());
                    Ok(0)
                }
                false => {
                    println!(
                        "FAIL  {name}: expected {}, found {}\n{text}",
                        wanted.describe(),
                        found.describe()
                    );
                    Ok(1)
                }
            }
        })
        .sum::<Result<usize, String>>()?;
    let seconds = started.elapsed().as_secs();
    match failures {
        0 => {
            println!(
                "{} configurations as expected in {seconds} s",
                configs.len()
            );
            Ok(())
        }
        failures => Err(format!(
            "{failures} of {} configurations did not give what they expect",
            configs.len()
        )),
    }
}
