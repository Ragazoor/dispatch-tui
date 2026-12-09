//! No public reducer inserts a client-built task without the aim check and the
//! identity stamp `create_task` runs (`tasks.allium: PhoenixRespawn`,
//! `store-split.allium: IdentitiesAreTheCallers`).
//!
//! A source scan: a `ReducerContext` cannot be built inside this crate, and the
//! rule is about every reducer that will ever exist, so the test reads the
//! module's own sources.

use std::fs;
use std::path::Path;

/// Every `#[spacetimedb::reducer]` function in `dir`, as `(name, text)`.
fn reducers_in(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("read module src") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            reducers_in(&path, out);
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read source");
        out.extend(reducer_chunks(&text));
    }
}

fn reducer_chunks(text: &str) -> Vec<(String, String)> {
    let mut chunks = Vec::new();
    for part in text.split("#[spacetimedb::reducer").skip(1) {
        let body = part.split("\n}\n").next().unwrap_or(part);
        let Some(after_fn) = body.split("fn ").nth(1) else {
            continue;
        };
        let name = after_fn
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or("")
            .to_string();
        chunks.push((name, body.to_string()));
    }
    chunks
}

/// Whether a parameter type carries a whole `Task` row: `Task`, a path to
/// it (`bindings::Task`), or one wrapped in `Option`, `Vec` or a reference.
fn is_task_type(ty: &str) -> bool {
    let mut ty = ty.trim();
    loop {
        let inner = ty
            .strip_prefix('&')
            .or_else(|| ty.strip_prefix("mut "))
            .or_else(|| ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>')))
            .or_else(|| ty.strip_prefix("Vec<").and_then(|t| t.strip_suffix('>')));
        match inner {
            Some(inner) => ty = inner.trim(),
            None => break,
        }
    }
    ty.rsplit("::").next() == Some("Task")
}

/// A reducer that takes a whole `Task` row from the caller and writes a task.
fn inserts_a_client_built_task(body: &str) -> bool {
    let signature = body.split(") ->").next().unwrap_or(body);
    let params = signature.split_once('(').map_or("", |(_, p)| p);
    let takes_task_row = params
        .split(',')
        .filter_map(|param| param.split_once(':'))
        .any(|(_, ty)| is_task_type(ty));
    takes_task_row && first_write(body).is_some()
}

/// Where the reducer first writes a task row.
fn first_write(body: &str) -> Option<usize> {
    ["write_task(", "write_task_copied_from(", "store_task("]
        .iter()
        .filter_map(|call| body.find(call))
        .min()
}

/// Whether `check` is called in `body` before its first task write.
fn runs_before_the_first_write(body: &str, check: &str) -> bool {
    match (body.find(check), first_write(body)) {
        (Some(check), Some(write)) => check < write,
        _ => false,
    }
}

/// The module's `src/`. This file is compiled by the module's own crate and,
/// through a path dependency, by `spacetime/module-tests`, whose manifest
/// directory is not the module's; `file!()` is relative to the one that built it.
fn module_src() -> std::path::PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let own = manifest.join("src");
    if own.join("tasks_epics.rs").exists() {
        return own;
    }
    let beside = manifest.join(file!());
    beside
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .filter(|p| p.join("tasks_epics.rs").exists())
        .expect("find the module's src directory")
}

fn client_task_reducers() -> Vec<(String, String)> {
    let mut all = Vec::new();
    reducers_in(&module_src(), &mut all);
    all.into_iter()
        .filter(|(_, body)| inserts_a_client_built_task(body))
        .collect()
}

#[test]
fn the_scan_finds_the_create_reducers() {
    let names: Vec<String> = client_task_reducers().into_iter().map(|(n, _)| n).collect();
    assert!(names.contains(&"create_task".to_string()), "{names:?}");
    assert!(
        names.contains(&"create_task_signalled".to_string()),
        "{names:?}"
    );
}

#[test]
fn every_reducer_inserting_a_client_task_runs_the_aim_check_and_the_stamp() {
    for (name, body) in client_task_reducers() {
        assert!(
            runs_before_the_first_write(&body, "check_new_task_aim("),
            "reducer `{name}` inserts a client-built task without check_new_task_aim before its first write"
        );
        assert!(
            runs_before_the_first_write(&body, "stamp_new_task("),
            "reducer `{name}` inserts a client-built task without stamp_new_task before its first write"
        );
    }
}

#[test]
fn the_scan_flags_a_reducer_missing_the_checks() {
    let bad = "(ctx: &ReducerContext, successor: Task) -> Result<(), String> {\n    write_task(ctx, successor)?;\n    Ok(())";
    assert!(inserts_a_client_built_task(bad));
    assert!(!runs_before_the_first_write(bad, "check_new_task_aim("));
}

#[test]
fn the_scan_reads_every_spelling_of_a_task_row() {
    for param in [
        "row: Task",
        "row: bindings::Task",
        "row: crate::Task",
        "row: Option<Task>",
        "rows: Vec<Task>",
        "rows: Vec<bindings::Task>",
        "row: &Task",
    ] {
        let body = format!("fn f(ctx: &ReducerContext, {param}) -> Result<(), String> {{\n    write_task(ctx, x)?;");
        assert!(inserts_a_client_built_task(&body), "{param}");
    }
    for param in ["patch: TaskPatch", "id: i64", "row: Tasks", "row: Option<TaskPatch>"] {
        let body = format!("fn f(ctx: &ReducerContext, {param}) -> Result<(), String> {{\n    write_task(ctx, x)?;");
        assert!(!inserts_a_client_built_task(&body), "{param}");
    }
}

#[test]
fn the_scan_flags_a_check_made_after_the_first_write() {
    let late = "fn f(ctx: &ReducerContext, row: Task) -> Result<(), String> {\n    store_task(ctx, row)?;\n    check_new_task_aim(ctx, &row)?;\n    stamp_new_task(ctx, &row);";
    assert!(inserts_a_client_built_task(late));
    assert!(!runs_before_the_first_write(late, "check_new_task_aim("));
    assert!(!runs_before_the_first_write(late, "stamp_new_task("));
}
