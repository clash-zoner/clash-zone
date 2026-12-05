//! Home: core status, mode, traffic, the active profile, system proxy and TUN, exit IP.

mod card;
mod exit_ip;
mod profile;
mod proxy;
mod routing;
mod status;
mod traffic;

use gpui_kit::{
    AnyElement, Context, Window, base::TestSupportExt as _, component::StyledExt as _, div,
    prelude::*,
};
use rust_i18n::t;

use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

/// What this page keeps while it is open. Home is light, so it stays alive when left, and with it
/// the exit IP card's timer.
pub struct State {
    range: traffic::Range,
    exit_ip: exit_ip::State,
}

impl State {
    pub fn new(_window: &mut Window, cx: &mut Context<AppView>) -> Self {
        Self {
            range: traffic::Range::FiveMinutes,
            exit_ip: exit_ip::State::new(cx),
        }
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![Feed::Traffic, Feed::Memory]
}

/// What to load when the page opens. The exit IP is not asked for here: the card looks it up
/// itself once the core answers, because this has no store to see whether it is already known.
/// The providers carry the delay history of the proxy card's node when a provider supplies it.
pub fn on_enter(commands: &Commands) {
    [Data::Configs, Data::Proxies, Data::ProxyProviders]
        .into_iter()
        .for_each(|data: Data| commands.send(Command::Refresh(data)));
}

pub fn render(
    state: &mut State,
    store: &Store,
    commands: &Commands,
    _window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    state.exit_ip.sync(store, commands, cx);
    div()
        .id("home")
        .test_support()
        .accessibility_id("home")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .v_flex()
                .gap_4()
                .p_6()
                .child(super::title(t!("nav.home")))
                .child(
                    card::row()
                        .child(status::core(store, commands, cx))
                        .child(status::mode(store, cx)),
                )
                .child(card::row().child(traffic::traffic(state.range, store, cx)))
                .child(
                    card::row()
                        .child(routing::routing(store, cx))
                        .child(proxy::proxy(store, commands, cx)),
                )
                .child(
                    card::row()
                        .child(profile::profile(store, commands, cx))
                        .children(
                            store
                                .settings
                                .ui
                                .show_exit_ip
                                .then(|| exit_ip::exit_ip(&state.exit_ip, store, cx)),
                        ),
                ),
        )
        .into_any_element()
}
