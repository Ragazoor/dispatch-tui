//! Launching a task's agent on Codex CLI (`dispatch.allium: CodexAgentLaunch`,
//! `CodexApprovalLevel`, `ResumeNeedsASessionOfTheModelsHarness`).

use anyhow::Context;
use std::path::{Path, PathBuf};

use crate::models::message::{read_session_record, valid_session_token};
use crate::models::{DispatchSessionId, TaskModel};
use crate::process::{shell_quote, ProcessRunner};

/// The variable that moves Codex CLI's home away from `~/.codex`.
pub const CODEX_HOME_ENV_VAR: &str = "CODEX_HOME";

/// Codex CLI's home: `env_value` (the variable's value, read at the entry
/// point) when set, else `~/.codex`.
pub fn codex_home(env_value: Option<&str>, home: &Path) -> PathBuf {
    match env_value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => home.join(".codex"),
    }
}

/// The permission profile every Codex session runs under
/// (`dispatch.allium: CodexApprovalLevel`).
pub(crate) const PERMISSION_PROFILE: &str = "dispatch";

/// `CodexApprovalLevel`: the one place a Codex agent's approval and sandbox
/// level is set. `codex-session` adds the window's tmux socket to the profile.
pub(super) const APPROVAL_LEVEL: &[&str] = &[
    "-c",
    "approval_policy=\"on-request\"",
    "-c",
    "approvals_reviewer=\"auto_review\"",
    "-c",
    "default_permissions=\"dispatch\"",
    "-c",
    "permissions.dispatch={extends=\":workspace\",network={enabled=true}}",
];

/// The board's Codex home, or the refusal of a launch without one
/// (`dispatch.allium: CodexSessionSkills`).
pub(super) fn required_home(runner: &dyn ProcessRunner) -> anyhow::Result<PathBuf> {
    runner
        .codex_home()
        .context("the board has no Codex home, so it cannot start a Codex agent")
}

/// A Codex session's flags, each one argument: the server's own, and the
/// window's on it (`dispatch.allium: CodexSessionServer`).
pub(super) struct CodexFlags {
    server: Vec<String>,
    window: Vec<String>,
}

/// The flags of a Codex session (`dispatch.allium: CodexAgentLaunch`).
///
/// Codex splits a `-c` key on every '.', so a path or a url only ever sits
/// in the TOML value.
pub(super) fn codex_flags(
    session_id: DispatchSessionId,
    model: TaskModel,
    repo_path: &str,
    config: Option<&Path>,
    codex_home: &Path,
) -> anyhow::Result<CodexFlags> {
    // An older installed launcher could silently skip the server check.
    crate::setup::codex_skills::preflight(codex_home, config.and_then(Path::parent))?;
    let trust = format!(
        "projects={{{}={{trust_level=\"trusted\"}}}}",
        toml_string(repo_path)
    );
    let window = [
        "-m",
        model.as_str(),
        "-c",
        "notice.hide_rate_limit_model_nudge=true",
        "-c",
        &trust,
    ]
    .map(str::to_owned)
    .to_vec();
    let mut server: Vec<String> = APPROVAL_LEVEL.iter().map(|f| f.to_string()).collect();
    server.extend([
        "-c".to_owned(),
        format!("model={}", toml_string(model.as_str())),
    ]);
    server.extend(["-c".to_owned(), trust]);
    server.extend(["-c".to_owned(), hook_config()]);
    server.extend([
        "-c".to_owned(),
        "plugins.dispatch@dispatch-local.enabled=true".to_owned(),
    ]);
    if let Some(json) = config {
        let url = crate::setup::dispatch_entry_url(json)?
            .context("missing dispatch MCP URL for the session")?;
        server.push("-c".to_string());
        server.push(format!("mcp_servers.dispatch.url={}", toml_string(&url)));
        server.push("-c".to_string());
        server.push(format!(
            "mcp_servers.dispatch.http_headers={{{}={}}}",
            toml_string(crate::mcp::identity::HEADER_SESSION_ID),
            toml_string(&session_id.to_string())
        ));
    }
    Ok(CodexFlags { server, window })
}

/// Codex CLI 0.177.4 hashes each hook during discovery. Each
/// session flag handler is group 0, handler 0 for its event. Trust only
/// that declaration, leaving user and project hooks to Codex.
fn hook_config() -> String {
    const COMMAND: &str = concat!(
        "~/",
        crate::claude_paths::claude_dir_name!(),
        "/",
        crate::claude_paths::plugin_dir_rel!(),
        "/hooks/scripts/codex-hook"
    );
    let mut groups = Vec::new();
    let mut states = Vec::new();
    for (event, key) in [
        ("SessionStart", "session_start"),
        ("UserPromptSubmit", "user_prompt_submit"),
        ("PreToolUse", "pre_tool_use"),
        ("PostToolUse", "post_tool_use"),
        ("Stop", "stop"),
    ] {
        groups.push(format!(
            r#"{event}=[{{hooks=[{{type="command",command="{COMMAND}"}}]}}]"#
        ));
        // version_for_toml hashes compact JSON with sorted keys, including
        // Codex's normalized defaults even when the TOML omits them.
        let identity = serde_json::json!({
            "event_name": key,
            "hooks": [{"async":false,"command":COMMAND,"timeout":600,"type":"command"}]
        });
        let hash =
            crate::models::hex::encode(&hmac_sha256::Hash::hash(identity.to_string().as_bytes()));
        states.push(format!(
            r#""/<session-flags>/config.toml:{key}:0:0"={{trusted_hash="sha256:{hash}"}}"#
        ));
    }
    format!(
        "hooks={{{},state={{{}}}}}",
        groups.join(","),
        states.join(",")
    )
}

/// `s` as a TOML basic string.
pub(super) fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("{}u{:04X}", '\\', u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The arguments after `codex`, each quoted for one shell layer.
fn quoted(args: &[String]) -> String {
    args.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The script that reads `.claude-prompt`, deletes it, and runs `$0 "$@"` with
/// the prompt as the session's first message, behind `--`. Every argument
/// is a positional after the single-quoted body, so each is quoted once.
const PROMPT_SCRIPT: &str =
    "bash -c 'prompt=$(cat .claude-prompt) && rm -f .claude-prompt && \"$0\" \"$@\" -- \"$prompt\"'";

/// Starts the session's server and the window on it.
const SESSION_SCRIPT: &str = concat!(
    "~/",
    crate::claude_paths::claude_dir_name!(),
    "/",
    crate::claude_paths::plugin_dir_rel!(),
    "/hooks/scripts/codex-session"
);

fn session_command(codex: &str, flags: &CodexFlags, resume: &str) -> String {
    format!(
        "{SESSION_SCRIPT} {codex} {} {} {resume}{}",
        flags.server.len(),
        quoted(&flags.server),
        quoted(&flags.window)
    )
}

/// A prompt-carrying launch: `codex-session` opens the session and joins the
/// window to it.
pub(super) fn launch_command(codex: &str, flags: &CodexFlags) -> String {
    format!("{PROMPT_SCRIPT} {}", session_command(codex, flags, ""))
}

/// A resume of the worktree's identified Codex session, with the message as its
/// next input when there is one.
pub(super) fn resume_command(
    thread: &str,
    codex: &str,
    flags: &CodexFlags,
    with_message: bool,
) -> String {
    let resume = session_command(codex, flags, &format!("resume {} ", shell_quote(thread)));
    if with_message {
        format!("{PROMPT_SCRIPT} {resume}")
    } else {
        resume
    }
}

/// A saved SessionStart id and a Dispatch binding must agree. Only a
/// pre-hook worktree needs proof of uniqueness across the whole store.
pub(super) fn resume_thread(
    home: &Path,
    worktree: &str,
    bound: Option<&str>,
) -> anyhow::Result<String> {
    let mut ids = user_threads(home, Path::new(worktree)).map(|result| result.map(|(_, id)| id));
    let saved = saved_thread(worktree)?;
    if let (Some(saved), Some(bound)) = (saved.as_deref(), bound) {
        anyhow::ensure!(
            saved == bound,
            "saved Codex session conflicts with the Dispatch binding"
        );
    }
    if let Some(expected) = bound.or(saved.as_deref()) {
        // Unrelated errors cannot invalidate a positive match for an exact id.
        return ids
            .flatten()
            .find(|id| id == expected)
            .context("saved or bound Codex session not found in this worktree");
    }
    let id = ids.next().transpose()?.context(
        "no Codex session in this worktree to resume; its model may have changed harness",
    )?;
    for other in ids {
        anyhow::ensure!(
            other? == id,
            "multiple Codex sessions in this worktree and no saved session id"
        );
    }
    Ok(id)
}

fn saved_thread(worktree: &str) -> anyhow::Result<Option<String>> {
    let Some(admin) = crate::worktree_admin::worktree_admin_dir(worktree) else {
        return Ok(None);
    };
    let marker = admin.join("dispatch-codex-session");
    let saved = read_session_record(marker).context("cannot read saved Codex session id")?;
    anyhow::ensure!(
        saved.as_deref().is_none_or(valid_session_token),
        "invalid saved Codex session id"
    );
    Ok(saved)
}

/// Require one user rollout matching both the launch directory and the bound thread.
pub(crate) fn bound_thread(
    home: &Path,
    dir: &Path,
    thread: &str,
) -> anyhow::Result<(PathBuf, String)> {
    let mut matches = user_threads(home, dir)
        .flatten()
        .filter(|(_, id)| id == thread);
    let Some(found) = matches.next() else {
        anyhow::bail!("unknown Codex session binding {thread}")
    };
    if matches.next().is_some() {
        anyhow::bail!("ambiguous Codex session binding {thread}")
    }
    Ok(found)
}

fn user_threads<'a>(
    codex_home: &Path,
    dir: &'a Path,
) -> impl Iterator<Item = anyhow::Result<(PathBuf, String)>> + 'a {
    rollout_results(codex_home).filter_map(move |entry| {
        entry
            .context("incomplete Codex session search")
            .and_then(|path| {
                let id = user_thread(&path, dir)
                    .with_context(|| format!("cannot verify Codex rollout {}", path.display()))?;
                Ok(id.map(|id| (path, id)))
            })
            .transpose()
    })
}

fn user_thread(path: &Path, dir: &Path) -> anyhow::Result<Option<String>> {
    use std::io::BufRead;
    let mut first = String::new();
    std::io::BufReader::new(std::fs::File::open(path)?).read_line(&mut first)?;
    let record: serde_json::Value = serde_json::from_str(&first)?;
    anyhow::ensure!(
        record.get("type").is_none_or(|kind| kind == "session_meta"),
        "expected session metadata"
    );
    let meta = &record["payload"];
    let cwd = meta["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing cwd")?;
    let id = meta["id"]
        .as_str()
        .filter(|id| valid_session_token(id))
        .context("invalid thread id")?;
    // Reviewer and child rollouts can have exactly the user's cwd.
    let source = meta
        .get("thread_source")
        .map(|s| s.as_str().context("invalid thread source"))
        .transpose()?;
    if Path::new(cwd) != dir
        || meta.pointer("/source/subagent").is_some()
        || source.is_some_and(|s| s != "user")
    {
        return Ok(None);
    }
    Ok(Some(id.to_owned()))
}

/// Keep discovery errors for the board's Codex availability indicator.
pub(crate) fn rollout_results(codex_home: &Path) -> impl Iterator<Item = std::io::Result<PathBuf>> {
    let root = codex_home.join("sessions");
    let mut pending = vec![root.clone()];
    let mut files = Vec::new().into_iter();
    std::iter::from_fn(move || loop {
        if let Some(path) = files.next() {
            return Some(path);
        }
        let dir = pending.pop()?;
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == root && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Some(Err(e)),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    found.push(Err(e));
                    continue;
                }
            };
            let path = entry.path();
            match entry.file_type() {
                Err(e) => found.push(Err(e)),
                Ok(kind) if kind.is_dir() => pending.push(path),
                Ok(_) if is_rollout(&path) => found.push(Ok(path)),
                _ => {}
            }
        }
        files = found.into_iter();
    })
}

fn is_rollout(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rollout(home: &Path, name: &str, id: &str, cwd: &Path) {
        let dir = home.join("sessions").join("2026").join("12");
        std::fs::create_dir_all(&dir).unwrap();
        let meta = serde_json::json!({"payload": {"id": id, "cwd": cwd}});
        std::fs::write(dir.join(name), format!("{meta}\n{{}}\n")).unwrap();
    }

    // obligation: rule-success.StartOrchestratorSession
    #[test]
    fn codex_orchestrator_resume_requires_the_bound_thread_and_carries_its_prompt() {
        use crate::dispatch::{launch_orchestrator, OrchestratorLaunch};
        use crate::models::{EpicId, TmuxWindow};
        use crate::process::MockProcessRunner;
        let home = tempfile::tempdir().unwrap();
        crate::setup::codex_skills::install_fixture(home.path());
        let config = crate::dispatch::tests::claude_json_with_dispatch_entry(home.path());
        let epic = EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200001);
        let dir = crate::dispatch::orchestrator_dir(home.path(), epic);
        let window = TmuxWindow::legacy_for_orchestrator(epic);
        let launch = OrchestratorLaunch {
            session: DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
            name: "zlata",
            epic,
            window: &window,
            dir: &dir,
            prompt: "curate",
            claude_json: &config,
            resume: true,
            model: Some(TaskModel::Gpt63Astra),
        };
        let homeless = MockProcessRunner::new(vec![]);
        let why = launch_orchestrator(&launch, &homeless)
            .unwrap_err()
            .to_string();
        assert!(why.contains("no Codex home"), "{why}");
        assert!(homeless.recorded_calls().is_empty());
        let runner = MockProcessRunner::new((0..10).map(|_| MockProcessRunner::ok()).collect())
            .with_codex_home(home.path());
        let bindings = home.path().join(".local/state/dispatch/bindings");
        std::fs::create_dir_all(&bindings).unwrap();
        std::fs::write(bindings.join(launch.session.to_string()), "bound").unwrap();
        rollout(home.path(), "rollout-newer.jsonl", "newer", &dir);
        assert!(launch_orchestrator(&launch, &runner)
            .unwrap_err()
            .to_string()
            .contains("unknown Codex session"));
        assert!(runner.recorded_calls().is_empty());
        rollout(home.path(), "rollout-bound.jsonl", "bound", &dir);
        launch_orchestrator(&launch, &runner).unwrap();
        let calls = runner.flattened_calls();
        let command = calls
            .iter()
            .find(|line| line.contains("new-window"))
            .unwrap();
        assert!(
            command.contains("/codex-session codex 20 ")
                && command.contains("plugins.dispatch@dispatch-local.enabled=true")
                && command.contains(" resume bound -m gpt-6.3-astra"),
            "{command}"
        );
        assert!(
            command.contains("DISPATCH_ORCHESTRATOR=zlata")
                && command.contains("X-Caller-Session-Id")
        );
        assert!(!command.contains("--continue") && !command.contains("--mcp-config"));
        // obligation: AgentLaunchCommand.ManagedClaudeSessionsDisableAgentView
        assert!(
            !command.contains("CLAUDE_CODE_DISABLE_AGENT_VIEW"),
            "{command}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(".claude-prompt")).unwrap(),
            "curate"
        );
    }

    #[test]
    fn replacement_in_same_directory_never_receives_predecessors_message() {
        let home = tempfile::tempdir().unwrap();
        let dir = Path::new("/w/42");
        rollout(home.path(), "rollout-2026-12-14T09-00-00-a.jsonl", "a", dir);
        rollout(home.path(), "rollout-2026-12-14T11-00-00-b.jsonl", "b", dir);
        rollout(
            home.path(),
            "rollout-2026-12-14T12-00-00-c.jsonl",
            "c",
            Path::new("/w/43"),
        );
        rollout(home.path(), "notes.jsonl", "d", dir);
        let reviewer = serde_json::json!({"payload": {
            "id": "e", "cwd": dir, "thread_source": "guardian_review",
            "source": {"subagent": {"other": "guardian"}},
        }});
        std::fs::write(
            home.path()
                .join("sessions/2026/12/rollout-2026-12-14T13-00-00-e.jsonl"),
            format!("{reviewer}\n"),
        )
        .unwrap();
        assert_eq!(
            bound_thread(home.path(), dir, "a")
                .ok()
                .map(|(_, id)| id)
                .as_deref(),
            Some("a")
        );
        assert!(bound_thread(home.path(), dir, "unknown").is_err());
    }

    /// Runs `cmd` through a real shell in a directory holding the prompt file,
    /// with `codex-session` a stub that prints each argument on its own line.
    fn run_through_a_shell(cmd: impl Fn(&str) -> String) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let scripts = dir
            .path()
            .join(".claude/plugins/local/dispatch/hooks/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        crate::test_exec::write_executable(
            &scripts.join("codex-session"),
            "#!/bin/sh\nprintf '%s\\n' \"$@\"\n",
        );
        std::fs::write(dir.path().join(".claude-prompt"), "it's \"done\"\nnext").unwrap();
        let line = cmd(&crate::process::shell_quote("/co dex"));
        let out = std::process::Command::new("sh")
            .args(["-c", &line])
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !dir.path().join(".claude-prompt").exists(),
            "the prompt file is consumed"
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect()
    }

    const AWKWARD: &str = r#"projects={"/a b/it's"={trust_level="trusted"}}"#;

    fn awkward_flags() -> CodexFlags {
        CodexFlags {
            server: vec!["-c".to_string(), AWKWARD.to_string()],
            window: vec!["-m".to_string(), "it's".to_string()],
        }
    }

    #[test]
    fn a_launch_reaches_codex_with_every_flag_whole_and_the_prompt_last() {
        let argv = run_through_a_shell(|codex| launch_command(codex, &awkward_flags()));
        let want = [
            "/co dex",
            "2",
            "-c",
            AWKWARD,
            "-m",
            "it's",
            "--",
            "it's \"done\"",
            "next",
        ];
        assert_eq!(argv, want);
    }

    #[test]
    fn a_resume_with_a_message_reaches_codex_with_the_message_as_its_prompt() {
        let argv =
            run_through_a_shell(|codex| resume_command("abc-123", codex, &awkward_flags(), true));
        let want = [
            "/co dex",
            "2",
            "-c",
            AWKWARD,
            "resume",
            "abc-123",
            "-m",
            "it's",
            "--",
            "it's \"done\"",
            "next",
        ];
        assert_eq!(argv, want);
    }

    #[test]
    fn a_toml_string_escapes_quotes_and_backslashes() {
        assert_eq!(toml_string("/a b/c"), r#""/a b/c""#);
        assert_eq!(toml_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn a_toml_string_escapes_a_control_character_by_its_code() {
        let escaped = toml_string("a\nb");
        assert_eq!(escaped.len(), "\"a".len() + 6 + "b\"".len());
        assert!(escaped.contains("000A"), "{escaped}");
        assert!(!escaped.contains('\n'), "{escaped}");
    }

    #[test]
    fn codex_home_is_the_variable_else_dot_codex_under_home() {
        let home = Path::new("/home/op");
        assert_eq!(codex_home(None, home), home.join(".codex"));
        assert_eq!(codex_home(Some("  "), home), home.join(".codex"));
        assert_eq!(
            codex_home(Some("/x/codex"), home),
            PathBuf::from("/x/codex")
        );
    }

    #[test]
    fn a_session_counts_only_for_the_cwd_it_ran_in() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/12/14");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join("rollout-2026-12-14T10-00-00-x.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"x\",\"cwd\":\"/w/a\"}}\n{}\n",
        )
        .unwrap();
        std::fs::write(
            day.join("notes.jsonl"),
            "{\"payload\":{\"cwd\":\"/w/b\"}}\n",
        )
        .unwrap();

        assert!(resume_thread(home.path(), "/w/a", None).is_ok());
        assert!(resume_thread(home.path(), "/w/b", None).is_err());
        assert!(resume_thread(home.path(), "/w", None).is_err());
    }

    #[test]
    fn no_sessions_directory_holds_no_session() {
        let home = tempfile::tempdir().unwrap();
        assert!(resume_thread(home.path(), "/w/a", None).is_err());
    }
}
