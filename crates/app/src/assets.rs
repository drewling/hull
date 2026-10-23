use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let asset = match path {
            "status/failed.svg" => include_bytes!("../assets/status/failed.svg").as_slice(),
            "status/idle.svg" => include_bytes!("../assets/status/idle.svg").as_slice(),
            "status/running.svg" => include_bytes!("../assets/status/running.svg").as_slice(),
            "status/stale.svg" => include_bytes!("../assets/status/stale.svg").as_slice(),
            "status/waiting.svg" => include_bytes!("../assets/status/waiting.svg").as_slice(),
            "status/you.svg" => include_bytes!("../assets/status/you.svg").as_slice(),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(asset)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        if path == "status" {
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
        } else {
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use super::AppAssets;

    #[test]
    fn status_svg_assets_are_embedded_and_recolorable() {
        let assets = AppAssets;
        let files = assets.list("status").unwrap();
        assert_eq!(files.len(), 6);

        for file in files {
            let path = format!("status/{file}");
            let bytes = assets.load(&path).unwrap().unwrap();
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert!(svg.contains("viewBox=\"0 0 16 16\""), "{path}");
            assert!(svg.contains("currentColor"), "{path}");
        }
        assert!(assets.load("status/missing.svg").unwrap().is_none());
    }
}
