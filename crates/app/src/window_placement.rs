use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use gpui::{
    AnyWindowHandle, App, Bounds, Global, Pixels, Size, Window, WindowBounds, WindowOptions,
};
use gpui::{point, px, size};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::launch::{AppLaunch, owner_data_dir};

pub(crate) struct MainWindow {
    pub window: AnyWindowHandle,
    pub path: PathBuf,
}

impl Global for MainWindow {}

#[derive(Deserialize, Serialize)]
struct Placement {
    display: Uuid,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl Placement {
    fn bounds(
        &self,
        work: Bounds<Pixels>,
        minimum: Size<Pixels>,
        same_display: bool,
    ) -> Bounds<Pixels> {
        let width = px(self.width).clamp(minimum.width.min(work.size.width), work.size.width);
        let height = px(self.height).clamp(minimum.height.min(work.size.height), work.size.height);
        let available_x = work.size.width - width;
        let available_y = work.size.height - height;
        let offset = if same_display {
            point(
                px(self.x).clamp(px(0.), available_x),
                px(self.y).clamp(px(0.), available_y),
            )
        } else {
            point(available_x / 2., available_y / 2.)
        };
        Bounds::new(work.origin + offset, size(width, height))
    }

    fn read(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(4097)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 4096 {
            return None;
        }
        let placement: Self = serde_json::from_slice(&bytes).ok()?;
        (placement.width > 0. && placement.height > 0.).then_some(placement)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("missing placement directory"))?;
        let file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file(), self)?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

pub(crate) fn path(launch: &AppLaunch) -> Option<PathBuf> {
    let data = launch.data_dir.clone().or_else(|| owner_data_dir().ok())?;
    Some(data.join("window-placement.json"))
}

pub(crate) fn restore(
    mut options: WindowOptions,
    path: Option<&Path>,
    minimum: Size<Pixels>,
    cx: &App,
) -> WindowOptions {
    if let Some(saved) = path.and_then(Placement::read) {
        let matching_display = cx
            .displays()
            .into_iter()
            .find(|display| display.uuid().ok() == Some(saved.display));
        let same_display = matching_display.is_some();
        if let Some(display) = matching_display.or_else(|| cx.primary_display()) {
            let bounds = saved.bounds(display.visible_bounds(), minimum, same_display);
            options.display_id = Some(display.id());
            options.window_bounds = Some(if saved.maximized && same_display {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            });
        }
    }
    options
}

pub(crate) fn save_before_quit(cx: &mut App) {
    if let Some(main) = cx.try_global::<MainWindow>() {
        let _ = main
            .window
            .update(cx, |_, window, cx| save_if_main(window, cx));
    }
}

pub(crate) fn save_if_main(window: &Window, cx: &App) {
    let Some(main) = cx
        .try_global::<MainWindow>()
        .filter(|main| main.window == window.window_handle())
    else {
        return;
    };
    let Some(display) = window.display(cx) else {
        return;
    };
    let Ok(id) = display.uuid() else {
        return;
    };
    let state = window.window_bounds();
    let bounds = state.get_bounds();
    let offset = bounds.origin - display.visible_bounds().origin;
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    if width <= 0. || height <= 0. {
        return;
    }
    let placement = Placement {
        display: id,
        x: offset.x.as_f32(),
        y: offset.y.as_f32(),
        width,
        height,
        maximized: matches!(state, WindowBounds::Maximized(_)),
    };
    if let Err(error) = placement.write(&main.path) {
        tracing::debug!(%error, "could not save Hull window placement");
    }
}
