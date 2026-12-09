use std::{ffi::c_void, mem::size_of};

use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DwmGetWindowAttribute, DwmSetWindowAttribute,
    },
    System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
    },
};

const TRANSPARENCY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackdropResult {
    AcrylicVerified,
    OpaqueFallback {
        reason: FallbackReason,
        clear_verified: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FallbackReason {
    PreferencesUnavailableOrDisallow,
    SetFailed,
    ReadbackFailed,
    ReadbackMismatch,
}

/// Request documented DWM Desktop Acrylic and accept it only after exact readback.
///
/// Call this on the HWND before revealing it. The caller must use GPUI's opaque renderer mode
/// whenever this returns `OpaqueFallback`, and should expose that effective mode to its UI theme.
pub(crate) fn set_checked_acrylic(hwnd: HWND) -> BackdropResult {
    if !preferences_allow_material() {
        return opaque_fallback(hwnd, FallbackReason::PreferencesUnavailableOrDisallow);
    }

    match set_and_read_exact(hwnd, DWMSBT_TRANSIENTWINDOW) {
        Ok(()) => BackdropResult::AcrylicVerified,
        Err(ExactReadbackError::Set) => opaque_fallback(hwnd, FallbackReason::SetFailed),
        Err(ExactReadbackError::Read) => opaque_fallback(hwnd, FallbackReason::ReadbackFailed),
        Err(ExactReadbackError::Mismatch) => {
            opaque_fallback(hwnd, FallbackReason::ReadbackMismatch)
        }
    }
}

/// Remove the DWM backdrop when switching an already configured HWND to the opaque path.
pub(crate) fn clear_backdrop(hwnd: HWND) -> bool {
    set_and_read_exact(hwnd, DWMSBT_NONE).is_ok()
}

fn opaque_fallback(hwnd: HWND, reason: FallbackReason) -> BackdropResult {
    BackdropResult::OpaqueFallback {
        reason,
        clear_verified: clear_backdrop(hwnd),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExactReadbackError {
    Set,
    Read,
    Mismatch,
}

fn set_and_read_exact(
    hwnd: HWND,
    expected: DWM_SYSTEMBACKDROP_TYPE,
) -> Result<(), ExactReadbackError> {
    let raw_expected = expected.0;
    let set_result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw_expected as *const i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };

    let mut observed = i32::MIN;
    let read_result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&mut observed as *mut i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };
    verify_set_read(
        expected.0,
        set_result.is_ok(),
        read_result.map(|()| observed).map_err(|_| ()),
    )
}

fn preferences_allow_material() -> bool {
    // High-contrast query errors fail closed.
    // Missing/unreadable transparency preference fails closed. The OS default may vary by
    // profile or policy; do not assume material is allowed when the preference is unknown.
    let transparency = windows_registry::CURRENT_USER
        .open(TRANSPARENCY_KEY)
        .and_then(|key| key.get_u32("EnableTransparency"))
        .ok();
    preferences_allow(high_contrast_enabled(), transparency, power_saver_flag())
}

fn preferences_allow(
    high_contrast: Option<bool>,
    transparency: Option<u32>,
    power_saver: Option<u8>,
) -> bool {
    high_contrast == Some(false) && transparency == Some(1) && power_saver == Some(0)
}

fn power_saver_flag() -> Option<u8> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: Windows writes one SYSTEM_POWER_STATUS to the supplied output pointer.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    Some(status.SystemStatusFlag)
}

fn verify_set_read(
    expected: i32,
    set_succeeded: bool,
    observed: Result<i32, ()>,
) -> Result<(), ExactReadbackError> {
    if !set_succeeded {
        return Err(ExactReadbackError::Set);
    }
    match observed {
        Err(()) => Err(ExactReadbackError::Read),
        Ok(value) if value == expected => Ok(()),
        Ok(_) => Err(ExactReadbackError::Mismatch),
    }
}

fn high_contrast_enabled() -> Option<bool> {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size_of::<HIGHCONTRASTW>() as u32,
            Some((&mut contrast as *mut HIGHCONTRASTW).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    }
    .ok()?;
    Some(contrast.dwFlags.contains(HCF_HIGHCONTRASTON))
}

#[cfg(test)]
mod tests {
    use super::{ExactReadbackError, preferences_allow, verify_set_read};

    #[test]
    fn only_exact_acrylic_readback_is_accepted() {
        assert_eq!(verify_set_read(3, true, Ok(3)), Ok(()));
        assert_eq!(
            verify_set_read(3, true, Ok(99)),
            Err(ExactReadbackError::Mismatch)
        );
        assert_eq!(
            verify_set_read(3, true, Err(())),
            Err(ExactReadbackError::Read)
        );
        assert_eq!(
            verify_set_read(3, false, Ok(3)),
            Err(ExactReadbackError::Set)
        );
    }

    #[test]
    fn disabled_or_unknown_preferences_decline_material() {
        assert!(!preferences_allow(Some(true), Some(1), Some(0)));
        assert!(!preferences_allow(None, Some(1), Some(0)));
        assert!(!preferences_allow(Some(false), None, Some(0)));
        assert!(!preferences_allow(Some(false), Some(0), Some(0)));
        assert!(!preferences_allow(Some(false), Some(1), Some(1)));
        assert!(!preferences_allow(Some(false), Some(1), None));
        assert!(preferences_allow(Some(false), Some(1), Some(0)));
    }
}
