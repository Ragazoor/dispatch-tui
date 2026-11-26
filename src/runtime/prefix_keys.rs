//! The board's two tmux prefix bindings, the jump back to the board and the
//! agent-tree toggle: the keys come from the tmux.global rows of the key table
//! the board loaded (`TmuxPrefixKeys` in `docs/specs/keybindings.allium`).

use crate::keybindings::{first_key, tmux_key_name, KeyBinding, KeyNamespace};
use crate::process::ProcessRunner;
use crate::tmux;

/// Default key (after the tmux prefix) that toggles a companion agent-tree
/// pane's visibility in whichever agent window it's pressed in. Matches
/// config.agent_tree_toggle_key in docs/specs/agent-tree.allium.
pub(crate) const AGENT_TREE_TOGGLE_KEY: &str = "e";

/// Default tmux key bound (after the prefix) to jump back to the board window.
pub(crate) const JUMP_BACK_KEY: &str = "Space";

/// Command bound to the agent-tree toggle key. `#{window_name}` is expanded
/// by tmux itself, before invoking the shell, to the name of whichever window
/// was focused when the key was pressed — so `dispatch toggle-agent-tree-pane`
/// is handed the target window without this process ever having to ask tmux
/// which window is focused. `-b` backgrounds the shell job so the keypress
/// doesn't block the tmux client.
pub(crate) const AGENT_TREE_TOGGLE_COMMAND: &str = concat!(
    "run-shell -b \"",
    crate::process::dispatch_program!(),
    " toggle-agent-tree-pane '#{window_name}'\""
);

/// Command bound to the jump-back key.
///
/// `=` anchors the target to an exact name match. tmux otherwise resolves a
/// `-t <name>` by prefix, so a window whose name merely starts with the
/// board's could absorb this jump. Unlike every other window target in the
/// codebase this one cannot go through `tmux::window_target`: the binding is
/// a string tmux executes later, and a pane ID captured now would be stale by
/// then. The sigil does work for `select-window` specifically (verified
/// against tmux 3.5a; it does not for `send-keys` or `set-option -w`).
pub fn jump_back_command() -> String {
    format!("select-window -t ={}", crate::startup::BOARD_WINDOW_NAME)
}

/// The keys the board binds after the tmux prefix, in tmux's spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixKeys {
    pub jump_back: String,
    pub agent_tree_toggle: String,
}

impl Default for PrefixKeys {
    fn default() -> Self {
        Self {
            jump_back: JUMP_BACK_KEY.to_string(),
            agent_tree_toggle: AGENT_TREE_TOGGLE_KEY.to_string(),
        }
    }
}

impl PrefixKeys {
    /// The keys of `table`'s jump_to_dispatch and toggle_agent_tree rows. A
    /// row whose key is not a tmux key keeps its default, and the second half
    /// names it for the board to show.
    pub fn from_table(table: &'static [KeyBinding]) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let keys = Self {
            jump_back: row_key(table, "jump_to_dispatch", JUMP_BACK_KEY, &mut problems),
            agent_tree_toggle: row_key(
                table,
                "toggle_agent_tree",
                AGENT_TREE_TOGGLE_KEY,
                &mut problems,
            ),
        };
        (keys, problems)
    }
}

fn row_key(
    table: &'static [KeyBinding],
    action: &str,
    default: &str,
    problems: &mut Vec<String>,
) -> String {
    let key = first_key(table, KeyNamespace::TmuxGlobal, action);
    tmux_key_name(key).unwrap_or_else(|| {
        tracing::warn!(action, key, "not a tmux key; binding the default {default}");
        problems.push(format!(
            "The tmux.global key \"{key}\" for {action} is not a tmux key; the default \"{default}\" is bound instead."
        ));
        default.to_string()
    })
}

/// The keys tmux accepted, per row: `None` where nothing is bound. Only these
/// are unbound on exit (`TheBoardUnbindsWhatItBound`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundPrefixKeys {
    pub jump_back: Option<String>,
    pub agent_tree_toggle: Option<String>,
}

/// Whether `command`, as `list-keys` prints it, is one the board binds.
fn is_board_command(command: &str, jump_back: &str) -> bool {
    command == jump_back || command == AGENT_TREE_TOGGLE_COMMAND
}

/// Bind `keys`, first removing every prefix binding that runs one of the
/// board's commands under another key, which a killed board left behind
/// (`NoStalePrefixKeySurvivesAStart`). A key tmux refuses falls back to its
/// default. Returns the keys bound, which are the ones to unbind, and an error
/// for the board to show for each step tmux refused. The board starts whatever
/// tmux answers.
pub fn bind_prefix_keys(
    keys: &PrefixKeys,
    runner: &dyn ProcessRunner,
) -> (BoundPrefixKeys, Vec<String>) {
    let mut errors = Vec::new();
    let jump_command = jump_back_command();
    match tmux::prefix_bindings(runner) {
        Ok(bindings) => {
            let stale = bindings.iter().filter(|b| {
                is_board_command(&b.command, &jump_command)
                    && b.key != keys.jump_back
                    && b.key != keys.agent_tree_toggle
            });
            for binding in stale {
                if let Err(e) = tmux::unbind_key(&binding.key, runner) {
                    errors.push(format!(
                        "Could not remove the stale prefix key \"{}\": {e:#}.",
                        binding.key
                    ));
                }
            }
        }
        Err(e) => errors.push(format!(
            "Could not list the tmux prefix keys to remove stale ones: {e:#}."
        )),
    }
    let bound = BoundPrefixKeys {
        jump_back: bind_row(
            "jump_to_dispatch",
            &keys.jump_back,
            JUMP_BACK_KEY,
            &jump_command,
            runner,
            &mut errors,
        ),
        agent_tree_toggle: bind_row(
            "toggle_agent_tree",
            &keys.agent_tree_toggle,
            AGENT_TREE_TOGGLE_KEY,
            AGENT_TREE_TOGGLE_COMMAND,
            runner,
            &mut errors,
        ),
    };
    (bound, errors)
}

/// How binding one row's key ended.
enum Bind {
    Asked,
    FellBack,
    Failed,
}

/// Bind `key` to `command`, or `default` when tmux refuses a `key` that is
/// not the default.
fn bind_or_default(key: &str, default: &str, command: &str, runner: &dyn ProcessRunner) -> Bind {
    match tmux::bind_key(key, command, runner) {
        Ok(()) => Bind::Asked,
        Err(e) if key != default => {
            tracing::warn!("tmux refused prefix key {key}: {e:#}; binding {default}");
            match tmux::bind_key(default, command, runner) {
                Ok(()) => Bind::FellBack,
                Err(e) => {
                    tracing::warn!("tmux refused the default prefix key {default}: {e:#}");
                    Bind::Failed
                }
            }
        }
        Err(e) => {
            tracing::warn!("could not bind prefix key {key}: {e:#}");
            Bind::Failed
        }
    }
}

/// [`bind_or_default`] for `action`'s row: the key bound, if any, with an
/// error pushed for anything but the asked key.
fn bind_row(
    action: &str,
    key: &str,
    default: &str,
    command: &str,
    runner: &dyn ProcessRunner,
    errors: &mut Vec<String>,
) -> Option<String> {
    match bind_or_default(key, default, command, runner) {
        Bind::Asked => Some(key.to_string()),
        Bind::FellBack => {
            errors.push(format!(
                "tmux refused the prefix key \"{key}\"; the default \"{default}\" is bound instead."
            ));
            Some(default.to_string())
        }
        Bind::Failed if key == default => {
            errors.push(format!(
                "tmux refused the prefix key \"{key}\"; nothing is bound for {action}."
            ));
            None
        }
        Bind::Failed => {
            errors.push(format!(
                "tmux refused the prefix key \"{key}\" and its default \"{default}\"; nothing is bound for {action}."
            ));
            None
        }
    }
}

/// Unbind the keys [`bind_prefix_keys`] bound (`TheBoardUnbindsWhatItBound`).
/// The board is gone or going, so a failure is logged.
pub fn unbind_prefix_keys(keys: &BoundPrefixKeys, runner: &dyn ProcessRunner) {
    for key in [&keys.jump_back, &keys.agent_tree_toggle]
        .into_iter()
        .flatten()
    {
        if let Err(e) = tmux::unbind_key(key, runner) {
            tracing::warn!("could not unbind prefix key {key}: {e:#}");
        }
    }
}
