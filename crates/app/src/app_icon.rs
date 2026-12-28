//! The Dock icon choices. `scripts/macos/build-icons` compiles the artwork into `Icons.bundle`;
//! the choice only overrides the running app's icon, so the signed app is never written to.

#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use gpui::{Image, ImageFormat};
#[cfg(target_os = "macos")]
use objc2::{AnyThread as _, MainThreadMarker, rc::Retained};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSBundleImageExtension as _, NSImage,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSBundle, NSDictionary, NSRect, NSString};

/// Points a choice is drawn at; the bitmap is twice that for Retina screens.
pub(crate) const PREVIEW_SIZE: f32 = 56.0;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(crate) enum AppIcon {
    /// The icon the app ships with.
    #[default]
    Classic,
    Glass,
    Midnight,
    Matte,
    Iridescent,
    Ember,
}

impl AppIcon {
    pub(crate) const ALL: [Self; 6] = [
        Self::Classic,
        Self::Glass,
        Self::Midnight,
        Self::Matte,
        Self::Iridescent,
        Self::Ember,
    ];

    /// The compiled asset's name, which is also how the choice is saved.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Classic => "Hull",
            Self::Glass => "glass",
            Self::Midnight => "midnight",
            Self::Matte => "matte",
            Self::Iridescent => "iridescent",
            Self::Ember => "ember",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Glass => "Glass",
            Self::Midnight => "Midnight",
            Self::Matte => "Matt black",
            Self::Iridescent => "Iridescent",
            Self::Ember => "Ember",
        }
    }
}

#[cfg(target_os = "macos")]
fn load(icon: AppIcon) -> Option<Retained<NSImage>> {
    let resources = NSBundle::mainBundle().resourcePath()?;
    let path = resources.stringByAppendingString(&NSString::from_str("/Icons.bundle"));
    NSBundle::bundleWithPath(&path)?.imageForResource(&NSString::from_str(icon.name()))
}

/// Puts `icon` in the Dock and app switcher. Classic removes the override, which brings back the
/// bundled icon. Returns false when the artwork is not in this build.
#[cfg(target_os = "macos")]
pub(crate) fn apply(icon: AppIcon) -> bool {
    // Views and launch run on the main thread; tests that do not have no Dock to change.
    let Some(main_thread) = MainThreadMarker::new() else {
        return true;
    };
    let image = match icon {
        AppIcon::Classic => None,
        _ => match load(icon) {
            Some(image) => Some(image),
            None => {
                tracing::error!(icon = icon.name(), "app icon artwork is missing");
                return false;
            }
        },
    };
    // SAFETY: The image, when there is one, is a valid `NSImage` that AppKit retains.
    unsafe {
        NSApplication::sharedApplication(main_thread).setApplicationIconImage(image.as_deref());
    }
    true
}

/// The choice as macOS draws it, for the picker. Drawn once per run.
#[cfg(target_os = "macos")]
pub(crate) fn preview(icon: AppIcon) -> Option<Arc<Image>> {
    static PREVIEWS: LazyLock<Mutex<HashMap<AppIcon, Option<Arc<Image>>>>> =
        LazyLock::new(Mutex::default);
    PREVIEWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(icon)
        .or_insert_with(|| draw(&*load(icon)?))
        .clone()
}

#[cfg(target_os = "macos")]
fn draw(image: &NSImage) -> Option<Arc<Image>> {
    let side = f64::from(PREVIEW_SIZE) * 2.0;
    let mut rect = NSRect::default();
    rect.size.width = side;
    rect.size.height = side;
    // SAFETY: `rect` is a live stack value and no context or hints are passed.
    let drawn = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &drawn);
    // SAFETY: PNG takes no properties, so the empty dictionary is valid.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec())))
}

#[cfg(windows)]
pub(crate) fn apply(icon: AppIcon) -> bool {
    matches!(icon, AppIcon::Classic)
}

#[cfg(windows)]
pub(crate) fn preview(icon: AppIcon) -> Option<Arc<Image>> {
    let bytes: &[u8] = match icon {
        AppIcon::Classic => include_bytes!("../../../assets/icon/Hull.icon/Assets/icon.svg"),
        AppIcon::Glass => {
            include_bytes!("../../../assets/icon/alternates/glass.icon/Assets/icon.svg")
        }
        AppIcon::Midnight => {
            include_bytes!("../../../assets/icon/alternates/midnight.icon/Assets/icon.svg")
        }
        AppIcon::Matte => {
            include_bytes!("../../../assets/icon/alternates/matte.icon/Assets/icon.svg")
        }
        AppIcon::Iridescent => {
            include_bytes!("../../../assets/icon/alternates/iridescent.icon/Assets/icon.svg")
        }
        AppIcon::Ember => {
            include_bytes!("../../../assets/icon/alternates/ember.icon/Assets/icon.svg")
        }
    };
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        bytes.to_vec(),
    )))
}
