//! Task bookmarks (`core.allium: Bookmark`; `tasks.allium: SetBookmark`).

use super::*;

/// The derived key of a bookmark row. `pub` so `MemoryReducerCaller` calls it
/// instead of carrying a second copy, as it does `unseen_id`.
pub fn bookmark_id(subscriber: &str, task_id: u128) -> String {
    format!("{subscriber}/{task_id}")
}

/// End every person's bookmark on a task: it entered Done or was deleted
/// (`tasks.allium: BookmarkEndsWithTheTaskFinishing`). A move to another epic
/// never calls this.
pub(crate) fn clear_bookmarks_for_task(ctx: &ReducerContext, task_id: u128) {
    ctx.db.bookmarks().task_id().delete(task_id);
}

/// End every person's unseen mark and bookmark on a task: it was deleted.
/// The two per-person marks share their lifetime from here on.
pub(crate) fn clear_task_marks(ctx: &ReducerContext, task_id: u128) {
    clear_unseen_for_task(ctx, task_id);
    clear_bookmarks_for_task(ctx, task_id);
}

/// `UnseenMarkEndsWithTheTaskFinishing` and
/// `BookmarkEndsWithTheTaskFinishing`: a write from `prior` to `next` that
/// enters Done ends both marks. Called by every task-write seam, so whichever
/// writer moved the task (a patch, a session close, a merged PR, a batch move,
/// a feed) ends them.
pub(crate) fn end_marks_on_finish(ctx: &ReducerContext, prior: &Task, next: &Task) {
    if stamps_completion(&prior.status, &next.status) {
        clear_task_marks(ctx, next.id);
    }
}

/// `tasks.allium: SetBookmark`: set (`bookmarked`) or remove `subscriber`'s
/// bookmark on `task_id`. Only the person themselves may write it, the
/// operator included: a bookmark is personal. A missing task is refused, and a
/// Done task cannot be bookmarked. Both
/// directions are idempotent.
#[spacetimedb::reducer]
pub fn set_bookmark(
    ctx: &ReducerContext,
    subscriber: String,
    task_id: u128,
    bookmarked: bool,
) -> Result<(), String> {
    write_bookmark(ctx, subscriber, task_id, bookmarked)
}

/// Shared by the reducer and the memory caller. A combined update checks
/// the task status left by the patch, including when it just entered Done.
pub fn check_bookmark_write(
    caller: &str,
    subscriber: &str,
    task_id: u128,
    bookmarked: bool,
    status: Option<&str>,
) -> Result<(), String> {
    if subscriber.trim().is_empty() {
        return Err("cannot bookmark without an identity".into());
    }
    if subscriber != caller {
        return Err("you can only set or clear your own bookmark".into());
    }
    let id = spacetimedb::Uuid::from_u128(task_id);
    match status {
        None => Err(format!("task {id} does not exist")),
        Some(DONE) if bookmarked => Err(format!("Task {id} is done and cannot be bookmarked")),
        _ => Ok(()),
    }
}

/// The body of [`set_bookmark`], shared with `update_task`, which carries a
/// bookmark in the same transaction as the task's fields
/// (`mcp-task-tools.allium: UpdateTaskViaMcp`). It reads the task as it stands
/// now, so a call that also moved the task into Done is refused here.
pub(crate) fn write_bookmark(
    ctx: &ReducerContext,
    subscriber: String,
    task_id: u128,
    bookmarked: bool,
) -> Result<(), String> {
    let task = ctx.db.tasks().id().find(task_id);
    check_bookmark_write(
        &caller_identity(ctx), &subscriber, task_id, bookmarked,
        task.as_ref().map(|t| t.status.as_str()),
    )?;
    let id = bookmark_id(&subscriber, task_id);
    if !bookmarked {
        ctx.db.bookmarks().id().delete(id);
        return Ok(());
    }
    if ctx.db.bookmarks().id().find(&id).is_none() {
        ctx.db.bookmarks().insert(Bookmark {
            id,
            task_id,
            subscriber,
        });
    }
    Ok(())
}
