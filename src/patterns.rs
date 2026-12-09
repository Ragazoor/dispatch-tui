//! Regexes written into the source.

use regex::Regex;

/// `pattern` compiled. It is a literal in the source, so one that does not
/// compile is a bug, and this panics on it.
pub(crate) fn hardcoded_regex(pattern: &str) -> Regex {
    #[expect(
        clippy::disallowed_methods,
        reason = "the closure panics: a hardcoded pattern that does not compile is a bug"
    )]
    Regex::new(pattern)
        .unwrap_or_else(|e| unreachable!("hardcoded pattern {pattern:?} does not compile: {e}"))
}
