//! Budget-snapshot refresh executor.

use crate::models::budget::{BudgetSnapshot, BudgetWindow, CodexBudget};
use crate::notify::notify;
use crate::tui::types::Message;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

impl super::TuiRuntime {
    /// Read the budget snapshot file off the event loop and report it via
    /// `BudgetMessage::Updated`. Drives the top-row budget indicator
    /// (docs/specs/dispatch.allium: TokenBudgetIndicator).
    ///
    /// `std::fs` is forbidden in async handlers (docs/conventions.md), hence
    /// `spawn_blocking`.
    pub(super) fn exec_refresh_budget(&self) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let path = self.budget_snapshot_path.clone();
        let home = self.runner.codex_home();
        tokio::task::spawn_blocking(move || {
            let snapshot = BudgetSnapshot::load(&path).map_err(|e| format!("{e:#}"));
            let codex = home.as_deref().map(read_codex).unwrap_or_default();
            notify(
                &tx,
                Message::Budget(crate::tui::messages::BudgetMessage::Updated(
                    snapshot, codex,
                )),
            );
        })
    }
}

// A resumed session can have an old filename. Select by modification time,
// then compare event timestamps (including fractional seconds) across files.
fn read_codex(home: &Path) -> CodexBudget {
    const RECENT: usize = 8;
    let mut fallback = CodexBudget::Absent;
    let mut files = Vec::new();
    for path in crate::dispatch::codex_rollouts(home) {
        match path.and_then(|path| {
            let metadata = path.symlink_metadata()?;
            if !metadata.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok((metadata.modified()?, path))
        }) {
            Ok(file) => files.push(file),
            Err(_) => fallback = CodexBudget::Unreadable,
        }
    }
    if files.len() > RECENT {
        files.select_nth_unstable_by(RECENT, |a, b| b.cmp(a));
        files.truncate(RECENT);
    }
    let mut latest = None;
    for (_, path) in files {
        if fallback == CodexBudget::Absent {
            fallback = CodexBudget::Unreported;
        }
        match read_tail(&path) {
            Ok(Some(event)) if latest.as_ref().is_none_or(|(time, _)| event.0 > *time) => {
                latest = Some(event)
            }
            Err(_) => fallback = CodexBudget::Unreadable,
            _ => {}
        }
    }
    latest.map_or(fallback, |(_, snapshot)| CodexBudget::Reading(snapshot))
}

type Reading = (chrono::DateTime<chrono::FixedOffset>, BudgetSnapshot);

fn read_tail(path: &Path) -> io::Result<Option<Reading>> {
    const BYTES: u64 = 128 * 1024;
    let mut file = std::fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(BYTES).read_to_end(&mut buf)?;
    let mut invalid = false;
    let mut latest = None;
    for line in buf
        .split(|b| *b == b'\n')
        .skip(usize::from(start != 0))
        .filter(|l| !l.is_empty())
    {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            invalid = true;
            continue;
        };
        match reading(&value) {
            Ok(Some(event)) if latest.as_ref().is_none_or(|(time, _)| event.0 > *time) => {
                latest = Some(event)
            }
            Err(_) => invalid = true,
            _ => {}
        }
    }
    if invalid && latest.is_none() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(latest)
}

fn reading(event: &serde_json::Value) -> io::Result<Option<Reading>> {
    let payload = &event["payload"];
    let limits = &payload["rate_limits"];
    if event["type"] != "event_msg"
        || payload["type"] != "token_count"
        || limits
            .get("limit_id")
            .is_some_and(|id| !id.is_null() && id != "codex")
    {
        return Ok(None);
    }
    let window = |minutes: i64| {
        [&limits["primary"], &limits["secondary"]]
            .into_iter()
            .find(|w| w["window_minutes"] == minutes)
            .and_then(|w| {
                Some(BudgetWindow {
                    used_percentage: w["used_percent"].as_f64()?,
                    resets_at: w["resets_at"].as_i64()?,
                })
            })
    };
    let five_hour = window(300);
    let seven_day = window(10080);
    if five_hour.is_none() && seven_day.is_none() {
        return Ok(None);
    }
    let timestamp = event["timestamp"]
        .as_str()
        .ok_or(io::ErrorKind::InvalidData)?;
    let time = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let snapshot = BudgetSnapshot {
        five_hour,
        seven_day,
        model: None,
        captured_at: time.timestamp(),
        windows_captured_at: None,
    };
    Ok(Some((time, snapshot)))
}
