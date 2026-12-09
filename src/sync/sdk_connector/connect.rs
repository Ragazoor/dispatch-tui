//! Opening, installing and tearing down the connection, and the
//! [`StoreConnector`] impl over it.

use crate::unpoisoned::Unpoisoned;
use async_trait::async_trait;
use spacetimedb_sdk::{DbContext, Identity, SubscriptionHandle as _, Table as _};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

use crate::spacetime::bindings::{DbConnection, RulesVersionTableAccess as _, SubscriptionHandle};
use crate::sync::rules_gate;
use crate::sync::SharedRows;
use crate::sync::{Accepted, ConnectError, StoreConnector, SubscriptionRequest, CONNECT_TIMEOUT};

use super::answer::answer_once;
use super::subscription_queries;
use super::SpacetimeSdkConnector;

impl SpacetimeSdkConnector {
    /// Build the SDK connection and hand back the channel its identity will
    /// arrive on. Everything up to, and not including, advancing it.
    pub(super) async fn open_connection(
        &self,
        server: &str,
        token: Option<&str>,
    ) -> Result<
        (
            DbConnection,
            oneshot::Receiver<Result<(Identity, String), String>>,
            u64,
            oneshot::Receiver<()>,
        ),
        ConnectError,
    > {
        let server = server.to_string();
        let target = format!("{server}/{}", self.database);
        let database = self.database.clone();
        let token = token.map(str::to_owned);

        // `on_connect` fires on the SDK's own thread; the oneshot is how the
        // identity crosses back. `on_connect_error` feeds the same channel, so
        // exactly one of the two arms always answers and the timeout below is
        // the only other way out.
        let (answer, identified) = answer_once::<Result<(Identity, String), String>>();
        let on_error = answer.clone();
        let watch = self.watch_connection();
        let number = watch.number;
        let (closed, closed_rx) = answer_once::<()>();

        let built = tokio::task::spawn_blocking(move || {
            DbConnection::builder()
                .with_uri(server)
                .with_database_name(database)
                .with_token(token)
                .on_connect(move |_conn, identity, token| answer(Ok((identity, token.to_string()))))
                .on_connect_error(move |_ctx, error| on_error(Err(error.to_string())))
                // THE ONLY PLACE A LOST CONNECTION IS EVER NOTICED. Without
                // it the board sits in `connected` through a closed lid, a
                // tunnel or a restarted server: never retrying, never saying
                // anything, and still drawing rows nothing refreshes.
                .on_disconnect(move |_ctx, error| {
                    let reason = error.map_or_else(
                        || "the store closed the connection".to_string(),
                        |e| e.to_string(),
                    );
                    watch.closed(reason);
                    closed(());
                })
                .build()
        });

        let connection = match tokio::time::timeout(CONNECT_TIMEOUT, built).await {
            Ok(Ok(Ok(connection))) => connection,
            Ok(Ok(Err(error))) => return Err(ConnectError::new(error.to_string())),
            Ok(Err(join)) => return Err(ConnectError::new(format!("connect task failed: {join}"))),
            Err(_elapsed) => return Err(ConnectError::timed_out(&target)),
        };

        Ok((connection, identified, number, closed_rx))
    }
}

#[async_trait]
impl StoreConnector for SpacetimeSdkConnector {
    async fn connect(&self, server: &str, token: Option<&str>) -> Result<Accepted, ConnectError> {
        if self.released.load(Ordering::SeqCst) {
            return Err(ConnectError::new(RELEASED));
        }
        let target = format!("{server}/{}", self.database);
        let (connection, identified, number, closed) = self.open_connection(server, token).await?;

        // Nothing arrives, and no callback fires, until the connection is being
        // advanced. This is the SDK's explicit requirement rather than an
        // optimisation: a built connection that is never ticked never
        // progresses.
        connection.run_threaded();

        // FROM HERE ON A FAILURE MUST DISCONNECT. Past `run_threaded` there is
        // a live socket and a live thread, and dropping the handle closes
        // neither — so a bare `return Err(..)` below would leak both. That
        // matters because the failure this arm exists for, a store that accepts
        // and never identifies, is retried forever on the backoff schedule: at
        // one attempt a minute it is sixty leaked threads an hour on an
        // otherwise idle board.
        let answer = tokio::time::timeout(CONNECT_TIMEOUT, identified).await;
        let (identity, token) = match answer {
            Ok(Ok(Ok(answer))) => answer,
            Ok(Ok(Err(error))) => return Err(abandon(connection, ConnectError::new(error))),
            // The sender was dropped without answering — the SDK neither
            // connected nor reported an error. Named as its own reason because
            // "no answer at all" is the failure an operator is least likely to
            // guess at from a generic message.
            Ok(Err(_recv)) => {
                return Err(abandon(
                    connection,
                    ConnectError::new("the store closed the connection without identifying it"),
                ))
            }
            Err(_elapsed) => return Err(abandon(connection, ConnectError::timed_out(&target))),
        };

        // THE VERSION GATE (`sync.allium: AStoreWithOtherRulesFailsTheAttempt`).
        // After the store has accepted, before anything is wired or subscribed:
        // a board whose rules are not the store's must not draw, write or read
        // a single shared row.
        match read_rules_version(&connection, &target).await {
            Ok(store_rules) => {
                if let Err(why) = rules_gate::check_rules_version(store_rules) {
                    return Err(abandon(connection, ConnectError::new(why)));
                }
            }
            Err(error) => return Err(abandon(connection, error)),
        }

        self.wire_rows(&connection);
        if !self.install(Arc::new(connection), number, closed) {
            return Err(ConnectError::new(RELEASED));
        }
        Ok(Accepted {
            identity: identity.to_hex().to_string(),
            token,
        })
    }

    async fn disconnect(&self) {
        self.supersede_subscription();
        let previous = {
            let mut slot = self.connection.lock_unpoisoned();
            self.make_live(None);
            slot.take()
        };
        if let Some(connection) = previous {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the connection is being replaced; a failed disconnect leaves nothing to undo"
            )]
            let _ = connection.disconnect();
        }
        // The rows belonged to that connection. Left behind they would be a
        // board's contents on screen with nothing live behind them, which is
        // the read-through `SharedRows` exists not to have.
        self.rows.clear();
        // And the drop slot goes with them: closing deliberately is not an
        // outage to report, and `disconnect` is called on paths the session has
        // already recorded the failure for.
        self.take_dropped();
    }

    async fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        self.release_done
            .get_or_init(|| async {
                self.disconnect().await;
                // Taken after the disconnect, which waits out an install in
                // flight, so it is the closed signal of what was disconnected.
                let closed = self.closed.lock_unpoisoned().take();
                if let Some(closed) = closed {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "a dropped sender means the connection went without a callback; either way nothing is left to wait for"
                    )]
                    let _ = closed.await;
                }
                // The close just acknowledged was asked for, not an outage.
                self.take_dropped();
            })
            .await;
    }

    async fn take_drop(&self) -> Option<String> {
        self.dropped.lock_unpoisoned().take()
    }

    async fn subscribe(&self, request: &SubscriptionRequest) -> Result<(), ConnectError> {
        let connection = self
            .current()
            .ok_or_else(|| ConnectError::new("cannot subscribe before connecting"))?;
        let queries = subscription_queries(request)
            .map_err(|e| ConnectError::new(format!("refusing to subscribe: {e}")))?;

        let (answer, applied) = answer_once::<Result<(), String>>();
        let on_error = answer.clone();
        let rows = Arc::clone(&self.rows);
        let watch = Arc::new(self.watch_subscription());
        let watch_applied = Arc::clone(&watch);

        let handle: SubscriptionHandle = connection
            .subscription_builder()
            .on_applied(move |ctx| {
                watch_applied.mark_applied();
                if watch_applied.is_current() {
                    super::wiring::seed_rows(&rows, &ctx.db);
                    rows.mark_seeded();
                }
                answer(Ok(()))
            })
            .on_error(move |_ctx, error| {
                let reason = error.to_string();
                watch.errored(&reason);
                on_error(Err(reason))
            })
            .subscribe(queries);
        self.replace_subscription(handle);

        match tokio::time::timeout(CONNECT_TIMEOUT, applied).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(ConnectError::new(error)),
            Ok(Err(_recv)) => Err(ConnectError::new(
                "the store dropped the subscription without applying it",
            )),
            Err(_elapsed) => Err(ConnectError::new(format!(
                "the subscription was not applied within {}s",
                CONNECT_TIMEOUT.as_secs()
            ))),
        }
    }
}

impl SpacetimeSdkConnector {
    /// Watch the close of a connection about to be opened, under a number
    /// no other connection has.
    pub(super) fn watch_connection(&self) -> DisconnectWatch {
        DisconnectWatch {
            number: self.next_connection.fetch_add(1, Ordering::SeqCst) + 1,
            live: Arc::clone(&self.live_connection),
            dropped: Arc::clone(&self.dropped),
            rows: Arc::clone(&self.rows),
        }
    }

    /// Watch a new subscription, superseding the one before it.
    pub(super) fn watch_subscription(&self) -> SubscriptionWatch {
        SubscriptionWatch {
            generation: self.supersede_subscription(),
            current: Arc::clone(&self.subscription_generation),
            applied: AtomicBool::new(false),
            dropped: Arc::clone(&self.dropped),
            rows: Arc::clone(&self.rows),
        }
    }
}

/// What a subscription's `on_error` means. Before `on_applied` the error is
/// the subscribe's answer; after it the SDK has dropped the subscription over
/// a socket that stays open, and the error goes in the drop slot so the next
/// `step` reconnects (`sync.allium: ConnectionDropped`).
pub(super) struct SubscriptionWatch {
    generation: u64,
    current: Arc<AtomicU64>,
    applied: AtomicBool,
    dropped: Arc<Mutex<Option<String>>>,
    rows: Arc<SharedRows>,
}

impl SubscriptionWatch {
    pub(super) fn mark_applied(&self) {
        self.applied.store(true, Ordering::SeqCst);
    }

    /// No later subscribe, install or disconnect has superseded it.
    pub(super) fn is_current(&self) -> bool {
        self.current.load(Ordering::SeqCst) == self.generation
    }

    /// Records the error as a drop only for an applied subscription that is
    /// still the connector's current one.
    pub(super) fn errored(&self, reason: &str) {
        if !self.applied.load(Ordering::SeqCst) || !self.is_current() {
            return;
        }
        connection_dropped(
            &self.dropped,
            &self.rows,
            format!("the store dropped this board's subscription: {reason}"),
        );
    }
}

/// What a connection's `on_disconnect` means: a drop only while that
/// connection is the installed one (`sync.allium: ConnectionDropped`). The
/// SDK fires it on its own thread, possibly after the board has replaced or
/// closed the connection.
pub(super) struct DisconnectWatch {
    pub(super) number: u64,
    live: Arc<Mutex<Option<u64>>>,
    dropped: Arc<Mutex<Option<String>>>,
    rows: Arc<SharedRows>,
}

impl DisconnectWatch {
    pub(super) fn closed(&self, reason: String) {
        // Held across the drop, so an install cannot replace this connection
        // between the check and the unseeding.
        let live = self.live.lock_unpoisoned();
        if *live == Some(self.number) {
            connection_dropped(&self.dropped, &self.rows, reason);
        }
    }
}

/// `sync.allium: ConnectionDropped`, as noticed: the reason goes in the drop
/// slot for the next step, and the rows stop counting as complete now.
pub(super) fn connection_dropped(slot: &Mutex<Option<String>>, rows: &SharedRows, reason: String) {
    // First writer wins. A reconnect clears the slot, so a value already here
    // is this same outage, and the first reason is the one that explains it.
    slot.lock_unpoisoned().get_or_insert(reason);
    rows.mark_unseeded();
}

const RELEASED: &str =
    "the board released its store connection as it exits, so it does not reconnect";

/// The rules version the store's module publishes, read once.
///
/// A one-shot subscription to the one-row `rules_version` table rather than a
/// reducer call: it needs no write and no identity. A module with no such table
/// refuses the subscription, which is reported as a module that predates the
/// gate; an absent row reads as `0`, which no build expects. The subscription is
/// dropped again before the board subscribes for real, so the row never reaches
/// `SharedRows`.
async fn read_rules_version(connection: &DbConnection, target: &str) -> Result<i64, ConnectError> {
    let (answer, applied) = answer_once::<Result<(), String>>();
    let on_error = answer.clone();
    let handle: SubscriptionHandle = connection
        .subscription_builder()
        .on_applied(move |_ctx| answer(Ok(())))
        .on_error(move |_ctx, error| on_error(Err(error.to_string())))
        .subscribe(["SELECT * FROM rules_version"]);
    let outcome = tokio::time::timeout(CONNECT_TIMEOUT, applied).await;
    let result = match outcome {
        Ok(Ok(Ok(()))) => Ok(connection
            .db
            .rules_version()
            .iter()
            .map(|row| row.version)
            .max()
            .unwrap_or(0)),
        // The store refuses a subscription to a table it does not have, and a
        // module that predates the gate has no `rules_version` table.
        Ok(Ok(Err(error))) => Err(ConnectError::new(
            rules_gate::unreadable_rules_version_message(&error),
        )),
        Ok(Err(_recv)) => Err(ConnectError::new(
            "the store dropped the rules-version read without answering",
        )),
        Err(_elapsed) => Err(ConnectError::timed_out(target)),
    };
    // Read first, then let go: unsubscribing takes the row out of the client's
    // cache. A failure to unsubscribe changes nothing the caller needs.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a failure to unsubscribe changes nothing the caller needs"
    )]
    let _ = handle.unsubscribe();
    result
}

/// Close a connection that was established but cannot be used, and return the
/// error explaining why.
///
/// Exists so the failure paths past `run_threaded` cannot forget: dropping a
/// `DbConnection` closes neither its socket nor its thread, and these paths are
/// retried for as long as the store stays broken.
pub(super) fn abandon(connection: DbConnection, error: ConnectError) -> ConnectError {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the error passed in is the one reported"
    )]
    let _ = connection.disconnect();
    error
}
