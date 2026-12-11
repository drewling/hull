use gpui::App;

/// Quick Entry's global shortcut currently needs the macOS service.
#[derive(Default)]
pub(crate) struct HotkeyStatus {
    pub(crate) error: Option<String>,
}

impl gpui::Global for HotkeyStatus {}

pub(crate) fn sync_hotkey(cx: &mut App) {
    cx.set_global(HotkeyStatus {
        error: Some("Quick Entry's global shortcut is not available on Windows yet.".into()),
    });
}

pub(crate) fn suspend_hotkey(_cx: &mut App) {}
