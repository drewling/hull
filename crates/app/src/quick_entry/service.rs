use std::{
    ffi::{CStr, c_char, c_void},
    os::unix::ffi::OsStrExt as _,
    path::PathBuf,
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::QuickEntryRequest;

type Callback =
    extern "C" fn(*mut c_void, *const c_char, *const c_char, *const *const c_char, usize);

unsafe extern "C" {
    fn hull_quick_entry_register(context: *mut c_void, callback: Callback);
    fn hull_quick_entry_return();
    fn hull_quick_entry_key_code(key: *const c_char, command: bool) -> i32;
    fn hull_quick_entry_hotkey(key_code: u32, modifiers: u32) -> i32;
    fn hull_quick_entry_hotkey_clear();
}

/// The virtual key code macOS gives a recorded key on the current keyboard layout, if it has one.
pub(super) fn key_code(key: &str, command: bool) -> Option<u32> {
    let key = std::ffi::CString::new(key).ok()?;
    // SAFETY: `key` is NUL-terminated and outlives the call, which only reads it.
    u32::try_from(unsafe { hull_quick_entry_key_code(key.as_ptr(), command) }).ok()
}

/// Registers the global shortcut with macOS, replacing any earlier one. The error is the OSStatus.
pub(super) fn register_hotkey(key_code: u32, modifiers: u32) -> Result<(), i32> {
    // SAFETY: plain values; the registration only touches the main thread's Carbon event target.
    match unsafe { hull_quick_entry_hotkey(key_code, modifiers) } {
        0 => Ok(()),
        status => Err(status),
    }
}

pub(super) fn clear_hotkey() {
    // SAFETY: unregisters the shortcut if one is held.
    unsafe { hull_quick_entry_hotkey_clear() };
}

/// Hands focus back to the app the last request came from.
pub(super) fn return_to_source() {
    // SAFETY: called on the main thread after `register`.
    unsafe { hull_quick_entry_return() };
}

/// Registers the Services menu provider; each "Send to Hull" arrives on the returned channel.
pub(super) fn register() -> UnboundedReceiver<QuickEntryRequest> {
    let (sender, receiver) = unbounded_channel();
    // The provider lives as long as the app, so its sender is never freed.
    let context = Box::into_raw(Box::new(sender)).cast::<c_void>();
    // SAFETY: called once on the main thread after NSApp exists; the context outlives the provider.
    unsafe { hull_quick_entry_register(context, receive) };
    receiver
}

extern "C" fn receive(
    context: *mut c_void,
    source_app: *const c_char,
    text: *const c_char,
    paths: *const *const c_char,
    path_count: usize,
) {
    // SAFETY: AppKit calls the provider on the main thread with the context `register` leaked,
    // NUL-terminated strings valid for this call, and `path_count` entries in `paths`.
    let request = unsafe {
        let string = |value: *const c_char| {
            (!value.is_null()).then(|| CStr::from_ptr(value).to_string_lossy().into_owned())
        };
        let paths = if paths.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(paths, path_count)
        };
        QuickEntryRequest {
            source_app: string(source_app),
            text: string(text),
            paths: paths
                .iter()
                .map(|path| {
                    PathBuf::from(std::ffi::OsStr::from_bytes(
                        CStr::from_ptr(*path).to_bytes(),
                    ))
                })
                .collect(),
        }
    };
    // SAFETY: see above; the sender is only read.
    let sender = unsafe { &*context.cast::<UnboundedSender<QuickEntryRequest>>() };
    if sender.send(request).is_err() {
        tracing::warn!("quick entry request arrived after the app stopped listening");
    }
}
