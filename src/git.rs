//! Small git plumbing helpers shared across the crate.

use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};

use crate::process::{stderr_str, ProcessRunner, SUBPROCESS_TIMEOUT};

/// Run `git -C <dir> <args…>`, bounded by `timeout`.
///
/// The one place the crate spawns git against a repository, as
/// `crate::tmux` is for tmux. It only spawns: the exit status is the caller's
/// to read, because several callers branch on specific codes (`ls-remote
/// --exit-code`, `merge-base --is-ancestor`, `diff --no-index`). Callers that
/// treat any non-zero exit as failure use [`git_checked`] or [`run_git`].
pub(crate) fn git_in(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
    timeout: Duration,
) -> anyhow::Result<Output> {
    runner.run_with_timeout("git", &with_dir(dir, args), timeout)
}

/// [`git_in`] with no timeout.
///
/// Only teardown's `git worktree remove --force` uses it: removing a large
/// worktree can legitimately outlast any bound, and a killed remove would
/// leave half a tree for the directory delete behind it to finish anyway.
/// Everything else is bounded.
pub(crate) fn git_in_unbounded(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
) -> anyhow::Result<Output> {
    #[expect(
        clippy::disallowed_methods,
        reason = "unbounded by design: a killed remove would leave half a tree"
    )]
    runner.run("git", &with_dir(dir, args))
}

fn with_dir<'a>(dir: &'a str, args: &[&'a str]) -> Vec<&'a str> {
    let mut argv = Vec::with_capacity(args.len() + 2);
    argv.extend_from_slice(&["-C", dir]);
    argv.extend_from_slice(args);
    argv
}

/// Why a [`git_checked`] call did not succeed.
///
/// Two variants because callers word the two differently: a git that never
/// ran (missing from `PATH`, killed at its timeout) names the spawn error,
/// while one that ran and refused names git's own stderr — and some callers
/// read the refused run's stdout or follow it with a status read.
#[derive(Debug)]
pub(crate) enum GitFailure {
    /// git could not be spawned, or overran its timeout.
    Spawn(anyhow::Error),
    /// git ran and exited non-zero.
    Exit(Output),
}

impl GitFailure {
    /// The spawn error's text, or git's own stderr — for callers that word
    /// both failures the same way.
    pub(crate) fn detail(&self) -> String {
        match self {
            GitFailure::Spawn(e) => e.to_string(),
            GitFailure::Exit(output) => stderr_str(output),
        }
    }
}

/// The context every agent-tree read attaches to a git that could not be
/// spawned or overran its timeout. One literal, so the pane's border cannot
/// word the same failure two ways.
pub(crate) const COULD_NOT_RUN_GIT: &str = "could not run git";

/// [`git_in`], with a non-zero exit turned into [`GitFailure::Exit`].
pub(crate) fn git_checked(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<Output, GitFailure> {
    checked(git_in(runner, dir, args, timeout))
}

fn checked(output: anyhow::Result<Output>) -> Result<Output, GitFailure> {
    let output = output.map_err(GitFailure::Spawn)?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(GitFailure::Exit(output))
    }
}

/// [`git_checked`] for callers that want stdout or a one-line error: the
/// failure is "could not run git" with the spawn error as its cause, or
/// [`git_error`] for a non-zero exit.
///
/// Stdout is returned untrimmed. [`crate::process::stdout_str`] trims the whole
/// buffer, which would eat a leading space off the first `-z` path; the
/// agent-tree pane's commands emit NUL-delimited records where every byte
/// between delimiters belongs to the filename.
pub(crate) fn run_git(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
    timeout: Duration,
) -> anyhow::Result<String> {
    stdout_or_error(git_checked(runner, dir, args, timeout))
}

fn stdout_or_error(checked: Result<Output, GitFailure>) -> anyhow::Result<String> {
    match checked {
        Ok(output) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Err(GitFailure::Spawn(e)) => Err(e).context(COULD_NOT_RUN_GIT),
        Err(GitFailure::Exit(output)) => Err(git_error(&output)),
    }
}

/// [`git_in`], keeping at most `max_stdout` bytes of git's stdout.
pub(crate) fn git_in_capped(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout: usize,
) -> anyhow::Result<Output> {
    runner.run_with_timeout_capped("git", &with_dir(dir, args), timeout, max_stdout)
}

/// [`run_git`], reading at most `max_stdout` bytes of git's stdout.
pub(crate) fn run_git_capped(
    runner: &dyn ProcessRunner,
    dir: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout: usize,
) -> anyhow::Result<String> {
    stdout_or_error(checked(git_in_capped(
        runner, dir, args, timeout, max_stdout,
    )))
}

/// Git's own first line of stderr, as an error. That line is what reaches the
/// agent-tree pane's border, so every caller needs it to say the same kind of
/// thing.
pub(crate) fn git_error(output: &Output) -> anyhow::Error {
    let stderr = stderr_str(output);
    let detail = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git failed");
    anyhow!("git: {detail}")
}

/// `git -C <dir> <operation> --abort`, for a failed `rebase` or `merge`.
///
/// Returns a description of the abort's failure, if it failed, for the caller
/// to report beside the error that made the abort necessary. git saying there
/// is nothing to abort is no failure: an operation that never started left
/// nothing behind.
pub(crate) fn abort(
    runner: &dyn ProcessRunner,
    dir: &str,
    operation: &str,
    timeout: Duration,
) -> Option<String> {
    match git_checked(runner, dir, &[operation, "--abort"], timeout) {
        Ok(_) => None,
        Err(GitFailure::Exit(output)) if nothing_to_abort(&stderr_str(&output)) => None,
        Err(failure) => Some(format!(
            "`git {operation} --abort` also failed: {}",
            failure.detail()
        )),
    }
}

/// git's own words for an abort with no operation in progress.
fn nothing_to_abort(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    stderr.contains("no rebase in progress") || stderr.contains("there is no merge to abort")
}

/// What [`abort_after_conflict`] found and did.
#[derive(Debug)]
pub(crate) struct ConflictAbort {
    /// The conflicted files, or why `git status` could not list them.
    pub(crate) files: Result<Vec<String>, String>,
    /// Why the abort failed, leaving the operation in progress.
    pub(crate) abort_failure: Option<String>,
}

/// `git merge --abort`, but only when a merge is in progress (`MERGE_HEAD`
/// exists): a pull that failed on auth or network left nothing to abort, and
/// blindly aborting turns that into a second, misleading failure.
///
/// Returns a description of the abort's failure, if it ran and failed, for the
/// caller to report beside the error that made the abort necessary.
pub(crate) fn abort_merge_if_in_progress(
    runner: &dyn ProcessRunner,
    dir: &str,
    timeout: Duration,
) -> Option<String> {
    match git_checked(
        runner,
        dir,
        &["rev-parse", "--quiet", "--verify", "MERGE_HEAD"],
        timeout,
    ) {
        Ok(_) => {}
        // `--verify --quiet` exits 1 for a missing ref and only for that.
        Err(GitFailure::Exit(output)) if output.status.code() == Some(1) => return None,
        Err(GitFailure::Exit(output)) => {
            return Some(format!(
                "could not tell whether a merge is in progress, so none was aborted: {}",
                stderr_str(&output)
            ))
        }
        Err(GitFailure::Spawn(e)) => {
            return Some(format!(
                "could not tell whether a merge is in progress, so none was aborted: {e:#}"
            ))
        }
    }
    abort(runner, dir, "merge", timeout)
}

/// Abort a `rebase` or `merge` that stopped on a conflict, returning the
/// conflicted paths and the abort's failure.
///
/// The paths are read from `git status --porcelain` *before* the abort,
/// because the abort clears them (`ConflictFilesCapturedBeforeAbort`). The
/// order is the whole point of this helper: both conflict paths share it so
/// neither can reorder it. The abort runs even when the status read fails.
pub(crate) fn abort_after_conflict(
    runner: &dyn ProcessRunner,
    dir: &str,
    operation: &str,
    timeout: Duration,
) -> ConflictAbort {
    let files = match git_checked(runner, dir, &["status", "--porcelain"], timeout) {
        Ok(output) => Ok(parse_unmerged_files(&output)),
        Err(GitFailure::Exit(output)) => Err(format!("git status failed: {}", git_error(&output))),
        Err(GitFailure::Spawn(e)) => Err(format!("{COULD_NOT_RUN_GIT} for git status: {e:#}")),
    };
    let abort_failure = abort(runner, dir, operation, timeout);
    ConflictAbort {
        files,
        abort_failure,
    }
}

/// Best-effort `git -C <repo> worktree prune`. Prune drops only admin records
/// whose directory is gone, so it can never reach a live worktree; both
/// callers run it as a repair beside a step whose own error is the one worth
/// reporting, so its outcome is ignored.
pub(crate) fn prune_worktrees(runner: &dyn ProcessRunner, repo: &str, timeout: Duration) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "both callers report the error of the step beside it; prune is a repair"
    )]
    let _ = git_in(runner, repo, &["worktree", "prune"], timeout);
}

/// Detect the default branch for a repo by inspecting `origin/HEAD`.
///
/// `repo_path` must already be tilde-expanded (`crate::models::expand_tilde`).
/// dispatch.allium: DefaultBaseBranchIsDetectedNotAssumed.
pub fn detect_default_branch(
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> anyhow::Result<String> {
    let output = match git_checked(
        runner,
        repo_path,
        &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"],
        SUBPROCESS_TIMEOUT,
    ) {
        Ok(output) => output,
        // `-q` makes exit 1 mean "origin/HEAD is not set" and nothing else.
        Err(GitFailure::Exit(output)) if output.status.code() == Some(1) => {
            return Ok(crate::models::DEFAULT_BASE_BRANCH.to_string());
        }
        Err(GitFailure::Exit(output)) => anyhow::bail!(
            "could not read the default branch of {repo_path}: {}",
            git_error(&output)
        ),
        Err(GitFailure::Spawn(e)) => {
            anyhow::bail!("{COULD_NOT_RUN_GIT} to read the default branch of {repo_path}: {e:#}")
        }
    };
    let refname = String::from_utf8_lossy(&output.stdout).trim().to_string();
    match refname.strip_prefix("refs/remotes/origin/") {
        Some(branch) if !branch.is_empty() => Ok(branch.to_string()),
        _ => anyhow::bail!(
            "git named {refname:?} as the default branch of {repo_path}, which is not a branch of origin"
        ),
    }
}

/// A task may name any directory, but only a main checkout root belongs in
/// the picker. Linked worktrees have a private git dir and a shared common
/// dir. Compare both as absolute paths so a separate git dir still works.
pub(crate) fn is_main_checkout_root(
    path: &str,
    runner: &dyn ProcessRunner,
) -> anyhow::Result<bool> {
    use std::path::Path;
    let in_worktrees = |p: &Path| p.iter().any(|part| part == ".worktrees");
    let dir = Path::new(path);
    if path.is_empty() || in_worktrees(dir) || !dir.join(".git").try_exists()? {
        return Ok(false);
    }
    if in_worktrees(&dir.canonicalize()?) {
        return Ok(false);
    }
    let output = run_git(
        runner,
        path,
        &[
            "rev-parse",
            "--show-prefix",
            "--is-inside-work-tree",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
        SUBPROCESS_TIMEOUT,
    )?;
    let fields: Vec<_> = output.lines().collect();
    Ok(matches!(fields.as_slice(), ["", "true", git, common] if git == common))
}

/// Why [`origin_github_repo`] has no answer.
#[derive(Debug)]
pub(crate) enum OriginReadError {
    /// git says the path is no repository: it does not exist or is not a git
    /// directory. The text is git's.
    NotARepository(String),
    /// git did not answer: it could not start, timed out, refused a clone it
    /// will not use, or failed otherwise.
    Failed(anyhow::Error),
}

impl std::fmt::Display for OriginReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARepository(why) => write!(f, "not a git repository: {why}"),
            Self::Failed(e) => write!(f, "{COULD_NOT_RUN_GIT} to read the origin remote: {e:#}"),
        }
    }
}

impl std::error::Error for OriginReadError {}

/// The `owner/repo` of a clone's `origin` remote. `Ok(None)` for a clone with
/// no `origin` or a non-GitHub one; an error when git cannot answer.
///
/// Handles `https://github.com/o/r[.git]` and `git@github.com:o/r[.git]`.
pub(crate) fn origin_github_repo(
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> Result<Option<String>, OriginReadError> {
    let output = git_in(
        runner,
        repo_path,
        &["remote", "get-url", "origin"],
        SUBPROCESS_TIMEOUT,
    )
    .map_err(OriginReadError::Failed)?;
    // git's exit codes: 2 is "no such remote", 128 any fatal error. A 128 is
    // told apart by git's own words, which are English only in its C locale.
    let stderr = stderr_str(&output);
    match output.status.code() {
        Some(0) => {}
        Some(2) => return Ok(None),
        Some(128)
            if stderr.contains("not a git repository") || stderr.contains("cannot change to") =>
        {
            return Err(OriginReadError::NotARepository(stderr))
        }
        _ => {
            return Err(OriginReadError::Failed(anyhow!(
                "git remote get-url origin in {repo_path} failed ({}): {stderr}",
                output.status
            )))
        }
    }
    let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let https = match url.strip_prefix("git@github.com:") {
        Some(rest) => format!("https://github.com/{rest}"),
        None => url,
    };
    Ok(crate::models::extract_github_repo(&https)
        .map(|repo| repo.strip_suffix(".git").unwrap_or(repo).to_string()))
}

/// [`detect_default_branch`] off the async event loop.
pub async fn detect_default_branch_async(
    repo_path: String,
    runner: Arc<dyn ProcessRunner>,
) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || detect_default_branch(&repo_path, &*runner))
        .await
        .map_err(|e| anyhow!("the default-branch read did not finish: {e}"))?
}

/// The remote-tracking ref for a branch name: `origin/<base_branch>`.
///
/// The single place the crate decides that the remote is called `origin`.
/// Everything that reaches for a base branch's remote counterpart goes through
/// here — provisioning a worktree's start point
/// (`crate::dispatch::worktree`), measuring drift ([`ahead_behind`]), and resolving the agent tree's diff baseline
/// (`crate::agent_tree::changes`).
///
/// Being one definition is load-bearing, not tidiness. Two of those callers
/// must agree on which ref a worktree was branched from: dispatch picks the
/// start point, and the agent tree measures against it. Task #4539 was the bug
/// where they disagreed, and a second hardcoded `origin/` is how that
/// disagreement comes back. Making the remote name configurable is a separate,
/// whole-system decision — this helper is what would make it a one-line one.
pub fn origin_ref(base_branch: &str) -> String {
    format!("origin/{base_branch}")
}

/// Whether the repo has an `origin` remote configured.
///
/// Three outcomes, not two: `Ok(true)` and `Ok(false)` are the probe's own
/// answers, while `Err` means the probe could not be run at all and so answered
/// nothing. Collapsing the third into `Ok(false)` here would report "no origin
/// remote configured" as a positive finding on the strength of a failure to
/// look — which is exactly the wrong direction for callers that branch on
/// absence.
///
/// Callers decide what each outcome *means*, and all three answer differently:
///
/// - `crate::dispatch::finish::finish_task` skips its pull on `Ok(false)` but
///   fails outright on `Err`, because a git it cannot spawn is a real failure it
///   should name rather than rebase past.
/// - `classify_fetch_failure` (`src/dispatch/worktree.rs`) grants the
///   local-branch fallback only on `Ok(false)`; an `Err` is unreachable-origin,
///   since a failure to look identifies nothing.
pub(crate) fn has_origin_remote(
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> std::result::Result<bool, String> {
    git_in(
        runner,
        repo_path,
        &["remote", "get-url", "origin"],
        SUBPROCESS_TIMEOUT,
    )
    .map(|o| o.status.success())
    .map_err(|e| format!("Failed to check for an origin remote: {e}"))
}

/// The repo's currently checked-out branch name.
///
/// A preflight read for the rebase path (`crate::dispatch::finish::finish_task`):
/// it needs to know it is on the base branch before writing, because rebase and
/// merge act on whatever is checked out. Returns the branch rather than a yes/no
/// so the caller can name the actual branch in its error.
pub(crate) fn current_branch(
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> std::result::Result<String, String> {
    match git_checked(
        runner,
        repo_path,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        SUBPROCESS_TIMEOUT,
    ) {
        Ok(output) => Ok(crate::process::stdout_str(&output)),
        Err(GitFailure::Spawn(e)) => Err(format!("Failed to check current branch: {e}")),
        Err(GitFailure::Exit(output)) => Err(format!(
            "Failed to check current branch: {}",
            stderr_str(&output)
        )),
    }
}

/// Every dirty or untracked path in the repo's working tree, empty when clean.
///
/// The second preflight read: the rebase path refuses to touch a dirty
/// checkout, because rebasing or merging into one is how work gets lost.
/// Returns the paths so the caller can list them in its error.
pub(crate) fn dirty_files(
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> std::result::Result<Vec<String>, String> {
    match git_checked(
        runner,
        repo_path,
        &["status", "--porcelain"],
        SUBPROCESS_TIMEOUT,
    ) {
        Ok(output) => Ok(parse_porcelain_files(&output)),
        Err(GitFailure::Spawn(e)) => Err(format!("Failed to check working tree status: {e}")),
        Err(GitFailure::Exit(output)) => Err(format!(
            "Failed to check working tree status: {}",
            stderr_str(&output)
        )),
    }
}

/// Splits every `git status --porcelain` line into its two-character status
/// code and the path that follows (after the status code and its separating
/// space). Operates on the raw `Output` rather than a pre-trimmed string:
/// the leading status-code column can itself be a space (e.g. `" M"`), which
/// a whole-buffer `.trim()` on the first line would incorrectly eat.
fn porcelain_entries(output: &Output) -> Vec<(String, String)> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.len() >= 3)
        .map(|line| (line[0..2].to_string(), line[3..].trim_end().to_string()))
        .collect()
}

/// Every dirty/untracked path from a `git status --porcelain` run.
///
/// Used by the rebase path (`crate::dispatch::finish::finish_task`), so that
/// "is this checkout dirty?" has exactly one answer.
pub(crate) fn parse_porcelain_files(output: &Output) -> Vec<String> {
    porcelain_entries(output)
        .into_iter()
        .map(|(_, path)| path)
        .collect()
}

/// Just the unmerged (conflicted) paths from a `git status --porcelain` run
/// — status codes `UU`, `AA`, `DD`, or any code containing `U` (added/deleted
/// by us/them). Structural and locale-independent, unlike parsing conflict
/// file names out of rebase's English stdout/stderr prose (which breaks on
/// rename/delete conflicts, whose message doesn't end in "... in <path>").
///
/// Used by the rebase path's conflict detection.
pub(crate) fn parse_unmerged_files(output: &Output) -> Vec<String> {
    porcelain_entries(output)
        .into_iter()
        .filter(|(code, _)| code == "AA" || code == "DD" || code.contains('U'))
        .map(|(_, path)| path)
        .collect()
}

/// A two-sided commit count: `ahead` commits are reachable only from the left
/// side of a `A...B` range, `behind` only from the right. Always read together,
/// from one observation, so it is one value rather than two fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AheadBehind {
    pub ahead: u32,
    pub behind: u32,
}

/// Count commits on each side of `<base>...origin/<base>`.
///
/// Yields `None` — never `AheadBehind { 0, 0 }` — when `origin/<base_branch>`
/// does not resolve (no remote, never fetched) or when the output cannot be
/// parsed. A repository that cannot be measured must not be reported as level.
///
/// Bounded by [`SUBPROCESS_TIMEOUT`] like every other subprocess here: walking
/// history can block on a lock, and this runs on the dispatch path, which may
/// not hang on it. A timed-out walk is simply an unmeasurable one.
pub fn ahead_behind(
    repo_path: &str,
    base_branch: &str,
    runner: &dyn ProcessRunner,
) -> Option<AheadBehind> {
    count_left_right(
        runner,
        repo_path,
        &format!("{base_branch}...{}", origin_ref(base_branch)),
        SUBPROCESS_TIMEOUT,
    )
}

/// Count the commits on each side of `range` (`A...B`) run in `dir`: `ahead`
/// is reachable only from `A`, `behind` only from `B`. `None` when the walk
/// fails, times out or prints anything but two counts.
pub(crate) fn count_left_right(
    runner: &dyn ProcessRunner,
    dir: &str,
    range: &str,
    timeout: Duration,
) -> Option<AheadBehind> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a failed rev-list answers None, the caller's \"unknown\""
    )]
    let output = git_checked(
        runner,
        dir,
        &["rev-list", "--count", "--left-right", range],
        timeout,
    )
    .ok()?;
    let stdout = crate::process::stdout_str(&output);
    let mut fields = stdout.split_whitespace();
    #[expect(
        clippy::disallowed_methods,
        reason = "a parser: an input that does not parse answers None, which is this function's result"
    )]
    let ahead = fields.next()?.parse().ok()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "a parser: an input that does not parse answers None, which is this function's result"
    )]
    let behind = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        // More than two counts is not output this command produces; refusing to
        // guess is the whole point of the invariant.
        return None;
    }
    Some(AheadBehind { ahead, behind })
}

#[cfg(test)]
mod tests;
