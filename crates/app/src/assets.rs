use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub(crate) const ANTHROPIC_MARK_COLOR: u32 = 0xd97757;

gpui_kit::assets::icon_assets!(
    HullIcons,
    [
        MessageCircle,
        Plug,
        Brain,
        Keyboard,
        Sparkles,
        Circle,
        X,
        Bird,
        ListChecks,
        Files,
        Target,
        CalendarClock,
        Timer,
        CircleMinus,
        CircleCheck,
        CircleX,
        LoaderCircle,
        Settings2,
        CornerDownLeft,
        Box,
        Server
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let asset = match path {
            "icons/list-todo.svg" => include_bytes!("../assets/icons/list-todo.svg").as_slice(),
            "icons/recording-stop.svg" => {
                include_bytes!("../assets/icons/recording-stop.svg").as_slice()
            }
            "status/failed.svg" => include_bytes!("../assets/status/failed.svg").as_slice(),
            "status/idle.svg" => include_bytes!("../assets/status/idle.svg").as_slice(),
            "status/running.svg" => include_bytes!("../assets/status/running.svg").as_slice(),
            "status/stale.svg" => include_bytes!("../assets/status/stale.svg").as_slice(),
            "status/waiting.svg" => include_bytes!("../assets/status/waiting.svg").as_slice(),
            "status/you.svg" => include_bytes!("../assets/status/you.svg").as_slice(),
            "provider/openrouter.svg" => {
                include_bytes!("../assets/provider/openrouter.svg").as_slice()
            }
            "provider/anthropic.svg" => {
                include_bytes!("../assets/provider/anthropic.svg").as_slice()
            }
            "provider/openai-dark.svg" => {
                include_bytes!("../assets/provider/openai-dark.svg").as_slice()
            }
            "provider/openai-light.svg" => {
                include_bytes!("../assets/provider/openai-light.svg").as_slice()
            }
            path if path.starts_with("seat/") => {
                return Ok(hull_core::SEAT_ICON_NAMES
                    .iter()
                    .position(|name| path == format!("seat/{name}.svg"))
                    .and_then(|index| crate::seat_symbol::SEAT_SYMBOL_SVGS.get(index))
                    .map(|bytes| Cow::Borrowed(*bytes)));
            }
            // gpui-component widgets ask for their Lucide icons under
            // `icons/`. Serve the kit's default set so Inbox and chevrons draw.
            path if path.starts_with("icons/") => {
                if let Some(asset) = HullIcons.load(path)? {
                    return Ok(Some(asset));
                }
                return gpui_kit::assets::Assets.load(path);
            }
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(asset)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        if path == "icons" {
            let mut icons = gpui_kit::assets::Assets.list(path)?;
            icons.extend(HullIcons.list(path)?);
            icons.extend(["list-todo.svg", "recording-stop.svg"].map(SharedString::from));
            Ok(icons)
        } else if path == "status" {
            Ok([
                "failed.svg",
                "idle.svg",
                "running.svg",
                "stale.svg",
                "waiting.svg",
                "you.svg",
            ]
            .into_iter()
            .map(SharedString::from)
            .collect())
        } else if path.starts_with("icons") {
            let mut icons = gpui_kit::assets::Assets.list(path)?;
            icons.extend(HullIcons.list(path)?);
            Ok(icons)
        } else {
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn toolkit_icons_used_by_views_resolve_through_app_assets() {
        for icon in [
            IconName::CalendarClock,
            IconName::Timer,
            IconName::CircleMinus,
            IconName::CircleCheck,
            IconName::CircleX,
            IconName::LoaderCircle,
            IconName::Settings2,
            IconName::Box,
            IconName::ListChecks,
            IconName::Files,
            IconName::Target,
            IconName::X,
            IconName::Circle,
        ] {
            let path = icon.path();
            assert!(
                AppAssets
                    .load(&path)
                    .unwrap()
                    .is_some_and(|bytes| !bytes.is_empty()),
                "missing {path}"
            );
        }
    }

    #[test]
    fn seat_icon_names_resolve_to_the_matching_assets() {
        for (name, expected) in [
            (
                "terminal",
                include_bytes!("../assets/seat/terminal.svg").as_slice(),
            ),
            (
                "palette",
                include_bytes!("../assets/seat/palette.svg").as_slice(),
            ),
        ] {
            let icon = AppAssets
                .load(&format!("seat/{name}.svg"))
                .unwrap()
                .unwrap();
            assert_eq!(icon.as_ref(), expected);
        }
    }
}
