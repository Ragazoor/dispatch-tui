//! Pop-out editor: spawn `$EDITOR` in a separate tmux window while the TUI
//! keeps running, then apply the edit when the editor window closes.

use crate::notify::notify;
use crate::unpoisoned::Unpoisoned;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::Builder as TempfileBuilder;

use super::TuiRuntime;
use crate::editor::{
    apply_epic_editor_fields, apply_task_editor_fields, format_description_for_editor,
    format_editor_content, format_epic_for_editor, parse_editor_content, parse_epic_editor_output,
    TaskEditApplied,
};
use crate::models::TmuxWindow;
use crate::process::ProcessRunner;
use crate::service::{UpdateEpicParams, UpdateTaskParams};
use crate::tui::{App, Command, EditKind, EditorOutcome, Message};
use crate::{models, tmux};

/// Interval between `has_window` polls while waiting for the editor to exit.
const POLL_INTERVAL: Duration = Duration::from_millis(300);

/// Consecutive tmux query failures [`window_alive_with_bounded_retry`]
/// tolerates before giving up and reporting "not alive".
///
/// `tmux::has_window_or_assume_present` (query failure -> alive) is the right
/// default for the other liveness call sites (`exec_check_window`) because
/// those are periodic re-checks — a false
/// "alive" there just delays detection by one tick. `watch_editor`'s loop
/// below has no other exit condition, so treating a *permanently* broken
/// tmux as alive forever would hang it indefinitely; bounding the retries
/// keeps the "don't overreact to one blip" behaviour while still
/// terminating on a sustained failure.
const MAX_CONSECUTIVE_QUERY_FAILURES: u32 = 5;

/// Liveness check for [`watch_editor`]'s poll loop. On a successful query,
/// reports the real state and resets `consecutive_failures`. On a query
/// error, assumes "still alive" for up to [`MAX_CONSECUTIVE_QUERY_FAILURES`]
/// in a row, then gives up and reports "not alive".
fn window_alive_with_bounded_retry(
    window: &TmuxWindow,
    runner: &dyn ProcessRunner,
    consecutive_failures: &mut u32,
) -> bool {
    match tmux::has_window(window, runner) {
        Ok(alive) => {
            *consecutive_failures = 0;
            alive
        }
        Err(_) => {
            *consecutive_failures += 1;
            *consecutive_failures < MAX_CONSECUTIVE_QUERY_FAILURES
        }
    }
}

/// Message shown when a second editor is requested while one is already open.
pub const EDITOR_ALREADY_OPEN_MSG: &str = "Editor already open — close it first";

/// Tracks a live editor session.
///
/// The tempfile is kept alive here so that the watcher task can read it after
/// the editor closes. Dropping this struct deletes the tempfile and
/// best-effort kills the tmux window, covering TUI shutdown while an editor
/// is still open.
pub struct EditorSession {
    pub window_name: TmuxWindow,
    /// The temp path owning the file on disk. `Some` until the watcher task
    /// reads and consumes it.
    pub temp_path: Option<PathBuf>,
    /// Process runner used by `Drop` to best-effort kill the tmux window.
    /// `None` in tests that construct sessions without a real runner.
    cleanup_runner: Option<Arc<dyn ProcessRunner>>,
}

#[cfg(test)]
impl EditorSession {
    /// Test-only constructor for an *occupied* session slot: no tempfile and no
    /// cleanup runner, so `Drop` is a no-op. Lets tests outside this module
    /// (notably `runtime::tests`) exercise the "one editor at a time" guard in
    /// `exec_pop_out_editor` without spawning a real editor window.
    pub(super) fn occupied_for_test(window_name: &TmuxWindow) -> Self {
        Self {
            window_name: window_name.clone(),
            temp_path: None,
            cleanup_runner: None,
        }
    }
}

impl Drop for EditorSession {
    fn drop(&mut self) {
        if let Some(path) = self.temp_path.take() {
            #[allow(
                clippy::let_underscore_must_use,
                reason = "a drop has no caller to report to, and a leftover temp file is harmless"
            )]
            let _ = std::fs::remove_file(&path);
        }
        if let Some(runner) = self.cleanup_runner.take() {
            tmux::log_best_effort_kill(
                self.window_name.as_str(),
                tmux::kill_window(&self.window_name, &*runner),
            );
        }
    }
}

/// Poll `is_window_alive` until it returns `false`, then read the tempfile.
/// Returns `Cancelled` if the read fails (tempfile was deleted or unreadable),
/// otherwise `Saved(content)`.
///
/// Extracted as a pure function so the polling behaviour is testable without
/// any tmux/tokio involvement.
pub fn watch_editor<FA, FS, FR>(
    mut is_window_alive: FA,
    sleep: FS,
    read_tempfile: FR,
) -> EditorOutcome
where
    FA: FnMut() -> bool,
    FS: Fn(),
    FR: FnOnce() -> io::Result<String>,
{
    while is_window_alive() {
        sleep();
    }
    match read_tempfile() {
        Ok(text) => EditorOutcome::Saved(text),
        Err(_) => EditorOutcome::Cancelled,
    }
}

/// A save refused for a parse error: its text and the editor it came from,
/// whose snapshot the reopened save is compared with.
pub(super) struct KeptEdit {
    kind: EditKind,
    text: String,
}

/// Whether two editor kinds edit the same task or epic.
fn same_target(a: &EditKind, b: &EditKind) -> bool {
    match (a, b) {
        (EditKind::TaskEdit(x), EditKind::TaskEdit(y)) => x.id == y.id,
        (EditKind::EpicEdit(x, _), EditKind::EpicEdit(y, _)) => x.id == y.id,
        _ => false,
    }
}

/// The tempfile prefix for a given [`EditKind`].
fn prefix_for(kind: &EditKind) -> String {
    match kind {
        EditKind::TaskEdit(task) => format!("task-{}-", task.id.0),
        EditKind::EpicEdit(epic, _) => format!("epic-{}-", epic.id.0),
        EditKind::Description { .. } => "description-".to_string(),
    }
}

/// Build the initial content and tempfile prefix for a given [`EditKind`].
///
/// For `GithubQueries` / `SecurityQueries` variants this reads from the
/// database settings layer. Returns `(prefix, content)`.
fn initial_content_for(kind: &EditKind) -> (String, String) {
    let content = match kind {
        EditKind::TaskEdit(task) => format_editor_content(task),
        EditKind::EpicEdit(epic, switch) => format_epic_for_editor(epic, switch.as_deref()),
        EditKind::Description { .. } => format_description_for_editor(""),
    };
    (prefix_for(kind), content)
}

/// Surface a pop-out editor failure as a status error and let the caller
/// `return`. Funnels the several early-return error paths in
/// `exec_pop_out_editor` through one place instead of repeating the
/// `app.update(Message::System(...))` boilerplate at each site.
fn emit_pop_out_error(app: &mut App, message: String) {
    app.update(Message::System(crate::tui::messages::SystemMessage::Error(
        message,
    )));
}

/// Generate a unique tmux window name for a new editor session.
fn new_window_name() -> TmuxWindow {
    // Nanoseconds since the process began are plenty unique for a single
    // dispatch run; collisions would require the same nanosecond tick.
    use std::time::{SystemTime, UNIX_EPOCH};
    #[allow(clippy::disallowed_methods, reason = "a clock before 1970 counts as 0")]
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    TmuxWindow::for_editor(nanos)
}

impl TuiRuntime {
    /// Entry point for `EditorCommand::PopOut`. Opens the editor in a new
    /// tmux window on a blocking task, which then watches it and emits an
    /// `EditorMessage::Result` when the editor exits. The handle is for tests.
    pub(super) fn exec_pop_out_editor(
        &self,
        app: &mut App,
        kind: EditKind,
    ) -> Option<tokio::task::JoinHandle<()>> {
        // Enforce "one editor at a time".
        let mut guard = match self.editor_session.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.is_some() {
            app.update(Message::System(
                crate::tui::messages::SystemMessage::StatusInfo(
                    EDITOR_ALREADY_OPEN_MSG.to_string(),
                ),
            ));
            return None;
        }

        let (kind, prefix, content) = self.editor_opening(kind);

        // Write tempfile.
        let mut tmp = match TempfileBuilder::new()
            .prefix(&prefix)
            .suffix(".md")
            .tempfile()
        {
            Ok(f) => f,
            Err(e) => {
                emit_pop_out_error(app, Self::db_error("creating editor tempfile", e));
                return None;
            }
        };
        if let Err(e) = std::io::Write::write_all(tmp.as_file_mut(), content.as_bytes()) {
            emit_pop_out_error(app, Self::db_error("writing editor tempfile", e));
            return None;
        }

        let (_file, temp_path) = match tmp.keep() {
            Ok(p) => p,
            Err(e) => {
                emit_pop_out_error(app, Self::db_error("persisting editor tempfile", e.error));
                return None;
            }
        };

        let window_name = new_window_name();
        // Same resolution as the agent-tree editor pane — one `$EDITOR` means
        // one thing (docs/specs/core.allium: `editor_fallback`). Never empty,
        // so `new_window_running`'s empty-command guard is unreachable here.
        let editor = crate::editor::editor_from_env();
        let cwd = std::env::temp_dir();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let temp_str = temp_path.to_string_lossy().into_owned();

        *guard = Some(EditorSession {
            window_name: window_name.clone(),
            temp_path: Some(temp_path.clone()),
            cleanup_runner: Some(self.runner.clone()),
        });
        drop(guard);

        // Every tmux call below runs on a blocking thread: a wedged server
        // would otherwise freeze the command-drain thread, and with it input
        // and rendering. A failed create is reported through `msg_tx`.
        let runner = self.runner.clone();
        let msg_tx = self.msg_tx.clone();
        let session = self.editor_session.clone();
        let self_pane = self.self_pane.clone();
        let window = window_name;
        let path = temp_path;
        let kind_for_result = kind;
        Some(tokio::task::spawn_blocking(move || {
            let mut command: Vec<&str> = editor.iter().map(String::as_str).collect();
            command.push(&temp_str);
            if let Err(e) = tmux::new_window_running(&window, &cwd_str, &command, &*runner) {
                // No window was created, so a name the failure points at (a
                // duplicate-name refusal) may belong to a window that was
                // already there. Disarm the kill; dropping the session still
                // removes the tempfile.
                disarm_window_cleanup(&session);
                clear_session_slot(&session);
                notify(
                    &msg_tx,
                    Message::System(crate::tui::messages::SystemMessage::Error(format!(
                        "Failed to open editor window: {e}"
                    ))),
                );
                return;
            }

            #[allow(
                clippy::let_underscore_must_use,
                reason = "the editor window exists either way; focus is a convenience"
            )]
            let _ = tmux::select_window(&window, &*runner);

            let mut consecutive_failures = 0;
            let outcome = watch_editor(
                || {
                    // The board is gone (quit dropped the receiver): stop
                    // watching so shutdown does not wait for the editor.
                    !msg_tx.is_closed()
                        && window_alive_with_bounded_retry(
                            &window,
                            &*runner,
                            &mut consecutive_failures,
                        )
                },
                || std::thread::sleep(POLL_INTERVAL),
                || std::fs::read_to_string(&path),
            );

            // Restore focus to this board's own window, by pane id: the name
            // `TUI` is server-wide and ambiguous with two boards. Without
            // `$TMUX_PANE` there is no safe target. Best-effort.
            match self_pane.as_ref() {
                Some(pane) => {
                    #[allow(
                        clippy::let_underscore_must_use,
                        reason = "the board keeps working without focus; focus is a convenience"
                    )]
                    let _ = tmux::select_window_of_pane(pane, &*runner);
                }
                None => tracing::warn!("no $TMUX_PANE: not restoring focus to the board"),
            }

            clear_session_slot(&session);
            // Clean up the tempfile explicitly now that we have the contents;
            // Drop on the session would also do it, but we want it gone before
            // the handler runs so retries don't pick up a stale file.
            #[allow(
                clippy::let_underscore_must_use,
                reason = "the session drop removes the file again; the contents are already read"
            )]
            let _ = std::fs::remove_file(&path);

            notify(
                &msg_tx,
                Message::Editor(crate::tui::messages::EditorMessage::Result {
                    kind: kind_for_result,
                    outcome,
                }),
            );
        }))
    }

    /// Apply the editor result for the given [`EditKind`].
    pub(super) async fn exec_finalize_editor_result(
        &self,
        app: &mut App,
        kind: EditKind,
        outcome: EditorOutcome,
    ) -> Vec<Command> {
        match kind {
            EditKind::TaskEdit(task) => self.finalize_task_edit(app, *task, outcome).await,
            EditKind::EpicEdit(epic, switch) => {
                self.finalize_epic_edit(app, *epic, switch.map(|s| *s), outcome)
                    .await
            }
            EditKind::Description { .. } => {
                tracing::warn!("FinalizeEditorResult received Description kind; ignoring");
                vec![]
            }
        }
    }

    async fn finalize_task_edit(
        &self,
        app: &mut App,
        task: models::Task,
        outcome: EditorOutcome,
    ) -> Vec<Command> {
        let Some(text) = saved_text(outcome) else {
            return vec![];
        };
        let fields = parse_editor_content(&text);
        let kind = EditKind::TaskEdit(Box::new(task.clone()));
        if !self.screen_save(app, kind.clone(), &text, &fields.errors) {
            return vec![];
        }
        let applied = apply_task_editor_fields(&task, fields);

        let task_id = task.id;
        let prior_repo_path = task.repo_path.clone();

        // Single source of truth: destructure `TaskEditApplied` exhaustively
        // (no `..`) so adding an editable field is a compile error (E0027)
        // here rather than a silently-dropped field. The `UpdateTaskParams`
        // patch and the board's `TaskEdit` delta are both filled from these
        // bindings, field by field, in the same change checks.
        // `resolved_plan_path`/`resolved_url` are the post-edit values
        // `editor.rs` already computed — consumed here, not re-derived.
        let TaskEditApplied {
            title,
            description,
            repo_path,
            status,
            plan_path,
            resolved_plan_path,
            tag,
            base_branch,
            wrap_up_mode,
            model,
            url,
            resolved_url,
            phoenix,
        } = applied;

        // Send only what the user changed against the snapshot the editor
        // opened with. The snapshot can be stale: an agent may have moved the
        // task, or `set_model` may have run, while the editor was open. The
        // board gets the same delta, so it keeps whatever it holds for the
        // rest (tasks.allium: EditTask).
        let mut params = UpdateTaskParams::for_task(task_id);
        let mut edit = crate::tui::TaskEdit::for_task(task_id);
        if status != task.status {
            params.status = Some(status);
            edit.status = Some(status);
        }
        if title != task.title {
            params.title = Some(title.clone());
            edit.title = Some(title);
        }
        if description != task.description {
            params.description = Some(description.clone());
            edit.description = Some(description);
        }
        let repo_path_changed = !repo_path.is_empty() && repo_path != prior_repo_path;
        if repo_path != task.repo_path {
            params.repo_path = Some(repo_path.clone());
            edit.repo_path = Some(repo_path.clone());
        }
        if resolved_plan_path != task.plan_path {
            params.plan_path = Some(plan_path);
            edit.plan_path = Some(resolved_plan_path);
        }
        if tag != task.tag {
            params.tag = Some(tag);
            edit.tag = Some(tag);
        }
        if let Some(branch) = base_branch.filter(|b| *b != task.base_branch) {
            params.base_branch = Some(branch.clone());
            edit.base_branch = Some(branch);
        }
        if wrap_up_mode != task.wrap_up_mode {
            params.wrap_up_mode = Some(wrap_up_mode);
            edit.wrap_up_mode = Some(wrap_up_mode);
        }
        if model != task.model {
            params.model = Some(model);
            edit.model = Some(model);
        }
        if phoenix != task.phoenix {
            params.phoenix = Some(phoenix);
            edit.phoenix = Some(phoenix);
        }
        // Only forward a url change when the edit actually altered it.
        if url.is_some() {
            edit.url = Some(resolved_url);
        }
        params.url = url;

        if params.updated_field_names().is_empty() {
            // Nothing sent: nothing changes on the board either.
            self.drop_kept(&kind);
            return vec![];
        }
        if let Err(e) = self
            .task_svc
            .update_task(params, &crate::models::ChangeActor::Operator)
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("updating task", e),
            )));
            self.keep_edit(kind, &text);
            // Return before the optimistic update and the repo-path save:
            // showing the edit would report an error beside evidence that it
            // worked.
            return vec![];
        }
        self.drop_kept(&kind);

        // Persist non-empty edited repo_path to the known list so sibling
        // feed items (e.g. other Dependabot PRs in the same repo) can be
        // resolved on the next feed sync.
        if repo_path_changed {
            self.exec_save_repo_path(app, repo_path).await;
        }

        app.update(Message::Task(crate::tui::messages::TaskMessage::Edited(
            edit,
        )))
    }

    async fn finalize_epic_edit(
        &self,
        app: &mut App,
        epic: models::Epic,
        switch: Option<models::EpicOrchestration>,
        outcome: EditorOutcome,
    ) -> Vec<Command> {
        let Some(text) = saved_text(outcome) else {
            return vec![];
        };
        let fields = parse_epic_editor_output(&text);
        let kind = EditKind::EpicEdit(Box::new(epic.clone()), switch.clone().map(Box::new));
        if !self.screen_save(app, kind.clone(), &text, &fields.errors) {
            return vec![];
        }
        let orchestration = crate::editor::orchestration_change(switch.as_ref(), &fields);
        let grouping = fields.group_by_repo.filter(|g| *g != epic.group_by_repo);
        let applied = apply_epic_editor_fields(&epic, fields);

        let epic_id = epic.id;
        // Send only what the user changed against the snapshot the editor
        // opened with, so a rename made while it was open is not reverted.
        // The board gets the same delta, so a status the store wrote while
        // the editor was open stays on the card (epics.allium: EditEpic).
        let mut params = UpdateEpicParams::for_epic(epic_id);
        let mut edit = crate::tui::EpicEdit::for_epic(epic_id);
        let new_feed_command = applied.feed_command.as_option().map(str::to_owned);
        if applied.title != epic.title {
            params.title = Some(applied.title.clone());
            edit.title = Some(applied.title);
        }
        if applied.description != epic.description {
            params.description = Some(applied.description.clone());
            edit.description = Some(applied.description);
        }
        if new_feed_command != epic.feed_command {
            params.feed_command = Some(applied.feed_command);
            edit.feed_command = Some(new_feed_command);
        }
        if applied.feed_interval_secs != epic.feed_interval_secs {
            params.feed_interval_secs = Some(applied.feed_interval_secs);
            edit.feed_interval_secs = Some(applied.feed_interval_secs);
        }
        if applied.orchestrator_model != epic.orchestrator_model {
            params.orchestrator_model = Some(applied.orchestrator_model);
            edit.orchestrator_model = Some(applied.orchestrator_model);
        }
        // A change TO a non-empty command, for the take-over prompt below.
        let feed_command_changed = matches!(edit.feed_command, Some(Some(_)));
        let fields_sent = !params.updated_field_names().is_empty();
        if !fields_sent && grouping.is_none() && orchestration.is_none() {
            self.drop_kept(&kind);
            return vec![];
        }
        // One store call for the whole save (epics.allium:
        // EditEpicIsOneTransaction).
        if let Err(e) = self
            .epic_svc
            .edit_epic(params, grouping, orchestration)
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("updating epic", e),
            )));
            self.keep_edit(kind, &text);
            // Return before the optimistic update below: applying a refused
            // edit locally would report an error while showing the user
            // evidence it succeeded.
            return vec![];
        }
        self.drop_kept(&kind);
        if grouping.is_some() {
            // The same transaction may have moved tasks between epics.
            self.exec_refresh_epics_from_db(app).await;
        }
        let mut cmds = if fields_sent {
            app.update(Message::Epic(crate::tui::messages::EpicMessage::Edited(
                edit,
            )))
        } else {
            vec![]
        };
        if orchestration.is_some() {
            drop(self.spawn_refresh_from_db());
        }

        // Take-over prompt (epics.allium: EditEpic, feeds.allium:
        // OverrideFeedOwner): only when this edit actually CHANGES
        // feed_command to a non-empty value, and only when a different host
        // already owns this epic's feed. No prompt for a brand-new feed epic
        // (no PollOwner row yet — the next FeedTick claims it normally), an
        // edit that leaves feed_command untouched or clears it, or an epic
        // this host already owns.
        if feed_command_changed {
            match self
                .board_reads
                .poll_owner(crate::models::PollScopeId::Epic(epic_id))
                .await
            {
                Some(other_host) if other_host != self.host_id => {
                    cmds.extend(app.update(Message::Epic(
                        crate::tui::messages::EpicMessage::FeedOwnerTakeoverOffered {
                            epic_id,
                            other_host,
                        },
                    )));
                }
                _ => {}
            }
        }
        cmds
    }
}

impl TuiRuntime {
    /// What an editor for `kind` opens with: the kept text and its editor's
    /// snapshot when a save of the same target was refused, else fresh text.
    pub(super) fn editor_opening(&self, kind: EditKind) -> (EditKind, String, String) {
        let kept = self.kept_edit.lock_unpoisoned();
        if let Some(k) = kept.as_ref().filter(|k| same_target(&k.kind, &kind)) {
            return (k.kind.clone(), prefix_for(&k.kind), k.text.clone());
        }
        drop(kept);
        let (prefix, content) = initial_content_for(&kind);
        (kind, prefix, content)
    }

    /// Screens a saved editor text before it is parsed into a write. A text
    /// equal to what the editor opened with stops the save and gives up any
    /// kept text. A text with parse errors stops it too: the errors are
    /// reported and the text kept. Otherwise the save goes on with the parsed
    /// fields, and its outcome keeps or drops the text.
    fn screen_save(
        &self,
        app: &mut App,
        kind: EditKind,
        text: &str,
        errors: &[crate::editor::EditorParseError],
    ) -> bool {
        let kept = self.kept_edit.lock_unpoisoned();
        let unchanged = match kept.as_ref().filter(|k| same_target(&k.kind, &kind)) {
            Some(k) => k.text == text,
            None => initial_content_for(&kind).1 == text,
        };
        drop(kept);
        if unchanged {
            self.drop_kept(&kind);
            return false;
        }
        if errors.is_empty() {
            return true;
        }
        self.keep_edit(kind, text);
        let summary = errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        app.update(Message::System(crate::tui::messages::SystemMessage::Error(
            format!("Edit not saved — {summary}. Edit it again to fix your text."),
        )));
        false
    }

    /// Keeps a refused save's text for the next edit of its target.
    fn keep_edit(&self, kind: EditKind, text: &str) {
        *self.kept_edit.lock_unpoisoned() = Some(KeptEdit {
            kind,
            text: text.to_owned(),
        });
    }

    /// Gives up the kept text of `kind`'s target, if any.
    fn drop_kept(&self, kind: &EditKind) {
        let mut kept = self.kept_edit.lock_unpoisoned();
        if kept.as_ref().is_some_and(|k| same_target(&k.kind, kind)) {
            *kept = None;
        }
    }
}

/// Extract the saved text from an [`EditorOutcome`], returning `None` if
/// cancelled.
fn saved_text(outcome: EditorOutcome) -> Option<String> {
    match outcome {
        EditorOutcome::Saved(text) => Some(text),
        EditorOutcome::Cancelled => None,
    }
}

/// Best-effort clear of the session slot. Logs if the mutex is poisoned but
/// keeps going so the watcher doesn't leave the slot stuck populated.
/// Stop the session in `slot` killing its tmux window on drop.
fn disarm_window_cleanup(slot: &Arc<Mutex<Option<EditorSession>>>) {
    let mut g = slot.lock_unpoisoned();
    if let Some(session) = g.as_mut() {
        session.cleanup_runner = None;
    }
}

fn clear_session_slot(slot: &Arc<Mutex<Option<EditorSession>>>) {
    match slot.lock() {
        Ok(mut g) => {
            // Take the session out and drop it outside the lock so Drop
            // side-effects (tempfile removal, kill-window) don't run while
            // holding the mutex.
            let taken = g.take();
            drop(g);
            drop(taken);
        }
        Err(poisoned) => {
            let mut g = poisoned.into_inner();
            g.take();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod epic_edit_tests;
