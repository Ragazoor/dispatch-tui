// Declared first and `#[macro_use]`d: `macro_rules!` scope is textual, so
// `mcp_args!` must be in scope before the modules that invoke it.
#[macro_use]
mod args;

mod board_orchestrator;
mod context;
mod dispatch;
mod epics;
mod hidden;
mod hooks;
mod keybindings;
mod learnings;
mod managed_feeds;
mod message;
mod orchestration;
mod orchestrator_memory;
mod people;
mod review_command;
mod task_refs;
mod tasks;
mod time_filter;
mod types;
mod usage_limit;
mod work_packages;

#[cfg(test)]
mod tests;

pub use dispatch::handle_mcp;
pub use dispatch::TOOL_NAMES;
pub use hooks::{
    handle_board_pane_view, handle_epic_pane_answer, handle_epic_pane_view, handle_hook,
    handle_hook_body, handle_pane_resume, handle_pane_view,
};
