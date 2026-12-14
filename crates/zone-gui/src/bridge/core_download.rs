//! Downloading the core when the user asks for it (`zone_core`'s core download).
//!
//! A download runs as a task of its own, so the worker goes on taking commands, a cancel among
//! them, and a quit drops it without waiting: what it fetched stages under names of its own until
//! it is installed, and goes with it. Its news, how far it has come and then what it fetched, goes
//! through the worker's loop ([`Worker::on_core_fetched`]), which passes on the running download's
//! only: a cancelled one's comes late, and is dropped with what it staged. The loop installs a
//! core and runs it as a critical step, as it does a change of the core's source.
//!
//! A core whose checksum could not be checked does not run before the user confirms it: it waits
//! there, unpacked, and is run for its version and the runtime config only once confirmed, by a
//! task of its own again.
//!
//! It goes the way the settings say: through their mirror and proxy, and without a proxy directly,
//! then through the running core's mixed port, or directly only when no session runs.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};
use zone_core::{
    AppPaths, CheckedCore, Checksum, CoreSettings, CoreSource, CoreVersion, DownloadProgress,
    DownloadSource, FetchRoute, InstalledCore, Settings, StagedCore, TookOver, core_release,
    download_core, latest_core, local_cores,
};

use super::{
    protocol::{Afterwards, Command, Data, DownloadState, Event, Severity},
    worker::Worker,
};

/// News of a download task for the worker's loop, tagged with the download it is of.
pub(super) struct Fetched {
    id: u64,
    news: News,
}

enum News {
    /// How far it has come, for the window.
    State(DownloadState),
    Done(Result<Outcome, String>),
}

enum Outcome {
    /// Run for its version and the runtime config, ready to install.
    Checked(CheckedCore),
    /// Unpacked, never run, and with no checksum to trust it by: for the user to confirm.
    Unverified(StagedCore),
    /// The downloaded copy is the latest release already.
    UpToDate(CoreVersion),
}

/// Sends a download task's news to the worker's loop.
#[derive(Clone)]
struct Report {
    id: u64,
    fetched: UnboundedSender<Fetched>,
}

impl Report {
    fn state(&self, state: DownloadState) {
        let _ = self.fetched.send(Fetched {
            id: self.id,
            news: News::State(state),
        });
    }
}

/// This worker's core download: the one running, or the one waiting for the user.
pub(super) struct CoreDownloads {
    fetched: UnboundedSender<Fetched>,
    running: Option<Running>,
    waiting: Option<Waiting>,
    /// The id of the next download task, which tells its news from a cancelled one's.
    next: u64,
}

/// A download task; dropped, it is aborted.
struct Running {
    id: u64,
    afterwards: Afterwards,
    task: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A download whose checksum could not be checked, until the user confirms or cancels it.
struct Waiting {
    staged: StagedCore,
    afterwards: Afterwards,
}

/// What a download put in place of the downloaded copy before it.
enum Replaced<'a> {
    File(&'a InstalledCore),
    /// Nothing: that copy is the latest release already.
    Nothing,
}

impl CoreDownloads {
    /// Downloads that hand their news to `fetched`.
    pub(super) fn new(fetched: UnboundedSender<Fetched>) -> Self {
        Self {
            fetched,
            running: None,
            waiting: None,
            next: 0,
        }
    }

    /// Stop the download, or drop the one waiting.
    pub(super) fn cancel(&mut self) {
        self.running = None;
        self.waiting = None;
    }

    /// Run what `work` makes of its report as the download, which a cancel or a quit aborts.
    fn start<Work>(&mut self, afterwards: Afterwards, work: impl FnOnce(Report) -> Work)
    where
        Work: Future<Output = Result<Outcome, String>> + Send + 'static,
    {
        let report = Report {
            id: self.next,
            fetched: self.fetched.clone(),
        };
        self.next += 1;
        let done = report.clone();
        let work = work(report);
        let task = tokio::spawn(async move {
            let outcome = work.await;
            let _ = done.fetched.send(Fetched {
                id: done.id,
                news: News::Done(outcome),
            });
        });
        self.running = Some(Running {
            id: self.next - 1,
            afterwards,
            task,
        });
    }
}

impl Worker {
    /// Run `command` when it is about the core download; any other is handed back to run. None
    /// needs a core: a download is how a home without one gets one.
    pub(super) async fn handle_core_download(&mut self, command: Command) -> Option<Command> {
        match command {
            Command::DownloadCore(afterwards) => self.start_download(afterwards).await,
            // Trusted now: run for its version and the runtime config, then installed.
            Command::ConfirmUnverifiedCore => {
                if let Some(Waiting { staged, afterwards }) = self.downloads.waiting.take() {
                    let paths = self.paths.clone();
                    self.downloads.start(afterwards, move |report| async move {
                        report.state(DownloadState::Verifying);
                        staged
                            .check(&paths)
                            .await
                            .map(Outcome::Checked)
                            .map_err(|error| error.to_string())
                    });
                }
            }
            Command::CancelCoreDownload => {
                self.downloads.cancel();
                self.send(Event::CoreDownload(DownloadState::Idle));
            }
            command => return Some(command),
        }
        None
    }

    /// Start a download, unless one runs or waits: a second click joins it, and asks it to run
    /// the core it installs if the first did not.
    async fn start_download(&mut self, afterwards: Afterwards) {
        match (&mut self.downloads.running, &mut self.downloads.waiting) {
            (
                Some(Running {
                    afterwards: joined, ..
                }),
                _,
            )
            | (
                None,
                Some(Waiting {
                    afterwards: joined, ..
                }),
            ) => {
                if afterwards == Afterwards::UseIt {
                    *joined = Afterwards::UseIt;
                }
                return;
            }
            (None, None) => {}
        }
        let source = match self.download_source().await {
            Ok(source) => source,
            Err(reason) => return self.send(Event::CoreDownload(DownloadState::Failed(reason))),
        };
        let paths = self.paths.clone();
        self.downloads.start(afterwards, move |report| async move {
            fetch(&paths, &source, &report).await
        });
    }

    /// Take a download's news, the running one's only: pass on how far it has come, install a
    /// checked core, or wait for the user to confirm one whose checksum could not be checked.
    pub(super) async fn on_core_fetched(&mut self, fetched: Fetched) {
        let afterwards = match &self.downloads.running {
            Some(running) if running.id == fetched.id => running.afterwards,
            Some(_) | None => return,
        };
        let outcome = match fetched.news {
            News::State(state) => return self.send(Event::CoreDownload(state)),
            News::Done(outcome) => outcome,
        };
        self.downloads.running = None;
        match outcome {
            Err(reason) => self.send(Event::CoreDownload(DownloadState::Failed(reason))),
            Ok(Outcome::UpToDate(version)) => {
                let used = match afterwards {
                    Afterwards::UseIt => self.run_downloaded(Replaced::Nothing).await,
                    Afterwards::KeepCurrent => Ok(()),
                };
                self.send(Event::CoreDownload(match used {
                    Ok(()) => DownloadState::UpToDate { version },
                    Err(reason) => DownloadState::Failed(reason),
                }));
            }
            Ok(Outcome::Unverified(staged)) => {
                let version = staged.version().clone();
                self.downloads.waiting = Some(Waiting { staged, afterwards });
                self.send(Event::CoreDownload(DownloadState::NeedsConfirmation {
                    version,
                }));
            }
            Ok(Outcome::Checked(checked)) => self.install_core(checked, afterwards).await,
        }
    }

    /// Put `checked` in place of the downloaded copy, and run it if `afterwards` says so; the
    /// Core settings then show the cores as they are.
    async fn install_core(&mut self, checked: CheckedCore, afterwards: Afterwards) {
        let version = checked.version().clone();
        let installed = {
            let _critical = self.critical.enter().await;
            checked.install(&self.paths)
        };
        let outcome = match (installed, afterwards) {
            (Err(error), _) => Err(error.to_string()),
            (Ok(_), Afterwards::KeepCurrent) => Ok(()),
            (Ok(installed), Afterwards::UseIt) => {
                self.run_downloaded(Replaced::File(&installed)).await
            }
        };
        self.send(Event::CoreDownload(match outcome {
            Ok(()) => DownloadState::Installed { version },
            Err(reason) => DownloadState::Failed(reason),
        }));
        self.refresh(Data::CoreRelease).await;
    }

    /// Run the downloaded core in place of the one running, the settings naming it from now on.
    /// One that does not come up puts back what `replaced` replaced and the core before it.
    ///
    /// With no session the settings file names it, and the session starts on it. If it does not,
    /// the file and the settings go back, and the session starts on them again; the start-failed
    /// screen then says why that one did not start, and the download why this one did not.
    async fn run_downloaded(&mut self, replaced: Replaced<'_>) -> Result<(), String> {
        let source = CoreSource::Managed {
            binary: Some(self.paths.downloaded_core()),
        };
        match self.session.as_mut() {
            Some(session) => {
                match (&replaced, session.settings().core.source == source) {
                    (Replaced::Nothing, true) => return Ok(()),
                    (Replaced::Nothing, false) | (Replaced::File(_), _) => {}
                }
                // The core is replaced: what its tasks measure falls silent first.
                self.core.advance();
                self.feeds.tap.replace_core();
                let ran = {
                    let _critical = self.critical.enter().await;
                    match replaced {
                        Replaced::File(installed) => session.run_downloaded_core(installed).await,
                        Replaced::Nothing => session.use_downloaded_core().await,
                    }
                };
                self.after_settings_change().await;
                match ran {
                    Ok(TookOver::Cleanly) => Ok(()),
                    // The new core runs: the system proxy that did not follow it is told on its
                    // own, and the download is done.
                    Ok(TookOver::ButNotTheSystemProxy(error)) => {
                        self.notice(Severity::Error, error.to_string());
                        Ok(())
                    }
                    Err(error) => Err(error.to_string()),
                }
            }
            None => {
                let file = self.paths.settings_file();
                let previous = Settings::load(&file).map_err(|error| error.to_string())?;
                Settings {
                    core: CoreSettings {
                        source,
                        ..previous.core.clone()
                    },
                    ..previous.clone()
                }
                .save(&file)
                .map_err(|error| error.to_string())?;
                match self.try_start_session().await {
                    Ok(()) => Ok(()),
                    Err(reason) => {
                        tracing::warn!(%reason, "the downloaded core did not start; going back");
                        if let Replaced::File(installed) = replaced
                            && let Err(error) = installed.roll_back(&self.paths)
                        {
                            tracing::warn!(%error, "could not put the previous download back");
                        }
                        if let Err(error) = previous.save(&file) {
                            tracing::warn!(%error, "could not put the settings back");
                        }
                        self.start_session().await;
                        Err(reason)
                    }
                }
            }
        }
    }

    /// Where a download goes now: the settings' mirror and proxy, along the session's route.
    async fn download_source(&self) -> Result<DownloadSource, String> {
        let (settings, route) = match &self.session {
            Some(session) => (
                session.settings().core.download.clone(),
                session.fetch_route().await,
            ),
            None => (
                Settings::load(&self.paths.settings_file())
                    .map_err(|error| error.to_string())?
                    .core
                    .download,
                FetchRoute::Direct,
            ),
        };
        DownloadSource::new(&settings, route).map_err(|error| error.to_string())
    }

    /// Report the cores this machine has, then the latest release's version, from a task of its
    /// own: the lookup may wait on the network for a while.
    pub(super) async fn look_up_cores(&self) {
        let source = self.download_source().await;
        let (paths, events) = (self.paths.clone(), self.events.clone());
        tokio::spawn(async move {
            let _ = events.send(Event::Cores(local_cores(&paths).await));
            let latest = match source {
                Ok(source) => latest_core(&source)
                    .await
                    .map_err(|error| error.to_string()),
                Err(reason) => Err(reason),
            };
            let _ = events.send(Event::LatestCore(latest));
        });
    }
}

/// Download the latest release into `paths`, reporting how far it has come to `report`, and run
/// the core in it for its version and the runtime config when its checksum matched; one without
/// a checksum is left for the user to confirm, never run. A downloaded copy of that release
/// already is kept.
async fn fetch(
    paths: &AppPaths,
    source: &DownloadSource,
    report: &Report,
) -> Result<Outcome, String> {
    let state = |now| report.state(now);
    state(DownloadState::Checking);
    let latest = latest_core(source)
        .await
        .map_err(|error| error.to_string())?;
    if local_cores(paths).await.downloaded == Some(latest.clone()) {
        return Ok(Outcome::UpToDate(latest));
    }
    let release = core_release(source, latest)
        .await
        .map_err(|error| error.to_string())?;
    // A step is a percent, or a MiB when the size is unknown: the window redraws for each. The
    // step shown last, none at first, is shared by the hops a download may go through.
    let shown = AtomicU64::new(u64::MAX);
    let progress = move |progress| match progress {
        DownloadProgress::Receiving { received, total } => {
            let step = match total {
                Some(total @ 1..) => received * 100 / total,
                Some(0) | None => received / (1024 * 1024),
            };
            if shown.swap(step, Ordering::Relaxed) != step {
                state(DownloadState::Downloading { received, total });
            }
        }
        DownloadProgress::Checking => state(DownloadState::Verifying),
    };
    let staged = download_core(source, paths, &release, progress)
        .await
        .map_err(|error| error.to_string())?;
    match staged.checksum() {
        Checksum::Matched => staged
            .check(paths)
            .await
            .map(Outcome::Checked)
            .map_err(|error| error.to_string()),
        Checksum::Unknown => Ok(Outcome::Unverified(staged)),
    }
}
