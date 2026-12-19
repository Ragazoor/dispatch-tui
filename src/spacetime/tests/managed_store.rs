//! The managed local store — `docs/specs/startup.allium`, from
//! `AbortWhenTheManagedStoreHasNoCli` through
//! `StopTheManagedStoreWhenStartupAborts`, and the invariants
//! `ANamedStoreIsNeverManaged`, `TheManagedStoreStopsWithItsBoard` and
//! `TheManagedStoreRunsTheEmbeddedModule`.
//!
//! The orchestration is driven through [`FakePorts`] and [`FakeHashes`], which
//! record every call, so each rule's "and nothing else happened" half is
//! asserted as well as its effect. The `spacetime publish` argv is asserted
//! through `MockProcessRunner`; the address probe against real loopback
//! sockets (no server needed, no sleeps).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proptest::prelude::*;

use crate::process::MockProcessRunner;
use crate::spacetime::managed_store::{
    address_action, after_publish, module_action, module_hash, probe_address, select_store,
    AddressAction, FileModuleHashRecord, HealthOutcome, ManagedAddressState, ManagedStore,
    ManagedStorePorts, ManagedStoreReady, ModuleAction, ModuleHashRecord, ModulePublishOutcome,
    SpacetimeCliPublisher, StoreSelection, MANAGED_DATABASE_NAME, MANAGED_STORE_ADDRESS,
    MANAGED_STORE_KILL_GRACE, MANAGED_STORE_START_TIMEOUT, MANAGED_STORE_STOP_TIMEOUT,
    MODULE_HASH_FILE, STORE_CLOSE_TIMEOUT,
};
use crate::startup_abort::StartupAbort;

const EMBEDDED: &str = "sha256:embedded";
const OLDER: &str = "sha256:older";

// ---------------------------------------------------------------------------
// Fakes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Probe,
    Start,
    DatabaseExists,
    Publish,
    Claim,
    Stop,
    StopSpawned,
    FailedToSave,
    PublishLock,
    /// Logged by a test's own close future, so its place among the store
    /// calls is recorded in the same order.
    Close,
}

struct FakePorts {
    state: ManagedAddressState,
    start: Result<(), String>,
    database_exists: bool,
    publish: ModulePublishOutcome,
    stop_in_time: bool,
    failed_to_save: bool,
    owner: Option<String>,
    cli_identity: Option<String>,
    address: String,
    /// What taking the publish lock does: `Err` refuses with that reason.
    lock: Result<(), String>,
    lock_dir: tempfile::TempDir,
    /// A board exit (a signal, say) run while the publish lock is being taken.
    exit_during_lock: std::sync::OnceLock<std::sync::Weak<ManagedStore>>,
    calls: Mutex<Vec<Call>>,
}

impl FakePorts {
    fn new(state: ManagedAddressState) -> Self {
        Self {
            state,
            start: Ok(()),
            database_exists: true,
            publish: ModulePublishOutcome::Published,
            stop_in_time: true,
            failed_to_save: false,
            owner: None,
            cli_identity: None,
            address: MANAGED_STORE_ADDRESS.to_string(),
            lock: Ok(()),
            lock_dir: tempfile::tempdir().unwrap(),
            exit_during_lock: std::sync::OnceLock::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn count(&self, call: Call) -> usize {
        self.calls().iter().filter(|c| **c == call).count()
    }

    fn log(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }
}

impl ManagedStorePorts for FakePorts {
    fn managed_address(&self) -> String {
        self.address.clone()
    }
    fn probe_managed_address(&self) -> ManagedAddressState {
        self.log(Call::Probe);
        self.state
    }
    fn start_managed_store(&self) -> Result<(), String> {
        self.log(Call::Start);
        self.start.clone()
    }
    fn managed_database_exists(&self) -> bool {
        self.log(Call::DatabaseExists);
        self.database_exists
    }
    fn managed_database_owner(&self) -> Option<String> {
        self.owner.clone()
    }
    fn cli_identity(&self) -> Option<String> {
        self.cli_identity.clone()
    }
    fn publish_embedded_module(&self) -> ModulePublishOutcome {
        self.log(Call::Publish);
        self.publish.clone()
    }
    fn claim_store_owner(&self) {
        self.log(Call::Claim);
    }
    fn stop_managed_store(&self) -> bool {
        self.log(Call::Stop);
        self.stop_in_time
    }
    fn stop_spawned_store(&self) -> bool {
        self.log(Call::StopSpawned);
        self.stop_in_time
    }
    fn lock_publish(&self) -> Result<crate::spacetime::managed_store::PublishLock, String> {
        self.log(Call::PublishLock);
        if let Some(store) = self
            .exit_during_lock
            .get()
            .and_then(std::sync::Weak::upgrade)
        {
            store.stop_on_exit();
        }
        self.lock.clone()?;
        crate::spacetime::managed_store::PublishLock::acquire(
            &self.lock_dir.path().join("publish.lock"),
            Duration::from_secs(1),
            |_| {},
        )
        .map_err(|e| e.to_string())
    }
    fn managed_store_failed_to_save(&self) -> bool {
        self.log(Call::FailedToSave);
        self.failed_to_save
    }
}

fn stops(ports: &FakePorts) -> usize {
    ports.count(Call::Stop) + ports.count(Call::StopSpawned)
}

struct FakeHashes {
    recorded: Mutex<Option<String>>,
    /// Reads answered in turn before `recorded` is: an unreadable record,
    /// or one another launch changes between two reads.
    reads: Mutex<std::collections::VecDeque<Result<Option<String>, String>>>,
    keeps_records: bool,
    writes: Mutex<Vec<String>>,
}

impl FakeHashes {
    fn new(recorded: Option<&str>) -> Self {
        Self {
            recorded: Mutex::new(recorded.map(str::to_string)),
            reads: Mutex::new(std::collections::VecDeque::new()),
            keeps_records: true,
            writes: Mutex::new(Vec::new()),
        }
    }
    fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }
    fn current(&self) -> Option<String> {
        self.recorded.lock().unwrap().clone()
    }
}

impl ModuleHashRecord for FakeHashes {
    fn recorded_module_hash(&self) -> Result<Option<String>, String> {
        match self.reads.lock().unwrap().pop_front() {
            Some(read) => read,
            None => Ok(self.current()),
        }
    }
    fn record_module_hash(&self, hash: &str) -> bool {
        self.writes.lock().unwrap().push(hash.to_string());
        if self.keeps_records {
            *self.recorded.lock().unwrap() = Some(hash.to_string());
        }
        self.keeps_records
    }
}

fn store(ports: &Arc<FakePorts>, hashes: &Arc<FakeHashes>) -> ManagedStore {
    ManagedStore::new(ports.clone(), hashes.clone(), EMBEDDED)
}

fn ready() -> ManagedStoreReady {
    ManagedStoreReady {
        server: format!("http://{MANAGED_STORE_ADDRESS}"),
        database: MANAGED_DATABASE_NAME.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Config defaults
// ---------------------------------------------------------------------------

#[test]
fn managed_store_config_matches_the_spec_defaults() {
    assert_eq!(MANAGED_STORE_ADDRESS, "127.0.0.1:3000");
    assert_eq!(MANAGED_DATABASE_NAME, "dispatch");
    assert_eq!(MANAGED_STORE_START_TIMEOUT, Duration::from_secs(15));
    assert_eq!(MANAGED_STORE_STOP_TIMEOUT, Duration::from_secs(5));
    assert_eq!(MANAGED_STORE_KILL_GRACE, Duration::from_secs(1));
    assert!(
        MANAGED_STORE_ADDRESS.starts_with("127.0.0.1:"),
        "the managed store is loopback only"
    );
}

// ---------------------------------------------------------------------------
// AbortWhenTheManagedStoreHasNoCli / ANamedStoreIsNeverManaged
// ---------------------------------------------------------------------------

#[test]
fn no_store_named_and_no_cli_aborts_with_spacetime_cli_missing() {
    assert_eq!(
        select_store(None, || false),
        Err(StartupAbort::SpacetimeCliMissing)
    );
}

#[test]
fn no_store_named_with_the_cli_selects_the_managed_store() {
    assert_eq!(select_store(None, || true), Ok(StoreSelection::Managed));
}

#[test]
fn a_named_store_is_used_as_is_and_the_cli_is_never_asked_for() {
    let named = "http://team-store.example:3000".to_string();
    assert_eq!(
        select_store(Some(named.clone()), || panic!(
            "a named store must not consult the CLI"
        )),
        Ok(StoreSelection::Named(named))
    );
}

#[test]
fn naming_the_managed_address_itself_opts_out_of_management() {
    let spelled_out = format!("http://{MANAGED_STORE_ADDRESS}");
    assert_eq!(
        select_store(Some(spelled_out.clone()), || false),
        Ok(StoreSelection::Named(spelled_out))
    );
}

#[test]
fn a_blank_named_store_counts_as_none() {
    assert_eq!(
        select_store(Some("  ".into()), || true),
        Ok(StoreSelection::Managed)
    );
    assert_eq!(
        select_store(Some(String::new()), || false),
        Err(StartupAbort::SpacetimeCliMissing)
    );
}

// ---------------------------------------------------------------------------
// The three ManagedStoreRequested rules, as a decision
// ---------------------------------------------------------------------------

#[test]
fn a_store_answering_on_the_managed_address_is_adopted() {
    assert_eq!(
        address_action(ManagedAddressState::StoreAnswering, MANAGED_STORE_ADDRESS),
        AddressAction::Adopt
    );
}

#[test]
fn nothing_listening_on_the_managed_address_starts_a_store() {
    assert_eq!(
        address_action(ManagedAddressState::NothingListening, MANAGED_STORE_ADDRESS),
        AddressAction::Start
    );
}

#[test]
fn something_else_on_the_managed_address_aborts_naming_it() {
    assert_eq!(
        address_action(
            ManagedAddressState::HeldBySomethingElse,
            MANAGED_STORE_ADDRESS
        ),
        AddressAction::Abort(StartupAbort::ManagedStorePortTaken {
            address: MANAGED_STORE_ADDRESS.to_string()
        })
    );
}

/// startup.allium: OneManagedStoreAddress. A store laid out on another
/// address is connected to there, never on the default one.
#[test]
fn bring_up_returns_the_layout_address_not_the_default() {
    let ports = Arc::new(FakePorts {
        address: "127.0.0.1:4123".to_string(),
        ..FakePorts::new(ManagedAddressState::StoreAnswering)
    });
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    assert_eq!(
        store(&ports, &hashes).bring_up().unwrap().server,
        "http://127.0.0.1:4123"
    );
}

#[test]
fn a_taken_port_names_the_layout_address() {
    assert_eq!(
        address_action(ManagedAddressState::HeldBySomethingElse, "127.0.0.1:4123"),
        AddressAction::Abort(StartupAbort::ManagedStorePortTaken {
            address: "127.0.0.1:4123".to_string()
        })
    );
}

// ---------------------------------------------------------------------------
// ConnectWhenTheManagedModuleIsCurrent / PublishTheEmbeddedModuleWhenTheStoreDiffers
// ---------------------------------------------------------------------------

#[test]
fn a_recorded_hash_equal_to_the_embedded_one_connects_without_publishing() {
    assert_eq!(
        module_action(Some(EMBEDDED), EMBEDDED, true),
        ModuleAction::Connect
    );
}

#[test]
fn a_recorded_hash_that_differs_publishes() {
    assert_eq!(
        module_action(Some(OLDER), EMBEDDED, true),
        ModuleAction::Publish
    );
}

#[test]
fn no_recorded_hash_publishes() {
    assert_eq!(module_action(None, EMBEDDED, true), ModuleAction::Publish);
}

#[test]
fn a_missing_dispatch_database_publishes_even_when_the_hash_matches() {
    assert_eq!(
        module_action(Some(EMBEDDED), EMBEDDED, false),
        ModuleAction::Publish
    );
}

// ---------------------------------------------------------------------------
// The three ModulePublishFinished rules, as a decision
// ---------------------------------------------------------------------------

#[test]
fn a_published_module_goes_on_to_connect() {
    assert_eq!(after_publish(&ModulePublishOutcome::Published), Ok(()));
}

#[test]
fn a_module_needing_manual_migration_aborts_with_the_error_attached() {
    assert_eq!(
        after_publish(&ModulePublishOutcome::NeedsManualMigration {
            error: "column removed".into()
        }),
        Err(StartupAbort::ModuleNeedsManualMigration {
            reason: "column removed".into()
        })
    );
}

#[test]
fn any_other_publish_failure_aborts_with_the_error_attached() {
    assert_eq!(
        after_publish(&ModulePublishOutcome::PublishFailed {
            error: "upload refused".into()
        }),
        Err(StartupAbort::ModulePublishFailed {
            reason: "upload refused".into()
        })
    );
}

// ---------------------------------------------------------------------------
// ManagedStore::bring_up — the sequence
// ---------------------------------------------------------------------------

#[test]
fn a_fresh_orchestrator_holds_nothing() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    assert!(!store(&ports, &hashes).held_by_this_board());
    assert!(ports.calls().is_empty());
}

#[test]
fn adopting_a_current_store_connects_and_holds_it_without_starting_or_publishing() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert_eq!(managed.bring_up(), Ok(ready()));
    assert!(
        managed.held_by_this_board(),
        "adopting makes it this board's"
    );
    assert_eq!(ports.count(Call::Start), 0);
    assert_eq!(ports.count(Call::Publish), 0);
    assert_eq!(ports.count(Call::Stop), 0);
    assert!(hashes.writes().is_empty());
}

#[test]
fn a_port_held_by_another_program_aborts_without_starting_holding_or_stopping() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::HeldBySomethingElse));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert_eq!(
        managed.bring_up(),
        Err(StartupAbort::ManagedStorePortTaken {
            address: MANAGED_STORE_ADDRESS.to_string()
        })
    );
    assert!(!managed.held_by_this_board());
    assert_eq!(ports.calls(), vec![Call::Probe]);
}

#[test]
fn nothing_listening_starts_the_store_then_connects_holding_it() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert_eq!(managed.bring_up(), Ok(ready()));
    assert!(managed.held_by_this_board());
    assert_eq!(ports.count(Call::Start), 1);
    assert_eq!(ports.count(Call::Stop), 0);
}

#[test]
fn a_start_abort_says_so_when_the_store_did_not_stop_in_time() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.start = Err("did not serve HTTP within 15s".into());
    fake.stop_in_time = false;
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert_eq!(
        managed.bring_up(),
        Err(StartupAbort::ManagedStoreDidNotStart {
            reason: "did not serve HTTP within 15s".into(),
            stopped: false,
        })
    );
}

#[test]
fn a_stop_that_timed_out_is_reported_again_by_the_exit_that_follows() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.start = Err("did not serve HTTP within 15s".into());
    fake.stop_in_time = false;
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert!(managed.bring_up().is_err());
    assert!(!managed.stop_on_exit(), "the first stop's result stands");
    assert_eq!(ports.count(Call::StopSpawned) + ports.count(Call::Stop), 1);
}

#[test]
fn a_store_that_does_not_start_aborts_with_its_error_and_is_still_stopped() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.start = Err("did not serve HTTP within 15s".into());
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert_eq!(
        managed.bring_up(),
        Err(StartupAbort::ManagedStoreDidNotStart {
            reason: "did not serve HTTP within 15s".into(),
            stopped: true,
        })
    );
    assert!(
        managed.held_by_this_board(),
        "held from the moment the start is attempted"
    );
    assert_eq!(
        ports.count(Call::StopSpawned),
        1,
        "a slow store must not come up unowned"
    );
    assert_eq!(
        ports.count(Call::Stop),
        0,
        "a failed start must not signal whatever else holds the port"
    );
    assert_eq!(ports.count(Call::Publish), 0);
}

#[test]
fn a_current_module_is_not_published() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    store(&ports, &hashes).bring_up().unwrap();
    assert_eq!(ports.count(Call::Publish), 0);
}

#[test]
fn a_current_module_still_claims_the_store_owner() {
    // A claim that failed after the publish is retried on the next start.
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    store(&ports, &hashes).bring_up().unwrap();
    assert_eq!(ports.count(Call::Claim), 1);
}

#[test]
fn a_publishing_bring_up_leaves_the_claim_to_the_publish() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));
    store(&ports, &hashes).bring_up().unwrap();
    assert_eq!(ports.count(Call::Claim), 0);
}

#[test]
fn a_differing_module_is_published_then_its_hash_recorded_then_connected() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));
    let managed = store(&ports, &hashes);

    assert_eq!(managed.bring_up(), Ok(ready()));
    assert_eq!(ports.count(Call::Publish), 1);
    assert_eq!(hashes.writes(), vec![EMBEDDED.to_string()]);
    assert_eq!(hashes.current().as_deref(), Some(EMBEDDED));
}

#[test]
fn a_store_with_no_recorded_hash_is_published_to() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(None));
    assert_eq!(store(&ports, &hashes).bring_up(), Ok(ready()));
    assert_eq!(ports.count(Call::Publish), 1);
    assert_eq!(hashes.current().as_deref(), Some(EMBEDDED));
}

#[test]
fn a_store_missing_the_dispatch_database_is_published_to_despite_a_matching_hash() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.database_exists = false;
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    assert_eq!(store(&ports, &hashes).bring_up(), Ok(ready()));
    assert_eq!(ports.count(Call::Publish), 1);
}

#[test]
fn a_hash_that_cannot_be_recorded_still_connects() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let mut fake = FakeHashes::new(Some(OLDER));
    fake.keeps_records = false;
    let hashes = Arc::new(fake);
    let managed = store(&ports, &hashes);

    assert_eq!(managed.bring_up(), Ok(ready()));
    assert_eq!(hashes.writes(), vec![EMBEDDED.to_string()]);
    assert_eq!(ports.count(Call::Stop), 0);
}

#[test]
fn a_module_needing_manual_migration_aborts_records_nothing_and_stops_the_store() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.publish = ModulePublishOutcome::NeedsManualMigration {
        error: "Aborting publish due to required manual migration.".into(),
    };
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));
    let managed = store(&ports, &hashes);

    assert_eq!(
        managed.bring_up(),
        Err(StartupAbort::ModuleNeedsManualMigration {
            reason: "Aborting publish due to required manual migration.".into()
        })
    );
    assert!(
        hashes.writes().is_empty(),
        "a hash names only a module the store runs"
    );
    assert_eq!(hashes.current().as_deref(), Some(OLDER));
    assert_eq!(ports.count(Call::Stop), 1);
}

// ---------------------------------------------------------------------------
// AbortWhenTheCliDoesNotOwnTheManagedDatabase
// ---------------------------------------------------------------------------

fn owned_by(owner: Option<&str>, cli: Option<&str>) -> Arc<FakePorts> {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.owner = owner.map(str::to_string);
    fake.cli_identity = cli.map(str::to_string);
    Arc::new(fake)
}

#[test]
fn the_owner_and_the_cli_identity_are_read_from_their_outputs() {
    use crate::spacetime::managed_store::{parse_database_owner, parse_login_identity};
    let body = "HTTP/1.1 200 OK\r\n\r\n{\"database_identity\":{\"__identity__\":\"0xc200aa\"},\"owner_identity\":{\"__identity__\":\"0xC200BB12\"},\"host_type\":{}}";
    assert_eq!(parse_database_owner(body).as_deref(), Some("c200bb12"));
    assert_eq!(parse_database_owner("{}"), None);
    assert_eq!(
        parse_login_identity("You are logged in as c200bb12\n").as_deref(),
        Some("c200bb12")
    );
    assert_eq!(parse_login_identity("You are not logged in"), None);
}

#[test]
fn a_cli_logged_in_as_someone_else_aborts_before_publishing_and_leaves_an_adopted_store() {
    let ports = owned_by(Some("aaaa"), Some("bbbb"));
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

    assert_eq!(
        store(&ports, &hashes).bring_up(),
        Err(StartupAbort::ManagedDatabaseNotOwned {
            cli: "bbbb".into(),
            owner: "aaaa".into()
        })
    );
    assert_eq!(ports.count(Call::Publish), 0);
    assert!(hashes.writes().is_empty());
    assert_eq!(stops(&ports), 0);
}

// startup.allium: ImportBringsUpTheManagedStore — an import leaves a store it
// adopted running, refusal or not; a board may be using it.
#[test]
fn an_import_refused_on_ownership_leaves_an_adopted_store_running() {
    let ports = owned_by(Some("aaaa"), Some("bbbb"));
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

    assert_eq!(
        store(&ports, &hashes).bring_up_for_import(),
        Err(StartupAbort::ManagedDatabaseNotOwned {
            cli: "bbbb".into(),
            owner: "aaaa".into()
        })
    );
    assert_eq!(stops(&ports), 0);
}

#[test]
fn an_import_whose_publish_fails_leaves_an_adopted_store_running() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.publish = ModulePublishOutcome::NeedsManualMigration {
        error: "manual migration".into(),
    };
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

    assert!(store(&ports, &hashes).bring_up_for_import().is_err());
    assert_eq!(stops(&ports), 0);
}

#[test]
fn an_import_whose_publish_fails_stops_only_the_store_it_started() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.publish = ModulePublishOutcome::NeedsManualMigration {
        error: "manual migration".into(),
    };
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

    assert!(store(&ports, &hashes).bring_up_for_import().is_err());
    assert_eq!(ports.count(Call::Stop), 0);
    assert_eq!(ports.count(Call::StopSpawned), 1);
}

#[test]
fn the_ownership_check_runs_even_when_no_publish_is_due() {
    let ports = owned_by(Some("aaaa"), Some("bbbb"));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));

    assert_eq!(
        store(&ports, &hashes).bring_up(),
        Err(StartupAbort::ManagedDatabaseNotOwned {
            cli: "bbbb".into(),
            owner: "aaaa".into()
        })
    );
    assert_eq!(stops(&ports), 0, "an adopted store is left running");
}

#[test]
fn the_owner_logged_in_publishes_as_usual() {
    let ports = owned_by(Some("aaaa"), Some("aaaa"));
    let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

    assert_eq!(store(&ports, &hashes).bring_up(), Ok(ready()));
    assert_eq!(ports.count(Call::Publish), 1);
}

#[test]
fn an_unreadable_owner_or_cli_identity_does_not_abort() {
    for (owner, cli) in [(None, Some("bbbb")), (Some("aaaa"), None), (None, None)] {
        let ports = owned_by(owner, cli);
        let hashes = Arc::new(FakeHashes::new(Some(OLDER)));

        assert_eq!(store(&ports, &hashes).bring_up(), Ok(ready()));
        assert_eq!(ports.count(Call::Publish), 1);
    }
}

#[test]
fn a_failed_publish_aborts_records_nothing_and_stops_the_store() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.publish = ModulePublishOutcome::PublishFailed {
        error: "module failed to initialise".into(),
    };
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(None));
    let managed = store(&ports, &hashes);

    assert_eq!(
        managed.bring_up(),
        Err(StartupAbort::ModulePublishFailed {
            reason: "module failed to initialise".into()
        })
    );
    assert!(hashes.writes().is_empty());
    assert_eq!(ports.count(Call::Stop), 1);
}

#[test]
fn publishing_happens_before_bring_up_returns_so_before_any_connection() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(None));
    store(&ports, &hashes).bring_up().unwrap();
    let calls = ports.calls();
    let start = calls.iter().position(|c| *c == Call::Start).unwrap();
    let publish = calls.iter().position(|c| *c == Call::Publish).unwrap();
    assert!(
        start < publish,
        "the store is serving before it is published to: {calls:?}"
    );
}

// ---------------------------------------------------------------------------
// StopTheManagedStoreWhenTheBoardExits / StopTheManagedStoreWhenStartupAborts
// ---------------------------------------------------------------------------

#[test]
fn the_board_exit_stops_a_store_it_started() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    assert!(managed.stop_on_exit());
    assert_eq!(ports.count(Call::Stop), 1);
}

// ---------------------------------------------------------------------------
// CloseTheStoreConnectionWhenTheBoardExits
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_board_exit_closes_its_connection_before_it_stops_the_store() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = Arc::new(store(&ports, &hashes));
    managed.bring_up().unwrap();

    let closing = ports.clone();
    let stopped = managed
        .stop_on_exit_after_closing(async move { closing.log(Call::Close) }, STORE_CLOSE_TIMEOUT)
        .await;

    assert!(stopped);
    let calls = ports.calls();
    let close = calls.iter().position(|c| *c == Call::Close);
    let stop = calls.iter().position(|c| *c == Call::Stop);
    assert!(
        matches!((close, stop), (Some(close), Some(stop)) if close < stop),
        "the connection closes, then the store stops: {calls:?}"
    );
}

#[tokio::test]
async fn a_close_that_never_finishes_still_lets_the_store_stop() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = Arc::new(store(&ports, &hashes));
    managed.bring_up().unwrap();

    let exit =
        managed.stop_on_exit_after_closing(std::future::pending::<()>(), Duration::from_millis(10));
    let stopped = tokio::time::timeout(Duration::from_secs(30), exit)
        .await
        .expect("a close that never answers must not hold up the stop");

    assert!(stopped);
    assert_eq!(ports.count(Call::Stop), 1);
}

#[test]
fn the_close_bound_is_well_under_a_second() {
    assert!(STORE_CLOSE_TIMEOUT < Duration::from_secs(1));
}

#[tokio::test]
async fn a_board_that_holds_no_store_neither_closes_nor_stops_on_exit() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = Arc::new(store(&ports, &hashes));

    let closing = ports.clone();
    let stopped = managed
        .stop_on_exit_after_closing(async move { closing.log(Call::Close) }, STORE_CLOSE_TIMEOUT)
        .await;

    assert!(stopped);
    assert_eq!(ports.count(Call::Close), 0);
    assert_eq!(stops(&ports), 0);
}

#[test]
fn the_board_exit_stops_a_store_it_adopted() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    assert!(managed.stop_on_exit());
    assert_eq!(ports.count(Call::Stop), 1);
}

#[test]
fn an_import_exit_leaves_an_adopted_store_running() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    assert!(managed.stop_spawned_on_exit());
    assert_eq!(stops(&ports), 0);
}

#[test]
fn an_import_exit_stops_only_a_store_it_started() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    assert!(managed.stop_spawned_on_exit());
    assert_eq!(ports.count(Call::StopSpawned), 1);
    assert_eq!(ports.count(Call::Stop), 0);
}

#[test]
fn the_board_exit_stops_nothing_it_does_not_hold() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    assert!(managed.stop_on_exit());
    assert_eq!(ports.count(Call::Stop), 0);
}

#[test]
fn a_stop_that_runs_out_its_timeout_is_reported() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.stop_in_time = false;
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    assert!(!managed.stop_on_exit());
    assert_eq!(ports.count(Call::Stop), 1);
}

#[test]
fn a_later_startup_abort_stops_a_held_store_and_keeps_its_reason() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);
    managed.bring_up().unwrap();

    let reason = StartupAbort::StoreUnavailable {
        reason: "subscription refused".into(),
    };
    assert_eq!(managed.abort_startup(reason.clone()), reason);
    assert_eq!(ports.count(Call::Stop), 1);
}

#[test]
fn a_startup_abort_before_anything_is_held_stops_nothing() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(Some(EMBEDDED)));
    let managed = store(&ports, &hashes);

    let reason = StartupAbort::AgentPortUnavailable { port: 8899 };
    assert_eq!(managed.abort_startup(reason.clone()), reason);
    assert_eq!(ports.count(Call::Stop), 0);
}

// ---------------------------------------------------------------------------
// Invariants, over every combination the ports can answer
// ---------------------------------------------------------------------------

fn any_state() -> impl Strategy<Value = ManagedAddressState> {
    prop_oneof![
        Just(ManagedAddressState::StoreAnswering),
        Just(ManagedAddressState::NothingListening),
        Just(ManagedAddressState::HeldBySomethingElse),
    ]
}

fn any_outcome() -> impl Strategy<Value = ModulePublishOutcome> {
    prop_oneof![
        Just(ModulePublishOutcome::Published),
        Just(ModulePublishOutcome::NeedsManualMigration {
            error: "manual".into()
        }),
        Just(ModulePublishOutcome::LoginTokenRejected {
            error: "401 Unauthorized".into()
        }),
        Just(ModulePublishOutcome::PublishFailed {
            error: "failed".into()
        }),
    ]
}

proptest! {
    /// TheManagedStoreRunsTheEmbeddedModule: bring_up hands back somewhere to
    /// connect only when the store already ran this binary's module, or the
    /// module was just published and its hash recorded.
    #[test]
    fn the_managed_store_runs_the_embedded_module(
        state in any_state(),
        start_ok in any::<bool>(),
        recorded in prop_oneof![Just(None), Just(Some(EMBEDDED)), Just(Some(OLDER))],
        database_exists in any::<bool>(),
        outcome in any_outcome(),
        keeps_records in any::<bool>(),
    ) {
        let mut fake = FakePorts::new(state);
        fake.start = if start_ok { Ok(()) } else { Err("no".into()) };
        fake.database_exists = database_exists;
        fake.publish = outcome.clone();
        let ports = Arc::new(fake);
        let mut h = FakeHashes::new(recorded);
        h.keeps_records = keeps_records;
        let hashes = Arc::new(h);

        if store(&ports, &hashes).bring_up().is_ok() {
            let published = ports.count(Call::Publish) == 1;
            let already_current = recorded == Some(EMBEDDED) && database_exists;
            prop_assert!(
                (already_current && !published)
                    || (published
                        && outcome == ModulePublishOutcome::Published
                        && hashes.writes() == vec![EMBEDDED.to_string()]),
                "connected without the embedded module: calls {:?}", ports.calls()
            );
        }
    }

    /// TheManagedStoreStopsWithItsBoard: every abort bring_up returns has
    /// stopped, exactly once, a store this launch started or one it published
    /// to; an adopted store an abort before any publish lets go of, and a
    /// store it does not hold, are never stopped.
    #[test]
    fn the_managed_store_stops_with_its_board(
        state in any_state(),
        start_ok in any::<bool>(),
        recorded in prop_oneof![Just(None), Just(Some(EMBEDDED)), Just(Some(OLDER))],
        database_exists in any::<bool>(),
        outcome in any_outcome(),
        lock_ok in any::<bool>(),
        foreign_owner in any::<bool>(),
    ) {
        let mut fake = FakePorts::new(state);
        fake.start = if start_ok { Ok(()) } else { Err("no".into()) };
        fake.database_exists = database_exists;
        fake.publish = outcome;
        if !lock_ok {
            fake.lock = Err("held".into());
        }
        if foreign_owner {
            fake.owner = Some("aaaa".into());
            fake.cli_identity = Some("bbbb".into());
        }
        let ports = Arc::new(fake);
        let hashes = Arc::new(FakeHashes::new(recorded));
        let managed = store(&ports, &hashes);

        let started = state == ManagedAddressState::NothingListening;
        let adopted = state == ManagedAddressState::StoreAnswering;
        match managed.bring_up() {
            Err(abort) => {
                // StopTheManagedStoreWhenStartupAborts: before a publish was
                // sent, only a store this launch started is stopped.
                let published = ports.count(Call::Publish) > 0;
                let expected = usize::from(started || (adopted && published));
                prop_assert_eq!(stops(&ports), expected);
                prop_assert_eq!(managed.held_by_this_board(), started || published);
                managed.abort_startup(abort);
                managed.stop_on_exit();
                prop_assert_eq!(stops(&ports), expected);
            }
            Ok(_) => {
                prop_assert!(managed.held_by_this_board());
                prop_assert_eq!(stops(&ports), 0);
                managed.stop_on_exit();
                prop_assert_eq!(stops(&ports), 1);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// module_hash
// ---------------------------------------------------------------------------

#[test]
fn the_module_hash_is_a_prefixed_sha256_of_the_wasm_bytes() {
    assert_eq!(
        module_hash(b""),
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(module_hash(b"\0asm one"), module_hash(b"\0asm one"));
    assert_ne!(module_hash(b"\0asm one"), module_hash(b"\0asm two"));
}

// ---------------------------------------------------------------------------
// FileModuleHashRecord
// ---------------------------------------------------------------------------

#[test]
fn the_hash_record_lives_in_the_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let record = FileModuleHashRecord::in_data_dir(dir.path());
    assert_eq!(record.path(), dir.path().join(MODULE_HASH_FILE));
}

#[test]
fn no_hash_file_means_no_recorded_hash() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        FileModuleHashRecord::in_data_dir(dir.path()).recorded_module_hash(),
        Ok(None)
    );
}

#[test]
fn a_blank_hash_file_means_no_recorded_hash() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(MODULE_HASH_FILE), "\n").unwrap();
    assert_eq!(
        FileModuleHashRecord::in_data_dir(dir.path()).recorded_module_hash(),
        Ok(None)
    );
}

#[test]
fn a_recorded_hash_reads_back_across_instances() {
    let dir = tempfile::tempdir().unwrap();
    assert!(FileModuleHashRecord::in_data_dir(dir.path()).record_module_hash(EMBEDDED));
    assert_eq!(
        FileModuleHashRecord::in_data_dir(dir.path()).recorded_module_hash(),
        Ok(Some(EMBEDDED.to_string()))
    );
    assert!(FileModuleHashRecord::in_data_dir(dir.path()).record_module_hash(OLDER));
    assert_eq!(
        FileModuleHashRecord::in_data_dir(dir.path()).recorded_module_hash(),
        Ok(Some(OLDER.to_string()))
    );
}

#[test]
fn a_hash_file_that_cannot_be_read_is_an_error_not_unrecorded() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(MODULE_HASH_FILE)).unwrap();
    let read = FileModuleHashRecord::in_data_dir(dir.path()).recorded_module_hash();
    let error = read.unwrap_err();
    assert!(error.contains(MODULE_HASH_FILE), "{error}");
}

#[test]
fn a_hash_that_cannot_be_written_reports_false_rather_than_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let not_a_dir = dir.path().join("a-file");
    std::fs::write(&not_a_dir, "x").unwrap();
    assert!(!FileModuleHashRecord::in_data_dir(&not_a_dir).record_module_hash(EMBEDDED));
}

// ---------------------------------------------------------------------------
// SpacetimeCliPublisher — PublishingNeverClearsData
// ---------------------------------------------------------------------------

fn publish_with(
    response: anyhow::Result<std::process::Output>,
) -> (ModulePublishOutcome, Vec<String>) {
    let runner = Arc::new(MockProcessRunner::new(vec![response]).with_queued_window_lookup());
    let outcome =
        SpacetimeCliPublisher::new(runner.clone(), "/data/dispatch_module.wasm").publish();
    let calls = runner.recorded_calls();
    assert_eq!(calls.len(), 1, "one publish, one shell-out: {calls:?}");
    assert_eq!(calls[0].0, "spacetime");
    (outcome, calls[0].1.clone())
}

#[test]
fn publish_targets_the_managed_database_with_the_embedded_wasm_and_never_clears_data() {
    let (_, argv) = publish_with(MockProcessRunner::ok());

    assert!(argv.contains(&"publish".to_string()), "{argv:?}");
    let bin = argv
        .iter()
        .position(|a| a == "-b" || a == "--bin-path")
        .expect("publishes the prebuilt wasm, not a build");
    assert_eq!(argv[bin + 1], "/data/dispatch_module.wasm");
    let server = argv
        .iter()
        .position(|a| a == "-s" || a == "--server")
        .expect("names the server");
    assert!(argv[server + 1].contains(MANAGED_STORE_ADDRESS), "{argv:?}");
    assert_eq!(argv.last().map(String::as_str), Some(MANAGED_DATABASE_NAME));

    assert!(
        argv.contains(&"--delete-data=never".to_string()),
        "{argv:?}"
    );
    for arg in &argv {
        let clears = arg == "-c" || (arg.contains("delete-data") && arg != "--delete-data=never");
        assert!(
            !clears,
            "a data-clearing option reached the publish: {arg} in {argv:?}"
        );
    }
}

#[test]
fn a_successful_publish_is_published() {
    assert_eq!(
        publish_with(MockProcessRunner::ok()).0,
        ModulePublishOutcome::Published
    );
}

#[test]
fn a_refused_automigration_is_needs_manual_migration() {
    for stderr in [
        "Aborting publish due to required manual migration.",
        "Aborting because publishing would require manual migration or deletion of data and --delete-data was not specified.",
    ] {
        match publish_with(MockProcessRunner::fail(stderr)).0 {
            ModulePublishOutcome::NeedsManualMigration { error } => {
                assert!(error.contains(stderr), "{error}")
            }
            other => panic!("{stderr:?} classified as {other:?}"),
        }
    }
}

// obligation: rule-success.AbortWhenThePublishLoginTokenIsRejected
#[test]
fn rejected_publish_login_explains_how_to_keep_database_ownership() {
    for diagnostic in [
        "Error: Pre-publish check failed with status 401 Unauthorized: Invalid token: InvalidSignature",
        "Error: Pre-publish check failed with status 401",
        "401 Unauthorized",
        "HTTP 401",
        "HTTP/1.1 401",
        "Status code: 401",
        "401",
        "Invalid token: InvalidSignature",
    ] {
        let (outcome, _) = publish_with(MockProcessRunner::fail(diagnostic));
        let abort = after_publish(&outcome).unwrap_err();
        assert_eq!(
            abort,
            StartupAbort::PublishLoginTokenRejected {
                reason: diagnostic.into()
            }
        );
        let message = abort.message();
        for detail in [
            diagnostic,
            "login token",
            "rejected",
            "stale",
            "signing keys",
            "Back up",
            "~/.config/spacetime/cli.toml",
            "spacetime login",
            "same account",
            "ownership check",
            "different account",
            "dispatch tui",
        ] {
            assert!(message.contains(detail), "missing {detail:?} in {message}");
        }
    }
}

// obligation: rule-failure.AbortWhenThePublishLoginTokenIsRejected.1
#[test]
fn any_other_publish_error_is_publish_failed_with_the_error() {
    for diagnostic in [
        "error: connection refused",
        "403 Forbidden",
        "error at line 401",
        "HTTP 4012",
        "port 30401 Unauthorized",
    ] {
        assert_eq!(
            publish_with(MockProcessRunner::fail(diagnostic)).0,
            ModulePublishOutcome::PublishFailed {
                error: diagnostic.into()
            }
        );
    }
}

#[test]
fn a_publish_that_could_not_run_is_publish_failed() {
    let (outcome, _) = publish_with(Err(anyhow::anyhow!("spacetime: not found")));
    assert!(
        matches!(outcome, ModulePublishOutcome::PublishFailed { ref error } if error.contains("not found")),
        "{outcome:?}"
    );
}

// ---------------------------------------------------------------------------
// probe_address — against real loopback sockets
// ---------------------------------------------------------------------------

const PROBE: Duration = Duration::from_millis(500);

/// Accept connections forever on a background thread, answering each with
/// `reply` (or nothing, holding the socket, when `None`).
fn serve(reply: Option<&'static [u8]>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            match reply {
                Some(bytes) => {
                    let _ = stream.write_all(bytes);
                }
                None => held.push(stream),
            }
        }
    });
    address
}

#[test]
fn a_port_nothing_listens_on_probes_as_nothing_listening() {
    // Port 1 is privileged: no test's listener can take it.
    assert_eq!(
        probe_address("127.0.0.1:1", PROBE),
        ManagedAddressState::NothingListening
    );
}

#[test]
fn a_server_answering_the_store_ping_probes_as_a_store() {
    let address = serve(Some(STORE_PING));
    assert_eq!(
        probe_address(&address, PROBE),
        ManagedAddressState::StoreAnswering
    );
}

/// What a real store answers `GET /v1/ping` with: an empty 200 carrying the
/// CORS headers its HTTP layer adds.
const STORE_PING: &[u8] = b"HTTP/1.1 200 OK\r\nvary: origin, access-control-request-method, access-control-request-headers\r\naccess-control-allow-origin: *\r\ncontent-length: 0\r\n\r\n";

#[test]
fn any_other_server_answering_200_to_the_ping_probes_as_something_else() {
    let address = serve(Some(
        b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello",
    ));
    assert_eq!(
        probe_address(&address, PROBE),
        ManagedAddressState::HeldBySomethingElse
    );
}

#[test]
fn an_http_server_that_is_not_a_store_probes_as_something_else() {
    let address = serve(Some(
        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
    ));
    assert_eq!(
        probe_address(&address, PROBE),
        ManagedAddressState::HeldBySomethingElse
    );
}

#[test]
fn a_non_http_listener_probes_as_something_else() {
    let address = serve(Some(b"SSH-2.0-OpenSSH_9.6\r\n"));
    assert_eq!(
        probe_address(&address, PROBE),
        ManagedAddressState::HeldBySomethingElse
    );
}

#[test]
fn a_listener_that_never_answers_probes_as_something_else_within_the_timeout() {
    let address = serve(None);
    assert_eq!(
        probe_address(&address, PROBE),
        ManagedAddressState::HeldBySomethingElse
    );
}

// ---------------------------------------------------------------------------
// The managed store's abort messages
// ---------------------------------------------------------------------------

#[test]
fn the_managed_store_abort_messages_name_their_remedy() {
    let cli = StartupAbort::SpacetimeCliMissing.message();
    assert!(cli.contains("spacetime"), "{cli}");
    assert!(
        cli.contains("--spacetime-server") || cli.contains("DISPATCH_SPACETIME_SERVER"),
        "{cli}"
    );

    let port = StartupAbort::ManagedStorePortTaken {
        address: MANAGED_STORE_ADDRESS.into(),
    }
    .message();
    assert!(port.contains(MANAGED_STORE_ADDRESS), "{port}");

    let start = StartupAbort::ManagedStoreDidNotStart {
        reason: "exited with status 1".into(),
        stopped: true,
    }
    .message();
    assert!(start.contains("exited with status 1"), "{start}");
    assert!(start.contains("Nothing was left running"), "{start}");
    let unstopped = StartupAbort::ManagedStoreDidNotStart {
        reason: "exited with status 1".into(),
        stopped: false,
    }
    .message();
    assert!(
        !unstopped.contains("Nothing was left running"),
        "a store that did not stop in time may still be running: {unstopped}"
    );
    assert!(unstopped.contains("may still be running"), "{unstopped}");

    let manual = StartupAbort::ModuleNeedsManualMigration {
        reason: "column removed".into(),
    }
    .message();
    assert!(manual.contains("column removed"), "{manual}");
    assert!(manual.contains(MANAGED_DATABASE_NAME), "{manual}");

    let failed = StartupAbort::ModulePublishFailed {
        reason: "upload refused".into(),
    }
    .message();
    assert!(failed.contains("upload refused"), "{failed}");

    let all = [cli, port, start, manual, failed];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b, "each abort is repaired by a different act");
        }
    }
}

#[test]
fn the_connection_and_the_managed_store_name_the_same_database() {
    // The board connects to `sync::SHARED_DATABASE_NAME`; the managed store
    // publishes `MANAGED_DATABASE_NAME`. Two constants that drift apart would
    // have every board connect to a database nothing published.
    assert_eq!(crate::sync::SHARED_DATABASE_NAME, MANAGED_DATABASE_NAME);
}

#[test]
fn normalize_server_trims_and_treats_blank_as_none() {
    use crate::spacetime::managed_store::normalize_server;
    assert_eq!(normalize_server(None), None);
    assert_eq!(normalize_server(Some(String::new())), None);
    assert_eq!(normalize_server(Some("  \t".into())), None);
    assert_eq!(
        normalize_server(Some(" http://h:1 ".into())),
        Some("http://h:1".to_string())
    );
}

/// An address that cannot be resolved has nothing listening on it. Decided
/// without a connection attempt, so it cannot wait out the timeout.
#[test]
fn an_unresolvable_address_is_nothing_listening() {
    assert_eq!(
        probe_address("not-an-address", Duration::from_millis(200)),
        ManagedAddressState::NothingListening
    );
}

// ---------------------------------------------------------------------------
// RestartTheManagedStoreWhenItStopsSaving
// ---------------------------------------------------------------------------

fn held_store(ports: &Arc<FakePorts>) -> ManagedStore {
    let store = store(ports, &Arc::new(FakeHashes::new(Some(EMBEDDED))));
    store.bring_up().unwrap();
    store
}

#[test]
fn a_store_that_is_still_saving_is_left_alone() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let store = held_store(&ports);
    let before = ports.count(Call::Start);

    assert_eq!(store.check_health(), HealthOutcome::Healthy);
    assert_eq!(ports.count(Call::Stop), 0);
    assert_eq!(ports.count(Call::Start), before);
}

#[test]
fn a_held_store_that_stopped_saving_is_stopped_then_started() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    let ports = Arc::new(fake);
    let store = held_store(&ports);

    assert_eq!(store.check_health(), HealthOutcome::Restarted);
    let calls = ports.calls();
    let stop = calls.iter().position(|c| *c == Call::Stop).unwrap();
    let start = calls.iter().position(|c| *c == Call::Start).unwrap();
    assert!(stop < start, "stop before start: {calls:?}");
}

#[test]
fn a_restart_that_cannot_start_the_store_says_why() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    fake.start = Err("did not serve HTTP".to_string());
    let ports = Arc::new(fake);
    let store = held_store(&ports);

    assert_eq!(
        store.check_health(),
        HealthOutcome::RestartFailed("did not serve HTTP".to_string())
    );
}

#[test]
fn a_restart_whose_stop_timed_out_fails_and_never_starts_a_second_store() {
    // The old store may still hold the port and answer: starting now would
    // report a restart that did not happen.
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    fake.stop_in_time = false;
    let ports = Arc::new(fake);
    let store = held_store(&ports);
    let starts = ports.count(Call::Start);

    let HealthOutcome::RestartFailed(reason) = store.check_health() else {
        panic!("a stop that timed out must fail the restart");
    };
    assert!(reason.contains("may still be running"), "{reason}");
    assert_eq!(ports.count(Call::Start), starts);
}

#[test]
fn a_launch_that_publishes_holds_the_publish_lock_first() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let store = store(&ports, &Arc::new(FakeHashes::new(None)));
    store.bring_up().unwrap();

    let calls = ports.calls();
    let lock = calls.iter().position(|c| *c == Call::PublishLock).unwrap();
    let publish = calls.iter().position(|c| *c == Call::Publish).unwrap();
    assert!(lock < publish, "lock before publish: {calls:?}");
}

#[test]
fn a_publish_lock_that_cannot_be_taken_aborts_without_publishing() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.lock = Err("another launch has held the publish lock for 300s".to_string());
    let ports = Arc::new(fake);
    let hashes = Arc::new(FakeHashes::new(None));
    let result = store(&ports, &hashes).bring_up();

    let Err(StartupAbort::ModulePublishFailed { reason }) = result else {
        panic!("a lock that cannot be taken must abort: {result:?}");
    };
    assert!(reason.contains("held the publish lock"), "{reason}");
    assert_eq!(ports.count(Call::Publish), 0);
    assert!(hashes.writes().is_empty());
    assert_eq!(stops(&ports), 0, "an adopted store is left running");
}

// startup.allium: StopTheManagedStoreWhenStartupAborts — an abort before this
// launch published anything stops only a store it started.
#[test]
fn a_publish_lock_that_cannot_be_taken_stops_only_a_store_this_launch_started() {
    let mut fake = FakePorts::new(ManagedAddressState::NothingListening);
    fake.lock = Err("another launch has held the publish lock for 300s".to_string());
    let ports = Arc::new(fake);
    let result = store(&ports, &Arc::new(FakeHashes::new(None))).bring_up();

    assert!(matches!(
        result,
        Err(StartupAbort::ModulePublishFailed { .. })
    ));
    assert_eq!(ports.count(Call::Stop), 0);
    assert_eq!(ports.count(Call::StopSpawned), 1);
}

#[test]
fn an_adopted_store_let_go_by_an_early_abort_survives_every_later_exit() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.lock = Err("another launch has held the publish lock for 300s".to_string());
    let ports = Arc::new(fake);
    let managed = store(&ports, &Arc::new(FakeHashes::new(None)));
    let abort = managed.bring_up().unwrap_err();

    assert!(!managed.held_by_this_board());
    managed.abort_startup(abort);
    assert!(managed.stop_on_exit());
    assert_eq!(stops(&ports), 0);
}

fn exit_while_waiting_for_the_lock(state: ManagedAddressState) -> Arc<FakePorts> {
    let ports = Arc::new(FakePorts::new(state));
    let managed = Arc::new(store(&ports, &Arc::new(FakeHashes::new(None))));
    ports
        .exit_during_lock
        .set(Arc::downgrade(&managed))
        .unwrap();
    let _ = managed.bring_up();
    ports
}

#[test]
fn an_exit_while_waiting_for_the_publish_lock_leaves_an_adopted_store() {
    let ports = exit_while_waiting_for_the_lock(ManagedAddressState::StoreAnswering);
    assert_eq!(stops(&ports), 0);
}

#[test]
fn an_exit_while_waiting_for_the_publish_lock_stops_a_store_this_launch_started() {
    let ports = exit_while_waiting_for_the_lock(ManagedAddressState::NothingListening);
    assert_eq!(stops(&ports), 1);
}

#[test]
fn a_publish_lock_held_elsewhere_is_reported_while_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("publish.lock");
    let _held = crate::spacetime::managed_store::PublishLock::acquire(
        &path,
        Duration::from_secs(1),
        |_| panic!("a free lock is taken without waiting"),
    )
    .unwrap();

    let mut notices = Vec::new();
    let result = crate::spacetime::managed_store::PublishLock::acquire(
        &path,
        Duration::from_millis(50),
        |waited| notices.push(waited),
    );

    assert!(result.is_err());
    assert_eq!(notices.first(), Some(&Duration::ZERO), "{notices:?}");
}

#[test]
fn a_module_another_launch_published_while_this_one_waited_is_not_published_again() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(None));
    // Unrecorded when first read; recorded by the launch that held the lock
    // by the time this one reads it again.
    hashes
        .reads
        .lock()
        .unwrap()
        .extend([Ok(None), Ok(Some(EMBEDDED.to_string()))]);
    assert_eq!(store(&ports, &hashes).bring_up(), Ok(ready()));

    assert_eq!(ports.count(Call::PublishLock), 1);
    assert_eq!(ports.count(Call::Publish), 0);
    assert_eq!(ports.count(Call::Claim), 1);
    assert!(hashes.writes().is_empty());
}

#[test]
fn an_unreadable_hash_record_aborts_without_publishing_and_leaves_an_adopted_store() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::StoreAnswering));
    let hashes = Arc::new(FakeHashes::new(None));
    hashes.reads.lock().unwrap().push_back(Err(
        "could not read managed-module.sha256: permission denied".into(),
    ));
    let result = store(&ports, &hashes).bring_up();

    let Err(StartupAbort::ModulePublishFailed { reason }) = result else {
        panic!("an unreadable record must abort: {result:?}");
    };
    assert!(reason.contains("permission denied"), "{reason}");
    assert_eq!(ports.count(Call::Publish), 0);
    assert_eq!(stops(&ports), 0, "an adopted store is left running");
}

#[test]
fn an_unreadable_hash_record_stops_only_a_store_this_launch_started() {
    let ports = Arc::new(FakePorts::new(ManagedAddressState::NothingListening));
    let hashes = Arc::new(FakeHashes::new(None));
    hashes.reads.lock().unwrap().push_back(Err(
        "could not read managed-module.sha256: permission denied".into(),
    ));
    let result = store(&ports, &hashes).bring_up();

    assert!(matches!(
        result,
        Err(StartupAbort::ModulePublishFailed { .. })
    ));
    assert_eq!(ports.count(Call::Stop), 0);
    assert_eq!(ports.count(Call::StopSpawned), 1);
}

#[test]
fn a_store_this_board_does_not_hold_is_never_checked() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    let ports = Arc::new(fake);
    // No bring_up: nothing is held.
    let store = store(&ports, &Arc::new(FakeHashes::new(Some(EMBEDDED))));

    assert_eq!(store.check_health(), HealthOutcome::Healthy);
    assert_eq!(ports.count(Call::FailedToSave), 0);
    assert_eq!(ports.count(Call::Stop), 0);
}

#[test]
fn a_store_stopped_at_exit_is_never_restarted_by_a_late_health_check() {
    // The health watcher can outlive the exit's stop: a check that ran after
    // it would start a store nobody holds any more.
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    let ports = Arc::new(fake);
    let store = held_store(&ports);
    assert!(store.stop_on_exit());
    let starts = ports.count(Call::Start);
    let stops = ports.count(Call::Stop);

    assert_eq!(store.check_health(), HealthOutcome::Healthy);
    assert_eq!(ports.count(Call::Start), starts);
    assert_eq!(ports.count(Call::Stop), stops);
}

#[test]
fn a_restarted_store_is_still_stopped_when_the_board_exits() {
    let mut fake = FakePorts::new(ManagedAddressState::StoreAnswering);
    fake.failed_to_save = true;
    let ports = Arc::new(fake);
    let store = held_store(&ports);
    store.check_health();
    let stops = ports.count(Call::Stop);

    assert!(store.stop_on_exit());
    assert_eq!(ports.count(Call::Stop), stops + 1);
}

#[test]
fn the_health_interval_matches_the_spec_default() {
    assert_eq!(
        crate::spacetime::managed_store::MANAGED_STORE_HEALTH_INTERVAL,
        Duration::from_secs(10)
    );
}

// ---------------------------------------------------------------------------
// SpacetimeCliPublisher::claim_store_owner — a store published before the
// module recorded its publisher (`spacetime-seed.allium: Operator`)
// ---------------------------------------------------------------------------

fn claim_with(response: anyhow::Result<std::process::Output>) -> (Result<(), String>, Vec<String>) {
    let runner = Arc::new(MockProcessRunner::new(vec![response]).with_queued_window_lookup());
    let outcome = SpacetimeCliPublisher::new(runner.clone(), "/data/dispatch_module.wasm")
        .claim_store_owner();
    let calls = runner.recorded_calls();
    assert_eq!(calls.len(), 1, "one call, one shell-out: {calls:?}");
    assert_eq!(calls[0].0, "spacetime");
    (outcome, calls[0].1.clone())
}

#[test]
fn claiming_calls_the_reducer_on_the_managed_database_as_the_cli_login() {
    let (outcome, argv) = claim_with(MockProcessRunner::ok());
    assert_eq!(outcome, Ok(()));
    assert!(argv.contains(&"call".to_string()), "{argv:?}");
    let server = argv
        .iter()
        .position(|a| a == "-s")
        .expect("names the server");
    assert!(argv[server + 1].contains(MANAGED_STORE_ADDRESS), "{argv:?}");
    let db = argv
        .iter()
        .position(|a| a == MANAGED_DATABASE_NAME)
        .expect("names the database");
    assert_eq!(argv[db + 1], "claim_store_owner", "{argv:?}");
}

#[test]
fn claiming_is_bounded_and_a_timeout_is_an_error_not_a_hang() {
    let runner = Arc::new(MockProcessRunner::new(vec![MockProcessRunner::ok()]));
    SpacetimeCliPublisher::new(runner.clone(), "/data/dispatch_module.wasm")
        .claim_store_owner()
        .unwrap();
    let timeouts = runner.recorded_timeouts();
    assert_eq!(timeouts.len(), 1);
    assert!(
        timeouts[0].is_some(),
        "claim_store_owner must have a deadline"
    );
}

#[test]
fn a_store_that_already_has_a_publisher_counts_as_claimed() {
    let (outcome, _) = claim_with(MockProcessRunner::fail(
        "Error: this store already has a recorded publisher",
    ));
    assert_eq!(outcome, Ok(()));
}

#[test]
fn any_other_claim_error_is_reported() {
    let (outcome, _) = claim_with(MockProcessRunner::fail("error: connection refused"));
    let err = outcome.expect_err("a failed claim is reported");
    assert!(err.contains("connection refused"), "{err}");
}
