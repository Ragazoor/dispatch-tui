use super::*;
use crate::notify::notify;

impl TuiRuntime {
    pub(super) async fn exec_insert_epic(
        &self,
        app: &mut App,
        draft: crate::tui::types::EpicDraft,
    ) {
        match self
            .epic_svc
            .create_epic(crate::service::CreateEpicParams {
                title: draft.title,
                description: draft.description,
                sort_order: None,
                parent_epic_id: draft.parent_epic_id,
                feed_command: None,
                feed_interval_secs: None,
                orchestrator_model: None,
            })
            .await
        {
            Ok(epic) => {
                app.update(Message::Epic(crate::tui::messages::EpicMessage::Created(
                    Box::new(epic),
                )));
            }
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error("creating epic", e),
                )));
            }
        }
    }

    /// `epics.allium: DeleteEpic`. The delete runs first, with its one check
    /// of the epic's subtree; the teardowns follow it and run one repo at a
    /// time (`BatchTeardownsAreSerialPerRepo`).
    pub(super) async fn exec_delete_epic(
        &self,
        id: models::EpicId,
        teardowns: Vec<crate::tui::commands::TeardownTarget>,
    ) {
        // Delete first, tear down after. `delete_epic` checks the store's true
        // rows itself and the reducer re-checks, so a refused delete tears
        // nothing down and an agent another board started in the meantime is
        // never killed.
        match self.epic_svc.delete_epic(id).await {
            Ok(()) => drop(self.exec_cleanup_queues(teardowns)),
            Err(e) => self.report_delete_refused(Self::db_error("deleting epic", e)),
        }
    }

    /// `feeds.allium: OverrideFeedOwner`, fired after `ConfirmOverrideFeedOwner`
    /// accepts. Not an epic field mutation, so this goes straight through
    /// `database` (`PollOwnershipStore`) rather than `epic_svc` — there is no
    /// epic recalculation obligation to own.
    pub(super) async fn exec_override_feed_owner(&self, app: &mut App, id: models::EpicId) {
        let title = app
            .epics()
            .iter()
            .find(|e| e.id == id)
            .map_or_else(|| "the epic".to_string(), |e| e.title.clone());
        match self
            .database
            .override_poll_owner(models::PollScopeId::Epic(id))
            .await
        {
            Ok(()) => {
                app.update(Message::System(
                    crate::tui::messages::SystemMessage::StatusInfo(format!(
                        "Feed-poll ownership for epic {} reassigned to this host.",
                        title
                    )),
                ));
            }
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error("overriding feed poll owner", e),
                )));
            }
        }
    }

    pub(super) async fn exec_persist_epic(
        &self,
        app: &mut App,
        id: models::EpicId,
        status: Option<models::TaskStatus>,
        sort_order: Option<i64>,
        completed_at: Option<chrono::DateTime<chrono::Utc>>,
    ) {
        if status.is_none() && sort_order.is_none() && completed_at.is_none() {
            return;
        }
        self.exec_patch_epic(
            app,
            crate::service::UpdateEpicParams {
                status,
                sort_order,
                completed_at: completed_at.map(Some),
                ..crate::service::UpdateEpicParams::for_epic(id)
            },
            "updating epic",
        )
        .await;
    }

    /// Routing chokepoint for `exec_persist_epic` and `exec_reparent_epic`. Writes any service-computed `completed_at` (the
    /// Done-transition rule in `EpicService::update_epic`) back into the
    /// in-memory board immediately, via the same `EpicMessage::Updated` splice
    /// `spawn_refresh_epic` uses — not a direct `App.board` mutation, since only
    /// `crate::tui` code may touch that field (see docs/conventions.md
    /// "Visibility convention").
    /// The error arm reports and stops; it does NOT restore an optimistic
    /// in-memory change. None of `update_epic`'s validation refusals covers
    /// the fields routed through here, so an error on this path means the DB
    /// itself failed — a state in which a compensating read would very likely
    /// fail too. The moment a validation rule starts refusing one of these
    /// fields, this arm needs a restore from the persisted epic.
    async fn exec_patch_epic(
        &self,
        app: &mut App,
        params: crate::service::UpdateEpicParams,
        context: &str,
    ) {
        match self.epic_svc.update_epic(params).await {
            Ok(result) => self.write_back_epic_completed_at(app, result),
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error(context, e),
                )));
            }
        }
    }

    /// If `result` carries a written `completed_at`, splice an updated copy of
    /// the in-memory epic into `App.board.epics` immediately (rather than
    /// waiting for the next DB refresh). No-op when `completed_at_after_write`
    /// is `None` (this call's patch didn't touch it) or the epic isn't
    /// currently in memory.
    fn write_back_epic_completed_at(
        &self,
        app: &mut App,
        result: crate::service::UpdateEpicResult,
    ) {
        let Some(new_completed_at) = result.completed_at_after_write else {
            return;
        };
        let Some(mut epic) = app.epics().iter().find(|e| e.id == result.epic_id).cloned() else {
            return;
        };
        epic.completed_at = new_completed_at;
        app.update(Message::Epic(crate::tui::messages::EpicMessage::Updated(
            Box::new(epic),
        )));
    }

    pub(super) async fn exec_reparent_epic(
        &self,
        app: &mut App,
        id: models::EpicId,
        new_parent: Option<models::EpicId>,
    ) {
        let moved =
            match crate::store::switches_a_move_turns_off(&*self.database, id, new_parent).await {
                Ok(moved) => moved,
                Err(e) => {
                    app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                        format!("Epic not moved: {e:#}"),
                    )));
                    return;
                }
            };
        #[expect(
            clippy::disallowed_methods,
            reason = "a read the rows cannot answer only leaves the switched-off note unsaid"
        )]
        let before = self
            .board_reads
            .get_epic(id)
            .await
            .ok()
            .flatten()
            .map(|e| e.parent_epic_id);
        self.exec_patch_epic(
            app,
            crate::service::UpdateEpicParams {
                parent_epic_id: Some(new_parent),
                ..crate::service::UpdateEpicParams::for_epic(id)
            },
            "reparenting epic",
        )
        .await;
        // The reply names the switches the move turned off
        // (ReparentEpicFromTui), once the move is known to have landed.
        #[expect(
            clippy::disallowed_methods,
            reason = "a read the rows cannot answer only leaves the switched-off note unsaid"
        )]
        let landed = self
            .board_reads
            .get_epic(id)
            .await
            .ok()
            .flatten()
            .map(|e| e.parent_epic_id);
        if let Some((above, off)) = moved.filter(|(_, off)| !off.is_empty()) {
            if landed == Some(new_parent) && landed != before {
                let lines = crate::store::switched_off_lines(above, &off);
                app.update(Message::System(
                    crate::tui::messages::SystemMessage::StatusInfo(lines.join(" ")),
                ));
            }
        }
        // Refresh so the board reflects the new hierarchy.
        self.exec_refresh_epics_from_db(app).await;
    }

    pub(super) async fn exec_refresh_epics_from_db(&self, app: &mut App) {
        let db = &*self.board_reads;
        let (epics, complete) = crate::store::read_whole(db, db.list_epics()).await;
        if !complete {
            app.update(Message::System(
                crate::tui::messages::SystemMessage::BoardRowsComplete(false),
            ));
        }
        app.update(Message::Epic(crate::tui::messages::EpicMessage::Refresh(
            epics,
        )));
    }

    /// Run one feed cycle for `epic_id` and present its outcome in the status
    /// bar. Every step of the cycle lives in [`crate::feed::FeedCycle`], shared
    /// with the auto-poll path, so the two cannot drift; this function owns only
    /// the presentation (feeds.allium: ManualFeedTrigger).
    ///
    /// Takes no `feed_command` or `group_by_repo`: those are read from the epic
    /// inside the cycle, so a refresh cannot run a command the user has since
    /// changed. `epic_title` is passed for the status lines only.
    pub(super) fn exec_trigger_epic_feed(&self, epic_id: models::EpicId, epic_title: String) {
        // Feed subsystem path: upserts tasks and recalculates epic status, so it
        // uses the write-capable `feed_db` handle (mirrors `FeedRunner`).
        let cycle = crate::feed::FeedCycle {
            db: self.feed_db.clone(),
            board_reads: self.board_reads.clone(),
            runner: self.runner.clone(),
            guard: self.feed_sync_guard.clone(),
            epic_id,
            epic_title: epic_title.clone(),
            // Resolved inside the cycle, after the claim, so a dropped refresh
            // does no DB work.
            known_paths: None,
            command_timeout: crate::feed::FEED_COMMAND_TIMEOUT,
        };
        let tx = self.msg_tx.clone();
        let board_reads = self.board_reads.clone();
        let host_id = self.host_id.clone();
        let db = self.feed_db.clone();

        tokio::spawn(async move {
            use crate::tui::messages::FeedMessage;

            // `FeedCommandRunsOnSettersHost`: a refresh runs the command on
            // THIS machine, so it needs the person who set it to be this
            // machine's owner. Read from the epic as it is now, like the
            // command itself.
            // An epic deleted since the keypress is the cycle's bucket 5, not
            // a refusal of this host (feeds.allium: ManualFeedTrigger).
            let epic = match board_reads.get_epic(epic_id).await {
                Ok(Some(epic)) => epic,
                read => {
                    let error = match read {
                        Err(incomplete) => incomplete.to_string(),
                        Ok(_) => crate::feed::EPIC_GONE.to_string(),
                    };
                    notify(
                        &tx,
                        Message::Feed(FeedMessage::Failed { epic_title, error }),
                    );
                    return;
                }
            };
            if !crate::feed::host_may_run_feed(&*board_reads, &host_id, &epic).await {
                notify(
                    &tx,
                    Message::Feed(FeedMessage::NotAuthorsHost { epic_title }),
                );
                return;
            }

            // Only the epic's poll owner reconciles it (feeds.allium:
            // SerialisedFeedCycle, scope across hosts). A host with no owner yet
            // claims the epic first and runs once it owns it; a host that is not
            // the owner asks the owner, whose next tick serves the request.
            let owner = board_reads
                .poll_owner(models::PollScopeId::Epic(epic_id))
                .await;
            let owner = match crate::models::decide_poll_action(owner.as_deref(), &host_id) {
                crate::models::PollAction::Proceed => Some(host_id.clone()),
                crate::models::PollAction::ClaimAndProceed => {
                    if crate::feed::claim_epic_poll(&*db, &*board_reads, &host_id, epic_id).await {
                        Some(host_id.clone())
                    } else {
                        board_reads
                            .poll_owner(models::PollScopeId::Epic(epic_id))
                            .await
                    }
                }
                crate::models::PollAction::Skip => owner,
            };
            if owner.as_deref() != Some(host_id.as_str()) {
                let message = match db.request_feed_refresh(epic_id).await {
                    Ok(crate::store::FeedRefreshAnswer::Requested) => {
                        FeedMessage::OwnerWillRefresh {
                            epic_title,
                            owner_host: owner.unwrap_or_default(),
                        }
                    }
                    Ok(crate::store::FeedRefreshAnswer::Refused(error)) => {
                        FeedMessage::Failed { epic_title, error }
                    }
                    Err(err) => FeedMessage::Failed {
                        epic_title,
                        error: format!("{err:#}"),
                    },
                };
                notify(&tx, Message::Feed(message));
                return;
            }

            // The cycle has already torn down every removed task's worktree by
            // the time it returns, so "N task(s) synced" means reconciled AND
            // cleaned up (feeds.allium: RoleRoutedFeedSync).
            let message = match cycle.run().await {
                crate::feed::FeedCycleOutcome::Synced {
                    count, degraded, ..
                } => FeedMessage::Refreshed {
                    epic_title,
                    // Items the feed command emitted, not tasks inserted.
                    count,
                    // Some(reason) when the cycle ran additively and so removed
                    // nothing (feeds.allium: DegradedNonEmptyEmission). Carried
                    // to the status line rather than dropped: an unchanged board
                    // must not read as a reconciled one.
                    degraded,
                },
                // Neither a success nor a failure: nothing ran, because a cycle
                // for this epic was already in flight. A distinct variant, not a
                // Failed with a special string, so the status bar cannot blame
                // the user's feed command for a serialisation decision.
                crate::feed::FeedCycleOutcome::Busy => {
                    FeedMessage::AlreadyRefreshing { epic_title }
                }
                // Already logged by the cycle; we add the status-bar surface.
                crate::feed::FeedCycleOutcome::Failed(error) => {
                    FeedMessage::Failed { epic_title, error }
                }
            };
            notify(&tx, Message::Feed(message));
        });
    }
}
