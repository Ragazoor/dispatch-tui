//! Startup smoke tests: the real composition root, `TuiRuntime::bootstrap`,
//! against a real throwaway store — `startup.allium`:
//! `StartupIsSmokeTestedAgainstARealStore`. Design:
//! `docs/superpowers/specs/2026-10-26-startup-smoke-test-design.md`.
//!
//! Every other bootstrap test runs over the in-memory store stand-in, so a
//! change that breaks the real publish, connection, identity handshake or
//! subscription passes them all and fails at the operator's next launch —
//! where dispatch, the tool they would fix it with, is the thing that is down.
//!
//! The store is never the operator's: a free port, and a data directory, CLI
//! config and JWT key pair of the test's own. The fresh-install test leaves
//! the port empty and lets bootstrap start the store; the upgrade test starts
//! it itself (`LiveStore`) so it can copy a saved store in first (`store_cache`). The board's `StartupPaths` are
//! temp paths too, so the configuration check never reaches `$HOME`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::live_store::{live_store_tests_should_run, LiveStore};
use super::*;
use crate::models::TaskId;
use crate::spacetime::managed_store::{
    embedded_module_hash, FileModuleHashRecord, ManagedStore, ManagedStoreLayout, ModuleHashRecord,
    SpacetimeManagedStore, SpacetimeStartSpawner, EMBEDDED_MODULE,
};
use crate::spacetime::tests::managed_store_real::{
    candidate_address, failure_with_log, is_address_in_use, listener_runs_with_arg, PORT_ATTEMPTS,
};

/// How long a write may take to come back through the subscription.
const ROW_DEADLINE: Duration = Duration::from_secs(20);

/// A managed store laid out on `address`, over `store_data_dir` (where the
/// module hash is recorded). It starts the store itself when nothing answers
/// there, with `cli_config`'s login and `keys_dir`'s JWT key pair, so neither
/// reaches the operator's own.
fn managed_target(
    address: String,
    store_data_dir: &Path,
    log_dir: &Path,
    cli_config: &Path,
    keys_dir: &Path,
) -> StoreTarget {
    let layout = ManagedStoreLayout {
        address,
        data_dir: store_data_dir.to_path_buf(),
        log_path: log_dir.join("managed-store.log"),
    };
    let hashes = Arc::new(FileModuleHashRecord::in_data_dir(store_data_dir));
    let ports = SpacetimeManagedStore::new(
        Arc::new(crate::process::RealProcessRunner::default()),
        Arc::new(
            SpacetimeStartSpawner::new()
                .with_config_path(cli_config)
                .with_key_dir(keys_dir),
        ),
        layout,
        EMBEDDED_MODULE,
    )
    .with_config_path(cli_config);
    StoreTarget::Managed(Arc::new(ManagedStore::new(
        Arc::new(ports),
        hashes,
        embedded_module_hash(),
    )))
}

/// A board data directory holding a host file, and temp `StartupPaths`.
fn board_dir(root: &Path) -> (std::path::PathBuf, StartupPaths) {
    let data_dir = root.join("board");
    std::fs::create_dir_all(&data_dir).unwrap();
    let paths = StartupPaths {
        claude_dir: root.join("claude"),
        claude_json_path: root.join(".claude.json"),
        tmux_conf_path: root.join(".tmux.conf"),
        budget_snapshot_path: std::path::PathBuf::from("/nonexistent-test-path/rate-limits.json"),
        home: std::path::PathBuf::from("/nonexistent-test-home"),
        managed_store_dir: std::path::PathBuf::from("/nonexistent-test-path/spacetime"),
        codex_home: std::path::PathBuf::from("/nonexistent-test-path/codex"),
        orchestrator_rules: std::path::PathBuf::from("/nonexistent-test-path/orchestrator-context"),
    };
    crate::host_file::resolve_for_launch(&data_dir).unwrap();
    (data_dir, paths)
}

/// The real composition root over the real store wiring.
async fn boot(data_dir: &Path, paths: &StartupPaths, target: StoreTarget) -> Result<Bootstrap> {
    TuiRuntime::bootstrap(BootstrapInputs {
        target,
        ..bootstrap_inputs(data_dir, paths, StoreParts::build)
    })
    .await
}

/// Wait until the board's reads hold `task`, or panic on the deadline. Woken
/// by the shared rows' change signal (which `dispatch_request_changes` hands
/// out for every row, not only requests), never by a timer.
async fn await_task(b: &Bootstrap, task: TaskId) {
    let deadline = tokio::time::Instant::now() + ROW_DEADLINE;
    let mut changes = b.runtime.board_reads.dispatch_request_changes();
    while !b
        .runtime
        .board_reads
        .list_all()
        .await
        .iter()
        .any(|t| t.id == task)
    {
        tokio::time::timeout_at(deadline, changes.changed())
            .await
            .unwrap_or_else(|_| panic!("task {task:?} never reached the board's reads"))
            .expect("the rows outlive the board");
    }
}

fn new_task(
    title: &str,
    epic_id: Option<crate::models::EpicId>,
) -> crate::service::CreateTaskParams {
    crate::service::CreateTaskParams {
        epic_id,
        base_branch: Some("main".to_string()),
        ..crate::service::CreateTaskParams::fixture(title, "/tmp/smoke-repo")
    }
}

/// A real first launch: nothing is listening, so bootstrap's managed store
/// takes the start branch itself -- spawns `spacetime start`, waits until it
/// serves, publishes. Each launch's store is stopped by the board's own guard
/// when the launch ends, as on a real quit, so the second launch starts it
/// again over the data the first left.
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_install_starts_against_a_real_store() {
    if !live_store_tests_should_run() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let store_data = dir.path().join("store");
    let cli_config = dir.path().join("cli.toml");
    let keys = dir.path().join("keys");
    let (data_dir, paths) = board_dir(dir.path());
    // A port taken between the pick and the store's bind is a lost race: the
    // launch starts over on a fresh one, and any other failure is reported
    // with the store's own log.
    let mut attempts = 0;
    let (address, first_guard, first_slot, first) = loop {
        let address = candidate_address();
        let first_target =
            managed_target(address.clone(), &store_data, dir.path(), &cli_config, &keys);
        // Declared before `first`, so the store outlives the board it serves
        // and is still stopped when an assertion panics.
        let first_slot: super::super::store_target::StoreConnectionSlot =
            Arc::new(std::sync::OnceLock::new());
        let first_guard =
            ManagedStoreGuard::new(first_target.managed().cloned(), first_slot.clone());
        match boot(&data_dir, &paths, first_target).await {
            Ok(first) => {
                // A store another test started on this port would have been
                // adopted as ours; only the one over this test's data counts.
                let ours = format!("--data-dir={}", store_data.display());
                match listener_runs_with_arg(&address, &ours) {
                    Ok(()) => break (address, first_guard, first_slot, first),
                    Err(said) if attempts + 1 < PORT_ATTEMPTS => {
                        attempts += 1;
                        let _ = said;
                        continue;
                    }
                    Err(said) => panic!("fresh-install smoke: {said}"),
                }
            }
            Err(e) => {
                attempts += 1;
                let said = failure_with_log(e, &dir.path().join("managed-store.log"));
                if is_address_in_use(&said) && attempts < PORT_ATTEMPTS {
                    continue;
                }
                panic!("fresh-install smoke: bootstrap aborted: {said}");
            }
        }
    };
    let target = || managed_target(address.clone(), &store_data, dir.path(), &cli_config, &keys);
    assert_eq!(
        first.store_server,
        format!("http://{address}"),
        "the board connected somewhere other than the store it brought up"
    );
    assert_eq!(
        FileModuleHashRecord::in_data_dir(&store_data).recorded_module_hash(),
        Ok(Some(embedded_module_hash())),
        "the embedded module was not recorded as published"
    );
    assert!(
        keys.join("id_ecdsa").is_file(),
        "the store signed with a key other than the test's own"
    );

    let task = first
        .runtime
        .task_svc
        .create_task(
            new_task("smoke", None),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .expect("create a task through the service");
    await_task(&first, task).await;
    let connector = first.connector.clone();
    let _ = first_slot.set(connector.clone());
    drop(first);
    drop(first_guard);
    assert!(
        std::net::TcpListener::bind(&address).is_ok(),
        "the store still holds {address} after the board's guard dropped"
    );
    let reconnect = connector
        .connect(&format!("http://{address}"), None)
        .await
        .expect_err("the guard released the board's connection before the stop");
    assert!(reconnect.to_string().contains("released"), "{reconnect}");

    // The design's "without publishing": a publish rewrites the hash record.
    let record = FileModuleHashRecord::in_data_dir(&store_data);
    let recorded_at = || {
        std::fs::metadata(record.path())
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = recorded_at();
    let second_target = target();
    let _second_guard = ManagedStoreGuard::new(
        second_target.managed().cloned(),
        Arc::new(std::sync::OnceLock::new()),
    );
    let second = boot(&data_dir, &paths, second_target)
        .await
        .unwrap_or_else(|e| panic!("fresh-install smoke: second bootstrap aborted: {e}"));
    assert_eq!(
        recorded_at(),
        before,
        "a second launch on an unchanged module published again"
    );
    await_task(&second, task).await;
}

// ---------------------------------------------------------------------------
// The previous store
// ---------------------------------------------------------------------------

/// The repo checkout these tests were built from.
fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// This build's own module's store, from the store cache, built once per test
/// run when the cache has none. `None` outside a git checkout.
async fn own_module_store() -> Option<std::path::PathBuf> {
    static OWN: tokio::sync::OnceCell<Option<std::path::PathBuf>> =
        tokio::sync::OnceCell::const_new();
    OWN.get_or_init(|| async {
        let root = super::store_cache::cache_root(repo())?;
        let entry =
            super::store_cache::take_or_build(&root, &embedded_module_hash(), |out| async move {
                build_previous_store(&out).await
            })
            .await
            .unwrap_or_else(|e| panic!("could not save this module's store: {e}"));
        Some(entry)
    })
    .await
    .clone()
}

/// The ids *user* sees, in `expected.json`.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ExpectedRows {
    tasks: Vec<u128>,
    epics: Vec<u128>,
}

/// What `b`'s board shows, ids ascending.
async fn visible_rows(b: &Bootstrap) -> ExpectedRows {
    let mut tasks: Vec<u128> = b
        .runtime
        .board_reads
        .list_all()
        .await
        .iter()
        .map(|t| t.id.0)
        .collect();
    let mut epics: Vec<u128> = b
        .runtime
        .board_reads
        .list_epics()
        .await
        .iter()
        .map(|e| e.id.0)
        .collect();
    tasks.sort_unstable();
    epics.sort_unstable();
    ExpectedRows { tasks, epics }
}

/// The CLI login's token, read out of its config file.
fn cli_token(cli_config: &Path) -> String {
    std::fs::read_to_string(cli_config)
        .unwrap()
        .lines()
        .find_map(|l| l.trim().strip_prefix("spacetimedb_token = "))
        .map(|v| v.trim_matches('"').to_string())
        .expect("the CLI config holds no login token")
}

/// The CLI login's identity, in the hex the module stamps.
fn cli_identity(cli_config: &Path) -> String {
    let shown = super::live_store::spacetime(cli_config, &["login", "show"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&shown.stdout),
        String::from_utf8_lossy(&shown.stderr)
    );
    text.split(|c: char| !c.is_ascii_hexdigit())
        .find(|w| w.len() == 64)
        .unwrap_or_else(|| panic!("no identity in `spacetime login show`: {text}"))
        .to_lowercase()
}

/// Copy `from` into `to`, leaving out any file or directory named in `skip`
/// at any depth.
fn copy_dir(from: &Path, to: &Path, skip: &[&str]) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if skip.iter().any(|s| name == **s) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target, skip);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// What the store rebuilds on its own, or what only one run of it means.
const NOT_SAVED: &[&str] = &[
    "cache",
    "logs",
    "module_logs",
    "spacetime.pid",
    "db.lock",
    "dispatch_module.wasm",
    "publish.lock",
];

/// Write a store into `out` from this binary's embedded module, with fresh
/// keys and logins: `data/`, `keys/`, `cli.toml` (*user*'s CLI login, the
/// owner), `host.json` (*user*'s board) and `expected.json` (the ids *user*
/// sees). It also holds an epic and a task of *other*'s that *user* must see.
async fn build_previous_store(out: &Path) {
    let dir = tempfile::tempdir().unwrap();
    let store_data = dir.path().join("data");
    let keys = dir.path().join("keys");
    let cli_config = dir.path().join("cli.toml");
    let store = LiveStore::start(&store_data, &keys, &cli_config);

    // The first CLI call gets a server-issued login, and the login that
    // publishes owns the database: that is *user*.
    let wasm = dir.path().join("module.wasm");
    std::fs::write(&wasm, EMBEDDED_MODULE).unwrap();
    let published = crate::spacetime::managed_store::SpacetimeCliPublisher::new(
        Arc::new(crate::process::RealProcessRunner::default()),
        &wasm,
    )
    .with_server(store.url())
    .with_config_path(&cli_config)
    .publish();
    assert!(
        matches!(
            published,
            crate::spacetime::managed_store::ModulePublishOutcome::Published
        ),
        "{published:?}"
    );
    let user = cli_identity(&cli_config);
    let token = cli_token(&cli_config);

    let user_root = dir.path().join("user");
    let (user_dir, user_paths) = board_dir(&user_root);
    crate::host_file::adopt_user_identity(&user_dir, &user, &token).unwrap();
    let target = || managed_target(store.address(), &store_data, dir.path(), &cli_config, &keys);

    let ub = boot(&user_dir, &user_paths, target())
        .await
        .expect("user's board starts");
    // *other*: a second person on the same store, minting their own identity.
    let other_root = dir.path().join("other");
    let (other_dir, other_paths) = board_dir(&other_root);
    let ob = boot(&other_dir, &other_paths, target())
        .await
        .expect("other's board starts");

    ub.runtime
        .people_svc
        .set_display_name("smoke user")
        .await
        .unwrap();
    ob.runtime
        .people_svc
        .set_display_name("smoke other")
        .await
        .unwrap();
    let epic = ub
        .runtime
        .epic_svc
        .create_epic(crate::service::CreateEpicParams::fixture("smoke epic"))
        .await
        .unwrap();
    let mut created = Vec::new();
    for title in ["subtask one", "subtask two", "subtask three"] {
        created.push(
            ub.runtime
                .task_svc
                .create_task(
                    new_task(title, Some(epic.id)),
                    &crate::models::ChangeActor::Operator,
                )
                .await
                .unwrap(),
        );
    }
    created.push(
        ub.runtime
            .task_svc
            .create_task(
                new_task("standalone", None),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    for task in &created {
        await_task(&ub, *task).await;
    }

    let other_epic = ob
        .runtime
        .epic_svc
        .create_epic(crate::service::CreateEpicParams::fixture("other's epic"))
        .await
        .unwrap();
    let other_task = ob
        .runtime
        .task_svc
        .create_task(
            new_task("other's task", None),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    await_task(&ob, other_task).await;
    // The two boards receive subscription updates independently.
    await_task(&ub, other_task).await;

    let expected = visible_rows(&ub).await;
    for task in &created {
        assert!(expected.tasks.contains(&task.0), "user cannot see {task:?}");
    }
    assert!(expected.epics.contains(&epic.id.0));
    // The views serve every row (`sync.allium: SubscribeOnceIdentityIsSettled`).
    assert!(
        expected.tasks.contains(&other_task.0),
        "user cannot see other's task"
    );
    assert!(
        expected.epics.contains(&other_epic.id.0),
        "user cannot see other's epic"
    );
    drop(ob);
    drop(ub);
    store.stop();

    copy_dir(&store_data, &out.join("data"), NOT_SAVED);
    copy_dir(&keys, &out.join("keys"), &[]);
    std::fs::copy(&cli_config, out.join("cli.toml")).unwrap();
    std::fs::copy(
        crate::host_file::host_file_path(&user_dir),
        out.join("host.json"),
    )
    .unwrap();
    std::fs::write(
        out.join("expected.json"),
        serde_json::to_string_pretty(&expected).unwrap() + "\n",
    )
    .unwrap();
}

/// The agreed bar: after an upgrade from the module `main` ran where this
/// branch left it (or `main`'s current one, once merged), the same
/// user still sees every task and epic they saw before it. They may see more:
/// a store saved before rules version 111 narrowed the views by creator.
///
/// Startup always publishes here, as the store's owner. On a branch that
/// changes the module that is a migration; on one that does not, it
/// republishes the same module, so a green run there proves the owner can
/// publish but nothing about automigration. Which of the two ran is printed.
#[tokio::test(flavor = "multi_thread")]
async fn an_upgrade_from_the_previous_store_keeps_every_task_and_epic() {
    if !live_store_tests_should_run() {
        return;
    }
    let Some(root) = super::store_cache::cache_root(repo()) else {
        eprintln!("upgrade smoke: skipping: not a git checkout, so no store cache");
        return;
    };
    let Some(base_hash) = super::store_cache::base_module_hash(repo()) else {
        eprintln!("upgrade smoke: skipping: no local main to upgrade from");
        return;
    };
    let previous = if base_hash == embedded_module_hash() {
        own_module_store().await
    } else {
        super::store_cache::take(&root, &base_hash)
    };
    let Some(previous) = previous else {
        eprintln!(
            "upgrade smoke: skipping: no saved store for the module this branch left \
             main at ({base_hash}); a test run on that module saves one"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&previous, dir.path(), &[]);
    let store_data = dir.path().join("data");
    let cli_config = dir.path().join("cli.toml");
    let keys = dir.path().join("keys");
    let store = LiveStore::start(&store_data, &keys, &cli_config);

    let (data_dir, paths) = board_dir(&dir.path().join("user"));
    std::fs::copy(
        dir.path().join("host.json"),
        crate::host_file::host_file_path(&data_dir),
    )
    .unwrap();
    let expected: ExpectedRows =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("expected.json")).unwrap())
            .unwrap();

    // Always publish. With the module unchanged the hashes would match and
    // startup would only connect, never proving that the store's owner can
    // still publish to it — the step that fails when the CLI login changed.
    let record = FileModuleHashRecord::in_data_dir(&store_data);
    if record.recorded_module_hash().unwrap().as_deref() == Some(embedded_module_hash().as_str()) {
        eprintln!("upgrade smoke: module unchanged; republishing it, not migrating");
        std::fs::remove_file(record.path()).unwrap();
    } else {
        eprintln!("upgrade smoke: publishing over the previous module");
    }

    let b = boot(
        &data_dir,
        &paths,
        managed_target(store.address(), &store_data, dir.path(), &cli_config, &keys),
    )
    .await;
    if expected
        .tasks
        .iter()
        .chain(&expected.epics)
        .any(|id| *id <= i64::MAX as u128)
    {
        let Err(error) = b else {
            panic!("numeric store must require offline conversion")
        };
        assert!(error.to_string().contains("uuid_cutover.py"), "{error}");
        assert_ne!(
            record.recorded_module_hash().unwrap(),
            Some(embedded_module_hash())
        );
        return;
    }
    let b = b.unwrap_or_else(|e| panic!("upgrade smoke: bootstrap aborted: {e}"));
    // The record was removed above, so only a publish brings it back: this
    // is what proves the owner's publish ran, not just that startup finished.
    assert_eq!(
        record.recorded_module_hash(),
        Ok(Some(embedded_module_hash())),
        "upgrade smoke: startup did not publish the embedded module"
    );

    let seen = visible_rows(&b).await;
    let lost = ExpectedRows {
        tasks: expected
            .tasks
            .iter()
            .copied()
            .filter(|t| !seen.tasks.contains(t))
            .collect(),
        epics: expected
            .epics
            .iter()
            .copied()
            .filter(|e| !seen.epics.contains(e))
            .collect(),
    };
    assert_eq!(
        lost,
        ExpectedRows {
            tasks: vec![],
            epics: vec![]
        },
        "upgrade smoke: the user lost rows; saw {seen:?}"
    );
}

/// `AbortWhenTheCliDoesNotOwnTheManagedDatabase` against a real store: the
/// previous store's database is owned by *user*, and the CLI config the board
/// is given holds a different login, so startup stops before publishing
/// instead of failing on the store's 403.
#[tokio::test(flavor = "multi_thread")]
async fn a_cli_login_that_does_not_own_the_database_aborts_before_publishing() {
    if !live_store_tests_should_run() {
        return;
    }
    let Some(own) = own_module_store().await else {
        eprintln!("not a git checkout, so no store cache: skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&own, dir.path(), &[]);
    let store_data = dir.path().join("data");
    let owner_config = dir.path().join("cli.toml");
    let keys = dir.path().join("keys");
    let store = LiveStore::start(&store_data, &keys, &owner_config);
    let owner = cli_identity(&owner_config);

    // A config of its own: its first call against this store gets a
    // server-issued login, which is not the owner's.
    let other_config = dir.path().join("other-cli.toml");
    super::live_store::spacetime(&other_config, &["list", "-s", &store.url()]);
    let other = cli_identity(&other_config);
    assert_ne!(other, owner, "the second login must be someone else");

    let (data_dir, paths) = board_dir(&dir.path().join("user"));
    let record = FileModuleHashRecord::in_data_dir(&store_data);
    // Make a publish due, so the abort is shown to come before it.
    let _ = std::fs::remove_file(record.path());

    let aborted = boot(
        &data_dir,
        &paths,
        managed_target(
            store.address(),
            &store_data,
            dir.path(),
            &other_config,
            &keys,
        ),
    )
    .await;
    let message = match aborted {
        Ok(_) => panic!("startup went on with a CLI login that does not own the database"),
        Err(e) => e.to_string(),
    };
    assert!(
        message.contains(&other) && message.contains(&owner),
        "the abort names both identities: {message}"
    );
    assert_eq!(
        record.recorded_module_hash(),
        Ok(None),
        "nothing was published"
    );
}
