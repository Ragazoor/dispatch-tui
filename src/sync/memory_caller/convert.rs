//! `module::*` <-> `bindings::*` row conversions.

use dispatch_spacetime_module as module;

use crate::spacetime::bindings;

// ---------------------------------------------------------------------------
// module <-> bindings conversions
// ---------------------------------------------------------------------------
//
// `spacetime/module`'s table/patch structs and `spacetime/bindings`'s
// generated ones are structurally identical (bindings are generated FROM the
// module's schema) but are two distinct Rust types in two crates other than
// this one, so the orphan rule forbids a `From` impl between them; `Mirror`
// is the local trait that stands in for it. `mirror!` writes both directions
// from one field list; a field the module adds and this list omits is a
// compile error in the generated struct literal (neither struct derives
// `Default`), which is what keeps this honest as the module's schema grows.

pub(crate) trait Mirror {
    type Other;
    fn mirror(self) -> Self::Other;
}

macro_rules! mirror {
    ($module:path, $bindings:path { $($field:ident),+ $(,)? }) => {
        impl Mirror for $bindings {
            type Other = $module;
            fn mirror(self) -> $module {
                $module { $($field: self.$field),+ }
            }
        }
        impl Mirror for $module {
            type Other = $bindings;
            fn mirror(self) -> $bindings {
                $bindings { $($field: self.$field),+ }
            }
        }
    };
}

mirror!(
    module::DeleteTarget,
    bindings::DeleteTarget {
        id,
        repo_path,
        worktree,
        tmux_window
    }
);

// One list of the background kinds for the module <-> bindings pair; the board
// type converts into the module's (a kind added to one and not the other is a
// compile error here, not a silent drop).
mirror!(
    module::BackgroundWork,
    bindings::BackgroundWork {
        shells,
        workflows,
        monitors,
        mcp_tasks,
    }
);

impl From<crate::models::ItemOption> for module::WaitingItemOption {
    fn from(o: crate::models::ItemOption) -> Self {
        Self {
            label: o.label,
            leads_to: o.leads_to,
            recommended: o.recommended,
        }
    }
}

impl From<crate::models::BackgroundWork> for module::BackgroundWork {
    fn from(work: crate::models::BackgroundWork) -> Self {
        Self {
            shells: work.shells,
            workflows: work.workflows,
            monitors: work.monitors,
            mcp_tasks: work.mcp_tasks,
        }
    }
}

mirror!(
    module::Task,
    bindings::Task {
        id,
        title,
        description,
        repo_path,
        status,
        worktree,
        migrated_worktree,
        tmux_window,
        plan_path,
        epic_id,
        sub_status,
        tag,
        sort_order,
        created_at,
        updated_at,
        base_branch,
        external_id,
        labels,
        last_pre_tool_use_at,
        last_notification_at,
        wrap_up_mode,
        url,
        url_type,
        pr_learnings_gate_shown_at,
        auto_run_plan,
        live_subagents,
        stop_pending,
        stop_pending_at,
        live_shells,
        oldest_live_shell_started_at,
        last_peer_message_sent_at,
        last_peer_message_received_at,
        phoenix,
        host,
        owner,
        completed_at,
        created_by,
        alias,
        schedule,
        next_due,
        schedule_error,
        model,
        left_feed,
        code_mode_off,
    }
);

mirror!(
    module::TaskPatch,
    bindings::TaskPatch {
        title,
        description,
        repo_path,
        status,
        worktree,
        tmux_window,
        plan_path,
        epic_id,
        sub_status,
        tag,
        sort_order,
        base_branch,
        external_id,
        labels,
        last_pre_tool_use_at,
        last_notification_at,
        wrap_up_mode,
        url,
        url_type,
        pr_learnings_gate_shown_at,
        auto_run_plan,
        live_subagents,
        stop_pending,
        stop_pending_at,
        last_peer_message_sent_at,
        last_peer_message_received_at,
        phoenix,
        owner,
        completed_at,
        schedule,
        model,
        code_mode_off,
    }
);

mirror!(
    module::Epic,
    bindings::Epic {
        id,
        title,
        description,
        status,
        plan_path,
        sort_order,
        created_at,
        updated_at,
        auto_dispatch,
        parent_epic_id,
        feed_command,
        feed_interval_secs,
        group_by_repo,
        feed_role,
        origin,
        feed_append_only,
        completed_at,
        created_by,
        workspace_id,
        visibility,
        feed_command_set_by,
        orchestrator_model,
        default_task_model,
        ephemeral,
        ongoing,
        next_step_item_id,
    }
);

mirror!(
    module::EpicPatch,
    bindings::EpicPatch {
        title,
        description,
        status,
        plan_path,
        sort_order,
        parent_epic_id,
        feed_command,
        feed_interval_secs,
        group_by_repo,
        feed_role,
        origin,
        feed_append_only,
        completed_at,
        orchestrator_model,
        default_task_model,
        ephemeral,
        board_orchestrator_edit,
        board_close_reason,
    }
);

mirror!(
    module::SwitchChange,
    bindings::SwitchChange {
        kind,
        start_rule,
        max_parallel,
    }
);

mirror!(
    module::RepoPath,
    bindings::RepoPath {
        id,
        path,
        last_used,
        verify_command,
        host,
        github_path,
        default_wrap_up_mode
    }
);

mirror!(
    module::RepoBaseBranch,
    bindings::RepoBaseBranch {
        id,
        repo_path,
        branch,
        last_used
    }
);

mirror!(
    module::Subscription,
    bindings::Subscription {
        id,
        epic_id,
        subscriber
    }
);

mirror!(
    module::Bookmark,
    bindings::Bookmark {
        id,
        task_id,
        subscriber
    }
);

mirror!(
    module::HostOrchestration,
    bindings::HostOrchestration {
        id,
        epic_id,
        host,
        start_rule,
        max_parallel,
        switched_on_at,
        last_closed_at,
        closing_pending
    }
);

mirror!(
    module::Orchestrator,
    bindings::Orchestrator {
        migrated_directory,
        dispatch_session_id,
        id,
        epic_id,
        host,
        name,
        tmux_window,
        started_at,
        restarted_once,
        session_died,
        last_turn_at,
        board_restarted,
        restart_asked_at
    }
);

mirror!(
    module::BoardOrchestrator,
    bindings::BoardOrchestrator {
        dispatch_session_id,
        id,
        host,
        name,
        tmux_window,
        started_at,
        restarted_once,
        session_died,
        last_turn_at,
        operator_opened,
        restart_asked_at
    }
);

mirror!(
    module::BoardLogEntry,
    bindings::BoardLogEntry {
        id,
        host,
        at,
        kind,
        item_id,
        epic_id,
        text
    }
);

mirror!(
    module::OrchestratorLogEntry,
    bindings::OrchestratorLogEntry {
        id,
        epic_id,
        host,
        at,
        kind,
        task_id,
        text,
        question,
        trouble
    }
);

mirror!(
    module::EpicNote,
    bindings::EpicNote {
        id,
        epic_id,
        text,
        done,
        written_at,
        host
    }
);

mirror!(
    module::WaitingItemOption,
    bindings::WaitingItemOption {
        label,
        leads_to,
        recommended
    }
);

impl Mirror for bindings::WaitingItem {
    type Other = module::WaitingItem;
    fn mirror(self) -> module::WaitingItem {
        module::WaitingItem {
            id: self.id,
            epic_id: self.epic_id,
            host: self.host,
            task_id: self.task_id,
            about: self.about,
            tried: self.tried,
            recommendation: self.recommendation,
            raised_at: self.raised_at,
            resolved_at: self.resolved_at,
            options: self
                .options
                .map(|options| options.into_iter().map(Mirror::mirror).collect()),
            answered_at: self.answered_at,
            answer_option: self.answer_option,
            answer_text: self.answer_text,
            answered_by: self.answered_by,
            answer_rule: self.answer_rule,
            notified_at: self.notified_at,
        }
    }
}

impl Mirror for module::WaitingItem {
    type Other = bindings::WaitingItem;
    fn mirror(self) -> bindings::WaitingItem {
        bindings::WaitingItem {
            id: self.id,
            epic_id: self.epic_id,
            host: self.host,
            task_id: self.task_id,
            about: self.about,
            tried: self.tried,
            recommendation: self.recommendation,
            raised_at: self.raised_at,
            resolved_at: self.resolved_at,
            options: self
                .options
                .map(|options| options.into_iter().map(Mirror::mirror).collect()),
            answered_at: self.answered_at,
            answer_option: self.answer_option,
            answer_text: self.answer_text,
            answered_by: self.answered_by,
            answer_rule: self.answer_rule,
            notified_at: self.notified_at,
        }
    }
}

mirror!(
    module::TaskChange,
    bindings::TaskChange {
        id,
        task_id,
        at,
        field,
        from_value,
        to_value,
        actor
    }
);

mirror!(
    module::ReadyMark,
    bindings::ReadyMark {
        task_id,
        marked_by,
        agent_name,
        marked_at
    }
);

mirror!(
    module::UnseenTask,
    bindings::UnseenTask {
        id,
        task_id,
        subscriber
    }
);

mirror!(
    module::UserProfile,
    bindings::UserProfile {
        identity,
        display_name,
        is_super_admin,
        created_at
    }
);

mirror!(
    module::Setting,
    bindings::Setting {
        id,
        host,
        key,
        value
    }
);

mirror!(
    module::UsageEvent,
    bindings::UsageEvent {
        id,
        recorded_at,
        category,
        action,
        detail,
        actor,
        recorded_by,
    }
);

mirror!(
    module::PollOwner,
    bindings::PollOwner {
        id,
        scope,
        scope_id,
        host,
        claimed_at
    }
);

mirror!(
    module::ArchivedTask,
    bindings::ArchivedTask {
        id,
        title,
        description,
        repo_path,
        base_branch,
        tag,
        labels,
        url,
        url_type,
        plan_path,
        external_id,
        created_by,
        owner,
        created_at,
        completed_at,
        epic_id,
        epic_title,
        agent_name,
        workspace_id,
        private,
        private_holder,
        archived_at,
        archived_by
    }
);

mirror!(
    module::RetiredFeedItem,
    bindings::RetiredFeedItem {
        id,
        feed_epic_id,
        external_id,
        retired_at
    }
);

mirror!(
    module::FeedTaskUpsertItem,
    bindings::FeedTaskUpsertItem {
        external_id,
        title,
        description,
        repo_path,
        status,
        sub_status,
        base_branch,
        tag,
        labels,
        sort_order,
        url,
        url_type,
        wrap_up_mode,
    }
);

impl Mirror for bindings::FeedIngestItem {
    type Other = module::FeedIngestItem;
    fn mirror(self) -> module::FeedIngestItem {
        module::FeedIngestItem {
            item: self.item.mirror(),
            signals: self.signals,
        }
    }
}

impl Mirror for module::FeedIngestItem {
    type Other = bindings::FeedIngestItem;
    fn mirror(self) -> bindings::FeedIngestItem {
        bindings::FeedIngestItem {
            item: self.item.mirror(),
            signals: self.signals,
        }
    }
}

mirror!(
    module::SubStatusUpdate,
    bindings::SubStatusUpdate {
        task_id,
        sub_status
    }
);

mirror!(
    module::Learning,
    bindings::Learning {
        id,
        kind,
        summary,
        detail,
        scope,
        scope_ref,
        tags,
        status,
        source_task_id,
        upvote_count,
        last_upvoted_at,
        created_at,
        updated_at,
        embedding,
        workspace_id,
        author,
        sorted_at,
    }
);

mirror!(
    module::LearningPatch,
    bindings::LearningPatch {
        status,
        summary,
        embedding,
    }
);

mirror!(
    module::LearningRetrieval,
    bindings::LearningRetrieval {
        id,
        task_id,
        learning_id,
        source,
        retrieved_at,
    }
);

mirror!(
    module::LearningVerdict,
    bindings::LearningVerdict {
        id,
        task_id,
        learning_id,
        verdict,
    }
);

mirror!(
    module::WorkPackage,
    bindings::WorkPackage {
        id,
        title,
        description,
        sort_order,
        created_by,
        created_at,
        updated_at,
        workspace_id,
        visibility
    }
);

mirror!(
    module::WorkPackageLink,
    bindings::WorkPackageLink {
        id,
        work_package_id,
        kind,
        item_id,
        created_at
    }
);

mirror!(
    module::WorkPackagePatch,
    bindings::WorkPackagePatch {
        title,
        description,
        sort_order
    }
);

mirror!(
    module::DispatchRequest,
    bindings::DispatchRequest {
        id,
        task_id,
        kind,
        host,
        mode,
        origin,
        state,
        requested_at,
        claimed_at,
        finished_at,
        reason,
        worktree,
        tmux_window,
        deadline,
        requested_by,
        reused_worktree,
    }
);

mirror!(
    module::SessionRequest,
    bindings::SessionRequest {
        id,
        task_id,
        kind,
        action,
        host,
        requested_by,
        state,
        requested_at,
        claimed_at,
        finished_at,
        reason,
        pr_url,
        wrap_up_request,
        tmux_window,
        chained_task,
        deadline,
    }
);

mirror!(
    module::FeedRequest,
    bindings::FeedRequest {
        id,
        kind,
        host,
        epic_id,
        task_id,
        repo_path,
        worktree,
        tmux_window,
        requested_by,
        state,
        requested_at,
        claimed_at,
        finished_at,
        reason,
    }
);

mirror!(
    module::Agent,
    bindings::Agent {
        dispatch_session_id,
        id,
        task_id,
        name,
        host,
        start_mode,
        state,
        started_at,
        ended_at,
        end_reason,
        tmux_window,
        last_pre_tool_use_at,
        last_notification_at,
        live_subagents,
        stop_pending,
        stop_pending_at,
        background_shells,
        background_workflows,
        background_monitors,
        background_mcp_tasks,
        session_busy,
        waiting_on_approval,
        window_launch,
    }
);
