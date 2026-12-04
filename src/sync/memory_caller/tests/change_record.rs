//! The board's actor spellings and the module's agree: an actor the board
//! writes is one the store accepts, and every component the store accepts
//! reads back on the board (`core.allium: ChangeActor`).

use dispatch_spacetime_module as module;

use super::super::Tables;

use crate::models::{ChangeActor, SystemComponent};

const COMPONENTS: [SystemComponent; 7] = [
    SystemComponent::Feed,
    SystemComponent::PrPoller,
    SystemComponent::Health,
    SystemComponent::Hooks,
    SystemComponent::Routing,
    SystemComponent::Schedule,
    SystemComponent::Reactor,
];

#[test]
fn every_actor_the_board_writes_is_one_the_store_accepts() {
    let mut actors = vec![
        ChangeActor::Operator,
        ChangeActor::Session,
        ChangeActor::Agent("ismail4".into()),
        ChangeActor::Agent(String::new()),
    ];
    actors.extend(COMPONENTS.map(ChangeActor::System));
    for actor in actors {
        assert_eq!(
            module::validate_actor(&Tables::new(), &actor.as_store()),
            Ok(()),
            "{actor:?}"
        );
    }
    assert_eq!(
        module::validate_actor(
            &Tables::new(),
            &ChangeActor::Orchestrator("maja2".into()).as_store()
        ),
        Err("no orchestrator is named maja2".to_string())
    );
}

#[test]
fn every_component_the_store_names_reads_back_on_the_board() {
    for component in [
        module::SYSTEM_FEED,
        module::SYSTEM_PR_POLLER,
        module::SYSTEM_HEALTH,
        module::SYSTEM_HOOKS,
        module::SYSTEM_ROUTING,
        module::SYSTEM_SCHEDULE,
        module::SYSTEM_REACTOR,
    ] {
        let stored = module::system_actor(component);
        let read = ChangeActor::parse(&stored).expect("the board reads it");
        assert_eq!(read.as_store(), stored);
    }
    assert_eq!(
        ChangeActor::parse(&module::agent_actor("ismail4")),
        Some(ChangeActor::Agent("ismail4".into()))
    );
    assert_eq!(
        ChangeActor::parse(&module::orchestrator_actor("maja2")),
        Some(ChangeActor::Orchestrator("maja2".into()))
    );
}
