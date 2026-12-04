//! The providers sheet: where each provider's proxies come from, and how to refresh them. A
//! button in the page's header opens it.

use gpui_kit::{
    App, ClickEvent, Context, Entity, IntoElement, Render, SharedString, Subscription, Window,
    assets::IconName,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _, button::Button},
    div,
    prelude::*,
    px,
};
use mihomo_client::Vehicle;
use rust_i18n::t;

use crate::{
    app::AppView,
    bridge::{Command, Commands},
    format,
    store::Store,
};

/// The providers the sheet lists: mihomo also reports every group as a compatible provider,
/// which is not one here.
fn names(store: &Store) -> impl Iterator<Item = &String> {
    store
        .proxy_providers
        .iter()
        .filter(|(_, provider)| provider.vehicle != Vehicle::Compatible)
        .map(|(name, _)| name)
}

/// The header's button that opens the sheet; none while there are no providers.
pub(super) fn button(store: &Store, cx: &Context<AppView>) -> Option<Button> {
    let count = names(store).count();
    (count > 0).then(|| {
        Button::new("proxies-providers")
            .accessibility_id("proxies-providers")
            .icon(IconName::Network)
            .label(t!("proxies.providers", count = count))
            .on_click(cx.listener(|view, _, window, cx| {
                let (store, commands) = (view.store.clone(), view.commands.clone());
                let list = cx.new(|cx| List {
                    _store_changed: cx.observe(&store, |_, _, cx| cx.notify()),
                    store,
                    commands,
                });
                window.open_sheet(cx, move |sheet, _, _| {
                    sheet
                        .title(t!("proxies.providers_title").to_string())
                        .size(px(520.))
                        .child(list.clone())
                })
            }))
    })
}

/// The sheet's list. It is a view of its own that follows the store, because the sheet's builder
/// does not run again when the store changes, and an update changes what a provider shows.
struct List {
    store: Entity<Store>,
    commands: Commands,
    _store_changed: Subscription,
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        div()
            .id("providers")
            .v_flex()
            .gap_2()
            .pb_4()
            .children(names(store).map(|name| card(store, name, &self.commands, cx)))
    }
}

/// The civil date of a Unix time in UTC, as `year-month-day`.
fn date(unix: i64) -> String {
    // Days since 1970-01-01 to a calendar date, by the era arithmetic of the proleptic
    // Gregorian calendar (eras of 400 years start on 1 March).
    let days = unix.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = match shifted_month < 10 {
        true => shifted_month + 3,
        false => shifted_month - 9,
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A provider: its name, source and size, when it was refreshed, its subscription, and the
/// actions that update it or check the health of its proxies.
fn card(store: &Store, name: &str, commands: &Commands, cx: &App) -> impl IntoElement {
    let provider = &store.proxy_providers[name];
    let theme = cx.theme();
    let vehicle = match provider.vehicle {
        Vehicle::Http => "HTTP",
        Vehicle::File => "File",
        Vehicle::Inline => "Inline",
        Vehicle::Compatible => "Compatible",
        Vehicle::Other => "Other",
    };
    // mihomo reports a provider that was never fetched as the zero time, year 0001.
    let updated = match provider
        .updated_at
        .get(..16)
        .filter(|stamp| !stamp.starts_with("0001"))
    {
        Some(stamp) => t!("proxies.provider_updated", time = stamp.replace('T', " ")).to_string(),
        None => t!("proxies.provider_never").to_string(),
    };
    let usage = provider
        .subscription
        .filter(|info| info.total > 0)
        .map(|info| {
            t!(
                "proxies.provider_traffic",
                used = format::bytes(info.upload + info.download),
                total = format::bytes(info.total)
            )
            .to_string()
        });
    let expiry = provider
        .subscription
        .filter(|info| info.expire > 0)
        .map(|info| t!("proxies.provider_expires", date = date(info.expire)).to_string());
    let details = std::iter::once(updated)
        .chain(usage)
        .chain(expiry)
        .collect::<Vec<_>>()
        .join(" · ");
    let [update_id, check_id] = ["provider-update", "provider-healthcheck"]
        .map(|prefix| SharedString::from(format!("{prefix}-{name}")));
    let [update, check] = [
        Command::UpdateProxyProvider(name.to_owned()),
        Command::HealthcheckProxyProvider(name.to_owned()),
    ]
    .map(|command| {
        let commands = commands.clone();
        move |_: &ClickEvent, _: &mut Window, _: &mut App| commands.send(command.clone())
    });
    div()
        .id(SharedString::from(format!("provider-{name}")))
        .test_support()
        .accessibility_id(format!("provider-{name}"))
        .aria_label(format!("{name} · {vehicle} · {details}"))
        .h_flex()
        .items_center()
        .gap_3()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_medium().truncate().child(name.to_owned()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py(px(2.))
                                .rounded_md()
                                .text_xs()
                                .border_1()
                                .border_color(theme.border)
                                .child(vehicle),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    t!("proxies.provider_proxies", count = provider.proxies.len())
                                        .to_string(),
                                ),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(details),
                ),
        )
        .child(
            Button::new(update_id.clone())
                .accessibility_id(update_id)
                .small()
                .icon(IconName::RefreshCw)
                .label(t!("proxies.provider_update"))
                .on_click(update),
        )
        .child(
            Button::new(check_id.clone())
                .accessibility_id(check_id)
                .small()
                .icon(IconName::Activity)
                .label(t!("proxies.provider_healthcheck"))
                .on_click(check),
        )
}

#[cfg(test)]
mod tests {
    use super::date;

    #[test]
    fn unix_times_become_utc_dates() {
        assert_eq!(
            [0, 951_782_400, 1_709_164_800, 1_767_225_599, 4_102_444_800].map(date),
            [
                "1970-01-01",
                "2000-02-29",
                "2024-02-29",
                "2025-12-31",
                "2100-01-01"
            ]
            .map(String::from)
        );
    }
}
