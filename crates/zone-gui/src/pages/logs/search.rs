//! What the logs page's search box matches: plain text or a regular expression, with the case
//! and whole-word toggles.

use regex::{Regex, RegexBuilder};

/// The three toggles beside the search box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// One of the toggles, for the button that flips it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    CaseSensitive,
    WholeWord,
    Regex,
}

impl Options {
    pub const fn flipped(self, toggle: Toggle) -> Self {
        match toggle {
            Toggle::CaseSensitive => Self {
                case_sensitive: !self.case_sensitive,
                ..self
            },
            Toggle::WholeWord => Self {
                whole_word: !self.whole_word,
                ..self
            },
            Toggle::Regex => Self {
                regex: !self.regex,
                ..self
            },
        }
    }

    pub const fn is_on(self, toggle: Toggle) -> bool {
        match toggle {
            Toggle::CaseSensitive => self.case_sensitive,
            Toggle::WholeWord => self.whole_word,
            Toggle::Regex => self.regex,
        }
    }
}

/// A compiled search.
#[derive(Debug, Clone)]
pub enum Matcher {
    /// An empty search: every line.
    Everything,
    Pattern(Regex),
}

impl Matcher {
    /// Compile `text` under `options`; an invalid regular expression comes back as the reason,
    /// worded for the line under the search box.
    pub fn compile(text: &str, options: Options) -> Result<Self, String> {
        match text.is_empty() {
            true => Ok(Self::Everything),
            false => {
                let source = match options.regex {
                    true => text.to_owned(),
                    false => regex::escape(text),
                };
                let source = match options.whole_word {
                    true => format!(r"\b(?:{source})\b"),
                    false => source,
                };
                RegexBuilder::new(&source)
                    .case_insensitive(!options.case_sensitive)
                    .build()
                    .map(Self::Pattern)
                    .map_err(|error| {
                        // The error spells out the pattern with a caret under the fault; its
                        // last line is the reason.
                        let message = error.to_string();
                        message
                            .lines()
                            .last()
                            .map(|reason| reason.trim_start_matches("error: ").to_owned())
                            .unwrap_or(message)
                    })
            }
        }
    }

    pub fn is_match(&self, line: &str) -> bool {
        match self {
            Self::Everything => true,
            Self::Pattern(pattern) => pattern.is_match(line),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_literal_and_the_toggles_narrow_it() {
        let lines = [
            "[TCP] dial a.com:443",
            "tcp error: A.COM",
            "dial ba.community",
            "ok",
        ];
        let matching = |text: &str, options: Options| {
            let matcher = Matcher::compile(text, options).expect("a valid search");
            lines.map(|line| matcher.is_match(line))
        };
        assert_eq!(
            [
                matching("a.com", Options::default()),
                matching(
                    "a.com",
                    Options {
                        case_sensitive: true,
                        ..Options::default()
                    }
                ),
                matching(
                    "a.com",
                    Options {
                        whole_word: true,
                        ..Options::default()
                    }
                ),
                matching("[tcp]", Options::default()),
                matching("", Options::default()),
            ],
            [
                [true, true, true, false],
                [true, false, true, false],
                [true, true, false, false],
                [true, false, false, false],
                [true, true, true, true],
            ]
        );
    }

    #[test]
    fn regular_expressions_and_their_errors() {
        let options = Options {
            regex: true,
            ..Options::default()
        };
        let matcher = Matcher::compile(r"dial \w+\.com:\d+", options).expect("a valid pattern");
        assert_eq!(
            (
                matcher.is_match("dial a.com:443"),
                matcher.is_match("dial a.cn:443"),
                Matcher::compile("(", options).err(),
            ),
            (true, false, Some("unclosed group".to_owned()))
        );
    }
}
