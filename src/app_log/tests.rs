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

#[tokio::test]
async fn a_panic_is_written_to_the_log_with_where_it_happened() {
    crate::app_log::log_panics();
    let log = logged_during(|| async {
        let caught = std::panic::catch_unwind(|| panic!("the probe gave up"));
        assert!(caught.is_err());
    })
    .await;
    assert!(log.contains("ERROR"), "{log}");
    assert!(log.contains("the probe gave up"), "{log}");
    assert!(log.contains("src/app_log/tests.rs"), "{log}");
}

#[tokio::test]
async fn a_task_that_panicked_is_logged_when_joined() {
    let mut joined = Some(());
    let log = logged_during(|| async {
        joined = crate::app_log::join_logged(
            tokio::spawn(async { panic!("the probe task gave up") }),
            "the probe task",
        )
        .await;
    })
    .await;
    assert_eq!(joined, None);
    assert!(
        log.contains("a task panicked; its panic is logged above"),
        "{log}"
    );
    assert!(log.contains("task=\"the probe task\""), "{log}");
}

#[tokio::test]
async fn a_task_that_finished_hands_back_its_value() {
    let joined = crate::app_log::join_logged(tokio::spawn(async { 7 }), "the probe task").await;
    assert_eq!(joined, Some(7));
}
