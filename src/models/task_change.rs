//! Who changed a task, and the change (`core.allium: ChangeActor`,
//! `TaskChange`; `tasks.allium: TaskWriteRecordsItsChange`).

use chrono::{DateTime, Utc};

use crate::define_str_enum;

use super::TaskId;

/// `core.allium: SystemComponent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemComponent {
    Feed,
    PrPoller,
    Health,
    Hooks,
    Routing,
    Schedule,
    Reactor,
}

define_str_enum!(SystemComponent, "system component" {
    Feed => "feed",
    PrPoller => "pr_poller",
    Health => "health",
    Hooks => "hooks",
    Routing => "routing",
    Schedule => "schedule",
    Reactor => "reactor",
});

impl SystemComponent {
    fn label(self) -> &'static str {
        match self {
            SystemComponent::Feed => "the feed",
            SystemComponent::PrPoller => "the PR poller",
            SystemComponent::Health => "the health check",
            SystemComponent::Hooks => "the hooks",
            SystemComponent::Routing => "repo routing",
            SystemComponent::Schedule => "the schedule",
            SystemComponent::Reactor => "the reactor",
        }
    }
}

/// `core.allium: ChangeActor`: who made a task change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChangeActor {
    Operator,
    Session,
    /// A task's agent, by its name; `""` when the task had none.
    Agent(String),
    Orchestrator(String),
    System(SystemComponent),
}

const AGENT_PREFIX: &str = "agent:";
const ORCHESTRATOR_PREFIX: &str = "orchestrator:";
const SYSTEM_PREFIX: &str = "system:";

impl ChangeActor {
    /// The store's spelling, the one every task reducer takes.
    pub fn as_store(&self) -> String {
        match self {
            ChangeActor::Operator => "operator".to_string(),
            ChangeActor::Session => "session".to_string(),
            ChangeActor::Agent(name) => format!("{AGENT_PREFIX}{name}"),
            ChangeActor::Orchestrator(name) => format!("{ORCHESTRATOR_PREFIX}{name}"),
            ChangeActor::System(component) => format!("{SYSTEM_PREFIX}{}", component.as_str()),
        }
    }

    /// The store's spelling read back; `None` for one no writer makes.
    pub fn parse(s: &str) -> Option<Self> {
        if s == "operator" {
            return Some(ChangeActor::Operator);
        }
        if s == "session" {
            return Some(ChangeActor::Session);
        }
        if let Some(name) = s.strip_prefix(AGENT_PREFIX) {
            return Some(ChangeActor::Agent(name.to_string()));
        }
        if let Some(name) = s.strip_prefix(ORCHESTRATOR_PREFIX) {
            return (!name.is_empty()).then(|| ChangeActor::Orchestrator(name.to_string()));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "a parser: an input that does not parse answers None, which is this function's result"
        )]
        s.strip_prefix(SYSTEM_PREFIX)
            .and_then(|c| c.parse().ok())
            .map(ChangeActor::System)
    }

    /// How a wake line, the log and task_search name the actor
    /// (`agent-health.allium: WakeTheOrchestrator`).
    pub fn label(&self) -> String {
        match self {
            ChangeActor::Operator => "the operator".to_string(),
            ChangeActor::Session => "a session".to_string(),
            ChangeActor::Agent(name) if name.is_empty() => "an agent".to_string(),
            ChangeActor::Agent(name) => name.clone(),
            ChangeActor::Orchestrator(name) => format!("orchestrator {name}"),
            ChangeActor::System(component) => component.label().to_string(),
        }
    }
}

/// `core.allium: ChangeField`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeField {
    Created,
    Status,
    SubStatus,
    Epic,
    Ready,
}

define_str_enum!(ChangeField, "change field" {
    Created => "created",
    Status => "status",
    SubStatus => "sub_status",
    Epic => "epic",
    Ready => "ready",
});

/// `core.allium: TaskChange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskChange {
    pub id: i64,
    pub task_id: TaskId,
    pub at: DateTime<Utc>,
    pub field: ChangeField,
    pub from: Option<String>,
    pub to: Option<String>,
    pub actor: ChangeActor,
}

impl TaskChange {
    /// One line: time, task, what changed, and who changed it.
    pub fn line(&self) -> String {
        let what = match self.field {
            ChangeField::Created => "created".to_string(),
            ChangeField::Ready => match self.to {
                Some(_) => "marked ready".to_string(),
                None => "ready mark cleared".to_string(),
            },
            ChangeField::Epic => format!(
                "epic {} -> {}",
                epic_label(self.from.as_deref()),
                epic_label(self.to.as_deref())
            ),
            ChangeField::Status | ChangeField::SubStatus => format!(
                "{} {} -> {}",
                self.field.as_str(),
                self.from.as_deref().unwrap_or("none"),
                self.to.as_deref().unwrap_or("none")
            ),
        };
        format!(
            "{} task #{} {what} (by {})",
            self.at.format("%Y-%m-%dT%H:%M:%SZ"),
            self.task_id.0,
            self.actor.label()
        )
    }
}

fn epic_label(id: Option<&str>) -> String {
    id.map_or_else(|| "none".to_string(), |id| format!("#{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_actor_reads_back_as_written() {
        for actor in [
            ChangeActor::Operator,
            ChangeActor::Session,
            ChangeActor::Agent("ismail4".into()),
            ChangeActor::Agent(String::new()),
            ChangeActor::Orchestrator("maja2".into()),
            ChangeActor::System(SystemComponent::PrPoller),
        ] {
            assert_eq!(ChangeActor::parse(&actor.as_store()), Some(actor));
        }
        assert_eq!(ChangeActor::parse("somebody"), None);
        assert_eq!(ChangeActor::parse("orchestrator:"), None);
        assert_eq!(ChangeActor::parse("system:nonsense"), None);
    }

    #[test]
    fn actors_are_named_as_the_wake_line_names_them() {
        assert_eq!(ChangeActor::Operator.label(), "the operator");
        assert_eq!(ChangeActor::Agent("ismail4".into()).label(), "ismail4");
        assert_eq!(
            ChangeActor::Orchestrator("maja2".into()).label(),
            "orchestrator maja2"
        );
        assert_eq!(
            ChangeActor::System(SystemComponent::Feed).label(),
            "the feed"
        );
    }
}
