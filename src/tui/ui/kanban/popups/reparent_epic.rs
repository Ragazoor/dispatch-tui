//! Reparent-epic tree picker overlay.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::Text,
    widgets::{Block, BorderType, Paragraph},
    Frame,
};
use std::collections::HashSet;

use crate::keybindings::{
    hint_keys, hint_row_keys, keys_of, short_key_form, KeyBinding, KeyNamespace,
};
use crate::models::{Epic, EpicId};
use crate::palette::{MUTED, PURPLE};
use crate::tui::ui::shared::{centered_x, open_overlay, titled_block};
use crate::tui::{types::REPARENT_NO_PARENT_SENTINEL, App, InputMode};

pub(in crate::tui::ui::kanban) fn render_reparent_epic_overlay(
    frame: &mut Frame,
    app: &App,
    area: Rect,
) {
    let picker = match &app.interaction.reparent_picker {
        Some(p)
            if matches!(
                app.input.mode,
                InputMode::ReparentEpic(_) | InputMode::ConfirmReparentEpic { .. }
            ) =>
        {
            p
        }
        _ => return,
    };

    let title = app
        .board
        .epics
        .iter()
        .find(|e| e.id == picker.epic_id)
        .map(|e| format!(" Reparent epic: \"{}\" ", e.title))
        .unwrap_or_else(|| " Reparent epic ".to_string());

    let hint = tree_picker_hint(
        app.key_table,
        KeyNamespace::BoardPickerReparentEpic,
        "reparent_picker",
    );
    render_tree_picker(
        frame,
        area,
        &title,
        &hint,
        &picker.items,
        &picker.tree_state,
    );
}

pub(in crate::tui::ui::kanban) fn render_move_task_overlay(
    frame: &mut Frame,
    app: &App,
    area: Rect,
) {
    let picker = match &app.interaction.move_task_picker {
        Some(p)
            if matches!(
                app.input.mode,
                InputMode::MoveTaskToEpic(_) | InputMode::ConfirmMoveTaskToEpic { .. }
            ) =>
        {
            p
        }
        _ => return,
    };

    let title = app
        .board
        .tasks
        .iter()
        .find(|t| t.id == picker.task_id)
        .map(|t| format!(" Move task: \"{}\" ", t.title))
        .unwrap_or_else(|| " Move task to epic ".to_string());

    let hint = tree_picker_hint(
        app.key_table,
        KeyNamespace::BoardPickerMoveToEpic,
        "move_to_epic_picker",
    );
    render_tree_picker(
        frame,
        area,
        &title,
        &hint,
        &picker.items,
        &picker.tree_state,
    );
}

/// The tree picker's footer, built from the rows of `ns` whose actions start
/// with `prefix` (`HintsNameOnlyTableKeys`). The fold keys pair the collapse
/// row's keys with the expand row's, by position (`h/l/←/→`).
fn tree_picker_hint(table: &'static [KeyBinding], ns: KeyNamespace, prefix: &str) -> String {
    let action = |name: &str| format!("{prefix}_{name}");
    let navigate = hint_keys(table, ns, &[(&action("down"), "j"), (&action("up"), "k")]);
    let collapse = keys_of(table, ns, &action("collapse"));
    let expand = keys_of(table, ns, &action("expand"));
    let fold: Vec<&str> = collapse
        .iter()
        .zip(&expand)
        .flat_map(|(c, e)| [short_key_form(c), short_key_form(e)])
        .collect();
    format!(
        " {navigate}:navigate  {}:fold  {}:select  {}:cancel",
        fold.join("/"),
        hint_row_keys(table, ns, &action("confirm"), &["Space", "Enter"]),
        hint_row_keys(table, ns, &action("cancel"), &["q", "Esc"]),
    )
}

/// Shared magenta-bordered tree picker overlay used by both the reparent-epic
/// and move-task-to-epic flows: centered box, a hint footer, and a stateful
/// `tui_tree_widget::Tree` rendered from the pre-built `items`.
fn render_tree_picker(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    hint: &str,
    items: &[tui_tree_widget::TreeItem<'static, String>],
    tree_state: &std::cell::RefCell<tui_tree_widget::TreeState<String>>,
) {
    let overlay_width = (area.width * 50 / 100).clamp(30, 80);
    let overlay_height = area.height.saturating_sub(4).max(10);
    // Horizontally centred, but top-pinned two rows below the board — not
    // `centered_rect`, which centres on both axes.
    let overlay_area = Rect::new(
        centered_x(area, overlay_width),
        area.y + 2,
        overlay_width,
        overlay_height,
    );

    let block = titled_block(PURPLE, BorderType::Rounded, title.to_string());

    let inner_area = open_overlay(frame, overlay_area, block);

    // Split inner area: tree above, hint line at bottom
    let footer_area = Rect {
        y: inner_area.y + inner_area.height.saturating_sub(1),
        height: 1,
        ..inner_area
    };
    let tree_area = Rect {
        height: inner_area.height.saturating_sub(1),
        ..inner_area
    };

    let hints = Paragraph::new(hint.to_string()).style(Style::default().fg(MUTED));
    frame.render_widget(hints, footer_area);

    let tree = match tui_tree_widget::Tree::new(items) {
        Ok(t) => t
            .block(Block::default())
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        Err(_) => return,
    };

    frame.render_stateful_widget(tree, tree_area, &mut tree_state.borrow_mut());
}

/// Build the reparent picker tree from the pre-filtered `eligible` epics.
///
/// Eligibility (target/descendant exclusion, status, board filter) is decided
/// by `BoardView::reparent_target_epics`. Here we only assemble the
/// hierarchy. Because status filtering can drop a parent while keeping an
/// eligible child, any epic whose `parent_epic_id` is not itself eligible is
/// re-rooted to the top level so it stays selectable.
pub(in crate::tui) fn build_reparent_tree(
    eligible: &[&Epic],
) -> Vec<tui_tree_widget::TreeItem<'static, String>> {
    let no_parent = tui_tree_widget::TreeItem::new_leaf(
        REPARENT_NO_PARENT_SENTINEL.to_string(),
        Text::raw("— no parent —"),
    );
    let eligible_ids: HashSet<EpicId> = eligible.iter().map(|e| e.id).collect();
    let mut items = vec![no_parent];
    items.extend(build_epic_nodes(eligible, &eligible_ids, None));
    items
}

/// A tree state with the cursor on `epic` and its ancestors expanded, so the
/// row is visible. Falls back to the first row ("— no parent —") when `epic`
/// is `None` or is not among `items`.
pub(in crate::tui) fn tree_state_at(
    items: &[tui_tree_widget::TreeItem<'static, String>],
    epic: Option<EpicId>,
) -> tui_tree_widget::TreeState<String> {
    fn path_to(
        items: &[tui_tree_widget::TreeItem<'static, String>],
        id: &str,
    ) -> Option<Vec<String>> {
        items.iter().find_map(|item| {
            if item.identifier() == id {
                return Some(vec![id.to_string()]);
            }
            let mut rest = path_to(item.children(), id)?;
            rest.insert(0, item.identifier().clone());
            Some(rest)
        })
    }
    let mut state = tui_tree_widget::TreeState::default();
    let path = epic.and_then(|e| path_to(items, &format!("epic:{}", e)));
    let path = path.unwrap_or_else(|| vec![REPARENT_NO_PARENT_SENTINEL.to_string()]);
    for depth in 1..path.len() {
        state.open(path[..depth].to_vec());
    }
    state.select(path);
    state
}

fn build_epic_nodes(
    epics: &[&Epic],
    eligible_ids: &HashSet<EpicId>,
    parent_id: Option<EpicId>,
) -> Vec<tui_tree_widget::TreeItem<'static, String>> {
    epics
        .iter()
        .filter(|e| match parent_id {
            // Top level: epics with no parent, or whose parent was filtered out
            // (re-rooted orphans).
            None => e.parent_epic_id.is_none_or(|p| !eligible_ids.contains(&p)),
            Some(pid) => e.parent_epic_id == Some(pid),
        })
        .filter_map(|e| {
            let children = build_epic_nodes(epics, eligible_ids, Some(e.id));
            let id = format!("epic:{}", e.id);
            if children.is_empty() {
                Some(tui_tree_widget::TreeItem::new_leaf(
                    id,
                    Text::from(e.title.clone()),
                ))
            } else {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "children carry distinct epic ids, so TreeItem::new's duplicate-identifier error cannot happen"
                )]
                tui_tree_widget::TreeItem::new(id, Text::from(e.title.clone()), children).ok()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::EpicBuilder;

    fn epic(id: u128, parent: Option<u128>) -> Epic {
        EpicBuilder::new(id).parent(parent).build()
    }

    /// Top-level identifiers in the built tree, in order, excluding the
    /// "— no parent —" sentinel.
    fn root_ids(items: &[tui_tree_widget::TreeItem<'static, String>]) -> Vec<String> {
        items
            .iter()
            .map(|i| i.identifier().clone())
            .filter(|id| id != REPARENT_NO_PARENT_SENTINEL)
            .collect()
    }

    #[test]
    fn first_item_is_no_parent_sentinel() {
        let items = build_reparent_tree(&[]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].identifier(), REPARENT_NO_PARENT_SENTINEL);
    }

    #[test]
    fn nested_epics_render_under_their_parent() {
        let e1 = epic(1, None);
        let e2 = epic(2, Some(1));
        let eligible = [&e1, &e2];
        let items = build_reparent_tree(&eligible);
        // Only epic 1 is at the top level; epic 2 is nested under it.
        assert_eq!(
            root_ids(&items),
            vec!["epic:00000000-0000-0000-0000-000000000001"]
        );
    }

    #[test]
    fn orphaned_child_is_rerooted_when_parent_filtered_out() {
        // Parent epic 1 is NOT eligible (e.g. it was Done); child epic 2 is.
        // Epic 2 must still appear, re-rooted to the top level.
        let e2 = epic(2, Some(1));
        let eligible = [&e2];
        let items = build_reparent_tree(&eligible);
        assert_eq!(
            root_ids(&items),
            vec!["epic:00000000-0000-0000-0000-000000000002"]
        );
    }
}
