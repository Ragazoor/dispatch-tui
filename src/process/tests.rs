use super::*;
use std::os::unix::fs::PermissionsExt;

/// Every artefact that records a dispatch invocation composes this name,
/// and every one of them must stay a BARE command that its runner resolves
/// on `PATH`. A name carrying a directory would make all three absolute at
/// once — the defect `startup.allium`'s `TheHelperIsTheBareCommandName`
/// exists to keep closed — so the guard belongs here rather than on each
/// composed constant.
#[test]
fn dispatch_program_names_no_directory() {
    assert!(
        !DISPATCH_PROGRAM.contains(std::path::MAIN_SEPARATOR),
        "the program name must be bare, got {DISPATCH_PROGRAM}"
    );
}

// --- launch ---

#[test]
fn a_launched_program_that_exits_in_time_reports_its_status() {
    let status = RealProcessRunner::default()
        .launch("sh", &["-c", "exit 3"], Duration::from_secs(10))
        .unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(3));
}

/// A program that outlives the wait (xdg-open running a browser in the
/// foreground) is left running, never killed.
#[test]
fn a_launched_program_that_outlives_the_wait_is_left_running() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("survived");
    let script = format!("sleep 0.3; touch {}", marker.display());
    let status = RealProcessRunner::default()
        .launch("sh", &["-c", &script], Duration::from_millis(20))
        .unwrap();
    assert_eq!(status, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the launched program was stopped before it finished"
        );
        // allow-test-sleep: a deadline-bounded poll for a file a detached process writes
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- Timeouts ---

/// A network hiccup during `git fetch`/`git worktree add` (slow DNS, a
/// flaky TLS handshake) must have enough room to recover before dispatch
/// gives up on it.
#[test]
fn subprocess_timeout_is_at_least_two_minutes() {
    assert!(
        SUBPROCESS_TIMEOUT >= Duration::from_secs(120),
        "SUBPROCESS_TIMEOUT is {SUBPROCESS_TIMEOUT:?}, needs to be at least 2 minutes"
    );
}

// --- AgentBinaries ---

#[test]
fn agent_binaries_defaults_to_bare_names() {
    let bins = AgentBinaries::default();
    assert_eq!(bins.claude, "claude");
    assert_eq!(bins.dispatch, "dispatch");
}

/// Production must keep resolving on `PATH`: the trait default is what every
/// real runner inherits, and no production code overrides it.
#[test]
fn real_process_runner_uses_default_agent_binaries() {
    assert_eq!(
        RealProcessRunner::default().agent_binaries(),
        AgentBinaries::default()
    );
}

/// The default must be inert. The opposite default would have every
/// fixture in the suite reading the developer's real `~/.claude.json`
/// unless it remembered to opt out, and the one that forgot would leave no
/// trace.
#[test]
fn claude_json_path_defaults_to_none() {
    assert!(MockProcessRunner::new(vec![]).claude_json_path().is_none());
}

/// Handed in, never looked up: a runner nobody told about the operator's
/// config cannot reach it. See `SettingsLocationIsAnExplicitStartupInput`.
#[test]
fn real_process_runner_names_no_claude_json_until_it_is_given_one() {
    assert!(RealProcessRunner::default().claude_json_path().is_none());
}

// --- sccache_available ---

#[test]
fn mock_sccache_available_defaults_to_false() {
    assert!(!MockProcessRunner::new(vec![]).sccache_available());
}

#[test]
fn mock_with_sccache_available_overrides_the_default() {
    let mock = MockProcessRunner::new(vec![]).with_sccache_available(true);
    assert!(mock.sccache_available());
}

#[test]
fn program_in_dirs_finds_an_executable_named_sccache() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("sccache");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(program_in_dirs(
        "sccache",
        std::iter::once(dir.path().to_path_buf())
    ));
}

#[test]
fn program_in_dirs_ignores_a_non_executable_file_named_sccache() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("sccache");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).unwrap();

    assert!(!program_in_dirs(
        "sccache",
        std::iter::once(dir.path().to_path_buf())
    ));
}

#[test]
fn program_in_dirs_false_when_no_dir_has_it() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!program_in_dirs(
        "sccache",
        std::iter::once(dir.path().to_path_buf())
    ));
}

#[test]
fn real_process_runner_reports_the_claude_json_startup_handed_it() {
    let path = std::path::PathBuf::from("/some/where/.claude.json");
    assert_eq!(
        RealProcessRunner::with_claude_json(path.clone()).claude_json_path(),
        Some(path)
    );
}

#[test]
fn mock_process_runner_reports_the_claude_json_it_was_built_with() {
    let path = std::path::Path::new("/tmp/some-claude.json");
    let mock = MockProcessRunner::new(vec![]).with_claude_json(path);
    assert_eq!(mock.claude_json_path().as_deref(), Some(path));
}

#[test]
fn mock_process_runner_reports_the_binaries_it_was_built_with() {
    let bins = AgentBinaries::stub();
    let mock = MockProcessRunner::new(vec![]).with_agent_binaries(bins.clone());
    assert_eq!(mock.agent_binaries(), bins);
}

/// The pass-through case is what keeps the bare default names out of the
/// emitted command string unquoted, exactly as they were before.
#[test]
fn shell_quote_leaves_plain_paths_untouched() {
    for s in ["claude", "/tmp/x/claude", "./claude", "claude-1.2_beta"] {
        assert_eq!(shell_quote(s), s, "{s} should need no quoting");
    }
}

#[test]
fn shell_quote_wraps_paths_needing_it() {
    assert_eq!(shell_quote("/my dir/claude"), "'/my dir/claude'");
    assert_eq!(shell_quote(""), "''");
    assert_eq!(shell_quote("a;rm -rf /"), "'a;rm -rf /'");
}

/// An embedded single quote cannot be escaped *inside* single quotes, so it
/// has to close, escape and reopen — get this wrong and the quoting is a
/// shell injection rather than a defence against one.
#[test]
fn shell_quote_escapes_embedded_single_quotes() {
    assert_eq!(shell_quote("it's"), r"'it'\''s'");
}

#[test]
fn claude_quoted_passes_a_plain_name_through_unchanged() {
    assert_eq!(AgentBinaries::default().claude_quoted(), "claude");
}

/// Executed rather than string-compared: the value is interpolated into
/// exactly the shape `dispatch_with_prompt` emits — as bash's `$0`, *after*
/// the single-quoted script body — handed to a real shell, and the binary
/// must run as a single word with its argument intact.
///
/// This is what pins the `$0` arrangement in place. Move the binary back
/// inside the quoted body and a path with a space needs escaping twice; this
/// test fails for `"claude bin"` if anyone does.
#[test]
fn claude_quoted_survives_the_launcher_command_shape() {
    for name in ["claude bin", "cla'ude", "claude"] {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(name);
        crate::test_exec::write_executable(&bin, "#!/bin/sh\nprintf 'ran:%s' \"$1\"\n");

        let bins = AgentBinaries {
            claude: bin.to_string_lossy().into_owned(),
            ..AgentBinaries::default()
        };
        let claude = bins.claude_quoted();
        let cmd = format!("bash -c '\"$0\" arg' {claude}");

        let out = std::process::Command::new("sh")
            .args(["-c", &cmd])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "ran:arg",
            "quoting failed for {name:?}; command was: {cmd} (stderr: {})",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn agent_binaries_stub_names_both_binaries_distinctly() {
    let stub = AgentBinaries::stub();
    assert_ne!(stub, AgentBinaries::default());
    assert_ne!(stub.claude, stub.dispatch);
}

// --- RealProcessRunner::run_with_timeout ---

#[test]
fn git_gets_c_messages_and_no_language() {
    let env = locale_env("git", None);
    assert_eq!(env.set, vec![("LC_MESSAGES", "C".to_string())]);
    assert_eq!(env.remove, ["LANGUAGE", "LC_ALL"]);
}

#[test]
fn git_keeps_a_utf8_lc_all_for_every_category_but_messages() {
    let env = locale_env("git", Some("sv_SE.UTF-8"));
    assert!(env.set.contains(&("LC_MESSAGES", "C".to_string())));
    for category in NON_MESSAGE_CATEGORIES {
        assert!(
            env.set.contains(&(category, "sv_SE.UTF-8".to_string())),
            "{category}: {:?}",
            env.set
        );
    }
    assert!(env.remove.contains(&"LC_ALL"));
    assert_eq!(
        env.set.iter().filter(|(k, _)| *k == "LC_MESSAGES").count(),
        1,
        "{:?}",
        env.set
    );
}

#[test]
fn git_ignores_a_blank_lc_all() {
    assert_eq!(locale_env("git", Some("")), locale_env("git", None));
}

#[test]
fn other_programs_keep_the_whole_locale() {
    let env = locale_env("gh", Some("sv_SE.UTF-8"));
    assert!(env.set.is_empty());
    assert!(env.remove.is_empty());
}

#[test]
fn real_run_with_timeout_leaves_a_non_git_child_in_the_operators_locale() {
    let output = RealProcessRunner::default()
        .run_with_timeout("sh", &["-c", "printenv LC_ALL"], Duration::from_secs(5))
        .unwrap();
    let ambient = crate::env::env_var("LC_ALL").unwrap_or_default();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), ambient);
}

#[test]
fn real_run_with_timeout_returns_output_on_success() {
    let runner = RealProcessRunner::default();
    let result = runner.run_with_timeout("true", &[], Duration::from_secs(5));
    assert!(result.is_ok(), "expected success, got: {result:?}");
    assert!(result.unwrap().status.success());
}

#[test]
fn real_run_with_timeout_kills_stuck_process_and_returns_error() {
    let runner = RealProcessRunner::default();
    // sleep 10 will be killed after 100ms timeout
    let result = runner.run_with_timeout("sleep", &["10"], Duration::from_millis(100));
    assert!(result.is_err(), "expected timeout error, got success");
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("timed out") || msg.contains("killed"),
        "unexpected error message: {msg}"
    );
}

#[test]
fn real_run_with_timeout_captures_stdout() {
    let runner = RealProcessRunner::default();
    let result = runner.run_with_timeout("echo", &["hello"], Duration::from_secs(5));
    assert!(result.is_ok());
    let output = result.unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("hello"), "stdout: {stdout:?}");
}

/// A missing binary (e.g. tmux not installed) must surface as a spawn error
/// with the program name in the context, not a panic or silent success.
const MISSING_BINARY: &str = "dispatch-nonexistent-binary-xyzzy";

#[test]
fn real_run_missing_binary_returns_error() {
    let runner = RealProcessRunner::default();
    let result = runner.run(MISSING_BINARY, &[]);
    assert!(result.is_err(), "expected spawn error, got: {result:?}");
    let msg = format!("{:#}", result.unwrap_err());
    assert!(
        msg.contains(MISSING_BINARY),
        "error should name the missing program, got: {msg}"
    );
}

#[test]
fn real_run_with_timeout_missing_binary_returns_error() {
    let runner = RealProcessRunner::default();
    let result = runner.run_with_timeout(MISSING_BINARY, &[], Duration::from_secs(5));
    assert!(result.is_err(), "expected spawn error, got: {result:?}");
    let msg = format!("{:#}", result.unwrap_err());
    assert!(
        msg.contains(MISSING_BINARY),
        "error should name the missing program, got: {msg}"
    );
}

// --- a capped run ---

/// A capped run keeps at most the cap of the child's stdout, and still
/// drains the rest, so a child that writes far more finishes normally.
#[test]
fn a_capped_run_keeps_only_the_cap_and_lets_the_child_finish() {
    let out = RealProcessRunner::default()
        .run_with_timeout_capped(
            "sh",
            &["-c", "head -c 3000000 /dev/zero"],
            Duration::from_secs(10),
            1000,
        )
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout.len(), 1000);
}

#[test]
fn a_capped_run_through_a_runner_without_its_own_cap_is_cut_to_the_cap() {
    let runner = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"0123456789")]);
    let out = runner
        .run_with_timeout_capped("git", &["diff"], Duration::from_secs(1), 4)
        .unwrap();
    assert_eq!(out.stdout, b"0123");
}

// --- run_bounded ---
//
// The one bounded-child primitive: `run_with_timeout` delegates to it, and so
// does the statusline decorator's chained command (`src/cli/statusline.rs`),
// which is why the stdin-writing hazards below live here rather than there.

/// Set by [`run_bounded_without_a_payload_never_hands_the_child_our_stdin`]
/// when it re-runs this test binary to host the probe below.
const STDIN_PROBE_ENV: &str = "DISPATCH_RUN_BOUNDED_STDIN_PROBE";

/// The probe, run in a re-exec of this test binary whose stdin is a pipe.
/// Prints what `run_bounded`'s child sees as its fd 0. A no-op in an ordinary
/// test run.
#[test]
fn run_bounded_stdin_probe() {
    if std::env::var_os(STDIN_PROBE_ENV).is_none() {
        return;
    }
    let out = run_bounded(
        "readlink",
        &["/proc/self/fd/0"],
        None,
        Duration::from_secs(5),
    )
    .unwrap();
    println!(
        "CHILD_STDIN={}",
        String::from_utf8_lossy(&out.stdout).trim()
    );
}

/// A bounded child with no payload gets `/dev/null` as stdin, never the
/// caller's. The board is the caller, so its stdin is the operator's terminal:
/// a verify run that inherited it had a test block reading the tty and steal
/// the board's keystrokes (mcp-task-tools.allium: WrapUpRefusesUnfinishedWork,
/// step 2).
///
/// The probe runs in a re-exec of this binary with a *pipe* as stdin, so the
/// assertion does not depend on what stdin `cargo test` itself was given — an
/// inherited `/dev/null` would otherwise pass for the wrong reason.
#[test]
fn run_bounded_without_a_payload_never_hands_the_child_our_stdin() {
    let exe = std::env::current_exe().unwrap();
    let mut probe = std::process::Command::new(exe)
        .args([
            "--exact",
            "process::tests::run_bounded_stdin_probe",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STDIN_PROBE_ENV, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Hold the write end open until the probe exits, so an inherited pipe
    // would read as a pipe rather than as EOF.
    let _stdin = probe.stdin.take();
    let out = probe.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let seen = stdout
        .lines()
        .find_map(|l| l.split_once("CHILD_STDIN=").map(|(_, v)| v.trim()))
        .unwrap_or_else(|| panic!("probe printed no CHILD_STDIN line: {stdout}"));
    assert_eq!(seen, "/dev/null", "the child must not inherit our stdin");
}

#[test]
fn run_bounded_writes_stdin_and_returns_stdout() {
    let out = run_bounded("cat", &[], Some("payload"), Duration::from_secs(5)).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "payload");
}

/// Writing all of stdin before draining stdout deadlocks once the payload
/// exceeds the pipe buffer (~64 KiB on Linux) against a child that echoes as
/// it reads: the child blocks on its full, undrained stdout while the parent
/// blocks writing more to the child's full, undrained stdin. The stdin writer
/// runs on its own thread precisely so neither side can stall.
#[test]
fn run_bounded_does_not_deadlock_on_a_large_payload() {
    let payload = "x".repeat(200_000);
    let out = run_bounded("cat", &[], Some(&payload), Duration::from_secs(5)).unwrap();
    assert_eq!(out.stdout.len(), payload.len());
    assert_eq!(String::from_utf8_lossy(&out.stdout), payload);
}

/// A child that never reads stdin gives the writer thread an `EPIPE`. That is
/// an ordinary outcome, not a failure: the call must still return the child's
/// output rather than hanging or propagating the write error.
#[test]
fn run_bounded_ignores_a_child_that_never_reads_stdin() {
    let out = run_bounded("echo", &["hi"], Some("unread"), Duration::from_secs(5)).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
}

/// A child that closes stdout and keeps running would slip past any bound
/// placed on *output* alone into an unbounded wait. The deadline covers the
/// exit too. See docs/specs/observability.allium: StatusLineDecorator
/// (`@guarantee ChainedCommandIsBounded`).
///
/// `run_bounded` is synchronous, so the bound is expressed by running it on
/// its own thread and waiting on its completion signal rather than by
/// asserting on measured elapsed time — see "Bounding a wait is not the
/// same as asserting on one" in docs/conventions.md.
#[test]
fn run_bounded_kills_a_child_that_closed_stdout_but_keeps_running() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = run_bounded(
            "sh",
            &["-c", "exec 1>&- ; sleep 30"],
            None,
            Duration::from_millis(100),
        );
        let _ = tx.send(result);
    });

    let result = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the wait for the child to exit must be bounded by the 100ms deadline");
    assert!(result.is_err(), "expected a timeout error, got {result:?}");
}

#[test]
fn run_bounded_reports_stderr_and_a_failing_exit_status() {
    let out = run_bounded(
        "sh",
        &["-c", "echo oops >&2; exit 3"],
        None,
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "oops");
}

/// A child abandoned at the deadline contributes nothing — not even output it
/// produced before it stopped making progress. Deliberate, and stated in
/// docs/specs/observability.allium: StatusLineDecorator
/// (`@guarantee ChainedCommandIsBounded`), whose chained command is one caller.
#[test]
fn run_bounded_discards_output_from_a_child_that_then_overruns() {
    let result = run_bounded(
        "sh",
        &["-c", "echo partial ; exec 1>&- ; sleep 30"],
        None,
        Duration::from_millis(100),
    );
    assert!(
        result.is_err(),
        "output before the overrun must not rescue it, got {result:?}"
    );
}

/// A child abandoned at the deadline takes its own children with it. `git
/// fetch` over ssh is the case: killing git alone leaves `ssh` running, holding
/// the output pipes, with a drain thread pair blocked on it.
///
/// The grandchild alone holds a FIFO open for writing, so EOF on our read end
/// is its death signal — no wall-clock polling of `/proc`.
#[test]
fn run_bounded_kills_the_childs_process_group_at_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("grandchild");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());

    // Opening the read end blocks until the grandchild opens the write end.
    let (dead_tx, dead_rx) = std::sync::mpsc::channel();
    let reader_path = fifo.clone();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut f = std::fs::File::open(reader_path).unwrap();
        let mut sink = Vec::new();
        let _ = f.read_to_end(&mut sink);
        let _ = dead_tx.send(());
    });

    let script = format!("sleep 30 > '{}' & wait", fifo.display());
    let result = run_bounded("sh", &["-c", &script], None, Duration::from_millis(100));
    assert!(result.is_err(), "expected a timeout error, got {result:?}");

    dead_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the grandchild must die with the child at the deadline");
}

/// Once the child has exited, a grandchild still holding stderr must not
/// stretch the call out to the whole deadline, nor cost the stderr the child
/// wrote: callers classify failures from it.
#[test]
fn run_bounded_returns_promptly_with_stderr_when_a_grandchild_holds_the_pipe() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = run_bounded(
            "sh",
            &["-c", "echo oops >&2; sleep 30 >/dev/null & exit 3"],
            None,
            Duration::from_secs(60),
        );
        let _ = tx.send(result);
    });

    let out = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("an exited child must not wait out the deadline for stderr")
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "oops");
}

/// A process that left the child's group (its own `setsid`) and holds stderr
/// must not stretch the call out to the whole deadline either.
#[test]
fn run_bounded_returns_promptly_with_stderr_when_a_detached_process_holds_the_pipe() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = run_bounded(
            "sh",
            &["-c", "echo oops >&2; setsid sleep 30 >/dev/null & exit 3"],
            None,
            Duration::from_secs(60),
        );
        let _ = tx.send(result);
    });

    let out = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("an exited child must not wait out the deadline for stderr")
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "oops");
}

/// What decides whether `run_bounded` gives stderr's EOF
/// `EXITED_GROUP_STDERR_WAIT` or only `STDERR_GRACE`.
#[test]
fn a_process_group_is_empty_only_once_its_last_process_is_gone() {
    let mut command = std::process::Command::new("sleep");
    command.arg("30");
    detach_from_terminal(&mut command);
    let mut child = command.spawn().unwrap();
    let pgid = child.id();
    assert!(!process_group_is_empty(pgid));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(process_group_is_empty(pgid));
}

// --- MockProcessRunner::run_with_timeout ---

#[test]
fn mock_run_with_timeout_records_call() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok()]);
    mock.run_with_timeout("git", &["fetch"], Duration::from_secs(5))
        .unwrap();
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "git");
    assert_eq!(calls[0].1, vec!["fetch"]);
}

#[test]
fn mock_run_with_timeout_succeeds_when_delay_within_timeout() {
    let mock = MockProcessRunner::new_with_delays(vec![(
        Some(Duration::from_millis(10)),
        MockProcessRunner::ok(),
    )]);
    let result = mock.run_with_timeout("git", &["fetch"], Duration::from_millis(500));
    assert!(result.is_ok(), "expected success, got: {result:?}");
}

#[test]
fn mock_run_with_timeout_returns_error_when_delay_exceeds_timeout() {
    let mock = MockProcessRunner::new_with_delays(vec![(
        Some(Duration::from_millis(200)),
        MockProcessRunner::ok(),
    )]);
    let result = mock.run_with_timeout("git", &["fetch"], Duration::from_millis(50));
    assert!(result.is_err(), "expected timeout error, got success");
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("timed out") || msg.contains("killed"),
        "unexpected error message: {msg}"
    );
}

#[test]
fn mock_run_with_timeout_no_delay_always_succeeds() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok()]);
    let result = mock.run_with_timeout("git", &["status"], Duration::from_millis(1));
    assert!(result.is_ok());
}

#[test]
fn fail_with_code_reports_the_requested_exit_code() {
    let out = MockProcessRunner::fail_with_code(2, "no matching ref").unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stderr), "no matching ref");
}

// Whether a call was bounded is not visible in its argv, so the mock records
// it separately — otherwise "this subprocess is bounded" can only be tested
// by letting an unbounded one hang, which fails the suite by timing out
// rather than by asserting.
#[test]
fn mock_records_the_timeout_each_call_was_made_with() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok(), MockProcessRunner::ok()]);
    mock.run("git", &["status"]).unwrap();
    mock.run_with_timeout("git", &["fetch"], Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        mock.recorded_timeouts(),
        vec![None, Some(Duration::from_secs(5))],
        "an unbounded call records no timeout, a bounded one records its own"
    );
    assert_eq!(
        mock.recorded_timeouts().len(),
        mock.recorded_calls().len(),
        "timeouts must line up positionally with the calls they belong to"
    );
}

// Out-of-band window lookups are not recorded as calls, so they must not
// shift the timeouts out of alignment with them either.
#[test]
fn mock_timeouts_stay_aligned_across_an_out_of_band_window_lookup() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok()]);
    let _ = mock.run(
        "tmux",
        &[
            "list-panes",
            "-a",
            "-f",
            "#{==:#{window_name},task-1}",
            "-F",
            crate::tmux::WINDOW_PANE_FORMAT,
        ],
    );
    mock.run_with_timeout("git", &["fetch"], Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        mock.recorded_timeouts(),
        vec![Some(Duration::from_secs(5))],
        "the intercepted lookup records neither a call nor a timeout"
    );
    assert_eq!(mock.recorded_calls().len(), 1);
}

// --- non-interactive git ---

#[test]
fn non_interactive_env_sets_no_ssh_command_when_the_caller_has_none() {
    let env = non_interactive_env(None, None);
    assert_eq!(
        env,
        vec![
            ("GIT_TERMINAL_PROMPT", "0".to_string()),
            ("SSH_ASKPASS_REQUIRE", "never".to_string())
        ]
    );
}

#[test]
fn non_interactive_env_appends_batch_mode_to_the_callers_ssh_command() {
    let env = non_interactive_env(Some("ssh -i /k"), None);
    assert!(env.contains(&("GIT_SSH_COMMAND", "ssh -i /k -o BatchMode=yes".to_string())));
    assert!(env.contains(&("GIT_TERMINAL_PROMPT", "0".to_string())));
}

#[test]
fn non_interactive_env_keeps_the_callers_askpass_setting() {
    let env = non_interactive_env(None, Some("force"));
    assert!(
        !env.iter().any(|(k, _)| *k == "SSH_ASKPASS_REQUIRE"),
        "the user's own SSH_ASKPASS_REQUIRE must pass through untouched: {env:?}"
    );
    let env = non_interactive_env(None, Some(""));
    assert!(env.contains(&("SSH_ASKPASS_REQUIRE", "never".to_string())));
}

#[test]
fn non_interactive_env_ignores_an_empty_ssh_command() {
    assert_eq!(non_interactive_env(Some("  "), None).len(), 2);
}

#[test]
fn run_bounded_children_never_prompt_for_git_credentials() {
    let out = run_bounded(
        "sh",
        &["-c", "printf '%s' \"$GIT_TERMINAL_PROMPT\""],
        None,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0");
}

/// K3: a bounded child has no controlling terminal, so an ssh that wants a
/// passphrase fails at once instead of stopping on SIGTTIN until the deadline.
/// The fake `ssh` stands in for it: it tries to open `/dev/tty`.
#[test]
fn run_bounded_children_have_no_controlling_terminal() {
    let out = run_bounded(
        "sh",
        &[
            "-c",
            "if (: < /dev/tty) 2>/dev/null; then echo tty; else echo no-tty; fi",
        ],
        None,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "no-tty");
}

/// The child leads its own session, so its pid is also its group id and the
/// deadline kill still reaches the whole group.
#[test]
fn run_bounded_children_lead_their_own_session() {
    let out = run_bounded(
        "sh",
        &["-c", "echo $$; ps -o sid= -p $$"],
        None,
        Duration::from_secs(10),
    )
    .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut ids = text.split_whitespace().map(|n| n.parse::<u32>().unwrap());
    let (pid, sid) = (ids.next().unwrap(), ids.next().unwrap());
    assert_eq!(sid, pid, "the child is its session leader");
}

#[test]
fn wait_bounded_kills_a_child_that_outlasts_the_timeout() {
    let child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");

    let result = super::wait_bounded(child, Duration::from_millis(50));

    assert_eq!(
        result.expect_err("must time out").kind(),
        std::io::ErrorKind::TimedOut
    );
}

#[test]
fn wait_bounded_returns_the_status_of_a_child_that_exits() {
    let child = std::process::Command::new("true").spawn().expect("spawn");

    let status = super::wait_bounded(child, Duration::from_secs(10)).expect("exits");

    assert!(status.success());
}

#[test]
#[should_panic(expected = "no response queued")]
fn an_unqueued_default_branch_probe_fails_the_test_by_default() {
    let runner = MockProcessRunner::new(vec![]);
    let _ = runner.run(
        "git",
        &[
            "-C",
            "/repo",
            "symbolic-ref",
            "-q",
            "refs/remotes/origin/HEAD",
        ],
    );
}

#[test]
fn with_no_default_branch_answers_the_probe_as_a_repo_naming_none() {
    let runner = MockProcessRunner::new(vec![]).with_no_default_branch();
    let output = runner
        .run(
            "git",
            &[
                "-C",
                "/repo",
                "symbolic-ref",
                "-q",
                "refs/remotes/origin/HEAD",
            ],
        )
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
}

fn detached(program: &str, args: &[&str]) -> std::process::Child {
    let mut command = std::process::Command::new(program);
    command.args(args);
    detach_from_terminal(&mut command);
    command.spawn().unwrap()
}

#[test]
fn a_group_kill_reaches_the_leader_and_its_children() {
    let mut child = detached("sh", &["-c", "sleep 30 & wait"]);
    kill_process_group(child.id(), libc::SIGKILL);
    let status = child.wait().unwrap();
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(libc::SIGKILL)
    );
}

#[tokio::test]
async fn a_group_already_gone_is_not_reported() {
    let mut child = detached("true", &[]);
    child.wait().unwrap();
    let log = crate::test_log::logged_during(|| async {
        kill_process_group(child.id(), libc::SIGKILL);
    })
    .await;
    assert_eq!(log, "");
}

#[tokio::test]
async fn a_failed_group_kill_is_warned() {
    let mut child = detached("sleep", &["30"]);
    let log = crate::test_log::logged_during(|| async {
        kill_process_group(child.id(), 9999);
    })
    .await;
    kill_and_reap(&mut child);
    assert!(log.contains("WARN"), "{log}");
    assert!(log.contains("could not signal a process group"), "{log}");
}

#[tokio::test]
async fn groups_zero_and_one_are_refused() {
    let log = crate::test_log::logged_during(|| async {
        kill_process_group(0, 0);
        kill_process_group(1, 0);
    })
    .await;
    assert_eq!(
        log.matches("refusing to signal process group 0 or 1")
            .count(),
        2,
        "{log}"
    );
}
