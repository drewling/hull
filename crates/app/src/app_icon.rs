//! Running app icon choices. `scripts/macos/build-icons` compiles the macOS artwork into
//! `Icons.bundle`; changing the icon never writes to the installed app.

#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::{LazyLock, Mutex, PoisonError};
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
    use windows_sys::Win32::{
        Foundation::HWND,
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, EnumWindows, GCLP_HICON, GCLP_HICONSM,
            GetClassNameW, GetWindowThreadProcessId, ICON_BIG, ICON_SMALL, SendMessageW,
            SetClassLongPtrW, WM_SETICON,
        },
    };

    #[derive(Default)]
    struct IconHandles {
        big: usize,
        small: usize,
    }

    static HANDLES: LazyLock<Mutex<IconHandles>> = LazyLock::new(Mutex::default);

    unsafe extern "system" fn collect_hull_windows(hwnd: HWND, param: isize) -> i32 {
        // SAFETY: EnumWindows calls this synchronously with the live Vec passed below.
        let windows = unsafe { &mut *(param as *mut Vec<HWND>) };
        let mut process = 0;
        // SAFETY: hwnd is supplied by EnumWindows, and the output pointer is live.
        unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
        if process != unsafe { GetCurrentProcessId() } {
            return 1;
        }
        let mut class = [0u16; 32];
        // SAFETY: class has room for the terminating NUL.
        let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        if length > 0
            && class[..length as usize] == "Zed::Window".encode_utf16().collect::<Vec<_>>()
        {
            windows.push(hwnd);
        }
        1
    }

    let mut windows = Vec::new();
    // SAFETY: collect_hull_windows does not retain the Vec pointer.
    unsafe { EnumWindows(Some(collect_hull_windows), &mut windows as *mut _ as isize) };
    if windows.is_empty() {
        // Startup and GPUI's test platform have no native window yet. The first window reapplies
        // the saved preference after opening.
        return true;
    }

    let mut handles = HANDLES.lock().unwrap_or_else(PoisonError::into_inner);
    let (big, small) = {
        let bytes = windows_icon(icon);
        let Some(big_image) = ico_image(bytes, 256) else {
            return false;
        };
        let Some(small_image) = ico_image(bytes, 32) else {
            return false;
        };
        // SAFETY: the embedded ICO entries are valid resource images and remain live for the call.
        let big = unsafe {
            CreateIconFromResourceEx(
                big_image.as_ptr(),
                big_image.len() as u32,
                1,
                0x30000,
                256,
                256,
                0,
            )
        };
        let small = unsafe {
            CreateIconFromResourceEx(
                small_image.as_ptr(),
                small_image.len() as u32,
                1,
                0x30000,
                32,
                32,
                0,
            )
        };
        if big.is_null() || small.is_null() {
            // SAFETY: DestroyIcon accepts an owned, non-null HICON.
            if !big.is_null() {
                unsafe { DestroyIcon(big) };
            }
            if !small.is_null() {
                unsafe { DestroyIcon(small) };
            }
            return false;
        }
        (big as usize, small as usize)
    };

    for hwnd in windows {
        // SAFETY: HWND belongs to this process. The class icon covers windows opened later;
        // WM_SETICON updates already-open windows and the taskbar immediately.
        unsafe {
            SetClassLongPtrW(hwnd, GCLP_HICON, big as isize);
            SetClassLongPtrW(hwnd, GCLP_HICONSM, small as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        }
    }
    // SAFETY: Every Hull window and its class now refer to the replacement icons.
    if handles.big != 0 {
        unsafe { DestroyIcon(handles.big as _) };
    }
    if handles.small != 0 {
        unsafe { DestroyIcon(handles.small as _) };
    }
    handles.big = big;
    handles.small = small;
    true
}

#[cfg(windows)]
fn windows_icon(icon: AppIcon) -> &'static [u8] {
    match icon {
        AppIcon::Classic => include_bytes!("../../../assets/icon/windows/classic.ico"),
        AppIcon::Glass => include_bytes!("../../../assets/icon/windows/glass.ico"),
        AppIcon::Midnight => include_bytes!("../../../assets/icon/windows/midnight.ico"),
        AppIcon::Matte => include_bytes!("../../../assets/icon/windows/matte.ico"),
        AppIcon::Iridescent => include_bytes!("../../../assets/icon/windows/iridescent.ico"),
        AppIcon::Ember => include_bytes!("../../../assets/icon/windows/ember.ico"),
    }
}

#[cfg(windows)]
fn ico_image(bytes: &[u8], size: u16) -> Option<&[u8]> {
    if bytes.get(..4)? != [0, 0, 1, 0] {
        return None;
    }
    let count = u16::from_le_bytes(bytes.get(4..6)?.try_into().ok()?) as usize;
    for index in 0..count {
        let entry = bytes.get(6 + index * 16..6 + (index + 1) * 16)?;
        let width = if entry[0] == 0 {
            256
        } else {
            u16::from(entry[0])
        };
        let height = if entry[1] == 0 {
            256
        } else {
            u16::from(entry[1])
        };
        if width == size && height == size {
            let length = u32::from_le_bytes(entry.get(8..12)?.try_into().ok()?) as usize;
            let offset = u32::from_le_bytes(entry.get(12..16)?.try_into().ok()?) as usize;
            return bytes.get(offset..offset.checked_add(length)?);
        }
    }
    None
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{AppIcon, ico_image, windows_icon};

    #[test]
    fn icons_have_taskbar_and_window_sizes() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon};

        for icon in AppIcon::ALL {
            let bytes = windows_icon(icon);
            for size in [32, 256] {
                let image = ico_image(bytes, size).unwrap();
                // SAFETY: the embedded ICO image is live for the call.
                let handle = unsafe {
                    CreateIconFromResourceEx(
                        image.as_ptr(),
                        image.len() as u32,
                        1,
                        0x30000,
                        i32::from(size),
                        i32::from(size),
                        0,
                    )
                };
                assert!(!handle.is_null(), "{} {size}px icon", icon.name());
                // SAFETY: CreateIconFromResourceEx returned an owned HICON.
                unsafe { DestroyIcon(handle) };
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn preview(icon: AppIcon) -> Option<Arc<Image>> {
    let bytes: &[u8] = match icon {
        AppIcon::Classic => include_bytes!("../../../assets/icon/windows/classic.png"),
        AppIcon::Glass => include_bytes!("../../../assets/icon/windows/glass.png"),
        AppIcon::Midnight => include_bytes!("../../../assets/icon/windows/midnight.png"),
        AppIcon::Matte => include_bytes!("../../../assets/icon/windows/matte.png"),
        AppIcon::Iridescent => include_bytes!("../../../assets/icon/windows/iridescent.png"),
        AppIcon::Ember => include_bytes!("../../../assets/icon/windows/ember.png"),
    };
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        bytes.to_vec(),
    )))
}
