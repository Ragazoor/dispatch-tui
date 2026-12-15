//! The board's saved filter: the repo selection with its include/exclude mode
//! and the epic hide-list (`board-layout.allium`, "Hidden Epics and Work
//! Packages"). A leaf so the board and the companion-pane handler apply one
//! predicate: the pane lists only the agents this filter shows
//! (`agent-tree.allium: ListsFollowTheBoardFilter`).

use std::collections::HashSet;

use super::{build_children_map, descendant_epic_ids_with_map, Epic, EpicId, Task};

/// Settings keys the board saves its filter under when the overlay closes.
pub const REPO_FILTER_KEY: &str = "repo_filter";
pub const REPO_FILTER_MODE_KEY: &str = "repo_filter_mode";
/// Settings keys the hide-lists are saved under, as JSON arrays of ids.
pub const HIDDEN_EPICS_KEY: &str = "hidden_epics";
pub const HIDDEN_PACKAGES_KEY: &str = "hidden_packages";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepoFilterMode {
    #[default]
    Include,
    Exclude,
}

impl RepoFilterMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RepoFilterMode::Include => "include",
            RepoFilterMode::Exclude => "exclude",
        }
    }
}

impl std::str::FromStr for RepoFilterMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "include" => Ok(RepoFilterMode::Include),
            "exclude" => Ok(RepoFilterMode::Exclude),
            _ => Err(format!("unknown filter mode: {s}")),
        }
    }
}

/// Whether the repo selection admits `repo_path`. An empty selection admits
/// every repo, in either mode.
pub fn repo_filter_admits(repos: &HashSet<String>, mode: RepoFilterMode, repo_path: &str) -> bool {
    if repos.is_empty() {
        return true;
    }
    match mode {
        RepoFilterMode::Include => repos.contains(repo_path),
        RepoFilterMode::Exclude => !repos.contains(repo_path),
    }
}

/// The hidden epics and every descendant of them: what
/// `board-layout.allium: BoardHides.epic_is_hidden` holds for. Free when nothing
/// is hidden, which is the common case on the render hot path.
pub fn hidden_epic_closure(hidden: &HashSet<EpicId>, epics: &[Epic]) -> HashSet<EpicId> {
    epic_subtree_closure(hidden, epics)
}

/// `roots` and every descendant of them. Free when `roots` is empty.
pub fn epic_subtree_closure<'r>(
    roots: impl IntoIterator<Item = &'r EpicId>,
    epics: &[Epic],
) -> HashSet<EpicId> {
    let mut roots = roots.into_iter().peekable();
    if roots.peek().is_none() {
        return HashSet::new();
    }
    let children = build_children_map(epics);
    roots
        .flat_map(|&e| descendant_epic_ids_with_map(e, &children))
        .collect()
}

/// Whether the repo selection and the hidden-epic closure (`hidden`, from
/// [`hidden_epic_closure`]) admit `task`: the one predicate the board's cards
/// and the pane's agent list are both held to. A task with no epic is never
/// hidden by the hide-list.
pub fn task_admitted(
    repos: &HashSet<String>,
    mode: RepoFilterMode,
    hidden: &HashSet<EpicId>,
    task: &Task,
) -> bool {
    repo_filter_admits(repos, mode, &task.repo_path) && !task_hidden_by_epics(hidden, task)
}

/// The epic on the hide-list `listed` that hides `epic`: `epic` itself or its
/// nearest ancestor on the list. `None` when the epic is shown. A parent chain
/// that loops or names a missing epic ends the walk.
pub fn hiding_epic(listed: &HashSet<EpicId>, epics: &[Epic], epic: EpicId) -> Option<EpicId> {
    crate::models::epics::epic_path(epic, epics)
        .into_iter()
        .rev()
        .find(|id| listed.contains(id))
}

/// Whether `task` sits under an epic in `hidden` (a [`hidden_epic_closure`]).
pub fn task_hidden_by_epics(hidden: &HashSet<EpicId>, task: &Task) -> bool {
    task.epic_id.is_some_and(|e| hidden.contains(&e))
}

/// This machine's saved epic hide-list, present but not readable
/// (board-layout.allium: "Hiding stops the hidden work").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableHideList(pub String);

impl std::fmt::Display for UnreadableHideList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "this machine's saved epic hide-list cannot be read ({})",
            self.0
        )
    }
}

impl UnreadableHideList {
    /// What the operator does about it.
    pub const REPAIR: &str = "hide again in [f] on the board and close it to save a new list";
}

/// Parse the saved `HIDDEN_EPICS_KEY` value; an absent one hides nothing.
pub fn parse_hide_list(value: Option<&str>) -> Result<HashSet<EpicId>, UnreadableHideList> {
    let Some(value) = value else {
        return Ok(HashSet::new());
    };
    serde_json::from_str::<Vec<EpicId>>(value)
        .map(|ids| ids.into_iter().collect())
        .map_err(|e| UnreadableHideList(e.to_string()))
}

/// The repo filter and epic hide-list as the board last saved them. An absent
/// or unreadable repo setting filters nothing, as it does at board startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedBoardFilter {
    pub repos: HashSet<String>,
    pub mode: RepoFilterMode,
    pub hidden_epics: Result<HashSet<EpicId>, UnreadableHideList>,
}

impl SavedBoardFilter {
    /// Parse the three saved setting values, each as read from the store.
    pub fn parse(
        repos: Option<&str>,
        mode: Option<&str>,
        hidden_epics: Result<HashSet<EpicId>, UnreadableHideList>,
    ) -> Self {
        SavedBoardFilter {
            #[expect(
                clippy::disallowed_methods,
                reason = "a malformed saved repo filter filters nothing, as load_saved_board_filter's doc says of an unreadable row"
            )]
            repos: repos
                .and_then(|v| serde_json::from_str::<Vec<String>>(v).ok())
                .unwrap_or_default()
                .into_iter()
                .collect(),
            #[expect(
                clippy::disallowed_methods,
                reason = "a malformed saved filter mode reads as the default mode, as load_saved_board_filter's doc says of an unreadable repo row"
            )]
            mode: mode.and_then(|v| v.parse().ok()).unwrap_or_default(),
            hidden_epics,
        }
    }

    /// Whether the board shows `task` under this filter: its repo is admitted
    /// and its epic is not hidden, on its own or through an ancestor.
    /// `hidden` is [`hidden_epic_closure`] of `self.hidden_epics`.
    pub fn admits(&self, task: &Task, hidden: &HashSet<EpicId>) -> bool {
        task_admitted(&self.repos, self.mode, hidden, task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_repo_filter_filters_nothing() {
        let f = SavedBoardFilter::parse(Some("not json"), Some("sideways"), Ok(HashSet::new()));
        assert!(f.repos.is_empty());
        assert_eq!(f.mode, RepoFilterMode::default());
    }

    #[test]
    fn an_absent_hide_list_hides_nothing() {
        assert_eq!(parse_hide_list(None), Ok(HashSet::new()));
    }

    #[test]
    fn an_unparseable_hide_list_is_an_error_not_an_empty_list() {
        let err = parse_hide_list(Some("{")).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("this machine's saved epic hide-list cannot be read"),
            "{err}"
        );
    }

    #[test]
    fn saved_settings_parse_into_the_filter() {
        let f = SavedBoardFilter::parse(
            Some(r#"["/a"]"#),
            Some("exclude"),
            parse_hide_list(Some(
                r#"["0194ed5b-f38a-71a7-93fe-7d246f200003","0194ed5b-f38a-71a7-93fe-7d246f200005"]"#,
            )),
        );
        assert_eq!(f.repos, HashSet::from(["/a".to_string()]));
        assert_eq!(f.mode, RepoFilterMode::Exclude);
        assert_eq!(
            f.hidden_epics,
            Ok(HashSet::from([
                EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200003),
                EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200005)
            ]))
        );
    }

    #[test]
    fn an_empty_repo_selection_admits_every_repo_in_either_mode() {
        let none = HashSet::new();
        assert!(repo_filter_admits(&none, RepoFilterMode::Include, "/x"));
        assert!(repo_filter_admits(&none, RepoFilterMode::Exclude, "/x"));
    }
}
