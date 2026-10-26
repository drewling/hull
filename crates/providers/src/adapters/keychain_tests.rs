use super::KeychainCredentialStore;
use crate::{
    CredentialRef,
    adapters::{CredentialSource, Secret},
};
use keyring_core::{api::CredentialStore, mock};
use std::sync::Arc;

#[test]
fn credential_store_error_retains_source_without_exposing_it_in_safe_diagnostics() {
    let marker = "private keychain detail";
    let error = super::CredentialStoreError::with_source(std::io::Error::other(marker));

    assert_eq!(
        error.to_string(),
        "provider credential operation failed (key_REDACTED)"
    );
    assert!(!format!("{error:?}").contains(marker));
    assert_eq!(
        std::error::Error::source(&error)
            .expect("original source")
            .to_string(),
        marker
    );
}

fn memory_store() -> KeychainCredentialStore {
    let backend: Arc<CredentialStore> =
        mock::Store::new().expect("create in-memory credential store");
    KeychainCredentialStore::with_store(backend)
}

#[test]
fn api_key_entry_can_be_saved_resolved_and_removed() {
    let store = memory_store();
    let reference = CredentialRef::from("openai-primary");

    store
        .save_api_key(&reference, &Secret::new("sk-hull-test"))
        .expect("save API key");
    let resolved = store.resolve(&reference).expect("resolve saved API key");
    assert_eq!(resolved.expose(), "sk-hull-test");

    store.remove_api_key(&reference).expect("remove API key");
    assert!(store.resolve(&reference).is_err());
}

#[test]
fn blank_api_key_is_rejected_without_replacing_a_saved_key() {
    let store = memory_store();
    let reference = CredentialRef::from("anthropic-primary");
    store
        .save_api_key(&reference, &Secret::new("sk-hull-existing"))
        .expect("save initial API key");

    let error = store
        .save_api_key(&reference, &Secret::new(" \t "))
        .expect_err("blank API key must be rejected");

    assert_eq!(
        error.to_string(),
        "provider credential operation failed (key_REDACTED)"
    );
    assert!(!error.to_string().contains("sk-hull"));
    assert_eq!(
        store
            .resolve(&reference)
            .expect("existing key remains")
            .expose(),
        "sk-hull-existing"
    );
}

#[test]
fn removal_is_idempotent_for_an_unset_credential() {
    let store = memory_store();
    let reference = CredentialRef::from("not-configured");

    store
        .remove_api_key(&reference)
        .expect("remove missing key");
    assert!(store.resolve(&reference).is_err());
}
