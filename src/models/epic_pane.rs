//! Waiting items and answers for an orchestrator's Decisions view
//! (`docs/specs/epic-pane.allium`).

use serde::{Deserialize, Serialize};

use super::EpicId;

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
    use crate::models::{TaskId, WaitingItem};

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
}
