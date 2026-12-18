//! Task bookmarks. Mirrors the module's `bookmark.rs`.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use crate::models::TaskId;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    /// End every person's bookmark on `task_id`.
    pub(super) fn clear_bookmarks_for_task(&self, tables: &mut Tables, task_id: u128) {
        let gone: Vec<String> = tables
            .bookmarks
            .values()
            .filter(|b| b.task_id == task_id)
            .map(|b| b.id.clone())
            .collect();
        for id in gone {
            tables.bookmarks.remove(&id);
            self.rows.remove_bookmark(id);
        }
    }

    /// Mirrors the module's `clear_task_marks`.
    pub(super) fn clear_task_marks(&self, tables: &mut Tables, task_id: u128) {
        self.clear_unseen_for_task(tables, task_id);
        self.clear_bookmarks_for_task(tables, task_id);
    }

    /// Mirrors the module's `end_marks_on_finish`.
    pub(super) fn end_marks_on_finish(
        &self,
        tables: &mut Tables,
        prior: &module::Task,
        next: &module::Task,
    ) {
        if module::stamps_completion(&prior.status, &next.status) {
            self.clear_task_marks(tables, next.id);
        }
    }

    /// `tasks.allium: SetBookmark`. Mirrors the module's `set_bookmark`.
    pub(super) fn apply_set_bookmark(
        &self,
        subscriber: String,
        task_id: TaskId,
        bookmarked: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let status = tables.tasks.get(&task_id.0).map(|t| t.status.as_str());
        if let Err(why) =
            module::check_bookmark_write(&self.sender, &subscriber, task_id.0, bookmarked, status)
        {
            return Ok(ReducerOutcome::Refused(why));
        }
        self.write_bookmark(&mut tables, subscriber, task_id, bookmarked);
        Ok(ReducerOutcome::Applied(vec![]))
    }

    /// The write half of `write_bookmark`, once [`module::check_bookmark_write`]
    /// has passed. Both directions are idempotent.
    pub(super) fn write_bookmark(
        &self,
        tables: &mut Tables,
        subscriber: String,
        task_id: TaskId,
        bookmarked: bool,
    ) {
        let id = module::bookmark_id(&subscriber, task_id.0);
        if !bookmarked {
            if tables.bookmarks.remove(&id).is_some() {
                self.rows.remove_bookmark(id);
            }
            return;
        }
        if let std::collections::btree_map::Entry::Vacant(entry) =
            tables.bookmarks.entry(id.clone())
        {
            let row = module::Bookmark {
                id,
                task_id: task_id.0,
                subscriber,
            };
            entry.insert(row.clone());
            self.rows.upsert_bookmark(&row.mirror());
        }
    }
}
