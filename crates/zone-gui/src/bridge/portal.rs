//! The shortcuts on Wayland: a session of the desktop's GlobalShortcuts portal holds them.
//!
//! One task owns the portal and takes each change of the shortcuts in turn. A change closes the
//! session that holds the old shortcuts, and waits for that, before a new session binds the new
//! ones. Nothing else would release them: ashpd sends no `Close` when a session is dropped, and
//! keeps its connection to the bus, whose end would close the session, until the app exits.
//!
//! The portal reports the presses of all of the app's sessions with one signal, so only those of
//! the session open now count.

use std::{future::Future, time::Duration};

use futures_util::{StreamExt as _, stream::BoxStream};
use rust_i18n::t;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::hotkeys::{Action, Report};

/// How long a change waits for the portal to close the old session before it opens the next.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// A press of a shortcut, as the portal reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Press {
    /// The handle of the session that bound the shortcut.
    pub(super) session: String,
    /// The id the shortcut was bound with ([`Action::id`]).
    pub(super) shortcut: String,
}

/// The GlobalShortcuts portal as [`serve`] uses it: ashpd's, or a stand-in in tests.
///
/// A session holds the shortcuts bound in it until [`ShortcutsPortal::close`] closes it; an
/// implementation does not close it on drop. [`ShortcutsPortal::presses`] reports the presses of
/// every session, each with its session's [`ShortcutsPortal::handle`], so the caller tells the
/// sessions apart.
pub(super) trait ShortcutsPortal: Send + Sync + 'static {
    type Session: Send + Sync;
    type Error: std::fmt::Display + Send;

    /// The presses of the shortcuts of all sessions, from now on.
    fn presses(
        &self,
    ) -> impl Future<Output = Result<BoxStream<'static, Press>, Self::Error>> + Send;

    /// Open a session, which holds no shortcuts yet.
    fn open(&self) -> impl Future<Output = Result<Self::Session, Self::Error>> + Send;

    /// The handle the session's presses carry.
    fn handle(session: &Self::Session) -> &str;

    /// Bind `shortcuts` in `session`. The desktop may ask the user first, so it can take as long
    /// as the user does.
    fn bind(
        &self,
        session: &Self::Session,
        shortcuts: &[(Action, String)],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Close `session`, which releases its shortcuts and ends a question to the user about them.
    fn close(&self, session: Self::Session)
    -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Hold the shortcuts of each change from `changes` in turn, and report the presses of those held
/// now to `reports`. Once `changes` is gone the session open is closed and this ends.
pub(super) async fn serve<P: ShortcutsPortal>(
    portal: P,
    mut changes: UnboundedReceiver<Vec<(Action, String)>>,
    reports: UnboundedSender<Report>,
) {
    let mut presses = match portal.presses().await {
        Ok(presses) => presses,
        Err(error) => return tracing::warn!(%error, "global shortcuts are unavailable"),
    };
    let mut wanted = changes.recv().await;
    while let Some(shortcuts) = wanted {
        let mut session = None;
        // Open, bind and pass the presses on until the next change, which can come while the
        // desktop still asks the user. A session that failed to bind ends here and is closed.
        let held = async {
            if shortcuts.is_empty() {
                return;
            }
            let open = match portal.open().await {
                Ok(open) => session.insert(open),
                Err(error) => return tracing::warn!(%error, "global shortcuts are unavailable"),
            };
            if let Err(error) = portal.bind(open, &shortcuts).await {
                return tracing::warn!(%error, "global shortcuts not bound");
            }
            let handle = P::handle(open);
            while let Some(press) = presses.next().await {
                if press.session == handle
                    && let Some(action) = Action::from_id(&press.shortcut)
                {
                    let _ = reports.send(Report::Pressed(action));
                }
            }
        };
        let next = tokio::select! {
            next = changes.recv() => Some(next),
            () = held => None,
        };
        if let Some(session) = session {
            match tokio::time::timeout(CLOSE_WAIT, portal.close(session)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "global shortcuts not released"),
                Err(_) => tracing::warn!("the portal took too long to release global shortcuts"),
            }
        }
        wanted = match next {
            Some(next) => next,
            None => changes.recv().await,
        };
    }
}

impl Action {
    /// The id the portal knows the shortcut by.
    const fn id(self) -> &'static str {
        match self {
            Self::ToggleWindow => "toggle-window",
            Self::ToggleSystemProxy => "toggle-system-proxy",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    /// What the portal's consent dialog calls the shortcut.
    fn description(self) -> String {
        match self {
            Self::ToggleWindow => t!("hotkey.toggle_window").into(),
            Self::ToggleSystemProxy => t!("hotkey.toggle_system_proxy").into(),
        }
    }
}

/// `Ctrl+Alt+P` in the portal's trigger syntax: `CTRL+ALT+p` (modifiers upper-case, `LOGO` for
/// the Super key, keys as XKB names).
fn portal_trigger(accelerator: &str) -> String {
    accelerator
        .split('+')
        .map(str::trim)
        .map(|token| match token.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => "CTRL".to_owned(),
            "ALT" | "OPTION" => "ALT".to_owned(),
            "SHIFT" => "SHIFT".to_owned(),
            "SUPER" | "META" | "CMD" | "COMMAND" | "LOGO" => "LOGO".to_owned(),
            _ if token.chars().count() == 1 => token.to_ascii_lowercase(),
            _ => token.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// A session of the desktop's portal, with the handle its presses carry.
pub(super) struct DesktopSession {
    session: ashpd::desktop::Session<ashpd::desktop::global_shortcuts::GlobalShortcuts>,
    handle: String,
}

impl ShortcutsPortal for ashpd::desktop::global_shortcuts::GlobalShortcuts {
    type Session = DesktopSession;
    type Error = ashpd::Error;

    async fn presses(&self) -> Result<BoxStream<'static, Press>, ashpd::Error> {
        Ok(self
            .receive_activated()
            .await?
            .map(|press| Press {
                session: press.session_handle().as_str().to_owned(),
                shortcut: press.shortcut_id().to_owned(),
            })
            .boxed())
    }

    async fn open(&self) -> Result<DesktopSession, ashpd::Error> {
        let session = self
            .create_session(ashpd::desktop::CreateSessionOptions::default())
            .await?;
        // ashpd keeps the session's object path to itself, but serializes the session as it.
        let handle = serde_json::to_value(&session)
            .ok()
            .and_then(|path| path.as_str().map(str::to_owned));
        match handle {
            Some(handle) => Ok(DesktopSession { session, handle }),
            None => {
                let _ = session.close().await;
                Err(ashpd::Error::ParseError(
                    "the handle of a global shortcuts session",
                ))
            }
        }
    }

    fn handle(session: &DesktopSession) -> &str {
        &session.handle
    }

    async fn bind(
        &self,
        session: &DesktopSession,
        shortcuts: &[(Action, String)],
    ) -> Result<(), ashpd::Error> {
        use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, NewShortcut};

        let shortcuts: Vec<NewShortcut> = shortcuts
            .iter()
            .map(|(action, accelerator)| {
                NewShortcut::new(action.id(), action.description())
                    .preferred_trigger(portal_trigger(accelerator).as_str())
            })
            .collect();
        self.bind_shortcuts(
            &session.session,
            &shortcuts,
            None,
            BindShortcutsOptions::default(),
        )
        .await?
        .response()
        .map(drop)
    }

    async fn close(&self, session: DesktopSession) -> Result<(), ashpd::Error> {
        session.session.close().await
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    #[test]
    fn portal_triggers() {
        assert_eq!(
            ["Ctrl+Alt+P", "super+shift+F5", "Control + Option + k"].map(portal_trigger),
            ["CTRL+ALT+p", "LOGO+SHIFT+F5", "CTRL+ALT+k"].map(String::from)
        );
    }

    /// What the stand-in portal was asked, in order.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Asked {
        Open(String),
        Bind(String, Vec<(Action, String)>),
        /// A close, once it is done.
        Closed(String),
    }

    /// A stand-in for the desktop's portal. Its sessions are named in the order they open; the
    /// user never answers about the shortcuts of a session in `unanswered`; a close takes a while.
    struct StandIn {
        asked: Arc<Mutex<Vec<Asked>>>,
        presses: Mutex<Option<UnboundedReceiver<Press>>>,
        unanswered: Vec<String>,
    }

    impl ShortcutsPortal for StandIn {
        type Session = String;
        type Error = String;

        async fn presses(&self) -> Result<BoxStream<'static, Press>, String> {
            let presses = self.presses.lock().unwrap().take();
            presses
                .map(|presses| {
                    futures_util::stream::unfold(presses, |mut presses| async move {
                        presses.recv().await.map(|press| (press, presses))
                    })
                    .boxed()
                })
                .ok_or_else(|| "presses asked for twice".to_owned())
        }

        async fn open(&self) -> Result<String, String> {
            let mut asked = self.asked.lock().unwrap();
            let opened = asked
                .iter()
                .filter(|asked| matches!(asked, Asked::Open(_)))
                .count();
            let session = format!("/session/{}", opened + 1);
            asked.push(Asked::Open(session.clone()));
            Ok(session)
        }

        fn handle(session: &String) -> &str {
            session
        }

        async fn bind(
            &self,
            session: &String,
            shortcuts: &[(Action, String)],
        ) -> Result<(), String> {
            self.asked
                .lock()
                .unwrap()
                .push(Asked::Bind(session.clone(), shortcuts.to_vec()));
            match self.unanswered.contains(session) {
                true => std::future::pending().await,
                false => Ok(()),
            }
        }

        async fn close(&self, session: String) -> Result<(), String> {
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.asked.lock().unwrap().push(Asked::Closed(session));
            Ok(())
        }
    }

    /// Wait, up to 5 s, until the portal was asked `count` things.
    async fn asked_for(asked: &Mutex<Vec<Asked>>, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while asked.lock().unwrap().len() < count && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Each change closes the session of the shortcuts before it, and waits for that, before it
    /// opens the next: also when the shortcuts are cleared, when the user was still asked about
    /// them, and when the shortcuts are dropped. A press from a session closed before counts for
    /// nothing, though its shortcut's id is that of one bound now.
    #[tokio::test]
    async fn a_change_closes_the_old_session_first_and_only_the_open_one_is_heard() {
        let (press, presses) = unbounded_channel();
        let asked = Arc::default();
        let portal = StandIn {
            asked: Arc::clone(&asked),
            presses: Mutex::new(Some(presses)),
            unanswered: vec!["/session/3".into()],
        };
        let (changes, changed) = unbounded_channel();
        let (reports, mut reported) = unbounded_channel();
        let served = tokio::spawn(serve(portal, changed, reports));
        let window = |keys: &str| vec![(Action::ToggleWindow, keys.to_owned())];
        let both = vec![
            (Action::ToggleWindow, "Ctrl+Alt+Q".to_owned()),
            (Action::ToggleSystemProxy, "Ctrl+Alt+X".to_owned()),
        ];
        changes.send(window("Ctrl+Alt+P")).unwrap();
        asked_for(&asked, 2).await;
        changes.send(both.clone()).unwrap();
        asked_for(&asked, 5).await;
        let pressed = |session: &str, action: Action| Press {
            session: session.into(),
            shortcut: action.id().into(),
        };
        press
            .send(pressed("/session/1", Action::ToggleWindow))
            .unwrap();
        press
            .send(pressed("/session/2", Action::ToggleSystemProxy))
            .unwrap();
        let heard = tokio::time::timeout(Duration::from_secs(5), reported.recv())
            .await
            .ok()
            .flatten();
        changes.send(Vec::new()).unwrap();
        asked_for(&asked, 6).await;
        changes.send(window("Ctrl+Alt+P")).unwrap();
        asked_for(&asked, 8).await;
        changes.send(window("Ctrl+Alt+Q")).unwrap();
        asked_for(&asked, 11).await;
        drop(changes);
        let ended = tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .is_ok();
        let session = |number: u8| format!("/session/{number}");
        assert_eq!(
            (
                heard,
                reported.try_recv().ok(),
                asked.lock().unwrap().clone(),
                ended,
            ),
            (
                Some(Report::Pressed(Action::ToggleSystemProxy)),
                None,
                vec![
                    Asked::Open(session(1)),
                    Asked::Bind(session(1), window("Ctrl+Alt+P")),
                    Asked::Closed(session(1)),
                    Asked::Open(session(2)),
                    Asked::Bind(session(2), both),
                    Asked::Closed(session(2)),
                    Asked::Open(session(3)),
                    Asked::Bind(session(3), window("Ctrl+Alt+P")),
                    Asked::Closed(session(3)),
                    Asked::Open(session(4)),
                    Asked::Bind(session(4), window("Ctrl+Alt+Q")),
                    Asked::Closed(session(4)),
                ],
                true,
            )
        );
    }
}
