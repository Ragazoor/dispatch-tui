use std::io;
use std::sync::{Arc, Mutex};

use tracing_subscriber::layer::SubscriberExt as _;

use super::layer;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'w> tracing_subscriber::fmt::MakeWriter<'w> for Captured {
    type Writer = Captured;
    fn make_writer(&'w self) -> Self::Writer {
        self.clone()
    }
}

fn logged(emit: impl FnOnce()) -> String {
    let out = Captured::default();
    let subscriber = tracing_subscriber::registry().with(layer(out.clone()));
    tracing::subscriber::with_default(subscriber, emit);
    let bytes = out.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn the_store_clients_echo_of_a_close_is_left_out() {
    let log = logged(|| {
        tracing::warn!(target: "spacetimedb_sdk::websocket", "Unexpected WebSocket message Close(None)");
    });
    assert_eq!(log, "");
}

/// A record the store client sends through the `log` crate, bridged the way
/// the installed subscriber bridges it.
fn store_client_warns(message: &str) {
    tracing_log::format_trace(
        &log::Record::builder()
            .level(log::Level::Warn)
            .target("spacetimedb_sdk::websocket")
            .args(format_args!("{message}"))
            .build(),
    )
    .unwrap();
}

#[test]
fn the_echo_is_left_out_when_it_arrives_through_the_log_bridge() {
    let log = logged(|| {
        store_client_warns(
            "Unexpected WebSocket message Close(Some(CloseFrame { code: Normal, reason: \"\" }))",
        )
    });
    assert_eq!(log, "");
}

#[test]
fn a_connection_reset_without_a_close_is_still_warned() {
    let log = logged(|| {
        store_client_warns(
            "Error reading message from read WebSocket stream: Protocol(ResetWithoutClosingHandshake)",
        )
    });
    assert!(log.contains("WARN"), "{log}");
    assert!(log.contains("spacetimedb_sdk::websocket"), "{log}");
    assert!(log.contains("ResetWithoutClosingHandshake"), "{log}");
}

#[test]
fn another_store_client_warning_is_still_warned() {
    let log = logged(|| {
        tracing::warn!(target: "spacetimedb_sdk::websocket", "Unexpected WebSocket message Text(\"hi\")");
    });
    assert!(log.contains("Unexpected WebSocket message Text"), "{log}");
}

#[test]
fn the_same_words_under_another_target_are_kept() {
    let log = logged(|| {
        tracing::warn!(target: "dispatch_tui::sync", "Unexpected WebSocket message Close(None)");
    });
    assert!(log.contains("Close(None)"), "{log}");
}
