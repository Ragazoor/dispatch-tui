use crate::unpoisoned::Unpoisoned;
use anyhow::{Context, Result};
#[cfg(any(test, feature = "test-support"))]
use std::collections::VecDeque;
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod agent_scope;
pub use agent_scope::{prepare_agent_scope, AgentScope, AGENT_SLICE, PREPARE_SCOPE_WORST_CASE};

/// Canonical timeout for long-running subprocesses (git fetch, worktree add).
/// A dispatch's provisioning is bounded tighter still, by its request row's
/// deadline (`crate::dispatch::DeadlineRunner`; `dispatch.allium:
/// ProvisioningStopsAtTheDeadline`).
pub(crate) const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(120);

// ---------------------------------------------------------------------------
// Trait
// ---------------------------------------------------------------------------

/// Extract stderr from a process `Output` as a trimmed `String`.
pub(crate) fn stderr_str(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

/// Extract stdout from a process `Output` as a trimmed `String`.
pub(crate) fn stdout_str(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// The name this crate's own binary answers to on `PATH`.
///
/// One literal for every question of the form "which dispatch binary?":
/// [`AgentBinaries::default`] launches it, and three artefacts record it as a
/// command someone else will run — the MCP entry's `headersHelper`, the
/// statusLine command, and the tmux key binding that toggles the agent-tree
/// pane. Two copies could disagree after a rename, and the launcher would keep
/// working while a recorded artefact became a command that cannot be invoked.
///
/// It is a `macro_rules!` expanding to the literal, with the `const` beside it,
/// because `concat!` accepts a literal or a macro expansion but never a `const`
/// item — the same reason `crate::claude_paths` is shaped this way. Every
/// artefact that embeds the name in a longer fixed string composes it at
/// compile time from this macro, so the agreement is the compiler's rather than
/// a test's.
macro_rules! dispatch_program {
    () => {
        "dispatch"
    };
}

pub(crate) const DISPATCH_PROGRAM: &str = dispatch_program!();

pub(crate) use dispatch_program;

/// The `claude` and `dispatch` binaries the agent launchers in
/// `src/dispatch/agents.rs` invoke.
///
/// Production uses the bare names, resolved on `PATH` at launch time; a test can
/// name a stub instead. See [`ProcessRunner::agent_binaries`] for why this rides
/// with the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentBinaries {
    /// The Claude Code CLI. Interpolated into shell command strings, so read it
    /// through [`Self::claude_quoted`] rather than directly.
    pub claude: String,
    /// The Codex CLI, for a task whose model runs on Codex. Read it through
    /// [`Self::codex_quoted`], for the same reason as `claude`.
    pub codex: String,
    /// This crate's own binary, launched as `dispatch agent-tree <id>` in the
    /// companion pane. Passed as argv, so it needs no quoting.
    pub dispatch: String,
}

impl Default for AgentBinaries {
    fn default() -> Self {
        Self {
            claude: "claude".to_string(),
            codex: "codex".to_string(),
            dispatch: DISPATCH_PROGRAM.to_string(),
        }
    }
}

impl AgentBinaries {
    /// [`Self::claude`] as one shell word, ready to interpolate into a command
    /// string.
    ///
    /// Every launcher site is arranged so that exactly one quoting layer applies
    /// — including `dispatch_with_prompt`, which passes the binary as bash's
    /// `$0` *outside* its single-quoted script body rather than inside it. Nested
    /// quoting would need the value escaped twice, and a site that got only one
    /// of the two layers right would look escaped while splitting at the first
    /// space; keeping the layer count at one everywhere removes that class of
    /// mistake instead of encapsulating it. The MCP config path follows the same
    /// rule: as `$1` in the launch command, and `shell_quote`d inline on resume.
    pub fn claude_quoted(&self) -> String {
        shell_quote(&self.claude)
    }

    /// [`Self::codex`] as one shell word, under the same one-layer rule as
    /// [`Self::claude_quoted`].
    pub fn codex_quoted(&self) -> String {
        shell_quote(&self.codex)
    }

    /// The stub identities the test suites substitute. One definition so the
    /// sentinel paths cannot drift between the launcher tests that assert on
    /// them.
    #[cfg(test)]
    pub fn stub() -> Self {
        Self {
            claude: "/stub/bin/claude-stub".to_string(),
            codex: "/stub/bin/codex-stub".to_string(),
            dispatch: "/stub/bin/dispatch-stub".to_string(),
        }
    }
}

/// Quote `s` for use as one word in a shell command, leaving it untouched when it
/// needs no quoting.
///
/// The pass-through case is load-bearing, not an optimisation: the default binary
/// names are plain, so the only change to production's emitted command string is
/// the `$0` indirection itself — no quoting noise on top of it.
pub(crate) fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_string();
    }
    // POSIX single-quoting: everything inside is literal, and an embedded quote
    // is written by closing, escaping, and reopening.
    format!("'{}'", s.replace('\'', r"'\''"))
}

// ---------------------------------------------------------------------------
// The bounded-child primitive
// ---------------------------------------------------------------------------

/// Poll step for the bounded wait for *exit*, after the child has closed its
/// output. Short because that wait is normally already over on the first
/// `try_wait` — a child that closed stdout has usually exited — so this only
/// paces the pathological case it exists for.
const EXIT_POLL_STEP: Duration = Duration::from_millis(5);

/// How long stderr is waited on once the child has exited while a process of
/// its group still lives: a grandchild that outlived the child may hold the
/// pipe, and it must not stretch the call out to the whole deadline. What the
/// child wrote before exiting is kept either way (see [`drain`]).
const STDERR_GRACE: Duration = Duration::from_millis(100);

/// How long stderr is waited on once the child has exited and its group is
/// empty. Long enough for a drain thread a loaded host has not scheduled yet;
/// short because a process that left the group (its own `setsid`) may still
/// hold the pipe.
const EXITED_GROUP_STDERR_WAIT: Duration = Duration::from_secs(2);

/// Drain `pipe` on its own thread into a buffer the caller can [`take`] at any
/// time, not only at EOF. The receiver fires once, at EOF: the signal that the
/// child stopped writing to that stream.
///
/// A channel rather than a `JoinHandle`: the caller has to be able to give up on
/// this at a deadline, and `join` cannot be bounded. A buffer readable before
/// EOF because a grandchild that outlives the child can hold the pipe open long
/// after the child exited, and what the child wrote before exiting must still
/// reach the caller (callers classify failures from stderr).
fn drain(
    mut pipe: impl std::io::Read + Send + 'static,
    cap: Option<usize>,
) -> (Arc<Mutex<Vec<u8>>>, std::sync::mpsc::Receiver<()>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let sink = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut buf = sink.lock_unpoisoned();
                    let room = cap.map_or(n, |cap| cap.saturating_sub(buf.len()).min(n));
                    buf.extend_from_slice(&chunk[..room]);
                }
            }
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the reader may have stopped waiting for EOF after its grace period"
        )]
        let _ = tx.send(());
    });
    (buf, rx)
}

/// Everything [`drain`] has read into `buf` so far.
fn take(buf: &Mutex<Vec<u8>>) -> Vec<u8> {
    std::mem::take(&mut *buf.lock_unpoisoned())
}

/// `pgid` as a group `killpg` may address. POSIX leaves 0 and 1 undefined:
/// 0 is the board's own group, and glibc sends 1 to every process the user
/// owns.
fn signalable_group(pgid: u32) -> Option<libc::pid_t> {
    match libc::pid_t::try_from(pgid) {
        Ok(group) if group > 1 => Some(group),
        _ => None,
    }
}

/// Whether no process is left in the group `pgid`. A zombie still counts as
/// one.
fn process_group_is_empty(pgid: u32) -> bool {
    let Some(group) = signalable_group(pgid) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing; `killpg` only checks the group exists.
    let found = unsafe { libc::killpg(group, 0) } == 0;
    !found && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Send `signal` to every process in the group `pgid` leads, reaching the
/// children a group leader spawned too (`git` → `ssh`). A group already gone
/// is done; any other failure is logged, since it leaves the group running.
pub(crate) fn kill_process_group(pgid: u32, signal: libc::c_int) {
    let group = match signalable_group(pgid) {
        Some(group) => group,
        None => {
            tracing::warn!(
                pgid,
                "refusing to signal process group 0 or 1, or one out of range"
            );
            return;
        }
    };
    // SAFETY: `killpg` only sends a signal; it reads and writes no memory of ours.
    if unsafe { libc::killpg(group, signal) } == 0 {
        return;
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::ESRCH) {
        tracing::warn!(pgid, signal, %error, "could not signal a process group");
    }
}

/// The environment every non-interactive child gets, shared by [`run_bounded`]
/// and the feed runner. `GIT_TERMINAL_PROMPT=0` always; `SSH_ASKPASS_REQUIRE=never` unless
/// the caller already set one. `GIT_SSH_COMMAND` is set
/// only when the caller already set one, with `BatchMode=yes` appended: git
/// ranks it above `core.sshCommand`, so inventing one would override the user's
/// ssh config. Without one, [`detach_from_terminal`] stops ssh prompting.
pub(crate) fn non_interactive_env(
    existing_ssh: Option<&str>,
    existing_askpass: Option<&str>,
) -> Vec<(&'static str, String)> {
    // Without a tty ssh falls back to a GUI askpass when a display is set;
    // `never` stops that dialog. Child-only: the user's ssh config is untouched.
    let mut env = vec![("GIT_TERMINAL_PROMPT", "0".to_string())];
    // Like `GIT_SSH_COMMAND` below, a value the user set stays: `force` with a
    // keyring askpass is how they unlock keys.
    if existing_askpass.is_none_or(|v| v.trim().is_empty()) {
        env.push(("SSH_ASKPASS_REQUIRE", "never".to_string()));
    }
    if let Some(command) = existing_ssh.map(str::trim).filter(|c| !c.is_empty()) {
        env.push(("GIT_SSH_COMMAND", format!("{command} -o BatchMode=yes")));
    }
    env
}

/// The locale changes for one program's child.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LocaleEnv {
    pub(crate) set: Vec<(&'static str, String)>,
    pub(crate) remove: &'static [&'static str],
}

impl LocaleEnv {
    fn apply(&self, command: &mut std::process::Command) {
        for name in self.remove {
            command.env_remove(name);
        }
        command.envs(self.set.iter().map(|(k, v)| (k, v)));
    }
}

/// Every locale category but `LC_MESSAGES`.
const NON_MESSAGE_CATEGORIES: [&str; 11] = [
    "LC_CTYPE",
    "LC_COLLATE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_MONETARY",
    "LC_PAPER",
    "LC_NAME",
    "LC_ADDRESS",
    "LC_TELEPHONE",
    "LC_MEASUREMENT",
    "LC_IDENTIFICATION",
];

/// The locale pinned for one program. git alone gets its messages in C:
/// callers tell its outcomes apart by its stderr wording
/// (`crate::git::origin_github_repo`, `crate::dispatch::git_output`), which a
/// translated git words otherwise. `LANGUAGE` goes because gettext reads it
/// first; `ambient_lc_all` goes because it outranks `LC_MESSAGES`.
pub(crate) fn locale_env(program: &str, ambient_lc_all: Option<&str>) -> LocaleEnv {
    if program != "git" {
        return LocaleEnv::default();
    }
    let mut set = vec![("LC_MESSAGES", "C".to_string())];
    if let Some(all) = ambient_lc_all.filter(|v| !v.is_empty()) {
        set.extend(NON_MESSAGE_CATEGORIES.map(|c| (c, all.to_string())));
    }
    LocaleEnv {
        set,
        remove: &["LANGUAGE", "LC_ALL"],
    }
}

fn apply_locale(command: &mut std::process::Command, program: &str) {
    locale_env(program, crate::env::env_var("LC_ALL").as_deref()).apply(command);
}

/// Start `command` as the leader of a new session (`setsid(2)`), so it has its
/// own process group, for [`kill_process_group`], and **no controlling
/// terminal**. A child that opens `/dev/tty` (an ssh passphrase, an https
/// credential) then fails at once instead of stopping on SIGTTIN until the
/// deadline, and no ssh or git config has to be touched to prevent it.
pub(crate) fn detach_from_terminal(command: &mut std::process::Command) {
    // SAFETY: the closure runs in the forked child before `exec`. It calls only
    // `setsid`, which is async-signal-safe, and touches no allocator or lock.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Wait for a child [`RealProcessRunner::launch`] left running, so it is not
/// left a zombie. Only this thread blocks on it.
fn reap(mut child: std::process::Child) {
    #[expect(
        clippy::disallowed_methods,
        clippy::let_underscore_must_use,
        reason = "only this thread blocks on the wait, and reaping only keeps the child from staying a zombie; its status has no reader"
    )]
    let _ = child.wait();
}

/// SIGKILL `child` and reap it. The kill makes the wait return at once.
pub(crate) fn kill_and_reap(child: &mut std::process::Child) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the child may already have exited; the wait below reaps it either way"
    )]
    let _ = child.kill();
    #[expect(
        clippy::disallowed_methods,
        clippy::let_underscore_must_use,
        reason = "the child was just killed, so the wait returns at once and its exit status carries nothing"
    )]
    let _ = child.wait();
}

/// Give up on `child`: kill it and its process group, reap it so it cannot
/// linger as an orphan or zombie, and describe the overrun. Output it had
/// already produced is dropped with it — see [`run_bounded`].
fn abandon(child: &mut std::process::Child, program: &str, timeout: Duration) -> anyhow::Error {
    kill_process_group(child.id(), libc::SIGKILL);
    kill_and_reap(child);
    anyhow::anyhow!("{program} timed out after {timeout:?}")
}

/// Run `program` with `args` and kill it if it has not finished within `timeout`,
/// returning its captured output.
///
/// **The one place a SYNCHRONOUS bounded child is spawned.** Both
/// [`RealProcessRunner::run_with_timeout`] (git, worktree, tmux work) and the
/// statusline decorator's chained command (`src/cli/statusline.rs`) go through
/// here; a second hand-rolled kill-on-timeout over `std::process::Command` is a
/// bug, not a variation. The one sanctioned exception is
/// `crate::feed::exec::exec_feed_command`, which bounds an ASYNC
/// `tokio::process::Command` via `tokio::time::timeout` + `kill_on_drop(true)`
/// instead — this function's threaded drain-and-poll design has no async
/// equivalent to delegate to, so that call site is a second kill-on-timeout
/// mechanism by necessity, not by drift. See feeds.allium `SerialisedFeedCycle`
/// (its "BOUNDED COST" note) for why that command in particular needed one.
///
/// `timeout` is **one** deadline spanning both of the waits below. A child that
/// produces no output and one that produces output but never exits are equally
/// abandoned at it, killed and reaped, and reported as an error — nothing is
/// returned from a child that overran, not even output it had already produced.
///
/// Three OS hazards it exists to handle:
///
/// 1. **A never-exiting child.** A subprocess can block on a lock, NFS, or a
///    network remote. The wait for output is bounded by the deadline, and so is
///    the wait for exit that follows it — a child that closes stdout and keeps
///    running (`exec 1>&-; …`, or a wrapper whose last stage exits while a
///    sibling holds the pipe) would otherwise slip past the first bound into an
///    unbounded wait.
/// 2. **Output-pipe deadlock.** Stdout and stderr are drained on background
///    threads, so a child writing more than the pipe buffer holds never blocks
///    on us. Waiting on stdout's EOF rather than polling for exit also means a
///    child that finishes early is noticed immediately — this runs on Claude
///    Code's statusline debounce, where a poll interval would be visible latency.
/// 3. **Bidirectional-pipe deadlock.** With `stdin` present, writing all of it
///    before draining stdout deadlocks against a child that echoes as it reads
///    (`cat`, `tee`, `jq .`) once the payload exceeds the pipe buffer (~64 KiB on
///    Linux): the child blocks on its full, undrained stdout while we block
///    writing to its full, undrained stdin. The payload is written from its own
///    thread, which also owns the pipe — so it closes, and the child sees EOF,
///    when the write finishes. A child that never reads stdin merely gives that
///    thread an ignored `EPIPE`.
///
/// With `stdin` absent the child's stdin is `/dev/null`, never inherited: the
/// board's own stdin is the operator's terminal, and a child that reads it
/// competes with the board for keystrokes (a verify run's test once did).
///
/// The child runs in its **own session** (so its own process group, with no
/// controlling terminal), and an overrun kills the whole group. A child that
/// spawns children of its own (`git fetch` over ssh or https) would otherwise leave them running past the deadline, holding the
/// output pipes and the drain threads with them. The cost: the child no longer
/// shares the terminal's foreground group, so Ctrl-C at the terminal does not
/// reach it; it runs to its own exit or deadline. For the same reason git must
/// never prompt: the child gets `GIT_TERMINAL_PROMPT=0` (see
/// [`non_interactive_env`]) and, having no terminal, ssh cannot ask for a
/// passphrase, so a remote that wants a credential fails at once. The user's
/// own ssh config is left alone.
pub(crate) fn run_bounded(
    program: &str,
    args: &[&str],
    stdin: Option<&str>,
    timeout: Duration,
) -> Result<Output> {
    run_bounded_capped(program, args, stdin, timeout, None)
}

/// [`run_bounded`], keeping at most `stdout_cap` bytes of stdout. The rest is
/// still read and dropped, so the child never blocks on a full pipe.
fn run_bounded_capped(
    program: &str,
    args: &[&str],
    stdin: Option<&str>,
    timeout: Duration,
    stdout_cap: Option<usize>,
) -> Result<Output> {
    let ambient_ssh = crate::env::env_var("GIT_SSH_COMMAND");
    let ambient_askpass = crate::env::env_var("SSH_ASKPASS_REQUIRE");
    use std::io::Write;

    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Its own session and group, so `abandon` can kill its children with it,
    // and no controlling terminal: a prompt (ssh passphrase, https credential)
    // fails at once instead of stopping on SIGTTIN until the deadline.
    detach_from_terminal(&mut command);
    command.envs(non_interactive_env(
        ambient_ssh.as_deref(),
        ambient_askpass.as_deref(),
    ));
    apply_locale(&mut command, program);
    // Never the caller's stdin: the board's is the operator's terminal, and a
    // child that reads it (a test reaching an interactive prompt) blocks and
    // takes keystrokes from the board.
    command.stdin(if stdin.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to spawn {program}"))?;

    if let Some(payload) = stdin {
        #[expect(clippy::expect_used, reason = "invariant: we set Stdio::piped() above")]
        let mut pipe = child.stdin.take().expect("stdin is piped");
        let payload = payload.to_string();
        // Hazard 3: this must not run on the waiting thread. Both the payload and
        // the pipe are moved in, so the pipe drops — closing the child's stdin —
        // when the write completes or fails.
        std::thread::spawn(move || {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a child that exits without reading its stdin is judged by its exit status"
            )]
            let _ = pipe.write_all(payload.as_bytes());
        });
    }

    #[expect(clippy::expect_used, reason = "invariant: we set Stdio::piped() above")]
    let (stdout_buf, stdout_eof) = drain(child.stdout.take().expect("stdout is piped"), stdout_cap);
    #[expect(clippy::expect_used, reason = "invariant: we set Stdio::piped() above")]
    let (stderr_buf, stderr_eof) = drain(child.stderr.take().expect("stderr is piped"), None);

    let deadline = std::time::Instant::now() + timeout;
    let remaining = || deadline.saturating_duration_since(std::time::Instant::now());

    // Wait for the child to stop producing output. One wakeup, at EOF.
    if stdout_eof.recv_timeout(remaining()).is_err() {
        return Err(abandon(&mut child, program, timeout));
    }
    let stdout = take(&stdout_buf);

    // Then for it to exit, on the same deadline (hazard 1).
    let status = loop {
        // Anything but "still running" — exited, or unwaitable — means done.
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Err(_) => return Err(abandon(&mut child, program, timeout)),
            Ok(None) => {}
        }
        let left = remaining();
        if left.is_zero() {
            return Err(abandon(&mut child, program, timeout));
        }
        std::thread::sleep(EXIT_POLL_STEP.min(left));
    };

    let stderr_wait = if process_group_is_empty(child.id()) {
        EXITED_GROUP_STDERR_WAIT
    } else {
        STDERR_GRACE
    };
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a timeout means another process holds the pipe; the output is kept either way"
    )]
    let _ = stderr_eof.recv_timeout(stderr_wait.min(remaining()));
    let stderr = take(&stderr_buf);
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub trait ProcessRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<Output>;

    /// Run the process but kill it (and return an error) if it hasn't exited
    /// within `timeout`. Stdout and stderr are drained on a pair of background
    /// threads so the pipe buffer never fills up while we poll.
    ///
    /// The default implementation ignores `timeout` and delegates to `run()`.
    /// Override this on real runners that can actually spawn and kill children.
    fn run_with_timeout(&self, program: &str, args: &[&str], _timeout: Duration) -> Result<Output> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a runner that cannot spawn (a test double) has no child to bound"
        )]
        self.run(program, args)
    }

    /// [`Self::run_with_timeout`], keeping at most `max_stdout` bytes of
    /// stdout, for a caller that refuses output past a size anyway.
    ///
    /// The default cuts the whole output down afterwards; a real runner
    /// overrides it so the excess is never held in memory.
    fn run_with_timeout_capped(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        max_stdout: usize,
    ) -> Result<Output> {
        let mut output = self.run_with_timeout(program, args, timeout)?;
        output.stdout.truncate(max_stdout);
        Ok(output)
    }

    /// Start a program that may hand off to a long-lived process of its own
    /// (`xdg-open` running a browser in the foreground). Its output is
    /// discarded and it is waited for up to `wait`; one still running then is
    /// left running, never killed. `None` when it outlived `wait`.
    ///
    /// The default refuses: a runner that cannot launch must not fall back to
    /// a bounded run, whose deadline would kill what it started.
    fn launch(
        &self,
        program: &str,
        _args: &[&str],
        _wait: Duration,
    ) -> Result<Option<std::process::ExitStatus>> {
        anyhow::bail!("this runner cannot launch {program}")
    }

    /// Which `claude` / `dispatch` binaries the agent launchers should invoke.
    ///
    /// The default is the bare names, resolved on `PATH` at launch — what every
    /// production runner wants. Override it to name stubs instead; that is the
    /// seam `tests/tmux_harness/mod.rs` uses so its real-tmux tests cannot spawn
    /// a live agent or open the developer's database.
    ///
    /// Only `src/dispatch/agents.rs` reads this, which cuts against the
    /// trait-narrowing convention in docs/conventions.md — deliberately. That
    /// convention is scoped to the DB traits, where narrowing is what makes the
    /// mutation boundary compiler-enforced. Here the alternative is threading the
    /// value through six launcher signatures and ~50 call sites that all pass the
    /// default, to substitute it in exactly one. Don't "fix" this by narrowing.
    fn agent_binaries(&self) -> AgentBinaries {
        AgentBinaries::default()
    }

    /// Claude Code's user-global config file (`~/.claude.json`), read by
    /// `dispatch::caller_identity` to derive the per-task MCP config an agent
    /// is launched with.
    ///
    /// `None` means "no config to read from", and it is the default
    /// deliberately: the opposite default would have every fixture in the suite
    /// reaching for the developer's real file unless it remembered to opt out.
    /// Only [`RealProcessRunner`] names it.
    ///
    /// This rides with the runner for the same reason [`Self::agent_binaries`]
    /// does, and with the same caveat — see that method's note on why the
    /// trait-narrowing convention does not apply. The launch sites that read it
    /// — both of them through `agents::agent_launch_flags` — already hold a
    /// runner and nothing else that could carry a per-environment path.
    ///
    /// One asymmetry with `agent_binaries` worth naming: ITS default is the
    /// production-correct value, so a runner built without thinking still
    /// behaves. This one's default is the degraded value, so production has to
    /// opt in and forgetting is invisible. That is the price of the safe
    /// direction — the opposite default would let a test reach the operator's
    /// real file by omission, which is worse and leaves no trace either.
    fn claude_json_path(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Codex CLI's home (`$CODEX_HOME`, else `~/.codex`), whose `sessions/`
    /// a Codex resume reads to find the session it continues
    /// (`dispatch.allium: ResumeNeedsASessionOfTheModelsHarness`).
    ///
    /// `None` by default, for the reason [`Self::claude_json_path`] gives: a
    /// runner must not reach the operator's own files by omission. Only
    /// [`RealProcessRunner`] names it.
    fn codex_home(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Whether `sccache` resolves on this machine's `PATH`, consulted before
    /// every agent launch (`src/dispatch/agents.rs`, `src/dispatch/worktree.rs`)
    /// to decide whether that launch's tmux window sets
    /// `RUSTC_WRAPPER=sccache` — see `DispatchedAgentsShareASccacheNotATargetDir`
    /// in docs/specs/dispatch.allium.
    ///
    /// The default does the real scan, same asymmetry as [`Self::agent_binaries`]
    /// and for the same reason: production behaves correctly without opting in.
    /// `MockProcessRunner` overrides it to a fixed `false` instead — sccache
    /// is genuinely absent from most test environments, and a scan that
    /// answered "yes" only on the machines that happen to have it installed
    /// would make launch tests flaky on exactly the axis they must not depend
    /// on.
    fn sccache_available(&self) -> bool {
        sccache_on_path()
    }

    /// The board's own `CARGO_BUILD_JOBS`, passed on to every agent window in
    /// place of the default — see `AgentBuildsRunFewerParallelJobs` in
    /// docs/specs/dispatch.allium.
    ///
    /// Inert by default, like [`Self::claude_json_path`]: only
    /// [`RealProcessRunner`] reads the board's environment, so no test runner
    /// picks up whatever the developer's shell exports.
    fn board_cargo_build_jobs(&self) -> Option<String> {
        None
    }

    /// How many cores this machine has, for the default `CARGO_BUILD_JOBS`
    /// (`AgentBuildsRunFewerParallelJobs`). Fixed at 8 by default, so a test's
    /// expected job count does not depend on the machine it runs on.
    fn available_cores(&self) -> usize {
        8
    }

    /// Whether a cargo config in reach of `dir` sets `build.jobs`, which an
    /// exported `CARGO_BUILD_JOBS` would override. Inert by default: only
    /// [`RealProcessRunner`] reads the developer's `~/.cargo`.
    fn cargo_config_sets_jobs(&self, _dir: &str) -> bool {
        false
    }

    /// The shared-memory-cap scope this launch's `claude` command runs in, or
    /// `None` to launch it unwrapped — see `AgentsShareOneMemoryCap` in
    /// docs/specs/dispatch.allium. Consulted once per agent launch.
    ///
    /// Inert by default: only [`RealProcessRunner`] talks to the operator's
    /// systemd user manager, so no test runner can cap or wrap anything on the
    /// developer's machine by omission.
    fn agent_scope(&self) -> Option<AgentScope> {
        None
    }

    /// Start the sccache server from the board's own process, before an agent
    /// launch that sets `RUSTC_WRAPPER` — see `SccacheServerStartsOutsideTheCap`
    /// in docs/specs/dispatch.allium. Best-effort and inert by default, for the
    /// same reason as [`Self::agent_scope`].
    fn start_sccache_server(&self) {}

    /// [`Self::start_sccache_server`], waiting at most `limit` (and never more
    /// than the runner's own cap). Inert by default.
    fn start_sccache_server_within(&self, _limit: Duration) {
        self.start_sccache_server();
    }

    /// The scope answer already decided, if any, without probing: `None` means
    /// the first [`Self::agent_scope`] call would still have to ask systemd.
    /// A runner with no probe has always decided.
    fn agent_scope_cached(&self) -> Option<Option<AgentScope>> {
        Some(self.agent_scope())
    }
}

/// Whether an executable named `sccache` exists in some `PATH` entry — the
/// same resolution a shell does before running a bare command name, checked
/// ahead of time because a missing optional tool should silently drop
/// `RUSTC_WRAPPER` rather than hand every dispatched `cargo build` a wrapper
/// that does not exist.
///
/// Memoized: whether `sccache` is installed cannot change over the life of
/// this process, but this is consulted on every dispatch and every resume, so
/// an unmemoized version would re-`stat` every `PATH` entry on each one.
fn sccache_on_path() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| program_on_path("sccache"))
}

/// Whether an executable named `name` exists in some `PATH` entry — the
/// same resolution a shell does before running a bare command name. Not
/// memoized: callers on a hot path cache the answer themselves.
pub fn program_on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| program_in_dirs(name, std::env::split_paths(&path)))
}

/// [`program_on_path`]'s search, over an arbitrary directory list rather than
/// the process's own `PATH` — the seam that lets a test check the scan logic
/// without mutating process-global environment state.
fn program_in_dirs(name: &str, mut dirs: impl Iterator<Item = std::path::PathBuf>) -> bool {
    dirs.any(|dir| is_executable_file(&dir.join(name)))
}

#[cfg(unix)]
fn is_executable_file(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    #[expect(
        clippy::disallowed_methods,
        reason = "an unreadable file is not an executable to run"
    )]
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &std::path::Path) -> bool {
    path.is_file()
}

// ---------------------------------------------------------------------------
// Real implementation — wraps std::process::Command
// ---------------------------------------------------------------------------

/// The production runner.
///
/// `claude_json` is HANDED IN, never looked up here. Startup resolves the
/// operator's `$HOME`-derived locations once (`runtime::StartupPaths`) and
/// passes them down; a fresh lookup buried in a launcher is exactly what
/// `SettingsLocationIsAnExplicitStartupInput` (docs/specs/startup.allium)
/// rules out, and it is what would let a run that is not the operator's own
/// session reach the operator's configuration. [`Default`] leaves it unset, so
/// a runner built for work that never launches an agent names no file at all.
#[derive(Default)]
pub struct RealProcessRunner {
    claude_json: Option<std::path::PathBuf>,
    codex_home: Option<std::path::PathBuf>,
}

impl RealProcessRunner {
    /// A runner for the launch paths, told where Claude Code's user-global
    /// config lives. The one caller is TUI startup, which has the resolved
    /// [`StartupPaths`](crate::runtime::StartupPaths).
    pub fn with_claude_json(claude_json: impl Into<std::path::PathBuf>) -> Self {
        Self {
            claude_json: Some(claude_json.into()),
            codex_home: None,
        }
    }

    /// This runner, told where Codex CLI's home is, resolved at startup like
    /// the Claude Code config.
    pub fn and_codex_home(mut self, codex_home: impl Into<std::path::PathBuf>) -> Self {
        self.codex_home = Some(codex_home.into());
        self
    }
}

impl ProcessRunner for RealProcessRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<Output> {
        let mut command = std::process::Command::new(program);
        command.args(args);
        apply_locale(&mut command, program);
        #[expect(
            clippy::disallowed_methods,
            reason = "the unbounded run is the trait's own contract; callers that can stall use run_with_timeout"
        )]
        command
            .output()
            .with_context(|| format!("failed to run {program}"))
    }

    fn claude_json_path(&self) -> Option<std::path::PathBuf> {
        self.claude_json.clone()
    }

    fn codex_home(&self) -> Option<std::path::PathBuf> {
        self.codex_home.clone()
    }

    fn run_with_timeout(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output> {
        // No stdin payload: the child's stdin is /dev/null, not the board's
        // terminal. See [`run_bounded`] for the hazards handled.
        run_bounded(program, args, None, timeout)
    }

    fn run_with_timeout_capped(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        max_stdout: usize,
    ) -> Result<Output> {
        run_bounded_capped(program, args, None, timeout, Some(max_stdout))
    }

    fn launch(
        &self,
        program: &str,
        args: &[&str],
        wait: Duration,
    ) -> Result<Option<std::process::ExitStatus>> {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Its own session: a browser it starts outlives the board's pane.
        detach_from_terminal(&mut command);
        let mut child = command
            .spawn()
            .with_context(|| format!("failed to spawn {program}"))?;
        let deadline = std::time::Instant::now() + wait;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Some(status));
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(EXIT_POLL_STEP.min(left));
        }
        std::thread::spawn(move || reap(child));
        Ok(None)
    }

    fn board_cargo_build_jobs(&self) -> Option<String> {
        crate::env::env_var("CARGO_BUILD_JOBS").filter(|jobs| !jobs.trim().is_empty())
    }

    fn available_cores(&self) -> usize {
        #[expect(
            clippy::disallowed_methods,
            reason = "a host that cannot count its cores is treated as having one"
        )]
        std::thread::available_parallelism().map_or(1, |n| n.get())
    }

    fn cargo_config_sets_jobs(&self, dir: &str) -> bool {
        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".cargo")));
        crate::dispatch::cargo_config_sets_jobs(std::path::Path::new(dir), cargo_home.as_deref())
    }

    fn agent_scope(&self) -> Option<AgentScope> {
        // Decided once per board: the probe and the cap read are two to three
        // subprocesses, and the answer does not change while the board runs.
        // A static, not a field: callers build `RealProcessRunner::default()`
        // freely, and each would otherwise ask again.
        AGENT_SCOPE_DECIDED
            .get_or_init(|| prepare_agent_scope(self))
            .clone()
    }

    fn agent_scope_cached(&self) -> Option<Option<AgentScope>> {
        AGENT_SCOPE_DECIDED.get().cloned()
    }

    fn start_sccache_server(&self) {
        self.start_sccache_server_within(SCCACHE_START_TIMEOUT);
    }

    fn start_sccache_server_within(&self, limit: Duration) {
        // Spawned directly rather than through `run_bounded`: the server it
        // starts outlives this call, and `run_bounded` drains the child's pipes
        // to EOF, which an inheriting daemon would hold open until the timeout.
        // Every stream is null, so nothing is drained at all.
        let status = std::process::Command::new("sccache")
            .arg("--start-server")
            .env("SCCACHE_IDLE_TIMEOUT", "0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .and_then(|child| wait_bounded(child, limit.min(SCCACHE_START_TIMEOUT)));
        match status {
            Ok(s) if s.success() => tracing::info!("started the sccache server"),
            // sccache exits non-zero with "Address in use" when a server is
            // already running, which is the common case and leaves it as it is.
            Ok(s) => {
                tracing::debug!(%s, "sccache --start-server exited non-zero; a server is probably running")
            }
            Err(e) => tracing::warn!(error = %e, "could not run sccache --start-server"),
        }
    }
}

/// The board's scope answer, decided by the first launch that asks.
static AGENT_SCOPE_DECIDED: std::sync::OnceLock<Option<AgentScope>> = std::sync::OnceLock::new();

/// How long `sccache --start-server` may take. It forks the server and
/// returns, so a call that outlasts this is stuck, and the launch goes on
/// without waiting for it.
const SCCACHE_START_TIMEOUT: Duration = Duration::from_secs(5);

/// Wait for `child` to exit, for at most `timeout`; kill it after that.
/// Streams are the caller's to null, so nothing is drained here.
fn wait_bounded(
    mut child: std::process::Child,
    timeout: Duration,
) -> std::io::Result<std::process::ExitStatus> {
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() >= timeout {
            kill_and_reap(&mut child);
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out",
            ));
        }
        std::thread::sleep(EXIT_POLL_STEP);
    }
}

// ---------------------------------------------------------------------------
// Mock implementation — for tests only
// ---------------------------------------------------------------------------

/// How a [`MockProcessRunner`] answers `tmux::window_target`'s exact-name
/// window lookup.
///
/// # Why this needs a policy at all
///
/// Every `tmux::` helper that takes a window *name* resolves it to a pane ID
/// first, because tmux resolves a bare `-t <name>` by **prefix** and would
/// otherwise act on a different task's window (see `tmux::window_target`). That
/// makes the lookup a precondition of nearly every tmux call in the codebase —
/// so how the mock answers it is a decision worth naming rather than burying.
#[cfg(any(test, feature = "test-support"))]
enum WindowLookup {
    /// Resolve whatever name is asked for, assigning pane IDs `%0`, `%1`, … in
    /// first-seen order. Answered out of band: not taken from the positional
    /// response queue, and not recorded in [`MockProcessRunner::recorded_calls`].
    ///
    /// The default, because for the overwhelming majority of tests the subject
    /// is the *operation* — that dispatch sends the right claude command, that
    /// cleanup kills a window — and resolution is infrastructure. Interleaving a
    /// listing response into every queue and re-numbering every `calls[N]`
    /// assertion around it would obscure those tests without testing anything
    /// new. The trade is deliberate: a mock cannot meaningfully verify target
    /// resolution anyway (it records argv, not tmux's interpretation of it), so
    /// the real coverage lives in tests/tmux_window_targets.rs against a real
    /// server, plus the `window_target` unit tests in src/tmux.rs.
    AnyName(Mutex<Vec<String>>),
    /// Resolve only these names, in this order; anything else fails as absent.
    /// Also answered out of band. Use when a test needs a *specific* topology —
    /// notably a prefix collision (`task-4` alongside `task-42`).
    OnlyNames(Vec<String>),
    /// Do not intercept: answer the lookup from the positional queue and record
    /// it like any other call. Use when the lookup itself is the subject, or
    /// when no call at all is expected (see [`MockProcessRunner::unused`]).
    Queued,
}

#[cfg(any(test, feature = "test-support"))]
pub struct MockProcessRunner {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    /// The timeout each recorded call was made with, positionally aligned with
    /// `calls`. Kept apart from `calls` so the `(program, args)` tuples every
    /// existing assertion destructures stay the shape they are.
    timeouts: Mutex<Vec<Option<Duration>>>,
    responses: Mutex<VecDeque<(Option<Duration>, Result<Output>)>>,
    window_lookup: WindowLookup,
    binaries: AgentBinaries,
    /// The `~/.claude.json` stand-in this runner reports, or `None` (the
    /// default) for a runner that names no file. See
    /// [`ProcessRunner::claude_json_path`] for why the default is inert.
    claude_json: Option<std::path::PathBuf>,
    /// The Codex home stand-in this runner reports, or `None` (the default).
    codex_home: Option<std::path::PathBuf>,
    /// What [`ProcessRunner::sccache_available`] answers — `false` by
    /// default. See that method's doc comment for why a fixed answer replaces
    /// the real scan here.
    sccache_available: bool,
    /// What [`ProcessRunner::board_cargo_build_jobs`] answers — `None` by
    /// default, like the trait's own default.
    board_cargo_build_jobs: Option<String>,
    /// What [`ProcessRunner::cargo_config_sets_jobs`] answers.
    cargo_config_jobs: bool,
    /// What [`ProcessRunner::available_cores`] answers.
    cores: usize,
    /// What [`ProcessRunner::agent_scope`] answers — `None` by default.
    agent_scope: Option<AgentScope>,
    /// How many times [`ProcessRunner::start_sccache_server`] was called.
    sccache_server_starts: std::sync::atomic::AtomicUsize,
    sccache_start_limit: Mutex<Option<Duration>>,
    /// The programs [`ProcessRunner::launch`] was asked for, in order.
    launches: Mutex<Vec<String>>,
    /// Whether an unqueued default-branch probe answers as a repo that names
    /// no default. See [`Self::with_no_default_branch`].
    no_default_branch: bool,
    /// Whether an unqueued origin read answers as a clone with no `origin`.
    /// See [`Self::with_no_origin`].
    no_origin: bool,
    /// The owner tags a `tmux::owner_window_is_live` lookup finds a live pane
    /// for. Empty by default: no agent window is open. See
    /// [`Self::with_live_owners`].
    live_owners: Vec<String>,
}

#[cfg(any(test, feature = "test-support"))]
impl MockProcessRunner {
    /// Construct a runner. tmux window-name lookups resolve permissively — see
    /// [`WindowLookup::AnyName`] for why that is the default, and
    /// [`Self::with_windows`] / [`Self::with_queued_window_lookup`] to change it.
    pub fn new(responses: Vec<Result<Output>>) -> Self {
        Self::new_with_delays(responses.into_iter().map(|r| (None, r)).collect())
    }

    /// Construct a runner whose responses are delivered after a per-response
    /// delay. Use for testing watchdog/timeout logic.
    pub fn new_with_delays(responses: Vec<(Option<Duration>, Result<Output>)>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            timeouts: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
            window_lookup: WindowLookup::AnyName(Mutex::new(Vec::new())),
            binaries: AgentBinaries::default(),
            claude_json: None,
            codex_home: None,
            sccache_available: false,
            board_cargo_build_jobs: None,
            cargo_config_jobs: false,
            cores: 8,
            agent_scope: None,
            sccache_server_starts: std::sync::atomic::AtomicUsize::new(0),
            sccache_start_limit: Mutex::new(None),
            launches: Mutex::new(Vec::new()),
            no_default_branch: false,
            no_origin: false,
            live_owners: Vec::new(),
        }
    }

    /// Answer every default-branch probe that has no queued response as a repo
    /// that names no default (`git symbolic-ref -q` exits 1), so a test that
    /// creates tasks without naming a base branch need not script each probe.
    /// Off by default: an unqueued probe panics like any other call, so a test
    /// cannot miss that a creation detects the branch.
    pub fn with_no_default_branch(mut self) -> Self {
        self.no_default_branch = true;
        self
    }

    /// Answer every `git remote get-url origin` that has no queued response
    /// as git does for a clone with no `origin` (exit 2), so a repo-path save
    /// stamps no GitHub path without running git.
    pub fn with_no_origin(mut self) -> Self {
        self.no_origin = true;
        self
    }

    /// Make this runner report a cargo config that sets `build.jobs`.
    pub fn with_cargo_config_jobs(mut self) -> Self {
        self.cargo_config_jobs = true;
        self
    }

    /// Make this runner report a machine with `cores` cores.
    pub fn with_cores(mut self, cores: usize) -> Self {
        self.cores = cores;
        self
    }

    /// Make this runner report `jobs` as the board's own `CARGO_BUILD_JOBS`.
    pub fn with_board_cargo_build_jobs(mut self, jobs: &str) -> Self {
        self.board_cargo_build_jobs = Some(jobs.to_string());
        self
    }

    /// Make this runner hand every agent launch `scope`.
    pub fn with_agent_scope(mut self, scope: AgentScope) -> Self {
        self.agent_scope = Some(scope);
        self
    }

    /// How many times a launch asked this runner to start the sccache server.
    /// The `limit` of the last `start_sccache_server_within` call.
    pub fn sccache_start_limit(&self) -> Option<Duration> {
        *self.sccache_start_limit.lock_unpoisoned()
    }

    pub fn sccache_server_starts(&self) -> usize {
        self.sccache_server_starts
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Point this runner's caller-identity config derivation at `path`, so a
    /// test exercises the real read-and-write without going anywhere near the
    /// developer's own `~/.claude.json`.
    pub fn with_claude_json(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.claude_json = Some(path.into());
        self
    }

    /// Point this runner's Codex session lookup at `path`, a stand-in for
    /// `~/.codex`.
    pub fn with_codex_home(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.codex_home = Some(path.into());
        self
    }

    /// Restrict this fake tmux server to exactly these window names, so a name
    /// that is not listed fails to resolve. Each gets one active pane, `%0`,
    /// `%1`, … in the order given; [`Self::pane_id_of`] returns the ID a
    /// resolution will yield.
    ///
    /// Use where the topology matters — above all a prefix collision, e.g.
    /// `with_windows(&["task-42"])` and then an operation on `task-4`, which
    /// must fail rather than hit `task-42`. See [`WindowLookup::OnlyNames`].
    pub fn with_windows(mut self, names: &[&str]) -> Self {
        self.window_lookup =
            WindowLookup::OnlyNames(names.iter().map(|n| (*n).to_string()).collect());
        self
    }

    /// Answer a `tmux::owner_window_is_live` lookup for any of `tags` (as
    /// `WindowOwner::tag` spells them) with a live pane. Like a window lookup
    /// it is answered out of band, unless [`Self::with_queued_window_lookup`]
    /// queues both.
    pub fn with_live_owners(mut self, tags: &[&str]) -> Self {
        self.live_owners = tags.iter().map(|t| t.to_string()).collect();
        self
    }

    /// Answer window lookups from the positional response queue and record them,
    /// instead of resolving them out of band. See [`WindowLookup::Queued`].
    pub fn with_queued_window_lookup(mut self) -> Self {
        self.window_lookup = WindowLookup::Queued;
        self
    }

    /// The pane ID this fake server resolves `name` to, i.e. the `-t` target the
    /// helper under test will pass to tmux.
    ///
    /// # Panics
    ///
    /// Under [`Self::with_windows`], if `name` was not declared — asserting
    /// against a window this server does not have is a test bug. Under
    /// [`Self::with_queued_window_lookup`], always: there is no fake server to
    /// ask.
    #[expect(
        clippy::expect_used,
        reason = "test support: an undeclared window is a bug in the test"
    )]
    pub fn pane_id_of(&self, name: &str) -> crate::models::PaneId {
        let index = match &self.window_lookup {
            WindowLookup::AnyName(seen) => Self::index_of_or_insert(seen, name),
            WindowLookup::OnlyNames(names) => names
                .iter()
                .position(|n| n == name)
                .expect("window was not declared via with_windows"),
            WindowLookup::Queued => {
                panic!("pane_id_of has no meaning with a queued window lookup")
            }
        };
        crate::models::test_pane_id(&format!("%{index}"))
    }

    /// Index of `name` in `seen`, appending it first if absent. Stable within a
    /// test, so repeated resolutions of one name agree and two names differ.
    #[expect(clippy::unwrap_used, reason = "test helper — panics on poisoned mutex")]
    fn index_of_or_insert(seen: &Mutex<Vec<String>>, name: &str) -> usize {
        let mut seen = seen.lock().unwrap();
        if let Some(i) = seen.iter().position(|n| n == name) {
            return i;
        }
        seen.push(name.to_string());
        seen.len() - 1
    }

    /// Answer `tmux::window_target`'s lookup out of band, unless this call is not
    /// that lookup or the policy is [`WindowLookup::Queued`].
    ///
    /// The reply is what a real tmux would print for that lookup's `-f` filter:
    /// one row per *matching* pane. Under [`WindowLookup::OnlyNames`] the match
    /// is computed here over the declared windows, so a declared prefix collision
    /// (`task-4` asked for, only `task-42` declared) yields no rows and the
    /// production resolver is the thing that turns that into an error.
    fn answer_window_lookup(&self, program: &str, args: &[&str]) -> Option<Output> {
        if program != "tmux" {
            return None;
        }
        if let Some(tag) = crate::tmux::owner_in_lookup(args) {
            if matches!(self.window_lookup, WindowLookup::Queued) {
                return None;
            }
            let live = self.live_owners.iter().any(|t| t == tag);
            return Some(Output {
                status: exit_ok(),
                stdout: if live { b"%99\n".to_vec() } else { Vec::new() },
                stderr: vec![],
            });
        }
        let wanted = crate::tmux::window_name_in_lookup(args)?;
        match &self.window_lookup {
            WindowLookup::Queued => None,
            WindowLookup::AnyName(seen) => {
                let index = Self::index_of_or_insert(seen, wanted);
                Some(Self::listing(&[(index, wanted.to_string())]))
            }
            WindowLookup::OnlyNames(names) => {
                let rows: Vec<(usize, String)> = names
                    .iter()
                    .enumerate()
                    .filter(|(_, name)| name.as_str() == wanted)
                    .map(|(i, name)| (i, name.clone()))
                    .collect();
                Some(Self::listing(&rows))
            }
        }
    }

    /// A `list-panes` listing in `tmux::WINDOW_PANE_FORMAT`: one active pane per
    /// row, each carrying the pane ID its index implies.
    fn listing(rows: &[(usize, String)]) -> Output {
        let stdout: String = rows
            .iter()
            .map(|(i, name)| format!("1 %{i} {name}\n"))
            .collect();
        Output {
            status: exit_ok(),
            stdout: stdout.into_bytes(),
            stderr: vec![],
        }
    }

    /// Name distinctive `claude` / `dispatch` binaries, so a test can assert
    /// which binary an agent launcher actually invoked rather than only that it
    /// invoked *something* called `claude`.
    pub fn with_agent_binaries(mut self, binaries: AgentBinaries) -> Self {
        self.binaries = binaries;
        self
    }

    /// Make this runner report `sccache` as available, for tests exercising
    /// the launch path that sets `RUSTC_WRAPPER`.
    pub fn with_sccache_available(mut self, available: bool) -> Self {
        self.sccache_available = available;
        self
    }

    #[expect(
        clippy::unwrap_used,
        reason = "test helper — panics on poisoned mutex (programming error)"
    )]
    pub fn recorded_calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }

    /// [`Self::recorded_calls`] rendered one `"program arg arg"` string per call,
    /// for tests that assert on a substring of the command line (e.g.
    /// `"worktree remove"`) rather than on an exact argv vector.
    pub fn flattened_calls(&self) -> Vec<String> {
        self.recorded_calls()
            .iter()
            .map(|(program, args)| format!("{program} {}", args.join(" ")))
            .collect()
    }

    /// The timeout each recorded call was made with — `None` for a plain
    /// [`ProcessRunner::run`], `Some(d)` for a
    /// [`ProcessRunner::run_with_timeout`]. Positionally aligned with
    /// [`Self::recorded_calls`].
    ///
    /// Whether a subprocess is bounded is invisible in its argv, so without this
    /// the only way to test it is to let an unbounded call hang — which fails a
    /// regression by timing the suite out rather than by asserting.
    #[expect(
        clippy::unwrap_used,
        reason = "test helper — panics on poisoned mutex (programming error)"
    )]
    pub fn recorded_timeouts(&self) -> Vec<Option<Duration>> {
        self.timeouts.lock().unwrap().clone()
    }

    /// The programs started through [`ProcessRunner::launch`], which a
    /// caller that must never kill what it starts uses instead of
    /// `run_with_timeout`.
    #[expect(
        clippy::unwrap_used,
        reason = "test helper — panics on poisoned mutex (programming error)"
    )]
    pub fn recorded_launches(&self) -> Vec<String> {
        self.launches.lock().unwrap().clone()
    }

    /// Record a call and pop the next queued (delay, response) pair.
    /// Panics if no response is queued — same contract as `run` / `run_with_timeout`.
    #[expect(
        clippy::unwrap_used,
        reason = "test helper — panics on poisoned mutex (programming error)"
    )]
    fn record_and_pop(
        &self,
        program: &str,
        args: &[&str],
        timeout: Option<Duration>,
    ) -> (Option<Duration>, Result<Output>) {
        // Deliberately before the recording: an out-of-band window lookup is
        // neither queued nor recorded, so `calls[N]` indices stay stable.
        if let Some(listing) = self.answer_window_lookup(program, args) {
            return (None, Ok(listing));
        }
        self.calls.lock().unwrap().push((
            program.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
        ));
        self.timeouts.lock().unwrap().push(timeout);
        let next = self.responses.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            if self.no_default_branch && program == "git" && args.contains(&"symbolic-ref") {
                return (None, Self::fail(""));
            }
            if self.no_origin
                && program == "git"
                && args.ends_with(&["remote", "get-url", "origin"])
            {
                return (
                    None,
                    Self::fail_with_code(2, "error: No such remote 'origin'"),
                );
            }
            panic!("MockProcessRunner: no response queued for {program} {args:?}")
        })
    }

    /// A runner with no queued responses, ready to inject as a dependency.
    ///
    /// Use this wherever a test must supply a `ProcessRunner` but expects no
    /// commands to be run — the mock panics on the first call, so an
    /// accidental shell-out fails the test loudly instead of hitting the host.
    /// Queued window lookups on purpose: a window lookup is a shell-out too, and
    /// this runner's whole job is to panic on any of them.
    pub fn unused() -> Arc<dyn ProcessRunner> {
        Arc::new(Self::new(vec![]).with_queued_window_lookup())
    }

    /// [`Self::unused`] for a service that creates tasks without naming a
    /// base branch: the default-branch probe is answered, as
    /// [`Self::with_no_default_branch`] says, and nothing else.
    pub fn unused_but_branch_probe() -> Arc<dyn ProcessRunner> {
        Arc::new(
            Self::new(vec![])
                .with_queued_window_lookup()
                .with_no_default_branch(),
        )
    }

    /// Successful Output with empty stdout/stderr.
    pub fn ok() -> Result<Output> {
        Ok(Output {
            status: exit_ok(),
            stdout: vec![],
            stderr: vec![],
        })
    }

    /// Successful Output with specific stdout bytes.
    pub fn ok_with_stdout(stdout: &[u8]) -> Result<Output> {
        Ok(Output {
            status: exit_ok(),
            stdout: stdout.to_vec(),
            stderr: vec![],
        })
    }

    /// Failed Output (non-zero exit) with specific stderr.
    pub fn fail(stderr: &str) -> Result<Output> {
        Ok(Output {
            status: exit_fail(),
            stdout: vec![],
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    /// Failed Output with a specific exit code. `fail` hardcodes 1, which cannot
    /// express the codes `git ls-remote --exit-code` uses to distinguish "no
    /// matching ref" (2) from "could not reach the remote" (128).
    pub fn fail_with_code(code: i32, stderr: &str) -> Result<Output> {
        Ok(Output {
            status: exit_code(code),
            stdout: vec![],
            stderr: stderr.as_bytes().to_vec(),
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProcessRunner for MockProcessRunner {
    fn claude_json_path(&self) -> Option<std::path::PathBuf> {
        self.claude_json.clone()
    }

    fn codex_home(&self) -> Option<std::path::PathBuf> {
        self.codex_home.clone()
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<Output> {
        let (delay, response) = self.record_and_pop(program, args, None);
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        response
    }

    #[expect(
        clippy::unwrap_used,
        reason = "test helper — panics on poisoned mutex (programming error)"
    )]
    fn launch(
        &self,
        program: &str,
        args: &[&str],
        wait: Duration,
    ) -> Result<Option<std::process::ExitStatus>> {
        self.launches.lock().unwrap().push(program.to_string());
        self.run_with_timeout(program, args, wait)
            .map(|out| Some(out.status))
    }

    fn run_with_timeout(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output> {
        let (delay, response) = self.record_and_pop(program, args, Some(timeout));
        if let Some(d) = delay {
            if d >= timeout {
                anyhow::bail!("{program} timed out after {timeout:?}");
            }
            std::thread::sleep(d);
        }
        response
    }

    fn agent_binaries(&self) -> AgentBinaries {
        self.binaries.clone()
    }

    fn sccache_available(&self) -> bool {
        self.sccache_available
    }

    fn board_cargo_build_jobs(&self) -> Option<String> {
        self.board_cargo_build_jobs.clone()
    }

    fn available_cores(&self) -> usize {
        self.cores
    }

    fn cargo_config_sets_jobs(&self, _dir: &str) -> bool {
        self.cargo_config_jobs
    }

    fn agent_scope(&self) -> Option<AgentScope> {
        self.agent_scope.clone()
    }

    fn start_sccache_server(&self) {
        self.sccache_server_starts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn start_sccache_server_within(&self, limit: Duration) {
        *self.sccache_start_limit.lock_unpoisoned() = Some(limit);
        self.start_sccache_server();
    }
}

// ---------------------------------------------------------------------------
// Helpers for constructing ExitStatus in tests (Unix only)
// ---------------------------------------------------------------------------

#[cfg(all(unix, any(test, feature = "test-support")))]
pub fn exit_ok() -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(0)
}

#[cfg(all(unix, any(test, feature = "test-support")))]
pub fn exit_fail() -> std::process::ExitStatus {
    exit_code(1)
}

/// An `ExitStatus` carrying a specific exit code, for callers that classify on
/// the code rather than the message (e.g. `git ls-remote --exit-code`).
#[cfg(all(unix, any(test, feature = "test-support")))]
pub fn exit_code(code: i32) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    // Raw status word: the exit code lives in the high byte.
    std::process::ExitStatus::from_raw(code << 8)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
