//! Getting profiles in: a subscription link, a YAML file picked or dropped, or a config typed in.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use gpui_kit::{
    Context, Div, IntoElement, PathPromptOptions, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, Textarea},
    },
    div,
    prelude::*,
    px,
};
use rust_i18n::t;
use url::Url;

use super::State;
use zone_core::ProfileName;

use crate::{app::AppView, bridge::Command};

/// Why the last attempt to add a profile did not go through, shown under the import bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NotUrl,
    NotYaml(String),
    Unreadable { name: String, reason: String },
    NoName,
    NoYaml,
}

impl Problem {
    pub fn message(&self) -> String {
        match self {
            Self::NotUrl => t!("profiles.error.not_url").to_string(),
            Self::NotYaml(name) => t!("profiles.error.not_yaml", name = name).to_string(),
            Self::Unreadable { name, reason } => {
                t!("profiles.error.unreadable", name = name, reason = reason).to_string()
            }
            Self::NoName => t!("profiles.error.no_name").to_string(),
            Self::NoYaml => t!("profiles.error.no_yaml").to_string(),
        }
    }
}

/// The text as a subscription link: an `http` or `https` URL with a host, trimmed.
fn parse_link(text: &str) -> Option<String> {
    let text = text.trim();
    Url::parse(text)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .map(|_| text.to_owned())
}

/// A YAML file as the profile it makes: its name without the extension, and its text.
fn read_profile(path: &Path) -> Result<(String, String), Problem> {
    let shown = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let yaml = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match yaml.as_deref() {
        Some("yaml" | "yml") => {
            let name = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::read_to_string(path)
                .map(|text| (name, text))
                .map_err(|error| Problem::Unreadable {
                    name: shown,
                    reason: error.to_string(),
                })
        }
        Some(_) | None => Err(Problem::NotYaml(shown)),
    }
}

/// Import the link in the field, and empty the field; a text that is no link says so instead.
pub fn submit(view: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(state) = view.pages.profiles.as_mut() else {
        return;
    };
    let text = state.url.read(cx).value();
    match parse_link(&text) {
        Some(link) => {
            view.commands.send(Command::ImportProfile {
                url: link,
                name: ProfileName::Announced,
            });
            state.problem = None;
            state
                .url
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        None => state.problem = Some(Problem::NotUrl),
    }
    cx.notify();
}

/// Add each YAML file as a local profile named for the file; files of other kinds are named in
/// the problem line instead.
pub fn add_files(paths: Vec<PathBuf>, cx: &mut Context<AppView>) {
    cx.spawn(async move |view, cx| {
        let files = cx
            .background_executor()
            .spawn(async move {
                paths
                    .iter()
                    .map(|path| read_profile(path))
                    .collect::<Vec<_>>()
            })
            .await;
        let _ = view.update(cx, |view, cx| {
            let Some(state) = view.pages.profiles.as_mut() else {
                return;
            };
            files.into_iter().for_each(|file| match file {
                Ok((name, yaml)) => view.commands.send(Command::AddLocalProfile { name, yaml }),
                Err(problem) => state.problem = Some(problem),
            });
            cx.notify();
        });
    })
    .detach();
}

/// Ask the desktop for YAML files to add.
fn pick_files(cx: &mut Context<AppView>) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(t!("profiles.import_file_prompt").to_string().into()),
    });
    cx.spawn(async move |view, cx| match picked.await {
        Ok(Ok(Some(paths))) => {
            let _ = view.update(cx, |_, cx| add_files(paths, cx));
        }
        Ok(Err(error)) => tracing::warn!("the file picker failed: {error}"),
        Ok(Ok(None)) | Err(_) => {}
    })
    .detach();
}

/// Add the config typed into the form, or say what is missing from it.
fn create(view: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(state) = view.pages.profiles.as_mut() else {
        return;
    };
    let name = state.local_name.read(cx).value().trim().to_owned();
    let yaml = state.local_yaml.read(cx).value().to_string();
    match (name.is_empty(), yaml.trim().is_empty()) {
        (true, _) => state.problem = Some(Problem::NoName),
        (false, true) => state.problem = Some(Problem::NoYaml),
        (false, false) => {
            view.commands.send(Command::AddLocalProfile { name, yaml });
            state.problem = None;
            state.creating = false;
            state
                .local_name
                .update(cx, |input, cx| input.set_value("", window, cx));
            state
                .local_yaml
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }
    cx.notify();
}

/// The link field and the buttons beside it.
pub fn bar(state: &State, cx: &Context<AppView>) -> Div {
    div()
        .h_flex()
        .gap_2()
        .items_center()
        .child(
            div().flex_1().min_w_0().child(
                Input::new(&state.url)
                    .id("profiles-url")
                    .accessibility_id("profiles-url")
                    .aria_label(t!("profiles.url_placeholder").to_string()),
            ),
        )
        .child(
            Button::new("profiles-import")
                .accessibility_id("profiles-import")
                .primary()
                .label(t!("profiles.import").to_string())
                .on_click(cx.listener(|view, _, window, cx| submit(view, window, cx))),
        )
        .child(
            Button::new("profiles-import-file")
                .accessibility_id("profiles-import-file")
                .label(t!("profiles.import_file").to_string())
                .on_click(cx.listener(|_, _, _, cx| pick_files(cx))),
        )
        .child(
            Button::new("profiles-new-local")
                .accessibility_id("profiles-new-local")
                .label(t!("profiles.new_local").to_string())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.pages
                        .profiles
                        .iter_mut()
                        .for_each(|state| state.creating = !state.creating);
                    cx.notify();
                })),
        )
}

/// The line under the bar that says why the last attempt did not go through.
pub fn problem_line(problem: &Problem, cx: &Context<AppView>) -> impl IntoElement {
    let message = problem.message();
    div()
        .id("profiles-error")
        .test_support()
        .accessibility_id("profiles-error")
        .aria_label(message.clone())
        .text_sm()
        .text_color(cx.theme().danger)
        .child(message)
}

/// The form for a config typed or pasted in.
pub fn local_form(state: &State, cx: &Context<AppView>) -> Div {
    div()
        .v_flex()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .child(
            Input::new(&state.local_name)
                .id("profiles-local-name")
                .accessibility_id("profiles-local-name")
                .aria_label(t!("profiles.local_form.name").to_string()),
        )
        .child(
            // The kit's text area has no identity of its own to find it by.
            div()
                .id("profiles-local-yaml")
                .test_support()
                .accessibility_id("profiles-local-yaml")
                .child(
                    Textarea::new(&state.local_yaml)
                        .aria_label(t!("profiles.local_form.yaml").to_string())
                        .h(px(180.)),
                ),
        )
        .child(
            div()
                .h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("profiles-local-cancel")
                        .accessibility_id("profiles-local-cancel")
                        .label(t!("profiles.local_form.cancel").to_string())
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.pages.profiles.iter_mut().for_each(|state| {
                                state.creating = false;
                                state.problem = None;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("profiles-local-create")
                        .accessibility_id("profiles-local-create")
                        .primary()
                        .label(t!("profiles.local_form.create").to_string())
                        .on_click(cx.listener(|view, _, window, cx| create(view, window, cx))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_and_https_links_with_a_host_are_taken() {
        assert_eq!(
            [
                " https://sub.example.com/api?token=abc ",
                "http://203.0.113.7:8080/sub",
                "ftp://example.com/sub",
                "https://",
                "example.com/sub",
                "clash://install-config?url=https%3A%2F%2Fexample.com",
                "",
            ]
            .map(parse_link),
            [
                Some("https://sub.example.com/api?token=abc".to_owned()),
                Some("http://203.0.113.7:8080/sub".to_owned()),
                None,
                None,
                None,
                None,
                None,
            ]
        );
    }
}
