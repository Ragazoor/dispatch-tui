//! Subscription rate-limit windows and the active model — the data
//! behind the top-row budget and model indicators (see docs/specs/
//! dispatch.allium: TokenBudgetIndicator, ActiveModelIndicator).
//!
//! Deliberately unrelated to `super::usage`: that module counts keybindings and
//! MCP tool calls. These are subscription budget windows.

use serde::{Deserialize, Serialize};

/// `core.allium: config.budget_stale_after`: a snapshot older than this is
/// stale, both to the top-row indicators and to `usage-limit_read`.
pub const BUDGET_STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(600);

/// One rolling rate-limit window as reported by the statusLine hook payload.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BudgetWindow {
    pub used_percentage: f64,
    /// Unix epoch seconds at which this window resets.
    pub resets_at: i64,
}

impl BudgetWindow {
    /// Percentage constrained to 0..=100. The upstream field is documented as
    /// 0-100 but is not validated here. NaN values are treated as 0.0 to prevent
    /// nonsense colour or text — a missing/garbage reading should read as "no
    /// information", and 0 is the safe end for a used-percentage.
    pub fn clamped_percentage(&self) -> f64 {
        if self.used_percentage.is_nan() {
            0.0
        } else {
            self.used_percentage.clamp(0.0, 100.0)
        }
    }

    fn from_json(value: &serde_json::Value) -> Option<Self> {
        Some(Self {
            used_percentage: value.get("used_percentage")?.as_f64()?,
            resets_at: value.get("resets_at")?.as_i64()?,
        })
    }
}

/// Availability of account limits in local Codex sessions.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum CodexBudget {
    #[default]
    Absent,
    Unreported,
    Unreadable,
    Reading(BudgetSnapshot),
}

/// Latest-wins snapshot of the account-global budget windows and active model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<BudgetWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<BudgetWindow>,
    /// The model's display_name, verbatim (see docs/specs/dispatch.allium:
    /// ActiveModelIndicator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Unix epoch seconds at which this snapshot was captured.
    pub captured_at: i64,
    /// When the windows were captured, if earlier than `captured_at`: a
    /// model-only write carries them forward (observability.allium:
    /// ModelOnlyWriteKeepsTheWindows). `None` means `captured_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_captured_at: Option<i64>,
}

impl BudgetSnapshot {
    /// Extract the budget windows and active model from a statusLine hook
    /// payload.
    ///
    /// Returns `None` when the payload carries neither rate-limit windows nor
    /// a model — the normal steady state for a session that has not yet had
    /// an API response. A partially-specified window is dropped rather than
    /// defaulted, so an unknown percentage never renders as 0%.
    pub fn from_status_payload(payload: &serde_json::Value, captured_at: i64) -> Option<Self> {
        let limits = payload.get("rate_limits");
        let five_hour = limits
            .and_then(|limits| limits.get("five_hour"))
            .and_then(BudgetWindow::from_json);
        let seven_day = limits
            .and_then(|limits| limits.get("seven_day"))
            .and_then(BudgetWindow::from_json);
        let model = payload
            .get("model")
            .and_then(|m| m.get("display_name"))
            .and_then(|d| d.as_str())
            .map(|s| s.to_string());
        if five_hour.is_none() && seven_day.is_none() && model.is_none() {
            return None;
        }
        Some(Self {
            five_hour,
            seven_day,
            model,
            captured_at,
            windows_captured_at: None,
        })
    }

    /// Whether the model reading is old enough to be dimmed
    /// (docs/specs/dispatch.allium: ActiveModelIndicator's `DimmedWhenStale`).
    pub fn model_stale(&self, now: i64, stale_after: std::time::Duration) -> bool {
        Self::age_since(self.captured_at, now) as u64 > stale_after.as_secs()
    }

    /// When the windows were captured: `windows_captured_at`, else `captured_at`.
    fn windows_at(&self) -> i64 {
        self.windows_captured_at.unwrap_or(self.captured_at)
    }

    /// Seconds since the windows were captured, never negative.
    pub fn windows_age(&self, now: i64) -> i64 {
        Self::age_since(self.windows_at(), now)
    }

    /// Whether the windows are old enough to be dimmed
    /// (docs/specs/dispatch.allium: TokenBudgetIndicator's `DimmedWhenStale`).
    pub fn windows_stale(&self, now: i64, stale_after: std::time::Duration) -> bool {
        self.windows_age(now) as u64 > stale_after.as_secs()
    }

    fn age_since(at: i64, now: i64) -> i64 {
        now.saturating_sub(at).max(0)
    }

    /// Whether it carries a rate-limit window; one without is no reading.
    pub fn has_windows(&self) -> bool {
        self.five_hour.is_some() || self.seven_day.is_some()
    }

    /// What to publish over the snapshot read as `published`: this snapshot,
    /// given `published`'s windows and their capture time when it has none
    /// of its own; nothing when its own windows are older than
    /// `published`'s, or when it has none and `published` could not be read
    /// (observability.allium: ModelOnlyWriteKeepsTheWindows,
    /// OlderWindowsNeverReplaceNewer).
    pub fn over(self, published: anyhow::Result<Option<Self>>) -> Option<Self> {
        let published = match published {
            Ok(published) => published,
            Err(_) => return self.has_windows().then_some(self),
        };
        let Some(p) = published.filter(|p| p.has_windows()) else {
            return Some(self);
        };
        if !self.has_windows() {
            return Some(Self {
                five_hour: p.five_hour,
                seven_day: p.seven_day,
                windows_captured_at: Some(p.windows_at()),
                ..self
            });
        }
        (self.captured_at >= p.windows_at()).then_some(self)
    }

    /// The snapshot at `path`; `None` when there is no file.
    /// Blocking: call it off the async runtime.
    pub fn load(path: &std::path::Path) -> anyhow::Result<Option<Self>> {
        use anyhow::Context;
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        serde_json::from_str(&text)
            .map(Some)
            .with_context(|| format!("parsing {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_both_windows() {
        let payload = json!({
            "rate_limits": {
                "five_hour": { "used_percentage": 23.5, "resets_at": 1738425600_i64 },
                "seven_day": { "used_percentage": 41.2, "resets_at": 1738857600_i64 }
            }
        });
        let snap = BudgetSnapshot::from_status_payload(&payload, 1738421000).unwrap();
        assert_eq!(snap.five_hour.unwrap().used_percentage, 23.5);
        assert_eq!(snap.seven_day.unwrap().resets_at, 1738857600);
        assert_eq!(snap.captured_at, 1738421000);
    }

    #[test]
    fn parses_five_hour_only() {
        let payload = json!({
            "rate_limits": {
                "five_hour": { "used_percentage": 10.0, "resets_at": 1_i64 }
            }
        });
        let snap = BudgetSnapshot::from_status_payload(&payload, 0).unwrap();
        assert!(snap.five_hour.is_some());
        assert!(snap.seven_day.is_none());
    }

    #[test]
    fn model_only_payload_produces_snapshot_with_no_windows() {
        // API-key and cloud-provider auth never emit rate_limits at all, but
        // the active model must still be captured (observability.allium:
        // StatusLineDecorator's SnapshotWrittenWhenEitherFieldPresent).
        let payload = json!({ "model": { "display_name": "Opus" } });
        let snap = BudgetSnapshot::from_status_payload(&payload, 0).unwrap();
        assert_eq!(snap.model.as_deref(), Some("Opus"));
        assert!(snap.five_hour.is_none());
        assert!(snap.seven_day.is_none());
    }

    #[test]
    fn neither_windows_nor_model_is_none() {
        let payload = json!({ "rate_limits": {} });
        assert!(BudgetSnapshot::from_status_payload(&payload, 0).is_none());
        assert!(BudgetSnapshot::from_status_payload(&json!({}), 0).is_none());
    }

    #[test]
    fn parses_model_alongside_windows() {
        let payload = json!({
            "model": { "display_name": "Sonnet 5" },
            "rate_limits": {
                "five_hour": { "used_percentage": 10.0, "resets_at": 1 }
            }
        });
        let snap = BudgetSnapshot::from_status_payload(&payload, 0).unwrap();
        assert_eq!(snap.model.as_deref(), Some("Sonnet 5"));
        assert!(snap.five_hour.is_some());
    }

    #[test]
    fn model_without_display_name_is_ignored() {
        let payload = json!({
            "model": {},
            "rate_limits": { "five_hour": { "used_percentage": 1.0, "resets_at": 1 } }
        });
        let snap = BudgetSnapshot::from_status_payload(&payload, 0).unwrap();
        assert!(snap.model.is_none());
    }

    #[test]
    fn window_missing_fields_is_skipped_not_defaulted() {
        // A window without used_percentage must not become 0% — that would
        // read as "plenty left" when we simply do not know.
        let payload = json!({
            "rate_limits": { "five_hour": { "resets_at": 5_i64 } }
        });
        assert!(BudgetSnapshot::from_status_payload(&payload, 0).is_none());
    }

    #[test]
    fn clamps_percentage_out_of_range() {
        let high = BudgetWindow {
            used_percentage: 137.0,
            resets_at: 0,
        };
        let low = BudgetWindow {
            used_percentage: -4.0,
            resets_at: 0,
        };
        assert_eq!(high.clamped_percentage(), 100.0);
        assert_eq!(low.clamped_percentage(), 0.0);
    }

    #[test]
    fn clamps_nan_to_zero() {
        let nan_window = BudgetWindow {
            used_percentage: f64::NAN,
            resets_at: 0,
        };
        assert_eq!(nan_window.clamped_percentage(), 0.0);
    }

    #[test]
    fn a_missing_snapshot_loads_as_no_reading() {
        let tmp = tempfile::tempdir().unwrap();
        let loaded = BudgetSnapshot::load(&tmp.path().join("rate-limits.json")).unwrap();
        assert!(loaded.is_none());
    }

    #[test]
    fn a_corrupt_snapshot_is_an_error_naming_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rate-limits.json");
        std::fs::write(&path, "{not json").unwrap();
        let err = BudgetSnapshot::load(&path).unwrap_err();
        assert!(
            format!("{err:#}").contains(&path.display().to_string()),
            "got: {err:#}"
        );
    }

    #[test]
    fn a_snapshot_without_windows_captured_at_dates_its_windows_by_captured_at() {
        let snap: BudgetSnapshot = serde_json::from_str(
            r#"{"five_hour":{"used_percentage":1.0,"resets_at":9},"captured_at":100}"#,
        )
        .unwrap();
        assert_eq!(snap.windows_age(160), 60);
    }

    #[test]
    fn round_trips_through_json() {
        let snap = BudgetSnapshot {
            five_hour: Some(BudgetWindow {
                used_percentage: 1.5,
                resets_at: 2,
            }),
            seven_day: None,
            model: Some("Sonnet 5".to_string()),
            captured_at: 3,
            windows_captured_at: None,
        };
        let text = serde_json::to_string(&snap).unwrap();
        let back: BudgetSnapshot = serde_json::from_str(&text).unwrap();
        assert_eq!(snap, back);
    }
}
