pub mod api;
pub mod epics;
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
pub mod learnings;
pub mod managed_feeds;
pub mod people;
mod services;
pub mod tasks;
pub mod usage;
pub mod work_packages;

pub use api::{EpicServiceApi, LearningServiceApi, TaskServiceApi, WorkPackageServiceApi};
#[cfg(test)]
pub use api::{
    EpicServiceApiStub, LearningServiceApiStub, MockLearningService, TaskServiceApiStub,
};
pub use epics::{CreateEpicParams, EpicService, UpdateEpicParams, UpdateEpicResult};
pub use learnings::{
    CreateLearningParams, CurationListing, LearningService, ListedLearning, ListedSource,
    QueryLearningsParams,
};
pub use managed_feeds::{
    provision_managed_feeds_from_settings, read_managed_feed_settings, write_managed_feed_settings,
    ManagedFeedSettings, ManagedFeedSettingsPatch,
};
pub use people::PeopleService;
pub use services::Services;
pub use tasks::wrap_up_block_message;
pub use tasks::WaitingMessage;
pub(crate) use tasks::{parse_peer_message_target_name, peer_message_target_name};
pub(crate) use tasks::{recipient_state, RecipientState};
pub use tasks::{
    CreateTaskParams, ListTasksFilter, ServedDispatch, ServedSession, SessionOutcome, TaskService,
    UpdateTaskParams, UpdateTaskResult,
};
pub use usage::record_usage_event_logged;
pub use work_packages::{
    CreateWorkPackageParams, LinkedItem, UpdateWorkPackageParams, WorkPackageService,
    WorkPackageView,
};

// ---------------------------------------------------------------------------
// Service error
// ---------------------------------------------------------------------------

/// Read task `id`, or say why it cannot be read: `Undecodable` when the
/// shared store holds it but this board cannot decode it, `NotFound`
/// otherwise (observability.allium: `ReadByIdReportsAnUndecodableTask`).
pub async fn read_task<D: crate::store::TaskRead + crate::store::RowsComplete + Sync + ?Sized>(
    db: &D,
    id: crate::models::TaskId,
) -> Result<crate::models::Task, ServiceError> {
    match db.get_task(id).await? {
        Some(task) => Ok(task),
        None => Err(task_missing(db, id, true).await),
    }
}

/// [`read_task`] for a caller that needs only to know the task is there.
pub async fn require_task<
    D: crate::store::TaskRead + crate::store::RowsComplete + Sync + ?Sized,
>(
    db: &D,
    id: crate::models::TaskId,
) -> Result<(), ServiceError> {
    match crate::store::read_whole(db, db.task_exists(id)).await {
        (true, _) => Ok(()),
        (false, complete) => Err(task_missing(db, id, complete).await),
    }
}

/// Read epic `id`, or say why it cannot be read, as [`read_task`] does.
pub async fn read_epic<
    D: crate::store::TaskRead + crate::store::EpicRead + crate::store::RowsComplete + Sync + ?Sized,
>(
    db: &D,
    id: crate::models::EpicId,
) -> Result<crate::models::Epic, ServiceError> {
    match db.get_epic(id).await? {
        Some(epic) => Ok(epic),
        None => Err(epic_missing(db, id, true).await),
    }
}

/// The failure reason a request row records when its task cannot be read:
/// "task deleted", or why an undecodable task cannot be read.
pub fn unreadable_task_reason(err: ServiceError) -> String {
    match err {
        ServiceError::Undecodable(msg) => msg,
        ServiceError::RowsIncomplete => ROWS_NOT_COMPLETE.to_string(),
        _ => "task deleted".to_string(),
    }
}

/// The answer for a task id the board does not hold. A task the store holds
/// but this board cannot decode is not a missing one: say so, or an agent may
/// recreate it. `complete` is whether the read that missed it saw complete
/// rows (`crate::store::read_whole`); one that did not says nothing.
pub async fn task_missing<D: crate::store::TaskRead + ?Sized>(
    db: &D,
    id: crate::models::TaskId,
    complete: bool,
) -> ServiceError {
    if !complete {
        return ServiceError::RowsIncomplete;
    }
    match db.get_undecodable_task_reason(id).await {
        Some(reason) => {
            ServiceError::Undecodable(crate::models::cannot_decode(format!("task {}", id), reason))
        }
        None => ServiceError::NotFound(format!("Task {} not found", id)),
    }
}

/// The answer for an epic id the board does not hold: as [`task_missing`],
/// an epic the store holds but this board cannot decode is not a missing one,
/// and a miss on incomplete rows says nothing.
pub async fn epic_missing<D: crate::store::TaskRead + ?Sized>(
    db: &D,
    id: crate::models::EpicId,
    complete: bool,
) -> ServiceError {
    if !complete {
        return ServiceError::RowsIncomplete;
    }
    let key = id.0.to_string();
    match db
        .unreadable_reason(crate::models::row_kind::EPIC, &key)
        .await
    {
        Some(reason) => {
            ServiceError::Undecodable(crate::models::cannot_decode(format!("epic {key}"), reason))
        }
        None => ServiceError::NotFound(format!("Epic {} not found", id)),
    }
}

#[derive(Debug)]
pub enum ServiceError {
    /// Client-provided data is invalid (bad status, missing fields, etc.)
    Validation(String),
    /// Entity not found
    NotFound(String),
    /// Database or internal error; preserves the underlying anyhow source chain.
    Internal(anyhow::Error),
    /// The shared store holds the row but this board cannot decode it
    /// (observability.allium: `ReadByIdReportsAnUndecodableTask`). Not a
    /// missing task, and nothing the caller can fix.
    Undecodable(String),
    /// A read found no row while the rows were not complete
    /// (`sync.allium`: "A read by id says which it was"): the row may be
    /// there and not yet delivered, so this says nothing about it.
    RowsIncomplete,
}

pub use crate::sync::ROWS_NOT_COMPLETE;

impl ServiceError {
    /// Whether this board refused to send the call: it was not connected
    /// (`crate::sync::NotConnected`), so nothing reached the store.
    pub fn is_not_connected(&self) -> bool {
        matches!(self, ServiceError::Internal(e) if crate::sync::NotConnected::is(e))
    }

    /// Whether this failure means the row is absent rather than that the read
    /// failed (observability.allium: `ReadByIdReportsAnUndecodableTask`).
    pub fn is_absent(&self) -> bool {
        matches!(
            self,
            ServiceError::NotFound(_) | ServiceError::Undecodable(_)
        )
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Validation(msg) => write!(f, "{msg}"),
            ServiceError::NotFound(msg) => write!(f, "{msg}"),
            ServiceError::Internal(e) => write!(f, "{e}"),
            ServiceError::Undecodable(msg) => write!(f, "{msg}"),
            ServiceError::RowsIncomplete => write!(f, "{ROWS_NOT_COMPLETE}"),
        }
    }
}

impl std::error::Error for ServiceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ServiceError::Internal(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

impl From<anyhow::Error> for ServiceError {
    /// A refusal by a store rule is the caller's data being wrong, not the
    /// board being broken: it travels as `Validation`, carrying the store's own
    /// reason, so MCP answers invalid-params with wording an agent can act on.
    fn from(e: anyhow::Error) -> Self {
        if crate::store::is_rows_incomplete(&e) {
            return ServiceError::RowsIncomplete;
        }
        match e.downcast_ref::<crate::sync::writes::StoreRefusal>() {
            Some(refusal) => ServiceError::Validation(refusal.0.clone()),
            None => ServiceError::Internal(e),
        }
    }
}

impl From<crate::sync::RowsIncomplete> for ServiceError {
    fn from(_: crate::sync::RowsIncomplete) -> Self {
        ServiceError::RowsIncomplete
    }
}

// ---------------------------------------------------------------------------
// The feed-cadence floor
// ---------------------------------------------------------------------------

/// Reject a feed cadence below [`crate::models::MIN_FEED_INTERVAL_SECS`].
///
/// The single enforcement point for the floor, called by every service write
/// path that can set one: `EpicService::create_epic`, `EpicService::update_epic`
/// and `write_managed_feed_settings`. `None` means "unset", which resolves to
/// `config.default_feed_interval` and is always legal.
///
/// This lives in the service layer, not in the interval grammar, because the
/// floor is a domain invariant of the field rather than a spelling rule — see
/// "Interval literals" in `docs/specs/core.allium`, which states the two claims
/// separately and says why. A grammar that also enforced the floor would be a
/// second place it could drift out of step, and it would not bind the MCP
/// integer paths at all.
///
/// `field` names the caller's own parameter, because the same invariant is
/// spelled three ways across the surfaces (`feed_interval_secs`,
/// `reviews_interval_secs`, `cve_interval_secs`) and an error naming the wrong
/// one sends the reader looking in the wrong place.
pub fn validate_feed_interval(field: &str, secs: Option<i64>) -> Result<(), ServiceError> {
    match secs {
        Some(s) if s < crate::models::MIN_FEED_INTERVAL_SECS => {
            Err(ServiceError::Validation(format!(
                "{field} must be at least {min} seconds (got {s})",
                min = crate::models::MIN_FEED_INTERVAL_SECS
            )))
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// FieldUpdate — explicit set-or-clear for nullable string fields
// ---------------------------------------------------------------------------

/// Replaces the `Option<String>` + empty-string sentinel pattern.
/// `Set(value)` sets the field, `Clear` sets it to NULL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldUpdate {
    Set(String),
    Clear,
}

impl FieldUpdate {
    /// Translate the legacy MCP convention where `Some("")` means "clear to
    /// NULL", `Some(v)` means "set to v", and `None` means "do not touch" into
    /// an `Option<FieldUpdate>` patch value.
    #[cfg(test)]
    pub fn from_optional_string(s: Option<String>) -> Option<FieldUpdate> {
        match s {
            None => None,
            Some(v) if v.is_empty() => Some(FieldUpdate::Clear),
            Some(v) => Some(FieldUpdate::Set(v)),
        }
    }

    /// Build a `FieldUpdate` from an editor section string, where an empty
    /// string clears the field and any other value sets it. This is the
    /// editor's "the section is always present, so absent means clear"
    /// convention (`apply_task_editor_fields`, `apply_epic_editor_fields`).
    pub fn from_string(s: String) -> FieldUpdate {
        if s.is_empty() {
            FieldUpdate::Clear
        } else {
            FieldUpdate::Set(s)
        }
    }

    /// Convert to `Option<&str>` for use with DB patch builders.
    /// `Set(s)` → `Some(s)`, `Clear` → `None`.
    pub fn as_option(&self) -> Option<&str> {
        match self {
            FieldUpdate::Set(s) => Some(s.as_str()),
            FieldUpdate::Clear => None,
        }
    }
}

/// Set-or-clear for the typed URL field. Mirrors [`FieldUpdate`] but carries a
/// whole [`TaskUrl`](crate::models::TaskUrl) so the url and its type are always
/// updated together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlUpdate {
    Set(crate::models::TaskUrl),
    Clear,
}

impl UrlUpdate {
    /// `Set(u)` → `Some(&u)`, `Clear` → `None`, for the DB patch builder.
    pub fn as_option(&self) -> Option<&crate::models::TaskUrl> {
        match self {
            UrlUpdate::Set(u) => Some(u),
            UrlUpdate::Clear => None,
        }
    }
}

/// Set-or-clear for the typed tmux-window field. Mirrors [`UrlUpdate`] but
/// carries a [`TmuxWindow`](crate::models::TmuxWindow), so a caller cannot
/// point a task at a repo path, a branch name, or a half-typed window name —
/// see that type for why a bare `String` there is a live hazard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TmuxWindowUpdate {
    Set(crate::models::TmuxWindow),
    Clear,
}

impl TmuxWindowUpdate {
    /// `Set(w)` → `Some(&w)`, `Clear` → `None`, for the DB patch builder.
    pub fn as_option(&self) -> Option<&crate::models::TmuxWindow> {
        match self {
            TmuxWindowUpdate::Set(w) => Some(w),
            TmuxWindowUpdate::Clear => None,
        }
    }
}

#[cfg(test)]
mod error_tests {
    use super::ServiceError;
    use std::error::Error;

    #[test]
    fn internal_error_preserves_source_chain() {
        let anyhow_err = anyhow::anyhow!("db connection failed");
        let service_err = ServiceError::from(anyhow_err);
        assert!(
            service_err.source().is_some(),
            "ServiceError::Internal should expose its anyhow error as source()"
        );
    }
}

#[cfg(test)]
mod field_update_tests {
    use super::FieldUpdate;

    #[test]
    fn from_optional_string_none_is_noop() {
        assert_eq!(FieldUpdate::from_optional_string(None), None);
    }

    #[test]
    fn as_option_set_returns_some() {
        let fu = FieldUpdate::Set("https://example.com".to_string());
        assert_eq!(fu.as_option(), Some("https://example.com"));
    }

    #[test]
    fn as_option_clear_returns_none() {
        assert_eq!(FieldUpdate::Clear.as_option(), None);
    }

    #[test]
    fn from_optional_string_empty_clears() {
        assert_eq!(
            FieldUpdate::from_optional_string(Some(String::new())),
            Some(FieldUpdate::Clear)
        );
    }

    #[test]
    fn from_optional_string_value_sets() {
        assert_eq!(
            FieldUpdate::from_optional_string(Some("https://x".to_string())),
            Some(FieldUpdate::Set("https://x".to_string()))
        );
    }

    #[test]
    fn from_string_empty_clears() {
        assert_eq!(FieldUpdate::from_string(String::new()), FieldUpdate::Clear);
    }

    #[test]
    fn from_string_value_sets() {
        assert_eq!(
            FieldUpdate::from_string("docs/plan.md".to_string()),
            FieldUpdate::Set("docs/plan.md".to_string())
        );
    }
}
