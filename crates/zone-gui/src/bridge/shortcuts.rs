//! Which shortcuts hold their keys. The X11 grab thread (`bridge::hotkeys`) and the macOS main
//! thread (`crate::menu_bar`) register them the same way: only what changed is registered or
//! released, a shortcut that could not be registered is reported once, and it is tried again
//! whenever the shortcuts are bound again.

use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};
use rust_i18n::t;

use super::hotkeys::Action;

/// Registers and releases the keys of shortcuts for [`Registered::change`]: `global-hotkey`'s
/// manager, or a stand-in in tests.
///
/// An implementation answers a key that another app, or the other shortcut, holds with
/// [`global_hotkey::Error::AlreadyRegistered`], which the user is told apart from other failures.
pub(crate) trait Registrar {
    fn register(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error>;
    fn unregister(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error>;
}

impl Registrar for GlobalHotKeyManager {
    fn register(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error> {
        Self::register(self, hotkey)
    }

    fn unregister(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error> {
        Self::unregister(self, hotkey)
    }
}

/// A shortcut that could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unbound {
    pub(crate) accelerator: String,
    pub(crate) why: Why,
}

/// Why a shortcut could not be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why {
    /// Another app, or the other shortcut, has these keys.
    Taken,
    /// The keys do not parse, or the system refused them: the error's text.
    Failed(String),
}

impl Unbound {
    /// What the user is told about it.
    pub(crate) fn notice(&self) -> String {
        match &self.why {
            Why::Taken => t!("notice.shortcut_taken", shortcut = self.accelerator).into(),
            Why::Failed(reason) => t!(
                "notice.shortcut_failed",
                shortcut = self.accelerator,
                reason = reason
            )
            .into(),
        }
    }
}

/// The keys held, and the shortcuts that could not be registered and have been reported.
#[derive(Debug, Default)]
pub(crate) struct Registered {
    held: Vec<(Action, String, HotKey)>,
    reported: Vec<(Action, String)>,
}

impl Registered {
    /// The action of the shortcut whose keys have the id `global-hotkey` reports a press with.
    pub(crate) fn action(&self, id: u32) -> Option<Action> {
        self.held
            .iter()
            .find(|(_, _, hotkey)| hotkey.id() == id)
            .map(|(action, _, _)| *action)
    }

    /// Hold the keys of `wanted` in place of the ones held now; returns the shortcuts that could
    /// not be registered and were not reported before.
    ///
    /// Keys no longer wanted are released first, so a key that moves to the other action can be
    /// registered for it. Keys that stay are not touched.
    pub(crate) fn change(
        &mut self,
        registrar: &impl Registrar,
        wanted: Vec<(Action, String)>,
    ) -> Vec<Unbound> {
        let (kept, released): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(action, accelerator, _)| {
                wanted
                    .iter()
                    .any(|(other, keys)| other == action && keys == accelerator)
            });
        released.iter().for_each(|(_, accelerator, hotkey)| {
            if let Err(error) = registrar.unregister(*hotkey) {
                tracing::warn!(%accelerator, %error, "shortcut not released");
            }
        });
        // X11: the library queues an ungrab on its X connection without sending it, so a key
        // released and not followed by a grab would stay grabbed. Releasing the last key once
        // more looks the key up first, a round trip that sends what is queued; the ungrab it
        // queues itself is of a key this client no longer grabs, which changes nothing at the
        // display. On macOS releasing a key that is not registered does nothing.
        if let Some((_, _, hotkey)) = released.last() {
            let _ = registrar.unregister(*hotkey);
        }
        self.held = kept;
        self.reported.retain(|reported| wanted.contains(reported));
        let missing: Vec<_> = wanted
            .into_iter()
            .filter(|(action, accelerator)| {
                !self
                    .held
                    .iter()
                    .any(|(other, keys, _)| other == action && keys == accelerator)
            })
            .collect();
        missing
            .into_iter()
            .filter_map(|(action, accelerator)| {
                let registered = accelerator
                    .parse::<HotKey>()
                    .map_err(|error| Why::Failed(error.to_string()))
                    .and_then(|hotkey| {
                        registrar
                            .register(hotkey)
                            .map(|()| hotkey)
                            .map_err(|error| match error {
                                global_hotkey::Error::AlreadyRegistered(_) => Why::Taken,
                                other => Why::Failed(other.to_string()),
                            })
                    });
                let shortcut = (action, accelerator);
                match registered {
                    Ok(hotkey) => {
                        self.reported.retain(|reported| *reported != shortcut);
                        self.held.push((shortcut.0, shortcut.1, hotkey));
                        None
                    }
                    Err(why) => {
                        tracing::warn!(accelerator = %shortcut.1, ?why, "shortcut not registered");
                        match self.reported.contains(&shortcut) {
                            true => None,
                            false => {
                                let accelerator = shortcut.1.clone();
                                self.reported.push(shortcut);
                                Some(Unbound { accelerator, why })
                            }
                        }
                    }
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Keys another app holds, and every registration and release asked of it, in order.
    #[derive(Default)]
    struct OtherApps {
        holds: RefCell<Vec<HotKey>>,
        asked: RefCell<Vec<(&'static str, HotKey)>>,
    }

    impl Registrar for OtherApps {
        fn register(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error> {
            self.asked.borrow_mut().push(("register", hotkey));
            match self.holds.borrow().contains(&hotkey) {
                true => Err(global_hotkey::Error::AlreadyRegistered(hotkey)),
                false => Ok(()),
            }
        }

        fn unregister(&self, hotkey: HotKey) -> Result<(), global_hotkey::Error> {
            self.asked.borrow_mut().push(("release", hotkey));
            Ok(())
        }
    }

    /// The shortcuts of each bind in turn, with what each reported, the actions it left with
    /// keys, and what it asked of the system.
    #[test]
    fn a_shortcut_that_did_not_register_is_reported_once_and_tried_again_on_each_bind() {
        let [window, proxy, moved] = ["Ctrl+Alt+F9", "Ctrl+Alt+F10", "Ctrl+Alt+F11"];
        let keys = |accelerator: &str| accelerator.parse::<HotKey>().unwrap();
        let both = |second: &str| {
            vec![
                (Action::ToggleWindow, window.to_owned()),
                (Action::ToggleSystemProxy, second.to_owned()),
            ]
        };
        let system = OtherApps {
            holds: RefCell::new(vec![keys(proxy)]),
            ..OtherApps::default()
        };
        let mut registered = Registered::default();
        let mut bind = |wanted: Vec<(Action, String)>| {
            let unbound = registered.change(&system, wanted);
            let held = [Action::ToggleWindow, Action::ToggleSystemProxy]
                .map(|action| registered.held.iter().any(|(other, ..)| *other == action));
            let asked = system.asked.take();
            (unbound, held, asked)
        };
        let first = bind(both(proxy));
        // A save of other settings binds the same shortcuts again.
        let again = bind(both(proxy));
        system.holds.borrow_mut().clear();
        let freed = bind(both(proxy));
        let unparsable = bind(both("Ctrl+Nonsense"));
        let moved_on = bind(both(moved));
        assert_eq!(
            [first, again, freed, unparsable, moved_on],
            [
                (
                    vec![Unbound {
                        accelerator: proxy.to_owned(),
                        why: Why::Taken,
                    }],
                    [true, false],
                    vec![("register", keys(window)), ("register", keys(proxy))],
                ),
                (Vec::new(), [true, false], vec![("register", keys(proxy))]),
                (Vec::new(), [true, true], vec![("register", keys(proxy))]),
                (
                    vec![Unbound {
                        accelerator: "Ctrl+Nonsense".to_owned(),
                        why: Why::Failed(
                            "Ctrl+Nonsense".parse::<HotKey>().unwrap_err().to_string()
                        ),
                    }],
                    [true, false],
                    vec![("release", keys(proxy)), ("release", keys(proxy))],
                ),
                (Vec::new(), [true, true], vec![("register", keys(moved))]),
            ]
        );
    }
}
