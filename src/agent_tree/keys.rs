//! Key handling for the agent-tree pane: the keybinding table resolved
//! against the focused section, tree motions and toggles, and the jump to an
//! agent's window. See `docs/specs/keybindings.allium` for the table and the
//! `AgentTreeCompanionPane` surface for what each key does.

use crossterm::event::KeyEvent;

use crate::agent_tree::model::{TreeNode, TreeNodeKind};
use crate::agent_tree::state::{Focus, Notice, RenderState};
use crate::list_cursor::ListCursor;
use crate::models::TmuxWindow;

/// What the event loop should do after `handle_key` has processed a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    /// Stay in the loop and redraw.
    Continue,
    /// Leave the loop, which exits the process and so closes the tmux pane.
    Exit,
    /// The set of open diffs moved. The loop reconciles the diff pane with it —
    /// splitting one when the set became non-empty and no pane exists, killing
    /// it when the set emptied. `handle_key` stays pure: every tmux call
    /// belongs to the loop.
    DiffSetChanged,
    /// Space or Enter on another agent's row: select its window. Kept out of
    /// `handle_key` for the same reason as `DiffSetChanged` — tmux belongs to
    /// the loop.
    JumpTo(TmuxWindow),
    /// Space or Enter on a detached agent's row: ask the board to resume it
    /// (`ResumeDetachedAgentFromThePane`). The loop sends the request; the
    /// board's answer comes back to it.
    Resume(crate::models::TaskId),
    /// Space or Enter in the commits section selected a different source
    /// (`SelectAgentTreeSource`). The loop drops the old source's tree,
    /// publishes the selection and re-queries — see [`crate::agent_tree::run::adopt_selected_source`].
    SourceChanged,
    /// `v` on a file: show it in the user's editor in the lower pane
    /// (`OpenAgentTreeFileInEditor`). The path is relative to the worktree.
    OpenInEditor(std::path::PathBuf),
    /// Enter in an orchestrator's Decisions view: send the operator's answer
    /// to the board (`epic-pane.allium: SendAnswer`). The loop sends it; the
    /// board's reply comes back to it.
    AnswerItem(crate::hooks::wire::EpicPaneAnswerRequest),
}

/// The node the widget's current selection names, if any. A selection path is
/// exactly a node's chain of `name`s below the root — which for a chain-merged
/// directory is a whole route, not one segment (see `build_tree_items` and
/// `sync_expansion_at`) — so resolving it is `TreeNode::node_at`.
///
/// Fails closed, and this is the one place that rule is stated — every key that
/// acts on the selection goes through here: `None` for an empty selection —
/// which `node_at` would otherwise resolve to the root, itself a directory —
/// and `None` for a path that resolves to nothing, i.e. a stale selection left
/// over from before a rebuild.
fn selected_node<'a>(root: &'a TreeNode, selected: &[String]) -> Option<&'a TreeNode> {
    if selected.is_empty() {
        return None;
    }
    root.node_at(selected)
}

/// Apply one key press to the view state — see `docs/specs/agent-tree.allium`'s
/// `AgentTreeCompanionPane` surface for the bindings. One-step cursor and
/// expansion keys each have a vim motion and an arrow key bound to the same
/// action; the four jump motions (`gg`, `G`, `Ctrl-D`, `Ctrl-U`) are vim-only.
///
/// Space and Enter dispatch on the selected node's kind — a directory toggles, a
/// file opens — and expand is directory-only, which is why `root` is a
/// parameter: `tui_tree_widget`'s `open()` has no leaf guard, so without the tree
/// to consult, `l` on a *file* would record a phantom open that the next `h`
/// silently consumes instead of stepping out to the parent (#3834). Collapse
/// needs no guard — on a file it always falls through to stepping out.
///
/// Pure with respect to everything but `state`, so the loop's key handling is
/// testable without a terminal, an event source, or a tmux server.
///
/// Wraps [`dispatch_key`] to record what the press did to the widget's
/// expansion state, which is what lets a manual collapse outlive a row being
/// renamed — see [`RenderState::user_collapsed`]. Every key goes through the
/// recording, including the ones that cannot move expansion: enumerating the
/// exceptions would be one more list to keep in step with the match below.
pub fn handle_key(state: &mut RenderState, root: &TreeNode, key: KeyEvent) -> KeyAction {
    let opened_before = state.tree_state.opened().clone();
    let action = dispatch_key(state, root, key);
    state.absorb_manual_expansion(&opened_before);
    action
}

/// Whether one [`crate::keybindings::KeyContext`] holds for the tree pane's
/// selection. Only the file-tree contexts exist here; a stale or empty
/// selection satisfies neither.
fn tree_context_holds(
    state: &RenderState,
    root: &TreeNode,
    context: crate::keybindings::KeyContext,
) -> bool {
    use crate::keybindings::KeyContext as C;
    let kind = selected_node(root, state.tree_state.selected()).map(|n| n.kind);
    match context {
        C::OnDirectory => kind == Some(TreeNodeKind::Directory),
        C::OnFile => kind == Some(TreeNodeKind::File),
        _ => false,
    }
}

fn dispatch_key(state: &mut RenderState, root: &TreeNode, key: KeyEvent) -> KeyAction {
    use crate::keybindings::{lookup, KeyNamespace};
    // Any key acknowledges a notice — docs/specs/agent-tree.allium's
    // ClearAgentTreeErrorNotice. Cleared before dispatching, so a key that sets
    // a fresh one wins.
    state.notice = None;

    // The table decides which action this press runs: the pane-wide keys are
    // rows in all three sections (AgentKeysFollowFocus), the cursor keys rows of
    // the focused one. A press with no row does nothing.
    let ns = match state.focus {
        Focus::Tree => KeyNamespace::AgentTreeTree,
        Focus::Commits => KeyNamespace::AgentTreeCommits,
        Focus::Agents => KeyNamespace::AgentTreeAgents,
        Focus::Epic => KeyNamespace::AgentTreeEpic,
        Focus::Decisions if state.decisions.writing() => KeyNamespace::AgentTreeAnswer,
        Focus::Decisions => KeyNamespace::AgentTreeDecisions,
        Focus::Board => KeyNamespace::AgentTreeBoard,
    };

    // A chord (`gg`): its first half is pending input, not a lookup, and only
    // the completed chord is looked up. See AgentTreeGgChordNeverExpires in
    // docs/specs/agent-tree.allium — there is no deadline, so the only thing
    // that can end a pending chord is the next key, whenever it comes.
    let table = state.key_table;
    let Some((name, label)) =
        crate::keybindings::resolve_chord(&mut state.pending_chord, table, ns, key)
    else {
        return KeyAction::Continue;
    };

    let Some(row) = lookup(table, ns, &name, |c| tree_context_holds(state, root, c)) else {
        // TypeIntoTheAnswer: typing is not an action, so nothing is recorded.
        if ns == KeyNamespace::AgentTreeAnswer && !crate::keybindings::key_has_ctrl_or_alt(key) {
            if let crossterm::event::KeyCode::Char(c) = key.code {
                state.decisions.type_char(c);
            }
        }
        return KeyAction::Continue;
    };
    let action = row.action;
    match run_tree_action(state, root, ns, action) {
        Some(result) => {
            if row.records_usage {
                state
                    .usage
                    .push(crate::models::UsageEvent::pane_key(action, &label));
            }
            result
        }
        None => KeyAction::Continue,
    }
}

/// Run one resolved action. `None` means the action had no effect (nothing to
/// jump to, or an unknown id), so the press records no usage event.
fn run_tree_action(
    state: &mut RenderState,
    root: &TreeNode,
    ns: crate::keybindings::KeyNamespace,
    action: &str,
) -> Option<KeyAction> {
    let half_page = state.half_page();
    let item_before = state.decisions.selected().map(|item| item.id);
    let result = match action {
        "exit_pane" => KeyAction::Exit,
        "toggle_focus" => {
            // SwitchAgentTreeView: `s` flips between a task pane's two views.
            // SwitchEpicPaneView: an orchestrator's pane cycles Agents, Epic,
            // Decisions. SwitchBoardPaneView: the board orchestrator's pane,
            // whose browse view is its Agents view, flips between two.
            state.focus = match state.focus {
                Focus::Agents => state.browse_focus,
                Focus::Epic | Focus::Board => Focus::Decisions,
                Focus::Decisions if state.browse_focus == Focus::Board => Focus::Board,
                Focus::Decisions => Focus::Agents,
                browse @ (Focus::Tree | Focus::Commits) => {
                    state.browse_focus = browse;
                    Focus::Agents
                }
            };
            state.focus_chosen = true;
            KeyAction::Continue
        }
        // SwitchAgentTreeBrowseFocus: Tab and Shift+Tab, tree <-> commits. No
        // key reaches the agents arm (that namespace has no switch_section
        // row); the match must still be exhaustive.
        "switch_section" => {
            state.focus = match state.focus {
                Focus::Tree => Focus::Commits,
                Focus::Commits => Focus::Tree,
                Focus::Agents | Focus::Epic | Focus::Decisions | Focus::Board => return None,
            };
            state.browse_focus = state.focus;
            KeyAction::Continue
        }
        // CycleAgentListFilter: Tab and Shift+Tab in the agents view.
        "cycle_agent_filter" => {
            state.agents.cycle_filter();
            KeyAction::Continue
        }
        "open_in_editor" => {
            let selected = state.tree_state.selected();
            selected_node(root, selected)?;
            KeyAction::OpenInEditor(selected.iter().collect())
        }
        // `TreeState`'s navigation methods return whether anything changed;
        // the loop redraws unconditionally, so the answer is discarded. The
        // jump motions resolve against the identifiers of the last render —
        // the visible rows — so a collapsed directory's children are skipped
        // and nothing is expanded to reach a target. With nothing selected
        // yet they all land on the first row, as `j`/`k` do from that state.
        "navigate_row_down" => {
            navigate_row(state, ns, Step::Down);
            KeyAction::Continue
        }
        "navigate_row_up" => {
            navigate_row(state, ns, Step::Up);
            KeyAction::Continue
        }
        "navigate_row_first" => {
            navigate_to_edge(state, ns, Edge::First);
            KeyAction::Continue
        }
        "navigate_row_last" => {
            navigate_to_edge(state, ns, Edge::Last);
            KeyAction::Continue
        }
        "navigate_half_page_down" => {
            navigate_half_page(state, ns, Step::Down, half_page);
            KeyAction::Continue
        }
        "navigate_half_page_up" => {
            navigate_half_page(state, ns, Step::Up, half_page);
            KeyAction::Continue
        }
        // Nothing closed, nothing to step out to: no effect, no record.
        "collapse_directory" => {
            // The widget steps out of a closed top-level row to an empty
            // selection, which would leave the cursor above the tree.
            let selected = state.tree_state.selected();
            if selected.len() <= 1 && !state.tree_state.opened().contains(selected) {
                return None;
            }
            if !state.tree_state.key_left() {
                return None;
            }
            KeyAction::Continue
        }
        // An already-open directory has nothing to expand.
        "expand_directory" => {
            if !state.tree_state.key_right() {
                return None;
            }
            KeyAction::Continue
        }
        // No badge guard on the diff, and deliberately none. The editor this
        // replaced refused a node badged Deleted, because an editor given a
        // missing path opens a misleading empty buffer. A diff has the
        // opposite property: a deleted file's diff is exactly its former
        // contents, so deleted is the case where opening it is most useful.
        // See OpenAgentTreeFileDiff in docs/specs/agent-tree.allium.
        "toggle_diff" => {
            let selected = state.tree_state.selected();
            state.toggle_diff(selected.iter().collect());
            KeyAction::DiffSetChanged
        }
        "toggle_directory" => {
            state.tree_state.toggle_selected();
            KeyAction::Continue
        }
        "jump_to_agent" => {
            let action = if ns == crate::keybindings::KeyNamespace::AgentTreeEpic {
                state.epic.space_action()?
            } else if ns == crate::keybindings::KeyNamespace::AgentTreeBoard {
                state.board.space_action()?
            } else {
                state.agents.space_action()?
            };
            // JumpToAgentWindow: jumping elsewhere ends any resume wait.
            if matches!(action, KeyAction::JumpTo(_)) {
                state.pending_jump = None;
            }
            action
        }
        // Space or Enter in the commits section: the row under the cursor
        // becomes the source. The row already selected is a no-op, so it
        // records nothing (SelectAgentTreeSource).
        "pick_option_1" | "pick_option_2" | "pick_option_3" | "pick_option_4" => {
            let number = match action {
                "pick_option_1" => 1,
                "pick_option_2" => 2,
                "pick_option_3" => 3,
                _ => 4,
            };
            if !state.decisions.pick(number) {
                return None;
            }
            KeyAction::Continue
        }
        "write_answer" => {
            if !state.decisions.start_writing() {
                return None;
            }
            KeyAction::Continue
        }
        "stop_writing" => {
            state.decisions.stop_writing();
            KeyAction::Continue
        }
        "text_backspace" => {
            state.decisions.backspace();
            KeyAction::Continue
        }
        "send_answer" => match state.decisions.send() {
            Ok(Some(request)) => KeyAction::AnswerItem(request),
            Ok(None) => return None,
            Err(why) => {
                state.notice = Some(Notice::Answer(why.to_string()));
                return None;
            }
        },
        "select_source" => {
            let target = state.commits.cursor_source();
            if target == state.source {
                return None;
            }
            state.source = target;
            KeyAction::SourceChanged
        }
        _ => return None,
    };
    // ForgetPendingResumeJump listens for the agents cursor motions alone
    // (AgentTreeAgentCursorMoved). A filter flip moves the cursor without
    // being one (CycleAgentListFilter).
    if matches!(
        ns,
        crate::keybindings::KeyNamespace::AgentTreeAgents
            | crate::keybindings::KeyNamespace::AgentTreeEpic
    ) && action.starts_with("navigate_")
    {
        state.forget_pending_jump_if_moved();
    }
    if ns == crate::keybindings::KeyNamespace::AgentTreeDecisions && action.starts_with("navigate_")
    {
        state.decisions.moved_from(item_before);
    }
    Some(result)
}

/// Which way a motion goes: the row's action id says, never the key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Down,
    Up,
}

/// Which end of a section a jump motion lands on.
enum Edge {
    First,
    Last,
}

/// The focused list section for `ns`, or `None` for the file tree, which
/// moves through its own widget.
fn list_mut(
    state: &mut RenderState,
    ns: crate::keybindings::KeyNamespace,
) -> Option<&mut dyn ListCursor> {
    use crate::keybindings::KeyNamespace;
    match ns {
        KeyNamespace::AgentTreeAgents => Some(&mut state.agents),
        KeyNamespace::AgentTreeEpic => Some(&mut state.epic),
        KeyNamespace::AgentTreeDecisions => Some(&mut state.decisions),
        KeyNamespace::AgentTreeBoard => Some(&mut state.board),
        KeyNamespace::AgentTreeCommits => Some(&mut state.commits),
        _ => None,
    }
}

/// navigate_row_down / navigate_row_up: one row in the focused section.
// `TreeState`'s navigation methods return whether anything changed; the loop
// redraws unconditionally, so the answer is discarded. The jump motions
// resolve against the identifiers of the last render — the visible rows — so
// a collapsed directory's children are skipped and nothing is expanded to
// reach a target. With nothing selected yet they all land on the first row,
// as `j`/`k` do from that state.
fn navigate_row(state: &mut RenderState, ns: crate::keybindings::KeyNamespace, step: Step) {
    if let Some(list) = list_mut(state, ns) {
        match step {
            Step::Down => list.down(),
            Step::Up => list.up(),
        }
        return;
    }
    match step {
        Step::Down => {
            state.tree_state.key_down();
        }
        Step::Up => {
            state.tree_state.key_up();
        }
    }
}

/// navigate_row_first / navigate_row_last: jump to the first or last row of
/// the focused section.
fn navigate_to_edge(state: &mut RenderState, ns: crate::keybindings::KeyNamespace, edge: Edge) {
    if let Some(list) = list_mut(state, ns) {
        match edge {
            Edge::First => list.top(),
            Edge::Last => list.bottom(),
        }
        return;
    }
    match edge {
        Edge::First => {
            state.tree_state.select_first();
        }
        Edge::Last => {
            state.tree_state.select_last();
        }
    }
}

/// navigate_half_page_down / navigate_half_page_up: half a page in the focused
/// section.
fn navigate_half_page(
    state: &mut RenderState,
    ns: crate::keybindings::KeyNamespace,
    step: Step,
    half_page: usize,
) {
    if let Some(list) = list_mut(state, ns) {
        match step {
            Step::Down => list.half_page_down(),
            Step::Up => list.half_page_up(),
        }
        return;
    }
    match step {
        Step::Down => {
            state
                .tree_state
                .select_relative(|current| current.map_or(0, |c| c.saturating_add(half_page)));
        }
        Step::Up => {
            state
                .tree_state
                .select_relative(|current| current.map_or(0, |c| c.saturating_sub(half_page)));
        }
    }
}
