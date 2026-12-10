//! The window: title bar, sidebar, and the open page, drawn from the shared store.

mod save;

use std::collections::HashSet;

use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    base::TestSupportExt as _,
    component::{ActiveTheme as _, StyledExt as _},
    div,
};
use zone_core::{SidebarLayout, Switch, ThemeMode};

pub use self::save::Draft;
use crate::{
    bridge::{Command, Commands, Data, Feed},
    motion::Pointer,
    pages::{self, PageStates, settings::Subpage},
    sidebar::{Fold, Moving, Press, Reported, SettingsMenu},
    store::{Startup, Store},
};

/// The pages in sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    Proxies,
    Profiles,
    Connections,
    Rules,
    Logs,
    Unlock,
    Settings,
}

impl Page {
    pub const ALL: [Self; 8] = [
        Self::Home,
        Self::Proxies,
        Self::Profiles,
        Self::Connections,
        Self::Rules,
        Self::Logs,
        Self::Unlock,
        Self::Settings,
    ];

    /// The id of the page's sidebar row, also its stem in translation keys (`nav.<id>`).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Proxies => "proxies",
            Self::Profiles => "profiles",
            Self::Connections => "connections",
            Self::Rules => "rules",
            Self::Logs => "logs",
            Self::Unlock => "unlock",
            Self::Settings => "settings",
        }
    }

    /// Pages whose state is large (tables of connections, thousands of log lines and rules) are
    /// dropped when left and rebuilt on the next visit.
    const fn heavy(self) -> bool {
        match self {
            Self::Connections | Self::Logs | Self::Rules => true,
            Self::Home | Self::Proxies | Self::Profiles | Self::Unlock | Self::Settings => false,
        }
    }
}

/// The streams the window always shows: the sidebar's traffic meter.
const WINDOW_FEEDS: [Feed; 1] = [Feed::Traffic];

pub struct AppView {
    pub(crate) store: Entity<Store>,
    pub(crate) commands: Commands,
    pub(crate) page: Page,
    pub(crate) pages: PageStates,
    /// The sidebar's menu of the settings page's sections.
    pub(crate) settings_menu: SettingsMenu,
    /// Whether the pointer is on the logo in the title bar, which tilts it.
    pub(crate) logo: Pointer,
    /// The sidebar folding and unfolding.
    pub(crate) fold: Fold,
    /// The last press on the sidebar's edge, which a drag of it starts from.
    pub(crate) sidebar_press: Option<Press>,
    /// The feeds this window has asked the worker for.
    feeds: HashSet<Feed>,
    /// Settings changes waiting for their control to stand still (see [`save`]).
    drafts: save::Drafts,
    /// The store changing, this window closing, and the desktop's appearance changing.
    _subscriptions: [Subscription; 3],
}

impl AppView {
    pub fn new(
        store: Entity<Store>,
        commands: Commands,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observed = cx.observe(&store, |view: &mut Self, store, cx| {
            let (layout, reported) = match store.read(cx).reported_settings() {
                Some(settings) => (settings.ui.sidebar, Reported::Yes),
                None => (store.read(cx).settings.ui.sidebar, Reported::No),
            };
            let before = view.fold.target();
            view.fold.follow(layout, reported, cx);
            // The settings menu lives in the unfolded sidebar: it shuts as the sidebar folds, and
            // opens again as it unfolds on the settings page, whose tabs stood in for it.
            match (before == layout, layout, view.page) {
                (true, _, _) => {}
                (false, SidebarLayout::Collapsed, _) => view.settings_menu.close(cx),
                (false, SidebarLayout::Expanded, Page::Settings) => view.settings_menu.open(),
                (
                    false,
                    SidebarLayout::Expanded,
                    Page::Home
                    | Page::Proxies
                    | Page::Profiles
                    | Page::Connections
                    | Page::Rules
                    | Page::Logs
                    | Page::Unlock,
                ) => {}
            }
            view.sync_feeds(cx);
            cx.notify();
        });
        // The view is still alive when its window's close is reported, and it outlives the
        // window only when something else holds it; so the drafts are saved here.
        let (this, this_window) = (cx.weak_entity(), window.window_handle().window_id());
        let closed = cx.on_window_closed(move |cx, closed| {
            if closed == this_window {
                _ = this.update(cx, |view, cx| view.flush(cx));
            }
        });
        // The desktop turned light or dark, or the window opened: a System theme follows it. Until
        // the worker reports the settings, the ones applied at startup stay.
        let desktop = cx.observe_window_appearance(window, |view: &mut Self, window, cx| {
            let following = view
                .store
                .read(cx)
                .reported_settings()
                .filter(|settings| settings.ui.theme == ThemeMode::System)
                .cloned();
            if let Some(settings) = following {
                crate::theme(&settings, window.appearance(), cx);
            }
        });
        let sidebar = store.read(cx).settings.ui.sidebar;
        let mut view = Self {
            store,
            commands,
            page: Page::Home,
            pages: PageStates::default(),
            settings_menu: SettingsMenu::default(),
            logo: Pointer::Away,
            fold: Fold::new(sidebar, cx.background_executor().now()),
            sidebar_press: None,
            feeds: HashSet::new(),
            drafts: save::Drafts::default(),
            _subscriptions: [observed, closed, desktop],
        };
        view.enter(Page::Home, window, cx);
        cx.on_release(|view: &mut Self, _| {
            view.feeds
                .drain()
                .for_each(|feed| view.commands.send(Command::Watch(feed, Switch::Off)));
        })
        .detach();
        view
    }

    /// Show `page`. Any page but settings shuts the settings menu, whose sections belong to it.
    pub fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == self.page {
            return;
        }
        match page {
            Page::Settings => {}
            Page::Home
            | Page::Proxies
            | Page::Profiles
            | Page::Connections
            | Page::Rules
            | Page::Logs
            | Page::Unlock => self.settings_menu.close(cx),
        }
        let left = std::mem::replace(&mut self.page, page);
        self.flush(cx);
        if left.heavy() {
            self.drop_state(left);
        }
        self.enter(page, window, cx);
        cx.notify();
    }

    /// Show `subpage` of the settings page, with the settings menu open where the sidebar is
    /// unfolded; folded, the page's tabs stand in for it. Leaving a subpage saves the drafts, as
    /// leaving a page does.
    pub fn open_settings(&mut self, subpage: Subpage, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.read(cx).settings.ui.sidebar {
            SidebarLayout::Expanded => self.settings_menu.open(),
            SidebarLayout::Collapsed => {}
        }
        self.navigate(Page::Settings, window, cx);
        let left = self
            .pages
            .settings
            .as_mut()
            .map(|settings| std::mem::replace(&mut settings.subpage, subpage));
        match left {
            Some(left) if left != subpage => self.flush(cx),
            Some(_) | None => {}
        }
        // The Core subpage shows the cores this machine has and the latest release, which can
        // change while the app runs: they are looked up whenever it is opened.
        match subpage {
            Subpage::Core => self.commands.send(Command::Refresh(Data::CoreRelease)),
            Subpage::General | Subpage::Data | Subpage::About => {}
        }
        cx.notify();
    }

    fn enter(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            Page::Home => {
                if self.pages.home.is_none() {
                    self.pages.home = Some(pages::home::State::new(window, cx));
                }
                pages::home::on_enter(&self.commands);
            }
            Page::Proxies => {
                if self.pages.proxies.is_none() {
                    self.pages.proxies = Some(pages::proxies::State::new(window, cx));
                }
                pages::proxies::on_enter(&self.commands);
            }
            Page::Profiles => {
                if self.pages.profiles.is_none() {
                    self.pages.profiles = Some(pages::profiles::State::new(window, cx));
                }
                pages::profiles::on_enter(&self.commands);
            }
            Page::Connections => {
                if self.pages.connections.is_none() {
                    self.pages.connections = Some(pages::connections::State::new(window, cx));
                }
                pages::connections::on_enter(&self.commands);
            }
            Page::Rules => {
                if self.pages.rules.is_none() {
                    self.pages.rules = Some(pages::rules::State::new(window, cx));
                }
                pages::rules::on_enter(&self.commands);
            }
            Page::Logs => {
                if self.pages.logs.is_none() {
                    self.pages.logs = Some(pages::logs::State::new(window, cx));
                }
                pages::logs::on_enter(&self.commands);
            }
            Page::Unlock => {
                if self.pages.unlock.is_none() {
                    self.pages.unlock = Some(pages::unlock::State::new(window, cx));
                }
                pages::unlock::on_enter(&self.commands);
            }
            Page::Settings => {
                if self.pages.settings.is_none() {
                    self.pages.settings = Some(pages::settings::State::new(window, cx));
                }
                pages::settings::on_enter(&self.commands);
            }
        }
        self.sync_feeds(cx);
    }

    fn drop_state(&mut self, page: Page) {
        match page {
            Page::Connections => self.pages.connections = None,
            Page::Logs => self.pages.logs = None,
            Page::Rules => self.pages.rules = None,
            Page::Home | Page::Proxies | Page::Profiles | Page::Unlock | Page::Settings => {}
        }
    }

    /// Ask the worker for exactly the feeds the window and the open page need.
    fn sync_feeds(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let page_feeds = match self.page {
            Page::Home => pages::home::feeds(store),
            Page::Proxies => pages::proxies::feeds(store),
            Page::Profiles => pages::profiles::feeds(store),
            Page::Connections => pages::connections::feeds(store),
            Page::Rules => pages::rules::feeds(store),
            Page::Logs => pages::logs::feeds(store),
            Page::Unlock => pages::unlock::feeds(store),
            Page::Settings => pages::settings::feeds(store),
        };
        let wanted: HashSet<Feed> = WINDOW_FEEDS.into_iter().chain(page_feeds).collect();
        self.feeds
            .difference(&wanted)
            .for_each(|feed| self.commands.send(Command::Watch(*feed, Switch::Off)));
        wanted
            .difference(&self.feeds)
            .for_each(|feed| self.commands.send(Command::Watch(*feed, Switch::On)));
        self.feeds = wanted;
    }

    fn page_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let commands = &self.commands;
        match self.page {
            Page::Home => self
                .pages
                .home
                .as_mut()
                .map(|state| pages::home::render(state, store, commands, window, cx)),
            Page::Proxies => self
                .pages
                .proxies
                .as_mut()
                .map(|state| pages::proxies::render(state, store, commands, window, cx)),
            Page::Profiles => self
                .pages
                .profiles
                .as_mut()
                .map(|state| pages::profiles::render(state, store, commands, window, cx)),
            Page::Connections => self
                .pages
                .connections
                .as_mut()
                .map(|state| pages::connections::render(state, store, commands, window, cx)),
            Page::Rules => self
                .pages
                .rules
                .as_mut()
                .map(|state| pages::rules::render(state, store, commands, window, cx)),
            Page::Logs => self
                .pages
                .logs
                .as_mut()
                .map(|state| pages::logs::render(state, store, commands, window, cx)),
            Page::Unlock => self
                .pages
                .unlock
                .as_mut()
                .map(|state| pages::unlock::render(state, store, commands, window, cx)),
            Page::Settings => self
                .pages
                .settings
                .as_mut()
                .map(|state| pages::settings::render(state, store, commands, window, cx)),
        }
        .unwrap_or_else(|| div().into_any_element())
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failed = match &self.store.read(cx).startup {
            Startup::Failed(reason, remedy) => Some((reason.clone(), *remedy)),
            Startup::Starting | Startup::Ready => None,
        };
        let body = match (failed, self.page) {
            (Some((reason, remedy)), Page::Home) => {
                crate::chrome::start_failed(reason, remedy, self, cx)
            }
            (Some(_), _) | (None, _) => self.page_body(window, cx),
        };
        // The sidebar folding draws one frame after another until it is at rest.
        let unfolded = crate::sidebar::unfolded(self.sidebar_width(cx));
        let frame = self.fold.at(cx.background_executor().now(), unfolded);
        match frame.moving() {
            Moving::Yes => window.request_animation_frame(),
            Moving::No => {}
        }
        div()
            .size_full()
            .v_flex()
            .bg(cx.theme().muted)
            .text_color(cx.theme().foreground)
            .child(crate::chrome::title_bar(self, frame, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .h_flex()
                    // Stretched, not centred: centring the page's frame with its bottom margin
                    // would lift it into the title bar.
                    .items_stretch()
                    .child(crate::sidebar::sidebar(self, frame, window, cx))
                    .child(crate::sidebar::edge(cx))
                    .child(
                        div()
                            .id("page-frame")
                            .test_support()
                            .accessibility_id("page-frame")
                            .flex_1()
                            .min_w_0()
                            .mr_2()
                            .mb_2()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().background)
                            .overflow_hidden()
                            .child(body),
                    ),
            )
    }
}
