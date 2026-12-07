use std::borrow::Cow;

use gpui::{AssetSource, SharedString};
use hull_desktop_shell::ShellAssets;

pub(crate) const ANTHROPIC_MARK_COLOR: u32 = 0xd97757;

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with("seat/") {
            return Ok(hull_core::SEAT_ICON_NAMES
                .iter()
                .position(|name| path == format!("seat/{name}.svg"))
                .and_then(|index| crate::seat_symbol::SEAT_SYMBOL_SVGS.get(index))
                .map(|bytes| Cow::Borrowed(*bytes)));
        }
        ShellAssets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        ShellAssets.list(path)
    }
}
