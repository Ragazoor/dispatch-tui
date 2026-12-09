//! A [`StoreConnector`](crate::sync::connector::StoreConnector) over the SpacetimeDB Rust SDK.
//!
//! Spec: `docs/specs/sync.allium`'s `StoreBoundary` surface. This is one
//! implementation of it; nothing above it can tell which it got, which is what
//! keeps the retry loop and the identity rules testable without a server.
//!
//! # What the SDK does and does not give us
//!
//! It gives a WebSocket, a subscription protocol, and an identity handshake —
//! all of which would otherwise be hand-written, and the reason the plan links
//! it here rather than shelling out to the CLI as `SpacetimeCliStore` does for
//! dump and restore.
//!
//! **It does not reconnect.** There is no retry, no backoff and no
//! reconnection anywhere in the SDK. [`super::SyncSession`] is that, and this
//! type is deliberately one attempt per call: a connector that retried
//! internally would make the caller's attempt counter — and therefore the whole
//! backoff — a lie.
//!
//! # Blocking
//!
//! `DbConnection::builder().build()` performs a synchronous handshake, so it
//! runs on a blocking thread rather than on the async runtime. The timeout
//! around it is what turns a store that accepts and never answers into a
//! visible outage rather than a `Connecting` state the board never leaves.

mod answer;
mod callers;
mod connect;
mod outcome;
mod queries;
mod wiring;

#[cfg(test)]
mod tests;

pub use callers::SdkReducerCaller;
pub(in crate::sync) use queries::subscription_queries;

use crate::unpoisoned::Unpoisoned;
use spacetimedb_sdk::{DbContext as _, SubscriptionHandle as _};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

use crate::spacetime::bindings::{DbConnection, SubscriptionHandle};
use crate::sync::SharedRows;

/// Talks to one SpacetimeDB database over a WebSocket.
pub struct SpacetimeSdkConnector {
    /// The database's name or identity on the server, e.g. `dispatch`.
    ///
    /// Separate from the `server` passed to [`StoreConnector::connect`](crate::sync::connector::StoreConnector::connect): a
    /// server hosts many databases, and the one this board wants is a property
    /// of the connector rather than of the address.
    database: String,
    /// The live connection, once there is one.
    ///
    /// Behind a mutex because [`StoreConnector`](crate::sync::connector::StoreConnector) takes `&self` — a connector is
    /// shared, and a connection is the mutable thing it holds.
    connection: Mutex<Option<Arc<DbConnection>>>,
    /// The subscription this board currently holds, if any.
    ///
    /// Kept so the next one can REPLACE it. `subscribe` does not replace on its
    /// own — each call adds a set, and dropping the handle does not
    /// unsubscribe, because unsubscribing consumes it. Without this, a board
    /// that re-subscribed after following a new epic would hold two overlapping
    /// sets and receive every shared row twice.
    subscription: Mutex<Option<SubscriptionHandle>>,
    /// Where arriving rows land.
    ///
    /// Held rather than passed per call because the row callbacks are
    /// registered once per connection and outlive the call that made them: they
    /// fire on the SDK's own thread, for as long as the connection is up.
    rows: Arc<SharedRows>,
    /// A drop the SDK reported and [`StoreConnector::take_drop`](crate::sync::connector::StoreConnector::take_drop) has not yet
    /// handed over.
    ///
    /// The SDK's `on_disconnect` fires on its own thread and there is nothing
    /// to call: the session is not reachable from here and must not be, or the
    /// transport would be deciding the retry policy. So the reason lands here
    /// and the next step collects it.
    dropped: Arc<Mutex<Option<String>>>,
    /// Answers once the live connection's `on_disconnect` has fired: the
    /// store acknowledged the close, or the socket went.
    closed: Mutex<Option<oneshot::Receiver<()>>>,
    /// Set by [`StoreConnector::release`](crate::sync::connector::StoreConnector::release); refuses every later `connect`,
    /// and an install still in flight.
    released: AtomicBool,
    /// Done once the first release has closed the connection; a second
    /// release waits on it.
    release_done: tokio::sync::OnceCell<()>,
    /// Moves on every subscribe, install and disconnect, so only the current
    /// subscription's error is read as a drop ([`connect::SubscriptionWatch`]).
    subscription_generation: Arc<AtomicU64>,
    /// The number of the installed connection, so only its close is read as
    /// a drop ([`connect::DisconnectWatch`]).
    live_connection: Arc<Mutex<Option<u64>>>,
    /// The number the next opened connection gets.
    next_connection: AtomicU64,
}

impl SpacetimeSdkConnector {
    pub fn new(database: impl Into<String>, rows: Arc<SharedRows>) -> Self {
        Self {
            database: database.into(),
            connection: Mutex::new(None),
            subscription: Mutex::new(None),
            rows,
            dropped: Arc::new(Mutex::new(None)),
            closed: Mutex::new(None),
            released: AtomicBool::new(false),
            release_done: tokio::sync::OnceCell::new(),
            subscription_generation: Arc::new(AtomicU64::new(0)),
            live_connection: Arc::new(Mutex::new(None)),
            next_connection: AtomicU64::new(0),
        }
    }

    /// Replace any previous connection, disconnecting it first, and drop what
    /// the old one had delivered.
    ///
    /// Dropping the old handle without disconnecting leaks a socket and a
    /// thread, and on a board that reconnects several times a day that is not a
    /// slow leak.
    /// `false`, with `connection` closed, once the board has released its
    /// connection: checked under the lock `release` disconnects under.
    pub(super) fn install(
        &self,
        connection: Arc<DbConnection>,
        number: u64,
        closed: oneshot::Receiver<()>,
    ) -> bool {
        let mut slot = self.connection.lock_unpoisoned();
        if self.released.load(Ordering::SeqCst) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the connector was released; a failed disconnect leaves nothing to undo"
            )]
            let _ = connection.disconnect();
            return false;
        }
        self.retire_live();
        if let Some(previous) = slot.take() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the connection is being replaced; a failed disconnect leaves nothing to undo"
            )]
            let _ = previous.disconnect();
        }
        self.start_fresh(number);
        self.supersede_subscription();
        *self.closed.lock_unpoisoned() = Some(closed);
        *slot = Some(connection);
        true
    }

    /// Install a subscription, unsubscribing whatever this board held before.
    ///
    /// Unsubscribing consumes the handle, which is why the previous one has to
    /// be kept rather than dropped — see the field's own comment.
    pub(super) fn replace_subscription(&self, handle: SubscriptionHandle) {
        let previous = self.subscription.lock_unpoisoned().replace(handle);
        if let Some(previous) = previous {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the subscription is being replaced; a failure to unsubscribe changes nothing the caller needs"
            )]
            let _ = previous.unsubscribe();
        }
    }

    /// Take whatever the SDK's `on_disconnect` last recorded, leaving nothing
    /// behind.
    ///
    /// One helper for the three places that need it — collecting a drop, and
    /// clearing a stale one on install and on disconnect — because each was
    /// otherwise four lines with its own `#[allow]`.
    pub(super) fn take_dropped(&self) -> Option<String> {
        self.dropped.lock_unpoisoned().take()
    }

    /// No connection's close counts as a drop from now on.
    pub(super) fn retire_live(&self) {
        *self.live_connection.lock_unpoisoned() = None;
    }

    /// Clear what an earlier connection left, and make connection `number`
    /// the one whose close counts as a drop. Held while the rows and the drop
    /// slot are cleared, so a close of the new connection in that window
    /// waits, then counts as its drop.
    pub(super) fn start_fresh(&self, number: u64) {
        let mut live = self.live_connection.lock_unpoisoned();
        // Rows cleared on EVERY install, after the old connection is closed.
        // Its late callbacks can land after `disconnect` cleared the rows, and
        // the new subscription re-delivers from scratch, so anything here now
        // is stale.
        self.rows.clear();
        // The drop slot likewise: a drop recorded for the old connection must
        // not surface as an outage of the connection that just succeeded —
        // which would take the board down one step after it came up.
        self.take_dropped();
        *live = Some(number);
    }

    /// No subscription watched so far is current any more.
    pub(super) fn supersede_subscription(&self) -> u64 {
        self.subscription_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The live connection and whether its subscription has applied, read
    /// under the lock `install` clears the rows under, so the flag belongs
    /// to the connection it comes with.
    pub(super) fn current_and_seeded(&self) -> Option<(Arc<DbConnection>, bool)> {
        let slot = self.connection.lock_unpoisoned();
        slot.clone()
            .map(|connection| (connection, self.rows.is_seeded()))
    }

    pub(super) fn current(&self) -> Option<Arc<DbConnection>> {
        self.connection.lock_unpoisoned().clone()
    }
}
