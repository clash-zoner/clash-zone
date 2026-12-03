//! About: the versions of the app and of the core it runs.
//!
//! The data directory is left out: the worker does not report it, and the window does not know
//! it.

use gpui_kit::{AnyElement, Context, SharedString, base::TestSupportExt as _, div, prelude::*};
use rust_i18n::t;
use zone_core::CoreState;

use super::widgets::{section, titled};
use crate::{app::AppView, store::Store};

pub fn render(store: &Store, cx: &Context<AppView>) -> AnyElement {
    let version = |id: &'static str, text: SharedString| {
        div()
            .id(id)
            .test_support()
            .accessibility_id(id)
            .aria_label(text.clone())
            .child(text)
    };
    let core = match &store.core {
        CoreState::Running { version } | CoreState::Attached { version } => version.clone(),
        CoreState::Starting
        | CoreState::Restarting { .. }
        | CoreState::Failed { .. }
        | CoreState::Stopped => t!("settings.about.core_unknown").to_string(),
    };
    section(
        "settings-about",
        t!("settings.about.title"),
        [
            titled(
                t!("settings.about.app_version"),
                version("settings-app-version", env!("CARGO_PKG_VERSION").into()),
                cx,
            ),
            titled(
                t!("settings.about.core_version"),
                version("settings-core-version", core.into()),
                cx,
            ),
        ],
        cx,
    )
}
