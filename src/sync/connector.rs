//! The seam between the connection state machine and a real shared store.
//!
//! Spec: `docs/specs/sync.allium`'s `StoreBoundary` surface — the three events
//! the far side owes the board, and the guarantees that come with them.
//!
//! One trait, for two reasons. The obvious one is that the state machine can
//! then be driven against a fake that refuses, hangs or drops on command, so
//! every branch of the retry loop is testable without a server. The less
//! obvious one is that `sync.allium` names no transport, and a trait is how
//! that stays true in the code: sockets, polling and a person carrying a disk
//! all satisfy this, and nothing above it can tell which it got.

use async_trait::async_trait;
use std::fmt;

/// What the store says when it accepts a connection.
///
/// The identity arrives WITH the acceptance rather than being fetched
/// afterwards. A store that accepted a connection without saying who it thinks
/// you are would leave a window in which the board is up and nobody, and every
/// rule downstream would need an arm for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The store's answer to "who is this client?". Opaque here: nothing in
    /// dispatch generates, validates or can recover one.
    pub identity: String,
    /// The credential that will prove this identity on the next connection.
    ///
    /// Presenting it is what makes the identity stable across restarts. Lose
    /// it and the store issues a new identity, which is the conflict
    /// `host.allium: RefuseAChangedUserIdentity` refuses.
    pub token: String,
}

/// Why an attempt did not produce a connection.
///
/// Deliberately one type rather than a taxonomy. `sync.allium`'s
/// ConnectionAttemptFailed covers refusal, an unresolvable host, a rejected
/// credential and the attempt that simply never answered, and folds them into
/// one state because an operator's next action is the same for all of them:
/// read the reason. The reason is carried, so nothing is lost by not branching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectError {
    reason: String,
}

impl ConnectError {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// The attempt exceeded [`super::CONNECT_TIMEOUT`].
    ///
    /// Named rather than left to each connector to phrase, because silence is
    /// the failure an operator is least likely to guess at from a generic
    /// message, and it is the one that most often means the store is up but
    /// unreachable.
    pub fn timed_out(server: &str) -> Self {
        Self::new(format!(
            "{server} did not answer within {}s",
            super::CONNECT_TIMEOUT.as_secs()
        ))
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for ConnectError {}

/// Everything this board is asking the store to send it.
///
/// Two things scoped by PERSON — this person's own user board, and the epics
/// they follow — plus one scoped by MACHINE instead: this host's own settings.
/// That third field is not the third-field-there-must-not-
/// be-one `sync.allium`'s `SubscriptionsCoverOnlyTheOwnBoardAndItsEpics`
/// refuses; that invariant is about never asking for a COLLEAGUE's user board
/// or a stranger's epic, and `host` cannot express either — it is this
/// install's own id, minted offline and never somebody else's
/// (`host.allium: MintHostIdentity`). A colleague's user board is not absent
/// from this struct because it is refused somewhere; it is absent because
/// there is nowhere to put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionRequest {
    /// The identity whose own user board is wanted. Always this connection's
    /// own — the type carries one identity, so asking for somebody else's is
    /// not expressible.
    pub owner_board: String,
    /// This host's own id, scoping the settings query
    /// (`docs/specs/settings.allium`). Unlike `owner_board`, known before any
    /// identity settles — see `host.allium: MintHostIdentity` — so it never
    /// waits on the same thing `owner_board` does.
    pub host: String,
}

impl SubscriptionRequest {
    pub fn new(owner_board: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            owner_board: owner_board.into(),
            host: host.into(),
        }
    }
}

/// A shared store this board can connect to.
///
/// Implementations own the transport and nothing else: no retry, no backoff and
/// no opinion about identity. Those live above, in
/// [`super::connection`] and [`super::identity`], so that swapping the
/// transport cannot change when the board gives up or who it thinks it is.
#[async_trait]
pub trait StoreConnector: Send + Sync {
    /// Attempt one connection.
    ///
    /// `token` is the stored credential, absent on an install that has never
    /// connected. Presenting it is what returns the same identity; presenting
    /// none asks the store to mint one.
    ///
    /// **Must not retry.** One call is one attempt, because the caller counts
    /// attempts to compute the backoff and a connector that retried internally
    /// would make that count a lie.
    ///
    /// **Must not block past [`super::CONNECT_TIMEOUT`].** A store that accepts
    /// and never answers is the failure this bound exists for; returning
    /// [`ConnectError::timed_out`] is how it becomes an outage the board can
    /// see rather than a `Connecting` state it never leaves.
    async fn connect(&self, server: &str, token: Option<&str>) -> Result<Accepted, ConnectError>;

    /// Ask the store for exactly `request`, replacing any previous ask.
    ///
    /// Called on every connection, including the reconnects where nothing
    /// changed: subscriptions are per-connection and a dropped connection takes
    /// them with it. Re-asserting an unchanged set costs a round trip; assuming
    /// it survived costs a board that silently stops updating.
    async fn subscribe(&self, request: &SubscriptionRequest) -> Result<(), ConnectError>;

    /// Hand over a drop the transport has observed, if there is one.
    ///
    /// **This is the only producer of `sync.allium`'s `ConnectionDropped`.** A
    /// store that stops serving without closing anything is the normal case on
    /// a sleeping laptop, and nothing above the transport can see it happen —
    /// so the transport records it and the caller collects it on its next step.
    /// Without this the board reports `connected` at a screen nobody is
    /// updating, never retries, and goes on drawing rows nothing refreshes.
    ///
    /// **Taking, not peeking.** A second call returns `None` for the same drop.
    /// Reporting one twice would re-enter `disconnected` and reset the backoff,
    /// turning a long outage into a hot retry loop — which is the failure
    /// `RetryAfterBackoff` exists to prevent.
    ///
    /// Answering `None` always is a valid implementation for a transport that
    /// cannot lose a connection.
    async fn take_drop(&self) -> Option<String> {
        None
    }

    /// Close the connection and release what it holds.
    ///
    /// Called whenever the board is done with a connection: an identity
    /// conflict, which is terminal, and an acceptance that could not be
    /// subscribed, which is an ordinary outage. The second is easy to miss and
    /// worse than a leak — a connection left installed keeps delivering rows
    /// into a board whose status says `disconnected`, which is exactly the
    /// state `SubscribedRowsArriveUnasked` does not admit rows in.
    ///
    /// Idempotent, and a no-op where there is nothing to close: a caller should
    /// not have to know whether a connection was ever established.
    async fn disconnect(&self) {}

    /// Close the connection for good, as the board exits
    /// (`startup.allium: CloseTheStoreConnectionWhenTheBoardExits`), and
    /// return once the store has acknowledged the close.
    ///
    /// Unbounded here: the caller holds the bound. A connector that can
    /// reconnect refuses every later `connect`, because the reconnect loop is
    /// still running while the board exits; the default, for one that cannot,
    /// only disconnects.
    async fn release(&self) {
        self.disconnect().await;
    }
}
