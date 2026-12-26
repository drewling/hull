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
        CornerUpRight,
        SkipForward,
        Box,
        Server,
        Eraser,
        Trash,
        ArrowUpRight,
        ScrollText,
        Webhook,
        LayoutGrid,
        FileOutput,
        FileInput,
        SlidersHorizontal
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let asset = match path {
            // One optically sized close mark for the kit's buttons, dialogs and toasts.
            "icons/close.svg" | "icons/x.svg" => {
                include_bytes!("../assets/icons/close.svg").as_slice()
            }
            "icons/hull-mark.svg" => {
                include_bytes!("../../../assets/icon/Hull.icon/Assets/icon.svg").as_slice()
            }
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
            "search/exa.svg" => include_bytes!("../assets/search/exa.svg").as_slice(),
            "search/firecrawl.svg" => include_bytes!("../assets/search/firecrawl.svg").as_slice(),
            "search/parallel.svg" => include_bytes!("../assets/search/parallel.svg").as_slice(),
            "search/tavily.svg" => include_bytes!("../assets/search/tavily.svg").as_slice(),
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
            icons.extend(["hull-mark.svg", "recording-stop.svg"].map(SharedString::from));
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
