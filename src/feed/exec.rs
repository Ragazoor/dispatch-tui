use std::collections::HashMap;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use crate::git::detect_default_branch;
use crate::process::ProcessRunner;

/// Resolve a base branch for each `repo_paths[i]`, caching by unique path so
/// `git symbolic-ref` is invoked at most once per distinct repo. Empty paths
/// (unresolved repos) get `"main"` without shelling out. A repo whose default
/// branch cannot be read resolves to the read's error.
pub(crate) fn resolve_base_branches(
    repo_paths: &[String],
    runner: &dyn ProcessRunner,
) -> Vec<Result<String, String>> {
    let mut cache: HashMap<&str, Result<String, String>> = HashMap::new();
    repo_paths
        .iter()
        .map(|path| {
            cache
                .entry(path.as_str())
                .or_insert_with(|| {
                    if path.is_empty() {
                        Ok(crate::models::DEFAULT_BASE_BRANCH.to_string())
                    } else {
                        detect_default_branch(path, runner).map_err(|e| format!("{e:#}"))
                    }
                })
                .clone()
        })
        .collect()
}

/// A `ProcessRunner` that always fails — used in tests that only need the
/// `"main"` fallback and don't want to set up git subprocess stubs.
#[cfg(test)]
pub(super) struct AlwaysFailRunner;

#[cfg(test)]
impl ProcessRunner for AlwaysFailRunner {
    fn run(&self, _: &str, _: &[&str]) -> anyhow::Result<std::process::Output> {
        crate::process::MockProcessRunner::fail("not a git repo")
    }
}

/// Upper bound on how long [`exec_feed_command`]'s child process may run
/// before it is killed and reaped. See core.allium config `feed_command_timeout`
/// and feeds.allium `FeedCommandFailure` bucket 7 / `SerialisedFeedCycle`'s
/// bounded-cost note.
pub const FEED_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// Maximum number of characters of a feed command's stderr that are logged and
/// carried on [`FeedOutput`]. A verbose script must not be able to write
/// unbounded output into `app.log` on every poll.
pub(crate) const MAX_FEED_STDERR_CHARS: usize = 2000;

/// A successful feed command's output.
#[derive(Debug)]
pub(crate) struct FeedOutput {
    /// Raw stdout bytes, to be parsed as a FeedItem JSON array.
    pub(crate) stdout: Vec<u8>,
    /// What the command wrote to stderr while still exiting 0, without its
    /// notice lines ([`FEED_NOTICE_PREFIX`]) — trimmed, then cut to
    /// [`MAX_FEED_STDERR_CHARS`]. Empty when it wrote nothing else. A non-empty value is the signature of a script that swallowed
    /// an internal error and emitted a degraded array anyway, so it is logged
    /// here and surfaced by the manual-refresh path (feeds.allium:
    /// FeedCommandStderrOnSuccess).
    pub(crate) stderr: String,
}

/// Upper bound on the stdout a feed command may produce. A feed emission is a
/// JSON array of tasks; anything past this is a runaway, not a feed.
pub(crate) const MAX_FEED_STDOUT_BYTES: usize = 32 * 1024 * 1024;

/// SIGKILL every process in the group `pid` leads. `pid` is the `sh -c` spawned
/// started by `detach_from_terminal`, so its pid is the group id. Goes through
/// `kill(1)` so the async caller never blocks the runtime thread.
/// How long the `kill` that stops a feed command's group may take.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);

// Bounded by `KILL_TIMEOUT` around it.
#[allow(clippy::disallowed_methods)]
async fn kill_process_group(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    let kill = tokio::process::Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .kill_on_drop(true)
        .output();
    if tokio::time::timeout(KILL_TIMEOUT, kill).await.is_err() {
        // allow-warn-head: the pid folds to N in the feed head
        tracing::warn!("kill of feed command group {pid} timed out");
    }
}

/// How long to keep reading buffered output after the child has exited.
const PIPE_GRACE: Duration = Duration::from_millis(500);

/// Read `pipe` into `buf`, capped at one byte past [`MAX_FEED_STDOUT_BYTES`]. On
/// a read error or an overrun, stop the writer so the other pipe reaches EOF.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    buf: &mut Vec<u8>,
    pid: Option<u32>,
) -> std::io::Result<()> {
    let Some(pipe) = pipe else { return Ok(()) };
    // One byte past the cap tells "exactly at the cap" from "over".
    let result = pipe
        .take(MAX_FEED_STDOUT_BYTES as u64 + 1)
        .read_to_end(buf)
        .await;
    if result.is_err() || buf.len() > MAX_FEED_STDOUT_BYTES {
        kill_process_group(pid).await;
    }
    result.map(|_| ())
}

/// Run `cmd` under `sh -c` with the feed bounds: `timeout`, a process-group
/// kill and a stdout cap. Shared by the runtime ([`exec_feed_command`]) and the
/// `verify-feed` CLI so both enforce the same limits. Logs only a group kill
/// that timed out; the caller reports the `Err` text.
pub async fn run_feed_command_bounded(
    cmd: &str,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    // Bounded so a command that never exits cannot hold its epic's
    // feed-cycle claim (feeds.allium: SerialisedFeedCycle) for the life of
    // the process. `run_bounded` (src/process.rs), the repo's one
    // kill-on-timeout primitive, only covers SYNCHRONOUS `ProcessRunner`
    // children spawned via `std::process::Command` and so cannot be reused
    // here directly — `tokio::time::timeout` is the async counterpart.
    //
    // The command runs in its own process group so a timeout (or an oversized
    // stdout) can kill the whole pipeline: `kill_on_drop` alone reaches only
    // the `sh -c`, and `gh | jq` children would survive every timeout.
    let mut command = std::process::Command::new("sh");
    command.args(["-c", cmd]);
    // Same as `run_bounded`: its own session, so no controlling terminal and a
    // prompt (ssh passphrase) fails at once instead of reading as a timeout.
    crate::process::detach_from_terminal(&mut command);
    let mut command = tokio::process::Command::from(command);
    #[allow(
        clippy::disallowed_methods,
        reason = "an unset or non-UTF-8 variable counts as unset"
    )]
    let spawned = command
        // Same non-interactive environment as `run_bounded`.
        .envs(crate::process::non_interactive_env(
            std::env::var("GIT_SSH_COMMAND").ok().as_deref(),
            std::env::var("SSH_ASKPASS_REQUIRE").ok().as_deref(),
        ))
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => return Err(format!("{err:#}")),
    };
    let pid = child.id();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    // Buffers live outside the futures so whatever was read survives when the
    // reads are cut short after the child exits.
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    // Its waits run under `tokio::time::timeout(timeout, run)` below.
    #[allow(clippy::disallowed_methods)]
    let run = async {
        let reads = async {
            tokio::join!(
                read_capped(stdout_pipe, &mut out_buf, pid),
                read_capped(stderr_pipe, &mut err_buf, pid)
            )
        };
        tokio::pin!(reads);
        // Wait on the child, not the pipes: a background helper that inherited
        // stdout holds the pipe open long after the script exited.
        let (status, read_results) = tokio::select! {
            status = child.wait() => {
                #[allow(
                    clippy::disallowed_methods,
                    reason = "a timeout means a helper still holds the pipes; None says the reads were cut short"
                )]
                let finished = tokio::time::timeout(PIPE_GRACE, &mut reads).await.ok();
                // Stop anything still holding the pipes.
                kill_process_group(pid).await;
                (status?, finished)
            }
            results = &mut reads => (child.wait().await?, Some(results)),
        };
        if let Some((out, err)) = read_results {
            out?;
            err?;
        }
        Ok::<_, std::io::Error>(status)
    };
    let result = tokio::time::timeout(timeout, run).await;

    let output = match result {
        Ok(Ok(status)) => std::process::Output {
            status,
            stdout: out_buf,
            stderr: err_buf,
        },
        Ok(Err(err)) => return Err(format!("{err:#}")),
        Err(_elapsed) => {
            kill_process_group(pid).await;
            return Err(format!("command timed out after {timeout:?}"));
        }
    };

    if output.stdout.len() > MAX_FEED_STDOUT_BYTES {
        return Err(format!(
            "command wrote more than {MAX_FEED_STDOUT_BYTES} bytes to stdout"
        ));
    }

    if output.stderr.len() > MAX_FEED_STDOUT_BYTES {
        return Err(format!(
            "command wrote more than {MAX_FEED_STDOUT_BYTES} bytes to stderr"
        ));
    }

    Ok(output)
}

/// Execute the feed shell command.
///
/// On success returns stdout plus any stderr the command wrote while exiting 0,
/// logging a warning for that stderr — it is a diagnostic, not a failure, and
/// the caller syncs the emission as normal.
///
/// On spawn failure or non-zero exit, logs a warning (as before) and returns
/// `Err` with the failure text, so a caller that must surface the error to the
/// user — `exec_trigger_epic_feed`'s status bar — has it.
pub(crate) async fn exec_feed_command(
    cmd: &str,
    epic_id: i64,
    epic_title: &str,
    timeout: Duration,
) -> Result<FeedOutput, String> {
    let output = match run_feed_command_bounded(cmd, timeout).await {
        Ok(o) => o,
        Err(msg) => {
            tracing::warn!(epic_id, epic_title, "feed: {msg}");
            return Err(msg);
        }
    };

    let raw_stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = cap_stderr(raw_stderr.trim());

    if !output.status.success() {
        tracing::warn!(
            epic_id,
            epic_title,
            "feed: command exited non-zero ({}): {stderr}",
            output.status
        );
        // Name the exit status: `exit 1` or a quiet `jq` writes nothing to
        // stderr, and an empty message reads as "Failed: " with no cause.
        return Err(if stderr.is_empty() {
            format!("command failed ({})", output.status)
        } else {
            format!("{stderr} ({})", output.status)
        });
    }

    if !stderr.is_empty() {
        tracing::warn!(
            epic_id,
            epic_title,
            "feed: command wrote to stderr but exited 0: {stderr}"
        );
    }

    // Notices are dropped BEFORE the cap, so a long run of them cannot push
    // a real error past it and leave a degraded emission looking trusted.
    let stderr = cap_stderr(&significant_stderr(&raw_stderr));
    Ok(FeedOutput {
        stdout: output.stdout,
        stderr,
    })
}

/// Line prefix a feed script uses for informational stderr that says nothing
/// about the emission's trustworthiness (e.g. "TEAMS is empty"). See
/// feeds.allium: FeedStderrNotice.
pub(crate) const FEED_NOTICE_PREFIX: &str = "notice:";

/// Stderr with the notice lines removed. Only a line that STARTS with
/// [`FEED_NOTICE_PREFIX`] is dropped; everything else still taints the cycle.
fn significant_stderr(stderr: &str) -> String {
    stderr
        .lines()
        .filter(|l| !l.starts_with(FEED_NOTICE_PREFIX))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Classify a zero-exit emission that produced no items while writing to
/// stderr. That combination is the signature of a script which failed
/// internally and soft-failed to an empty array — syncing it would delete
/// every feed task in the epic's subtree.
///
/// Returns `Some(reason)` to suppress the sync, `None` to proceed.
///
/// A genuinely-empty clean run (`stderr` empty) returns `None` and reconciles
/// normally, so merged and closed PRs are still removed. A non-empty emission
/// returns `None` here regardless of stderr — it is never suppressed, only
/// downgraded to an additive sync by [`degraded_partial_emission`].
///
/// See feeds.allium: DegradedEmptyEmission.
pub(crate) fn degraded_empty_emission(item_count: usize, stderr: &str) -> Option<String> {
    let stderr = significant_stderr(stderr);
    if item_count == 0 && !stderr.is_empty() {
        Some(format!(
            "command emitted no items but wrote to stderr: {stderr}"
        ))
    } else {
        None
    }
}

/// Classify a zero-exit emission that produced items while ALSO writing to
/// stderr. That combination is a PARTIALLY degraded emission: part of what the
/// command was asked to fetch came back and part of it soft-failed, so the
/// emission is evidence of what exists but not of what does not.
///
/// Returns `Some(reason)` to downgrade the sync to [`SyncMode::Additive`],
/// `None` to reconcile as normal.
///
/// Deliberately the same shape as [`degraded_empty_emission`], and mutually
/// exclusive with it by the `item_count` arm — the empty case suppresses the
/// sync entirely, this one only withholds its removals.
///
/// See feeds.allium: DegradedNonEmptyEmission.
///
/// [`SyncMode::Additive`]: super::SyncMode::Additive
pub(crate) fn degraded_partial_emission(item_count: usize, stderr: &str) -> Option<String> {
    let stderr = significant_stderr(stderr);
    if item_count > 0 && !stderr.is_empty() {
        Some(format!(
            "command wrote to stderr, so its omissions are not trusted: {stderr}"
        ))
    } else {
        None
    }
}

/// The first [`MAX_FEED_STDERR_CHARS`] characters of `text`. Cuts on a
/// character boundary, so multi-byte output cannot panic here.
fn cap_stderr(text: &str) -> String {
    text.chars().take(MAX_FEED_STDERR_CHARS).collect()
}

#[cfg(test)]
mod tests;
