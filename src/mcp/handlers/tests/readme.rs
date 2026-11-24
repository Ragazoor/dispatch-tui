//! The README names keys, tags, MCP tools and skills as plain backticked text.
//! Nothing else checks them, so a rename in the code leaves the front page
//! wrong. Each test reads README.md and holds one kind of name to the code.

use super::*;

fn readme() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md");
    std::fs::read_to_string(&path).expect("README.md exists")
}

/// The backticked spans of `text` outside fenced code blocks, each with the
/// line it is on.
fn spans(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut parts = line.split('`');
        parts.next();
        while let (Some(span), Some(_)) = (parts.next(), parts.next()) {
            out.push((span.to_string(), line.to_string()));
        }
    }
    out
}

/// A span written as a key: one character, a named key, or a tmux prefix key.
fn is_key(span: &str) -> bool {
    span.chars().count() == 1
        || span.starts_with(crate::keybindings::TMUX_PREFIX)
        || crate::keybindings::NAMED_KEYS.contains(&span)
}

/// The namespaces the README talks about: the board, the agent-tree pane and
/// the tmux keys an agent's window has.
fn readme_namespace(ns: crate::keybindings::KeyNamespace) -> bool {
    use crate::keybindings::KeyNamespace as N;
    matches!(ns, N::BoardNormal | N::AgentTreeTree | N::TmuxGlobal)
}

fn bad_keys(text: &str) -> Vec<String> {
    let bound: std::collections::HashSet<&str> = crate::keybindings::KEY_BINDINGS
        .iter()
        .filter(|b| readme_namespace(b.namespace))
        .flat_map(|b| b.keys.iter().copied())
        .collect();
    spans(text)
        .into_iter()
        .map(|(span, _)| span)
        .filter(|span| is_key(span) && !bound.contains(span.as_str()))
        .collect()
}

fn bad_tags(text: &str) -> Vec<String> {
    let tags: Vec<&str> = crate::models::TaskTag::ALL
        .iter()
        .map(|t| t.as_str())
        .collect();
    spans(text)
        .into_iter()
        .filter(|(_, line)| line.starts_with("**Tags**"))
        .map(|(span, _)| span)
        .filter(|span| !tags.contains(&span.as_str()))
        .collect()
}

/// A span shaped like an MCP tool name: a noun, an underscore and a verb; the
/// noun may be hyphenated.
fn is_tool_name(span: &str) -> bool {
    let Some((noun, verb)) = span.split_once('_') else {
        return false;
    };
    let word = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')
    };
    word(noun) && word(verb) && noun.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

fn bad_tools(text: &str) -> Vec<String> {
    let defs = tool_definitions();
    let names: Vec<&str> = defs["tools"]
        .as_array()
        .expect("tool list")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    spans(text)
        .into_iter()
        .map(|(span, _)| span)
        .filter(|span| is_tool_name(span) && !names.contains(&span.as_str()))
        .collect()
}

/// A span shaped like a slash command names a plugin skill.
fn bad_skills(text: &str) -> Vec<String> {
    let skills = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin/skills");
    spans(text)
        .into_iter()
        .map(|(span, _)| span)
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
    assert_eq!(
        bad_keys("Press `d` to dispatch and `S` to split."),
        ["d", "S"]
    );
    assert_eq!(bad_tags("**Tags** — `bug`, `epic`."), ["epic"]);
    assert_eq!(bad_tools("Use `agent_message` to talk."), ["agent_message"]);
    assert_eq!(bad_skills("Type `/wrap-down`."), ["/wrap-down"]);
    assert!(
        bad_keys("```\n`x`\n```").is_empty(),
        "a fenced block is not prose"
    );
}
