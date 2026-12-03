use std::{
    fs::Metadata,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::process::Command;

#[cfg(test)]
mod tests;

/// How long `mihomo -t` may take. It normally returns in milliseconds, but a config that names a
/// geo database the core home lacks makes it download one first.
const VALIDATION_TIMEOUT: Duration = Duration::from_secs(60);

/// Why a config was not accepted.
#[derive(Debug, thiserror::Error)]
pub enum ValidationError {
    /// mihomo would create a default config at a missing path and report success, so the file is
    /// checked before it is handed over.
    #[error("config file {} does not exist or is not a regular file", .0.display())]
    ConfigMissing(PathBuf),
    #[error("core home {} is not a directory", .0.display())]
    HomeMissing(PathBuf),
    #[error("could not run {}: {source}", binary.display())]
    Spawn { binary: PathBuf, source: io::Error },
    #[error("mihomo did not finish checking the config within {} seconds", VALIDATION_TIMEOUT.as_secs())]
    TimedOut,
    /// mihomo ran and refused the config; `message` is its own error text.
    #[error("mihomo rejected the config: {message}")]
    Rejected { message: String },
}

/// Ask mihomo whether it accepts `file` by running `<binary> -d <core_home> -f <file> -t`.
///
/// The check parses the config and builds its rules and proxies without starting the core or
/// binding any port. It can still fetch geo databases into `core_home` when the config needs
/// them, which is why it has a timeout.
#[tracing::instrument(
    level = "debug",
    skip_all,
    fields(binary = %binary.display(), file = %file.display())
)]
pub async fn validate(binary: &Path, core_home: &Path, file: &Path) -> Result<(), ValidationError> {
    tokio::fs::metadata(file)
        .await
        .ok()
        .filter(Metadata::is_file)
        .ok_or_else(|| ValidationError::ConfigMissing(file.to_owned()))?;
    tokio::fs::metadata(core_home)
        .await
        .ok()
        .filter(Metadata::is_dir)
        .ok_or_else(|| ValidationError::HomeMissing(core_home.to_owned()))?;
    let output = tokio::time::timeout(
        VALIDATION_TIMEOUT,
        Command::new(binary)
            .arg("-d")
            .arg(core_home)
            .arg("-f")
            .arg(file)
            .arg("-t")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| ValidationError::TimedOut)?
    .map_err(|source| ValidationError::Spawn {
        binary: binary.to_owned(),
        source,
    })?;
    match output.status.success() {
        true => Ok(()),
        false => Err(ValidationError::Rejected {
            // mihomo logs to stdout, but a crash prints to stderr.
            message: failure_message(
                &[&output.stdout, &output.stderr]
                    .map(|bytes| String::from_utf8_lossy(bytes))
                    .join("\n"),
            )
            .unwrap_or_else(|| output.status.to_string()),
        }),
    }
}

/// mihomo's own error text from the output of a failed run.
///
/// mihomo logs through logrus' text format, one record per line, so a failure reads
/// `time="…" level=error msg="rules[0] [MATCH,X] error: proxy [X] not found"`. The messages of the
/// error records are what the user needs; anything else (a panic trace, a changed format) is
/// returned whole. `None` when there was no output at all.
fn failure_message(output: &str) -> Option<String> {
    let errors = output.lines().filter_map(logged_error).collect::<Vec<_>>();
    match (errors.is_empty(), output.trim()) {
        (false, _) => Some(errors.join("\n")),
        (true, "") => None,
        (true, raw) => Some(raw.to_owned()),
    }
}

/// The unquoted `msg` of a logrus record at error severity or worse.
fn logged_error(line: &str) -> Option<String> {
    let (level, fields) = line.split_once(" level=")?.1.split_once(' ')?;
    let message = fields.strip_prefix("msg=")?;
    match (level, message.strip_prefix('"')) {
        ("error" | "fatal" | "panic", Some(quoted)) => {
            let mut chars = quoted.chars();
            let mut text = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => text.extend(chars.next().map(|escaped| match escaped {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    })),
                    plain => text.push(plain),
                }
            }
            Some(text)
        }
        ("error" | "fatal" | "panic", None) => message.split(' ').next().map(str::to_owned),
        _ => None,
    }
}
