//! Reads of the process environment.

/// The variable `name`, or `None` when it is unset.
pub(crate) fn env_var(name: &str) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "an unset or non-UTF-8 variable counts as unset"
    )]
    std::env::var(name).ok()
}
