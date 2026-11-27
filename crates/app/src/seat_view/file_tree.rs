use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use gpui::{Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit::assets::IconName;

use super::{
    SeatView,
    file_viewer::{FileContent, FileViewer},
};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, FILE_TREE_HEADER_HEIGHT, FILE_TREE_ROW_HEIGHT, ICON_SIZE,
    ICON_SIZE_SM, INLINE_ICON_SIZE, spacing,
};

pub(super) struct FileTree {
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    entries: BTreeMap<PathBuf, Vec<(PathBuf, bool)>>,
    loading: Option<PathBuf>,
    error: Option<PathBuf>,
    pub(super) visible: bool,
}

fn sort_entries(entries: &mut [(PathBuf, bool)]) {
    entries.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.file_name().cmp(&b.0.file_name()))
    });
}

fn append_rows(
    tree: &FileTree,
    directory: &PathBuf,
    depth: usize,
    rows: &mut Vec<(PathBuf, bool, usize)>,
) {
    if !tree.expanded.contains(directory) {
        return;
    }
    if let Some(entries) = tree.entries.get(directory) {
        for (path, is_directory) in entries {
            rows.push((path.clone(), *is_directory, depth));
            if *is_directory {
                append_rows(tree, path, depth + 1, rows);
            }
        }
    }
}

impl SeatView {
    pub(crate) fn file_browser_visible(&self) -> bool {
        self.file_tree.as_ref().is_some_and(|tree| tree.visible)
    }

    pub(crate) fn open_project_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.target.project else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        if let Some(tree) = &mut self.file_tree {
            if !tree.visible {
                tree.visible = true;
                window.focus(&self.file_panel_focus, cx);
                cx.emit(super::SeatViewEvent::FileBrowserVisibilityChanged);
                cx.notify();
            }
            return;
        }
        if self.file_viewer.is_none() {
            self.file_viewer_focus = window.focused(cx);
            self.file_viewer = Some(FileViewer {
                path: PathBuf::new(),
                content: FileContent::Browse,
            });
        }
        self.file_tree = Some(FileTree {
            root: PathBuf::new(),
            expanded: BTreeSet::new(),
            entries: BTreeMap::new(),
            loading: Some(PathBuf::new()),
            error: None,
            visible: true,
        });
        cx.emit(super::SeatViewEvent::FileBrowserVisibilityChanged);
        window.focus(&self.file_panel_focus, cx);
        self.file_tree_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let root = data
                    .resolve_user_file_path(Some(project), PathBuf::new())
                    .await?;
                let entries = data.list_user_directory(None, root.clone()).await?;
                Ok::<_, String>((root, entries))
            }
            .await;
            this.update_in(cx, |this, _, cx| {
                if this.target != target {
                    return;
                }
                if let Some(tree) = &mut this.file_tree {
                    tree.loading = None;
                    match result {
                        Ok((root, mut entries)) => {
                            sort_entries(&mut entries);
                            tree.expanded.insert(root.clone());
                            tree.entries.insert(root.clone(), entries);
                            tree.root = root.clone();
                            if let Some(viewer) = &mut this.file_viewer
                                && matches!(viewer.content, FileContent::Browse)
                            {
                                viewer.path = root;
                            }
                        }
                        Err(_) => tree.error = Some(PathBuf::new()),
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle_directory(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        if tree.loading.is_some() {
            return;
        }
        if tree.expanded.remove(&path) {
            cx.notify();
            return;
        }
        tree.expanded.insert(path.clone());
        if tree.entries.contains_key(&path) {
            cx.notify();
            return;
        }
        tree.loading = Some(path.clone());
        tree.error = None;
        let data = self.data.clone();
        let target = self.target;
        self.file_tree_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data.list_user_directory(None, path.clone()).await;
            this.update_in(cx, |this, _, cx| {
                if this.target != target {
                    return;
                }
                if let Some(tree) = &mut this.file_tree {
                    tree.loading = None;
                    match result {
                        Ok(mut entries) => {
                            sort_entries(&mut entries);
                            tree.entries.insert(path, entries);
                        }
                        Err(_) => tree.error = Some(path),
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn render_file_tree(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(tree) = &self.file_tree else {
            return div().into_any_element();
        };
        let theme = cx.hull_theme();
        let mut rows = Vec::new();
        append_rows(tree, &tree.root, 0, &mut rows);
        let mut body = div()
            .id("project-file-tree")
            .w(px(self.file_panel_width(
                super::file_resize::FileDivider::Tree,
                window,
            )))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(FILE_TREE_HEADER_HEIGHT))
                    .px(px(spacing::SM))
                    .flex()
                    .items_center()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Files"),
            );
        let mut list = div()
            .id("project-file-tree-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (path, is_directory, depth) in rows {
            let label = crate::transcript::without_control_and_bidi(
                &path.file_name().unwrap_or_default().to_string_lossy(),
            );
            let selected = self.file_viewer.as_ref().is_some_and(|viewer| {
                viewer.path == path && !matches!(viewer.content, FileContent::Browse)
            });
            let clicked = path.clone();
            let expanded = tree.expanded.contains(&path);
            let safe = path
                .to_str()
                .is_some_and(|label| crate::transcript::without_control_and_bidi(label) == label);
            let tooltip = if safe {
                path.to_string_lossy().into_owned()
            } else {
                "Unsupported file name".to_owned()
            };
            list = list.child(
                Button::new(format!("project-file-{}", path.display()))
                    .ghost()
                    .disabled(!safe || (is_directory && tree.loading.is_some()))
                    .w_full()
                    .h(px(FILE_TREE_ROW_HEIGHT))
                    .justify_start()
                    .pl(px(spacing::XXS + depth as f32 * spacing::SM))
                    .text_size(px(BODY_SIZE))
                    .when(selected, |row| row.bg(theme.selected))
                    .accessibility_label(tooltip.clone())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(spacing::XXS))
                            .min_w_0()
                            .child(if is_directory {
                                Icon::new(if expanded {
                                    gpui_component::IconName::ChevronDown
                                } else {
                                    gpui_component::IconName::ChevronRight
                                })
                                .size(px(ICON_SIZE_SM))
                                .into_any_element()
                            } else {
                                div().w(px(ICON_SIZE_SM)).into_any_element()
                            })
                            .child(
                                Icon::new(if is_directory {
                                    IconName::Folder
                                } else {
                                    IconName::FileText
                                })
                                .size(px(INLINE_ICON_SIZE)),
                            )
                            .child(div().min_w_0().truncate().child(label)),
                    )
                    .tooltip(tooltip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if is_directory {
                            this.toggle_directory(clicked.clone(), window, cx);
                        } else {
                            this.request_file(clicked.clone(), window, cx);
                        }
                    })),
            );
        }
        if tree.loading.is_some() {
            list = list.child(
                div()
                    .px(px(spacing::SM))
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(crate::hull_spinner::hull_spinner(ICON_SIZE, true, cx))
                    .child("Loading files…"),
            );
        }
        if let Some(error) = &tree.error {
            let retry = error.clone();
            list = list.child(
                div()
                    .px(px(spacing::SM))
                    .child("Couldn’t load project files.")
                    .child(
                        Button::new("retry-project-files")
                            .label("Retry")
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if retry.as_os_str().is_empty() {
                                    this.file_tree = None;
                                    this.open_project_files(window, cx);
                                } else {
                                    if let Some(tree) = &mut this.file_tree {
                                        tree.expanded.remove(&retry);
                                    }
                                    this.toggle_directory(retry.clone(), window, cx);
                                }
                            })),
                    ),
            );
        } else if tree.loading.is_none() && tree.entries.get(&tree.root).is_some_and(Vec::is_empty)
        {
            list = list.child(div().px(px(spacing::SM)).child("No files in this project."));
        }
        body = body.child(list);
        body.into_any_element()
    }
}
