//! The board's subscription request: one identity, asked once per connection.

use crate::store::{EpicCrud, Store};
use crate::sync::tests::{accepted, ScriptedConnector};
use crate::sync::{StepOutcome, SubscriptionRequest, SyncSession};
use std::time::Instant;

async fn store() -> Store {
    let db = Store::open_in_memory().unwrap();
    db.create_epic("epic 1", "", None).await.unwrap();
    db
}

/// **There is no way to ask for somebody else's user board.**
///
/// This is not a permission check that could be got wrong — it is an operation
/// that does not exist. The assertion below is therefore about the TYPE: a
/// request carries one identity and a list of epics, so a second person's board
/// has nowhere to go.
///
/// Stated as a test because the property is easy to lose. Adding a
/// `boards: Vec<String>` field to the request would compile, would look like a
/// generalisation, and would be the whole of the leak.
#[tokio::test]
async fn a_subscription_request_can_only_ever_name_its_own_board() {
    let db = store().await;
    let connector = ScriptedConnector::new(vec![accepted("user-a", "token-a")]);
    let mut session = SyncSession::open("store.example", connector.clone());

    assert_eq!(
        session.step(&db, Instant::now()).await,
        StepOutcome::Connected
    );

    let requests = connector.subscriptions();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0],
        SubscriptionRequest::new("user-a"),
        "asked for: this person's identity"
    );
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
    session.step(&db, start).await;
    session.report_drop("dropped", start);

    let due = start + crate::sync::RECONNECT_BACKOFF_BASE;
    session.step(&db, due).await;
    session.step(&db, due).await;

    assert_eq!(
        connector.subscriptions().len(),
        2,
        "assuming a subscription survived a drop is a board that silently stops updating"
    );
}
