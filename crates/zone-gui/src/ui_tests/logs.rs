use gpui_kit::TestAppContext;
use mihomo_client::{LogLevel, LogLine};
use zone_core::Switch;

use super::{
    Ui,
    page_support::{labels, press, type_into},
};
use crate::bridge::{Command, Event, Feed};

fn lines(payloads: &[&str]) -> Event {
    Event::Logs(
        payloads
            .iter()
            .map(|payload| LogLine {
                level: LogLevel::Info,
                payload: (*payload).into(),
            })
            .collect(),
    )
}

/// The window on the logs page, with what opening it asked for already read.
fn on_logs(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-logs");
    ui.sent();
    ui
}

#[gpui_kit::test]
fn opening_watches_the_stores_level_and_the_lines_show_oldest_first(cx: &mut TestAppContext) {
    let mut ui = Ui::open(cx);
    ui.sent();
    ui.click("nav-logs");
    let opening = ui.sent();
    ui.receive(lines(&["first", "second"]));
    ui.receive(lines(&["third"]));
    assert_eq!(
        (opening, labels(&mut ui, "log-line")),
        (
            vec![
                Command::Watch(Feed::Memory, Switch::Off),
                Command::Watch(Feed::Logs(LogLevel::Info), Switch::On),
            ],
            vec!["first".to_owned(), "second".into(), "third".into()],
        )
    );
}

#[gpui_kit::test]
fn choosing_a_level_switches_the_feed_and_drops_the_old_levels_lines(cx: &mut TestAppContext) {
    let mut ui = on_logs(cx);
    ui.receive(lines(&["info line"]));
    ui.click("log-level");
    ui.click("log-level-debug");
    let switching = ui.sent();
    let kept = labels(&mut ui, "log-line");
    ui.receive(lines(&["debug line"]));
    assert_eq!(
        (switching, kept, labels(&mut ui, "log-line")),
        (
            vec![
                Command::Watch(Feed::Logs(LogLevel::Info), Switch::Off),
                Command::Watch(Feed::Logs(LogLevel::Debug), Switch::On),
            ],
            vec![],
            vec!["debug line".to_owned()],
        )
    );
}

#[gpui_kit::test]
fn pausing_freezes_the_view_while_lines_keep_arriving(cx: &mut TestAppContext) {
    let mut ui = on_logs(cx);
    ui.receive(lines(&["a", "b"]));
    ui.click("log-pause");
    ui.receive(lines(&["c"]));
    let frozen = labels(&mut ui, "log-line");
    ui.click("log-pause");
    assert_eq!(
        (frozen, labels(&mut ui, "log-line")),
        (
            vec!["a".to_owned(), "b".into()],
            vec!["a".to_owned(), "b".into(), "c".into()],
        )
    );
}

#[gpui_kit::test]
fn clearing_empties_the_view_and_keeps_what_arrives_next(cx: &mut TestAppContext) {
    let mut ui = on_logs(cx);
    ui.receive(lines(&["a", "b"]));
    ui.click("log-clear");
    let cleared = labels(&mut ui, "log-line");
    ui.receive(lines(&["c"]));
    assert_eq!(
        (cleared, labels(&mut ui, "log-line")),
        (vec![], vec!["c".to_owned()])
    );
}

#[gpui_kit::test]
fn plain_text_search_narrows_the_lines_and_the_toggles_refine_it(cx: &mut TestAppContext) {
    let mut ui = on_logs(cx);
    ui.receive(lines(&[
        "Dial a.com",
        "dial b.org",
        "dialog closed",
        "error",
    ]));
    type_into(&mut ui, "log-search", "dial");
    let insensitive = labels(&mut ui, "log-line");
    ui.click("log-case");
    let sensitive = labels(&mut ui, "log-line");
    ui.click("log-case");
    ui.click("log-word");
    let words = labels(&mut ui, "log-line");
    assert_eq!(
        (insensitive, sensitive, words),
        (
            vec![
                "Dial a.com".to_owned(),
                "dial b.org".into(),
                "dialog closed".into()
            ],
            vec!["dial b.org".to_owned(), "dialog closed".into()],
            vec!["Dial a.com".to_owned(), "dial b.org".into()],
        )
    );
}

#[gpui_kit::test]
fn regular_expression_search_matches_and_an_invalid_one_says_why(cx: &mut TestAppContext) {
    let mut ui = on_logs(cx);
    ui.receive(lines(&["dial a.com:443", "dial b.org:80", "error"]));
    ui.click("log-regex");
    type_into(&mut ui, "log-search", r"b\.org:\d+$");
    let matched = labels(&mut ui, "log-line");
    let error_before = ui.try_find("log-search-error").is_some();
    (0..r"b\.org:\d+$".len()).for_each(|_| press(&mut ui, "backspace"));
    type_into(&mut ui, "log-search", "(");
    let invalid = ui
        .find("log-search-error")
        .label()
        .map(|label| label.to_string());
    assert_eq!(
        (matched, error_before, invalid, labels(&mut ui, "log-line")),
        (
            vec!["dial b.org:80".to_owned()],
            false,
            Some("unclosed group".to_owned()),
            vec![
                "dial a.com:443".to_owned(),
                "dial b.org:80".into(),
                "error".into()
            ],
        )
    );
}
