//! Scoped macOS Keychain policy for commands that must not display UI.

use super::{CliCommand, CliError};

#[cfg(target_os = "macos")]
use std::sync::{Mutex, MutexGuard};

#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::SecKeychain;

#[cfg(target_os = "macos")]
use security_framework_sys::{base::errSecSuccess, keychain::SecKeychainSetUserInteractionAllowed};

#[cfg(target_os = "macos")]
struct KeychainPolicyState {
    holders: usize,
    previous_allowed: Option<bool>,
}

#[cfg(target_os = "macos")]
static KEYCHAIN_POLICY: Mutex<KeychainPolicyState> = Mutex::new(KeychainPolicyState {
    holders: 0,
    previous_allowed: None,
});

#[cfg(target_os = "macos")]
pub struct HeadlessKeychainGuard {
    _private: (),
}

#[cfg(not(target_os = "macos"))]
pub struct HeadlessKeychainGuard;

#[cfg(target_os = "macos")]
fn policy_state() -> MutexGuard<'static, KeychainPolicyState> {
    KEYCHAIN_POLICY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Prevent Keychain Services from opening an unseen approval or unlock prompt.
///
/// The returned guard restores the prior interaction setting when the last overlapping guard is
/// dropped. This is intended for `hull -p` and `hull run`, which cannot receive a Keychain prompt.
///
/// # Errors
/// Returns a safe error if macOS cannot read or disable Keychain interaction.
pub fn suppress_keychain_prompts() -> Result<HeadlessKeychainGuard, CliError> {
    #[cfg(target_os = "macos")]
    {
        let mut state = policy_state();
        let next_holders = state
            .holders
            .checked_add(1)
            .ok_or_else(|| CliError("too many overlapping headless Keychain guards".into()))?;
        if state.holders == 0 {
            let interaction_was_allowed =
                SecKeychain::user_interaction_allowed().map_err(|_| {
                    CliError("cannot check Keychain interaction policy for headless mode".into())
                })?;
            if interaction_was_allowed {
                let status = unsafe { SecKeychainSetUserInteractionAllowed(0) };
                if status != errSecSuccess {
                    return Err(CliError(
                        "cannot disable Keychain prompts for headless mode; unlock Keychain and retry"
                            .into(),
                    ));
                }
            }
            state.previous_allowed = Some(interaction_was_allowed);
        }
        state.holders = next_holders;
        Ok(HeadlessKeychainGuard { _private: () })
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(HeadlessKeychainGuard)
    }
}

/// Suppress Keychain prompts only for commands that cannot receive interactive UI.
///
/// # Errors
/// Returns a safe error if macOS cannot read or disable Keychain interaction.
pub fn suppress_keychain_prompts_for_command(
    command: &CliCommand,
) -> Result<Option<HeadlessKeychainGuard>, CliError> {
    if matches!(command, CliCommand::Pipe { .. } | CliCommand::Run { .. }) {
        suppress_keychain_prompts().map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
impl Drop for HeadlessKeychainGuard {
    fn drop(&mut self) {
        let mut state = policy_state();
        if state.holders == 0 {
            return;
        }

        state.holders -= 1;
        if state.holders == 0
            && let Some(previous_allowed) = state.previous_allowed.take()
        {
            let status =
                unsafe { SecKeychainSetUserInteractionAllowed(u8::from(previous_allowed)) };
            if status != errSecSuccess {
                eprintln!("could not restore the prior Keychain interaction policy");
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::suppress_keychain_prompts;
    use security_framework::os::macos::keychain::SecKeychain;

    #[test]
    fn overlapping_headless_guards_restore_the_original_keychain_policy() {
        let original = SecKeychain::user_interaction_allowed().expect("read Keychain policy");

        if original {
            let outer = suppress_keychain_prompts().expect("disable Keychain prompts");
            let inner = suppress_keychain_prompts().expect("acquire nested guard");
            assert!(!SecKeychain::user_interaction_allowed().expect("read disabled policy"));

            drop(outer);
            assert!(!SecKeychain::user_interaction_allowed().expect("read nested policy"));
            drop(inner);
            assert!(SecKeychain::user_interaction_allowed().expect("read restored policy"));

            // Simulate an interaction policy disabled by another owner before our guards start.
            // The upstream lock is held outside the guards and must remain held after they drop.
            let preexisting_lock =
                SecKeychain::disable_user_interaction().expect("disable Keychain interaction");
            let outer = suppress_keychain_prompts().expect("acquire guard under disabled policy");
            let inner = suppress_keychain_prompts().expect("acquire nested disabled guard");
            drop(outer);
            drop(inner);
            assert!(!SecKeychain::user_interaction_allowed().expect("preserved disabled policy"));
            drop(preexisting_lock);
        } else {
            let outer = suppress_keychain_prompts().expect("acquire guard under disabled policy");
            let inner = suppress_keychain_prompts().expect("acquire nested disabled guard");
            drop(outer);
            drop(inner);
            assert!(!SecKeychain::user_interaction_allowed().expect("preserved disabled policy"));
        }

        assert_eq!(
            SecKeychain::user_interaction_allowed().expect("read final policy"),
            original
        );
    }
}
