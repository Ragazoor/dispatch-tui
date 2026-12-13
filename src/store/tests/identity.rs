//! The identity a shared store issued, kept by this install's [`Store`]: it
//! persists across restarts, is written once with its credential, and its
//! credential refreshes.
//!
//! `docs/specs/host.allium`: AdoptUserIdentity. The verdict on an offered
//! identity is tested beside `settle_identity`, in `sync`'s own tests.

use crate::store::{HostStore, IdentityCredentialStore, Store};

#[tokio::test]
async fn a_fresh_install_has_no_user_identity() {
    let db = Store::open_in_memory().unwrap();

    assert_eq!(db.user_identity().await.unwrap(), None);
    assert_eq!(db.user_identity_token().await.unwrap(), None);
}

/// Test 1 of the phase plan: minted on first connect, and still there after a
/// restart.
///
/// "Restart" is a second `Store` handle over the same host file, which is
/// what a restart actually is from this code's point of view. A handle with a
/// private directory would prove nothing here — it is the persistence that is
/// under test.
#[tokio::test]
async fn a_user_identity_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    crate::host_file::resolve_for_launch(dir.path()).unwrap();

    {
        let db = Store::in_memory_with_host_file(dir.path());
        db.adopt_user_identity_with_credential("user-a", "token-a")
            .await
            .unwrap();
        assert_eq!(db.user_identity().await.unwrap().as_deref(), Some("user-a"));
    }

    let restarted = Store::in_memory_with_host_file(dir.path());
    assert_eq!(
        restarted.user_identity().await.unwrap().as_deref(),
        Some("user-a")
    );
    assert_eq!(
        restarted.user_identity_token().await.unwrap().as_deref(),
        Some("token-a"),
        "the credential must survive too — without it the next connection is issued a new identity"
    );
}

/// `core.allium: LocalOwnerIsWrittenOnce`, at the level below the one that
/// refuses a conflict.
///
/// The store layer must not quietly do what `settle_identity` refuses. If it
/// did, a caller that forgot to consult the verdict would silently adopt, or
/// pair one person with another's credential (`host.allium:
/// AdoptUserIdentity`).
#[tokio::test]
async fn adopting_a_second_identity_is_refused_and_writes_nothing() {
    let db = Store::open_in_memory().unwrap();
    db.adopt_user_identity_with_credential("user-a", "token-a")
        .await
        .unwrap();

    let second = db
        .adopt_user_identity_with_credential("user-b", "token-b")
        .await;

    assert!(second.is_err(), "a different identity must be refused");
    assert_eq!(
        db.user_identity().await.unwrap().as_deref(),
        Some("user-a"),
        "the stored identity is written once and never again"
    );
    assert_eq!(
        db.user_identity_token().await.unwrap().as_deref(),
        Some("token-a"),
        "the stored owner keeps its own credential"
    );
}

/// Refreshing the proof of the SAME identity is ordinary, and must work.
#[tokio::test]
async fn the_credential_is_refreshed_for_the_same_identity() {
    let db = Store::open_in_memory().unwrap();
    db.adopt_user_identity_with_credential("user-a", "token-a")
        .await
        .unwrap();

    db.adopt_user_identity_with_credential("user-a", "token-a2")
        .await
        .unwrap();

    assert_eq!(db.user_identity().await.unwrap().as_deref(), Some("user-a"));
    assert_eq!(
        db.user_identity_token().await.unwrap().as_deref(),
        Some("token-a2")
    );
}

/// Neither half of the identity may be blank.
///
/// An empty credential is refused because an identity this install cannot prove
/// again survives until the next connection and then presents as a conflict —
/// worse than not storing it at all. An empty identity is refused because it is
/// not an identity.
#[tokio::test]
async fn a_blank_identity_or_credential_is_refused() {
    let db = Store::open_in_memory().unwrap();

    for (identity, credential) in [
        ("user-a", ""),
        ("user-a", "   "),
        ("", "token-a"),
        ("   ", "token-a"),
    ] {
        assert!(
            db.adopt_user_identity_with_credential(identity, credential)
                .await
                .is_err(),
            "({identity:?}, {credential:?}) must be refused"
        );
    }
    assert_eq!(db.user_identity().await.unwrap(), None);
    assert_eq!(db.user_identity_token().await.unwrap(), None);
}
