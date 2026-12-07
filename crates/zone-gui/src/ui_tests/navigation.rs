use std::time::Duration;

use gpui_kit::{AppContext as _, TestAppContext, point, px, test::TestWindowExt as _};
use mihomo_client::Traffic;
use zone_core::{CoreState, Settings, SidebarLayout, Switch, UiSettings};

use super::{Ui, save};
use crate::{
    app::Page,
    bridge::{Command, Data, Event, Feed, Remedy},
};

#[gpui_kit::test]
fn opening_asks_for_home_data_and_the_traffic_meter(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let mut sent = ui.sent();
    sent.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(
        sent,
        vec![
            Command::Refresh(Data::Configs),
            Command::Refresh(Data::Proxies),
            Command::Refresh(Data::ProxyProviders),
            Command::Watch(Feed::Memory, Switch::On),
            Command::Watch(Feed::Traffic, Switch::On),
        ]
    );
}

#[gpui_kit::test]
fn the_sidebar_switches_pages_and_their_feeds(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-connections");
    let to_connections = ui.sent();
    ui.click("nav-rules");
    let to_rules = ui.sent();
    assert_eq!(
        (ui.read(|view, _| view.page), to_connections, to_rules),
        (
            Page::Rules,
            vec![
                Command::Watch(Feed::Memory, Switch::Off),
                Command::Watch(Feed::Connections, Switch::On),
            ],
            vec![
                Command::Refresh(Data::Rules),
                Command::Refresh(Data::RuleProviders),
                Command::Watch(Feed::Connections, Switch::Off),
            ],
        )
    );
}

/// The title bar graphs the last minute's traffic beside its rates, and clicking the meter opens
/// the home page, whose traffic card graphs it in full.
#[gpui_kit::test]
fn the_title_bar_graphs_the_traffic_and_opens_the_home_page_on_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let first = ui.try_find("traffic-graph").is_some();
    [(1024, 2048), (3072, 4096)]
        .into_iter()
        .for_each(|(up, down)| {
            ui.receive(Event::Traffic(Traffic {
                up,
                down,
                up_total: 0,
                down_total: 0,
            }));
        });
    let rates = ui.find("traffic-meter").label().map(str::to_owned);
    let graphed = ui.try_find("traffic-graph").is_some();
    ui.click("nav-rules");
    ui.click("traffic-meter");
    assert_eq!(
        (first, graphed, rates, ui.read(|view, _| view.page)),
        (
            false,
            true,
            Some("↑ 3.0 KB/s ↓ 4.0 KB/s".into()),
            Page::Home
        )
    );
}

fn with_sidebar(sidebar: SidebarLayout) -> Settings {
    Settings {
        ui: UiSettings {
            sidebar,
            ..UiSettings::default()
        },
        ..Settings::default()
    }
}

#[gpui_kit::test]
fn the_sidebar_folds_to_its_icons_and_saves_that(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Stopped));
    ui.receive(Event::Settings(Box::default()));
    ui.sent();
    let wide = ui.find("nav-home").bounds().size.width;
    ui.click("sidebar-toggle");
    let collapse = ui.sent();
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    // The folded row's name and tooltip are the kit's `SidebarMenuItem`'s, on an element of its
    // own that tests cannot query.
    let collapsed = ui.find("nav-home").bounds().size.width < wide;
    ui.click("sidebar-toggle");
    assert_eq!(
        (collapse, collapsed, ui.sent()),
        (
            vec![save(
                Settings::default(),
                with_sidebar(SidebarLayout::Collapsed)
            )],
            true,
            // The first save is not answered yet, so this one builds on it.
            vec![save(
                with_sidebar(SidebarLayout::Collapsed),
                Settings::default()
            )],
        )
    );
}

#[gpui_kit::test]
fn the_sidebar_is_not_saved_before_the_worker_reports_the_settings(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("sidebar-toggle");
    let starting = ui.sent();
    // A started session reports the core's state first, then the settings.
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    ui.click("sidebar-toggle");
    assert_eq!((starting, ui.sent()), (vec![], vec![]));
}

#[gpui_kit::test]
fn the_title_bar_follows_the_core(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let status = |ui: &mut Ui| {
        ui.find("core-status")
            .label()
            .map(|label| label.to_string())
    };
    let stopped = status(&mut ui);
    ui.receive(Event::Core(CoreState::Running {
        version: "1.19.34".into(),
    }));
    let running = status(&mut ui);
    let failure_before = ui.try_find("start-failed-reason").is_some();
    ui.receive(Event::StartFailed(
        "no mihomo binary found".into(),
        Remedy::DownloadCore,
    ));
    assert_eq!(
        (
            stopped,
            running,
            failure_before,
            ui.try_find("start-failed-reason").is_some(),
        ),
        (
            Some("Core not running".into()),
            Some("Core 1.19.34".into()),
            false,
            true,
        )
    );
}

/// The gear opens and shuts the settings menu without leaving the page; a subpage opens the
/// settings page on it, with each of its sections, and another page shuts the menu.
#[gpui_kit::test]
fn the_gear_opens_a_menu_of_the_settings_subpages(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Settings(Box::default()));
    // Whether the menu shows its subpages, and the page's title.
    let seen = |ui: &mut Ui| {
        (
            ui.try_find("nav-settings-general").is_some(),
            ui.find("page-title").label().map(str::to_owned),
        )
    };
    let closed = seen(&mut ui);
    ui.click("nav-settings");
    let opened = seen(&mut ui);
    ui.click("nav-settings-core");
    ui.frames();
    let sections = [
        "settings-core-port",
        "settings-tun-enable",
        "settings-system-proxy",
    ]
    .map(|id| ui.try_find(id).is_some());
    let core = (seen(&mut ui), sections);
    ui.click("nav-settings");
    let shut_on_the_page = seen(&mut ui);
    ui.click("nav-settings");
    ui.click("nav-home");
    let home = seen(&mut ui);
    assert_eq!(
        (closed, opened, core, shut_on_the_page, home),
        (
            (false, Some("Home".into())),
            (true, Some("Home".into())),
            ((true, Some("Core".into())), [true, true, true]),
            (false, Some("Core".into())),
            (false, Some("Home".into())),
        )
    );
}

/// Without reduced motion the subpages slide shut before they are left out.
#[gpui_kit::test]
fn the_settings_menu_slides_shut_before_its_subpages_go(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.cx.update(|cx| cx.set_reduce_motion(false));
    ui.receive(Event::Settings(Box::default()));
    ui.click("nav-settings");
    ui.click("nav-settings");
    let sliding = ui.try_find("nav-settings-core").is_some();
    ui.advance(std::time::Duration::from_secs(1));
    assert_eq!(
        (sliding, ui.try_find("nav-settings-core").is_some()),
        (true, false)
    );
}

/// The proxy mode and the core's state stand at the title bar's right end, the fold button in the
/// title bar at the sidebar's right edge, and the gear in the sidebar's bottom left corner.
#[gpui_kit::test]
fn the_core_state_is_top_right_the_fold_button_over_the_sidebar_edge_and_the_gear_bottom_left(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::open(cx);
    ui.receive(super::home::configs(mihomo_client::Mode::Rule));
    let window = ui
        .cx
        .update_window(ui.window, |_, window, _| window.viewport_size())
        .expect("the window closed");
    let status = ui.find("core-status").bounds();
    let mode = ui.find("title-mode").bounds();
    let gear = ui.find("nav-settings").bounds();
    let last_page = ui.find("nav-unlock").bounds();
    let (toggle, first_page) = (
        ui.find("sidebar-toggle").bounds(),
        ui.find("nav-home").bounds(),
    );
    assert_eq!(
        (
            status.right() > window.width - px(160.),
            status.top() < px(44.),
            gear.left() < px(16.),
            gear.bottom() > window.height - px(48.),
            gear.top() > last_page.bottom(),
            toggle.bottom() <= first_page.top(),
            toggle.left() >= first_page.right(),
            mode.right() <= status.left() && mode.left() > window.width - px(260.),
        ),
        (true, true, true, true, true, true, true, true)
    );
}

/// Whether the sidebar's rows are as wide as unfolded ones, with room for their labels; folded,
/// a row is as wide as its icon.
fn labelled(ui: &mut Ui) -> bool {
    ui.find("nav-home").bounds().size.width > px(100.)
}

/// A window that opens on a folded sidebar shows it folded, without folding it first.
#[gpui_kit::test]
fn a_sidebar_reported_folded_is_drawn_folded_at_once(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.cx.update(|cx| cx.set_reduce_motion(false));
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    assert!(!labelled(&mut ui));
}

/// Folded, the sidebar has no room for the settings menu: the gear opens the settings page, whose
/// tabs pick the subpage.
#[gpui_kit::test]
fn the_folded_sidebar_s_gear_opens_the_settings_page_with_tabs(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    ui.click("nav-settings");
    ui.frames();
    let opened = (
        ui.find("page-title").label().map(str::to_owned),
        ui.try_find("nav-settings-general").is_some(),
        ui.try_find("settings-theme").is_some(),
    );
    // The second tab: Core.
    ui.act(|window, cx| window.within("settings-tabs").click(1_usize, cx));
    ui.frames();
    assert_eq!(
        (opened, ui.try_find("settings-core-port").is_some()),
        ((Some("Settings".into()), false, true), true)
    );
}

/// The settings menu shuts as the sidebar folds, and opens again as it unfolds on the settings
/// page.
#[gpui_kit::test]
fn the_settings_menu_folds_away_with_the_sidebar(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Settings(Box::default()));
    ui.click("nav-settings");
    ui.click("nav-settings-core");
    let unfolded = ui.try_find("nav-settings-data").is_some();
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    let folded = ui.try_find("nav-settings-data").is_some();
    ui.receive(Event::Settings(Box::default()));
    assert_eq!(
        (unfolded, folded, ui.try_find("nav-settings-data").is_some()),
        (true, false, true)
    );
}

/// Drag the sidebar's edge `by` pixels across.
fn drag_edge(ui: &mut Ui, by: f32) {
    let from = ui.find("sidebar-edge").bounds().center();
    ui.act(|window, cx| window.drag(from, point(from.x + px(by), from.y), cx));
}

/// Dragging the sidebar's edge resizes it within the widths it drags between, which is saved once
/// the drag stands still. Dragged far enough in, the sidebar folds at once, keeping the width it
/// had; a drag back out unfolds it that wide, and only a drag past that widens it.
#[gpui_kit::test]
fn dragging_the_sidebar_edge_resizes_and_folds_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Stopped));
    ui.receive(Event::Settings(Box::default()));
    ui.sent();
    let sidebar = |layout: SidebarLayout, width: u16| Settings {
        ui: UiSettings {
            sidebar: layout,
            sidebar_width: width,
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    let answer = |ui: &mut Ui, settings: Settings| {
        ui.receive(Event::Settings(Box::new(settings)));
        ui.receive(Event::SaveAnswered);
    };
    // A row spans the sidebar but its 8px padding on either side.
    let width = |ui: &mut Ui| f32::from(ui.find("nav-home").bounds().size.width) + 16.;
    let start = width(&mut ui);
    drag_edge(&mut ui, 60.);
    let (wider, while_dragging) = (width(&mut ui), ui.sent());
    ui.advance(Duration::from_millis(900));
    let resized = ui.sent();
    answer(&mut ui, sidebar(SidebarLayout::Expanded, 248));
    drag_edge(&mut ui, -200.);
    let folding = ui.sent();
    answer(&mut ui, sidebar(SidebarLayout::Collapsed, 248));
    let folded = width(&mut ui);
    drag_edge(&mut ui, 60.);
    let unfolding = ui.sent();
    answer(&mut ui, sidebar(SidebarLayout::Expanded, 248));
    let unfolded = width(&mut ui);
    drag_edge(&mut ui, 200.);
    let widest = width(&mut ui);
    ui.advance(Duration::from_millis(900));
    let widened = ui.sent();
    assert_eq!(
        (
            [start, wider, folded, unfolded, widest],
            while_dragging,
            [resized, folding, unfolding, widened]
        ),
        (
            [188., 248., 46., 248., 280.],
            vec![],
            [
                vec![save(
                    sidebar(SidebarLayout::Expanded, 188),
                    sidebar(SidebarLayout::Expanded, 248)
                )],
                vec![save(
                    sidebar(SidebarLayout::Expanded, 248),
                    sidebar(SidebarLayout::Collapsed, 248)
                )],
                vec![save(
                    sidebar(SidebarLayout::Collapsed, 248),
                    sidebar(SidebarLayout::Expanded, 248)
                )],
                vec![save(
                    sidebar(SidebarLayout::Expanded, 248),
                    sidebar(SidebarLayout::Expanded, 280)
                )],
            ]
        )
    );
}

/// The icons stand where they did once the folded sidebar draws them alone: its rows are as tall
/// as the unfolded ones, so none moves up or down.
#[gpui_kit::test]
fn folding_moves_no_icon_up_or_down(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Settings(Box::default()));
    let rows = |ui: &mut Ui| {
        ["nav-home", "nav-unlock", "nav-settings"].map(|id| ui.find(id).bounds().center().y)
    };
    let unfolded = rows(&mut ui);
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    let folded = (labelled(&mut ui), rows(&mut ui));
    assert_eq!(folded, (false, unfolded));
}

/// A drag that folds the sidebar folds it from where it drew it: the sidebar does not spring back
/// out to the wider width it keeps for unfolding again, which the fold button brings back.
#[gpui_kit::test]
fn a_dragged_sidebar_folds_from_where_the_drag_drew_it(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.receive(Event::Core(CoreState::Stopped));
    let wide = |layout: SidebarLayout| Settings {
        ui: UiSettings {
            sidebar: layout,
            sidebar_width: 280,
            ..UiSettings::default()
        },
        ..Settings::default()
    };
    ui.receive(Event::Settings(Box::new(wide(SidebarLayout::Expanded))));
    ui.sent();
    let width = |ui: &mut Ui| f32::from(ui.find("nav-home").bounds().size.width) + 16.;
    // The drag moves in steps: down to the narrowest the unfolded sidebar goes, then past where
    // it folds.
    drag_edge(&mut ui, -200.);
    let (folding, drawn) = (ui.sent(), width(&mut ui));
    ui.receive(Event::Settings(Box::new(wide(SidebarLayout::Collapsed))));
    ui.receive(Event::SaveAnswered);
    let folded = width(&mut ui);
    ui.click("sidebar-toggle");
    ui.receive(Event::Settings(Box::new(wide(SidebarLayout::Expanded))));
    let unfolded = width(&mut ui);
    assert_eq!(
        (folding, [drawn, folded, unfolded]),
        (
            vec![save(
                wide(SidebarLayout::Expanded),
                wide(SidebarLayout::Collapsed)
            )],
            [160., 46., 280.]
        )
    );
}

/// The rows narrow and widen with the folding sidebar, so the selected row's card keeps ending
/// where the sidebar's padding starts, unfolded, folding, folded and unfolding: it never runs under
/// the moving edge to jump back once the sidebar draws its icons alone. Only unfolded rows have
/// room for their labels.
#[gpui_kit::test]
fn the_rows_narrow_and_widen_with_the_folding_sidebar(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.cx.update(|cx| cx.set_reduce_motion(false));
    ui.receive(Event::Settings(Box::default()));
    // The edge lies over the sidebar's right padding, where a row ends.
    let gap = |ui: &mut Ui| {
        ui.find("sidebar-edge").bounds().left() - ui.find("nav-home").bounds().right()
    };
    let unfolded = (gap(&mut ui), labelled(&mut ui));
    ui.receive(Event::Settings(Box::new(with_sidebar(
        SidebarLayout::Collapsed,
    ))));
    ui.advance(Duration::from_millis(60));
    let folding = gap(&mut ui);
    ui.advance(Duration::from_secs(1));
    let folded = (gap(&mut ui), labelled(&mut ui));
    ui.receive(Event::Settings(Box::default()));
    ui.advance(Duration::from_millis(60));
    let unfolding = gap(&mut ui);
    ui.advance(Duration::from_secs(1));
    let again = (gap(&mut ui), labelled(&mut ui));
    assert_eq!(
        (unfolded, folding, folded, unfolding, again),
        (
            (px(0.), true),
            px(0.),
            (px(0.), false),
            px(0.),
            (px(0.), true)
        )
    );
}

/// The open page's frame starts right below the title bar and ends 8px above the window's foot.
/// Centred in the window's body, its bottom margin lifted it 4px into the title bar, under the
/// close button the desktop may have the window draw, whose hover fill then covered its corner.
#[gpui_kit::test]
fn the_page_frame_starts_below_the_title_bar(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    let window = ui
        .cx
        .update_window(ui.window, |_, window, _| window.viewport_size())
        .expect("the window closed");
    let frame = ui.find("page-frame").bounds();
    assert_eq!(
        (frame.top(), window.height - frame.bottom()),
        (px(44.), px(8.))
    );
}
