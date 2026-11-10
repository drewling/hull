//! Scoped macOS Keychain policy for commands that must not display UI.

use super::CliError;

#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::SecKeychain;

#[cfg(target_os = "macos")]
use security_framework_sys::{base::errSecSuccess, keychain::SecKeychainSetUserInteractionAllowed};

#[cfg(target_os = "macos")]
pub struct HeadlessKeychainGuard {
    previous_allowed: bool,
}

#[cfg(not(target_os = "macos"))]
pub struct HeadlessKeychainGuard;

/// Prevent Keychain Services from opening an unseen approval or unlock prompt.
///
/// The returned guard restores the prior interaction setting when dropped. This is intended for
/// `hull -p` and `hull run`, which cannot receive a Keychain prompt.
///
/// # Errors
/// Returns a safe error if macOS cannot read or disable Keychain interaction.
pub fn suppress_keychain_prompts() -> Result<HeadlessKeychainGuard, CliError> {
    #[cfg(target_os = "macos")]
    {
        let previous_allowed = SecKeychain::user_interaction_allowed().map_err(|_| {
            CliError("cannot check Keychain interaction policy for headless mode".into())
        })?;
        if previous_allowed {
            let status = unsafe { SecKeychainSetUserInteractionAllowed(0) };
            if status != errSecSuccess {
                return Err(CliError(
                    "cannot disable Keychain prompts for headless mode; unlock Keychain and retry"
                        .into(),
                ));
            }
        }
        Ok(HeadlessKeychainGuard { previous_allowed })
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(HeadlessKeychainGuard)
    }
}

#[cfg(target_os = "macos")]
impl Drop for HeadlessKeychainGuard {
    fn drop(&mut self) {
        if !self.previous_allowed {
            return;
        }

        let status = unsafe { SecKeychainSetUserInteractionAllowed(1) };
        if status != errSecSuccess {
            eprintln!("could not restore the prior Keychain interaction policy");
        }
    }
}
