//! Path and repo-identity utilities shared across the domain model.
//!
//! The repo-grouping family lives here as one unit — both halves must agree on
//! [`UNKNOWN_REPO_GROUP`], so splitting them across a layer boundary would put
//! the shared fallback one module away from one of its users. Turning a
//! resolved repo name into a *local filesystem path* is a different job and
//! stays in the dispatch adapter (`resolve_repo_path`), which is the only
//! thing here that needs to know what is on disk. The one disk read here is
//! [`validate_repo_path`]'s stat of a path already given.

/// Expand a leading `~` or `~/` against a home directory *value*.
///
/// A path that doesn't start with `~` comes back unchanged. One that does is
/// refused when the home directory is unavailable (docs/specs/startup.allium:
/// `AnUnavailableHomeDirectoryIsAFailureNotAPath`).
///
/// Takes the value as a parameter so the unavailable cases are testable:
/// `std::env::set_var` is `unsafe` in edition 2024 and races the test
/// harness's threads regardless (see `crate::editor::resolve_editor`).
pub fn expand_tilde(path: &str, home: Option<&str>) -> Result<String, String> {
    let Some(rest) = tilde_rest(path) else {
        return Ok(path.to_string());
    };
    let Some(home) = crate::usable_home(home) else {
        return Err(format!(
            "cannot expand ~ in {path}: there is no usable home directory (it must be an \
             absolute UTF-8 path)"
        ));
    };
    Ok(if rest.is_empty() {
        home.to_string()
    } else {
        format!("{home}/{rest}")
    })
}

/// What follows `~/` (or nothing, for a bare `~`) when `path` starts with one.
fn tilde_rest(path: &str) -> Option<&str> {
    match path.strip_prefix("~/") {
        Some(rest) => Some(rest),
        None => (path == "~").then_some(""),
    }
}

/// The refusal for a stored path that still starts with `~`, which predates
/// expansion at every edge and is never expanded where it is used
/// (`dispatch.allium: ProvisionDispatch`).
pub fn unexpanded_stored_path(path: &str) -> Option<String> {
    tilde_rest(path).map(|_| {
        format!(
            "The stored repo path {path} starts with ~, which is never expanded. Edit the task \
             (press 'e') and set it again as an absolute path."
        )
    })
}

/// Validate that a repo path points to an existing directory.
///
/// Takes a path [`expand_tilde`] has already expanded, and returns an error
/// message when it is not a directory. A stat, no git: the task form checks
/// what the user typed with it, and the dispatch adapter checks the task's
/// path before it provisions.
pub fn validate_repo_path(path: &str) -> Result<(), String> {
    if let Some(why) = unexpanded_stored_path(path) {
        return Err(why);
    }
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Err(format!("Directory does not exist: {path}"));
    }
    if !p.is_dir() {
        return Err(format!("Not a directory: {path}"));
    }
    Ok(())
}

/// Grouping key for anything whose repo cannot be determined.
pub const UNKNOWN_REPO_GROUP: &str = "other";

/// Derive a repo-grouping key from a filesystem repo path: the final path
/// component (basename). Empty / root paths fall back to
/// [`UNKNOWN_REPO_GROUP`], matching the URL-based grouping used by feeds.
pub fn repo_name_from_path(repo_path: &str) -> String {
    std::path::Path::new(repo_path.trim_end_matches('/'))
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(UNKNOWN_REPO_GROUP)
        .to_string()
}

/// Extract the short repo name (e.g. `"my-repo"`) from a GitHub URL — the
/// URL-side twin of [`repo_name_from_path`], sharing its fallback.
///
/// Returns [`UNKNOWN_REPO_GROUP`] for non-GitHub URLs, empty strings, and malformed input.
pub fn repo_name_from_url(url: &str) -> String {
    extract_github_repo(url)
        .and_then(|s| s.split('/').next_back())
        .unwrap_or(UNKNOWN_REPO_GROUP)
        .to_string()
}

/// Extract `"org/repo"` from a GitHub URL.
///
/// Handles `https://github.com/org/repo`, `.../pull/N`, `.../issues/N`,
/// `.../tree/...`, and similar paths — any URL whose host is `github.com`.
/// Returns `None` for non-GitHub URLs, empty strings, and single-segment paths.
pub fn extract_github_repo(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://github.com/")?;
    let rest = rest.trim_end_matches('/');
    // Need at least two path segments: "org/repo[/...]"
    let slash = rest.find('/')?;
    let after_org = &rest[slash + 1..];
    if after_org.is_empty() {
        return None;
    }
    let end = after_org.find('/').unwrap_or(after_org.len());
    let repo = &after_org[..end];
    if repo.is_empty() {
        return None;
    }
    Some(&rest[..slash + 1 + end])
}

#[cfg(test)]
mod tests;
