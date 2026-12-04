//! The row above the list: filter, sort, the providers sheet and "Test all".

use gpui_kit::{
    Context, IntoElement, SharedString,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _,
        button::{Button, ButtonVariants as _},
        input::Input,
        searchable_list::SearchableListItem,
        select::Select,
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;

use super::{
    State, group,
    layout::{Row, Sort},
    providers,
};
use crate::{app::AppView, store::Store};

/// A sort order as the sort select lists it, named in the interface language when it is drawn.
#[derive(Debug, Clone)]
pub(super) struct SortChoice(pub(super) Sort);

impl SearchableListItem for SortChoice {
    type Value = Sort;

    fn title(&self) -> SharedString {
        match self.0 {
            Sort::Config => t!("proxies.sort_config"),
            Sort::Name => t!("proxies.sort_name"),
            Sort::Delay => t!("proxies.sort_delay"),
        }
        .into()
    }

    fn value(&self) -> &Sort {
        &self.0
    }
}

/// The filter, the sort order, the button that opens the providers while there are any, and the
/// one that tests every group on the page.
pub(super) fn toolbar(state: &State, store: &Store, cx: &Context<AppView>) -> impl IntoElement {
    let filter_label = t!("proxies.filter_placeholder").to_string();
    let test_all = cx.listener(|view, _, _, cx| {
        let groups: Vec<String> = view
            .pages
            .proxies
            .iter()
            .flat_map(|state| state.rows.iter())
            .filter_map(|row| match row {
                Row::Group { name, .. } => Some(name.clone()),
                Row::Members { .. } => None,
            })
            .collect();
        groups
            .iter()
            .for_each(|name| group::test_group(view, name, cx));
    });
    div()
        .h_flex()
        .px_6()
        .pt_4()
        .gap_2()
        .items_center()
        .child(
            div().w(px(280.)).child(
                Input::new(&state.filter)
                    .id("proxies-filter")
                    .accessibility_id("proxies-filter")
                    .aria_label(filter_label)
                    .prefix(
                        Icon::new(IconName::Search)
                            .size_4()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .cleanable(true),
            ),
        )
        .child(
            div().w(px(170.)).child(
                Select::new(&state.sort_select)
                    .id("proxies-sort")
                    .accessibility_label(t!("proxies.sort").to_string()),
            ),
        )
        .child(div().flex_1())
        .children(providers::button(store, cx))
        .child(
            Button::new("test-all")
                .accessibility_id("test-all")
                .primary()
                .icon(IconName::Zap)
                .label(t!("proxies.test_all"))
                .on_click(test_all),
        )
}
