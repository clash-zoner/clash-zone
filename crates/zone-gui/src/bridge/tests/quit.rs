//! Quitting (`specs/Quit.tla`): on a signal, the worker waits for the window to save its drafts
//! and stop it, unless the window does not; a quit the app did not start keeps to its deadline.

use std::time::{Duration, Instant};

use tokio::sync::{mpsc::unbounded_channel, watch};
use zone_core::{AppPaths, CoreSettings, CoreState, ProfileStore, Settings, UiSettings};

use super::{Answers, FakeCore, ONE_EMPTY_SNAPSHOT, Reloads, Window, free_port, start};
use crate::bridge::{
    BridgeThread, Command, Commands, Event, SettingsChange, WindowRequest, run_until_abandoned,
    stop::{Lifecycle, SIGNAL_GRACE},
};

const NO_PROXIES: &str = r#"{"proxies":{}}"#;

/// Settings attached to `core`, saved in `paths`.
fn attached_to(core: &FakeCore, paths: &AppPaths) -> Settings {
    let settings = Settings {
        core: CoreSettings {
            source: core.attached(),
            mixed_port: free_port(),
            ..CoreSettings::default()
        },
        ..Settings::default()
    };
    settings.save(&paths.settings_file()).unwrap();
    settings
}

/// Take in the worker's events up to the first that is `wanted`; whether it came before the
/// worker went away.
async fn heard(window: &mut Window, wanted: impl Fn(&Event) -> bool) -> bool {
    loop {
        match window.events.recv().await {
            Some(event) if wanted(&event) => return true,
            Some(_) => {}
            None => return false,
        }
    }
}

/// SIGTERM while the window holds a draft: the window hears the quit, a moment later saves the
/// draft and stops the worker, as `Shell::quit` does, and the draft is on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_keeps_the_draft_the_window_saves_as_it_quits() {
    let core = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = attached_to(&core, &paths);
    let drafted = Settings {
        ui: UiSettings {
            accent: Some("#123456".into()),
            ..settings.ui.clone()
        },
        ..settings.clone()
    };
    let (worker, mut window) = start(&paths).await;
    let script = async {
        heard(&mut window, |event| {
            matches!(event, Event::Core(CoreState::Attached { .. }))
        })
        .await;
        window.signals.send(()).unwrap();
        heard(&mut window, |event| {
            *event == Event::Window(WindowRequest::Quit)
        })
        .await;
        // The main thread is busy for a moment before it handles the quit.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: drafted.clone(),
            })));
        let _ = window.lifecycle.send(Lifecycle::Stopping);
        heard(&mut window, |event| *event == Event::Stopped).await
    };
    let (finished, stopped) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            stopped,
            Settings::load(&paths.settings_file()).unwrap()
        ),
        (true, true, drafted)
    );
}

/// A quit while the core is handed a profile it then refuses: the stop waits for the activation,
/// which puts the profile that was active back, rather than leaving the refused one active for the
/// next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quit_during_an_activation_lets_it_roll_back() {
    let core = FakeCore::answering(Answers {
        proxies: NO_PROXIES,
        delay_after: Duration::ZERO,
        version_after: Duration::ZERO,
        data_after: Duration::ZERO,
        mixed_port: None,
        reloads: Reloads::RefusedAfter(Duration::from_secs(1)),
        snapshots: ONE_EMPTY_SNAPSHOT,
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    attached_to(&core, &paths);
    let profiles = ProfileStore::open(paths.clone()).unwrap();
    let refused = profiles
        .add_local(
            "Refused",
            "proxies:\n  - { name: node, type: direct }\nrules:\n  - MATCH,node\n",
        )
        .unwrap()
        .id;
    let (worker, mut window) = start(&paths).await;
    let script = async {
        heard(&mut window, |event| {
            matches!(event, Event::Core(CoreState::Attached { .. }))
        })
        .await;
        window
            .commands
            .send(Command::ActivateProfile(refused))
            .unwrap();
        while !core
            .asked()
            .iter()
            .any(|asked| asked == "/configs?force=true")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = window.lifecycle.send(Lifecycle::Stopping);
        heard(&mut window, |event| *event == Event::Stopped).await
    };
    let (finished, stopped) = tokio::join!(worker, script);
    assert_eq!(
        (
            finished.is_ok(),
            stopped,
            ProfileStore::open(paths.clone()).unwrap().active()
        ),
        (true, true, None)
    );
}

/// A window that does not act on the quit a signal asks of it.
#[derive(Clone, Copy)]
enum Unanswered {
    /// Its main thread is stuck.
    Stuck,
    /// Its main thread is stuck, and a second signal comes.
    SecondSignal,
    /// Its event loop is gone.
    Gone,
}

/// SIGTERM that the window does not act on: how long the worker took to stop and end.
async fn stopped_without_the_window(window_is: Unanswered) -> Duration {
    let core = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    attached_to(&core, &paths);
    let (worker, mut window) = start(&paths).await;
    // The window stays until the worker has ended: a stop sender dropped would stop it too.
    let script = async move {
        heard(&mut window, |event| {
            matches!(event, Event::Core(CoreState::Attached { .. }))
        })
        .await;
        match window_is {
            Unanswered::Gone => window.events.close(),
            Unanswered::Stuck | Unanswered::SecondSignal => {}
        }
        let signalled = Instant::now();
        window.signals.send(()).unwrap();
        match window_is {
            Unanswered::SecondSignal => {
                heard(&mut window, |event| {
                    *event == Event::Window(WindowRequest::Quit)
                })
                .await;
                window.signals.send(()).unwrap();
            }
            Unanswered::Stuck | Unanswered::Gone => {}
        }
        (signalled, window)
    };
    let (finished, (signalled, _window)) = tokio::join!(worker, script);
    assert!(finished.is_ok());
    signalled.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_the_window_does_not_act_on_stops_the_worker_after_the_grace() {
    let took = stopped_without_the_window(Unanswered::Stuck).await;
    assert_eq!(
        (took >= SIGNAL_GRACE, took < SIGNAL_GRACE * 2),
        (true, true),
        "{took:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_signal_stops_the_worker_at_once() {
    let took = stopped_without_the_window(Unanswered::SecondSignal).await;
    assert!(took < SIGNAL_GRACE / 2, "{took:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_with_no_window_left_stops_the_worker_at_once() {
    let took = stopped_without_the_window(Unanswered::Gone).await;
    assert!(took < SIGNAL_GRACE / 2, "{took:?}");
}

/// The last resort of a quit the app did not start blocks the main thread no longer than its
/// deadline, all told: for a worker that ignores the stop, and a runtime slow to end once
/// abandoned.
#[test]
fn the_last_resort_of_a_quit_keeps_to_its_deadline() {
    let (commands, _received) = unbounded_channel();
    let (lifecycle, abandon) = watch::channel(Lifecycle::Running);
    let (ending, ended) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let _ending = ending;
        let work = async {
            // A blocking call the runtime waits out as it ends, up to its ABANDON_GRACE.
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(2)));
            std::future::pending::<()>().await
        };
        run_until_abandoned(work, abandon).unwrap();
    });
    let mut bridge = BridgeThread {
        commands: Commands {
            commands,
            lifecycle,
        },
        ended,
        thread: Some(thread),
    };
    let deadline = Duration::from_millis(500);
    let asked = Instant::now();
    bridge.stop_within(deadline);
    let waited = asked.elapsed();
    assert!(waited < deadline + Duration::from_millis(200), "{waited:?}");
}

/// A clear of the statistics confirmed as the app quits is done before the totals are written the
/// last time: the days the user asked to forget are gone, not written back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clear_confirmed_as_the_app_quits_forgets_the_statistics() {
    let core = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    attached_to(&core, &paths);
    std::fs::create_dir_all(paths.stats_dir()).unwrap();
    // Yesterday's, which every retention keeps as the app starts.
    let day_file = paths.stats_dir().join(format!(
        "{}.json",
        jiff::ZonedDateTime::now().date().yesterday().unwrap()
    ));
    std::fs::write(&day_file, r#"{"version":1}"#).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        heard(&mut window, |event| {
            matches!(event, Event::Core(CoreState::Attached { .. }))
        })
        .await;
        let kept_at_start = day_file.exists();
        window.signals.send(()).unwrap();
        heard(&mut window, |event| {
            *event == Event::Window(WindowRequest::Quit)
        })
        .await;
        let _ = window.commands.send(Command::ClearStats);
        let _ = window.lifecycle.send(Lifecycle::Stopping);
        (
            kept_at_start,
            heard(&mut window, |event| *event == Event::Stopped).await,
        )
    };
    let (finished, (kept_at_start, stopped)) = tokio::join!(worker, script);
    let left: Vec<String> = std::fs::read_dir(paths.stats_dir())
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (finished.is_ok(), kept_at_start, stopped, left),
        (true, true, true, Vec::<String>::new())
    );
}

/// A shorter retention saved as the app quits holds for the last write: the days it no longer
/// keeps are gone, not left on disk until the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shorter_retention_saved_as_the_app_quits_deletes_the_older_days() {
    let core = FakeCore::start(NO_PROXIES, Duration::ZERO).await;
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let settings = attached_to(&core, &paths);
    let mut week = settings.clone();
    week.core.stats.keep = zone_core::Keep::Week;
    std::fs::create_dir_all(paths.stats_dir()).unwrap();
    // Twenty days back: kept for a month, not for a week.
    let day_file = paths.stats_dir().join(format!(
        "{}.json",
        jiff::ZonedDateTime::now()
            .date()
            .checked_sub(jiff::Span::new().days(20))
            .unwrap()
    ));
    std::fs::write(&day_file, r#"{"version":1}"#).unwrap();
    let (worker, mut window) = start(&paths).await;
    let script = async {
        heard(&mut window, |event| {
            matches!(event, Event::Core(CoreState::Attached { .. }))
        })
        .await;
        let kept_at_start = day_file.exists();
        window.signals.send(()).unwrap();
        heard(&mut window, |event| {
            *event == Event::Window(WindowRequest::Quit)
        })
        .await;
        let _ = window
            .commands
            .send(Command::SaveSettings(Box::new(SettingsChange {
                base: settings.clone(),
                next: week.clone(),
            })));
        let _ = window.lifecycle.send(Lifecycle::Stopping);
        (
            kept_at_start,
            heard(&mut window, |event| *event == Event::Stopped).await,
        )
    };
    let (finished, (kept_at_start, stopped)) = tokio::join!(worker, script);
    assert_eq!(
        (finished.is_ok(), kept_at_start, stopped, day_file.exists()),
        (true, true, true, false)
    );
}
