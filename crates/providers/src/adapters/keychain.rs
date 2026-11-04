#[cfg(target_os = "macos")]
/// Security.framework's `errSecInteractionNotAllowed` status code.
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

pub(crate) fn is_keyring_keychain_access_denied(error: &keyring_core::error::Error) -> bool {
    match error {
        keyring_core::error::Error::NoStorageAccess(_) => true,
        keyring_core::error::Error::PlatformFailure(source) => {
            #[cfg(target_os = "macos")]
            {
                source
                    .downcast_ref::<security_framework::base::Error>()
                    .is_some_and(|error| error.code() == ERR_SEC_INTERACTION_NOT_ALLOWED)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = source;
                false
            }
        }
        _ => false,
    }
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
}
