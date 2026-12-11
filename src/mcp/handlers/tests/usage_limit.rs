//! `ReadUsageLimitViaMcp` (docs/specs/mcp-task-tools.allium).

use std::sync::Arc;

use serde_json::json;

use super::super::usage_limit::render_usage_limit;
use super::{call, extract_response_text, test_state, tool_definitions};
use crate::embeddings::EmbeddingService;
use crate::mcp::{McpDeps, McpState};
use crate::models::budget::{BudgetSnapshot, BudgetWindow};
use crate::store::{self, Store};

/// 2026-12-04 10:30:00 UTC.
const NOW: i64 = 1796380200;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

fn window(used_percentage: f64, resets_at: i64) -> Option<BudgetWindow> {
    Some(BudgetWindow {
        used_percentage,
        resets_at,
    })
}

fn snapshot(
    five_hour: Option<BudgetWindow>,
    seven_day: Option<BudgetWindow>,
    captured_at: i64,
) -> BudgetSnapshot {
    BudgetSnapshot {
        five_hour,
        seven_day,
        model: Some("Opus 5.5".to_string()),
        captured_at,
        windows_captured_at: None,
    }
}

#[test]
fn each_window_shows_its_percentage_reset_time_and_time_left() {
    let snap = snapshot(
        window(42.4, NOW + 2 * HOUR + 10 * MINUTE),
        window(12.0, NOW + 3 * DAY + 4 * HOUR),
        NOW - 3 * MINUTE,
    );
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(
        text.contains("5-hour window: 42% used, resets 2026-12-04 12:40 UTC (in 2h 10m)"),
        "got: {text}"
    );
    assert!(
        text.contains("7-day window: 12% used, resets 2026-12-07 14:30 UTC (in 3d 4h)"),
        "got: {text}"
    );
    assert!(text.contains("3m ago"), "got: {text}");
}

#[test]
fn a_fresh_reading_does_not_call_itself_stale() {
    let snap = snapshot(window(5.0, NOW + HOUR), None, NOW - 3 * MINUTE);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(!text.contains("older than"), "got: {text}");
}

#[test]
fn a_window_the_snapshot_lacks_is_named_as_not_reported() {
    let snap = snapshot(window(5.0, NOW + HOUR), None, NOW);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(text.contains("7-day window: not reported"), "got: {text}");
}

#[test]
fn no_snapshot_is_unknown_never_zero() {
    let text = render_usage_limit(None, NOW);
    assert!(
        text.contains("No Claude usage-limit reading"),
        "got: {text}"
    );
    assert!(text.contains("does not mean 0% used"), "got: {text}");
    assert!(!text.contains("0% used,"), "got: {text}");
}

#[test]
fn a_snapshot_with_neither_window_is_unknown() {
    let snap = snapshot(None, None, NOW);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(
        text.contains("No Claude usage-limit reading"),
        "got: {text}"
    );
}

#[test]
fn a_passed_reset_says_the_window_has_reset_never_a_negative_time_left() {
    let snap = snapshot(window(97.0, NOW - 5 * MINUTE), None, NOW - 20 * MINUTE);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(text.contains("has reset since"), "got: {text}");
    assert!(!text.contains("(in "), "got: {text}");
}

#[test]
fn the_percentage_is_clamped() {
    let snap = snapshot(window(130.0, NOW + HOUR), window(-4.0, NOW + DAY), NOW);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(text.contains("5-hour window: 100% used"), "got: {text}");
    assert!(text.contains("7-day window: 0% used"), "got: {text}");
}

#[test]
fn a_stale_reading_still_gives_numbers_and_says_use_since_is_not_counted() {
    let snap = snapshot(window(64.0, NOW + HOUR), None, NOW - 25 * MINUTE);
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(text.contains("64% used"), "got: {text}");
    assert!(text.contains("25m ago"), "got: {text}");
    assert!(text.contains("older than 10m"), "got: {text}");
}

#[test]
fn the_age_is_the_windows_age_not_a_later_model_only_write() {
    let snap = BudgetSnapshot {
        windows_captured_at: Some(NOW - 25 * MINUTE),
        ..snapshot(window(64.0, NOW + HOUR), None, NOW)
    };
    let text = render_usage_limit(Some(&snap), NOW);
    assert!(text.contains("25m ago"), "got: {text}");
    assert!(text.contains("older than 10m"), "got: {text}");
}

fn state_reading(path: std::path::PathBuf) -> Arc<McpState> {
    let db: Arc<dyn store::TaskStore> = Arc::new(Store::open_in_memory().unwrap());
    Arc::new(McpState::new(
        McpDeps {
            db,
            runner: crate::process::MockProcessRunner::unused(),
            embedding_service: EmbeddingService::new_test(),
            data_dir: std::env::temp_dir(),
            key_table: crate::keybindings::KeyTableLoad::defaults(&std::env::temp_dir()),
            home: std::path::PathBuf::from("/nonexistent-test-home"),
            usage_limit_snapshot: path,
            orchestrator_rules: std::path::PathBuf::from(
                "/nonexistent-test-home/orchestrator-context",
            ),
        },
        None,
    ))
}

async fn read(state: &Arc<McpState>) -> super::JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({"name": "usage-limit_read", "arguments": {}})),
    )
    .await
}

#[tokio::test]
async fn the_tool_answers_from_the_snapshot_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rate-limits.json");
    let now = chrono::Utc::now().timestamp();
    let snap = snapshot(window(37.0, now + HOUR), window(8.0, now + DAY), now);
    std::fs::write(&path, serde_json::to_string(&snap).unwrap()).unwrap();

    let resp = read(&state_reading(path)).await;

    assert!(resp.error.is_none(), "{:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(text.contains("5-hour window: 37% used"), "got: {text}");
    assert!(text.contains("7-day window: 8% used"), "got: {text}");
}

#[tokio::test]
async fn an_unreadable_snapshot_is_a_successful_reply_naming_the_file_and_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rate-limits.json");
    std::fs::write(&path, "{not json").unwrap();

    let resp = read(&state_reading(path.clone())).await;

    assert!(resp.error.is_none(), "{:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(text.contains(&path.display().to_string()), "got: {text}");
    assert!(text.contains("cannot be read"), "got: {text}");
    assert!(text.contains("key must be a string"), "got: {text}");
    assert!(
        !text.contains("No Claude usage-limit reading"),
        "got: {text}"
    );
}

#[tokio::test]
async fn a_missing_snapshot_is_a_successful_unknown_reply() {
    let resp = read(&test_state().await).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    assert!(extract_response_text(&resp).contains("No Claude usage-limit reading"));
}

#[test]
fn the_description_names_both_windows_and_points_to_usage_read() {
    let defs = tool_definitions();
    let tool = defs["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "usage-limit_read")
        .expect("usage-limit_read is registered");
    let description = tool["description"].as_str().unwrap();
    for word in ["5-hour", "7-day", "usage_read"] {
        assert!(description.contains(word), "missing {word}: {description}");
    }
}
