//! StoreIdentityPin (startup.allium, task #28710): which store database this
//! install's boards last used, and the check that stops a launch reaching a
//! different one (`ConnectWhenTheStoreIsTheOneThisInstallUses`,
//! `AbortWhenTheStoreIsNotTheOneThisInstallUses`, `PinTheStoreOnceItAnswers`).
//!
//! The comparison is on the database's own identity, which SpacetimeDB gives
//! it when it is first published, not on the address: two stores over two
//! data directories can take turns on one address.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::StartupAbort;

/// The pin's file name, in the same folder as the database file.
pub const STORE_PIN_FILE: &str = "store-identity";

/// How long asking the store for its database identity may take.
pub const STORE_IDENTITY_TIMEOUT: Duration = Duration::from_secs(2);

fn store_pin_path(data_dir: &Path) -> PathBuf {
    super::beside_data_dir(data_dir, STORE_PIN_FILE)
}

/// One spelling for an identity: lowercase hex with no `0x`, so a pin
/// written from one source compares equal to a reply from another.
fn normalize_identity(identity: &str) -> Option<String> {
    let trimmed = identity.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    (!hex.is_empty()).then(|| hex.to_ascii_lowercase())
}

/// The identity the last board on `data_dir` pinned, else `None`. Blank is
/// `None`. `StoreIdentityPin.pinned_store_identity` and
/// `store_pin_readable`.
pub fn pinned_store_identity(data_dir: &Path) -> Result<Option<String>, StartupAbort> {
    let path = store_pin_path(data_dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(normalize_identity(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StartupAbort::StorePinUnreadable {
            path: path.display().to_string(),
            reason: e.to_string(),
        }),
    }
}

/// Pin `identity` beside `data_dir`, replacing whatever was there. True when
/// the pin was kept. `StoreIdentityPin.pin_store_identity`.
pub fn pin_store_identity(data_dir: &Path, identity: &str) -> bool {
    let Some(identity) = normalize_identity(identity) else {
        return false;
    };
    match crate::atomic_write::write_bytes(
        &store_pin_path(data_dir),
        crate::atomic_write::Mode::KeepOr { default: 0o644 },
        format!("{identity}\n").as_bytes(),
    ) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("could not pin the store database identity in the data directory: {e}");
            false
        }
    }
}

/// The database identity in the store's reply to `GET /v1/database/<name>`.
pub fn parse_database_identity(body: &str) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a parser: an input that does not parse answers None, which is this function's result"
    )]
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let identity = value
        .get("database_identity")?
        .get("__identity__")?
        .as_str()?;
    normalize_identity(identity)
}

/// Ask the store at `server` for the identity of `database`: over plain HTTP
/// for `http://`, over TLS for `https://`. `None` when it cannot be asked:
/// nothing listening, no such database, a certificate the board does not
/// trust, or a reply without an identity. Blocking; bounded by `timeout` for
/// the whole exchange. `StoreIdentityPin.store_database_identity`.
pub fn fetch_store_database_identity(
    server: &str,
    database: &str,
    timeout: Duration,
) -> Option<String> {
    let server = server.trim().trim_end_matches('/');
    if !server.starts_with("http://") && !server.starts_with("https://") {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();
    #[expect(
        clippy::disallowed_methods,
        reason = "a probe: an unreachable store answers None"
    )]
    let mut reply = agent
        .get(format!("{server}/v1/database/{database}"))
        .call()
        .ok()?;
    if reply.status() != 200 {
        return None;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "a probe: an unreadable body answers None"
    )]
    let body = reply.body_mut().read_to_string().ok()?;
    parse_database_identity(&body)
}

/// `ConnectWhenTheStoreIsTheOneThisInstallUses` and
/// `AbortWhenTheStoreIsNotTheOneThisInstallUses`: `Ok` means connect.
pub fn check_store_pin(
    found: Option<&str>,
    pinned: Option<&str>,
    accepted: bool,
    address: &str,
) -> Result<(), StartupAbort> {
    let (Some(found), Some(pinned)) = (
        found.and_then(normalize_identity),
        pinned.and_then(normalize_identity),
    ) else {
        return Ok(());
    };
    if found == pinned || accepted {
        return Ok(());
    }
    Err(StartupAbort::StoreSwitched {
        address: address.to_string(),
        pinned,
        found,
    })
}
