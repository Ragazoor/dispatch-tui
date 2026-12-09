//! Plain-text fitting helpers shared by every drawing surface: the board
//! (`tui`) and the agent-tree panes (`agent_tree`, through `epic_header`).

/// Truncate a string to at most `max` characters, appending "…" if truncated.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let truncated: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", truncated)
    }
}

/// Separator joining ancestor-breadcrumb segments in the epic-view border
/// title.
pub const BREADCRUMB_SEPARATOR: &str = " › ";

/// The most characters one epic title takes in that breadcrumb before it is
/// truncated (`board-layout.allium`: `config.breadcrumb_segment_max_chars`).
pub const BREADCRUMB_SEGMENT_MAX_CHARS: usize = 30;

/// `n` as a `u16`, or `u16::MAX` when it does not fit: a size past the
/// terminal's range draws at the edge.
pub fn saturating_u16(n: impl TryInto<u16>) -> u16 {
    #[expect(
        clippy::disallowed_methods,
        reason = "saturates: a count past the type's range draws at its maximum"
    )]
    n.try_into().unwrap_or(u16::MAX)
}
