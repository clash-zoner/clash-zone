//! Logs: the core's log stream with level filter and search.
//!
//! The lines come from `Store::logs`, a ring of the newest 1000. The page keeps three things
//! beside it: which lines to hide (cleared up to a position in `Store::logs_received`, and those
//! the search does not match), a frozen copy of the lines while paused, and the rows it last
//! built for the virtual list.

mod search;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, Context, Entity, Pixels, Role, ScrollStrategy, SharedString, Size, Subscription,
    Window,
    assets::IconName,
    base::{TestSupportExt as _, VirtualListScrollHandle, v_virtual_list},
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::{Scrollbar, ScrollbarHandle as _},
        tag::Tag,
    },
    div,
    prelude::*,
    px, size,
};
use mihomo_client::{LogLevel, LogLine};
use rust_i18n::t;

use self::search::{Matcher, Options, Toggle};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    store::Store,
};

/// A row's height; the virtual list needs every row's size up front, so rows never wrap.
const ROW_HEIGHT: f32 = 22.;

/// The levels the toolbar offers, quietest last; `Silent` shows nothing, so it is not one.
const LEVELS: [LogLevel; 4] = [
    LogLevel::Debug,
    LogLevel::Info,
    LogLevel::Warning,
    LogLevel::Error,
];

/// One row of the list.
struct Line {
    level: LogLevel,
    text: SharedString,
}

/// What the rows were built from, so a redraw that changed nothing keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Built {
    received: u64,
    kept: usize,
    revision: u32,
}

/// What this page keeps while it is open.
pub struct State {
    search: Entity<InputState>,
    options: Options,
    matcher: Result<Matcher, String>,
    /// Lines up to this position in `Store::logs_received` were cleared.
    cleared: u64,
    /// The lines on show while paused; `None` while live.
    frozen: Option<Vec<LogLine>>,
    rows: Rc<Vec<Line>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    built: Option<Built>,
    /// Bumped by everything that changes which rows there are, other than new lines.
    revision: u32,
    scroll: VirtualListScrollHandle,
    /// Show the newest line on the next build, whether or not the list was at the bottom.
    stick: bool,
    _search_edited: Subscription,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("logs.search")));
        let edited = cx.subscribe_in(&search, window, |view, _, event, _, cx| match event {
            InputEvent::Change => change(view, cx, |state, _, cx| state.recompile(cx)),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        Self {
            search,
            options: Options::default(),
            matcher: Ok(Matcher::Everything),
            cleared: 0,
            frozen: None,
            rows: Rc::default(),
            sizes: Rc::default(),
            built: None,
            revision: 0,
            scroll: VirtualListScrollHandle::new(),
            stick: false,
            _search_edited: edited,
        }
    }

    /// Compile the search box's text under the toggles, and rebuild the rows.
    fn recompile(&mut self, cx: &gpui_kit::App) {
        self.matcher = Matcher::compile(self.search.read(cx).value().as_ref(), self.options);
        self.revision += 1;
    }

    /// The lines to show before the search narrows them: the frozen ones while paused, else the
    /// ring's, from the first not yet cleared.
    fn lines<'a>(&'a self, store: &'a Store) -> Vec<&'a LogLine> {
        match &self.frozen {
            Some(frozen) => frozen.iter().collect(),
            None => {
                let oldest = store.logs_received - store.logs.len() as u64;
                let hidden = self.cleared.saturating_sub(oldest) as usize;
                store.logs.iter().skip(hidden).collect()
            }
        }
    }

    /// Whether the list is scrolled to its end, so new lines should keep it there.
    fn at_bottom(&self) -> bool {
        self.scroll.offset().y + self.scroll.max_offset().y <= px(2.)
    }

    /// Rebuild the rows when the lines or the filter changed since they were built.
    fn build(&mut self, store: &Store) {
        let key = Built {
            received: store.logs_received,
            kept: store.logs.len(),
            revision: self.revision,
        };
        if self.built == Some(key) {
            return;
        }
        let follow = self.stick || self.at_bottom();
        let rows: Vec<Line> = self
            .lines(store)
            .into_iter()
            .filter(|line| match &self.matcher {
                Ok(matcher) => matcher.is_match(&line.payload),
                // An invalid search narrows nothing; the page says what is wrong with it.
                Err(_) => true,
            })
            .map(|line| Line {
                level: line.level,
                text: line.payload.clone().into(),
            })
            .collect();
        self.sizes = Rc::new(vec![size(px(1.), px(ROW_HEIGHT)); rows.len()]);
        self.rows = Rc::new(rows);
        self.built = Some(key);
        self.stick = false;
        if follow && self.frozen.is_none() {
            self.scroll
                .scroll_to_item(self.rows.len().saturating_sub(1), ScrollStrategy::Top);
        }
    }
}

/// Run `edit` on the open page's state with the store, then redraw.
fn change(
    view: &mut AppView,
    cx: &mut Context<AppView>,
    edit: impl FnOnce(&mut State, &Store, &gpui_kit::App),
) {
    if let Some(state) = view.pages.logs.as_mut() {
        edit(state, view.store.read(cx), cx);
        cx.notify();
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(store: &Store) -> Vec<Feed> {
    vec![Feed::Logs(store.log_level)]
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    [].into_iter()
        .for_each(|data: Data| commands.send(Command::Refresh(data)));
}

pub fn render(
    state: &mut State,
    store: &Store,
    _commands: &Commands,
    _window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    state.build(store);
    let rows = Rc::clone(&state.rows);
    let list = v_virtual_list(
        cx.entity(),
        "log-lines",
        Rc::clone(&state.sizes),
        move |_, range, _, cx| {
            range
                .filter_map(|ix| rows.get(ix).map(|line| (ix, line)))
                .map(|(ix, line)| {
                    let level_key = format!("logs.level.{}", line.level.as_str());
                    let level_name = t!(&level_key).to_string();
                    let tag = match line.level {
                        LogLevel::Debug | LogLevel::Silent => Tag::secondary(),
                        LogLevel::Info => Tag::info(),
                        LogLevel::Warning => Tag::warning(),
                        LogLevel::Error => Tag::danger(),
                    };
                    // The row has an id of its own, so the observed line inside has a unique
                    // path: tests read the lines by the same id, one per row.
                    div().id(("log-row", ix)).h(px(ROW_HEIGHT)).w_full().child(
                        div()
                            .id("log-line")
                            .test_support()
                            .accessibility_id("log-line")
                            .aria_label(line.text.clone())
                            .size_full()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .text_xs()
                            .child(tag.xsmall().w(px(64.)).child(level_name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family("monospace")
                                    .text_color(cx.theme().foreground)
                                    .child(line.text.clone()),
                            ),
                    )
                })
                .collect::<Vec<_>>()
        },
    )
    .track_scroll(&state.scroll);

    let level = store.log_level;
    let owner = cx.entity().downgrade();
    let choices: Vec<(LogLevel, SharedString)> = LEVELS
        .into_iter()
        .map(|choice| {
            let key = format!("logs.level.{}", choice.as_str());
            (choice, SharedString::from(t!(&key).to_string()))
        })
        .collect();
    let level_key = format!("logs.level.{}", level.as_str());
    let level_menu = Button::new("log-level")
        .accessibility_id("log-level")
        .label(t!(&level_key).to_string())
        .dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (choice, label)| {
                let (choice, label, owner) = (*choice, label.clone(), owner.clone());
                let id = SharedString::from(format!("log-level-{}", choice.as_str()));
                menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .id(id.clone())
                            .test_support()
                            .accessibility_id(id.clone())
                            .role(Role::Label)
                            .aria_label(label.clone())
                            .child(label.clone())
                    })
                    .checked(choice == level)
                    .on_click(move |_, _, cx| {
                        _ = owner.update(cx, |view, cx| {
                            view.store.update(cx, |store, cx| {
                                store.watch_log_level(choice);
                                cx.notify();
                            });
                        });
                    }),
                )
            })
        });

    let toggles = [
        (
            Toggle::CaseSensitive,
            "log-case",
            "Aa",
            "logs.case_sensitive",
        ),
        (Toggle::WholeWord, "log-word", "ab", "logs.whole_word"),
        (Toggle::Regex, "log-regex", ".*", "logs.regex"),
    ]
    .map(|(toggle, id, text, tip)| {
        let on = state.options.is_on(toggle);
        Button::new(id)
            .accessibility_id(id)
            .ghost()
            .xsmall()
            .label(text)
            .tooltip(t!(tip))
            .selected(on)
            .toggled(on)
            .on_click(cx.listener(move |view, _, _, cx| {
                change(view, cx, |state, _, cx| {
                    state.options = state.options.flipped(toggle);
                    state.recompile(cx);
                });
            }))
    });

    let paused = state.frozen.is_some();
    let pause = Button::new("log-pause")
        .accessibility_id("log-pause")
        .icon(match paused {
            true => IconName::Play,
            false => IconName::Pause,
        })
        .label(match paused {
            true => t!("logs.resume"),
            false => t!("logs.pause"),
        })
        .on_click(cx.listener(|view, _, _, cx| {
            change(view, cx, |state, store, _| {
                state.frozen = match state.frozen.take() {
                    Some(_) => {
                        state.stick = true;
                        None
                    }
                    None => Some(state.lines(store).into_iter().cloned().collect()),
                };
                state.revision += 1;
            });
        }));
    let clear = Button::new("log-clear")
        .accessibility_id("log-clear")
        .icon(IconName::Trash)
        .label(t!("logs.clear"))
        .on_click(cx.listener(|view, _, _, cx| {
            change(view, cx, |state, store, _| {
                state.cleared = store.logs_received;
                state.frozen = state.frozen.take().map(|_| Vec::new());
                state.revision += 1;
            });
        }));

    let body = match state.rows.is_empty() {
        true => div()
            .id("logs-empty")
            .test_support()
            .accessibility_id("logs-empty")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(t!("logs.empty"))
            .into_any_element(),
        false => div()
            .size_full()
            .relative()
            .child(list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&state.scroll)),
            )
            .into_any_element(),
    };

    div()
        .size_full()
        .v_flex()
        .gap_3()
        .p_6()
        .child(super::title(t!("nav.logs")))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(level_menu)
                .child(
                    div()
                        .id("log-search")
                        .test_support()
                        .accessibility_id("log-search")
                        .w(px(260.))
                        .child(Input::new(&state.search)),
                )
                .child(div().h_flex().gap_1().children(toggles))
                .child(div().flex_1())
                .child(pause)
                .child(clear),
        )
        .children(state.matcher.as_ref().err().map(|reason| {
            div()
                .id("log-search-error")
                .test_support()
                .accessibility_id("log-search-error")
                .aria_label(SharedString::from(reason.clone()))
                .text_xs()
                .text_color(cx.theme().danger)
                .child(reason.clone())
        }))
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
