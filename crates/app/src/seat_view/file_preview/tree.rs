use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    rc::Rc,
};

use gpui::{
    Context, FocusHandle, IntoElement, ParentElement, ScrollStrategy, Styled, Task,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::{Icon, Selectable as _, menu::ContextMenuExt as _};
use gpui_kit::assets::IconName;
use hull_runtime::{GitFileChange, GitFileStatus};

use super::{
    CheckoutRow, FileContent, FilePreview, FilePreviewEvent, FileViewer,
    file_menu::{MenuTarget, file_menu},
};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, ICON_SIZE, ICON_SIZE_SM, META_SIZE, spacing};

const FILE_TREE_HEADER_HEIGHT: f32 = 44.0;
const FILE_TREE_ROW_HEIGHT: f32 = 28.0;

type TreeRow = (PathBuf, bool, usize);

#[derive(Clone, Copy, PartialEq, gpui::Action)]
#[action(namespace = hull_file_tree, no_json)]
enum NavigateFileTree {
    Up,
    Down,
    Left,
    Right,
}

pub(crate) fn file_tree_bindings() -> [gpui::KeyBinding; 4] {
    [
        gpui::KeyBinding::new("up", NavigateFileTree::Up, Some("ProjectFileTree")),
        gpui::KeyBinding::new("down", NavigateFileTree::Down, Some("ProjectFileTree")),
        gpui::KeyBinding::new("left", NavigateFileTree::Left, Some("ProjectFileTree")),
        gpui::KeyBinding::new("right", NavigateFileTree::Right, Some("ProjectFileTree")),
    ]
}

pub(super) struct FileTree {
    pub(super) identity: Rc<()>,
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    entries: BTreeMap<PathBuf, Vec<(PathBuf, bool)>>,
    /// Git state is kept separately so existing directory reads remain the authority for files.
    statuses: BTreeMap<PathBuf, GitFileStatus>,
    /// Shows only the changed files as one flat list, so none hides in a collapsed folder.
    changes_only: bool,
    changes_error: Option<String>,
    changes_task: Option<Task<()>>,
    /// Another status read was asked for while one was running.
    changes_again: bool,
    agent_refresh: Option<Task<()>>,
    row_focus: BTreeMap<PathBuf, FocusHandle>,
    /// The flattened visible rows: path, is directory, depth. Rebuilt by `reindex`.
    pub(super) rows: Rc<Vec<TreeRow>>,
    scroll: UniformListScrollHandle,
    /// The directory reads in flight, so one slow folder never blocks the others.
    reads: BTreeMap<PathBuf, Task<()>>,
    error: Option<Rc<PathBuf>>,
    pub(super) visible: bool,
}

impl FileTree {
    pub(super) fn is_empty(&self) -> bool {
        self.reads.is_empty()
            && self.error.is_none()
            && self.entries.get(&self.root).is_some_and(Vec::is_empty)
    }

    /// A first read with nothing to show yet.
    fn loading(&self) -> bool {
        self.reads
            .keys()
            .any(|path| !self.entries.contains_key(path))
    }

    fn insert_entries(
        &mut self,
        directory: PathBuf,
        mut entries: Vec<(PathBuf, bool)>,
        cx: &mut Context<FilePreview>,
    ) {
        self.merge_deleted_entries(&directory, &mut entries);
        // Project folders keep the project's order, registered root first.
        if !directory.as_os_str().is_empty() {
            entries.sort_by_cached_key(|(path, is_directory)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                (
                    std::cmp::Reverse(*is_directory),
                    name.to_lowercase(),
                    name.into_owned(),
                )
            });
        }
        // A re-read drops what was removed or replaced, with everything beneath it.
        let current: std::collections::HashSet<_> = entries.iter().collect();
        let removed: Vec<PathBuf> = self
            .entries
            .get(&directory)
            .into_iter()
            .flatten()
            .filter(|old| !current.contains(old))
            .map(|(path, _)| path.clone())
            .collect();
        for path in removed {
            self.expanded.retain(|kept| !kept.starts_with(&path));
            self.entries.retain(|kept, _| !kept.starts_with(&path));
            self.row_focus.retain(|kept, _| !kept.starts_with(&path));
        }
        for (path, _) in &entries {
            self.ensure_focus(path, cx);
        }
        self.entries.insert(directory, entries);
        self.reindex();
    }

    fn ensure_focus(&mut self, path: &std::path::Path, cx: &mut Context<FilePreview>) {
        if path
            .to_str()
            .is_some_and(|label| crate::format::without_control_and_bidi(label) == label)
        {
            self.row_focus
                .entry(path.to_owned())
                .or_insert_with(|| cx.focus_handle());
        }
    }

    fn update_statuses(
        &mut self,
        root: &std::path::Path,
        result: Result<Vec<GitFileChange>, String>,
        cx: &mut Context<FilePreview>,
    ) {
        match result {
            Ok(changes) => {
                self.statuses.retain(|path, _| !path.starts_with(root));
                for change in changes {
                    let path = root.join(change.path);
                    self.ensure_focus(&path, cx);
                    self.statuses.insert(path, change.status);
                }
                let listed: Vec<PathBuf> = self
                    .entries
                    .keys()
                    .filter(|directory| directory.starts_with(root))
                    .cloned()
                    .collect();
                for directory in listed {
                    if let Some(entries) = self.entries.get(&directory) {
                        self.insert_entries(directory, entries.clone(), cx);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not refresh Git changes");
                self.changes_error = Some(error);
            }
        }
        self.reindex();
    }

    /// The changed files, in the order the Changes list shows them.
    pub(super) fn changed_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.statuses.keys()
    }

    pub(super) fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub(super) fn changes_only(&self) -> bool {
        self.changes_only
    }

    pub(super) fn status(&self, path: &std::path::Path) -> Option<GitFileStatus> {
        self.statuses.get(path).copied()
    }

    /// Adds deleted paths back to a directory listing. Git names deleted descendants even when
    /// Finder no longer can, so each missing ancestor becomes a virtual expandable folder.
    fn merge_deleted_entries(
        &self,
        directory: &std::path::Path,
        entries: &mut Vec<(PathBuf, bool)>,
    ) {
        // The synthetic multi-root row already contains every project root. Its absolute
        // children must not be derived from a deleted path's filesystem root.
        if directory.as_os_str().is_empty() {
            return;
        }
        for path in self
            .statuses
            .iter()
            .filter_map(|(path, status)| (*status == GitFileStatus::Deleted).then_some(path))
        {
            let Ok(relative) = path.strip_prefix(directory) else {
                continue;
            };
            let Some(component) = relative.components().next() else {
                continue;
            };
            let child = directory.join(component.as_os_str());
            if child != directory && !entries.iter().any(|(entry, _)| entry == &child) {
                let is_directory = child != path.as_path();
                entries.push((child, is_directory));
            }
        }
    }

    fn has_deleted_descendants(&self, path: &std::path::Path) -> bool {
        self.statuses.iter().any(|(deleted, status)| {
            *status == GitFileStatus::Deleted && deleted.starts_with(path) && deleted != path
        })
    }

    pub(super) fn git_root_for(&self, path: &std::path::Path) -> Option<PathBuf> {
        if !self.root.as_os_str().is_empty() {
            return Some(self.root.clone());
        }
        self.entries.get(&self.root).and_then(|folders| {
            folders
                .iter()
                .map(|(folder, _)| folder)
                .find(|folder| path.starts_with(folder))
                .cloned()
        })
    }

    /// Flattens the expanded tree once, so a repaint or key press does not walk it again.
    fn reindex(&mut self) {
        let mut rows = Vec::new();
        if self.changes_only {
            rows.extend(self.statuses.keys().map(|path| (path.clone(), false, 0)));
        } else {
            append_rows(self, &self.root, 0, &mut rows);
        }
        self.rows = Rc::new(rows);
    }

    /// The row a path sits under. With several project folders the tree root is an unnamed,
    /// unshown row whose children are the folders.
    fn parent_row<'a>(&self, path: &'a std::path::Path) -> Option<&'a std::path::Path> {
        let folder = self.root.as_os_str().is_empty()
            && self
                .entries
                .get(&self.root)
                .is_some_and(|folders| folders.iter().any(|(folder, _)| folder == path));
        if folder {
            Some(std::path::Path::new(""))
        } else {
            path.parent()
        }
    }

    fn contains_visible_row(&self, path: &std::path::Path, is_directory: bool) -> bool {
        if self.changes_only {
            return self.statuses.contains_key(path);
        }
        if path == self.root {
            return is_directory && self.row_focus.contains_key(path);
        }
        let mut child = path;
        let mut directory = is_directory;
        while let Some(parent) = self.parent_row(child) {
            if !self.expanded.contains(parent)
                || !self.entries.get(parent).is_some_and(|entries| {
                    entries
                        .iter()
                        .any(|(entry, kind)| entry == child && *kind == directory)
                })
            {
                return false;
            }
            if parent == self.root {
                return true;
            }
            child = parent;
            directory = true;
        }
        false
    }
}

fn append_rows(tree: &FileTree, directory: &PathBuf, depth: usize, rows: &mut Vec<TreeRow>) {
    if directory == &tree.root && tree.row_focus.contains_key(directory) {
        rows.push((directory.clone(), true, depth));
    }
    if !tree.expanded.contains(directory) {
        return;
    }
    let depth =
        depth + usize::from(directory == &tree.root && tree.row_focus.contains_key(directory));
    if let Some(entries) = tree.entries.get(directory) {
        for (path, is_directory) in entries {
            rows.push((path.clone(), *is_directory, depth));
            if *is_directory {
                append_rows(tree, path, depth + 1, rows);
            }
        }
    }
}

impl FilePreview {
    pub(crate) fn set_checkout(&mut self, row: Option<CheckoutRow>, cx: &mut Context<Self>) {
        if self.checkout != row {
            self.checkout = row;
            cx.notify();
        }
    }

    /// The branch, what it has yet to push and the one Git step that comes next.
    fn render_checkout(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let row = self.checkout.as_ref()?;
        let theme = cx.hull_theme();
        let button = row.step.map(|step| {
            crate::components::action_button(
                "checkout-step",
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Small,
            )
            .flex_shrink_0()
            .label(step.label())
            .tooltip(format!("Ask the seat: {}", step.request()))
            // The seat view withdraws the step once it is actually sending.
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FilePreviewEvent::AskSeat(step))))
        });
        Some(
            div()
                .debug_selector(|| "checkout-row".into())
                .flex_shrink_0()
                .px(px(spacing::SM))
                .pt(px(spacing::SM))
                .flex()
                // A long branch name keeps the line; the button moves below it.
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(spacing::SM))
                .text_size(px(META_SIZE))
                .child(
                    div()
                        .min_w_0()
                        .max_w_full()
                        .child(
                            div()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(row.branch.clone()),
                        )
                        .children((row.unpushed > 0).then(|| {
                            div()
                                .text_color(theme.text_muted)
                                .child(format!("{} to push", row.unpushed))
                        })),
                )
                .children(button),
        )
    }

    pub(crate) fn file_browser_visible(&self) -> bool {
        self.file_tree.as_ref().is_some_and(|tree| tree.visible)
    }

    pub(super) fn focus_file_preview(&self, window: &mut Window, cx: &mut Context<Self>) {
        let tree_has_keyboard_focus = window.last_input_was_keyboard()
            && self.file_tree.as_ref().is_some_and(|tree| {
                tree.visible && tree.row_focus.values().any(|row| row.is_focused(window))
            });
        // Opening another file must not break an arrow-key pass through the tree.
        if !tree_has_keyboard_focus {
            window.focus(&self.file_panel_focus, cx);
        }
    }

    pub(crate) fn open_project_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.origin.is_none() {
            return;
        }
        if let Some(tree) = &mut self.file_tree {
            if !tree.visible {
                tree.visible = true;
                self.project_files_changed(cx);
                window.focus(&self.file_panel_focus, cx);
                cx.emit(FilePreviewEvent::BrowserVisibilityChanged);
                cx.notify();
            }
            return;
        }
        if self.file_viewer.is_none() {
            if self.file_viewer_focus.is_none() {
                self.file_viewer_focus = window.focused(cx);
            }
            self.file_viewer = Some(FileViewer {
                path: PathBuf::new(),
                lines: None,
                content: FileContent::Browse,
                saved_evidence: false,
            });
        }
        self.file_tree = Some(FileTree {
            identity: Rc::new(()),
            root: PathBuf::new(),
            expanded: BTreeSet::new(),
            entries: BTreeMap::new(),
            statuses: BTreeMap::new(),
            changes_only: false,
            changes_error: None,
            changes_task: None,
            changes_again: false,
            agent_refresh: None,
            row_focus: BTreeMap::new(),
            rows: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            reads: BTreeMap::new(),
            error: None,
            visible: true,
        });
        cx.emit(FilePreviewEvent::BrowserVisibilityChanged);
        window.focus(&self.file_panel_focus, cx);
        self.load_project_tree(cx);
    }

    /// Opens Project files on the Changes list, with all the changes beside it.
    pub(crate) fn open_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project_files(window, cx);
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        if !tree.changes_only {
            tree.changes_only = true;
            tree.reindex();
            cx.notify();
        }
        if !self.showing_changes() {
            let known = self
                .file_tree
                .as_ref()
                .is_some_and(|tree| tree.changed_paths().next().is_some());
            if known {
                self.show_changes(None, window, cx);
            } else {
                self.await_changes(window, cx);
            }
        }
        self.refresh_changes(cx);
    }

    /// Reloads the open tree when a project folder was added or removed.
    pub(crate) fn refresh_project_folders(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(_)) = (self.origin, &self.file_tree) else {
            return;
        };
        let data = self.data.clone();
        self.project_folders_task = Some(cx.spawn(async move |this, cx| {
            let Ok(_folders) = data.seat_folders(project).await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.origin == Some(project) && this.file_tree.is_some() {
                    this.load_project_tree(cx);
                }
            })
            .ok();
        }));
    }

    /// Lists the project's root, or each of its folders by name when it has several.
    fn load_project_tree(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(tree)) = (self.origin, &mut self.file_tree) else {
            return;
        };
        tree.root = PathBuf::new();
        tree.expanded.clear();
        tree.entries.clear();
        tree.statuses.clear();
        tree.changes_task = None;
        tree.changes_again = false;
        tree.changes_error = None;
        tree.row_focus.clear();
        tree.reads.clear();
        tree.reindex();
        tree.error = None;
        let data = self.data.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = async {
                let folders = data.seat_folders(project).await?;
                let (root, entries) = if folders.is_multiple() {
                    let folder_rows = folders.folders().map(|folder| (folder.root.clone(), true));
                    (PathBuf::new(), folder_rows.collect())
                } else {
                    let root = folders.root().to_path_buf();
                    let entries = data.list_user_directory(None, root.clone()).await?;
                    (root, entries)
                };
                Ok::<_, String>((folders, root, entries))
            }
            .await;
            this.update(cx, |this, cx| {
                if let Some(tree) = &mut this.file_tree {
                    tree.reads.remove(&PathBuf::new());
                    match result {
                        Ok((folders, root, entries)) => {
                            tree.expanded.insert(root.clone());
                            if !folders.is_multiple() {
                                tree.row_focus.insert(root.clone(), cx.focus_handle());
                            }
                            tree.root = root.clone();
                            tree.insert_entries(root, entries, cx);
                            if let Some(viewer) = &mut this.file_viewer
                                && matches!(viewer.content, FileContent::Browse)
                            {
                                viewer.path = folders.root().to_path_buf();
                            }
                            this.project_folders = Some(folders);
                            // Git can be slow in a large repository; the files do not wait.
                            this.refresh_changes(cx);
                        }
                        Err(_) => {
                            tree.error = Some(Rc::new(PathBuf::new()));
                            // No status read will follow to end the wait.
                            if let Some(viewer) = &mut this.file_viewer
                                && matches!(viewer.content, FileContent::LoadingChanges)
                            {
                                viewer.content = FileContent::Browse;
                            }
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        if let Some(tree) = &mut self.file_tree {
            tree.reads.insert(PathBuf::new(), task);
        }
        cx.notify();
    }

    /// What a row's menu acts on. A file that only Git still knows has none.
    fn menu_target(
        &self,
        tree: &FileTree,
        path: &std::path::Path,
        is_directory: bool,
    ) -> Option<MenuTarget> {
        if tree.status(path) == Some(GitFileStatus::Deleted) {
            return None;
        }
        if let Some(folders) = &self.project_folders
            && let Some(folder) = folders.folders().find(|folder| folder.root == path)
        {
            let added = folder.root != folders.root();
            return Some(MenuTarget::Root(added.then(|| folder.name.clone())));
        }
        Some(if is_directory {
            MenuTarget::Folder
        } else {
            MenuTarget::File
        })
    }

    /// Reads the folder that holds `path` again, if the tree shows it.
    pub(super) fn refresh_folder_of(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(folder), Some(tree)) = (path.parent(), &self.file_tree)
            && tree.entries.contains_key(folder)
        {
            self.read_directory(folder.to_owned(), window, cx);
        }
    }

    pub(super) fn remove_project_folder(
        &mut self,
        name: String,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.origin else {
            return;
        };
        let data = self.data.clone();
        self.project_folders_task = Some(cx.spawn(async move |this, cx| {
            let removed = data.remove_project_folder(project.0, name.clone()).await;
            // The folder stays listed on failure; the project's events reload the tree on success.
            let toast = match &removed {
                Ok(()) => crate::toast_stack::Notice::default().message(format!(
                    "Removed {name} from the project. Its files stay on disk."
                )),
                Err(error) => {
                    tracing::warn!(%error, "could not remove the project folder");
                    crate::toast_stack::Notice::error().message(format!(
                        "Couldn’t remove {name} from the project. It’s still listed. Try again."
                    ))
                }
            };
            // The window may have closed.
            cx.update_window(window, |_, window, cx| {
                use crate::toast_stack::ToastWindowExt as _;
                window.push_toast(toast, cx);
            })
            .ok();
            this.update(cx, |this, cx| {
                if this.origin == Some(project) && removed.is_ok() {
                    this.load_project_tree(cx);
                }
            })
            .ok();
        }));
    }

    /// Collapses an open directory. Opening one shows what was read before and reads it again, so
    /// files an agent added or removed meanwhile appear; other folders stay usable during the read.
    pub(super) fn toggle_directory(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        if tree.expanded.remove(&path) {
            tree.reindex();
            cx.notify();
            return;
        }
        tree.expanded.insert(path.clone());
        tree.reindex();
        if tree.reads.contains_key(&path) {
            cx.notify();
            return;
        }
        self.read_directory(path, window, cx);
    }

    pub(super) fn refresh_file_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .file_tree
            .as_ref()
            .is_some_and(|tree| tree.changes_only)
        {
            self.refresh_changes(cx);
        }
        if let Some(path) = self.file_viewer.as_ref().map(|viewer| viewer.path.clone()) {
            self.refresh_folder_of(&path, window, cx);
        }
    }

    fn read_directory(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        tree.error = None;
        let has_deleted = tree.has_deleted_descendants(&path);
        let data = self.data.clone();
        let read_path = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data.list_user_directory(None, read_path.clone()).await;
            let listed = result.is_ok();
            let shown = this.update(cx, |this, cx| {
                if let Some(tree) = &mut this.file_tree {
                    match result {
                        Err(_) if has_deleted && !tree.entries.contains_key(&read_path) => {
                            tree.insert_entries(read_path.clone(), Vec::new(), cx)
                        }
                        Ok(entries) => tree.insert_entries(read_path.clone(), entries, cx),
                        // Keep what an earlier read showed; only a first read has nothing to show.
                        Err(_) if tree.entries.contains_key(&read_path) => {}
                        Err(_) => tree.error = Some(Rc::new(read_path.clone())),
                    }
                    cx.notify();
                }
            });
            if shown.is_err() {
                return;
            }
            let changes = if listed {
                Some(data.git_file_changes(read_path.clone()).await)
            } else {
                None
            };
            this.update(cx, |this, cx| {
                if let Some(tree) = &mut this.file_tree {
                    // Removing the read drops this task, so it comes last.
                    tree.reads.remove(&read_path);
                    if let Some(changes) = changes {
                        tree.update_statuses(&read_path, changes, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        tree.reads.insert(path, task);
        cx.notify();
    }

    /// Reads every project folder's Git changes again, so the list shows the checkout as it is now.
    pub(super) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(folders), Some(tree)) = (&self.project_folders, &mut self.file_tree) else {
            return;
        };
        if tree.changes_task.is_some() {
            tree.changes_again = true;
            return;
        }
        tree.changes_error = None;
        let roots: Vec<PathBuf> = folders
            .folders()
            .map(|folder| folder.root.clone())
            .collect();
        let data = self.data.clone();
        tree.changes_task = Some(cx.spawn(async move |this, cx| {
            let reads = roots.into_iter().map(|root| {
                let (this, data, mut cx) = (this.clone(), data.clone(), cx.clone());
                async move {
                    let result = data.git_file_changes(root.clone()).await;
                    this.update(&mut cx, |this, cx| {
                        if let Some(tree) = &mut this.file_tree {
                            tree.update_statuses(&root, result, cx);
                            cx.notify();
                        }
                    })
                    .ok();
                }
            });
            futures_util::future::join_all(reads).await;
            let Some(preview) = this.upgrade() else {
                return;
            };
            cx.update(|cx| {
                cx.with_window(preview.entity_id(), |window, cx| {
                    preview.update(cx, |this, cx| {
                        let Some(tree) = &this.file_tree else {
                            return;
                        };
                        // A commit can clear a diff without touching a watched file.
                        match tree.changes_error.clone() {
                            None => this.changes_settled(window, cx),
                            Some(error) if this.showing_changes() => {
                                this.stale = Some(
                                    format!("Couldn’t refresh; showing the last version. {error}")
                                        .into(),
                                );
                            }
                            Some(error) => {
                                if let Some(viewer) = &mut this.file_viewer
                                    && matches!(viewer.content, FileContent::LoadingChanges)
                                    && this.file_viewer_task.is_none()
                                {
                                    viewer.content = FileContent::ChangesError(error.into());
                                }
                            }
                        }
                    })
                });
                preview.update(cx, |this, cx| {
                    let Some(tree) = &mut this.file_tree else {
                        return;
                    };
                    cx.notify();
                    let again = std::mem::take(&mut tree.changes_again);
                    // Removing the task drops it, so it comes last but for the next read.
                    tree.changes_task = None;
                    if again {
                        this.refresh_changes(cx);
                    }
                });
            });
        }));
    }

    /// An agent wrote something in the project: reads the shown folders and their Git status
    /// again. Changes that arrive while one is waiting share it.
    pub(crate) fn project_files_changed(&mut self, cx: &mut Context<Self>) {
        let showing_changes = self.showing_changes();
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        if tree.agent_refresh.is_some() || (!tree.visible && !showing_changes) {
            return;
        }
        let data = self.data.clone();
        tree.agent_refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(super::FILE_WATCH_QUIET)
                .await;
            let Ok(folders) = this.update(cx, |this, _| {
                let tree = this.file_tree.as_ref();
                tree.map_or_else(Vec::new, |tree| {
                    tree.expanded
                        .iter()
                        .filter(|folder| !folder.as_os_str().is_empty())
                        .cloned()
                        .collect()
                })
            }) else {
                return;
            };
            let reads = folders.into_iter().map(|folder: PathBuf| {
                let data = data.clone();
                async move {
                    let entries = data.list_user_directory(None, folder.clone()).await;
                    (folder, entries)
                }
            });
            let listings = futures_util::future::join_all(reads).await;
            this.update(cx, |this, cx| {
                let Some(tree) = &mut this.file_tree else {
                    return;
                };
                for (folder, entries) in listings {
                    // A parent applied first may have removed this folder.
                    if let Ok(entries) = entries
                        && tree.entries.contains_key(&folder)
                    {
                        tree.insert_entries(folder, entries, cx);
                    }
                }
                // Removing the task drops it, so it comes last.
                tree.agent_refresh = None;
                this.refresh_changes(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn showing_changes(&self) -> bool {
        self.file_viewer
            .as_ref()
            .is_some_and(|viewer| matches!(viewer.content, FileContent::GitChanges(..)))
    }

    /// Shows all changes at once when Git has already named some; otherwise the next status
    /// read does.
    fn show_known_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = self
            .file_tree
            .as_ref()
            .is_some_and(|tree| tree.changed_paths().next().is_some());
        if known && !self.showing_changes() {
            self.show_changes(None, window, cx);
        }
    }

    pub(super) fn toggle_changes_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        tree.changes_only = !tree.changes_only;
        tree.reindex();
        if tree.changes_only {
            self.show_known_changes(window, cx);
            self.refresh_changes(cx);
        }
        cx.notify();
    }

    fn navigate_file_tree(
        &mut self,
        direction: NavigateFileTree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let tree = self.file_tree.as_ref()?;
        let rows = tree.rows.clone();
        let index = rows.iter().position(|(path, _, _)| {
            tree.row_focus
                .get(path)
                .is_some_and(|focus| focus.is_focused(window))
        })?;
        let (path, directory, depth) = rows.get(index)?;
        let expanded = tree.expanded.contains(path);
        let focusable = |(path, _, _): &TreeRow| tree.row_focus.contains_key(path);
        let next = match direction {
            NavigateFileTree::Up => rows.get(..index)?.iter().rposition(focusable),
            NavigateFileTree::Down => rows
                .iter()
                .enumerate()
                .skip(index + 1)
                .find(|(_, row)| focusable(row))
                .map(|(next, _)| next),
            NavigateFileTree::Right if *directory && !expanded => {
                self.toggle_directory(path.clone(), window, cx);
                return Some(());
            }
            NavigateFileTree::Right if *directory => rows
                .iter()
                .enumerate()
                .skip(index + 1)
                .take_while(|(_, (_, _, child_depth))| child_depth > depth)
                .find(|(_, row)| row.2 == depth + 1 && focusable(row))
                .map(|(next, _)| next),
            NavigateFileTree::Left if *directory && expanded => {
                self.toggle_directory(path.clone(), window, cx);
                return Some(());
            }
            NavigateFileTree::Left => tree.parent_row(path).and_then(|parent| {
                rows.iter()
                    .position(|(path, _, _)| path.as_path() == parent)
            }),
            NavigateFileTree::Right => None,
        };
        if let Some(next) = next
            && let Some((path, _, _)) = rows.get(next)
            && let Some(focus) = tree.row_focus.get(path)
        {
            focus.focus(window, cx);
            tree.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            cx.notify();
        }
        Some(())
    }

    /// One row of the virtual list.
    fn tree_row(
        &self,
        (path, is_directory, depth): TreeRow,
        tab_stop: Option<&FocusHandle>,
        tree_width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(tree) = &self.file_tree else {
            return div().into_any_element();
        };
        let theme = cx.hull_theme();
        let label = if path == tree.root {
            self.project_name.clone().unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
        } else {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let label = crate::format::without_control_and_bidi(&label);
        let status = tree.status(&path);
        let status_marker = status.map(git_status);
        let selected = self.file_viewer.as_ref().is_some_and(|viewer| {
            !is_directory && viewer.path == path && !matches!(viewer.content, FileContent::Browse)
        });
        let clicked = path.clone();
        let expanded = tree.expanded.contains(&path);
        let focus = tree.row_focus.get(&path);
        let mut tooltip = if focus.is_some() {
            path.to_string_lossy().into_owned()
        } else {
            "Unsupported file name".to_owned()
        };
        if let Some((_, label)) = status_marker {
            tooltip.push_str(" — Git status: ");
            tooltip.push_str(&label.to_lowercase());
        }
        // At narrow widths, keep a label slot even for deeply nested files.
        let indent = (depth as f32 * spacing::SM)
            .min((tree_width - ICON_SIZE_SM - ICON_SIZE - 4. * spacing::SM).max(0.));
        let menu_target = self.menu_target(tree, &path, is_directory);
        let row = crate::hull_row::HullRow::new(format!("project-file-{}", path.display()))
            .selected(selected)
            .interaction_feedback(focus.is_some())
            .filled_focus()
            .items_center()
            .w_auto()
            .ml(px(spacing::XXS + indent))
            .mr(px(spacing::XXS))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .h(px(FILE_TREE_ROW_HEIGHT))
            .flex_shrink_0()
            .justify_start()
            .pl(px(spacing::XXS))
            .pr(px(spacing::XS))
            .text_size(px(BODY_SIZE))
            .when(focus.is_none(), |row| row.text_color(theme.text_faint))
            .accessibility_label(tooltip.clone())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XXS))
                    .min_w_0()
                    .child(if is_directory {
                        div()
                            .flex_shrink_0()
                            .child(crate::components::DisclosureChevron::new(
                                gpui::ElementId::Name(
                                    format!("file-chevron-{}", path.display()).into(),
                                ),
                                expanded,
                                ICON_SIZE_SM,
                            ))
                            .into_any_element()
                    } else {
                        div().w(px(ICON_SIZE_SM)).flex_shrink_0().into_any_element()
                    })
                    .child(
                        Icon::new(if is_directory {
                            IconName::Folder
                        } else {
                            IconName::FileText
                        })
                        .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .ml(px(spacing::XXXS))
                            .min_w_0()
                            .truncate()
                            .child(label),
                    )
                    .when(tree.changes_only, |row| {
                        let folder = path
                            .parent()
                            .map(|parent| match parent.strip_prefix(&tree.root) {
                                Ok(relative) if !tree.root.as_os_str().is_empty() => {
                                    relative.to_string_lossy()
                                }
                                _ => parent.file_name().unwrap_or_default().to_string_lossy(),
                            })
                            .unwrap_or_default();
                        // The folder takes the space the file name leaves.
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(crate::theme::LABEL_SIZE))
                                .text_color(theme.text_muted)
                                .child(crate::format::without_control_and_bidi(&folder)),
                        )
                    })
                    .when_some(status_marker, |row, (marker, _)| {
                        row.child(
                            div()
                                .debug_selector(|| {
                                    format!(
                                        "file-status-{}",
                                        path.file_name().unwrap_or_default().display()
                                    )
                                })
                                .id(format!("project-file-status-{}", path.display()))
                                .ml_auto()
                                .flex_shrink_0()
                                .text_size(px(crate::theme::LABEL_SIZE))
                                .text_color(match status {
                                    Some(GitFileStatus::Modified) => theme.accent,
                                    Some(GitFileStatus::Added) => theme.status_running,
                                    Some(GitFileStatus::Deleted) => theme.status_error,
                                    _ => theme.text_muted,
                                })
                                .child(marker),
                        )
                    }),
            )
            .tooltip(tooltip)
            .when_some(focus, |row, focus| {
                let row_focus = focus.clone();
                let focus = focus.clone().tab_stop(tab_stop == Some(focus));
                row.track_focus(&focus)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(tree) = this
                            .file_tree
                            .as_ref()
                            .filter(|tree| this.active && tree.visible)
                        else {
                            return;
                        };
                        if tree.row_focus.get(&clicked) != Some(&row_focus)
                            || !tree.contains_visible_row(&clicked, is_directory)
                        {
                            return;
                        }
                        if is_directory {
                            this.toggle_directory(clicked.clone(), window, cx);
                        } else if tree.changes_only
                            || tree.status(&clicked) == Some(GitFileStatus::Deleted)
                        {
                            this.show_changes(Some(clicked.clone()), window, cx);
                        } else {
                            this.request_file(clicked.clone(), None, None, window, cx);
                        }
                    }))
            });
        match menu_target {
            Some(target) => div()
                .id(format!("project-file-menu-{}", path.display()))
                .w_full()
                .flex()
                .flex_col()
                .child(row)
                .context_menu({
                    let weak = cx.weak_entity();
                    move |menu, window, cx| {
                        file_menu(menu, &path, target.clone(), &weak, window, cx)
                    }
                })
                .into_any_element(),
            None => div()
                .w_full()
                .flex()
                .flex_col()
                .child(row)
                .into_any_element(),
        }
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
        let tree_width = self.file_panel_width(super::FileDivider::Tree, window);
        let mut body = div()
            .id("project-file-tree")
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(FILE_TREE_HEADER_HEIGHT))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.border)
                    .px(px(spacing::SM))
                    .pt(px(spacing::SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(BODY_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Files")
                    .child({
                        let count = tree.statuses.len();
                        let label = if count == 0 {
                            "Changes".to_owned()
                        } else {
                            format!("Changes {count}")
                        };
                        crate::components::action_button(
                            "show-changed-files",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Small,
                        )
                        .label(label.clone())
                        .accessibility_label(if tree.changes_only {
                            "Show all project files".to_owned()
                        } else {
                            format!("Show only changed files ({count})")
                        })
                        .selected(tree.changes_only)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.active {
                                this.toggle_changes_only(window, cx);
                            }
                        }))
                    }),
            );
        body = body.children(self.render_checkout(cx).filter(|_| tree.changes_only));
        let mut list = div()
            .id("project-file-tree-list")
            .key_context("ProjectFileTree")
            .flex_1()
            .min_h_0()
            .pt(px(spacing::XS))
            .flex()
            .flex_col()
            .on_action(
                cx.listener(|this, direction: &NavigateFileTree, window, cx| {
                    if this.navigate_file_tree(*direction, window, cx).is_some() {
                        window.prevent_default();
                    } else {
                        cx.propagate();
                    }
                }),
            );
        let tab_stop = tree
            .row_focus
            .values()
            .find(|focus| focus.is_focused(window))
            .or_else(|| {
                tree.rows
                    .iter()
                    .find_map(|(path, _, _)| tree.row_focus.get(path))
            })
            .cloned();
        let rows = tree.rows.clone();
        // An empty list would claim the panel and push the status below it to the bottom.
        if !rows.is_empty() {
            list = list.child(
                gpui::uniform_list(
                    "project-file-tree-rows",
                    rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|index| rows.get(index).cloned())
                            .map(|row| this.tree_row(row, tab_stop.as_ref(), tree_width, cx))
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .track_scroll(&tree.scroll),
            );
        }
        if tree.loading() {
            list = list.child(
                crate::components::loading_status(
                    "project-file-tree-loading",
                    "Loading files…",
                    cx,
                )
                .px(px(spacing::SM)),
            );
        }
        if let Some(error) = &tree.error {
            let retry = error.clone();
            let identity = tree.identity.clone();
            list = list.child(
                div()
                    .px(px(spacing::SM))
                    .child(
                        div()
                            .id("project-file-tree-error")
                            .role(gpui::Role::Status)
                            .aria_label("Couldn’t load project files.")
                            .child("Couldn’t load project files."),
                    )
                    .child(
                        crate::components::action_button(
                            "retry-project-files",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .label("Retry")
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if !this.active {
                                    return;
                                }
                                let Some(tree) = this.file_tree.as_mut().filter(|tree| {
                                    Rc::ptr_eq(&tree.identity, &identity)
                                        && tree.visible
                                        && !tree.loading()
                                        && tree
                                            .error
                                            .as_ref()
                                            .is_some_and(|current| Rc::ptr_eq(current, &retry))
                                }) else {
                                    return;
                                };
                                if retry.as_os_str().is_empty() {
                                    this.file_tree = None;
                                    this.open_project_files(window, cx);
                                } else {
                                    tree.expanded.remove(retry.as_ref());
                                    this.toggle_directory(retry.as_ref().clone(), window, cx);
                                }
                            },
                        )),
                    ),
            );
        } else if tree.changes_only
            && tree.statuses.is_empty()
            // An empty list means a clean checkout only once Git has answered.
            && self.project_folders.is_some()
            && tree.changes_task.is_none()
            && !tree.loading()
        {
            list = list.child(
                div()
                    .id("project-file-tree-clean")
                    .role(gpui::Role::Status)
                    .px(px(spacing::SM))
                    .pt(px(spacing::XS))
                    .text_size(px(crate::theme::BODY_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(match &tree.changes_error {
                        Some(error) => format!("Couldn’t read Git changes. {error}"),
                        None => "No uncommitted changes.".to_owned(),
                    }),
            );
        } else if tree.is_empty() && !tree.changes_only {
            list = list.child(
                div()
                    .px(px(spacing::SM))
                    .pt(px(spacing::XS))
                    .text_size(px(crate::theme::BODY_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child("No files in this project."),
            );
        }
        body = body.child(list);
        // The panel keeps its width and surface while the rows grow open from the top.
        div()
            .bg(theme.surface)
            .w(px(tree_width))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .child(crate::components::DisclosureReveal::new(
                "project-file-tree-reveal",
                body,
            ))
            .into_any_element()
    }
}

pub(super) fn git_status(status: GitFileStatus) -> (&'static str, &'static str) {
    match status {
        GitFileStatus::Modified => ("M", "Modified"),
        GitFileStatus::Added => ("A", "Added"),
        GitFileStatus::Deleted => ("D", "Deleted"),
        GitFileStatus::Untracked => ("?", "Untracked"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_root_tree_keeps_deleted_paths_below_their_project_root() {
        let root = PathBuf::new();
        let project = PathBuf::from("/project");
        let deleted = project.join("deleted.txt");
        let tree = FileTree {
            identity: Rc::new(()),
            root: root.clone(),
            expanded: BTreeSet::new(),
            entries: BTreeMap::new(),
            statuses: BTreeMap::from([(deleted, GitFileStatus::Deleted)]),
            changes_only: false,
            changes_error: None,
            changes_task: None,
            changes_again: false,
            agent_refresh: None,
            row_focus: BTreeMap::new(),
            rows: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            reads: BTreeMap::new(),
            error: None,
            visible: true,
        };
        let mut entries = vec![(project, true)];

        tree.merge_deleted_entries(&root, &mut entries);

        assert_eq!(entries.len(), 1);
    }

    #[gpui::test]
    async fn open_folders_show_an_agents_new_file_and_its_git_status(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::seat_view::tests::{SeatViewFocusHarness, catalog::scripted_model_fixture};
        use crate::test_wait::RealCondition as _;
        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().canonicalize().unwrap();
        std::fs::create_dir(folder.join("notes")).unwrap();
        let git = std::process::Command::new("/usr/bin/git")
            .args(["init", "--quiet"])
            .current_dir(&folder)
            .status()
            .unwrap();
        assert!(git.success());
        let executor = tokio::runtime::Runtime::new().unwrap();
        let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![]));
        let (runtime, data, target, seat, _) = scripted_model_fixture(&folder, &executor, provider);
        let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
            view: crate::seat_view::SeatView::new(
                data.host_data(),
                target,
                Some((data.clone(), seat)),
                window,
                cx,
            )
            .unwrap(),
        });
        let view = window.update(|_, cx| harness.read(cx).view.clone());
        let preview = window.update(|_, cx| view.read(cx).file_preview.clone());
        window.update(|window, cx| {
            preview.update(cx, |preview, cx| preview.open_project_files(window, cx))
        });
        let wait = std::time::Duration::from_secs(10);
        window
            .real_condition_for(&preview, wait, "project listing", |preview, _| {
                let tree = preview.file_tree.as_ref().unwrap();
                tree.entries.contains_key(&folder)
            })
            .await;
        window.update(|window, cx| {
            preview.update(cx, |preview, cx| {
                preview.toggle_directory(folder.join("notes"), window, cx)
            })
        });
        window
            .real_condition_for(&preview, wait, "folder listing", |preview, _| {
                preview.file_tree.as_ref().unwrap().reads.is_empty()
            })
            .await;

        let made = folder.join("notes/made-by-agent.md");
        std::fs::write(&made, "hello").unwrap();
        std::fs::write(folder.join("second.md"), "world").unwrap();
        // Finder's folder icon file: a name that costs only its own diff.
        std::fs::write(folder.join("Icon\r"), "").unwrap();
        preview.update(window, |preview, cx| preview.project_files_changed(cx));
        window
            .executor()
            .advance_clock(super::super::FILE_WATCH_QUIET);
        window
            .real_condition_for(
                &preview,
                wait,
                "the new file and its status",
                |preview, _| {
                    let tree = preview.file_tree.as_ref().unwrap();
                    tree.rows.iter().any(|(path, ..)| *path == made)
                        && tree.status(&made) == Some(GitFileStatus::Untracked)
                },
            )
            .await;
        window.update(|window, cx| {
            preview.update(cx, |preview, cx| {
                preview.show_changes(Some(made.clone()), window, cx)
            })
        });
        window
            .real_condition_for(&preview, wait, "both files in one diff", |preview, cx| {
                let viewer = preview.file_viewer.as_ref().unwrap();
                let FileContent::GitChanges(editor, ..) = &viewer.content else {
                    return false;
                };
                let text = editor.read(cx).value();
                preview.picked_change().as_ref() == Some(&made)
                    && text.contains("made-by-agent.md · Untracked\n@@")
                    && text.contains("second.md · Untracked\n@@")
                    && text.contains("Couldn’t show this diff. Invalid file path")
            })
            .await;
        // Change Git status without triggering a write to the watched file.
        std::fs::write(folder.join(".git/info/exclude"), "*.md\n").unwrap();
        preview.update(window, |preview, cx| preview.refresh_changes(cx));
        window
            .real_condition_for(
                &preview,
                wait,
                "clean diffs cleared",
                |preview, cx| match &preview.file_viewer.as_ref().unwrap().content {
                    FileContent::GitChanges(editor, ..) => {
                        preview.picked_change().is_none()
                            && !editor.read(cx).value().contains(".md")
                    }
                    content => matches!(content, FileContent::Browse),
                },
            )
            .await;
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }
}
