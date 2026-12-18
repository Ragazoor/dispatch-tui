//! tmux composition for the board's split-pane feature: pulling an agent's
//! window into the board window as a pane ("pin"), and swapping a different
//! task's window into an already-pinned pane.
//!
//! These live here rather than in `src/runtime/split.rs` because they are domain
//! logic — multi-step sequences carrying policy, not raw tmux verbs — while the
//! runtime's job is `spawn_blocking` and message emission (the Message→Command
//! split in docs/architecture.md). And here rather than in `src/tmux.rs` because
//! the swap path calls `resync_agent_tree_pane`; putting them in `tmux.rs` would
//! invert that dependency.
//!
//! Being reachable from tests/tmux_lifecycle.rs falls out of the same placement,
//! and matters because the correctness of these sequences is entirely about
//! tmux's own pane semantics, which the mock layer cannot observe.
//!
//! See docs/specs/split-pane.allium and docs/specs/agent-tree.allium's
//! `ToggleVsSplitPaneInteraction`.

use anyhow::{Context, Result};

use crate::models::{PaneId, TmuxWindow};
use crate::process::ProcessRunner;
use crate::tmux;

use super::agents::companion_pane_ids;

/// Move `window`'s agent pane into `target_pane`'s window as a right-hand pane,
/// discarding every companion pane left behind — the agent-tree pane and any
/// editor pane opened from it.
///
/// Returns the joined pane's id (tmux preserves pane ids across a move).
pub fn join_task_window_into_pane(
    window: &TmuxWindow,
    target_pane: &PaneId,
    runner: &dyn ProcessRunner,
) -> Result<PaneId> {
    // Capture the companion panes *before* the join. `join_pane` moves only the
    // agent's own (active) pane out of the window, so anything left behind is
    // orphaned in a window nothing owns: a lone companion pane is
    // indistinguishable from "hidden" to the agent-tree toggle (see
    // docs/specs/agent-tree.allium: ToggleVsSplitPaneInteraction), and an editor
    // pane has no owner at all once the tree that opened it is gone. Checking
    // after the join would be too late to tell any of them apart.
    //
    // Plural, and not "the window's inactive pane": with an editor pane open
    // that lookup was ambiguous and drained neither.
    let companion_panes = companion_panes(window, runner)?;

    let pane_id = tmux::join_pane(window, target_pane, runner)?;
    tag_pinned_pane(&pane_id, window, runner);
    drain_pinned_from_window(window, &pane_id, companion_panes, runner);
    Ok(pane_id)
}

/// Record on the pinned pane the window it came from, so a later retire of the
/// board's window can return it. See split-pane.allium's "Home tag on the
/// pinned pane". Best-effort: an untagged pane is only not returned.
fn tag_pinned_pane(pane_id: &PaneId, window: &TmuxWindow, runner: &dyn ProcessRunner) {
    if let Err(e) = tmux::set_pane_home(pane_id, window, runner) {
        tracing::warn!(%window, %pane_id, error = %e, "failed to tag the pinned pane with its home window");
    }
}

/// Whether a pane that stopped being a pinned agent shed its home tag. The
/// move or respawn is done either way; a stale tag is for the board to show.
#[derive(Debug)]
#[must_use]
pub enum HomeTag {
    Cleared,
    Stale(anyhow::Error),
}

fn clear_home_tag(pane_id: &PaneId, runner: &dyn ProcessRunner) -> HomeTag {
    clear_tags(pane_id, &[tmux::HOME_WINDOW_OPTION], runner)
}

/// Unset `options`, the home tag among them, on a pane that stopped being a
/// pinned agent.
fn clear_tags(pane_id: &PaneId, options: &[&str], runner: &dyn ProcessRunner) -> HomeTag {
    match tmux::unset_pane_options(pane_id, options, runner) {
        Ok(()) => HomeTag::Cleared,
        Err(e) => {
            HomeTag::Stale(e.context(format!("could not clear the home tag of pane {pane_id}")))
        }
    }
}

/// The companion panes of `window`, asked before the agent pane moves.
fn companion_panes(window: &TmuxWindow, runner: &dyn ProcessRunner) -> Result<Vec<PaneId>> {
    companion_pane_ids(window, runner)
        .with_context(|| format!("could not tell which panes of {window} are dispatch's"))
}

/// Tidy up `window` after `pinned_pane`, its agent, has moved into the split
/// pane: kill the `companions` captured before the move, then tag the window as
/// awaiting `pinned_pane` if a pane dispatch did not mark still keeps it alive.
///
/// The tag is what lets the pane come back to this window later rather than
/// being refused as a duplicate (`restore_pinned_pane`). See PinTaskInSplitPane's
/// "Leftover window" guidance in docs/specs/split-pane.allium. Best-effort
/// throughout: a failure is logged, and an untagged leftover only means a later
/// exit is refused, as it was before tags existed.
fn drain_pinned_from_window(
    window: &TmuxWindow,
    pinned_pane: &PaneId,
    companions: Vec<PaneId>,
    runner: &dyn ProcessRunner,
) {
    for companion_id in companions {
        if let Err(e) = tmux::kill_pane(&companion_id, runner) {
            tracing::warn!(
                %window,
                %companion_id,
                error = %e,
                "failed to kill leftover companion pane after moving the agent pane"
            );
        }
    }

    match tmux::has_window(window, runner) {
        Ok(false) => {}
        Ok(true) => {
            if let Err(e) = tmux::set_window_awaits_pane(window, pinned_pane, runner) {
                tracing::warn!(
                    %window,
                    %pinned_pane,
                    error = %e,
                    "failed to tag the leftover window; exiting the split will refuse to restore the pane"
                );
            }
        }
        Err(e) => tracing::warn!(
            %window,
            error = %e,
            "failed to check for a leftover window after moving the agent pane"
        ),
    }
}

/// Whether the live `window` is the leftover awaiting `pane_id`.
fn awaits_pane(window: &TmuxWindow, pane_id: &PaneId, runner: &dyn ProcessRunner) -> Result<bool> {
    tmux::window_awaits_pane(window, pane_id, runner)
        .with_context(|| format!("could not tell whether {window} awaits pane {pane_id}"))
}

/// Kill the task's `window`, unless a pane dispatch did not mark keeps it alive
/// as the leftover a pin tagged (see [`tmux::AWAITS_PANE_OPTION`]). That window
/// holds the user's own pane, so it is spared and its tag cleared: the pane it
/// waited for is being respawned and will not rejoin. A window that cannot be
/// told apart from a leftover is not killed. See "Leftover window" in
/// docs/specs/split-pane.allium.
pub fn kill_task_window<'a>(
    window: impl Into<tmux::KillTarget<'a>>,
    runner: &dyn ProcessRunner,
) -> Result<()> {
    let target = window.into();
    // A verified retry has already refused any awaiting tag in the pane listing.
    if let tmux::KillTarget::Named(name) = target {
        if tmux::window_awaits_any_pane(name, runner)? {
            return tmux::clear_window_awaits_pane(name, runner);
        }
    }
    tmux::kill_window(target, runner)
}

/// [`kill_task_window`] for callers that only want the window gone when it is
/// there (worktree teardown, a half-resumed launch): an absent window is not an
/// error. Same sparing of a leftover window.
pub fn kill_task_window_if_present(window: &TmuxWindow, runner: &dyn ProcessRunner) -> Result<()> {
    if tmux::window_is_there(window, runner)? {
        kill_task_window(window, runner)
    } else {
        Ok(())
    }
}

/// A committed delete may only replace the pane still pinned for this task.
pub fn respawn_deleted_task_pane(
    pane_id: &PaneId,
    id: crate::models::TaskId,
    runner: &dyn ProcessRunner,
) -> Result<bool> {
    tmux::respawn_if_pinned(pane_id, crate::models::WindowOwner::Task(id), runner)
}

/// Respawn the pinned pane as a plain shell and forget its home window and its
/// owner: the pane keeps its options across `respawn-pane -k`. A stale
/// [`tmux::HOME_WINDOW_OPTION`] would send a later retire after a window that is
/// not its home; a stale [`tmux::AGENT_OWNER_OPTION`] would make the shell's
/// window count as the task's. The tags are cleared only once the respawn lands.
pub fn respawn_pinned_pane(pane_id: &PaneId, runner: &dyn ProcessRunner) -> Result<HomeTag> {
    tmux::respawn_pane(pane_id, runner)?;
    Ok(clear_tags(
        pane_id,
        &[tmux::HOME_WINDOW_OPTION, tmux::AGENT_OWNER_OPTION],
        runner,
    ))
}

/// Return the pinned `pane_id` to a standalone window named `window`.
///
/// Breaks the pane out into a new window when the name is free. When a window
/// already holds it, the pane rejoins that window only if it is the one the pane
/// was pinned from (tagged by `drain_pinned_from_window`); any other window under
/// the name is a duplicate and the break's refusal is returned unchanged. See
/// ExitSplitMode and RefuseExitSplitModeOntoLiveWindow in
/// docs/specs/split-pane.allium. A break-out writes `worktree` as the new
/// window's `@dispatch_dir`; a rejoined window kept its own.
pub fn restore_pinned_pane(
    pane_id: &PaneId,
    window: &TmuxWindow,
    worktree: Option<&str>,
    runner: &dyn ProcessRunner,
) -> Result<HomeTag> {
    let Err(refused) = tmux::break_pane_to_window(pane_id, window, runner) else {
        let tag = clear_home_tag(pane_id, runner);
        // break-pane -n makes a new window, and window options stay behind
        // with the old one, so the split hook's @dispatch_dir must be written
        // again (AgentWindowSplitStartsInTaskWorktree in
        // docs/specs/split-pane.allium). Best-effort: the pane is already
        // home, and a missing option only leaves later user splits uncorrected.
        if let Some(dir) = worktree {
            if let Err(e) = tmux::set_window_dispatch_dir(window, dir, runner) {
                tracing::warn!(%window, error = %e, "failed to restore @dispatch_dir after break-out");
            }
        }
        return Ok(tag);
    };
    if awaits_pane(window, pane_id, runner)? {
        tmux::rejoin_pane(pane_id, window, runner).context("rejoin pane failed")?;
        Ok(clear_home_tag(pane_id, runner))
    } else {
        Err(refused)
    }
}

/// Swap `new_window`'s agent pane into `right_pane` (the currently pinned pane),
/// then dispose of the standalone window now holding the previous occupant:
/// renamed back to the outgoing task's window when `old_task` is given, killed
/// outright when it is not. When the outgoing task's window is still alive as
/// the leftover it was pinned from, the outgoing pane rejoins it instead and the
/// incoming task's window is drained as a pin drains it. Any other live window
/// under the outgoing name refuses the swap before a pane moves.
///
/// `old_task`, when the outgoing pane belonged to a task, is `(window_name,
/// worktree_path)` — the two travel together because they name the same task
/// and are only ever known or unknown together, never independently; a tuple
/// keeps "window known, worktree unknown" unrepresentable rather than guarded
/// at runtime. The worktree half rewrites the renamed window's `@dispatch_dir`
/// (see the call site below) so the companion resync reads a value that
/// matches the window's new identity rather than the incoming task's, which is
/// what the window option still says immediately after a rename (rename-window
/// does not touch window options).
///
/// Returns the pane id of the task swapped in. A step after the `swap-pane`
/// that fails is followed by one reverse `swap-pane`, and the [`SwapFailure`]
/// says which arrangement tmux was left in.
pub fn swap_task_window_into_pane(
    new_window: &TmuxWindow,
    right_pane: &PaneId,
    old_task: Option<(&TmuxWindow, &str)>,
    runner: &dyn ProcessRunner,
) -> std::result::Result<PaneId, SwapFailure> {
    let (new_pane_id, displaced) =
        exchange_panes(new_window, right_pane, old_task, runner).map_err(SwapFailure::Unmoved)?;

    // 4. Dispose of the displaced window. The panes are exchanged now, so a
    // failure there cannot be reported as "nothing happened". Put them back if
    // tmux lets us, and otherwise report that the exchange stuck. See
    // SwapSplitPane in docs/specs/split-pane.allium.
    let Err(error) =
        dispose_of_displaced_window(new_window, &new_pane_id, right_pane, displaced, runner)
    else {
        return Ok(new_pane_id);
    };
    Err(match tmux::swap_pane(right_pane, &new_pane_id, runner) {
        Ok(()) => SwapFailure::Unmoved(error),
        Err(reverse) => {
            tracing::warn!(%new_window, error = %reverse, "failed to reverse a swap after a later step failed");
            SwapFailure::Exchanged {
                pane_id: new_pane_id,
                error: error.context(format!("the outgoing pane is left in window {new_window}")),
            }
        }
    })
}

/// What becomes of the standalone window holding the outgoing pane once the
/// panes are exchanged, decided before any pane moves.
enum Displaced<'a> {
    /// The outgoing pane goes back into `home`, the leftover it was pinned
    /// from; `companions` are the incoming window's panes to drain.
    Rejoin {
        home: &'a TmuxWindow,
        companions: Vec<PaneId>,
    },
    /// The window is renamed to the outgoing task's `name`.
    Rename {
        name: &'a TmuxWindow,
        worktree: &'a str,
    },
    /// The outgoing pane belonged to no task: the window is killed.
    Kill,
}

/// Steps 1–3 of [`swap_task_window_into_pane`]: everything up to and including
/// the `swap-pane`. An `Err` means no pane moved.
fn exchange_panes<'a>(
    new_window: &TmuxWindow,
    right_pane: &PaneId,
    old_task: Option<(&'a TmuxWindow, &'a str)>,
    runner: &dyn ProcessRunner,
) -> Result<(PaneId, Displaced<'a>)> {
    // 1. Resolve the incoming task's pane before swapping.
    let new_pane_id = tmux::pane_id_for_window(new_window, runner).context("cannot get pane ID")?;

    // 2. Decide where the outgoing pane goes before anything moves, so a
    // refusal fails the swap with nothing rearranged. A live window under the
    // outgoing name is either the leftover the pane was pinned from (rejoin it)
    // or a duplicate (refuse). See SwapSplitPane in docs/specs/split-pane.allium.
    let displaced = match old_task {
        Some((name, worktree)) => {
            let rejoin = (|| {
                let taken = tmux::has_window(name, runner)?;
                if taken && !awaits_pane(name, right_pane, runner)? {
                    return Err(tmux::duplicate_window_name_error(name));
                }
                Ok(taken)
            })()
            .context("checking the outgoing window failed")?;
            if rejoin {
                Displaced::Rejoin {
                    home: name,
                    companions: companion_panes(new_window, runner)?,
                }
            } else {
                Displaced::Rename { name, worktree }
            }
        }
        None => Displaced::Kill,
    };

    // 3. Atomically swap pane contents, addressing the source by pane id.
    //
    // Not `<window>.0`: that form is an *index*, and no pane has index 0 when the
    // user sets `pane-base-index 1` — tmux fails with "can't find pane: 0" and
    // the swap silently does nothing. A `-b` split also renumbers indices, so the
    // index of "the window's own pane" is not stable even at the default base
    // index. The pane id resolved above is exactly the pane meant here and is
    // immune to both. See learning #324 and tests/tmux_lifecycle.rs's
    // `swap_works_when_pane_base_index_is_1`.
    tmux::swap_pane(&new_pane_id, right_pane, runner).context("swap pane failed")?;
    // The incoming agent now sits in the board's window.
    tag_pinned_pane(&new_pane_id, new_window, runner);
    Ok((new_pane_id, displaced))
}

/// Step 4 of [`swap_task_window_into_pane`], run once the panes are exchanged:
/// rejoin, rename or kill the standalone window that now holds the old content.
/// An `Err` means the panes are still exchanged and the caller must settle it.
fn dispose_of_displaced_window(
    new_window: &TmuxWindow,
    new_pane_id: &PaneId,
    right_pane: &PaneId,
    displaced: Displaced<'_>,
    runner: &dyn ProcessRunner,
) -> Result<()> {
    match displaced {
        Displaced::Rejoin { home, companions } => {
            // The outgoing pane goes home, leaving the incoming task's window
            // with only what sat beside its agent: drain it as a pin would.
            tmux::rejoin_pane(right_pane, home, runner).context("rejoin pane failed")?;
            drain_pinned_from_window(new_window, new_pane_id, companions, runner);
        }
        Displaced::Rename {
            name: old_name,
            worktree: old_worktree,
        } => {
            tmux::rename_window(new_window.as_str(), old_name, runner)
                .context("rename window failed")?;
            // The renamed window's @dispatch_dir still names the incoming
            // task's worktree — a rename does not touch window options, only
            // the window's name. Rewrite it to the outgoing task's worktree
            // before resyncing, so the resync's read of @dispatch_dir (below)
            // reflects the window's new identity instead of racing whatever
            // was there before. Targeted by `old_name` (the window's new
            // name), not `new_pane_id`: swap-pane moves pane *objects* between
            // windows (`new_pane_id` now lives wherever `right_pane` used to
            // be, not in this window any more), so only the window name still
            // identifies the right target here. Best-effort like the resync
            // itself: the swap and rename have already succeeded by this
            // point, so a failure here is logged, never propagated.
            if let Err(e) = tmux::set_window_dispatch_dir(old_name, old_worktree, runner) {
                tracing::warn!(
                    window = %old_name,
                    error = %e,
                    "failed to rewrite @dispatch_dir after swap; companion may resync into the wrong worktree"
                );
            }
            // swap-pane exchanged only the agent panes — the renamed window's
            // companion pane (if any) still renders the previous occupant's
            // tree. Resync it to the task the window's new name implies.
            super::resync_agent_tree_pane(old_name, runner);
        }
        Displaced::Kill => {
            tmux::kill_window(new_window, runner).context("kill window failed")?;
        }
    }
    Ok(())
}

/// Why [`swap_task_window_into_pane`] did not finish, told apart by where it
/// left the panes, because that is what the board must record
/// (`SplitPaneSwapSettles` in docs/specs/split-pane.allium).
#[derive(Debug)]
pub enum SwapFailure {
    /// The pane still shows the outgoing occupant: the swap failed before any
    /// pane moved, or a later step failed and the panes were swapped back.
    Unmoved(anyhow::Error),
    /// A later step failed and the panes could not be swapped back, so the
    /// pane `pane_id` now shows the incoming task. `error` names the window
    /// left holding the outgoing pane.
    Exchanged {
        pane_id: PaneId,
        error: anyhow::Error,
    },
}

impl std::fmt::Display for SwapFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `{:#}` renders anyhow's full context chain, as `TeardownFailure` does.
        match self {
            SwapFailure::Unmoved(error) | SwapFailure::Exchanged { error, .. } => {
                write!(f, "{error:#}")
            }
        }
    }
}
