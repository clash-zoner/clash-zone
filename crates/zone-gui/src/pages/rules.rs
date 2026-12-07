//! Rules: the routing rules, searchable, and the rule providers they pull from.
//!
//! A page of two sections. The rules are a virtual list of rows built from `Store::rules` when
//! it changes or the search does; the providers are a short list drawn straight from the store.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, Context, Entity, Pixels, SharedString, Size, Subscription, Window,
    base::{TestSupportExt as _, VirtualListScrollHandle, v_virtual_list},
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::Scrollbar,
    },
    div,
    prelude::*,
    px, size,
};
use mihomo_client::Vehicle;
use rust_i18n::t;

use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

const ROW_HEIGHT: f32 = 30.;
const INDEX_WIDTH: f32 = 56.;
const KIND_WIDTH: f32 = 150.;
const PROXY_WIDTH: f32 = 190.;
const HITS_WIDTH: f32 = 72.;

/// Which of the page's two lists is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Rules,
    Providers,
}

/// One row of the rules list.
struct Row {
    index: SharedString,
    kind: SharedString,
    payload: SharedString,
    proxy: SharedString,
    /// Empty when the core reports no statistics for the rule.
    hits: SharedString,
    disabled: bool,
}

/// What the rows were built from, so a redraw that changed nothing keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Built {
    received: u64,
    revision: u32,
}

/// What this page keeps while it is open.
pub struct State {
    search: Entity<InputState>,
    section: Section,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    built: Option<Built>,
    /// Bumped by a change of search, which changes the rows without a new rule list.
    revision: u32,
    scroll: VirtualListScrollHandle,
    _search_edited: Subscription,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("rules.search")));
        let edited = cx.subscribe_in(&search, window, |view, _, event, _, cx| match event {
            InputEvent::Change => change(view, cx, |state| state.revision += 1),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        Self {
            search,
            section: Section::Rules,
            rows: Rc::default(),
            sizes: Rc::default(),
            built: None,
            revision: 0,
            scroll: VirtualListScrollHandle::new(),
            _search_edited: edited,
        }
    }

    /// Rebuild the rows when the rule list or the search changed since they were built.
    fn build(&mut self, store: &Store, cx: &gpui_kit::App) {
        let key = Built {
            received: store.rules_received,
            revision: self.revision,
        };
        if self.built == Some(key) {
            return;
        }
        let needle = self.search.read(cx).value().to_lowercase();
        let rows: Vec<Row> = store
            .rules
            .iter()
            .filter(|rule| {
                [&rule.payload, &rule.kind, &rule.proxy]
                    .into_iter()
                    .any(|field| field.to_lowercase().contains(&needle))
            })
            .map(|rule| Row {
                index: rule.index.to_string().into(),
                kind: rule.kind.clone().into(),
                payload: rule.payload.clone().into(),
                proxy: rule.proxy.clone().into(),
                hits: rule
                    .extra
                    .as_ref()
                    .map(|stats| stats.hit_count.to_string())
                    .unwrap_or_default()
                    .into(),
                disabled: rule.extra.as_ref().is_some_and(|stats| stats.disabled),
            })
            .collect();
        self.sizes = Rc::new(vec![size(px(1.), px(ROW_HEIGHT)); rows.len()]);
        self.rows = Rc::new(rows);
        self.built = Some(key);
    }
}

/// Run `edit` on the open page's state, then redraw.
fn change(view: &mut AppView, cx: &mut Context<AppView>, edit: impl FnOnce(&mut State)) {
    if let Some(state) = view.pages.rules.as_mut() {
        edit(state);
        cx.notify();
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    [Data::Rules, Data::RuleProviders]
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
    state.build(store, cx);
    let section_button = |section: Section, id: &'static str, label: SharedString| {
        Button::new(id)
            .accessibility_id(id)
            .label(label)
            .xsmall()
            .selected(state.section == section)
            .toggled(state.section == section)
            .on_click(cx.listener(move |view, _, _, cx| {
                change(view, cx, |state| state.section = section);
            }))
    };
    let tabs = div()
        .h_flex()
        .gap_1()
        .child(section_button(
            Section::Rules,
            "rules-section",
            t!("rules.section_rules", count = store.rules.len()).into(),
        ))
        .child(section_button(
            Section::Providers,
            "providers-section",
            t!(
                "rules.section_providers",
                count = store.rule_providers.len()
            )
            .into(),
        ));

    let body = match state.section {
        Section::Rules => {
            let rows = Rc::clone(&state.rows);
            let list = v_virtual_list(
                cx.entity(),
                "rule-rows",
                Rc::clone(&state.sizes),
                move |_, range, _, cx| {
                    range
                        .filter_map(|ix| rows.get(ix).map(|row| (ix, row)))
                        .map(|(ix, row)| {
                            let text = match row.disabled {
                                true => cx.theme().muted_foreground,
                                false => cx.theme().foreground,
                            };
                            // The row has an id of its own, so the observed rule inside has a
                            // unique path: tests read the rules by the same id, one per row.
                            div()
                                .id(("rule-at", ix))
                                .h(px(ROW_HEIGHT))
                                .w_full()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .child(
                                    div()
                                        .id("rule-row")
                                        .test_support()
                                        .accessibility_id("rule-row")
                                        .aria_label(SharedString::from(format!(
                                            "{}, {}, {}, {}",
                                            row.index, row.kind, row.payload, row.proxy
                                        )))
                                        .size_full()
                                        .h_flex()
                                        .items_center()
                                        .gap_3()
                                        .px_3()
                                        .text_sm()
                                        .text_color(text)
                                        .child(
                                            div()
                                                .w(px(INDEX_WIDTH))
                                                .flex_shrink_0()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(row.index.clone()),
                                        )
                                        .child(
                                            div()
                                                .w(px(KIND_WIDTH))
                                                .flex_shrink_0()
                                                .child(row.kind.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(row.payload.clone()),
                                        )
                                        .child(
                                            div()
                                                .w(px(PROXY_WIDTH))
                                                .flex_shrink_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .font_medium()
                                                .child(row.proxy.clone()),
                                        )
                                        .child(
                                            div()
                                                .w(px(HITS_WIDTH))
                                                .flex_shrink_0()
                                                .text_right()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(row.hits.clone()),
                                        ),
                                )
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&state.scroll);
            let heading = |width: Option<f32>, label: SharedString| {
                let cell = div().flex_shrink_0().child(label);
                match width {
                    Some(width) => cell.w(px(width)),
                    None => cell.flex_1().min_w_0(),
                }
            };
            div()
                .size_full()
                .v_flex()
                .child(
                    div()
                        .h(px(ROW_HEIGHT))
                        .w_full()
                        .flex_shrink_0()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .text_xs()
                        .bg(cx.theme().muted)
                        .text_color(cx.theme().muted_foreground)
                        .child(heading(Some(INDEX_WIDTH), t!("rules.index").into()))
                        .child(heading(Some(KIND_WIDTH), t!("rules.kind").into()))
                        .child(heading(None, t!("rules.payload").into()))
                        .child(heading(Some(PROXY_WIDTH), t!("rules.proxy").into()))
                        .child(
                            div()
                                .w(px(HITS_WIDTH))
                                .flex_shrink_0()
                                .text_right()
                                .child(t!("rules.hits").to_string()),
                        ),
                )
                .child(match state.rows.is_empty() {
                    true => div()
                        .id("rules-empty")
                        .test_support()
                        .accessibility_id("rules-empty")
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t!("rules.empty"))
                        .into_any_element(),
                    false => div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(list)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(Scrollbar::vertical(&state.scroll)),
                        )
                        .into_any_element(),
                })
                .into_any_element()
        }
        Section::Providers => {
            let names: Vec<String> = store.rule_providers.keys().cloned().collect();
            let update_all = {
                let commands = commands.clone();
                Button::new("rule-providers-update-all")
                    .accessibility_id("rule-providers-update-all")
                    .primary()
                    .label(t!("rules.update_all"))
                    .on_click(move |_, _, _| {
                        names.iter().for_each(|name| {
                            commands.send(Command::UpdateRuleProvider(name.clone()))
                        });
                    })
            };
            let rows =
                store.rule_providers.values().map(|provider| {
                    let name = provider.name.clone();
                    let id = SharedString::from(format!("rule-provider-update-{name}"));
                    let updatable = match provider.vehicle {
                        Vehicle::Http | Vehicle::File => true,
                        Vehicle::Inline | Vehicle::Compatible | Vehicle::Other => false,
                    };
                    let updated = provider
                        .updated_at
                        .get(..16)
                        .unwrap_or(&provider.updated_at)
                        .replace('T', " ");
                    // The row has an id of its own, so the observed provider inside has a unique
                    // path: tests read the providers by the same id, one per row.
                    div()
                        .id(SharedString::from(format!("rule-provider-at-{name}")))
                        .w_full()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .id("rule-provider")
                                .test_support()
                                .accessibility_id("rule-provider")
                                .aria_label(SharedString::from(format!(
                                    "{}, {}, {}, {}, {}",
                                    provider.name,
                                    provider.behavior,
                                    provider.format,
                                    provider.rule_count,
                                    updated
                                )))
                                .w_full()
                                .h_flex()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .py_2()
                                .text_sm()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_medium()
                                        .child(provider.name.clone()),
                                )
                                .child(div().w(px(110.)).child(provider.behavior.clone()))
                                .child(div().w(px(80.)).child(provider.format.clone()))
                                .child(div().w(px(90.)).text_right().child(
                                    t!("rules.rule_count", count = provider.rule_count).to_string(),
                                ))
                                .child(
                                    div()
                                        .w(px(140.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(updated),
                                )
                                .child(div().w(px(80.)).flex().justify_end().children(
                                    updatable.then(|| {
                                        let commands = commands.clone();
                                        Button::new(id.clone())
                                            .accessibility_id(id)
                                            .xsmall()
                                            .label(t!("rules.update"))
                                            .on_click(move |_, _, _| {
                                                commands.send(Command::UpdateRuleProvider(
                                                    name.clone(),
                                                ));
                                            })
                                    }),
                                )),
                        )
                });
            div()
                .size_full()
                .v_flex()
                .child(
                    div()
                        .h_flex()
                        .justify_end()
                        .p_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(update_all),
                )
                .child(match store.rule_providers.is_empty() {
                    true => div()
                        .id("providers-empty")
                        .test_support()
                        .accessibility_id("providers-empty")
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t!("rules.no_providers"))
                        .into_any_element(),
                    false => div()
                        .id("rule-providers")
                        .flex_1()
                        .min_h_0()
                        .v_flex()
                        .overflow_y_scroll()
                        .children(rows)
                        .into_any_element(),
                })
                .into_any_element()
        }
    };

    div()
        .size_full()
        .v_flex()
        .gap_3()
        .p_6()
        .child(super::title(t!("nav.rules")))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(tabs)
                .children(match state.section {
                    Section::Rules => Some(
                        div()
                            .id("rule-search")
                            .test_support()
                            .accessibility_id("rule-search")
                            .w(px(300.))
                            .child(Input::new(&state.search)),
                    ),
                    Section::Providers => None,
                }),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .overflow_hidden()
                .child(body),
        )
        .into_any_element()
}
