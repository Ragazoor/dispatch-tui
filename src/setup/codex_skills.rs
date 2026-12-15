//! CodexSessionSkills: an unregistered local plugin, enabled by the session
//! server's flags. Never run `codex plugin add`: it enables the plugin globally.

use super::{file_is_up_to_date, plugins, write_file_if_changed};
use anyhow::{bail, ensure, Context, Result};
use include_dir::Dir;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const CACHE: &str = "plugins/cache/dispatch-local/dispatch/local";
const OWNER: &str = ".dispatch-owned";
const MANIFEST: &str = ".codex-plugin/plugin.json";
const METADATA: &str =
    r#"{"name":"dispatch","description":"Dispatch skills","skills":"./skills/"}"#;

pub(crate) fn dir(home: &Path) -> PathBuf {
    home.join(CACHE)
}

fn skills() -> Result<&'static Dir<'static>> {
    plugins::built_in_skills_dir().context("missing embedded Dispatch skills")
}

fn files(root: &Dir) -> HashSet<PathBuf> {
    let mut files = plugins::embedded_path_set(root);
    files.extend([PathBuf::from(OWNER), PathBuf::from(MANIFEST)]);
    files
}

/// Only a directory we created is ours to update or uninstall. Never
/// follow a redirected cache entry into a different plugin.
fn owned(home: &Path) -> Result<bool> {
    ensure!(home.is_absolute(), "CODEX_HOME must be absolute");
    let mut path = home.to_path_buf();
    for component in Path::new(CACHE) {
        path.push(component);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_dir(),
                "conflicting Codex plugin path {}",
                path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
    }
    let marker = path.join(OWNER);
    ensure!(
        marker.symlink_metadata().is_ok_and(|m| m.is_file())
            && file_is_up_to_date(&marker, "dispatch\n"),
        "conflicting Codex plugin at {} (no Dispatch ownership marker)",
        path.display()
    );
    Ok(true)
}

fn reject_links(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            reject_links(&entry.path())?;
        } else if !kind.is_file() {
            bail!("unexpected Codex plugin entry {}", entry.path().display());
        }
    }
    Ok(())
}

pub(crate) fn check(home: &Path) -> Result<()> {
    let base = dir(home);
    ensure!(owned(home)?, "missing Codex skills at {}", base.display());
    reject_links(&base)?;
    let root = skills()?;
    ensure!(
        file_is_up_to_date(&base.join(MANIFEST), METADATA),
        "stale Codex manifest at {}",
        base.display()
    );
    if let Some(path) = plugins::first_changed_file(root, &base) {
        bail!("missing or stale Codex skill file {}", path.display());
    }
    ensure!(
        !plugins::has_stale_recursive(&base, &base, &files(root))?,
        "obsolete Codex skill files at {}",
        base.display()
    );
    Ok(())
}

pub(crate) fn install(home: &Path) -> Result<()> {
    let base = dir(home);
    if owned(home)? {
        reject_links(&base)?;
    } else {
        fs::create_dir_all(base.parent().context("missing plugin parent")?)?;
        fs::create_dir(&base)?;
        write_file_if_changed(&base.join(OWNER), "dispatch\n", false)?;
    }
    let root = skills()?;
    let mut changed = false;
    plugins::remove_stale_recursive(&base, &base, &files(root), &mut changed)?;
    write_file_if_changed(&base.join(MANIFEST), METADATA, false)?;
    plugins::install_dir_recursive(root, &base, &mut changed)?;
    check(home)
}

pub(super) fn remove(home: &Path) -> Result<bool> {
    if !owned(home)? {
        return Ok(false);
    }
    plugins::remove_plugin(&dir(home))
}

/// Run against the board's build, before handing control to the installed script.
pub(crate) fn preflight(home: &Path, operator_home: Option<&Path>) -> Result<()> {
    if let Some(operator_home) = operator_home {
        let path = plugins::plugin_dir_under(&super::claude_dir_in(operator_home))
            .join("hooks/scripts/codex-session");
        let script = include_str!("../../plugin/hooks/scripts/codex-session");
        ensure!(
            file_is_up_to_date(&path, script),
            "Missing or stale Codex launcher at {}. Restart Dispatch and accept the configuration update.",
            path.display()
        );
    }
    check(home).map_err(|why| {
        anyhow::anyhow!("{why:#}. Restart Dispatch and accept the Codex skills update.")
    })
}

#[cfg(test)]
pub(crate) fn install_fixture(home: &Path) {
    install(home).unwrap();
    plugins::install_plugin_in(&plugins::plugin_dir_under(&super::claude_dir_in(home))).unwrap();
}
