//! Sends to a channel whose receiver may already be gone.

use tokio::sync::mpsc::UnboundedSender;

/// Sends `msg` on `tx`, dropping it when the receiver is gone.
pub(crate) fn notify<T>(tx: &UnboundedSender<T>, msg: T) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a send fails only once the receiver has shut down, and then no one is left to act on the message"
    )]
    let _ = tx.send(msg);
}
