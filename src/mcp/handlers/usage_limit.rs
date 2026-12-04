use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::budget::{BudgetSnapshot, BudgetWindow, BUDGET_STALE_AFTER};

use super::types::{parse_args, JsonRpcResponse};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadUsageLimitArgs {}

/// Read the Claude subscription windows from the per-machine snapshot; writes
/// nothing. See `ReadUsageLimitViaMcp` in `docs/specs/mcp-task-tools.allium`.
pub(super) async fn handle_usage_limit_read(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    if let Err(resp) = parse_args::<ReadUsageLimitArgs>(&id, args) {
        return resp;
    }
    tracing::info!("MCP usage-limit_read");
    let path = state.usage_limit_snapshot.clone();
    let loaded = tokio::task::spawn_blocking(move || BudgetSnapshot::load(&path))
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r);
    let text = match loaded {
        Ok(snapshot) => render_usage_limit(snapshot.as_ref(), chrono::Utc::now().timestamp()),
        Err(e) => format!(
            "The Claude usage-limit snapshot at {} cannot be read: {e:#}. This is not \"no reading \
yet\": the file is there but broken. The next status-line update of a session dispatch started \
rewrites it.",
            state.usage_limit_snapshot.display()
        ),
    };
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

/// The reply text for a snapshot read at `now` (Unix seconds).
pub(super) fn render_usage_limit(snapshot: Option<&BudgetSnapshot>, now: i64) -> String {
    let Some(snap) = snapshot.filter(|s| s.has_windows()) else {
        return "No Claude usage-limit reading on this machine yet. Claude Code sessions that \
dispatch starts report the 5-hour and 7-day windows through their status line; API-key and \
cloud-provider logins report none. This does not mean 0% used."
            .to_string();
    };
    let mut lines = vec![format!(
        "Claude subscription usage limits, account-wide, last recorded {} ago by the status line \
of a session dispatch started. The numbers are as of that session's latest Claude reply, which \
can be earlier, so use since then is not counted:",
        span(snap.windows_age(now))
    )];
    lines.push(window_line("5-hour window", snap.five_hour.as_ref(), now));
    lines.push(window_line("7-day window", snap.seven_day.as_ref(), now));
    if snap.windows_stale(now, BUDGET_STALE_AFTER) {
        lines.push(format!(
            "This reading is older than {}, so use since then is not counted. It refreshes when \
the status line of a session dispatch started updates.",
            span(BUDGET_STALE_AFTER.as_secs() as i64)
        ));
    }
    lines.join("\n")
}

fn window_line(label: &str, window: Option<&BudgetWindow>, now: i64) -> String {
    let Some(w) = window else {
        return format!("- {label}: not reported");
    };
    let used = w.clamped_percentage().round();
    let resets = chrono::DateTime::from_timestamp(w.resets_at, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "at an unknown time".to_string());
    if w.resets_at <= now {
        format!("- {label}: {used}% used at the reading; it has reset since ({resets})")
    } else {
        format!(
            "- {label}: {used}% used, resets {resets} (in {})",
            span(w.resets_at - now)
        )
    }
}

/// A length of time as its two largest units: `3d 4h`, `2h 10m`, `25m`.
fn span(secs: i64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3_600, secs % 3_600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}
