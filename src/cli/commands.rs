//! The bodies of the `dispatch` subcommands that read or write shared rows:
//! `repo`, `prune-repo-paths` and `plan`.
//!
//! Here rather than in `src/main.rs` so they can be run against a handle the
//! caller supplies. The binary hands them a store-backed one
//! (`store_connection::open_cli_store`); the tests hand them an in-memory store (`Store::open_in_memory`). Output goes to the
//! writers passed in, which the binary points at stdout and stderr.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;

use crate::models::{expand_tilde, TaskId, WrapUpMode};
use crate::store::{RepoConfigRead, RepoConfigStore, SettingsStore, Store};

/// `dispatch repo set-verify <path> <command>`.
pub async fn set_verify(
    database: &Store,
    home: Option<&str>,
    path: &str,
    command: &str,
    out: &mut dyn Write,
) -> Result<()> {
    let path = expand_tilde(path, home).map_err(anyhow::Error::msg)?;
    // Checked before any write: the module refuses these too, but by then the
    // path row below would already exist.
    if command.contains('\n') || command.contains('\r') {
        anyhow::bail!("verify command must be a single line; chain steps with && or ;");
    }
    if command.trim().is_empty() {
        anyhow::bail!("verify command is empty; use `repo clear-verify` to remove it");
    }
    save_if_unsaved(database, &path).await?;
    database.set_verify_command(&path, Some(command)).await?;
    writeln!(out, "verify_command set for {path}")?;
    Ok(())
}

async fn is_saved(database: &Store, path: &str) -> bool {
    database.list_repo_paths().await.iter().any(|p| p == path)
}

/// Saves `path` when it has no row (`cli.allium`: `SetVerifyCommandViaCli`):
/// the store's repository settings act through a row of the path.
async fn save_if_unsaved(database: &Store, path: &str) -> Result<()> {
    if !is_saved(database, path).await {
        database.save_repo_path(path).await?;
    }
    Ok(())
}

/// `cli.allium`: `ClearVerifyRefusesAnUnsavedPath`.
async fn require_saved(database: &Store, path: &str) -> Result<()> {
    if !is_saved(database, path).await {
        anyhow::bail!("no repo path {path}");
    }
    Ok(())
}

/// `dispatch repo set-wrap-up <path> <mode>` (`cli.allium`: `SetWrapUpDefaultViaCli`).
pub async fn set_wrap_up(
    database: &Store,
    home: Option<&str>,
    path: &str,
    mode: WrapUpMode,
    out: &mut dyn Write,
) -> Result<()> {
    let path = expand_tilde(path, home).map_err(anyhow::Error::msg)?;
    save_if_unsaved(database, &path).await?;
    database.set_default_wrap_up_mode(&path, Some(mode)).await?;
    writeln!(out, "default wrap-up mode {mode} set for {path}")?;
    Ok(())
}

/// `dispatch repo clear-wrap-up <path>` (`cli.allium`: `ClearWrapUpDefaultViaCli`).
pub async fn clear_wrap_up(
    database: &Store,
    home: Option<&str>,
    path: &str,
    out: &mut dyn Write,
) -> Result<()> {
    let path = expand_tilde(path, home).map_err(anyhow::Error::msg)?;
    require_saved(database, &path).await?;
    database.set_default_wrap_up_mode(&path, None).await?;
    writeln!(out, "default wrap-up mode cleared for {path}")?;
    Ok(())
}

/// `dispatch repo clear-verify <path>`. An unsaved path is refused
/// (`cli.allium`: `ClearVerifyRefusesAnUnsavedPath`).
pub async fn clear_verify(
    database: &Store,
    home: Option<&str>,
    path: &str,
    out: &mut dyn Write,
) -> Result<()> {
    let path = expand_tilde(path, home).map_err(anyhow::Error::msg)?;
    require_saved(database, &path).await?;
    database.set_verify_command(&path, None).await?;
    writeln!(out, "verify_command cleared for {path}")?;
    Ok(())
}

/// `dispatch learning-reflection <on|off>` (`cli.allium`: `SetLearningReflectionViaCli`).
pub async fn set_learning_reflection(
    database: &Store,
    enabled: bool,
    out: &mut dyn Write,
) -> Result<()> {
    database
        .set_setting_bool(crate::models::LEARNING_REFLECTION_KEY, enabled)
        .await?;
    writeln!(
        out,
        "learning reflection {}",
        if enabled { "on" } else { "off" }
    )?;
    Ok(())
}

/// `dispatch repo list`.
pub async fn list_repos(database: &Store, out: &mut dyn Write) -> Result<()> {
    let paths = database.list_repo_paths().await;
    if paths.is_empty() {
        writeln!(out, "No repo paths configured.")?;
        return Ok(());
    }
    let wrap_up_defaults = database.list_repo_wrap_up_defaults().await;
    for p in paths {
        let mut line = p.clone();
        match database.get_verify_command(&p).await {
            Ok(Some(cmd)) => line.push_str(&format!("\tverify: {cmd}")),
            Ok(None) => {}
            Err(e) => line.push_str(&format!("\tverify: {e:#}")),
        }
        if let Some(mode) = wrap_up_defaults.get(&p) {
            line.push_str(&format!("\twrap-up: {mode}"));
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// Whether `path` is on this machine's disk. `Err` when the filesystem cannot
/// say (a permission error, a detached disk): that is not "missing", and the
/// row stays.
fn path_on_disk(path: &str) -> std::io::Result<bool> {
    Path::new(path).try_exists()
}

/// `dispatch prune-repo-paths` — forget every saved repo path that no longer
/// exists on this disk, whatever host its row names. `kept` counts the paths
/// still saved afterwards, each once (`cli.allium`: `PruneRepoPathsViaCli`).
pub async fn prune_repo_paths(database: &Store, out: &mut dyn Write) -> Result<()> {
    let paths = database.list_repo_paths().await;
    let mut removed = 0;
    for p in &paths {
        if matches!(path_on_disk(p), Ok(false)) {
            database.delete_repo_path(p).await?;
            writeln!(out, "removed: {p}")?;
            removed += 1;
        }
    }
    writeln!(
        out,
        "{removed} path(s) removed, {} kept.",
        paths.len() - removed
    )?;
    Ok(())
}

/// `dispatch plan <id> <path>` — attach an existing plan file to a task.
///
/// The file is checked before `database` is asked anything, so a mistyped
/// path fails without a store round trip; the caller opens the store only
/// once [`resolve_plan_path`] has answered.
pub async fn attach_plan(
    database: Arc<Store>,
    home: Option<String>,
    id: TaskId,
    plan_path: &str,
    out: &mut dyn Write,
) -> Result<()> {
    let svc = crate::service::TaskService::new_with_real_runner(database, home);
    match svc.attach_plan(id, plan_path).await {
        Ok(()) => writeln!(out, "Plan attached to task #{id}: {plan_path}")?,
        Err(crate::service::ServiceError::NotFound(_)) => {
            anyhow::bail!("Task {id} not found");
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// The canonical path of an existing plan file, or why there is none.
pub fn resolve_plan_path(path: &Path) -> Result<String> {
    if !path.exists() {
        anyhow::bail!("Plan file not found: {}", path.display());
    }
    let plan_path = std::fs::canonicalize(path)
        .map_err(|e| anyhow::anyhow!("Failed to resolve plan path {}: {}", path.display(), e))?;
    Ok(plan_path.to_string_lossy().into_owned())
}
