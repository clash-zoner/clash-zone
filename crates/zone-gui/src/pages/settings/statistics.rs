//! Traffic statistics: whether they are kept, for how long, and forgetting them.

use gpui_kit::{
    AnyElement, Context,
    component::{
        StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::{Keep, Settings, Switch};

use super::widgets::{Binder, Choice, Pick, pick_row, save, section, setting, switch_row, toggled};
use crate::{app::AppView, bridge::Command};

pub struct Controls {
    keep: Pick<Keep>,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            keep: binder.pick(
                vec![
                    Choice::named("settings.statistics.keep_week", Keep::Week),
                    Choice::named("settings.statistics.keep_month", Keep::Month),
                    Choice::named("settings.statistics.keep_quarter", Keep::Quarter),
                    Choice::named("settings.statistics.keep_year", Keep::Year),
                ],
                |settings| Some(settings.core.stats.keep),
                |view, keep, cx| save(view, cx, |settings| settings.core.stats.keep = keep),
            ),
        }
    }
}

pub fn render(controls: &Controls, settings: &Settings, cx: &Context<AppView>) -> AnyElement {
    let clear = Button::new("settings-stats-clear")
        .accessibility_id("settings-stats-clear")
        .label(t!("settings.statistics.clear"))
        .on_click(cx.listener(|view, _, window, cx| {
            let commands = view.commands.clone();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let confirmed = commands.clone();
                dialog
                    .title(t!("settings.statistics.clear_title").to_string())
                    .description(t!("settings.statistics.clear_body").to_string())
                    .footer(
                        div()
                            .h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("settings-stats-clear-cancel")
                                    .accessibility_id("settings-stats-clear-cancel")
                                    .label(t!("settings.core.cancel"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("settings-stats-clear-confirm")
                                    .accessibility_id("settings-stats-clear-confirm")
                                    .primary()
                                    .label(t!("settings.statistics.clear_confirm"))
                                    .on_click(move |_, window, cx| {
                                        confirmed.send(Command::ClearStats);
                                        window.close_dialog(cx);
                                    }),
                            ),
                    )
            });
        }));
    section(
        "settings-statistics",
        [
            switch_row(
                t!("settings.statistics.enable"),
                t!("settings.statistics.enable_hint"),
                "settings-stats-enable",
                toggled(settings.core.stats.enable),
                |settings, switch| settings.core.stats.enable = switch == Switch::On,
                cx,
            ),
            pick_row(
                t!("settings.statistics.keep"),
                t!("settings.statistics.keep_hint"),
                &controls.keep,
                "settings-stats-keep",
                cx,
            ),
            setting(
                t!("settings.statistics.clear"),
                t!("settings.statistics.clear_hint"),
                clear,
                cx,
            ),
        ],
        cx,
    )
}
