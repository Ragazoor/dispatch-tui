//! The one-way channel between the agent-tree companion pane and the diff pane
//! beneath it: which files' diffs the user has opened.
//!
//! The two are separate processes in separate tmux panes, so the set has to
//! reach the second one somehow. It goes in a file in the worktree's git
//! administrative directory — see [`crate::worktree_admin`] for why there, and
//! `OpenSetIsNotWorktreeState` in `docs/specs/agent-tree.allium` for what that
//! placement guarantees the user.
//!
//! **The tree writes, the diff pane reads, and never the other way round.**
//! That is what keeps the tree the single place a toggle is decided even though
//! two processes can see the file, and it is what makes the tree's row markers
//! unable to disagree with the pane below them (`NodeDiffOpenMatchesOpenSet`).
//!
//! Nothing here is durable state. The tree empties the set when it exits, so a
//! file left behind by a killed renderer describes nothing. A missing file is
//! "nothing open"; a file that does not parse is an error the diff pane shows
//! (`RefreshAgentTreeDiff`), never read as something the user did not open.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::agent_tree::changes::ChangeSource;
use crate::worktree_admin::worktree_admin_dir;

/// Basename of the open-set file inside the worktree's git admin directory.
const OPEN_SET_FILE: &str = "dispatch-agent-tree.json";

/// Basename of the selected-source file, beside the open set.
const SELECTED_SOURCE_FILE: &str = "dispatch-agent-tree-source.json";

/// Where this worktree's open set lives, or `None` when the path is not a
/// linked worktree and so has no admin directory to put it in.
fn open_set_path(worktree_path: &str) -> Option<PathBuf> {
    Some(worktree_admin_dir(worktree_path)?.join(OPEN_SET_FILE))
}

/// Where this worktree's selected source lives: beside the open set, in the
/// same admin directory and for the same reason.
fn selected_source_path(worktree_path: &str) -> Option<PathBuf> {
    Some(worktree_admin_dir(worktree_path)?.join(SELECTED_SOURCE_FILE))
}

/// Replace the recorded open set.
///
/// Takes a slice and writes it as a JSON array, in the order given. The tree
/// holds at most one open path (it is a `BTreeSet`, one file at a time), so the
/// slice has no order to carry; the array form stays so the file format does
/// not change.
///
/// Written to a sibling temporary file and renamed into place, because the diff
/// pane reads this on its own timer and the two are not synchronised. A rename
/// is atomic within a directory on every platform this runs on, so a reader
/// either sees the whole previous set or the whole new one — never half a file,
/// which would decode as "nothing is open" and blank the pane for a tick.
pub fn write_open_set(worktree_path: &str, paths: &[PathBuf]) -> Result<()> {
    let path = open_set_path(worktree_path)
        .with_context(|| format!("{worktree_path} is not a linked worktree"))?;

    let encoded: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let body = serde_json::to_vec(&encoded).context("could not encode the open set")?;

    write_atomic(&path, &body)
}

/// Replace `path` with `body` through [`crate::atomic_write`], so a reader on
/// another timer never sees half a file and two writers never share a
/// temporary file.
fn write_atomic(path: &Path, body: &[u8]) -> Result<()> {
    crate::atomic_write::write_bytes(
        path,
        crate::atomic_write::Mode::KeepOr { default: 0o644 },
        body,
    )
}

/// The recorded file's bytes, or `None` when there is none to read: the
/// worktree is not linked, or the tree has not written it yet.
fn read_recorded(path: Option<PathBuf>) -> Result<Option<(PathBuf, Vec<u8>)>> {
    let Some(path) = path else {
        return Ok(None);
    };
    match std::fs::read(&path) {
        Ok(body) => Ok(Some((path, body))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Read the recorded open set, in the order written; empty when nothing is
/// recorded. A file that does not parse, or names a path outside the worktree
/// or twice, is an error.
pub fn read_open_set(worktree_path: &str) -> Result<Vec<PathBuf>> {
    let Some((path, body)) = read_recorded(open_set_path(worktree_path))? else {
        return Ok(Vec::new());
    };
    let paths = serde_json::from_slice::<Vec<String>>(&body)
        .with_context(|| format!("the agent tree's open set {} is unreadable", path.display()))?;
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .map(|p| {
            let p = PathBuf::from(p);
            if crate::agent_tree::model::relative_components(&p).is_none() {
                anyhow::bail!(
                    "the agent tree's open set names {}, outside the worktree",
                    p.display()
                );
            }
            if !seen.insert(p.clone()) {
                anyhow::bail!("the agent tree's open set names {} twice", p.display());
            }
            Ok(p)
        })
        .collect()
}

/// Forget everything, leaving the file behind as an empty set.
///
/// Called when the tree exits, so a diff pane that outlives it by a moment sees
/// an honest answer rather than a stale one. A worktree with no admin directory
/// has nothing to clear and reports success.
pub fn clear_open_set(worktree_path: &str) -> Result<()> {
    if open_set_path(worktree_path).is_none() {
        return Ok(());
    }
    write_open_set(worktree_path, &[])
}

/// Record which source the tree is showing, resolved to the commit it compares
/// against, where the diff pane can read it (docs/specs/agent-tree.allium:
/// `AgentTreeSourceIsOneSelection`, `OpenSetIsNotWorktreeState`). Written by
/// the tree only, like the open set.
pub fn write_selected_source(worktree_path: &str, source: &ChangeSource) -> Result<()> {
    let path = selected_source_path(worktree_path)
        .with_context(|| format!("{worktree_path} is not a linked worktree"))?;

    let body = serde_json::to_vec(source).context("could not encode the selected source")?;

    // Temp file and rename, for the reason `write_open_set` gives: the diff
    // pane reads this on its own timer.
    write_atomic(&path, &body)
}

/// Read the selected source: the whole branch with no fork point yet when
/// nothing is recorded. A file that does not parse, or a commit or fork point
/// that is not a hex object id, is an error: the id reaches git's argument
/// list, so a leading `-` most of all is never handed on.
pub fn read_selected_source(worktree_path: &str) -> Result<ChangeSource> {
    let Some((path, body)) = read_recorded(selected_source_path(worktree_path))? else {
        return Ok(ChangeSource::Branch { fork_point: None });
    };
    let source = serde_json::from_slice::<ChangeSource>(&body).with_context(|| {
        format!(
            "the agent tree's selected source {} is unreadable",
            path.display()
        )
    })?;
    let id = match &source {
        ChangeSource::Branch { fork_point } => fork_point.as_deref(),
        ChangeSource::Unstaged => None,
        ChangeSource::Commit { id } => Some(id.as_str()),
    };
    match id {
        Some(id) if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) => {
            anyhow::bail!("the agent tree's selected source {id:?} is not a commit id")
        }
        _ => Ok(source),
    }
}

#[cfg(test)]
mod tests;
