use crate::test_log::logged_during;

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

#[tokio::test]
async fn the_store_clients_echo_of_a_close_is_left_out() {
    let log = logged_during(|| async {
        tracing::warn!(target: "spacetimedb_sdk::websocket", "Unexpected WebSocket message Close(None)");
    })
    .await;
    assert_eq!(log, "");
}

#[tokio::test]
async fn the_echo_is_left_out_when_it_arrives_through_the_log_bridge() {
    let log = logged_during(|| async {
        store_client_warns(
            "Unexpected WebSocket message Close(Some(CloseFrame { code: Normal, reason: \"\" }))",
        )
    })
    .await;
    assert_eq!(log, "");
}

#[tokio::test]
async fn a_connection_reset_without_a_close_is_still_warned() {
    let log = logged_during(|| async {
        store_client_warns(
            "Error reading message from read WebSocket stream: Protocol(ResetWithoutClosingHandshake)",
        )
    })
    .await;
    assert!(log.contains("WARN"), "{log}");
    assert!(log.contains("spacetimedb_sdk::websocket"), "{log}");
    assert!(log.contains("ResetWithoutClosingHandshake"), "{log}");
}

#[tokio::test]
async fn another_store_client_warning_is_still_warned() {
    let log = logged_during(|| async {
        tracing::warn!(target: "spacetimedb_sdk::websocket", "Unexpected WebSocket message Text(\"hi\")");
    })
    .await;
    assert!(log.contains("Unexpected WebSocket message Text"), "{log}");
}

#[tokio::test]
async fn the_same_words_under_another_target_are_kept() {
    let log = logged_during(|| async {
        tracing::warn!(target: "dispatch_tui::sync", "Unexpected WebSocket message Close(None)");
    })
    .await;
    assert!(log.contains("Close(None)"), "{log}");
}
