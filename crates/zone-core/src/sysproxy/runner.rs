use std::{fmt, future::Future, process::Stdio, time::Duration};

use tokio::time;

use super::SysProxyError;

/// Longest any desktop tool may run; `gsettings` without a session bus can otherwise hang.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// A program and its arguments; never run through a shell, so arguments need no quoting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

impl Command {
    pub fn new<A: Into<String>>(program: &str, args: impl IntoIterator<Item = A>) -> Self {
        Self {
            program: program.to_owned(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.program)?;
        self.args.iter().try_for_each(|arg| write!(f, " {arg}"))
    }
}

/// Runs the desktop tools the backends drive.
///
/// The real implementation is [`ProcessRunner`]; tests substitute a fake that records the
/// commands and returns canned output.
pub trait CommandRunner: Send + Sync {
    /// Runs `command` to completion and returns its standard output. A non-zero exit status, a
    /// missing program and a timeout are all errors.
    fn run(&self, command: &Command) -> impl Future<Output = Result<String, SysProxyError>> + Send;
}

/// Runs commands as child processes of this one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessRunner {
    env: Vec<(String, String)>,
}

impl ProcessRunner {
    /// Runs every command with these variables set on top of this process's environment.
    ///
    /// Tests use it to point `gsettings` at a throwaway keyfile instead of the user's settings.
    pub fn with_env<K: Into<String>, V: Into<String>>(
        env: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        Self {
            env: env
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        }
    }
}

impl CommandRunner for ProcessRunner {
    #[tracing::instrument(level = "debug", skip_all, fields(command = %command))]
    async fn run(&self, command: &Command) -> Result<String, SysProxyError> {
        let child = tokio::process::Command::new(&command.program)
            .args(&command.args)
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = match time::timeout(COMMAND_TIMEOUT, child).await {
            Ok(Ok(output)) => output,
            Ok(Err(source)) => {
                return Err(SysProxyError::Spawn {
                    program: command.program.clone(),
                    source,
                });
            }
            Err(_elapsed) => {
                return Err(SysProxyError::Timeout {
                    command: command.to_string(),
                });
            }
        };
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            false => Err(SysProxyError::CommandFailed {
                command: command.to_string(),
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            }),
        }
    }
}

#[cfg(test)]
pub(super) mod fake {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use super::*;

    /// Records every command and answers from canned replies; anything unlisted prints nothing.
    #[derive(Debug, Clone, Default)]
    pub struct FakeRunner {
        replies: Arc<HashMap<Command, String>>,
        calls: Arc<Mutex<Vec<Command>>>,
    }

    impl FakeRunner {
        pub fn new(replies: impl IntoIterator<Item = (Command, &'static str)>) -> Self {
            Self {
                replies: Arc::new(
                    replies
                        .into_iter()
                        .map(|(command, stdout)| (command, stdout.to_owned()))
                        .collect(),
                ),
                calls: Arc::default(),
            }
        }

        /// Takes the commands run so far.
        pub fn take_calls(&self) -> Vec<Command> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl CommandRunner for FakeRunner {
        async fn run(&self, command: &Command) -> Result<String, SysProxyError> {
            self.calls.lock().unwrap().push(command.clone());
            Ok(self.replies.get(command).cloned().unwrap_or_default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_stdout_and_passes_env() {
        let runner = ProcessRunner::with_env([("CLASH_ZONE_TEST", "42")]);
        let command = Command::new("sh", ["-c", "printf %s \"$CLASH_ZONE_TEST\""]);
        assert_eq!(runner.run(&command).await.unwrap(), "42");
    }

    #[tokio::test]
    async fn non_zero_exit_reports_status_and_stderr() {
        let command = Command::new("sh", ["-c", "echo nope >&2; exit 3"]);
        let error = ProcessRunner::default().run(&command).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "`sh -c echo nope >&2; exit 3` failed (exit status: 3): nope"
        );
    }

    #[tokio::test]
    async fn missing_program_is_a_spawn_error() {
        let command = Command::new("clash-zone-no-such-tool", ["--version"]);
        let error = ProcessRunner::default().run(&command).await.unwrap_err();
        assert!(
            matches!(error, SysProxyError::Spawn { program, .. } if program == "clash-zone-no-such-tool")
        );
    }
}
