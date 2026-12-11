//! Task lifecycle, dispatch, retry, selection, detach messages.

use crate::models::{DispatchMode, EpicId, Task, TaskId, TmuxWindow};

use super::super::commands::CleanupFollowUp;
use super::super::types::{Command, MoveDirection, TaskDraft, TaskEdit, TreeNav};
use crate::tui::App;

/// Which dispatch flow a trust check or grant belongs to, carried through the
/// background file work so the result message can resume the right one.
#[derive(Debug, Clone)]
pub enum TrustFlow {
    /// A board dispatch of an existing task (`CheckTrustAndDispatch`,
    /// `TrustAndDispatch`). The task is already claimed once a grant is asked
    /// for; a check runs before the claim.
    Dispatch {
        id: TaskId,
        mode: DispatchMode,
        repo_path: String,
    },
    /// A quick dispatch, keyed on the pending draft: no task exists yet.
    QuickDispatch {
        draft: TaskDraft,
        epic_id: Option<EpicId>,
    },
}

/// Messages targeting the task domain.
///
/// Wrapped by [`crate::tui::types::Message::Task`] for dispatch.
///
/// `Task` payloads are boxed — see the `assert_no_entity_inline` tests in
/// `crate::tui::types` for why nothing on this bus stores an entity inline.
#[derive(Debug, Clone)]
pub enum TaskMessage {
    Move {
        id: TaskId,
        direction: MoveDirection,
    },
    /// +1 = down, -1 = up
    ReorderItem(isize),
    Dispatch(TaskId, DispatchMode),
    Dispatched {
        id: TaskId,
        worktree: String,
        tmux_window: TmuxWindow,
        switch_focus: bool,
    },
    Created {
        task: Box<Task>,
    },
    Delete(TaskId),
    OpenDetail(TaskId),
    CloseDetail,
    /// Step the board lens forward (Tab) or back (BackTab).
    CycleLens(MoveDirection),
    /// I: the inbox lens on the main board (`board-layout.allium: JumpToInbox`).
    JumpToInbox,
    /// The tmux check found no window `.1`, the one it looked for, for task `.0`.
    WindowGone(TaskId, crate::models::WindowSeen),
    Refresh(Vec<Task>),
    /// Splice a single fresh task into `app.board.tasks`.
    Updated(Box<Task>),
    /// Space resumes `id` and, once it is resumed, goes to it
    /// (`split-pane.allium: GoToTaskSpaceResumed`).
    Resume(TaskId),
    /// The MCP tool `task_resume` asks to resume `id`, optionally with a
    /// first message for the resumed session.
    ResumeRequested {
        id: TaskId,
        message: Option<String>,
        actor: crate::models::ChangeActor,
    },
    Resumed {
        id: TaskId,
        tmux_window: TmuxWindow,
    },
    /// A resume of `id` carried a message but found a live window, so nothing
    /// was launched and the message was dropped. Follows `Resumed`.
    ResumeMessageDropped(TaskId),
    /// The resume handed to the runtime for `id` failed. Ends the in-flight
    /// resume, so the task can be resumed again, and reports `error`.
    ResumeFailed {
        id: TaskId,
        error: String,
    },
    /// A dispatch ask ended without writing a request: the module refused it
    /// (another entry point claimed the task first, its worktree is on another
    /// machine, an open request already exists, the epic runs its limit), the
    /// store could not be
    /// reached, or the ask gave up before requesting (a failed repo-trust
    /// grant). Drains the pending entry and nothing else
    /// (`dispatch.allium: LostClaimReported`): a refused request holds
    /// nothing, and no client releases a claim.
    DispatchAbandoned(TaskId),
    MarkDispatching(TaskId),
    /// This host's dispatch request rows, every state, as the latest board
    /// reload read them (`store-split.allium: DispatchRequest`). They drive DispatchingFeedback's
    /// open membership and `FailedRequestReported`. The FIRST one an App receives is its
    /// baseline: rows already failed in it are history and raise nothing.
    DispatchRequestsRefreshed(Vec<crate::models::DispatchRequest>),
    /// The tasks this person has not yet seen, as the latest board reload read
    /// them (`core.allium: UnseenTask`).
    UnseenRefreshed(Vec<TaskId>),
    /// The tasks this person has bookmarked, as the latest board reload read
    /// them (`core.allium: Bookmark`).
    BookmarksRefreshed(Vec<TaskId>),
    /// `b`: toggle this person's bookmark on the task under the cursor
    /// (`tasks.allium: ToggleBookmarkFromBoard`).
    ToggleBookmark,
    Edited(TaskEdit),
    QuickDispatch {
        repo_path: String,
        epic_id: Option<EpicId>,
    },
    /// The store applied `DetectCrashedAgent` to the task.
    CrashApplied(TaskId),
    /// The store applied `ForgetWindowOfStoppedAgent` to the task.
    WindowReleased(TaskId),
    KillAndRetry(TaskId),
    TrustAndDispatch {
        id: TaskId,
        mode: DispatchMode,
    },
    /// Emitted by the runtime once `CheckTrustAndDispatch` finds the repo
    /// untrusted: enters the trust-confirmation prompt.
    TrustCheckUntrusted {
        id: TaskId,
        mode: DispatchMode,
        repo_path: String,
    },
    /// Emitted by the runtime once `QuickDispatch`'s trust check finds the
    /// repo untrusted: enters the quick-dispatch trust-confirmation prompt.
    TrustCheckUntrustedForQuickDispatch {
        draft: TaskDraft,
        epic_id: Option<EpicId>,
    },
    /// A background trust check finished (dispatch.allium: "Repo-trust
    /// pre-gate"). `Ok(true)` resumes the flow, `Ok(false)` asks the user,
    /// `Err` is reported in the status bar.
    TrustChecked {
        flow: TrustFlow,
        result: Result<bool, String>,
    },
    /// A background trust grant finished. `Ok` resumes the flow; `Err` is an
    /// error popup, and for a board dispatch the claim is abandoned.
    TrustGranted {
        flow: TrustFlow,
        result: Result<(), String>,
    },
    RetryResume(TaskId),
    RetryFresh(TaskId),
    /// A background `TaskCommand::Cleanup` released the worktree. Carries the
    /// follow-up the cleanup was issued with, which is only now safe to apply.
    CleanupSucceeded {
        id: TaskId,
        follow_up: CleanupFollowUp,
    },
    /// A teardown could not close `window`, and the task owned no worktree
    /// for the failure to hold back. The follow-up still applies; the window
    /// is left for the operator (`tasks.allium: WorktreeReleaseIsGated`).
    WindowKillFailed {
        id: TaskId,
        window: crate::models::TmuxWindow,
        error: String,
    },
    /// A background `TaskCommand::Cleanup` could NOT release the worktree. The
    /// pointer stays where it is (and the row, on the delete path), so the
    /// leftover directory is still reachable and the teardown can be retried.
    CleanupFailed {
        id: TaskId,
        worktree: String,
        error: String,
        /// What the cleanup was issued for, so a failure can undo what the
        /// operation set up (RetryFresh's "dispatching" mark).
        follow_up: CleanupFollowUp,
    },
    /// A delete's pre-check found the store's true rows not done, so nothing
    /// was torn down or purged. The board dropped the card(s) optimistically
    /// and is pulled back from the store.
    DeleteRefused {
        error: String,
    },
    /// A batch delete went through: the selection it acted on is spent. A
    /// refused batch never sends this, so its selection stays to be narrowed.
    BatchDeleted,
    /// A batch move finished. The tasks it moved leave the selection; the ones
    /// the store refused stay selected, so the person can pick another target
    /// or narrow the selection.
    BatchMoved {
        refused: Vec<TaskId>,
    },
    ToggleSelect(TaskId),
    BatchMove {
        ids: Vec<TaskId>,
        direction: MoveDirection,
    },
    DetachTmux(TaskId),
    BatchDetachTmux(Vec<TaskId>),
    // Move-to-epic tree picker (the `m` key on a task card).
    StartMoveToEpic(TaskId),
    MoveToEpicNavigate(TreeNav),
    MoveToEpicConfirm,
    MoveToEpicExecute,
    MoveToEpicCancel,
    MoveToEpicCancelAll,
}

impl TaskMessage {
    /// Route this message to its handler on [`App`]. See [`super::SplitMessage::route`].
    pub(in crate::tui) fn route(self, app: &mut App) -> Vec<Command> {
        match self {
            TaskMessage::Move { id, direction } => app.handle_move_task(id, direction),
            TaskMessage::ReorderItem(dir) => app.handle_reorder_item(dir),
            TaskMessage::Dispatch(id, mode) => app.handle_dispatch_task(id, mode),
            TaskMessage::Dispatched {
                id,
                worktree,
                tmux_window,
                switch_focus,
            } => app.handle_dispatched(id, worktree, tmux_window, switch_focus),
            TaskMessage::Created { task } => app.handle_task_created(*task),
            TaskMessage::Delete(id) => app.handle_delete_task(id),
            TaskMessage::OpenDetail(task_id) => app.handle_open_task_detail(task_id),
            TaskMessage::CloseDetail => app.handle_close_task_detail(),
            TaskMessage::CycleLens(direction) => app.handle_cycle_lens(direction),
            TaskMessage::JumpToInbox => app.handle_jump_to_inbox(),
            TaskMessage::WindowGone(id, seen) => app.handle_window_gone(id, seen),
            TaskMessage::Refresh(tasks) => app.handle_refresh_tasks(tasks),
            TaskMessage::Updated(task) => app.handle_task_updated(*task),
            TaskMessage::Resume(id) => {
                app.handle_resume_task(id, None, true, crate::models::ChangeActor::Operator)
            }
            TaskMessage::ResumeRequested { id, message, actor } => {
                app.handle_resume_requested(id, message, actor)
            }
            TaskMessage::Resumed { id, tmux_window } => app.handle_resumed(id, tmux_window),
            TaskMessage::ResumeMessageDropped(id) => {
                app.status.set(format!(
                    "{} already running: the message was not delivered",
                    app.board.task_label(id)
                ));
                vec![]
            }
            TaskMessage::ResumeFailed { id, error } => app.handle_resume_failed(id, error),
            TaskMessage::DispatchAbandoned(id) => app.handle_dispatch_abandoned(id),
            TaskMessage::MarkDispatching(id) => app.handle_mark_dispatching(id),
            TaskMessage::DispatchRequestsRefreshed(rows) => {
                app.handle_dispatch_requests_refreshed(rows)
            }
            TaskMessage::UnseenRefreshed(ids) => app.handle_unseen_refreshed(ids),
            TaskMessage::BookmarksRefreshed(ids) => app.handle_bookmarks_refreshed(ids),
            TaskMessage::ToggleBookmark => app.handle_toggle_bookmark(),
            TaskMessage::Edited(edit) => app.handle_task_edited(edit),
            TaskMessage::QuickDispatch { repo_path, epic_id } => {
                app.handle_quick_dispatch(repo_path, epic_id)
            }
            TaskMessage::CrashApplied(id) => app.handle_crash_applied(id),
            TaskMessage::WindowReleased(id) => app.handle_window_released(id),
            TaskMessage::KillAndRetry(id) => app.handle_kill_and_retry(id),
            TaskMessage::TrustAndDispatch { id, mode } => app.handle_trust_and_dispatch(id, mode),
            TaskMessage::TrustCheckUntrusted {
                id,
                mode,
                repo_path,
            } => app.handle_trust_check_untrusted(id, mode, repo_path),
            TaskMessage::TrustCheckUntrustedForQuickDispatch { draft, epic_id } => {
                app.handle_trust_check_untrusted_for_quick_dispatch(draft, epic_id)
            }
            TaskMessage::TrustChecked { flow, result } => app.handle_trust_checked(flow, result),
            TaskMessage::TrustGranted { flow, result } => app.handle_trust_granted(flow, result),
            TaskMessage::RetryResume(id) => app.handle_retry_resume(id),
            TaskMessage::RetryFresh(id) => app.handle_retry_fresh(id),
            TaskMessage::CleanupSucceeded { id, follow_up } => {
                app.handle_cleanup_succeeded(id, follow_up)
            }
            TaskMessage::CleanupFailed {
                id,
                worktree,
                error,
                follow_up,
            } => app.handle_cleanup_failed(id, worktree, error, follow_up),
            TaskMessage::WindowKillFailed { id, window, error } => {
                app.handle_window_kill_failed(id, &window, &error)
            }
            TaskMessage::DeleteRefused { error } => app.handle_delete_refused(error),
            TaskMessage::BatchMoved { refused } => {
                app.select.keep_only_tasks(&refused);
                app.dirty = true;
                vec![]
            }
            TaskMessage::BatchDeleted => {
                app.select.clear();
                vec![]
            }
            TaskMessage::ToggleSelect(id) => {
                app.select.toggle_task(id);
                vec![]
            }
            TaskMessage::BatchMove { ids, direction } => {
                app.handle_batch_move_tasks(ids, direction)
            }
            TaskMessage::DetachTmux(id) => app.handle_detach_tmux(vec![id]),
            TaskMessage::BatchDetachTmux(ids) => app.handle_detach_tmux(ids),
            TaskMessage::StartMoveToEpic(id) => app.handle_start_move_to_epic(id),
            TaskMessage::MoveToEpicNavigate(nav) => app.handle_move_to_epic_navigate(nav),
            TaskMessage::MoveToEpicConfirm => app.handle_move_to_epic_confirm(),
            TaskMessage::MoveToEpicExecute => app.handle_move_to_epic_execute(),
            TaskMessage::MoveToEpicCancel => app.handle_move_to_epic_cancel(),
            TaskMessage::MoveToEpicCancelAll => app.handle_move_to_epic_cancel_all(),
        }
    }
}
