/// Security.framework's `errSecInteractionNotAllowed` status code.
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
/// Security.framework's `errSecNoDefaultKeychain` status code.
pub(crate) const ERR_SEC_NO_DEFAULT_KEYCHAIN: i32 = -25307;

pub(crate) fn security_status(error: &keyring_core::error::Error) -> Option<i32> {
    match error {
        keyring_core::error::Error::PlatformFailure(source)
        | keyring_core::error::Error::NoStorageAccess(source) => source
            .downcast_ref::<security_framework::base::Error>()
            .map(|error| error.code()),
        _ => None,
    }
}

pub(crate) fn is_keyring_no_default_keychain(error: &keyring_core::error::Error) -> bool {
    security_status(error) == Some(ERR_SEC_NO_DEFAULT_KEYCHAIN)
}

pub(crate) fn is_keyring_keychain_access_denied(error: &keyring_core::error::Error) -> bool {
    matches!(error, keyring_core::error::Error::NoStorageAccess(_))
        || security_status(error) == Some(ERR_SEC_INTERACTION_NOT_ALLOWED)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn interaction_not_allowed_is_classified_as_keychain_access_denial() {
        let denied = keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(super::ERR_SEC_INTERACTION_NOT_ALLOWED),
        ));
        let unrelated = keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(-50),
        ));

        assert!(super::is_keyring_keychain_access_denied(&denied));
        assert!(!super::is_keyring_keychain_access_denied(&unrelated));
    }

    #[test]
    fn no_default_keychain_is_distinguished_from_access_denial_and_other_statuses() {
        let no_default = keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(super::ERR_SEC_NO_DEFAULT_KEYCHAIN),
        ));
        let access_denied = keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(super::ERR_SEC_INTERACTION_NOT_ALLOWED),
        ));
        let unrelated = keyring_core::error::Error::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(-50),
        ));

        assert!(super::is_keyring_no_default_keychain(&no_default));
        assert!(!super::is_keyring_keychain_access_denied(&no_default));
        assert!(!super::is_keyring_no_default_keychain(&access_denied));
        assert!(super::is_keyring_keychain_access_denied(&access_denied));
        assert!(!super::is_keyring_no_default_keychain(&unrelated));
        assert!(!super::is_keyring_keychain_access_denied(&unrelated));
    }
}
