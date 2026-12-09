//! Holds an idle-sleep request on AC power while seats work and the setting is on.

use gpui::App;
use std::{io, time::Duration};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Power::{
            GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest,
            PowerRequestSystemRequired, PowerSetRequest, SYSTEM_POWER_STATUS,
        },
        Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
    },
};

use crate::{shell::RuntimeHostGlobal, voice_preferences::VoicePreferences};

const POLL: Duration = Duration::from_secs(5);

struct IdleSleepRequest(HANDLE);

impl IdleSleepRequest {
    fn acquire() -> io::Result<Self> {
        let mut reason: Vec<u16> = "Hull seats are working"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason.as_mut_ptr(),
            },
        };
        // SAFETY: the context and its NUL-terminated string live through the call.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the request handle is live and owned by this function.
        if unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) } == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: even an inactive power request owns its handle.
            unsafe { CloseHandle(handle) };
            return Err(error);
        }
        Ok(Self(handle))
    }
}

impl Drop for IdleSleepRequest {
    fn drop(&mut self) {
        // SAFETY: the guard owns one active request and closes its handle exactly once.
        let cleared = unsafe { PowerClearRequest(self.0, PowerRequestSystemRequired) };
        if cleared != 0 {
            tracing::debug!("Windows idle-sleep request cleared");
        } else {
            tracing::debug!(kind = ?io::Error::last_os_error().kind(), "Windows idle-sleep request clear failed");
        }
        // SAFETY: this guard closes its own open handle, even if clearing the request failed.
        unsafe { CloseHandle(self.0) };
    }
}

fn on_external_power() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: status is initialized and available for the Win32 write.
    let read = unsafe { GetSystemPowerStatus(&mut status) };
    read != 0 && status.ACLineStatus == 1
}

pub(crate) fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut active = None;
        loop {
            let wanted = cx.update(|cx| {
                cx.try_global::<VoicePreferences>()
                    .is_some_and(|preferences| preferences.keep_awake)
                    && cx.try_global::<RuntimeHostGlobal>()
                        .is_some_and(|host| host.0.data().runtime.has_active_runs())
            });
            if wanted && on_external_power() {
                if active.is_none() {
                    match IdleSleepRequest::acquire() {
                        Ok(request) => {
                            tracing::debug!("Windows idle-sleep request acquired");
                            active = Some(request);
                        }
                        Err(error) => tracing::debug!(kind = ?error.kind(), "Windows idle-sleep request failed"),
                    }
                }
            } else {
                active = None;
            }
            cx.background_executor().timer(POLL).await;
        }
    })
    .detach();
}
