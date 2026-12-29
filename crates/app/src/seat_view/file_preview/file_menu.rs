//! The right-click menu shared by the file tree and the open file, and what its actions do.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use gpui::{Context, WeakEntity, Window, prelude::FluentBuilder as _};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSFileManager, NSString, NSURL};
#[cfg(target_os = "macos")]
use std::ffi::CStr;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::trash;

use super::{FileContent, FilePreview};
use crate::{format::without_control_and_bidi, transcript::links};

/// What was right-clicked, which decides what the menu offers.
#[derive(Clone)]
pub(super) enum MenuTarget {
    File,
    /// An immutable artifact retained as Delivered evidence.
    SavedEvidence,
    Folder,
    /// A project folder's root, named when it can be removed from the project.
    Root(Option<String>),
}

/// Adds the actions for `path` to `menu`.
pub(super) fn file_menu(
    menu: PopupMenu,
    path: &Path,
    target: MenuTarget,
    weak: &WeakEntity<FilePreview>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    #[cfg(windows)]
    let _ = (window, cx);
    let item =
        |label: &'static str,
         run: fn(&mut FilePreview, PathBuf, &mut Window, &mut Context<FilePreview>)| {
            let (weak, path) = (weak.clone(), path.to_path_buf());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                // The view may already be closed.
                weak.update(cx, |this, cx| run(this, path.clone(), window, cx))
                    .ok();
            })
        };
    let root = matches!(target, MenuTarget::Root(_));
    let saved_evidence = matches!(target, MenuTarget::SavedEvidence);
    let menu = menu
        .when(
            matches!(target, MenuTarget::File | MenuTarget::SavedEvidence),
            |menu| {
                let openable = links::safe_external_file(path);
                let open = item("Open", |_, path, window, cx| {
                    links::open_external_file(path, window, cx);
                });
                let menu = menu.item(open.disabled(openable.is_none()));
                #[cfg(windows)]
                {
                    return menu
                        .item(
                            item("Open With…", |this, path, window, cx| {
                                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                                let owner = HasWindowHandle::window_handle(window)
                                    .ok()
                                    .and_then(|handle| match handle.as_raw() {
                                        RawWindowHandle::Win32(handle) => {
                                            Some(handle.hwnd.get().cast_unsigned())
                                        }
                                        _ => None,
                                    })
                                    .unwrap_or_default();
                                this.run_file_action(
                                    path,
                                    move |path| windows::open_with(path, owner),
                                    window,
                                    cx,
                                );
                            })
                            .disabled(openable.is_none()),
                        )
                        .separator();
                }
                #[cfg(target_os = "macos")]
                match openable {
                    Some(file) => {
                        let weak = weak.clone();
                        menu.submenu("Open With…", window, cx, move |menu, _, _| {
                            open_with_menu(menu, &file, &weak)
                        })
                    }
                    None => menu.item(PopupMenuItem::new("Open With…").disabled(true)),
                }
                .separator()
            },
        )
        .when(!root && !saved_evidence, |menu| {
            menu.item(item("Duplicate", |this, path, window, cx| {
                this.run_file_action(path, duplicate, window, cx);
            }))
            .item(item(
                if cfg!(windows) {
                    "Move to Recycle Bin"
                } else {
                    "Move to Trash"
                },
                |this, path, window, cx| {
                    this.run_file_action(path, trash, window, cx);
                },
            ))
            .separator()
        })
        .item(item(
            if cfg!(windows) {
                "Reveal in File Explorer"
            } else {
                "Reveal in Finder"
            },
            |_, path, _, cx| {
                #[cfg(windows)]
                let path = dunce::simplified(&path).to_path_buf();
                cx.reveal_path(&path);
            },
        ))
        .item(item("Copy Path", |_, path, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                path.to_string_lossy().into_owned(),
            ));
        }));
    let MenuTarget::Root(Some(name)) = target else {
        return menu;
    };
    let weak = weak.clone();
    menu.separator()
        .item(
            PopupMenuItem::new("Remove from Project").on_click(move |_, window, cx| {
                let window = window.window_handle();
                weak.update(cx, |this, cx| {
                    this.remove_project_folder(name.clone(), window, cx);
                })
                .ok();
            }),
        )
}

/// The apps macOS offers for `file`, its default first, then a picker for any other.
#[cfg(target_os = "macos")]
fn open_with_menu(menu: PopupMenu, file: &Path, weak: &WeakEntity<FilePreview>) -> PopupMenu {
    let apps = applications_for(file);
    let listed = !apps.is_empty();
    let menu = apps.into_iter().fold(menu, |menu, (name, app)| {
        let (weak, file) = (weak.clone(), file.to_path_buf());
        menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
            let app = app.clone();
            weak.update(cx, |this, cx| {
                this.run_file_action(file.clone(), move |file| open_with(file, &app), window, cx);
            })
            .ok();
        }))
    });
    let (weak, file) = (weak.clone(), file.to_path_buf());
    menu.scrollable(true)
        .when(listed, PopupMenu::separator)
        .item(
            PopupMenuItem::new("Choose…").on_click(move |_, window, cx| {
                let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Open With".into()),
                });
                let (weak, file) = (weak.clone(), file.clone());
                window
                    .spawn(cx, async move |cx| {
                        // Closing the picker changes nothing.
                        let Some(app) = chosen.await.ok().and_then(Result::ok).flatten() else {
                            return;
                        };
                        let Some(app) = app.into_iter().next() else {
                            return;
                        };
                        weak.update_in(cx, |this, window, cx| {
                            this.run_file_action(
                                file,
                                move |file| open_with(file, &app),
                                window,
                                cx,
                            );
                        })
                        .ok();
                    })
                    .detach();
            }),
        )
}

impl FilePreview {
    /// Runs one action off the main thread, shows what it did or why it failed, then reads the
    /// item's folder again.
    fn run_file_action(
        &mut self,
        path: PathBuf,
        action: impl FnOnce(&Path) -> Result<Option<String>, String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let target = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { action(&target) })
                .await;
            this.update_in(cx, |this, window, cx| {
                use crate::toast_stack::{Notice, ToastWindowExt as _};
                let notice = match result {
                    Ok(None) => return,
                    Ok(Some(done)) => Notice::default().message(done),
                    Err(error) => Notice::error()
                        .message(without_control_and_bidi(&error))
                        .with_dismiss("file-action-dismiss"),
                };
                window.push_toast(notice.id::<Self>(), cx);
                this.file_changed_on_disk(&path, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what is on disk after an action on `path`, which may have removed the open file.
    fn file_changed_on_disk(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // All changes stays open and reads Git again.
        if self.showing_changes() {
            self.refresh_changes(cx);
            self.refresh_folder_of(path, window, cx);
            return;
        }
        let gone = self.file_viewer.as_ref().is_some_and(|viewer| {
            viewer.path.starts_with(path)
                && !matches!(viewer.content, FileContent::Browse)
                && std::fs::symlink_metadata(path).is_err()
        });
        if gone && self.file_browser_visible() {
            self.clear_open_file_state();
            if let Some(viewer) = &mut self.file_viewer {
                viewer.path = PathBuf::new();
                viewer.lines = None;
                viewer.content = FileContent::Browse;
            }
            cx.notify();
        } else if gone {
            self.close_file_viewer(window, cx);
        }
        self.refresh_folder_of(path, window, cx);
    }
}

#[cfg(target_os = "macos")]
fn url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn item_name(path: &Path) -> String {
    without_control_and_bidi(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// Copies the item beside itself under the first free "copy" name. The copy refuses a name that
/// something else took in the meantime, so nothing is ever replaced.
fn duplicate(path: &Path) -> Result<Option<String>, String> {
    let failed = |error: String| format!("Couldn’t duplicate {}: {error}", item_name(path));
    let is_folder = std::fs::symlink_metadata(path)
        .map_err(|error| failed(error.to_string()))?
        .is_dir();
    let (stem, extension) = match path.extension().filter(|_| !is_folder) {
        Some(extension) => (path.file_stem(), Some(extension)),
        None => (path.file_name(), None),
    };
    for number in 1_u32.. {
        let mut name = OsString::from(stem.unwrap_or_default());
        name.push(" copy");
        if number > 1 {
            name.push(format!(" {number}"));
        }
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        let copy = path.with_file_name(name);
        if std::fs::symlink_metadata(&copy).is_ok() {
            continue;
        }
        #[cfg(target_os = "macos")]
        match NSFileManager::defaultManager().copyItemAtURL_toURL_error(&url(path), &url(&copy)) {
            Ok(()) => return Ok(Some(format!("Duplicated as {}", item_name(&copy)))),
            // NSFileWriteFileExistsError: another copy took this name first.
            Err(error) if error.code() == 516 => {}
            Err(error) => return Err(failed(error.localizedDescription().to_string())),
        }
        #[cfg(windows)]
        match windows::stage_duplicate(path, &copy) {
            Ok(()) => return Ok(Some(format!("Duplicated as {}", item_name(&copy)))),
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    || std::fs::symlink_metadata(&copy).is_ok() => {}

            Err(error) => return Err(failed(error.to_string())),
        }
    }
    Err(failed("no free name".to_owned()))
}

#[cfg(target_os = "macos")]
fn trash(path: &Path) -> Result<Option<String>, String> {
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url(path), None)
        .map_err(|error| {
            format!(
                "Couldn’t move {} to the Trash: {}",
                item_name(path),
                error.localizedDescription()
            )
        })?;
    Ok(Some(format!("Moved {} to the Trash", item_name(path))))
}

#[cfg(target_os = "macos")]
fn open_with(file: &Path, app: &Path) -> Result<Option<String>, String> {
    // The file may have changed while the menu or picker was open.
    let opened = links::safe_external_file(file).map(|file| {
        std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .args([app, &file])
            .output()
    });
    match opened {
        Some(Ok(output)) if output.status.success() => Ok(None),
        _ => Err(format!(
            "Couldn’t open {} with {}",
            item_name(file),
            app.file_stem().unwrap_or_default().to_string_lossy()
        )),
    }
}

#[cfg(target_os = "macos")]
fn applications_for(file: &Path) -> Vec<(String, PathBuf)> {
    use std::os::unix::ffi::OsStrExt as _;
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
    let file = url(file);
    let mut apps: Vec<(String, PathBuf)> = Vec::new();
    let offered = workspace.URLsForApplicationsToOpenURL(&file);
    for app in workspace
        .URLForApplicationToOpenURL(&file)
        .into_iter()
        .chain(offered.iter())
    {
        // SAFETY: the pointer is a NUL-terminated path that lives as long as `app`.
        let path = unsafe { CStr::from_ptr(app.fileSystemRepresentation().as_ptr()) };
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes()));
        let name = item_name(&path.with_extension(""));
        if !apps.iter().any(|(listed, _)| *listed == name) {
            apps.push((name, path));
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::duplicate;

    #[test]
    fn duplicating_never_replaces_anything() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        std::fs::write(at("notes.txt"), "source").unwrap();
        std::fs::write(at("notes copy.txt"), "existing").unwrap();
        std::fs::create_dir(at("folder.old")).unwrap();
        std::fs::write(at("folder.old/file"), "nested").unwrap();
        std::fs::create_dir(at("folder.old copy")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", at("alias")).unwrap();

        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| duplicate(&at("notes.txt")).unwrap());
            }
        });
        duplicate(&at("folder.old")).unwrap();
        #[cfg(unix)]
        duplicate(&at("alias")).unwrap();

        let read = |name: &str| std::fs::read_to_string(at(name)).unwrap();
        assert_eq!(read("notes copy.txt"), "existing");
        assert_eq!(read("notes copy 2.txt"), "source");
        assert_eq!(read("notes copy 3.txt"), "source");
        assert_eq!(read("folder.old copy 2/file"), "nested");
        assert!(!at("folder.old copy/file").exists());
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_link(at("alias copy")).unwrap(),
            std::path::Path::new("missing")
        );
        assert!(duplicate(&at("gone.txt")).unwrap_err().contains("gone.txt"));
    }
}
