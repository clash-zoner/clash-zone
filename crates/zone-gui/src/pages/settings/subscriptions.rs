//! Subscriptions: what the app says when it downloads one, and how often it does by default.

use gpui_kit::{AnyElement, Context};
use rust_i18n::t;

use super::widgets::{Binder, Invalid, Kind, Text, field_row, save, section};
use crate::app::AppView;

pub struct Controls {
    user_agent: Text,
    update_minutes: Text,
}

impl Controls {
    pub fn new(binder: &mut Binder) -> Self {
        Self {
            user_agent: binder.field(
                Kind::Line,
                |settings| Some(settings.profiles.user_agent.clone()),
                |view, text, cx| {
                    save(view, cx, |settings| {
                        settings.profiles.user_agent = text.trim().to_owned()
                    });
                    Ok(())
                },
            ),
            update_minutes: binder.field(
                Kind::Line,
                |settings| Some(settings.profiles.default_update_minutes.to_string()),
                |view, text, cx| {
                    text.trim()
                        .parse::<u32>()
                        .map(|minutes| {
                            save(view, cx, |settings| {
                                settings.profiles.default_update_minutes = minutes
                            })
                        })
                        .map_err(|_| Invalid)
                },
            ),
        }
    }
}

pub fn render(controls: &Controls, cx: &Context<AppView>) -> AnyElement {
    section(
        "settings-subscriptions",
        t!("settings.subscriptions.title"),
        [
            field_row(
                t!("settings.subscriptions.user_agent"),
                t!("settings.subscriptions.user_agent_hint"),
                &controls.user_agent,
                "settings-user-agent",
                cx,
            ),
            field_row(
                t!("settings.subscriptions.update_minutes"),
                t!("settings.subscriptions.update_minutes_hint"),
                &controls.update_minutes,
                "settings-update-minutes",
                cx,
            ),
        ],
        cx,
    )
}
