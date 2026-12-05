//! The worker's side of the tray.
//!
//! On Linux the tray is a StatusNotifierItem on the worker's runtime; its picks become the same
//! commands and window requests the window sends. Elsewhere the status item must live on the main
//! thread, so the worker only sends the menu's state there ([`Event::Tray`]).

use mihomo_client::Configs;
use tokio::sync::mpsc::UnboundedSender;
use zone_core::Session;

use super::protocol::{Command, Event};
use crate::tray_menu::TrayState;

#[cfg(target_os = "linux")]
mod linux {
    use ksni::{
        MenuItem, TrayMethods as _,
        menu::{CheckmarkItem, StandardItem, SubMenu},
    };

    use super::*;
    use crate::{
        bridge::protocol::WindowRequest,
        tray_menu::{Check, Entry, Pick},
    };

    pub(in crate::bridge) struct Tray(Option<ksni::Handle<ZoneTray>>);

    pub(super) struct ZoneTray {
        state: TrayState,
        commands: UnboundedSender<Command>,
        events: UnboundedSender<Event>,
    }

    impl Tray {
        pub(in crate::bridge) async fn start(
            commands: UnboundedSender<Command>,
            events: UnboundedSender<Event>,
        ) -> Self {
            let tray = ZoneTray {
                state: TrayState::default(),
                commands,
                events,
            };
            // Desktops without a StatusNotifier host (stock GNOME) simply show no icon.
            match tray.assume_sni_available(true).spawn().await {
                Ok(handle) => Self(Some(handle)),
                Err(error) => {
                    tracing::warn!(%error, "no tray icon");
                    Self(None)
                }
            }
        }

        /// No icon, for tests: they must not register one on the user's session bus.
        #[cfg(test)]
        pub(in crate::bridge) fn detached(_: UnboundedSender<Event>) -> Self {
            Self(None)
        }

        pub(in crate::bridge) fn update(&self, session: &Session, reported: Option<&Configs>) {
            if let Some(handle) = self.0.clone() {
                let state = TrayState::of(session, reported);
                tokio::spawn(async move {
                    handle.update(|tray| tray.state = state).await;
                });
            }
        }
    }

    impl ZoneTray {
        fn pick(&self, pick: Pick) {
            match pick {
                Pick::Show => {
                    let _ = self.events.send(Event::Window(WindowRequest::Show));
                }
                Pick::Quit => {
                    let _ = self.events.send(Event::Window(WindowRequest::Quit));
                }
                Pick::Run(command) => {
                    let _ = self.commands.send(command);
                }
            }
        }
    }

    fn menu_item(entry: Entry) -> MenuItem<ZoneTray> {
        match entry {
            Entry::Item {
                label,
                check: Check::Plain,
                pick,
            } => StandardItem {
                label,
                activate: Box::new(move |tray: &mut ZoneTray| tray.pick(pick.clone())),
                ..Default::default()
            }
            .into(),
            Entry::Item {
                label,
                check: check @ (Check::On | Check::Off),
                pick,
            } => CheckmarkItem {
                label,
                checked: check == Check::On,
                activate: Box::new(move |tray: &mut ZoneTray| tray.pick(pick.clone())),
                ..Default::default()
            }
            .into(),
            Entry::Submenu { label, entries } => SubMenu {
                label,
                submenu: entries.into_iter().map(menu_item).collect(),
                ..Default::default()
            }
            .into(),
            Entry::Separator => MenuItem::Separator,
        }
    }

    impl ksni::Tray for ZoneTray {
        fn id(&self) -> String {
            zone_core::APP_ID.into()
        }

        fn title(&self) -> String {
            "clash-zone".into()
        }

        fn icon_name(&self) -> String {
            zone_core::APP_ID.into()
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.events.send(Event::Window(WindowRequest::Toggle));
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            self.state.entries().into_iter().map(menu_item).collect()
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::Tray;

/// Sends the menu's state to the main thread, which owns the status item.
#[cfg(not(target_os = "linux"))]
pub(super) struct Tray(UnboundedSender<Event>);

#[cfg(not(target_os = "linux"))]
impl Tray {
    pub(super) async fn start(_: UnboundedSender<Command>, events: UnboundedSender<Event>) -> Self {
        Self(events)
    }

    /// The same as a started tray here: the status item lives on the main thread.
    #[cfg(test)]
    pub(super) fn detached(events: UnboundedSender<Event>) -> Self {
        Self(events)
    }

    pub(super) fn update(&self, session: &Session, reported: Option<&Configs>) {
        let _ = self.0.send(Event::Tray(TrayState::of(session, reported)));
    }
}
