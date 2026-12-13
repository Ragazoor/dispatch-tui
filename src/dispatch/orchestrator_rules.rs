//! `orchestrator-rules.allium`: the operator's rules for orchestrators, a
//! personal folder outside every repo.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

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
    pub fn relative(&self) -> &str {
        match self {
            RulesFile::General => GENERAL_FILE,
            RulesFile::Epic => EPIC_FILE,
            RulesFile::Board => BOARD_FILE,
            RulesFile::Repo(RepoFile(rel)) => rel,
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
pub fn epic_orchestrator_rules_text(folder: &Path, github_paths: &BTreeSet<String>) -> String {
    let mut files = vec![GENERAL_FILE.to_string(), EPIC_FILE.to_string()];
    files.extend(github_paths.iter().filter_map(|g| repo_file(g)));
    rules_text(folder, files)
}

/// `WhatTheBoardOrchestratorLoads`.
pub fn board_orchestrator_rules_text(folder: &Path) -> String {
    rules_text(
        folder,
        vec![GENERAL_FILE.to_string(), BOARD_FILE.to_string()],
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
    let path = shown_folder(folder).join(file.relative());
    let path = path.display();
    let removes = lines.is_empty();
    let lines = block(lines);
    match replaces {
        None => format!("In {path}, add:\n{lines}"),
        Some(old) if removes => format!("In {path}, remove:\n{}", block(old)),
        Some(old) => format!("In {path}, replace:\n{}\nwith:\n{lines}", block(old)),
    }
}

/// Each line indented, so a block's own text cannot read as the next heading.
fn block(text: &str) -> String {
    text.trim_end_matches('\n')
        .split('\n')
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The file's text after the change, or why the change does not apply.
pub fn changed_text(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
) -> Result<(PathBuf, String), RuleWriteError> {
    if (!lines.is_empty() && lines.trim().is_empty())
        || replaces.is_some_and(|old| old.ends_with('\n'))
    {
        return Err(RuleWriteError::BlankEdges);
    }
    if lines.is_empty() && replaces.is_none() {
        return Err(RuleWriteError::EmptyLines);
    }
    let path = folder.join(file.relative());
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(RuleWriteError::Io(
                anyhow::Error::new(e).context(format!("read {}", path.display())),
            ))
        }
    };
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
            let mut found = existing.match_indices(old).map(|(at, _)| at);
            let at = match (found.next(), found.next()) {
                (None, _) => return Err(RuleWriteError::NoMatch { path: shown() }),
                (Some(at), None) => at,
                (Some(_), Some(_)) => {
                    return Err(RuleWriteError::SeveralMatches {
                        path: shown(),
                        count: existing.matches(old).count(),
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
    Ok((path, next))
}

/// `RuleWriteLandsInTheNamedFile`: append `lines`, or replace the one
/// occurrence of `replaces` with them. Returns the file's absolute path.
pub fn write_rule(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
) -> Result<PathBuf, RuleWriteError> {
    let (path, next) = changed_text(folder, file, lines, replaces)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            RuleWriteError::Io(
                anyhow::Error::new(e).context(format!("create {}", parent.display())),
            )
        })?;
    }
    atomic_write::write_bytes(
        &path,
        atomic_write::Mode::KeepOr { default: 0o644 },
        next.as_bytes(),
    )
    .map_err(RuleWriteError::Io)?;
    Ok(shown_folder(folder).join(file.relative()))
}
