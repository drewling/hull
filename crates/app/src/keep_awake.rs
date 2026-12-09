//! Keeps a plugged-in Mac awake while seats work, when the user opts in. The display may still
//! sleep, and an explicit Sleep or a closed lid still sleeps the Mac. Hull ends the activity as
//! soon as work stops, the setting turns off or the power cord comes out.

use std::time::Duration;

use core_foundation::{base::TCFType as _, string::CFString};
use gpui::{App, AppContext as _};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

use crate::{shell::RuntimeHostGlobal, voice_preferences::VoicePreferences};

const POLL: Duration = Duration::from_secs(5);

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> core_foundation::base::CFTypeRef;
    fn IOPSGetProvidingPowerSourceType(
        snapshot: core_foundation::base::CFTypeRef,
    ) -> core_foundation::string::CFStringRef;
}

fn on_external_power() -> bool {
    // SAFETY: the snapshot is owned (Create rule) and released by `CFType`; the returned type
    // string is borrowed from it and copied before the snapshot drops.
    unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            return false;
        }
        let snapshot = core_foundation::base::CFType::wrap_under_create_rule(snapshot);
        let source = IOPSGetProvidingPowerSourceType(snapshot.as_CFTypeRef());
        !source.is_null() && CFString::wrap_under_get_rule(source).to_string() == "AC Power"
    }
}

/// Polls every few seconds so unplugging, ending work and flipping the setting all release the
/// hold through the same path.
pub(crate) fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut held = None;
        loop {
            let wanted = cx.update(|cx| {
                cx.try_global::<VoicePreferences>()
                    .is_some_and(|preferences| preferences.keep_awake)
                    && cx
                        .try_global::<RuntimeHostGlobal>()
                        .is_some_and(|host| host.0.data().runtime.has_active_runs())
            });
            let wanted = wanted && on_external_power();
            match (wanted, held.take()) {
                (true, None) => {
                    held = Some(
                        NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                            NSActivityOptions::IdleSystemSleepDisabled,
                            ns_string!("Seats are working"),
                        ),
                    );
                }
                (true, Some(activity)) => held = Some(activity),
                (false, Some(activity)) => {
                    // SAFETY: `activity` came from `beginActivityWithOptions_reason` and is ended once.
                    unsafe { NSProcessInfo::processInfo().endActivity(&activity) }
                }
                (false, None) => {}
            }
            cx.background_executor().timer(POLL).await;
        }
    })
    .detach();
}
