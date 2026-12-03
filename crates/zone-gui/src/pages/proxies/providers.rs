//! The providers section: where each provider's proxies come from, and how to refresh them.

use gpui_kit::{
    AnyElement, Context, IntoElement, Role, SharedString,
    assets::IconName,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, button::Button},
    div,
    prelude::*,
    px,
};
use mihomo_client::Vehicle;
use rust_i18n::t;

use super::layout::{Fold, PROVIDER_HEIGHT, PROVIDERS_ROW};
use crate::{app::AppView, bridge::Command, format, store::Store};

/// The section's header, which folds and unfolds it.
pub(super) fn header(count: usize, fold: Fold, cx: &Context<AppView>) -> AnyElement {
    let expanded = matches!(fold, Fold::Expanded);
    let label = t!("proxies.providers", count = count);
    div()
        .w_full()
        .h(px(PROVIDERS_ROW))
        .px_6()
        .pt_3()
        .child(
            div()
                .id("providers-toggle")
                .test_support()
                .accessibility_id("providers-toggle")
                .role(Role::Button)
                .aria_label(label.to_string())
                .aria_expanded(expanded)
                .h_flex()
                .size_full()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .child(
                    Icon::new(match expanded {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    })
                    .size_4()
                    .text_color(cx.theme().muted_foreground),
                )
                .child(div().font_medium().child(label.to_string()))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.pages
                        .proxies
                        .iter_mut()
                        .for_each(|state| state.providers = fold.flipped());
                    cx.notify();
                })),
        )
        .into_any_element()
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
pub(super) fn card(store: &Store, name: &str, cx: &Context<AppView>) -> AnyElement {
    let Some(provider) = store.proxy_providers.get(name) else {
        return div().into_any_element();
    };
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
    let update = {
        let name = name.to_owned();
        cx.listener(move |view, _, _, _| {
            view.commands
                .send(Command::UpdateProxyProvider(name.clone()));
        })
    };
    let check = {
        let name = name.to_owned();
        cx.listener(move |view, _, _, _| {
            view.commands
                .send(Command::HealthcheckProxyProvider(name.clone()));
        })
    };
    div()
        .w_full()
        .px_6()
        .child(
            div()
                .id(SharedString::from(format!("provider-{name}")))
                .test_support()
                .accessibility_id(format!("provider-{name}"))
                .aria_label(format!("{name} · {vehicle} · {details}"))
                .h_flex()
                .h(px(PROVIDER_HEIGHT))
                .items_center()
                .gap_3()
                .px_3()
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
                                            t!(
                                                "proxies.provider_proxies",
                                                count = provider.proxies.len()
                                            )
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
                ),
        )
        .into_any_element()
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
