use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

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
        Target
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let asset = match path {
            "icons/list-todo.svg" => include_bytes!("../assets/icons/list-todo.svg").as_slice(),
            "status/failed.svg" => include_bytes!("../assets/status/failed.svg").as_slice(),
            "status/idle.svg" => include_bytes!("../assets/status/idle.svg").as_slice(),
            "status/running.svg" => include_bytes!("../assets/status/running.svg").as_slice(),
            "status/stale.svg" => include_bytes!("../assets/status/stale.svg").as_slice(),
            "status/waiting.svg" => include_bytes!("../assets/status/waiting.svg").as_slice(),
            "status/you.svg" => include_bytes!("../assets/status/you.svg").as_slice(),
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
                return Ok(crate::seat_symbol::SEAT_SYMBOLS
                    .iter()
                    .find(|(name, _)| path == format!("seat/{name}.svg"))
                    .map(|(_, bytes)| Cow::Borrowed(*bytes)));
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
            icons.push(SharedString::from("list-todo.svg"));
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
    fn welcome_prompt_icons_are_available_to_the_application() {
        for icon in [IconName::ListChecks, IconName::Files, IconName::Target] {
            let path = icon.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "missing {path}");
        }
    }

    #[test]
    fn failed_tool_status_icon_is_available_to_the_asset_source() {
        let path = gpui_kit::assets::IconName::X.path();
        let icon = AppAssets
            .load(&path)
            .unwrap()
            .expect("failed tool status icon");
        assert!(!icon.is_empty());
    }

    #[test]
    fn work_plan_trigger_icon_is_available_to_the_asset_source() {
        let icon = AppAssets
            .load("icons/list-todo.svg")
            .unwrap()
            .expect("work plan icon");
        assert!(!icon.is_empty());
    }

    #[test]
    fn pending_work_plan_circle_is_available_to_the_asset_source() {
        let path = gpui_kit::assets::IconName::Circle.path();
        let icon = AppAssets.load(&path).unwrap().expect("pending status icon");
        assert!(!icon.is_empty());
    }
}
