//! The board's subscription set is asserted once per connection.

use crate::store::{EpicCrud, Store};
use crate::sync::tests::{accepted, ScriptedConnector};
use crate::sync::{StepOutcome, SyncSession};
use std::time::Instant;

async fn store() -> Store {
    let db = Store::open_in_memory().unwrap();
    db.create_epic("epic 1", "", None).await.unwrap();
    db
}

/// The subscription set is re-asserted on every connection, including the
/// reconnects where nothing changed. Subscriptions are per-connection and a
/// dropped connection takes them with it.
#[tokio::test]
async fn every_connection_re_asserts_the_subscription_set() {
    let db = store().await;
    let connector = ScriptedConnector::new(vec![
        accepted("user-a", "token-a"),
        accepted("user-a", "token-a"),
    ]);
    let mut session = SyncSession::open("store.example", connector.clone());
    let start = Instant::now();
    assert_eq!(session.step(&db, start).await, StepOutcome::Connected);
    assert_eq!(connector.subscription_count(), 1);
    session.report_drop("dropped", start);

    let due = start + crate::sync::RECONNECT_BACKOFF_BASE;
    session.step(&db, due).await;
    session.step(&db, due).await;

    assert_eq!(
        connector.subscription_count(),
        2,
        "assuming a subscription survived a drop is a board that silently stops updating"
    );
}
