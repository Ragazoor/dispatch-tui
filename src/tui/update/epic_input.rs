//! Epic creation, take-over prompt and reparent flow, as free functions over
//! the fields each step touches. The `EpicMessage` route passes the fields
//! in, so none of these is an `App` method.

use super::super::types::*;
use super::super::{truncate_title, InteractionState, TITLE_DISPLAY_LENGTH};
use crate::models::{Epic, EpicId};

/// `epics.allium: EditEpic`'s take-over prompt. Shows a y/n confirmation
/// naming the conflicting owner; the `feed_command` edit that triggered
/// this has already applied by the time this fires — see
/// `TuiRuntime::finalize_epic_edit`, which is the only emitter.
pub(in crate::tui) fn feed_owner_takeover_offered(
    input: &mut InputState,
    status: &mut StatusState,
    epic_id: EpicId,
    other_host: String,
    table: &'static [crate::keybindings::KeyBinding],
) -> Vec<Command> {
    let keys = crate::keybindings::yes_no_hint(
        table,
        crate::keybindings::KeyNamespace::BoardConfirmOverrideFeedOwner,
    );
    status.set(format!(
        "This feed is currently owned by host {other_host} — take over polling? {keys}"
    ));
    input.mode = InputMode::ConfirmOverrideFeedOwner {
        epic_id,
        other_host,
    };
    vec![]
}

pub(in crate::tui) fn start_new_epic(
    input: &mut InputState,
    status: &mut StatusState,
    view_mode: &ViewMode,
) -> Vec<Command> {
    input.mode = InputMode::InputEpicTitle;
    input.clear_buffer();
    let parent_epic_id = if let ViewMode::Epic { epic_id, .. } = *view_mode {
        Some(epic_id)
    } else {
        None
    };
    input.epic_draft = Some(EpicDraft {
        parent_epic_id,
        ..Default::default()
    });
    status.set("Epic title: ".to_string());
    vec![]
}

pub(in crate::tui) fn submit_epic_title(
    input: &mut InputState,
    status: &mut StatusState,
    value: String,
) -> Vec<Command> {
    input.clear_buffer();
    if value.is_empty() {
        input.mode = InputMode::Normal;
        status.clear();
        vec![]
    } else {
        let parent_epic_id = input.epic_draft.as_ref().and_then(|d| d.parent_epic_id);
        input.epic_draft = Some(EpicDraft {
            title: value,
            description: String::new(),
            parent_epic_id,
        });
        input.mode = InputMode::InputEpicDescription;
        status.set("Opening editor for description...".to_string());
        vec![Command::Editor(
            crate::tui::commands::EditorCommand::PopOut(EditKind::Description { is_epic: true }),
        )]
    }
}

pub(in crate::tui) fn apply_epic_description(input: &mut InputState, value: String) {
    input.clear_buffer();
    if let Some(ref mut draft) = input.epic_draft {
        draft.description = value;
    }
}

// -----------------------------------------------------------------------
// Reparent epic handlers
// -----------------------------------------------------------------------

pub(in crate::tui) fn start_reparent(
    input: &mut InputState,
    interaction: &mut InteractionState,
    epic_id: EpicId,
    items: Vec<tui_tree_widget::TreeItem<'static, String>>,
    current_parent: Option<EpicId>,
) {
    let tree_state = crate::tui::ui::tree_state_at(&items, current_parent);
    interaction.reparent_picker = Some(crate::tui::ReparentPickerState {
        epic_id,
        tree_state: std::cell::RefCell::new(tree_state),
        items,
    });
    input.mode = InputMode::ReparentEpic(epic_id);
}

pub(in crate::tui) fn reparent_navigate(interaction: &InteractionState, nav: TreeNav) -> bool {
    if let Some(picker) = &interaction.reparent_picker {
        picker.navigate(nav);
        return true;
    }
    false
}

pub(in crate::tui) fn reparent_confirm(
    input: &mut InputState,
    interaction: &InteractionState,
    status: &mut StatusState,
    epics: &[Epic],
    table: &'static [crate::keybindings::KeyBinding],
) {
    let epic_id = match input.mode {
        InputMode::ReparentEpic(id) => id,
        _ => return,
    };

    let selected_id: Option<String> = interaction
        .reparent_picker
        .as_ref()
        .and_then(|p| p.selected_id());

    let new_parent = match picker_target(selected_id.as_deref(), epics) {
        Ok(target) => target,
        Err(reason) => {
            status.set(reason);
            return;
        }
    };

    let Some(moving_title) = epics
        .iter()
        .find(|e| e.id == epic_id)
        .map(|e| truncate_title(&e.title, TITLE_DISPLAY_LENGTH))
    else {
        status.set("Cannot reparent: the epic is no longer on the board".to_string());
        return;
    };

    let keys = crate::keybindings::yes_no_hint(
        table,
        crate::keybindings::KeyNamespace::BoardConfirmReparentEpic,
    );
    let msg = match new_parent {
        None => format!("Make {moving_title} a root epic? {keys}"),
        Some(pid) => {
            let parent_label = epics
                .iter()
                .find(|e| e.id == pid)
                .map_or_else(String::new, |e| {
                    truncate_title(&e.title, TITLE_DISPLAY_LENGTH)
                });
            format!("Reparent {moving_title} under {parent_label}? {keys}")
        }
    };

    input.mode = InputMode::ConfirmReparentEpic {
        epic_id,
        new_parent,
    };
    status.set(msg);
}

fn clear_reparent_state(
    input: &mut InputState,
    interaction: &mut InteractionState,
    status: &mut StatusState,
) {
    input.mode = InputMode::Normal;
    interaction.reparent_picker = None;
    status.clear();
}

pub(in crate::tui) fn reparent_execute(
    input: &mut InputState,
    interaction: &mut InteractionState,
    status: &mut StatusState,
) -> Vec<Command> {
    let (epic_id, new_parent) = match input.mode {
        InputMode::ConfirmReparentEpic {
            epic_id,
            new_parent,
        } => (epic_id, new_parent),
        _ => return vec![],
    };
    clear_reparent_state(input, interaction, status);
    vec![Command::Epic(crate::tui::commands::EpicCommand::Reparent {
        id: epic_id,
        new_parent,
    })]
}

/// Cancel the reparent flow entirely (Esc/q from ConfirmReparentEpic),
/// returning to Normal mode and clearing the picker.
pub(in crate::tui) fn reparent_cancel_all(
    input: &mut InputState,
    interaction: &mut InteractionState,
    status: &mut StatusState,
) -> Vec<Command> {
    clear_reparent_state(input, interaction, status);
    vec![]
}

pub(in crate::tui) fn reparent_cancel(
    input: &mut InputState,
    interaction: &mut InteractionState,
    status: &mut StatusState,
) -> Vec<Command> {
    match input.mode {
        InputMode::ConfirmReparentEpic { epic_id, .. } => {
            input.mode = InputMode::ReparentEpic(epic_id);
            status.clear();
        }
        InputMode::ReparentEpic(_) => {
            input.mode = InputMode::Normal;
            interaction.reparent_picker = None;
        }
        _ => {}
    }
    vec![]
}

/// The epic a reparent or move-to-epic picker's selection names: `Ok(None)`
/// for the no-parent row only, `Ok(Some)` for an epic on the board, and an
/// error message for anything else (`epics.allium: ReparentEpicFromTui`,
/// `tasks.allium: MoveTaskToEpic`).
pub(in crate::tui) fn picker_target(
    selected: Option<&str>,
    epics: &[Epic],
) -> Result<Option<EpicId>, String> {
    let Some(selected) = selected else {
        return Err("No epic is selected in the picker".to_string());
    };
    if selected == crate::tui::types::REPARENT_NO_PARENT_SENTINEL {
        return Ok(None);
    }
    let id = selected
        .strip_prefix("epic:")
        .and_then(|n| n.parse::<i64>().ok())
        .map(EpicId)
        .ok_or_else(|| format!("The picker's selection {selected:?} names no epic"))?;
    if !epics.iter().any(|e| e.id == id) {
        return Err(format!("Epic #{} is no longer on the board", id.0));
    }
    Ok(Some(id))
}
