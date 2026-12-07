use std::borrow::Cow;

use gpui::{
    App, AssetSource, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
    point, px, size,
};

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

pub struct ShellAssets;

impl AssetSource for ShellAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let asset = match path {
            "icons/list-todo.svg" => include_bytes!("../../app/assets/icons/list-todo.svg").as_slice(),
            "icons/recording-stop.svg" => {
                include_bytes!("../../app/assets/icons/recording-stop.svg").as_slice()
            }
            "status/failed.svg" => include_bytes!("../../app/assets/status/failed.svg").as_slice(),
            "status/idle.svg" => include_bytes!("../../app/assets/status/idle.svg").as_slice(),
            "status/running.svg" => include_bytes!("../../app/assets/status/running.svg").as_slice(),
            "status/stale.svg" => include_bytes!("../../app/assets/status/stale.svg").as_slice(),
            "status/waiting.svg" => include_bytes!("../../app/assets/status/waiting.svg").as_slice(),
            "status/you.svg" => include_bytes!("../../app/assets/status/you.svg").as_slice(),
            "provider/openrouter.svg" => {
                include_bytes!("../../app/assets/provider/openrouter.svg").as_slice()
            }
            "provider/anthropic.svg" => {
                include_bytes!("../../app/assets/provider/anthropic.svg").as_slice()
            }
            "provider/openai-dark.svg" => {
                include_bytes!("../../app/assets/provider/openai-dark.svg").as_slice()
            }
            "provider/openai-light.svg" => {
                include_bytes!("../../app/assets/provider/openai-light.svg").as_slice()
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

const MAIN_WINDOW_MIN_WIDTH: f32 = 760.0;
const TITLEBAR_LIGHT_POSITION: f32 = 14.0;

/// Hull's existing native window geometry and titlebar defaults.
pub fn window_options(
    window_size: gpui::Size<gpui::Pixels>,
    show: bool,
    cx: &App,
) -> WindowOptions {
    let bounds = Bounds::centered(None, window_size, cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Hull".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(
                px(TITLEBAR_LIGHT_POSITION),
                px(TITLEBAR_LIGHT_POSITION),
            )),
        }),
        window_min_size: Some(size(px(MAIN_WINDOW_MIN_WIDTH), px(480.))),
        show,
        ..Default::default()
    }
}

pub const BODY_SIZE: f32 = 13.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const PAGE_TITLE_SIZE: f32 = 22.0;

/// Hull's existing spacing scale, shared by its normal app and the native preview.
pub mod spacing {
    pub const XXXS: f32 = 2.0;
    pub const XXS: f32 = 4.0;
    /// Between an icon and its label, and the inner padding of compact chips.
    pub const ICON_GAP: f32 = 6.0;
    pub const XS: f32 = 8.0;
    pub const COMPACT: f32 = 10.0;
    pub const SM: f32 = 12.0;
    pub const MD: f32 = 16.0;
    pub const LG: f32 = 24.0;
    pub const XL: f32 = 32.0;
    /// Spacious page inset for broad desktop content.
    pub const XXXL: f32 = 64.0;
}
