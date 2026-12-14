//! Top-row budget indicator rendering (docs/specs/dispatch.allium:
//! TokenBudgetIndicator).
//!
//! `now` and `stale_after` are parameters rather than wall-clock reads so every
//! state is testable without sleeping (docs/conventions.md: no sleeping in
//! tests).

use crate::models::budget::{BudgetSnapshot, BudgetWindow, CodexBudget};
use crate::palette::{GREEN, MUTED, RED, YELLOW};
use ratatui::style::Style;
use ratatui::text::Span;
use std::time::Duration;

/// Colour for a used-percentage: comfortable, tightening, nearly gone.
fn window_style(pct: f64) -> Style {
    let colour = if pct > 80.0 {
        RED
    } else if pct >= 50.0 {
        YELLOW
    } else {
        GREEN
    };
    Style::default().fg(colour)
}

/// Compact countdown. Never negative: a reset already in the past reads "now".
fn format_countdown(seconds_remaining: i64) -> String {
    if seconds_remaining <= 0 {
        return "now".to_string();
    }
    let days = seconds_remaining / 86_400;
    if days > 0 {
        return format!("{days}d");
    }
    let hours = seconds_remaining / 3_600;
    let minutes = (seconds_remaining % 3_600) / 60;
    if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

fn window_text(label: &str, window: &BudgetWindow, now: i64, with_countdown: bool) -> String {
    let pct = window.clamped_percentage();
    if with_countdown {
        format!(
            "{label} {pct:.0}% \u{00B7}{}",
            format_countdown(window.resets_at.saturating_sub(now))
        )
    } else {
        format!("{label} {pct:.0}%")
    }
}

/// Keep both accounts visible through the same degradation steps before
/// falling back to the original Claude-only layout.
pub(in crate::tui::ui) fn budget_spans(
    claude: Option<&BudgetSnapshot>,
    codex: &CodexBudget,
    now: i64,
    stale_after: Duration,
    width_budget: usize,
) -> Vec<Span<'static>> {
    let claude = claude.filter(|s| s.has_windows());
    for provider in [codex, &CodexBudget::Absent] {
        for (countdown, weekly) in [(true, true), (false, true), (false, false)] {
            let mut spans = Vec::new();
            if let Some(snapshot) = claude {
                let windows = window_spans(snapshot, now, stale_after, countdown, weekly);
                if windows.is_empty() {
                    continue;
                }
                if *provider != CodexBudget::Absent {
                    spans.push(Span::raw("Claude "));
                }
                spans.extend(windows);
            }
            match provider {
                CodexBudget::Absent => {}
                CodexBudget::Unreadable => {
                    spans.push(Span::styled("Codex !  ", Style::default().fg(RED)))
                }
                CodexBudget::Unreported => {
                    spans.push(Span::styled("Codex —  ", Style::default().fg(MUTED)))
                }
                CodexBudget::Reading(snapshot) => {
                    let windows = window_spans(snapshot, now, stale_after, countdown, weekly);
                    if windows.is_empty() {
                        continue;
                    }
                    spans.push(Span::raw("Codex "));
                    spans.extend(windows);
                }
            }
            if super::shared::spans_width(&spans) <= width_budget {
                return spans;
            }
        }
        if *provider == CodexBudget::Absent {
            break;
        }
    }
    Vec::new()
}

fn window_spans(
    snapshot: &BudgetSnapshot,
    now: i64,
    stale_after: Duration,
    with_countdown: bool,
    with_seven_day: bool,
) -> Vec<Span<'static>> {
    let stale = snapshot.windows_stale(now, stale_after);
    let age_suffix = if stale {
        format!(" ({}m old)", snapshot.windows_age(now) / 60)
    } else {
        String::new()
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    if let Some(w) = snapshot.five_hour.as_ref() {
        let style = if stale {
            Style::default().fg(MUTED)
        } else {
            window_style(w.clamped_percentage())
        };
        spans.push(Span::styled(
            window_text("5h", w, now, with_countdown),
            style,
        ));
    }
    if with_seven_day {
        if let Some(w) = snapshot.seven_day.as_ref() {
            if !spans.is_empty() {
                spans.push(Span::raw("  "));
            }
            let style = if stale {
                Style::default().fg(MUTED)
            } else {
                window_style(w.clamped_percentage())
            };
            spans.push(Span::styled(
                window_text("7d", w, now, with_countdown),
                style,
            ));
        }
    }
    if spans.is_empty() {
        return Vec::new();
    }
    if !age_suffix.is_empty() {
        spans.push(Span::styled(age_suffix.clone(), Style::default().fg(MUTED)));
    }
    spans.push(Span::raw("  "));

    spans
}

// `budget_spans` is `pub(in crate::tui::ui)` — narrower than the
// `pub(in crate::tui)` visibility `src/tui/tests/` relies on for other
// render helpers (see `action_hints`/`column_color` re-exports in
// `src/tui/ui/mod.rs`), and a re-export cannot broaden an item's original
// visibility. So these tests live here, inline, rather than in
// `src/tui/tests/budget.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    fn budget_spans(
        snapshot: Option<&BudgetSnapshot>,
        now: i64,
        stale_after: Duration,
        width_budget: usize,
    ) -> Vec<Span<'static>> {
        super::budget_spans(
            snapshot,
            &CodexBudget::Absent,
            now,
            stale_after,
            width_budget,
        )
    }

    const STALE: Duration = Duration::from_secs(600);
    const WIDE: usize = 200;

    fn full(five: f64, seven: f64, captured_at: i64) -> BudgetSnapshot {
        BudgetSnapshot {
            five_hour: Some(BudgetWindow {
                used_percentage: five,
                resets_at: captured_at + 8040,
            }),
            seven_day: Some(BudgetWindow {
                used_percentage: seven,
                resets_at: captured_at + 345_600,
            }),
            model: None,
            captured_at,
            windows_captured_at: None,
        }
    }

    fn text_of(spans: &[Span<'static>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn renders_both_windows_with_percent_and_countdown() {
        let snap = full(23.4, 41.2, 1000);
        let text = text_of(&budget_spans(Some(&snap), 1000, STALE, WIDE));
        assert!(text.contains("5h 23%"), "got {text:?}");
        assert!(text.contains("7d 41%"), "got {text:?}");
        assert!(text.contains("2h14m"), "got {text:?}");
        assert!(text.contains("4d"), "got {text:?}");
    }

    #[test]
    fn no_snapshot_renders_nothing() {
        assert!(budget_spans(None, 0, STALE, WIDE).is_empty());
    }

    #[test]
    fn omits_absent_window() {
        let snap = BudgetSnapshot {
            five_hour: Some(BudgetWindow {
                used_percentage: 5.0,
                resets_at: 60,
            }),
            seven_day: None,
            model: None,
            captured_at: 0,
            windows_captured_at: None,
        };
        let text = text_of(&budget_spans(Some(&snap), 0, STALE, WIDE));
        assert!(text.contains("5h"));
        assert!(!text.contains("7d"));
    }

    #[test]
    fn colours_by_threshold() {
        let green = budget_spans(Some(&full(10.0, 10.0, 0)), 0, STALE, WIDE);
        let yellow = budget_spans(Some(&full(65.0, 65.0, 0)), 0, STALE, WIDE);
        let red = budget_spans(Some(&full(91.0, 91.0, 0)), 0, STALE, WIDE);
        assert!(green.iter().any(|s| s.style.fg == Some(GREEN)));
        assert!(yellow.iter().any(|s| s.style.fg == Some(YELLOW)));
        assert!(red.iter().any(|s| s.style.fg == Some(RED)));
    }

    #[test]
    fn reset_in_the_past_renders_now_not_a_negative_countdown() {
        let snap = BudgetSnapshot {
            five_hour: Some(BudgetWindow {
                used_percentage: 5.0,
                resets_at: 100,
            }),
            seven_day: None,
            model: None,
            captured_at: 100,
            windows_captured_at: None,
        };
        let text = text_of(&budget_spans(Some(&snap), 500, STALE, WIDE));
        assert!(text.contains("now"), "got {text:?}");
        assert!(
            !text.contains('-'),
            "must never render a negative countdown: {text:?}"
        );
    }

    #[test]
    fn clamps_out_of_range_percentage() {
        let snap = BudgetSnapshot {
            five_hour: Some(BudgetWindow {
                used_percentage: 231.0,
                resets_at: 0,
            }),
            seven_day: Some(BudgetWindow {
                used_percentage: -9.0,
                resets_at: 0,
            }),
            model: None,
            captured_at: 0,
            windows_captured_at: None,
        };
        let text = text_of(&budget_spans(Some(&snap), 0, STALE, WIDE));
        assert!(text.contains("5h 100%"), "got {text:?}");
        assert!(text.contains("7d 0%"), "got {text:?}");
    }

    #[test]
    fn staleness_follows_the_windows_not_a_later_model_only_write() {
        let snap = BudgetSnapshot {
            captured_at: 2000,
            windows_captured_at: Some(0),
            ..full(23.0, 41.0, 0)
        };
        let spans = budget_spans(Some(&snap), 2000, STALE, WIDE);
        assert!(
            text_of(&spans).contains("(33m old)"),
            "got {:?}",
            text_of(&spans)
        );
    }

    #[test]
    fn stale_snapshot_is_dimmed_and_shows_age() {
        let snap = full(23.0, 41.0, 0);
        let text = text_of(&budget_spans(Some(&snap), 1_020, STALE, WIDE));
        assert!(text.contains("17m old"), "got {text:?}");
    }

    #[test]
    fn fresh_snapshot_shows_no_age_suffix() {
        let snap = full(23.0, 41.0, 0);
        let text = text_of(&budget_spans(Some(&snap), 60, STALE, WIDE));
        assert!(!text.contains("old"), "got {text:?}");
    }

    #[test]
    fn degrades_by_dropping_countdowns_first() {
        let snap = full(23.0, 41.0, 0);
        let text = text_of(&budget_spans(Some(&snap), 0, STALE, 18));
        assert!(
            text.contains("5h 23%") && text.contains("7d 41%"),
            "got {text:?}"
        );
        assert!(
            !text.contains('\u{00B7}'),
            "countdowns must be dropped first: {text:?}"
        );
    }

    #[test]
    fn degrades_by_dropping_seven_day_next() {
        let snap = full(23.0, 41.0, 0);
        let text = text_of(&budget_spans(Some(&snap), 0, STALE, 10));
        assert!(text.contains("5h 23%"), "got {text:?}");
        assert!(!text.contains("7d"), "got {text:?}");
    }

    #[test]
    fn degrades_to_nothing_when_hopeless() {
        let snap = full(23.0, 41.0, 0);
        assert!(budget_spans(Some(&snap), 0, STALE, 3).is_empty());
    }

    #[test]
    fn codex_degrades_with_claude_and_ages_independently() {
        let claude = full(10., 20., 1000);
        let codex = CodexBudget::Reading(full(55., 9., 0));
        let render = |width| {
            text_of(&super::budget_spans(
                Some(&claude),
                &codex,
                1000,
                STALE,
                width,
            ))
        };
        assert_eq!(render(200).matches("old").count(), 1);
        assert_eq!(render(44), "Claude 5h 10%  Codex 5h 55% (16m old)  ");
        assert_eq!(render(10), "5h 10%  ");
        let alone = text_of(&super::budget_spans(None, &codex, 0, STALE, 200));
        assert!(alone.starts_with("Codex 5h 55%"));
    }
}
