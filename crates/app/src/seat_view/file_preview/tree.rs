use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    rc::Rc,
};

use gpui::{
    Context, FocusHandle, IntoElement, ParentElement, ScrollStrategy, Styled, Task,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, Selectable as _,
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::assets::IconName;
use hull_runtime::{GitFileChange, GitFileStatus};

use super::{FileContent, FilePreview, FilePreviewEvent, FileViewer};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, ICON_SIZE_SM, INLINE_ICON_SIZE, spacing};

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
            }
            Err(error) => {
                tracing::warn!(%error, "could not refresh Git changes");
                self.changes_error = Some(error);
            }
        }
        self.reindex();
    }

    /// Where `path` sits among the changed files, in list order, and how many there are.
    pub(super) fn change_position(&self, path: &std::path::Path) -> (Option<usize>, usize) {
        let index = self.statuses.keys().position(|changed| changed == path);
        (index, self.statuses.len())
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
        tree.changes_error = None;
        tree.row_focus.clear();
        tree.reads.clear();
        tree.reindex();
        tree.error = None;
        let data = self.data.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = async {
                let folders = data.seat_folders(project).await?;
                let (root, entries, changes) = if folders.is_multiple() {
                    let folder_rows = folders.folders().map(|folder| (folder.root.clone(), true));
                    let mut changes = Vec::new();
                    for folder in folders.folders() {
                        let root = folder.root.clone();
                        changes.push((root.clone(), data.git_file_changes(root).await));
                    }
                    (PathBuf::new(), folder_rows.collect(), changes)
                } else {
                    let root = folders.root().to_path_buf();
                    let entries = data.list_user_directory(None, root.clone()).await?;
                    let changes = vec![(root.clone(), data.git_file_changes(root.clone()).await)];
                    (root, entries, changes)
                };
                Ok::<_, String>((folders, root, entries, changes))
            }
            .await;
            this.update(cx, |this, cx| {
                if let Some(tree) = &mut this.file_tree {
                    tree.reads.remove(&PathBuf::new());
                    match result {
                        Ok((folders, root, entries, changes)) => {
                            tree.expanded.insert(root.clone());
                            if !folders.is_multiple() {
                                tree.row_focus.insert(root.clone(), cx.focus_handle());
                            }
                            tree.root = root.clone();
                            for (status_root, result) in changes {
                                tree.update_statuses(&status_root, result, cx);
                            }
                            tree.insert_entries(root, entries, cx);
                            if let Some(viewer) = &mut this.file_viewer
                                && matches!(viewer.content, FileContent::Browse)
                            {
                                viewer.path = folders.root().to_path_buf();
                            }
                            this.project_folders = Some(folders);
                        }
                        Err(_) => tree.error = Some(Rc::new(PathBuf::new())),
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

    /// A project folder row's context menu: Reveal in Finder, and Remove from Project for a folder
    /// added beside the registered root.
    fn folder_menu(
        &self,
        root: &std::path::Path,
        path: &std::path::Path,
        cx: &Context<Self>,
    ) -> Option<impl Fn(PopupMenu) -> PopupMenu + 'static> {
        let folders = self.project_folders.as_ref()?;
        let folder = folders
            .folders()
            .find(|folder| root.as_os_str().is_empty() && folder.root == path)?;
        let removable = folder.root != folders.root();
        let (name, reveal) = (folder.name.clone(), folder.root.clone());
        let weak = cx.entity().downgrade();
        Some(move |popup: PopupMenu| {
            let reveal = reveal.clone();
            let popup = popup.item(
                PopupMenuItem::new("Reveal in Finder")
                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
            );
            if !removable {
                return popup;
            }
            let (weak, name) = (weak.clone(), name.clone());
            popup.item(
                PopupMenuItem::new("Remove from Project").on_click(move |_, window, cx| {
                    let window = window.window_handle();
                    // The view may already be closed.
                    weak.update(cx, |this, cx| {
                        this.remove_project_folder(name.clone(), window, cx);
                    })
                    .ok();
                }),
            )
        })
    }

    fn remove_project_folder(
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
        if let Some(folder) = self.file_viewer.as_ref().and_then(|v| v.path.parent())
            && self
                .file_tree
                .as_ref()
                .is_some_and(|tree| tree.entries.contains_key(folder))
        {
            self.read_directory(folder.to_owned(), window, cx);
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
            let changes = if result.is_ok() {
                Some(data.git_file_changes(read_path.clone()).await)
            } else {
                None
            };
            this.update_in(cx, |this, _, cx| {
                if let Some(tree) = &mut this.file_tree {
                    tree.reads.remove(&read_path);
                    if let Some(changes) = changes {
                        tree.update_statuses(&read_path, changes, cx);
                    }
                    match result {
                        Err(_) if has_deleted && !tree.entries.contains_key(&read_path) => {
                            tree.insert_entries(read_path, Vec::new(), cx)
                        }
                        Ok(entries) => tree.insert_entries(read_path, entries, cx),
                        // Keep what an earlier read showed; only a first read has nothing to show.
                        Err(_) if tree.entries.contains_key(&read_path) => {}
                        Err(_) => tree.error = Some(Rc::new(read_path)),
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
    fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(folders), Some(tree)) = (&self.project_folders, &mut self.file_tree) else {
            return;
        };
        tree.changes_error = None;
        let roots: Vec<PathBuf> = folders
            .folders()
            .map(|folder| folder.root.clone())
            .collect();
        let data = self.data.clone();
        tree.changes_task = Some(cx.spawn(async move |this, cx| {
            for root in roots {
                let result = data.git_file_changes(root.clone()).await;
                this.update(cx, |this, cx| {
                    if let Some(tree) = &mut this.file_tree {
                        tree.update_statuses(&root, result, cx);
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    pub(super) fn toggle_changes_only(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        tree.changes_only = !tree.changes_only;
        tree.reindex();
        if tree.changes_only {
            self.refresh_changes(cx);
        }
        cx.notify();
    }

    /// Opens the diff of the next (`1`) or previous (`-1`) changed file, keeping the tree and its
    /// scroll in place so the user never loses where they were.
    pub(super) fn step_change(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(tree), Some(viewer)) = (&self.file_tree, &self.file_viewer) else {
            return;
        };
        let (index, _) = tree.change_position(&viewer.path);
        let target = index.map_or(0, |index| index.saturating_add_signed(delta));
        let Some(path) = tree.statuses.keys().nth(target).cloned() else {
            return;
        };
        if tree.changes_only {
            tree.scroll.scroll_to_item(target, ScrollStrategy::Nearest);
        }
        self.request_git_diff(path, window, cx);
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
            viewer.path == path && !matches!(viewer.content, FileContent::Browse)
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
            .min((tree_width - ICON_SIZE_SM - INLINE_ICON_SIZE - 4. * spacing::SM).max(0.));
        let folder_menu = self.folder_menu(&tree.root, &path, cx);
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
                        .size(px(INLINE_ICON_SIZE))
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
                            this.request_git_diff(clicked.clone(), window, cx);
                        } else {
                            this.request_file(clicked.clone(), None, window, cx);
                        }
                    }))
            });
        match folder_menu {
            Some(menu) => div()
                .id(format!("project-folder-menu-{}", path.display()))
                .w_full()
                .flex()
                .flex_col()
                .child(row)
                .context_menu(move |popup, _, _| menu(popup))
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
                            crate::components::ActionVariant::Quiet,
                            crate::components::ActionSize::Small,
                        )
                        .label(label.clone())
                        .accessibility_label(if tree.changes_only {
                            "Show all project files".to_owned()
                        } else {
                            format!("Show only changed files ({count})")
                        })
                        .selected(tree.changes_only)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.active {
                                this.toggle_changes_only(cx);
                            }
                        }))
                    }),
            );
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
        } else if tree.changes_only && tree.statuses.is_empty() {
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
    use crate::seat_view::SeatView;
    use gpui::InputEvent as _;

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
    fn collapsed_tree_child_cannot_activate_from_previous_frame(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let scratch = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let (runtime, data, target, seat, _) =
            crate::seat_view::tests::catalog::scripted_model_fixture(
                scratch.path(),
                &executor,
                std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![])),
            );
        let (harness, window) =
            cx.add_window_view(|window, cx| crate::seat_view::tests::SeatViewFocusHarness {
                view: SeatView::new(
                    data.host_data(),
                    target,
                    Some((data.clone(), seat)),
                    window,
                    cx,
                )
                .unwrap(),
            });
        let view = window.update(|_, cx| harness.read(cx).view.read(cx).file_preview.clone());
        window.simulate_resize(gpui::size(px(760.), px(480.)));
        let root = scratch.path().canonicalize().unwrap();
        let branch = root.join("branch");
        let child = branch.join("child");
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                let mut tree = FileTree {
                    identity: Rc::new(()),
                    root: root.clone(),
                    expanded: BTreeSet::from([root.clone(), branch.clone()]),
                    entries: BTreeMap::new(),
                    statuses: BTreeMap::new(),
                    changes_only: false,
                    changes_error: None,
                    changes_task: None,
                    row_focus: BTreeMap::new(),
                    rows: Rc::default(),
                    scroll: UniformListScrollHandle::new(),
                    reads: BTreeMap::new(),
                    error: None,
                    visible: true,
                };
                tree.insert_entries(root.clone(), vec![(branch.clone(), true)], cx);
                tree.insert_entries(branch.clone(), vec![(child.clone(), true)], cx);
                tree.insert_entries(child.clone(), vec![], cx);
                view.file_tree = Some(tree);
                view.file_viewer = Some(FileViewer {
                    path: root.clone(),
                    lines: None,
                    content: FileContent::Browse,
                });
                cx.notify();
            });
            // The tree reveal mounts closed; with reduced motion the second frame is fully open.
            cx.set_reduce_motion(true);
            // The virtual list measures its rows on the first frame and sizes itself on the next.
            for _ in 0..3 {
                window.draw(cx).clear(cx);
            }
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.visible() && item.label() == child.to_str())
                .expect("child row mounted")
                .bounds()
                .center();
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    modifiers: gpui::Modifiers::default(),
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |view, cx| {
                view.toggle_directory(branch.clone(), window, cx)
            });
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    modifiers: gpui::Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            let tree = view.read(cx).file_tree.as_ref().unwrap();
            assert!(!tree.expanded.contains(&branch));
            assert!(
                !tree.expanded.contains(&child),
                "hidden child activated from the previous frame"
            );
        });
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[gpui::test]
    async fn project_files_show_each_folder_by_name_and_follow_a_removed_folder(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::seat_view::tests::catalog;
        use gpui::size;

        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::TempDir::new().unwrap();
        let elsewhere = tempfile::TempDir::new().unwrap();
        let api = elsewhere.path().canonicalize().unwrap().join("api");
        std::fs::create_dir(&api).unwrap();
        std::fs::write(api.join("README.md"), "api readme").unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let (runtime, data, target, seat, _) = catalog::scripted_model_fixture(
            root.path(),
            &executor,
            std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![])),
        );
        let project = target.project.unwrap();
        executor
            .block_on(runtime.add_project_folder(project, api.clone()))
            .unwrap();
        let (view, window) = catalog::mount_catalog_view(cx, data, target, seat);
        window.simulate_resize(size(px(1280.), px(800.)));
        let preview = window.update(|window, cx| {
            let preview = view.read(cx).file_preview.clone();
            preview.update(cx, |preview, cx| preview.open_project_files(window, cx));
            preview
        });
        let folders = |preview: &FilePreview| {
            preview
                .file_tree
                .as_ref()
                .filter(|tree| tree.reads.is_empty())
                .and_then(|tree| tree.entries.get(&tree.root))
                .map(|rows| {
                    rows.iter()
                        .map(|(path, _)| path.clone())
                        .collect::<Vec<_>>()
                })
        };
        let registered = root.path().canonicalize().unwrap();
        window
            .condition(&preview, |preview, _| {
                folders(preview).is_some_and(|rows| rows.len() == 2)
            })
            .await;
        window.update(|window, cx| {
            assert_eq!(
                folders(preview.read(cx)).unwrap(),
                [registered.clone(), api.clone()],
                "the registered root comes first, then the added folder"
            );
            cx.set_reduce_motion(true);
            for _ in 0..3 {
                window.draw(cx).clear(cx);
            }
            let labels = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect::<Vec<_>>();
            assert!(
                labels.iter().any(|label| label == api.to_str().unwrap()),
                "the api folder is a root row: {labels:?}"
            );
            preview.update(cx, |preview, cx| {
                preview.request_file(PathBuf::from("api/README.md"), None, window, cx);
            });
        });
        window
            .condition(&preview, |preview, _| {
                preview
                    .file_viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.path == api.join("README.md"))
            })
            .await;
        window.update(|_, cx| {
            let preview = preview.read(cx);
            assert_eq!(
                preview.file_viewer_subtitle(preview.file_viewer.as_ref().unwrap()),
                "api",
                "the viewer names the file's folder"
            );
        });
        executor
            .block_on(runtime.remove_project_folder(project, "api".into()))
            .unwrap();
        window
            .condition(&preview, |preview, _| {
                folders(preview).is_some_and(|rows| !rows.contains(&api))
            })
            .await;
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }
}
