//! The README names keys, tags, MCP tools and skills as plain backticked text.
//! Nothing else checks them, so a rename in the code leaves the front page
//! wrong. Each test reads README.md and holds one kind of name to the code.

use super::*;

fn readme() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md");
    std::fs::read_to_string(&path).expect("README.md exists")
}

/// The backticked spans outside fenced code blocks, on the lines `keep` accepts.
fn spans_on(text: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || !keep(line) {
            continue;
        }
        let mut parts = line.split('`');
        parts.next();
        while let (Some(span), Some(_)) = (parts.next(), parts.next()) {
            out.push(span.to_string());
        }
    }
    out
}

fn spans(text: &str) -> Vec<String> {
    spans_on(text, |_| true)
}

/// A span written as a key: one character, a named key, or a tmux prefix key.
fn is_key(span: &str) -> bool {
    span.chars().count() == 1
        || span.starts_with(crate::keybindings::TMUX_PREFIX)
        || crate::keybindings::NAMED_KEYS.contains(&span)
}

/// The namespaces the README talks about: the board, task creation pickers, the agent-tree pane and
/// the tmux keys an agent's window has.
fn readme_namespace(ns: crate::keybindings::KeyNamespace) -> bool {
    use crate::keybindings::KeyNamespace as N;
    matches!(
        ns,
        N::BoardNormal | N::BoardPickerTag | N::BoardPickerModel | N::AgentTreeTree | N::TmuxGlobal
    )
}

fn bad_keys(text: &str) -> Vec<String> {
    let bound: std::collections::HashSet<&str> = crate::keybindings::KEY_BINDINGS
        .iter()
        .filter(|b| readme_namespace(b.namespace))
        .flat_map(|b| b.keys.iter().copied())
        .collect();
    spans(text)
        .into_iter()
        .filter(|span| is_key(span) && !bound.contains(span.as_str()))
        .collect()
}

/// What the README says each key does, as the actions it names. A key may run
/// more actions than these; each one listed must still be bound to the key.
/// An action whose id stays while its behaviour changes passes, and so does
/// README prose edited without a matching change here.
const README_KEY_ACTIONS: &[(&str, &[&str])] = &[
    ("2", &["model_picker_select_gpt_6_2_astra"]),
    ("?", &["toggle_help"]),
    ("D", &["quick_dispatch"]),
    ("Enter", &["tag_picker_default"]),
    ("Prefix+Space", &["jump_to_dispatch"]),
    ("Prefix+e", &["toggle_agent_tree"]),
    ("Q", &["exit_all_epics"]),
    ("R", &["toggle_ready"]),
    (
        "Space",
        &[
            "dispatch_task",
            "enter_epic",
            "enter_work_package",
            "jump_to_tmux",
            "resume_task",
            "toggle_diff",
        ],
    ),
    ("g", &["model_picker_select_gpt_6_3_astra"]),
    ("n", &["create_task"]),
    ("q", &["exit_epic"]),
    ("s", &["toggle_split_mode", "model_picker_select_sonnet"]),
    ("u", &["set_display_name"]),
    ("v", &["open_in_editor"]),
    ("w", &["link_work_package"]),
];

/// The actions `key` runs in the README's namespaces, sorted.
fn actions_of(key: &str) -> Vec<&'static str> {
    let mut actions: Vec<&'static str> = crate::keybindings::KEY_BINDINGS
        .iter()
        .filter(|b| readme_namespace(b.namespace) && b.keys.contains(&key))
        .map(|b| b.action)
        .collect();
    actions.sort_unstable();
    actions.dedup();
    actions
}

/// Each README key with a pinned action the key does not run, or with no pin,
/// and each pin whose key the README does not name.
fn key_meaning_drift(text: &str, pins: &[(&str, &[&str])]) -> Vec<String> {
    let mut keys: Vec<String> = spans(text).into_iter().filter(|s| is_key(s)).collect();
    keys.sort();
    keys.dedup();
    let mut out = Vec::new();
    for key in &keys {
        let bound = actions_of(key);
        match pins.iter().find(|(k, _)| k == key) {
            Some((_, pinned)) => {
                let lost: Vec<&str> = pinned
                    .iter()
                    .copied()
                    .filter(|a| !bound.contains(a))
                    .collect();
                if !lost.is_empty() {
                    out.push(format!("{key}: runs none of {lost:?}; it runs {bound:?}"));
                }
            }
            None => out.push(format!("{key}: unpinned -> {bound:?}")),
        }
    }
    for (key, pinned) in pins {
        if !keys.iter().any(|k| k == key) {
            out.push(format!("{key}: {pinned:?} -> not in the README"));
        }
    }
    out
}

fn bad_tags(text: &str) -> Vec<String> {
    let tags: Vec<&str> = crate::models::TaskTag::ALL
        .iter()
        .map(|t| t.as_str())
        .collect();
    spans_on(text, |line| line.starts_with("**Tags**"))
        .into_iter()
        .filter(|span| !tags.contains(&span.as_str()))
        .collect()
}

fn bad_tools(text: &str) -> Vec<String> {
    spans(text)
        .into_iter()
        .filter(|span| {
            is_noun_verb(span) && !crate::mcp::handlers::TOOL_NAMES.contains(&span.as_str())
        })
        .collect()
}

/// A span shaped like a slash command names a plugin skill.
fn bad_skills(text: &str) -> Vec<String> {
    let skills = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin/skills");
    spans(text)
        .into_iter()
        .filter(|span| {
            span.strip_prefix('/').is_some_and(|name| {
                !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                    && !skills.join(name).join("SKILL.md").is_file()
            })
        })
        .collect()
}

#[test]
fn readme_keys_are_bound_on_the_board_the_agent_tree_or_tmux() {
    let bad = bad_keys(&readme());
    assert!(
        bad.is_empty(),
        "README names keys no default binding has: {bad:?}"
    );
}

#[test]
fn readme_keys_keep_the_meaning_the_readme_gives_them() {
    let drift = key_meaning_drift(&readme(), README_KEY_ACTIONS);
    assert!(
        drift.is_empty(),
        "README keys whose meaning README_KEY_ACTIONS does not match; reread the README's sentence for each key, fix it if it is wrong, then update the pin: {drift:#?}"
    );
}

#[test]
fn readme_tags_are_task_tags() {
    let bad = bad_tags(&readme());
    assert!(
        bad.is_empty(),
        "README's Tags line names tags that do not exist: {bad:?}"
    );
}

#[test]
fn readme_tool_names_are_mcp_tools() {
    let bad = bad_tools(&readme());
    assert!(
        bad.is_empty(),
        "README names MCP tools that do not exist: {bad:?}"
    );
}

#[test]
fn readme_slash_commands_are_plugin_skills() {
    let bad = bad_skills(&readme());
    assert!(
        bad.is_empty(),
        "README names skills that do not exist: {bad:?}"
    );
}

/// The drift these tests exist for: keys, a tag and a tool that were once in
/// the README and are gone from the code.
#[test]
fn the_readme_checks_catch_names_the_code_no_longer_has() {
    assert_eq!(bad_keys("Press `S` to split."), ["S"]);
    assert_eq!(bad_tags("**Tags** — `bug`, `epic`."), ["epic"]);
    assert_eq!(bad_tools("Use `agent_message` to talk."), ["agent_message"]);
    assert_eq!(bad_skills("Type `/wrap-down`."), ["/wrap-down"]);
    assert_eq!(
        key_meaning_drift("Press `d` to dispatch.", &[("d", &["dispatch_task"])]),
        [r#"d: runs none of ["dispatch_task"]; it runs ["open_epic_decisions"]"#],
        "a key still bound but to another action"
    );
    assert_eq!(
        key_meaning_drift("Press `n`.", &[]),
        [r#"n: unpinned -> ["create_task"]"#]
    );
    assert_eq!(
        key_meaning_drift("No keys.", &[("n", &["create_task"])]),
        [r#"n: ["create_task"] -> not in the README"#]
    );
    assert!(
        bad_keys("```\n`x`\n```").is_empty(),
        "a fenced block is not prose"
    );
}
