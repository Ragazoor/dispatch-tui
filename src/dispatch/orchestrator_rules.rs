//! `orchestrator-rules.allium`: the operator's rules for orchestrators, a
//! personal folder outside every repo.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::atomic_write;
use crate::models::{Epic, EpicId, Task};

/// `orchestrator-rules.allium: config.folder_env_var`.
pub const ORCHESTRATOR_RULES_ENV_VAR: &str = "DISPATCH_ORCHESTRATOR_CONTEXT";

const DEFAULT_FOLDER: &str = ".local/share/dispatch/orchestrator-context";
const GENERAL_FILE: &str = "general.md";
const EPIC_FILE: &str = "epic.md";
const BOARD_FILE: &str = "board.md";

#[cfg(test)]
mod tests;

/// `FolderComesFromTheEnvironment`: `env_value` is the variable's value,
/// read at the entry point.
pub fn orchestrator_rules_folder(env_value: Option<&str>, home: &Path) -> PathBuf {
    let Some(v) = env_value.map(str::trim).filter(|v| !v.is_empty()) else {
        return home.join(DEFAULT_FOLDER);
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "a value that cannot expand has no ~ to expand, so it is taken under the home as given"
    )]
    let v = crate::models::expand_tilde(v, home.to_str()).unwrap_or_else(|_| v.to_string());
    home.join(v)
}

/// `WhatAnEpicOrchestratorLoads`: the GitHub paths of the repositories the
/// tasks of `epic`'s subtree use; `github` maps a repo path to its GitHub
/// path.
pub fn subtree_github_paths(
    epic: EpicId,
    epics: &[Epic],
    tasks: &[Task],
    github: &HashMap<String, String>,
) -> BTreeSet<String> {
    crate::models::epics::subtree_tasks(epic, epics, tasks)
        .into_iter()
        .filter_map(|t| github.get(&t.repo_path).cloned())
        .collect()
}

/// A file of the folder an orchestrator may write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesFile {
    General,
    Epic,
    ThisEpic(EpicId),
    Board,
    Repo(RepoFile),
}

/// The repo file of a repository, built only from a GitHub path of the form
/// `owner/repo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFile(String);

impl RepoFile {
    pub fn new(github_path: &str) -> Result<Self, RuleWriteError> {
        repo_file(github_path)
            .map(RepoFile)
            .ok_or_else(|| RuleWriteError::BadGithubPath(github_path.to_string()))
    }
}

impl RulesFile {
    /// The file's path relative to the folder.
    pub fn relative(&self) -> String {
        match self {
            RulesFile::General => GENERAL_FILE.into(),
            RulesFile::Epic => EPIC_FILE.into(),
            RulesFile::ThisEpic(id) => format!("epics/{id}.md"),
            RulesFile::Board => BOARD_FILE.into(),
            RulesFile::Repo(RepoFile(rel)) => rel.clone(),
        }
    }
}

/// `config.repo_file_pattern`: `repos/<owner>__<repo>.md`.
fn repo_file(github_path: &str) -> Option<String> {
    let (owner, repo) = github_path.split_once('/')?;
    let part = |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\']);
    (part(owner) && part(repo)).then(|| format!("repos/{owner}__{repo}.md"))
}

/// The folder as shown to the orchestrator: resolved when it exists, since
/// the default is often a symlink.
fn shown_folder(folder: &Path) -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "a folder that cannot be resolved does not exist yet, and its path as given is the one to show"
    )]
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

/// `WhatAnEpicOrchestratorLoads`, `NoFolderIsNormal`: the rules text of an
/// epic orchestrator whose subtree's tasks use the repositories
/// `github_paths`.
pub fn epic_orchestrator_rules_text(
    folder: &Path,
    epic: EpicId,
    github_paths: &BTreeSet<String>,
) -> String {
    let mut files = vec![
        RulesFile::General.relative(),
        RulesFile::Epic.relative(),
        RulesFile::ThisEpic(epic).relative(),
    ];
    files.extend(github_paths.iter().filter_map(|g| repo_file(g)));
    rules_text(folder, files)
}

/// `WhatTheBoardOrchestratorLoads`.
pub fn board_orchestrator_rules_text(folder: &Path) -> String {
    rules_text(
        folder,
        vec![RulesFile::General.relative(), RulesFile::Board.relative()],
    )
}

/// The numbered text of `files`, relative to `folder`, in order.
fn rules_text(folder: &Path, files: Vec<String>) -> String {
    let shown = shown_folder(folder);
    let mut sections = String::new();
    for rel in files {
        let body = match std::fs::read_to_string(folder.join(&rel)) {
            Ok(body) => body,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                sections.push_str(&format!("\n{rel} could not be read: {e}\n"));
                continue;
            }
        };
        let lines: Vec<String> = body
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| format!("{}: {l}\n", i + 1))
            .collect();
        if lines.is_empty() {
            continue;
        }
        sections.push_str(&format!("\n{rel}\n"));
        sections.extend(lines);
    }
    if sections.is_empty() {
        return format!(
            "The operator has no rules for orchestrators yet (folder {}).\n",
            shown.display()
        );
    }
    format!(
        "The operator's rules for orchestrators, from {}. Each line carries its line number in \
         its file; cite a rule as <file>:<line> with its text quoted.\n{sections}",
        shown.display()
    )
}

/// Why `orchestrator-rule_write` left the folder as it was.
#[derive(Debug)]
pub enum RuleWriteError {
    BadGithubPath(String),
    BlankEdges,
    EmptyLines,
    EmptyReplaces,
    NoMatch { path: String },
    SeveralMatches { path: String, count: usize },
    Io(anyhow::Error),
}

impl std::fmt::Display for RuleWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadGithubPath(g) => write!(f, "{g:?} is not a GitHub path of the form owner/repo"),
            Self::BlankEdges => f.write_str(
                "lines may not be only spaces, and replaces may not end with a newline: give the \
                 text exactly as the file holds it",
            ),
            Self::EmptyLines => f.write_str(
                "lines is empty: a new rule needs text, and only a change with replaces may remove one",
            ),
            Self::EmptyReplaces => f.write_str(
                "replaces is empty: quote the exact text to change, or leave replaces out to append",
            ),
            Self::NoMatch { path } => write!(
                f,
                "{path} does not contain the replaces text; read the rules with \
                 orchestrator-rules_read and quote it exactly"
            ),
            Self::SeveralMatches { path, count } => write!(
                f,
                "{path} contains the replaces text {count} times; quote more of it so it occurs once"
            ),
            Self::Io(e) => write!(f, "{e:#}"),
        }
    }
}

/// `ProposeRuleChange`: the change as the proposal's write option shows it
/// and the write must match, with the file's absolute path.
pub fn render_change(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
) -> String {
    render_change_at(&shown_folder(folder).join(file.relative()), lines, replaces)
}

fn render_change_at(path: &Path, lines: &str, replaces: Option<&str>) -> String {
    let path = path.display();
    let removes = lines.is_empty();
    let lines = lines.trim_end_matches('\n');
    match replaces {
        None => format!("In {path}, add{}", block(lines)),
        Some(old) if removes => format!("In {path}, remove{}", block(old)),
        Some(old) => format!("In {path}, replace{}\nwith{}", block(old), block(lines)),
    }
}

/// Keep ordinary proposals readable. Mark escaping in the heading, outside
/// the indented text, so a literal escape cannot impersonate an encoded one.
fn block(text: &str) -> String {
    let escaped = text
        .split('\n')
        .any(|line| line.trim() != line || line.chars().any(char::is_control));
    let mut result = String::from(if escaped { " (escaped):" } else { ":" });
    for line in text.split('\n') {
        result.push_str("\n    ");
        if !escaped {
            result.push_str(line);
            continue;
        }
        let start = line.len() - line.trim_start().len();
        let end = line.trim_end().len();
        for (i, c) in line.char_indices() {
            if i < start || i >= end {
                result.extend(c.escape_unicode());
            } else {
                result.extend(c.escape_debug());
            }
        }
    }
    result
}

fn read_optional(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// The file's text after the change, or why the change does not apply.
pub fn changed_text(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
) -> Result<(PathBuf, String), RuleWriteError> {
    let path = folder.join(file.relative());
    let existing = read_optional(&path).map_err(RuleWriteError::Io)?;
    let next = apply_change(&path, existing.unwrap_or_default(), lines, replaces)?;
    Ok((path, next))
}

fn apply_change(
    path: &Path,
    existing: String,
    lines: &str,
    replaces: Option<&str>,
) -> Result<String, RuleWriteError> {
    if (!lines.is_empty() && lines.trim().is_empty())
        || replaces.is_some_and(|old| old.ends_with('\n'))
    {
        return Err(RuleWriteError::BlankEdges);
    }
    if lines.is_empty() && replaces.is_none() {
        return Err(RuleWriteError::EmptyLines);
    }
    let next = match replaces {
        None => {
            let lines = lines.trim_end_matches('\n');
            let mut next = existing;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(lines);
            next.push('\n');
            next
        }
        Some("") => return Err(RuleWriteError::EmptyReplaces),
        Some(old) => {
            let shown = || path.display().to_string();
            let mut found = existing
                .char_indices()
                .map(|(at, _)| at)
                .filter(|&at| existing[at..].starts_with(old));
            let at = match (found.next(), found.next()) {
                (None, _) => return Err(RuleWriteError::NoMatch { path: shown() }),
                (Some(at), None) => at,
                (Some(_), Some(_)) => {
                    return Err(RuleWriteError::SeveralMatches {
                        path: shown(),
                        count: 2 + found.count(),
                    })
                }
            };
            let before = &existing[..at];
            let mut after = &existing[at + old.len()..];
            let lines = lines.trim_end_matches('\n');
            let whole_line = before.is_empty() || before.ends_with('\n');
            if lines.is_empty() && whole_line && after.starts_with('\n') {
                after = &after[1..];
            }
            format!("{before}{lines}{after}")
        }
    };
    Ok(next)
}

/// OnePublicationPerApproval. Keep the published record even after a
/// successful resolve: another board may still have the open row cached.
/// No rule text is stored in the journal.
#[derive(serde::Serialize, serde::Deserialize)]
struct Publication {
    change: String,
    before: Option<String>,
    after: String,
    published: bool,
}

fn fingerprint(text: &str) -> String {
    crate::models::hex::encode(&hmac_sha256::Hash::hash(text.as_bytes()))
}

impl Publication {
    fn save(&self, journal: &Path) -> Result<(), RuleWriteError> {
        let bytes = serde_json::to_vec(self).map_err(|e| RuleWriteError::Io(e.into()))?;
        atomic_write::write_bytes(journal, atomic_write::Mode::Fixed(0o600), &bytes)
            .map_err(RuleWriteError::Io)
    }
}

/// Lock the destination across read, publication and the caller's resolve.
/// The item number and creation time distinguish approvals across stores
/// that share the same personal rules folder.
pub fn write_rule(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
    item_id: i64,
    raised_at: chrono::DateTime<chrono::Utc>,
) -> Result<(PathBuf, std::fs::File), RuleWriteError> {
    let relative = file.relative();
    let path = folder.join(&relative);
    let lock = atomic_write::lock_beside(&path).map_err(RuleWriteError::Io)?;
    let path = shown_folder(folder).join(relative);
    let dir = folder.join(".dispatch-rule-writes");
    let journal = dir.join(format!("{item_id}-{}.json", raised_at.timestamp_micros()));
    let change = fingerprint(&render_change_at(&path, lines, replaces));
    let existing = read_optional(&path).map_err(RuleWriteError::Io)?;
    let before = existing.as_deref().map(fingerprint);
    let drift = || {
        RuleWriteError::Io(anyhow::anyhow!(
            "the file or approved change for waiting item {item_id} differs from the journal for {}. \
             Check the file before retrying",
            path.display()
        ))
    };
    let previous = read_optional(&journal).map_err(RuleWriteError::Io)?;
    let mut previous = previous
        .as_deref()
        .map(serde_json::from_str::<Publication>)
        .transpose()
        .with_context(|| format!("read {} for {}", journal.display(), path.display()))
        .map_err(RuleWriteError::Io)?;
    if let Some(record) = &mut previous {
        if record.change != change {
            return Err(drift());
        }
        // Check the result first: a replacement or removal may no longer
        // match, and recomputing an append would duplicate it.
        if before.as_ref() == Some(&record.after) {
            if !record.published {
                record.published = true;
                record.save(&journal)?;
            }
            return Ok((path, lock));
        }
        if record.published || record.before != before {
            return Err(drift());
        }
    }
    let next = apply_change(&path, existing.unwrap_or_default(), lines, replaces)?;
    let after = fingerprint(&next);
    if previous.is_some_and(|record| record.after != after) {
        return Err(drift());
    }
    let mut record = Publication {
        change,
        before,
        after,
        published: false,
    };
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("create {}", dir.display()))
        .map_err(RuleWriteError::Io)?;
    record.save(&journal)?;
    atomic_write::write_bytes(
        &path,
        atomic_write::Mode::KeepOr { default: 0o644 },
        next.as_bytes(),
    )
    .map_err(RuleWriteError::Io)?;
    record.published = true;
    record.save(&journal)?;
    Ok((path, lock))
}
