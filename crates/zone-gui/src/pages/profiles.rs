//! Profiles: subscriptions and local configs, switching, updates, overlays.
//!
//! The import bar adds profiles (a link, a YAML file picked or dropped on the page, or a config
//! typed in), the cards below show them in the order they are kept in, and each card's menu holds
//! what can be done with its profile.

mod card;
mod dialogs;
mod facts;
mod import;
mod interval;
mod menu;
mod order;

use gpui_kit::{
    AnyElement, Context, Entity, ExternalPaths, Subscription, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::Button,
        input::{InputEvent, InputState, TextareaState},
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
    },
    div,
    prelude::*,
};
use rust_i18n::t;
use zone_core::{ProfileId, ProfileSource};

use self::{import::Problem, interval::Interval};
use crate::{
    app::AppView,
    bridge::{Command, Commands, Data, Feed},
    pages::title,
    store::Store,
};

/// What this page keeps while it is open.
pub struct State {
    /// The subscription link being typed.
    url: Entity<InputState>,
    /// Why the last attempt to add a profile did not go through.
    problem: Option<Problem>,
    /// The form for a config typed in is open.
    creating: bool,
    /// What the form sent, and how many local profiles the worker had added then: it empties and
    /// closes once the worker added that one, and keeps the draft to be fixed until then.
    submitted: Option<(u64, (String, String))>,
    local_name: Entity<InputState>,
    local_yaml: Entity<TextareaState>,
    /// The new name being typed in the rename dialog, and the profile it is for.
    rename: Entity<InputState>,
    renaming: Option<ProfileId>,
    /// The interval choices of the interval dialog, and the profile they are for.
    interval: Entity<SelectState<SearchableVec<Interval>>>,
    retiming: Option<ProfileId>,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let url = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("profiles.url_placeholder").to_string())
        });
        let local_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("profiles.local_form.name").to_string())
        });
        let local_yaml = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(10)
                .placeholder(t!("profiles.local_form.yaml").to_string())
        });
        let rename = cx.new(|cx| InputState::new(window, cx));
        let interval = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(interval::CHOICES.map(Interval).to_vec()),
                None,
                window,
                cx,
            )
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &url,
                window,
                |view, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => import::submit(view, window, cx),
                    // Typing takes back the complaint about what was typed before.
                    InputEvent::Change => {
                        view.pages
                            .profiles
                            .iter_mut()
                            .for_each(|state| state.problem = None);
                        cx.notify();
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe_in(
                &rename,
                window,
                |view, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => dialogs::commit_rename(view, window, cx),
                    InputEvent::Change | InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe_in(
                &interval,
                window,
                |view, _, event: &SelectEvent<SearchableVec<Interval>>, window, cx| match event {
                    SelectEvent::Confirm(Some(choice)) => {
                        dialogs::commit_interval(view, *choice, window, cx)
                    }
                    SelectEvent::Confirm(None) => {}
                },
            ),
        ];
        Self {
            url,
            problem: None,
            creating: false,
            submitted: None,
            local_name,
            local_yaml,
            rename,
            renaming: None,
            interval,
            retiming: None,
            _subscriptions: subscriptions,
        }
    }
}

/// The realtime streams this page needs while it is open.
pub fn feeds(_store: &Store) -> Vec<Feed> {
    vec![]
}

/// What to load when the page opens.
pub fn on_enter(commands: &Commands) {
    commands.send(Command::Refresh(Data::Profiles));
}

pub fn render(
    state: &mut State,
    store: &Store,
    _commands: &Commands,
    window: &mut Window,
    cx: &Context<AppView>,
) -> AnyElement {
    // The form empties and closes once the worker added what it sent, between frames, where its
    // fields can be updated. A draft the worker refused stays, with a notice saying why.
    let (added, last) = (store.local_added.0, store.local_added.1.as_ref());
    match &state.submitted {
        Some((before, sent)) if added > *before && last == Some(sent) => {
            state.submitted = None;
            state.creating = false;
            let (name, yaml) = (state.local_name.clone(), state.local_yaml.clone());
            window.on_next_frame(move |window, cx| {
                name.update(cx, |input, cx| input.set_value("", window, cx));
                yaml.update(cx, |input, cx| input.set_value("", window, cx));
            });
            // The form is gone from this frame: nothing else would ask for the next one.
            window.refresh();
        }
        Some(_) | None => {}
    }
    let any_remote = store
        .profiles
        .iter()
        .any(|profile| matches!(profile.source, ProfileSource::Remote { .. }));
    let body = match store.profiles.is_empty() {
        true => card::empty(cx),
        false => card::list(store, cx),
    };
    let primary = cx.theme().primary;
    div()
        .id("profiles-page")
        .test_support()
        .accessibility_id("profiles-page")
        .size_full()
        .v_flex()
        .gap_4()
        .p_6()
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(primary.opacity(0.06)))
        .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| {
            import::add_files(paths.paths().to_vec(), cx)
        }))
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(title(t!("nav.profiles").to_string()))
                .children(any_remote.then(|| {
                    Button::new("profiles-update-all")
                        .accessibility_id("profiles-update-all")
                        .label(t!("profiles.update_all").to_string())
                        .on_click(cx.listener(|view, _, _, _| {
                            view.commands.send(Command::UpdateAllProfiles)
                        }))
                })),
        )
        .child(import::bar(state, cx))
        .children(
            state
                .problem
                .as_ref()
                .map(|problem| import::problem_line(problem, cx)),
        )
        .children(state.creating.then(|| import::local_form(state, cx)))
        .child(body)
        .into_any_element()
}
