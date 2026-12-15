//! Where an agent's per-task MCP configuration is put, and how a launch names
//! it (`AgentCarriesItsOwnCallerIdentity`, docs/specs/dispatch.allium).
//!
//! A configured launch must override the standalone user entry. The
//! worktree admin directory keeps that configuration outside git status.

use anyhow::Context;
use std::path::PathBuf;

use crate::models::DispatchSessionId;
use crate::process::ProcessRunner;
use crate::worktree_admin::worktree_admin_dir;

/// Basename of the per-task config inside the worktree's git admin directory.
const CONFIG_FILE: &str = "dispatch-mcp.json";

/// Write the per-task MCP config for an agent about to be launched in
/// `worktree_path`, returning the path a launch command should name.
///
/// Only an isolated runner with no configured MCP location skips this.
pub(super) fn write_agent_mcp_config(
    runner: &dyn ProcessRunner,
    worktree_path: &str,
    session_id: DispatchSessionId,
) -> anyhow::Result<Option<PathBuf>> {
    let Some(claude_json) = runner.claude_json_path() else {
        return Ok(None);
    };
    let admin_dir = worktree_admin_dir(worktree_path)
        .context("cannot locate worktree admin directory for the session's MCP config")?;
    let config = crate::setup::dispatch_entry_identifying(&claude_json, session_id)?
        .context("missing dispatch MCP entry for the session")?;
    write_mcp_config_at(&admin_dir, &config).map(Some)
}

/// Write a session's caller-identity MCP config into `dir`, returning its
/// path.
pub(super) fn write_mcp_config_at(
    dir: &std::path::Path,
    config: &serde_json::Value,
) -> anyhow::Result<PathBuf> {
    let path = dir.join(CONFIG_FILE);
    crate::setup::write_json_file(&path, config).map_err(|error| {
        anyhow::anyhow!(
            "failed to write the caller-identity MCP config {}: {error:#}",
            path.display()
        )
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::tests::claude_json_with_dispatch_entry;
    use crate::process::MockProcessRunner;
    use crate::worktree_admin::tests::make_linked_worktree;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn the_config_is_written_into_the_worktrees_git_admin_dir() {
        let dir = tempfile::tempdir().unwrap();
        let (worktree, admin) = make_linked_worktree(dir.path(), "42-fix-bug");
        let mock = MockProcessRunner::new(vec![])
            .with_claude_json(claude_json_with_dispatch_entry(dir.path()));

        let path = write_agent_mcp_config(
            &mock,
            &worktree,
            DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        )
        .unwrap()
        .unwrap();

        assert_eq!(path, admin.join("dispatch-mcp.json"));
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written["mcpServers"]["dispatch"]["headers"]["X-Caller-Session-Id"],
            "0194ed5b-f38a-71a7-93fe-7d246f201bae"
        );
    }

    #[test]
    fn the_config_never_lands_inside_the_worktree_itself() {
        // Anything written in the worktree shows up in `git status`, where an
        // agent running `git add -A` can commit it into the user's repo.
        let dir = tempfile::tempdir().unwrap();
        let (worktree, _admin) = make_linked_worktree(dir.path(), "42-fix-bug");
        let mock = MockProcessRunner::new(vec![])
            .with_claude_json(claude_json_with_dispatch_entry(dir.path()));

        write_agent_mcp_config(
            &mock,
            &worktree,
            DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        )
        .unwrap();

        assert!(!Path::new(&worktree).join("dispatch-mcp.json").exists());
    }

    #[test]
    fn no_claude_json_means_no_config() {
        let dir = tempfile::tempdir().unwrap();
        let (worktree, _admin) = make_linked_worktree(dir.path(), "42-fix-bug");
        assert!(write_agent_mcp_config(
            &MockProcessRunner::new(vec![]),
            &worktree,
            DispatchSessionId(1)
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn missing_dispatch_entry_refuses_the_launch() {
        let dir = tempfile::tempdir().unwrap();
        let (worktree, _admin) = make_linked_worktree(dir.path(), "42-fix-bug");
        let claude_json = dir.path().join("claude.json");
        std::fs::write(&claude_json, r#"{"mcpServers":{"other":{}}}"#).unwrap();
        let mock = MockProcessRunner::new(vec![]).with_claude_json(claude_json);
        assert!(write_agent_mcp_config(&mock, &worktree, DispatchSessionId(1)).is_err());
    }

    #[test]
    fn missing_admin_dir_refuses_the_launch() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let mock = MockProcessRunner::new(vec![])
            .with_claude_json(claude_json_with_dispatch_entry(dir.path()));
        assert!(
            write_agent_mcp_config(&mock, plain.to_str().unwrap(), DispatchSessionId(1)).is_err(),
            "no path is better than a path that does not exist"
        );
    }

    #[test]
    fn a_config_path_is_returned_raw_even_with_a_space() {
        let dir = tempfile::tempdir().unwrap();
        let spaced = dir.path().join("a b");
        std::fs::create_dir_all(&spaced).unwrap();
        let (worktree, admin) = make_linked_worktree(&spaced, "42-fix-bug");
        let mock = MockProcessRunner::new(vec![])
            .with_claude_json(claude_json_with_dispatch_entry(dir.path()));

        assert_eq!(
            write_agent_mcp_config(&mock, &worktree, DispatchSessionId(1)).unwrap(),
            Some(admin.join("dispatch-mcp.json"))
        );
    }
}
