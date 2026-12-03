use std::error::Error;

/// `error` and each of its causes, joined as `outer: inner`, for messages that must say why
/// something failed. Display of `reqwest::Error` alone stops at "error sending request".
pub(crate) fn error_chain(error: &(dyn Error + 'static)) -> String {
    std::iter::successors(Some(error), |&cause| cause.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

#[cfg(test)]
mod tests {
    use std::{fmt, io};

    use super::*;

    #[derive(Debug)]
    struct Outer(io::Error);

    impl fmt::Display for Outer {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("outer")
        }
    }

    impl Error for Outer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn joins_the_chain_outermost_first() {
        assert_eq!(
            error_chain(&Outer(io::Error::other("inner"))),
            "outer: inner"
        );
    }
}
