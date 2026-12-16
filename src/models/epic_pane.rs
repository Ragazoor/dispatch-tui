//! What an orchestrator's pane lists of its epic: the epic's open work by
//! stage (`docs/specs/epic-pane.allium`: `BoardEpicPaneView`).

use serde::{Deserialize, Serialize};

use std::collections::HashSet;

use super::{descendant_epic_ids, Epic, EpicId, OrchestrationBoard, Task, TaskId, TaskStatus};

/// `epic-pane.allium`'s `EpicPaneStage`, in the order the view draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpicPaneStage {
    Running,
    Review,
    Ready,
}

impl EpicPaneStage {
    /// The group header's word.
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Review => "Review",
            Self::Ready => "Ready",
        }
    }
}

/// One listed task of the Epic view.
#[derive(Debug, Clone, PartialEq)]
pub struct EpicPaneRow<'a> {
    pub task: &'a Task,
    pub stage: EpicPaneStage,
    /// An open waiting item names the task.
    pub waiting: bool,
}

/// The rows of `epic`'s Epic view, grouped by stage and in the board's card
/// order inside a stage (`RowsAreTheSubtreesOpenWork`, `RowsKeepTheBoardsOrder`,
/// `WaitingIsAnOpenItemOfTheTask`).
/// `board` supplies the orchestrations and the waiting items; `ready` is the
/// tasks with a ready mark.
pub fn epic_pane_rows<'a>(
    epic: EpicId,
    epics: &[Epic],
    tasks: &'a [Task],
    board: &OrchestrationBoard,
    ready: &HashSet<TaskId>,
) -> Vec<EpicPaneRow<'a>> {
    let subtree = descendant_epic_ids(epic, epics);
    let waiting: HashSet<TaskId> = board
        .open_items
        .iter()
        .filter(|i| i.waits_for_operator())
        .filter_map(|i| i.task_id)
        .collect();
    let mut rows: Vec<EpicPaneRow<'a>> = tasks
        .iter()
        .filter(|t| t.epic_id.is_some_and(|e| subtree.contains(&e)))
        .filter_map(|task| {
            let stage = match task.status {
                TaskStatus::Running => EpicPaneStage::Running,
                TaskStatus::Review => EpicPaneStage::Review,
                TaskStatus::Backlog if counts_as_ready(task, epics, board, ready) => {
                    EpicPaneStage::Ready
                }
                TaskStatus::Backlog | TaskStatus::Done => return None,
            };
            Some(EpicPaneRow {
                task,
                stage,
                waiting: waiting.contains(&task.id),
            })
        })
        .collect();
    rows.sort_by_key(|r| (r.stage, r.task.sort_key(), r.task.id.0));
    rows
}

/// The Decisions view's items: `epic`'s unresolved items, those that wait
/// for the operator first, then the answered ones, each part by when it was
/// raised, then by id (`ItemsAreTheEpicsUnresolvedItems`).
pub fn epic_pane_items(epic: EpicId, items: &[super::WaitingItem]) -> Vec<&super::WaitingItem> {
    let mut listed: Vec<&super::WaitingItem> = items
        .iter()
        .filter(|i| i.epic_id == Some(epic) && i.resolved_at.is_none())
        .collect();
    listed.sort_by_key(|i| (!i.waits_for_operator(), i.raised_at, i.id));
    listed
}

/// `orchestrators.allium`'s `counts_as_ready`: the task has a ready mark,
/// or the orchestration covering it starts everything.
fn counts_as_ready(
    task: &Task,
    epics: &[Epic],
    board: &OrchestrationBoard,
    ready: &HashSet<TaskId>,
) -> bool {
    ready.contains(&task.id)
        || board
            .covering(task.epic_id, epics)
            .is_some_and(|on| on.start_rule == super::StartRule::Everything)
}

/// One item of the Decisions view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneItem {
    pub id: i64,
    /// The task's agent name, its `#id` when it has none, "epic" for an
    /// item about the epic as a whole, or "board orchestrator" for its own.
    pub who: String,
    pub about: String,
    pub tried: String,
    pub options: Vec<super::ItemOption>,
    /// Empty on an item with options.
    pub recommendation: String,
    pub answer: Option<EpicPaneItemAnswer>,
    /// The reason the board orchestrator gave when it passed the item on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_on: Option<String>,
}

impl EpicPaneItem {
    /// `item` as the Decisions view and the board's inbox list it; `tasks`
    /// name the agent it is about.
    pub fn from_waiting_item(item: &super::WaitingItem, tasks: &[super::Task]) -> Self {
        let who = match item.task_id {
            None if item.epic_id.is_none() => "board orchestrator".to_string(),
            None => "epic".to_string(),
            Some(id) => tasks
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.agent_name.clone())
                .unwrap_or_else(|| format!("#{}", id)),
        };
        Self {
            id: item.id,
            who,
            about: item.about.clone(),
            tried: item.tried.clone(),
            options: item.options.clone(),
            recommendation: item.recommendation.clone(),
            answer: item.answer.as_ref().map(|a| EpicPaneItemAnswer {
                option: a.option,
                text: a.text.clone(),
                by_board: (a.by == super::AnsweredBy::BoardOrchestrator)
                    .then(|| a.rule.clone().unwrap_or_default()),
                in_board_chat: a.by == super::AnsweredBy::OperatorInBoardChat,
            }),
            passed_on: None,
        }
    }
}

/// The operator's answer an item holds: an option, counted from 1, a text,
/// or both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneItemAnswer {
    pub option: Option<u32>,
    pub text: Option<String>,
    /// The rule cited, when the board orchestrator gave the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_board: Option<String>,
    /// The operator gave the answer in the board orchestrator's chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_board_chat: bool,
}

/// The operator's answer to an item, from the Decisions view or the inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneAnswerRequest {
    pub item_id: i64,
    pub option: Option<u32>,
    pub text: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EpicBuilder, TaskBuilder, WaitingItem};

    fn epics() -> Vec<Epic> {
        vec![
            EpicBuilder::new(1).build(),
            EpicBuilder::new(2).parent(Some(1)).build(),
            EpicBuilder::new(3).build(),
        ]
    }

    fn task(id: u128, epic: u128, status: TaskStatus) -> Task {
        TaskBuilder::new(id).epic(Some(epic)).status(status).build()
    }

    fn item(task: u128, resolved: bool) -> WaitingItem {
        WaitingItem {
            id: task.try_into().unwrap(),
            epic_id: Some(EpicId(1)),
            host: "elsewhere".into(),
            task_id: Some(TaskId(task)),
            about: "a question".into(),
            tried: String::new(),
            recommendation: String::new(),
            options: vec![],
            answer: None,
            raised_at: chrono::Utc::now(),
            notified_at: None,
            resolved_at: resolved.then(chrono::Utc::now),
        }
    }

    /// An open item the operator answered: it waits for the orchestrator.
    fn answered(task: u128) -> WaitingItem {
        WaitingItem {
            answer: Some(crate::models::ItemAnswer {
                at: chrono::Utc::now(),
                option: Some(1),
                text: Some("tell the team".into()),
                by: crate::models::AnsweredBy::Operator,
                rule: None,
            }),
            ..item(task, false)
        }
    }

    /// ItemsAreTheEpicsUnresolvedItems: the epic's open items, whatever host
    /// they name, those that wait for the operator first, each part oldest
    /// first.
    #[test]
    fn the_decisions_list_is_the_epics_open_items_waiting_first() {
        let at = |secs| chrono::DateTime::from_timestamp(secs, 0).expect("a time");
        let mine = |id: u128, secs: i64| WaitingItem {
            id: id.try_into().unwrap(),
            host: "here".into(),
            raised_at: at(secs),
            ..item(id, false)
        };
        let items = vec![
            WaitingItem {
                answer: answered(1).answer,
                ..mine(1, 10)
            },
            mine(2, 30),
            mine(3, 20),
            mine(4, 20),
            WaitingItem {
                resolved_at: Some(at(40)),
                ..mine(5, 5)
            },
            WaitingItem {
                epic_id: Some(EpicId(2)),
                ..mine(6, 5)
            },
            item(7, false),
            WaitingItem {
                answer: answered(8).answer,
                ..mine(8, 5)
            },
        ];

        let ids: Vec<i64> = epic_pane_items(EpicId(1), &items)
            .iter()
            .map(|i| i.id)
            .collect();

        assert_eq!(ids, vec![3, 4, 2, 7, 8, 1]);
    }

    fn listed(rows: &[EpicPaneRow<'_>]) -> Vec<(u128, EpicPaneStage)> {
        rows.iter().map(|r| (r.task.id.0, r.stage)).collect()
    }

    #[test]
    fn rows_are_the_open_work_of_the_whole_subtree_by_stage() {
        let tasks = vec![
            task(10, 1, TaskStatus::Backlog),
            task(11, 2, TaskStatus::Review),
            task(12, 1, TaskStatus::Running),
            task(13, 2, TaskStatus::Backlog),
            task(14, 1, TaskStatus::Done),
            task(15, 3, TaskStatus::Running),
        ];
        let ready = HashSet::from([TaskId(13)]);

        let rows = epic_pane_rows(
            EpicId(1),
            &epics(),
            &tasks,
            &OrchestrationBoard::default(),
            &ready,
        );

        assert_eq!(
            listed(&rows),
            vec![
                (12, EpicPaneStage::Running),
                (11, EpicPaneStage::Review),
                (13, EpicPaneStage::Ready),
            ]
        );
    }

    #[test]
    fn under_start_rule_everything_every_backlog_task_is_ready() {
        let tasks = vec![
            task(10, 1, TaskStatus::Backlog),
            task(11, 2, TaskStatus::Backlog),
        ];
        let board = OrchestrationBoard {
            orchestrations: vec![crate::models::EpicOrchestration {
                epic_id: EpicId(1),
                host: "host-a".into(),
                start_rule: crate::models::StartRule::Everything,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
                closing_requested_at: String::new(),
            }],
            ..Default::default()
        };

        let rows = epic_pane_rows(EpicId(1), &epics(), &tasks, &board, &HashSet::new());

        assert_eq!(
            listed(&rows),
            vec![(10, EpicPaneStage::Ready), (11, EpicPaneStage::Ready)]
        );
    }

    #[test]
    fn a_stage_keeps_the_boards_card_order() {
        let mut first = task(30, 1, TaskStatus::Running);
        first.sort_order = Some(1);
        let tasks = vec![
            task(20, 1, TaskStatus::Running),
            first,
            task(5, 1, TaskStatus::Running),
        ];

        let rows = epic_pane_rows(
            EpicId(1),
            &epics(),
            &tasks,
            &OrchestrationBoard::default(),
            &HashSet::new(),
        );

        assert_eq!(
            listed(&rows)
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            vec![30, 5, 20]
        );
    }

    #[test]
    fn a_row_waits_when_an_open_item_names_its_task() {
        let tasks = vec![
            task(10, 1, TaskStatus::Running),
            task(11, 1, TaskStatus::Running),
            task(12, 1, TaskStatus::Running),
        ];
        let board = OrchestrationBoard {
            open_items: vec![item(10, false), item(11, true), answered(12)],
            ..Default::default()
        };

        let rows = epic_pane_rows(EpicId(1), &epics(), &tasks, &board, &HashSet::new());

        let waiting: Vec<(u128, bool)> = rows.iter().map(|r| (r.task.id.0, r.waiting)).collect();
        assert_eq!(waiting, vec![(10, true), (11, false), (12, false)]);
    }
}
