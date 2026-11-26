//! The bot logins a merge runbook may merge for, read from this host's
//! `<data_dir>/scripts/bots.conf` (`EveryMergeRunbookChecksTheAuthorAgainstTheConfiguredBots`
//! and `AnUnreadableBotsConfRefusesTheLaunch` in docs/specs/dispatch-prompt.allium).

use std::path::Path;

use anyhow::{bail, Context, Result};

/// The default dependency bot fetch-dependabot.sh lists while `BOT_AUTHORS` is
/// empty: `config.fallback_dependency_bot` in docs/specs/feed-scripts.allium.
pub const FALLBACK_DEPENDENCY_BOT: &str = "app/kognic-renovate";

const BOT_AUTHORS: &str = "BOT_AUTHORS";
const RELEASE_BOT_AUTHORS: &str = "RELEASE_BOT_AUTHORS";

/// bots.conf's two lists, as configured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotLogins {
    dependency: Vec<String>,
    release: Vec<String>,
}

/// The logins one runbook compares the author with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotList<'a> {
    Configured(Vec<&'a str>),
    /// `BOT_AUTHORS` is empty, so the dependency runbook names the default.
    Default(&'static str),
}

impl BotLogins {
    pub const NONE: BotLogins = BotLogins {
        dependency: Vec::new(),
        release: Vec::new(),
    };

    /// Reads and checks `path`. An absent file is two empty lists.
    pub fn read(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                Self::parse(&text).with_context(|| format!("{} is unusable", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub(crate) fn parse(text: &str) -> Result<Self> {
        let mut logins = Self::default();
        let mut offenders = Vec::new();
        let mut lines = text.lines().enumerate();
        while let Some((index, line)) = lines.next() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((name, rest)) = line.split_once("=(") else {
                bail!(
                    "line {}: \"{line}\" is neither a comment nor a {BOT_AUTHORS}=(...) or \
                     {RELEASE_BOT_AUTHORS}=(...) list",
                    index + 1
                );
            };
            let start = index + 1;
            let mut entries = Vec::new();
            let mut rest = rest.to_string();
            loop {
                let (closed, tokens) = array_tokens(&rest)
                    .with_context(|| format!("line {start}: the {name} list"))?;
                entries.extend(tokens);
                if closed {
                    break;
                }
                match lines.next() {
                    Some((_, next)) => rest = next.to_string(),
                    None => bail!("line {start}: the {name} list is never closed with \")\""),
                }
            }
            match name.trim() {
                BOT_AUTHORS => logins.dependency = entries,
                RELEASE_BOT_AUTHORS => logins.release = entries,
                other => bail!(
                    "line {start}: {other} is not a list bots.conf holds ({BOT_AUTHORS} or \
                     {RELEASE_BOT_AUTHORS})"
                ),
            }
        }
        for (list, entries) in [
            (BOT_AUTHORS, &logins.dependency),
            (RELEASE_BOT_AUTHORS, &logins.release),
        ] {
            for entry in entries {
                if !is_app_form(entry) {
                    offenders.push(format!(
                        "{list} entry \"{entry}\" is not in gh's app form (\"app/<slug>\")"
                    ));
                }
            }
        }
        for entry in &logins.dependency {
            if let Some(rel) = logins
                .release
                .iter()
                .find(|r| r.eq_ignore_ascii_case(entry))
            {
                offenders.push(format!(
                    "\"{entry}\" is listed in both {BOT_AUTHORS} and {RELEASE_BOT_AUTHORS} (as \"{rel}\")"
                ));
            }
        }
        if !offenders.is_empty() {
            bail!("{}", offenders.join("; "));
        }
        Ok(logins)
    }

    /// The dependency runbook's bots: `BOT_AUTHORS`, or while it is empty the
    /// default, unless `RELEASE_BOT_AUTHORS` names the default.
    pub fn dependency_bots(&self) -> BotList<'_> {
        if !self.dependency.is_empty() {
            return BotList::Configured(self.dependency.iter().map(String::as_str).collect());
        }
        if self
            .release
            .iter()
            .any(|r| r.eq_ignore_ascii_case(FALLBACK_DEPENDENCY_BOT))
        {
            BotList::Configured(Vec::new())
        } else {
            BotList::Default(FALLBACK_DEPENDENCY_BOT)
        }
    }

    pub fn release_bots(&self) -> Vec<&str> {
        self.release.iter().map(String::as_str).collect()
    }
}

/// The tokens of one line of an array body, and whether its `)` was reached.
fn array_tokens(line: &str) -> Result<(bool, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '#' => return Ok((false, tokens)),
            ')' => {
                chars.next();
                let trailing: String = chars.collect();
                let trailing = trailing.trim();
                if !trailing.is_empty() && !trailing.starts_with('#') {
                    bail!("unexpected \"{trailing}\" after its closing \")\"");
                }
                return Ok((true, tokens));
            }
            '"' | '\'' => {
                chars.next();
                let mut token = String::new();
                loop {
                    match chars.next() {
                        Some(q) if q == c => break,
                        Some(ch) => token.push(ch),
                        None => bail!("an unclosed quote"),
                    }
                }
                tokens.push(checked_literal(token)?);
            }
            _ => {
                let mut token = String::new();
                while let Some(&ch) = chars.peek() {
                    if ch.is_whitespace() || ch == ')' {
                        break;
                    }
                    token.push(ch);
                    chars.next();
                }
                tokens.push(checked_literal(token)?);
            }
        }
    }
    Ok((false, tokens))
}

/// Refuses a token bash would expand, since dispatch does not run bash.
fn checked_literal(token: String) -> Result<String> {
    if token.contains(['$', '`', '\\', '"', '\'']) {
        bail!("\"{token}\" holds shell syntax, which dispatch does not expand");
    }
    Ok(token)
}

/// `BotsConf.is_app_form`: a full match of `^app/[A-Za-z0-9._-]+$`.
fn is_app_form(entry: &str) -> bool {
    entry.strip_prefix("app/").is_some_and(|slug| {
        !slug.is_empty()
            && slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    })
}

#[cfg(test)]
mod tests;
