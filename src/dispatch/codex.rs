//! Launching a task's agent on Codex CLI (`dispatch.allium: CodexAgentLaunch`,
//! `CodexApprovalLevel`, `ResumeNeedsASessionOfTheModelsHarness`).

use std::path::{Path, PathBuf};

use crate::models::{TaskId, TaskModel};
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

/// `CodexApprovalLevel`: the one place a Codex agent's approval and sandbox
/// level is set.
const APPROVAL_LEVEL: &[&str] = &[
    "--approve-for-me",
    "-c",
    "sandbox_workspace_write.network_access=true",
];

/// The flags of a Codex agent's `codex` command line, each one argument.
///
/// Codex splits a `-c` key on every '.', so a path or a url only ever sits
/// in the TOML value.
pub(super) fn codex_flags(
    task_id: TaskId,
    model: TaskModel,
    repo_path: &str,
    runner: &dyn ProcessRunner,
) -> Vec<String> {
    let mut flags = vec!["-m".to_string(), model.as_str().to_string()];
    flags.extend(APPROVAL_LEVEL.iter().map(|f| f.to_string()));
    flags.push("-c".to_string());
    flags.push(format!(
        "projects={{{}={{trust_level=\"trusted\"}}}}",
        toml_string(repo_path)
    ));
    if let Some(url) = dispatch_mcp_url(runner) {
        flags.push("-c".to_string());
        flags.push(format!("mcp_servers.dispatch.url={}", toml_string(&url)));
        flags.push("-c".to_string());
        flags.push(format!(
            "mcp_servers.dispatch.http_headers={{{}={}}}",
            toml_string(crate::mcp::identity::HEADER_TASK_ID),
            toml_string(&task_id.to_string())
        ));
    }
    flags
}

/// The url of the operator's dispatch MCP entry, or `None` with a warning
/// when it cannot be read: the agent then starts without the dispatch tools,
/// as a Claude agent starts without its caller identity.
fn dispatch_mcp_url(runner: &dyn ProcessRunner) -> Option<String> {
    let claude_json = runner.claude_json_path()?;
    match crate::setup::dispatch_entry_url(&claude_json) {
        Ok(Some(url)) => Some(url),
        Ok(None) => {
            tracing::warn!(
                claude_json = %claude_json.display(),
                "no dispatch MCP entry to read a url from; the Codex agent starts without the dispatch tools"
            );
            None
        }
        Err(error) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                "cannot read the dispatch MCP entry; the Codex agent starts without the dispatch tools"
            );
            None
        }
    }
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

/// A prompt-carrying launch: `codex <flags> -- "$prompt"`.
pub(super) fn launch_command(codex: &str, flags: &[String]) -> String {
    format!("{PROMPT_SCRIPT} {codex} {}", quoted(flags))
}

/// A resume of the worktree's newest Codex session, with the message as its
/// next input when there is one.
pub(super) fn resume_command(codex: &str, flags: &[String], with_message: bool) -> String {
    let resume = format!("{codex} resume --last {}", quoted(flags));
    if with_message {
        format!("{PROMPT_SCRIPT} {resume}")
    } else {
        resume
    }
}

/// Whether Codex keeps a session that ran in `dir`: a `rollout-*.jsonl`
/// under `<codex_home>/sessions` whose first line, the session's meta,
/// records `dir` as its cwd. That is the session `codex resume --last`
/// continues there.
pub(super) fn holds_a_session(codex_home: &Path, dir: &Path) -> bool {
    let mut pending = vec![codex_home.join("sessions")];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(path);
            } else if is_rollout(&path) && session_cwd(&path).as_deref() == Some(dir) {
                return true;
            }
        }
    }
    false
}

/// The id of the newest Codex session that ran in `dir`: the rollout with the
/// latest file name (Codex names them `rollout-<start time>-<id>.jsonl`) among
/// those whose first line records `dir` as its cwd. `codex queue` takes it
/// as `--thread` (`mcp-task-tools.allium:
/// MessageReachesACodexSessionThroughItsQueue`).
pub(crate) fn newest_thread(codex_home: &Path, dir: &Path) -> Option<String> {
    let mut newest: Option<(std::ffi::OsString, String)> = None;
    let mut pending = vec![codex_home.join("sessions")];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(path);
                continue;
            }
            if !is_rollout(&path) {
                continue;
            }
            let Some(meta) = session_meta(&path) else {
                continue;
            };
            if meta.get("cwd").and_then(|c| c.as_str()).map(Path::new) != Some(dir) {
                continue;
            }
            // Codex's approval reviewer writes its own rollouts in the same
            // cwd; only the session the operator's window runs takes messages.
            if meta.get("thread_source").is_some_and(|s| s != "user") {
                continue;
            }
            let Some(id) = meta.get("id").and_then(|i| i.as_str()) else {
                continue;
            };
            let name = entry.file_name();
            if newest.as_ref().is_none_or(|(n, _)| name > *n) {
                newest = Some((name, id.to_string()));
            }
        }
    }
    newest.map(|(_, id)| id)
}

fn is_rollout(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
}

/// The cwd a rollout file's first line records, if it can be read.
fn session_cwd(path: &Path) -> Option<PathBuf> {
    session_meta(path)?.get("cwd")?.as_str().map(PathBuf::from)
}

/// The session meta (`payload`) of a rollout file's first line, if it can be
/// read.
fn session_meta(path: &Path) -> Option<serde_json::Value> {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else {
        return None;
    };
    let mut first = String::new();
    if std::io::BufReader::new(file).read_line(&mut first).is_err() {
        return None;
    }
    let Ok(mut meta) = serde_json::from_str::<serde_json::Value>(&first) else {
        return None;
    };
    Some(meta.get_mut("payload")?.take())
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

    /// `MessageReachesACodexSessionThroughItsQueue`: the thread is the newest
    /// rollout whose first line records the worktree as its cwd.
    #[test]
    fn newest_thread_is_the_latest_rollout_in_the_worktree() {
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
        assert_eq!(newest_thread(home.path(), dir).as_deref(), Some("b"));
        assert_eq!(newest_thread(home.path(), Path::new("/w/44")), None);
    }

    /// Runs `cmd` through a real shell in a directory holding the prompt file,
    /// with `codex` a stub that prints each argument on its own line.
    fn run_through_a_shell(cmd: impl Fn(&str) -> String) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let codex = dir.path().join("co dex");
        crate::test_exec::write_executable(&codex, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
        std::fs::write(dir.path().join(".claude-prompt"), "it's \"done\"\nnext").unwrap();
        let line = cmd(&crate::process::shell_quote(&codex.to_string_lossy()));
        let out = std::process::Command::new("sh")
            .args(["-c", &line])
            .current_dir(dir.path())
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

    fn awkward_flags() -> Vec<String> {
        vec![
            "-c".to_string(),
            r#"projects={"/a b/it's"={trust_level="trusted"}}"#.to_string(),
        ]
    }

    #[test]
    fn a_launch_reaches_codex_with_every_flag_whole_and_the_prompt_last() {
        let argv = run_through_a_shell(|codex| launch_command(codex, &awkward_flags()));
        let mut want = awkward_flags();
        want.extend([
            "--".to_string(),
            "it's \"done\"".to_string(),
            "next".to_string(),
        ]);
        assert_eq!(argv, want);
    }

    #[test]
    fn a_resume_with_a_message_reaches_codex_with_the_message_as_its_prompt() {
        let argv = run_through_a_shell(|codex| resume_command(codex, &awkward_flags(), true));
        let mut want = vec!["resume".to_string(), "--last".to_string()];
        want.extend(awkward_flags());
        want.extend([
            "--".to_string(),
            "it's \"done\"".to_string(),
            "next".to_string(),
        ]);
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
            "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w/a\"}}\n{}\n",
        )
        .unwrap();
        std::fs::write(
            day.join("notes.jsonl"),
            "{\"payload\":{\"cwd\":\"/w/b\"}}\n",
        )
        .unwrap();

        assert!(holds_a_session(home.path(), Path::new("/w/a")));
        assert!(!holds_a_session(home.path(), Path::new("/w/b")));
        assert!(!holds_a_session(home.path(), Path::new("/w")));
    }

    #[test]
    fn no_sessions_directory_holds_no_session() {
        let home = tempfile::tempdir().unwrap();
        assert!(!holds_a_session(home.path(), Path::new("/w/a")));
    }
}
