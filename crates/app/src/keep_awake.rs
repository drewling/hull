//! Keeps a plugged-in Mac awake while seats work, when the user opts in. The display may still
//! sleep, and an explicit Sleep or a closed lid still sleeps the Mac. Hull ends the activity as
//! soon as work stops, the setting turns off or the power cord comes out.

use std::sync::OnceLock;

use core_foundation::{
    base::TCFType as _,
    runloop::{CFRunLoop, CFRunLoopSource, CFRunLoopSourceRef, kCFRunLoopCommonModes},
    string::CFString,
};
use gpui::App;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

use crate::{shell::RuntimeHostGlobal, voice_preferences::VoicePreferences};

fn desktop_changes() -> &'static tokio::sync::watch::Sender<()> {
    static CHANGES: OnceLock<tokio::sync::watch::Sender<()>> = OnceLock::new();
    CHANGES.get_or_init(|| tokio::sync::watch::channel(()).0)
}

pub(crate) fn notify_desktop_changed() {
    desktop_changes().send_replace(());
}

pub(crate) fn subscribe_desktop_changes() -> tokio::sync::watch::Receiver<()> {
    desktop_changes().subscribe()
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> core_foundation::base::CFTypeRef;
    fn IOPSGetProvidingPowerSourceType(
        snapshot: core_foundation::base::CFTypeRef,
    ) -> core_foundation::string::CFStringRef;
    fn IOPSNotificationCreateRunLoopSource(
        callback: extern "C" fn(*mut std::ffi::c_void),
        context: *mut std::ffi::c_void,
    ) -> CFRunLoopSourceRef;
}

extern "C" fn power_changed(_: *mut std::ffi::c_void) {
    notify_desktop_changed();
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
        !source.is_null() && CFString::wrap_under_get_rule(source) == "AC Power"
    }
}

/// Observe work, preference and external power changes.
pub(crate) fn start(cx: &mut App) {
    // SAFETY: the callback does not dereference its null context; the Create rule transfers
    // ownership of the returned source to the wrapper.
    let source =
        unsafe { IOPSNotificationCreateRunLoopSource(power_changed, std::ptr::null_mut()) };
    // Keep awake still follows work and the preference without this; plugging in or unplugging
    // is then noticed at the next change.
    let source = (!source.is_null()).then(|| {
        // SAFETY: the source is non-null and owned; the system-defined common modes live forever.
        let source = unsafe { CFRunLoopSource::wrap_under_create_rule(source) };
        unsafe { CFRunLoop::get_main().add_source(&source, kCFRunLoopCommonModes) };
        source
    });
    if source.is_none() {
        tracing::error!("could not observe power source changes");
        if cx.has_global::<VoicePreferences>() {
            cx.global_mut::<VoicePreferences>().keep_awake_error =
                Some("Keep awake can’t watch the charger; it updates when work changes.".into());
        }
    }
    let mut preferences = subscribe_desktop_changes();
    cx.spawn(async move |cx| {
        let mut held = None;
        let mut changes = None;
        loop {
            if changes.is_none() {
                changes = cx.update(|cx| cx.try_global::<RuntimeHostGlobal>()
                    .map(|host| host.0.data().subscribe_changes()));
            }
            let wanted = cx.update(|cx| {
                cx.try_global::<VoicePreferences>()
                    .is_some_and(|preferences| preferences.keep_awake)
                    && cx
                        .try_global::<RuntimeHostGlobal>()
                        .is_some_and(|host| host.0.data().runtime.has_outstanding_work())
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
            tokio::select! {
                result = async {
                    match changes.as_mut() {
                        Some(changes) => changes.recv().await,
                        None => std::future::pending().await,
                    }
                } => if matches!(result, Err(tokio::sync::broadcast::error::RecvError::Closed)) { break; },
                result = preferences.changed() => if result.is_err() { break; },
            }
        }
        if let Some(activity) = held {
            // SAFETY: the activity was created above and has not yet been ended.
            unsafe { NSProcessInfo::processInfo().endActivity(&activity) }
        }
        if let Some(source) = source {
            // SAFETY: the source was registered on the main run loop above.
            unsafe { CFRunLoop::get_main().remove_source(&source, kCFRunLoopCommonModes) };
        }
    })
    .detach();
}
