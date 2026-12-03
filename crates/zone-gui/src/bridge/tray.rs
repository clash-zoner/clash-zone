//! The tray icon and its menu (StatusNotifierItem on Linux).
//!
//! The tray lives on the worker's runtime and turns menu clicks into the same commands the
//! window sends. Elsewhere this is a no-op for now: a macOS status item must live on the main
//! thread and belongs to the window side.

use mihomo_client::Mode;
use tokio::sync::mpsc::UnboundedSender;
use zone_core::{ProfileId, Session, Switch};

use super::protocol::{Command, Event};

/// What the tray menu shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct TrayState {
    mode: Mode,
    system_proxy: Option<Switch>,
    tun: Option<Switch>,
    profiles: Vec<(ProfileId, String)>,
    active: Option<ProfileId>,
}

impl TrayState {
    fn of(session: &Session) -> Self {
        let switch = |on: bool| match on {
            true => Switch::On,
            false => Switch::Off,
        };
        Self {
            mode: session.settings().core.mode,
            system_proxy: Some(session.system_proxy()),
            tun: Some(switch(session.settings().core.tun.enable)),
            profiles: session
                .profiles()
                .list()
                .into_iter()
                .map(|profile| (profile.id, profile.name))
                .collect(),
            active: session.profiles().active().map(|profile| profile.id),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use ksni::{
        MenuItem, TrayMethods as _,
        menu::{CheckmarkItem, StandardItem, SubMenu},
    };
    use rust_i18n::t;

    use super::*;
    use crate::bridge::protocol::WindowRequest;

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

        pub(in crate::bridge) fn update(&self, session: &Session) {
            if let Some(handle) = self.0.clone() {
                let state = TrayState::of(session);
                tokio::spawn(async move {
                    handle.update(|tray| tray.state = state).await;
                });
            }
        }
    }

    impl ZoneTray {
        fn command(&self, command: Command) {
            let _ = self.commands.send(command);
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
            let modes = [
                (Mode::Rule, t!("mode.rule")),
                (Mode::Global, t!("mode.global")),
                (Mode::Direct, t!("mode.direct")),
            ]
            .into_iter()
            .map(|(mode, label)| {
                CheckmarkItem {
                    label: label.into(),
                    checked: self.state.mode == mode,
                    activate: Box::new(move |tray: &mut Self| tray.command(Command::SetMode(mode))),
                    ..Default::default()
                }
                .into()
            });
            let toggle =
                |label: String, current: Option<Switch>, command: fn(Switch) -> Command| {
                    let next = match current {
                        Some(Switch::On) => Switch::Off,
                        Some(Switch::Off) | None => Switch::On,
                    };
                    CheckmarkItem {
                        label,
                        checked: current == Some(Switch::On),
                        activate: Box::new(move |tray: &mut Self| tray.command(command(next))),
                        ..Default::default()
                    }
                    .into()
                };
            let profiles = self
                .state
                .profiles
                .iter()
                .map(|(id, name)| {
                    let id = id.clone();
                    CheckmarkItem {
                        label: name.clone(),
                        checked: self.state.active.as_ref() == Some(&id),
                        activate: Box::new(move |tray: &mut Self| {
                            tray.command(Command::ActivateProfile(id.clone()));
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect();
            [
                StandardItem {
                    label: t!("tray.show").into(),
                    activate: Box::new(|tray: &mut Self| {
                        let _ = tray.events.send(Event::Window(WindowRequest::Show));
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
            ]
            .into_iter()
            .chain(modes)
            .chain([
                MenuItem::Separator,
                toggle(
                    t!("tray.system_proxy").into(),
                    self.state.system_proxy,
                    Command::SetSystemProxy,
                ),
                toggle(t!("tray.tun").into(), self.state.tun, Command::SetTun),
                SubMenu {
                    label: t!("tray.profiles").into(),
                    submenu: profiles,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: t!("tray.quit").into(),
                    activate: Box::new(|tray: &mut Self| {
                        let _ = tray.events.send(Event::Window(WindowRequest::Quit));
                    }),
                    ..Default::default()
                }
                .into(),
            ])
            .collect()
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::Tray;

/// No tray on this platform yet.
#[cfg(not(target_os = "linux"))]
pub(super) struct Tray;

#[cfg(not(target_os = "linux"))]
impl Tray {
    pub(super) async fn start(_: UnboundedSender<Command>, _: UnboundedSender<Event>) -> Self {
        Self
    }

    pub(super) fn update(&self, session: &Session) {
        let _ = TrayState::of(session);
    }
}
