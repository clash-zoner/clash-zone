//! The controls that hold a value of their own and tie it to one setting: text fields and choice
//! lists, and the [`Binder`] that makes them.
//!
//! A control is refilled only when the setting it reads has changed, so an unrelated save does
//! not undo a form that is still being filled in. A text field that has the focus is refilled too,
//! unless the user typed in it since it last committed or was filled: text it committed is only
//! what the worker may yet put back, whereas text typed since is the user's own.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement, SharedString, Subscription,
    Window,
    base::TestSupportExt as _,
    component::{
        IndexPath,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        searchable_list::SearchableListItem,
        select::{SelectEvent, SelectState},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use zone_core::Settings;

use crate::app::AppView;

/// A control that fills itself from the settings the worker reported.
pub type Fill = Box<dyn Fn(&Settings, &mut Window, &mut App)>;

/// Text that is not a valid value for its setting; the field goes back to the saved value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid;
/// What a text field edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One line, saved on Enter or when it loses focus.
    Line,
    /// One line shown as dots, with a button to reveal it.
    Secret,
    /// Several lines, saved when it loses focus: Enter starts a new line.
    Block,
}

/// The state of a text field, one line or several.
#[derive(Clone)]
pub enum Text {
    Line(Entity<InputState>),
    /// A line shown as dots, with a button to reveal it.
    Secret(Entity<InputState>),
    Block(Entity<TextareaState>),
}

impl Text {
    pub fn value(&self, cx: &App) -> String {
        match self {
            Self::Line(input) | Self::Secret(input) => input.read(cx).value().to_string(),
            Self::Block(input) => input.read(cx).value().to_string(),
        }
    }

    pub fn set(&self, value: String, window: &mut Window, cx: &mut App) {
        match self {
            Self::Line(input) | Self::Secret(input) => {
                input.update(cx, |input, cx| input.set_value(value, window, cx))
            }
            Self::Block(input) => input.update(cx, |input, cx| input.set_value(value, window, cx)),
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> bool {
        match self {
            Self::Line(input) | Self::Secret(input) => {
                input.read(cx).focus_handle(cx).is_focused(window)
            }
            Self::Block(input) => input.read(cx).focus_handle(cx).is_focused(window),
        }
    }

    /// The field as an element a test finds by `id`, and a reader by `label`.
    pub fn render(&self, id: &'static str, label: impl Into<SharedString>) -> AnyElement {
        let label = label.into();
        match self {
            Self::Line(input) => Input::new(input)
                .id(id)
                .accessibility_id(id)
                .aria_label(label)
                .into_any_element(),
            Self::Secret(input) => Input::new(input)
                .id(id)
                .accessibility_id(id)
                .aria_label(label)
                .mask_toggle()
                .into_any_element(),
            Self::Block(input) => div()
                .id(id)
                .test_support()
                .accessibility_id(id)
                .child(Textarea::new(input).aria_label(label).h(px(96.)))
                .into_any_element(),
        }
    }
}

/// How a label is found: an entry of the translations, or text that is the same in every language.
#[derive(Clone)]
enum Label {
    Key(&'static str),
    Text(SharedString),
}

/// One entry of a choice list and the value it stands for.
#[derive(Clone)]
pub struct Choice<T> {
    value: T,
    label: Label,
}

impl<T> Choice<T> {
    /// An entry named by a translation key, so it follows the language.
    pub const fn named(key: &'static str, value: T) -> Self {
        Self {
            value,
            label: Label::Key(key),
        }
    }

    /// An entry whose label is the same in every language, such as a language's own name.
    pub fn text(label: impl Into<SharedString>, value: T) -> Self {
        Self {
            value,
            label: Label::Text(label.into()),
        }
    }
}

impl<T: Clone + PartialEq + 'static> SearchableListItem for Choice<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        match &self.label {
            Label::Key(key) => t!(*key).into(),
            Label::Text(text) => text.clone(),
        }
    }

    fn value(&self) -> &T {
        &self.value
    }
}

/// A list of choices as the kit's select holds it.
pub type Choices<T> = Vec<Choice<T>>;

/// The state of a select over values of `T`.
pub type Pick<T> = Entity<SelectState<Choices<T>>>;

/// The value a select shows, if it shows one.
pub fn picked<T: Clone + PartialEq + 'static>(pick: &Pick<T>, cx: &App) -> Option<T> {
    pick.read(cx).selected_value().cloned()
}

/// Makes the controls of a page and keeps what ties them to the settings: how each is filled, and
/// the subscriptions that carry the user's edits back.
pub struct Binder<'a, 'b> {
    pub window: &'a mut Window,
    pub cx: &'a mut Context<'b, AppView>,
    pub fills: Vec<Fill>,
    pub subscriptions: Vec<Subscription>,
}

/// Whether a select has a search box.
#[derive(Debug, Clone, Copy)]
enum Search {
    Off,
    On,
}

impl<'a, 'b> Binder<'a, 'b> {
    pub fn new(window: &'a mut Window, cx: &'a mut Context<'b, AppView>) -> Self {
        Self {
            window,
            cx,
            fills: Vec::new(),
            subscriptions: Vec::new(),
        }
    }

    /// A text field showing `read` of the settings, where `None` means the setting does not apply
    /// at the moment and the field keeps what it holds. What the user entered goes to `commit`
    /// when the field is done (see [`Kind`]); `Err` puts the saved text back.
    pub fn field(
        &mut self,
        kind: Kind,
        read: fn(&Settings) -> Option<String>,
        commit: fn(&mut AppView, &str, &mut Context<AppView>) -> Result<(), Invalid>,
    ) -> Text {
        let window = &mut *self.window;
        let text = match kind {
            Kind::Line => Text::Line(self.cx.new(|cx| InputState::new(window, cx))),
            Kind::Secret => {
                Text::Secret(self.cx.new(|cx| InputState::new(window, cx).masked(true)))
            }
            Kind::Block => Text::Block(self.cx.new(|cx| TextareaState::new(window, cx))),
        };
        // The text the field last committed or was filled with: while the field still holds it,
        // the user has not typed since, so a fill may replace it even though the field has the
        // focus.
        let synced = Rc::new(RefCell::new(String::new()));
        let handler = {
            let (text, synced) = (text.clone(), Rc::clone(&synced));
            move |view: &mut AppView,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<AppView>| match (event, kind) {
                (InputEvent::Blur, _)
                | (InputEvent::PressEnter { .. }, Kind::Line | Kind::Secret) => {
                    let entered = text.value(cx);
                    match commit(view, &entered, cx) {
                        Ok(()) => *synced.borrow_mut() = entered,
                        Err(Invalid) => {
                            if let Some(saved) = read(&view.store.read(cx).settings) {
                                *synced.borrow_mut() = saved.clone();
                                text.set(saved, window, cx);
                            }
                        }
                    }
                }
                (InputEvent::PressEnter { .. }, Kind::Block)
                | (InputEvent::Change | InputEvent::Focus, _) => {}
            }
        };
        let subscription = match &text {
            Text::Line(input) | Text::Secret(input) => {
                self.cx
                    .subscribe_in(input, self.window, move |view, _, event, window, cx| {
                        handler(view, event, window, cx)
                    })
            }
            Text::Block(input) => {
                self.cx
                    .subscribe_in(input, self.window, move |view, _, event, window, cx| {
                        handler(view, event, window, cx)
                    })
            }
        };
        self.subscriptions.push(subscription);
        let filled = text.clone();
        let before = RefCell::new(None);
        self.fills.push(Box::new(move |settings, window, cx| {
            let saved = read(settings);
            let changed = before.replace(Some(saved.clone())) != Some(saved.clone());
            let typing = filled.focused(window, cx) && *synced.borrow() != filled.value(cx);
            if let (Some(saved), true, false) = (saved, changed, typing) {
                *synced.borrow_mut() = saved.clone();
                filled.set(saved, window, cx);
            }
        }));
        text
    }

    /// A select over `choices` showing `read` of the settings, where `None` means the setting
    /// does not apply at the moment and the select keeps its choice. It starts on the first
    /// choice. A choice by the user goes to `on_pick`.
    pub fn pick<T: Clone + PartialEq + 'static>(
        &mut self,
        choices: Choices<T>,
        read: fn(&Settings) -> Option<T>,
        on_pick: fn(&mut AppView, T, &mut Context<AppView>),
    ) -> Pick<T> {
        self.build(Search::Off, choices, read, on_pick)
    }

    /// Like [`Self::pick`], with a search box above a list that is too long to scan.
    pub fn search_pick<T: Clone + PartialEq + 'static>(
        &mut self,
        choices: Choices<T>,
        read: fn(&Settings) -> Option<T>,
        on_pick: fn(&mut AppView, T, &mut Context<AppView>),
    ) -> Pick<T> {
        self.build(Search::On, choices, read, on_pick)
    }

    fn build<T: Clone + PartialEq + 'static>(
        &mut self,
        search: Search,
        choices: Choices<T>,
        read: fn(&Settings) -> Option<T>,
        on_pick: fn(&mut AppView, T, &mut Context<AppView>),
    ) -> Pick<T> {
        let window = &mut *self.window;
        let select = self.cx.new(|cx| {
            SelectState::new(choices, Some(IndexPath::default()), window, cx)
                .searchable(matches!(search, Search::On))
        });
        let subscription = self.cx.subscribe_in(
            &select,
            self.window,
            move |view, _, event: &SelectEvent<Choices<T>>, _, cx| match event {
                SelectEvent::Confirm(Some(value)) => on_pick(view, value.clone(), cx),
                SelectEvent::Confirm(None) => {}
            },
        );
        self.subscriptions.push(subscription);
        let filled = select.clone();
        let before = RefCell::new(None);
        self.fills.push(Box::new(move |settings, window, cx| {
            let saved = read(settings);
            let changed = before.replace(Some(saved.clone())) != Some(saved.clone());
            if let (Some(value), true) = (saved, changed) {
                filled.update(cx, |select, cx| {
                    select.set_selected_value(&value, window, cx)
                });
            }
        }));
        select
    }
}
