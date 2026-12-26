use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    Context, Entity, FocusHandle, Focusable as _, Image, ImageFormat, IntoElement, RenderImage,
    Styled, StyledImage, Task, Window, div, img, prelude::*, px,
};
use gpui_component::{
    Disableable as _, Icon, Selectable as _,
    button::Button,
    input::{
        Copy, Editor, EditorState, GutterDecoration, LineDecoration, LineDecorationProvider,
        SelectAll, TextDecoration, TextDecorationCollection,
    },
    menu::{ContextMenuExt as _, PopupMenu},
    tooltip::Tooltip,
};
use gpui_kit::{
    TestSupportExt as _,
    assets::IconName,
    base::{
        Theme as PreviewTheme,
        text::{TextView, TextViewStyle},
    },
};
use hull_runtime::GitFileStatus;

use crate::runtime_data::RuntimeHostData;
use crate::transcript::links::CitedLines;
use file_menu::{MenuTarget, file_menu};
use resize::FileDivider;
pub(crate) use tree::file_tree_bindings;

mod file_menu;
mod pdf;
mod resize;
#[cfg(test)]
mod tests;
mod tree;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_HEIGHT, ICON_SIZE, META_SIZE, spacing,
};

const FILE_VIEWER_HEADER_HEIGHT: f32 = 56.0;
const FILE_VIEWER_HEADER_ICON_RADIUS: f32 = 7.0;
const FILE_VIEWER_RETRY_GAP: f32 = 11.0;
const FILE_VIEWER_RETRY_WIDTH: f32 = 64.0;
const FILE_VIEWER_SOURCE_LINE_HEIGHT: f32 = 20.0;
const FILE_VIEWER_MARKDOWN_LINE_HEIGHT: f32 = 22.0;
const FILE_VIEWER_MARKDOWN_MAX_WIDTH: f32 = 560.0;
const CITED_BAND_ALPHA: f32 = 0.12;
const CITED_MARKER_WIDTH: f32 = 2.0;
const CITED_LINES_ABOVE: usize = 3;
const FILE_VIEWER_STATUS_ICON_SIZE: f32 = 24.0;
const FILE_VIEWER_STATUS_LINE_HEIGHT: f32 = 17.0;
const PDF_PAGER_HEIGHT: f32 = 48.0;

gpui::actions!(hull_pdf_viewer, [PreviousPdfPage, NextPdfPage]);

pub(crate) fn pdf_viewer_bindings() -> [gpui::KeyBinding; 4] {
    [
        gpui::KeyBinding::new("left", PreviousPdfPage, Some("PdfViewer")),
        gpui::KeyBinding::new("pageup", PreviousPdfPage, Some("PdfViewer")),
        gpui::KeyBinding::new("right", NextPdfPage, Some("PdfViewer")),
        gpui::KeyBinding::new("pagedown", NextPdfPage, Some("PdfViewer")),
    ]
}

pub(super) enum FileContent {
    Browse,
    Loading,
    Markdown(gpui::SharedString),
    Source(Entity<EditorState>),
    /// The diff, whether it was cut short, and the colouring of its removed lines.
    GitChanges(Entity<EditorState>, bool, TextDecorationCollection),
    Image(Entity<Arc<Image>>),
    Pdf(PdfPages),
    Unsupported,
    /// Why the file could not be read or resolved; the pointer identifies this failure for Retry.
    Error(Arc<str>),
    ResolutionError(Arc<str>),
}

/// A watcher on the folder of the open file and the task that turns its events into refreshes.
struct FileWatch {
    _watcher: notify::RecommendedWatcher,
    _task: Task<()>,
}

/// A save is often several events (write, rename, attribute change); one refresh follows them.
const FILE_WATCH_QUIET: std::time::Duration = std::time::Duration::from_millis(150);

/// What a refresh read, compared with the version on screen.
enum Reread {
    Same,
    Pdf(u64, Arc<pdf::PdfDocument>),
    Bytes(u64, Vec<u8>),
}

pub(super) struct PdfPages {
    document: Arc<pdf::PdfDocument>,
    /// The 1-based page shown, or being rendered to replace `image`.
    page: usize,
    /// The drawn page, or `None` when that page failed to render.
    image: Option<Arc<RenderImage>>,
}

const FILE_VIEWER_WIDTH: f32 = 440.0;
const FILE_TREE_WIDTH: f32 = 184.0;

pub(crate) enum FilePreviewEvent {
    BrowserVisibilityChanged,
    /// The branch row's button was pressed.
    AskSeat(GitStep),
}

impl gpui::EventEmitter<FilePreviewEvent> for FilePreview {}

/// The Git step a checkout is ready for. The seat does the work when asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GitStep {
    Commit,
    Push,
    OpenPullRequest,
}

impl GitStep {
    fn label(self) -> &'static str {
        match self {
            Self::Commit => "Commit",
            Self::Push => "Push",
            Self::OpenPullRequest => "Open pull request",
        }
    }

    /// The message the seat receives, shown in its chat as the user's.
    pub(crate) fn request(self) -> &'static str {
        match self {
            Self::Commit => "Commit the uncommitted changes.",
            Self::Push => "Push this branch.",
            Self::OpenPullRequest => "Open a pull request for this branch.",
        }
    }
}

/// The seat's branch as Project files shows it above the changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CheckoutRow {
    pub branch: gpui::SharedString,
    pub unpushed: usize,
    pub step: Option<GitStep>,
}

/// The read-only file panel a seat chat or the Inbox shows beside its own content.
pub(crate) struct FilePreview {
    data: RuntimeHostData,
    origin: Option<(hull_core::ProjectId, hull_core::SeatId)>,
    checkout: Option<CheckoutRow>,
    /// The project's name, shown for files at the project root.
    project_name: Option<String>,
    /// Whether the host is the visible destination; hidden hosts ignore stale clicks.
    active: bool,
    /// The host's main control, focused on close when the opener's focus is gone.
    host_focus: FocusHandle,
    /// The narrowest the host's own content may be beside the panel.
    host_min_width: f32,
    file_viewer: Option<FileViewer>,
    closing: Option<Closing>,
    /// The project folder the viewer names files from, once a link or the file tree resolved it.
    project_folders: Option<hull_core::ProjectFolders>,
    file_viewer_task: Option<Task<()>>,
    /// A hash of the bytes the open file was drawn from, to tell a real change from a no-op save.
    loaded: Option<(PathBuf, u64)>,
    /// Visited bounded text pages; this avoids re-scanning a large file to find Previous.
    text_pages: Vec<TextPage>,
    text_page: Option<usize>,
    text_identity: Option<hull_runtime::UserConfirmedFileIdentity>,
    /// A folder event arrived while the first read was still in flight.
    refresh_after_initial_load: bool,
    reload_task: Option<Task<()>>,
    /// Why the open file could not be re-read, while its last readable version stays drawn.
    stale: Option<Arc<str>>,
    /// Observes the open file's folder for its saves; dropped with the viewer.
    file_watch: Option<FileWatch>,
    file_tree: Option<tree::FileTree>,
    project_folders_task: Option<Task<()>>,
    file_request_task: Option<Task<()>>,
    file_viewer_focus: Option<FocusHandle>,
    file_panel_focus: FocusHandle,
    file_viewer_resize_focus: FocusHandle,
    file_tree_resize_focus: FocusHandle,
    file_viewer_resize_owner: Rc<()>,
    file_viewer_width: f32,
    /// Width of the host pane plus the panel from the last paint.
    pane_width: std::cell::Cell<f32>,
    file_tree_width: f32,
}

/// A panel that is shutting: the viewer and tree it showed, kept only so they can be drawn
/// shrinking with no interaction. It drops as soon as the split has closed or a file opens.
struct Closing {
    viewer: FileViewer,
    tree: Option<tree::FileTree>,
    /// Whether the split has been drawn open since this was kept. A panel handed over by another
    /// view starts its close from fully open, one frame after that first draw.
    started: bool,
}

pub(super) struct FileViewer {
    pub(super) path: PathBuf,
    /// Saved Delivered evidence must not offer destructive file actions.
    pub(super) saved_evidence: bool,
    /// The lines a link cited, kept so a retry reopens at them.
    pub(super) lines: Option<CitedLines>,
    pub(super) content: FileContent,
}

struct TextPage {
    offset: u64,
    next: Option<u64>,
    first_line: usize,
    last_line: usize,
    ends_with_newline: bool,
}

impl TextPage {
    fn new(page: &hull_runtime::UserConfirmedFilePage, first_line: usize) -> Self {
        Self {
            offset: page.offset,
            next: page.next_offset,
            first_line,
            last_line: (first_line + text_page_line_count(&page.bytes)).saturating_sub(1),
            ends_with_newline: page.bytes.last() == Some(&b'\n'),
        }
    }

    /// The line the page after this one starts at.
    fn next_first_line(&self) -> usize {
        self.last_line + usize::from(self.ends_with_newline)
    }

    /// The cited lines this page shows, numbered within the page.
    fn cited_lines(&self, cited: &CitedLines) -> Option<CitedLines> {
        cited_lines_in_page(cited, self.first_line, self.last_line)
    }
}

impl FilePreview {
    pub(crate) fn request_work_evidence(
        &mut self,
        data: crate::runtime_data::RuntimeProjectData,
        selection: hull_core::WorkEvidenceArtifactSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_open_file_state();
        self.file_viewer = Some(FileViewer {
            path: PathBuf::from("Saved evidence"),
            saved_evidence: true,
            lines: None,
            content: FileContent::Loading,
        });
        self.focus_file_preview(window, cx);
        // Replacing or clearing `file_viewer_task` cancels this load.
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match data.work_evidence_file(selection).await {
                Ok((path, artifact, bytes)) => {
                    let display_path = evidence_display_path(&path, artifact.media_type.as_deref());
                    let file =
                        ReadFile::parse(&display_path, bytes, cx.background_executor()).await;
                    Some((path, display_path, file))
                }
                Err(_) => None,
            };
            this.update_in(cx, |this, window, cx| {
                // The panel may have closed, or shown the file tree, while this loaded.
                if !this.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.saved_evidence && matches!(viewer.content, FileContent::Loading)
                }) {
                    return;
                }
                let (path, content) = match result {
                    Some((path, display_path, file)) => {
                        let content = file.content(&display_path, 1, None, true, window, cx);
                        (Some(path), content)
                    }
                    None => (
                        None,
                        FileContent::Error("The saved evidence is unavailable.".into()),
                    ),
                };
                if let Some(viewer) = &mut this.file_viewer {
                    if let Some(path) = path {
                        viewer.path = path;
                    }
                    viewer.content = content;
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
    pub(crate) fn new(
        data: RuntimeHostData,
        origin: Option<(hull_core::ProjectId, hull_core::SeatId)>,
        project_name: Option<String>,
        host_focus: FocusHandle,
        host_min_width: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            data,
            origin,
            checkout: None,
            project_name,
            active: true,
            host_focus,
            host_min_width,
            file_viewer: None,
            closing: None,
            project_folders: None,
            file_viewer_task: None,
            loaded: None,
            text_pages: Vec::new(),
            text_page: None,
            text_identity: None,
            refresh_after_initial_load: false,
            reload_task: None,
            stale: None,
            file_watch: None,
            file_tree: None,
            project_folders_task: None,
            file_request_task: None,
            file_viewer_focus: None,
            file_panel_focus: cx.focus_handle().tab_stop(true),
            file_viewer_resize_focus: cx.focus_handle().tab_stop(true),
            file_tree_resize_focus: cx.focus_handle().tab_stop(true),
            file_viewer_resize_owner: Rc::new(()),
            file_viewer_width: FILE_VIEWER_WIDTH,
            pane_width: std::cell::Cell::default(),
            file_tree_width: FILE_TREE_WIDTH,
        }
    }

    pub(crate) fn origin(&self) -> Option<(hull_core::ProjectId, hull_core::SeatId)> {
        self.origin
    }

    pub(crate) fn is_open(&self) -> bool {
        self.file_viewer.is_some()
    }

    pub(crate) fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// Points the panel at another project or seat, closing whatever it showed.
    pub(crate) fn retarget(
        &mut self,
        data: RuntimeHostData,
        origin: Option<(hull_core::ProjectId, hull_core::SeatId)>,
        project_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.data = data;
        self.origin = origin;
        self.project_name = project_name;
        self.reset_panel();
        cx.notify();
    }

    pub(super) fn reset_panel(&mut self) {
        self.file_request_task = None;
        self.clear_open_file_state();
        self.project_folders_task = None;
        self.file_tree = None;
        self.file_viewer = None;
        self.closing = None;
        self.project_folders = None;
        self.file_viewer_resize_owner = Rc::new(());
        self.file_viewer_focus = None;
    }

    fn clear_open_file_state(&mut self) {
        self.file_viewer_task = None;
        self.reload_task = None;
        self.loaded = None;
        self.text_page = None;
        self.text_pages.clear();
        self.text_identity = None;
        self.refresh_after_initial_load = false;
        self.stale = None;
        self.file_watch = None;
    }

    pub(crate) fn request_file(
        &mut self,
        path: PathBuf,
        lines: Option<CitedLines>,
        fragment: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let origin = self.origin;
        let focus = window.focused(cx);
        drop(self.file_request_task.take());
        self.file_request_task = Some(cx.spawn_in(window, async move |this, cx| {
            let (result, folders) = data.resolve_seat_path(origin, path.clone()).await;
            let folder = result.as_ref().ok().cloned();
            let is_folder = cx
                .background_spawn(async move { folder.is_some_and(|path| path.is_dir()) })
                .await;
            // The seat or window can close while the project root is loading.
            this.update_in(cx, |this, window, cx| {
                if is_folder && let Ok(directory) = &result {
                    crate::transcript::links::open_external_file(directory.clone(), window, cx);
                    return;
                }
                if let Ok(resolved) = &result
                    && crate::transcript::links::is_html_path(resolved)
                {
                    crate::transcript::links::open_html(resolved, fragment.as_deref(), window, cx);
                    return;
                }
                this.project_folders = folders;
                if this.file_viewer.is_none() && this.file_viewer_focus.is_none() {
                    this.file_viewer_focus = focus;
                }
                match result {
                    Ok(resolved)
                        if resolved.to_str().is_some_and(|label| {
                            crate::format::without_control_and_bidi(label) == label
                        }) =>
                    {
                        this.open_confirmed_file(resolved, lines, window, cx)
                    }
                    result => {
                        let reason = result
                            .err()
                            .unwrap_or_else(|| "the path is not displayable".into());
                        drop(this.file_viewer_task.take());
                        this.file_viewer = Some(FileViewer {
                            path,
                            saved_evidence: false,
                            lines,
                            content: FileContent::ResolutionError(reason.into()),
                        });
                        this.focus_file_preview(window, cx);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    fn request_git_diff(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self
            .file_tree
            .as_ref()
            .and_then(|tree| tree.git_root_for(&path))
        else {
            return;
        };
        self.file_request_task = None;
        self.clear_open_file_state();
        self.file_viewer = Some(FileViewer {
            path: path.clone(),
            saved_evidence: false,
            lines: None,
            content: FileContent::Loading,
        });
        self.watch_open_file(&path, window, cx);
        self.focus_file_preview(window, cx);
        let data = self.data.clone();
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data.git_file_diff(root, path.clone()).await;
            this.update_in(cx, |this, window, cx| {
                if this.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path == path && matches!(viewer.content, FileContent::Loading)
                }) {
                    let content = match result {
                        Ok(Some(diff)) => git_diff_content(diff.text, diff.truncated, window, cx),
                        Ok(None) => FileContent::Error("No uncommitted changes were found.".into()),
                        Err(reason) => FileContent::Error(reason.into()),
                    };
                    if let Some(viewer) = &mut this.file_viewer {
                        viewer.content = content;
                    }
                    if std::mem::take(&mut this.refresh_after_initial_load) {
                        this.refresh_open_file(window, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn open_confirmed_file(
        &mut self,
        path: PathBuf,
        lines: Option<CitedLines>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A finished refresh for the previous file must not replace this new viewer.
        self.clear_open_file_state();
        self.file_viewer = Some(FileViewer {
            path: path.clone(),
            saved_evidence: false,
            lines: lines.clone(),
            content: FileContent::Loading,
        });
        let data = self.data.clone();
        self.watch_open_file(&path, window, cx);
        self.focus_file_preview(window, cx);
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = if is_complete_format(&path) {
                data.read_user_confirmed_file(path.clone())
                    .await
                    .map(|bytes| (bytes, None))
            } else {
                let first_line = lines.as_ref().map_or(1, |lines| *lines.start());
                let page = if lines.is_some() {
                    data.read_user_confirmed_file_page_at_line(path.clone(), first_line)
                        .await
                } else {
                    data.read_user_confirmed_file_page(path.clone(), 0).await
                };
                page.map(|page| {
                    let text_page = TextPage::new(&page, first_line);
                    (page.bytes, Some((text_page, page.identity)))
                })
            };
            let hash = result.as_ref().ok().and_then(|(bytes, page)| {
                page.as_ref()
                    .is_none_or(|(page, _)| page.next.is_none())
                    .then(|| bytes_hash(bytes))
            });
            // A bare name an agent wrote may sit outside the folder it was joined to.
            let result = match result {
                Err(reason) => {
                    let missing = path.clone();
                    let missing = cx
                        .background_spawn(async move {
                            std::fs::symlink_metadata(&missing)
                                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                        })
                        .await;
                    Err(if missing {
                        format!(
                            "Nothing is at {}. If an agent named this file, ask it for the full path.",
                            path.display()
                        )
                    } else {
                        reason
                    })
                }
                ok => ok,
            };
            let result = match result {
                Ok((bytes, page)) => Ok((ReadFile::parse(&path, bytes, cx.background_executor()).await, page)),
                Err(reason) => Err(reason),
            };
            // The seat or window may close before the read finishes.
            this.update_in(cx, |this, window, cx| {
                if this.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path == path && matches!(viewer.content, FileContent::Loading)
                }) {
                    this.loaded = hash.map(|hash| (path.clone(), hash));
                    let content = match result {
                        Ok((file, page)) => {
                            let first_line = page.as_ref().map_or(1, |(page, _)| page.first_line);
                            let content_lines = match &page {
                                Some((page, _)) => lines.as_ref().and_then(|cited| page.cited_lines(cited)),
                                None => lines.clone(),
                            };
                            // A Markdown renderer can hide incomplete constructs at a chunk
                            // boundary, so only a whole file renders.
                            let render_markdown =
                                page.as_ref().is_none_or(|(page, _)| page.next.is_none());
                            let content = file.content(
                                &path,
                                first_line,
                                content_lines,
                                render_markdown,
                                window,
                                cx,
                            );
                            // Binary and image pages have no lines to page through.
                            if let Some((page, identity)) =
                                page.filter(|_| matches!(content, FileContent::Source(_)))
                            {
                                this.stale = None;
                                // A page from a cited line can page back even when it ends the file.
                                if page.next.is_some() || page.offset > 0 {
                                    this.text_pages = vec![page];
                                    this.text_page = Some(0);
                                    this.text_identity = Some(identity);
                                }
                            }
                            content
                        }
                        Err(reason) => FileContent::Error(reason.into()),
                    };
                    if let Some(viewer) = &mut this.file_viewer {
                        viewer.content = content;
                    }
                    if std::mem::take(&mut this.refresh_after_initial_load) {
                        this.refresh_open_file(window, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Wakes `refresh_open_file` once per burst of changes to `path`, saved in place or replaced.
    /// The folder is watched, not the file, because an atomic save swaps the file itself.
    fn watch_open_file(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use notify::Watcher as _;
        self.file_watch = None;
        let Some(folder) = path.parent() else {
            return;
        };
        let (wake, mut woken) = tokio::sync::watch::channel(None::<String>);
        let name = path.file_name().map(std::ffi::OsString::from);
        let watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event)
                    if !event.kind.is_access()
                        && event
                            .paths
                            .iter()
                            .any(|path| path.file_name() == name.as_deref()) =>
                {
                    // Mark a save without overwriting a pending watcher failure.
                    wake.send_modify(|_| {});
                }
                Ok(_) => {}
                Err(error) => {
                    wake.send_modify(|failure| *failure = Some(error.to_string()));
                }
            })
            .and_then(|mut watcher| {
                watcher.watch(folder, notify::RecursiveMode::NonRecursive)?;
                Ok(watcher)
            });
        let watcher = match watcher {
            Ok(watcher) => watcher,
            Err(error) => {
                tracing::warn!(%error, "could not watch the open file");
                self.stale =
                    Some(format!("Saves to this file won’t appear on their own ({error}).").into());
                return;
            }
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            while woken.changed().await.is_ok() {
                cx.background_executor().timer(FILE_WATCH_QUIET).await;
                let failure = woken.borrow_and_update().clone();
                if this
                    .update_in(cx, |this, window, cx| match failure.as_ref() {
                        Some(error) => {
                            this.file_watch = None;
                            this.stale = Some(
                                format!("Saves to this file won’t appear on their own ({error}).")
                                    .into(),
                            );
                            cx.notify();
                        }
                        None => this.refresh_open_file(window, cx),
                    })
                    .is_err()
                {
                    break;
                }
                if failure.is_some() {
                    break;
                }
            }
        });
        self.file_watch = Some(FileWatch {
            _watcher: watcher,
            _task: task,
        });
    }

    /// Re-reads the open file and redraws it in place only when its bytes differ, keeping the
    /// reading position, selection, PDF page and focus. A failed read keeps the last version
    /// drawn and marks it stale until a read succeeds.
    pub(crate) fn refresh_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_file_directory(window, cx);
        if let Some(path) = self.file_viewer.as_ref().and_then(|viewer| {
            matches!(viewer.content, FileContent::GitChanges(..)).then(|| viewer.path.clone())
        }) {
            self.reload_git_diff(path, window, cx);
            return;
        }
        if let Some(identity) = self.text_identity.clone()
            && let Some(path) = self.file_viewer.as_ref().map(|viewer| viewer.path.clone())
        {
            let data = self.data.clone();
            self.reload_task = Some(cx.spawn_in(window, async move |this, cx| {
                let refreshed = data.user_confirmed_file_identity(path.clone()).await;
                this.update_in(cx, |this, window, cx| {
                    if this.text_identity.as_ref() != Some(&identity)
                        || !this
                            .file_viewer
                            .as_ref()
                            .is_some_and(|viewer| viewer.path == path)
                    {
                        return;
                    }
                    match refreshed {
                        Ok(refreshed) if refreshed == identity && refreshed.is_reliable() => {
                            this.stale = None
                        }
                        // An insert before this chunk invalidates its byte offset and every
                        // cached line range, so the page is found again by its first line.
                        Ok(_) => this.reload_text_page(path.clone(), window, cx),
                        Err(reason) => {
                            this.stale = Some(
                                format!("Couldn’t refresh; showing the last version. {reason}")
                                    .into(),
                            );
                        }
                    }
                    cx.notify();
                })
                .ok();
            }));
            return;
        }
        let Some((path, hash)) = self.loaded.clone() else {
            if self
                .file_viewer
                .as_ref()
                .is_some_and(|viewer| matches!(viewer.content, FileContent::Loading))
            {
                self.refresh_after_initial_load = true;
            }
            return;
        };
        if !self
            .file_viewer
            .as_ref()
            .is_some_and(|viewer| viewer.path == path)
        {
            return;
        }
        let data = self.data.clone();
        // A newer refresh drops this task, so an older read can never land after it.
        self.reload_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read = data.read_user_confirmed_file(path.clone()).await;
            let reread = match read {
                Ok(bytes) => {
                    let new_hash = bytes_hash(&bytes);
                    if new_hash == hash {
                        Ok(Reread::Same)
                    } else if is_pdf(&path) {
                        cx.background_spawn(async move { pdf::PdfDocument::open(&bytes) })
                            .await
                            .map(|document| Reread::Pdf(new_hash, Arc::new(document)))
                            .ok_or_else(|| "the PDF could not be rendered".to_owned())
                    } else {
                        Ok(Reread::Bytes(new_hash, bytes))
                    }
                }
                Err(reason) => Err(reason),
            };
            this.update_in(cx, |this, window, cx| {
                // A different file or a newer load may have replaced this one meanwhile.
                if this.loaded.as_ref() != Some(&(path.clone(), hash)) {
                    return;
                }
                if reread.is_ok() && this.file_watch.is_some() {
                    this.stale = None;
                }
                match reread {
                    Err(reason) => {
                        this.stale = Some(
                            format!("Couldn’t refresh; showing the last version. {reason}").into(),
                        );
                    }
                    Ok(Reread::Same) => {}
                    Ok(Reread::Pdf(new_hash, document)) => {
                        if let Some(viewer) = &mut this.file_viewer {
                            let (page, image) = match &mut viewer.content {
                                FileContent::Pdf(pages) => {
                                    (pages.page.min(document.page_count()), pages.image.take())
                                }
                                _ => (1, None),
                            };
                            viewer.content = FileContent::Pdf(PdfPages {
                                document,
                                page,
                                image,
                            });
                            this.loaded = Some((path.clone(), new_hash));
                            // Draws the kept page from the new document over the old image.
                            this.turn_pdf_page(0, window, cx);
                        }
                    }
                    Ok(Reread::Bytes(new_hash, bytes)) => {
                        this.loaded = Some((path.clone(), new_hash));
                        this.redraw_open_file(&path, bytes, window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the shown page again from the line it starts on, keeping it on screen until the
    /// new text arrives and the reader where they were in it.
    fn reload_text_page(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first_line) = self
            .text_page
            .and_then(|index| self.text_pages.get(index))
            .map(|page| page.first_line)
        else {
            return;
        };
        let data = self.data.clone();
        self.reload_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read = data
                .read_user_confirmed_file_page_at_line(path.clone(), first_line)
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(FileViewer {
                    path: shown,
                    content: FileContent::Source(editor),
                    ..
                }) = &this.file_viewer
                else {
                    return;
                };
                if *shown != path {
                    return;
                }
                match read {
                    Ok(page) => {
                        let Ok(text) = std::str::from_utf8(&page.bytes) else {
                            let lines = this
                                .file_viewer
                                .as_ref()
                                .and_then(|viewer| viewer.lines.clone());
                            this.open_confirmed_file(path.clone(), lines, window, cx);
                            return;
                        };
                        replace_text(editor, text, window, cx);
                        let text_page = TextPage::new(&page, first_line);
                        // A file cut down to one page is watched like any other from here on.
                        if text_page.offset == 0 && text_page.next.is_none() {
                            this.loaded = Some((path.clone(), bytes_hash(&page.bytes)));
                            this.text_pages.clear();
                            this.text_page = None;
                            this.text_identity = None;
                        } else {
                            this.text_pages = vec![text_page];
                            this.text_page = Some(0);
                            this.text_identity = Some(page.identity);
                        }
                        this.stale = None;
                    }
                    Err(reason) => {
                        this.stale = Some(
                            format!("Couldn’t refresh; showing the last version. {reason}").into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the shown diff again, keeping it on screen until the new one arrives.
    fn reload_git_diff(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self
            .file_tree
            .as_ref()
            .and_then(|tree| tree.git_root_for(&path))
        else {
            return;
        };
        let data = self.data.clone();
        self.reload_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data.git_file_diff(root, path.clone()).await;
            this.update_in(cx, |this, window, cx| {
                let Some(viewer) = this
                    .file_viewer
                    .as_mut()
                    .filter(|viewer| viewer.path == path)
                else {
                    return;
                };
                let FileContent::GitChanges(editor, truncated, removed) = &mut viewer.content
                else {
                    return;
                };
                match result {
                    Ok(Some(diff)) => {
                        replace_text(editor, &diff.text, window, cx);
                        removed.set(removed_lines(editor, cx), cx);
                        *truncated = diff.truncated;
                        this.stale = None;
                    }
                    Ok(None) => {
                        viewer.content =
                            FileContent::Error("No uncommitted changes were found.".into());
                    }
                    Err(reason) => {
                        this.stale = Some(
                            format!("Couldn’t refresh; showing the last version. {reason}").into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Swaps in new bytes: a source file keeps its editor, so scroll, focus and a still-valid
    /// selection stay; anything else is drawn afresh and the old image is released.
    fn redraw_open_file(
        &mut self,
        path: &std::path::Path,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &mut self.file_viewer else {
            return;
        };
        let text = std::str::from_utf8(&bytes)
            .ok()
            .filter(|text| !text.contains('\0'));
        if let (FileContent::Source(editor), Some(text)) = (&viewer.content, text) {
            replace_text(editor, text, window, cx);
            return;
        }
        viewer.content = file_content(path, bytes, 1, viewer.lines.clone(), true, window, cx);
    }

    pub(crate) fn close_file_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        drop(self.file_request_task.take());
        self.clear_open_file_state();
        if self.file_browser_visible() {
            cx.emit(FilePreviewEvent::BrowserVisibilityChanged);
        }
        let closing_focus = window.focused(cx).filter(|_| {
            self.file_panel_focus.contains_focused(window, cx)
                || self.file_viewer_resize_focus.is_focused(window)
        });
        // A panel beside the host shrinks away still showing the file; a narrow one replaces the
        // host and just leaves.
        let animate = !self.viewer_replaces_host() && !cx.reduce_motion();
        let (viewer, tree) = (self.file_viewer.take(), self.file_tree.take());
        self.closing = viewer.filter(|_| animate).map(|viewer| Closing {
            viewer,
            tree,
            started: true,
        });
        self.file_viewer_resize_owner = std::rc::Rc::new(());
        if let Some(closing_focus) = closing_focus {
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |this, window, cx| {
                    // A reopen can win before narrow chat is mounted again.
                    if this.file_viewer.is_none() && this.file_request_task.is_none() {
                        let opener = this.file_viewer_focus.take();
                        if window
                            .focused(cx)
                            .is_none_or(|focus| focus == closing_focus)
                        {
                            if let Some(opener) = opener {
                                opener.focus(window, cx);
                            } else {
                                this.host_focus.focus(window, cx);
                            }
                        }
                    }
                });
            });
        } else {
            self.file_viewer_focus = None;
        }
        cx.notify();
    }

    /// Moves the open PDF `step` pages, keeping the current page drawn until the next one renders.
    /// A `step` of 0 renders the current page again after it failed.
    fn turn_pdf_page(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(FileViewer {
            path,
            content: FileContent::Pdf(pages),
            ..
        }) = &mut self.file_viewer
        else {
            return;
        };
        let Some(page) = pages
            .page
            .checked_add_signed(step)
            .filter(|page| (1..=pages.document.page_count()).contains(page))
        else {
            return;
        };
        pages.page = page;
        let (path, document) = (path.clone(), pages.document.clone());
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let render = document.clone();
            let image = cx
                .background_spawn(async move { render.render(page) })
                .await;
            // The seat or window may close, or the viewer move on, before the page renders.
            this.update(cx, |this, cx| {
                if let Some(FileViewer {
                    path: live,
                    content: FileContent::Pdf(pages),
                    ..
                }) = &mut this.file_viewer
                    && *live == path
                    && Arc::ptr_eq(&pages.document, &document)
                    && pages.page == page
                {
                    pages.image = image;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// The bar under a paged view: previous and next buttons around a position, with `trailing`
    /// content on the right. `step` moves by one page or change.
    fn render_pager(
        &self,
        id: &'static str,
        noun: &'static str,
        position: String,
        (can_previous, can_next): (bool, bool),
        step: impl Fn(&mut Self, isize, &mut Window, &mut Context<Self>) + Clone + 'static,
        trailing: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let button = |direction: &'static str, icon, enabled: bool, delta: isize| {
            let label = format!("{direction} {noun}");
            let step = step.clone();
            crate::components::action_button(
                format!("{}-{id}", direction.to_lowercase()),
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Small,
            )
            .accessibility_label(label.clone())
            .child(Icon::new(icon))
            .tooltip(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, window, cx| step(this, delta, window, cx)))
        };
        div()
            .id(format!("{id}-pager"))
            .h(px(PDF_PAGER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(spacing::SM))
            .bg(theme.bg)
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XXS))
                    .child(button("Previous", IconName::ChevronLeft, can_previous, -1))
                    .child(
                        div()
                            .id(format!("{id}-position"))
                            .role(gpui::Role::Status)
                            .aria_label(position.clone())
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(position),
                    )
                    .child(button("Next", IconName::ChevronRight, can_next, 1)),
            )
            .children(trailing)
    }

    /// Steps through every changed file without leaving the diff, once the project tree is open.
    fn render_change_pager(
        &self,
        viewer: &FileViewer,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let tree = self.file_tree.as_ref()?;
        let (index, total) = tree.change_position(&viewer.path);
        let position = match index {
            Some(index) => format!("Change {} of {total}", index + 1),
            None => format!("{total} changes"),
        };
        let can_next = index.map_or(total > 0, |index| index + 1 < total);
        Some(
            self.render_pager(
                "change",
                "change",
                position,
                (index.is_some_and(|index| index > 0), can_next),
                Self::step_change,
                None,
                cx,
            )
            .into_any_element(),
        )
    }

    fn render_pdf_pager(&self, pages: &PdfPages, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.file_viewer.as_ref().map(|viewer| viewer.path.clone());
        let open = crate::components::action_button(
            "open-pdf-system",
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Small,
        )
        .label("Open in default app")
        .text_size(px(BODY_SIZE))
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(path) = path.clone().filter(|path| {
                this.active
                    && this
                        .file_viewer
                        .as_ref()
                        .is_some_and(|viewer| &viewer.path == path)
            }) {
                crate::transcript::links::open_external_file(path, window, cx);
            }
        }));
        self.render_pager(
            "pdf-page",
            "page",
            format!("Page {} of {}", pages.page, pages.document.page_count()),
            (pages.page > 1, pages.page < pages.document.page_count()),
            Self::turn_pdf_page,
            Some(open.into_any_element()),
            cx,
        )
    }

    fn turn_text_page(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, page)) = self
            .text_page
            .and_then(|index| Some((index, self.text_pages.get(index)?)))
        else {
            return;
        };
        // A page opened at a cited line has no earlier page yet; read the one that ends there.
        let before = step < 0 && index == 0 && page.offset > 0;
        let target = match step.signum() {
            _ if before => Some((0, page.offset)),
            -1 => index
                .checked_sub(1)
                .and_then(|previous| Some((previous, self.text_pages.get(previous)?.offset))),
            0 => Some((index, page.offset)),
            _ => page.next.map(|offset| (index + 1, offset)),
        };
        let Some((target_index, target)) = target else {
            return;
        };
        let Some(path) = self.file_viewer.as_ref().map(|viewer| viewer.path.clone()) else {
            return;
        };
        let data = self.data.clone();
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let page = if before {
                data.read_user_confirmed_file_page_before(path.clone(), target)
                    .await
            } else {
                data.read_user_confirmed_file_page(path.clone(), target)
                    .await
            };
            this.update_in(cx, |this, window, cx| {
                let page = match page {
                    Ok(page) => page,
                    Err(reason) => {
                        this.stale = Some(
                            format!("Couldn’t load this range; showing the last version. {reason}")
                                .into(),
                        );
                        cx.notify();
                        return;
                    }
                };
                let Some(viewer) = this
                    .file_viewer
                    .as_ref()
                    .filter(|viewer| viewer.path == path)
                else {
                    return;
                };
                // A change since the first page moves every offset and line number; start over.
                if this.text_identity.as_ref() != Some(&page.identity) {
                    let lines = viewer.lines.clone();
                    this.open_confirmed_file(path.clone(), lines, window, cx);
                    return;
                }
                let first_line = match this.text_pages.get(target_index) {
                    // The page ends at a line start, so each newline in it is one line.
                    Some(known) if before => known
                        .first_line
                        .saturating_sub(page.bytes.iter().filter(|byte| **byte == b'\n').count()),
                    Some(known) => known.first_line,
                    None => match this.text_pages.get(index) {
                        Some(previous) => previous.next_first_line(),
                        None => return,
                    },
                };
                let text_page = TextPage::new(&page, first_line);
                let cited = viewer.lines.clone();
                // Bounded chunks stay source, so every loaded byte remains discoverable.
                let content = file_content(
                    &path,
                    page.bytes,
                    first_line,
                    cited
                        .as_ref()
                        .and_then(|cited| text_page.cited_lines(cited)),
                    false,
                    window,
                    cx,
                );
                this.stale = None;
                if let Some(viewer) = &mut this.file_viewer {
                    viewer.content = content;
                }
                match this.text_pages.get_mut(target_index) {
                    _ if before => this.text_pages.insert(0, text_page),
                    Some(existing) => existing.next = text_page.next,
                    None => this.text_pages.push(text_page),
                }
                this.text_page = Some(target_index);
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_text_pager(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let index = self.text_page?;
        let page = self.text_pages.get(index)?;
        Some(
            self.render_pager(
                "text-page",
                "chunk",
                format!("Lines {}–{}", page.first_line, page.last_line),
                (index > 0 || page.offset > 0, page.next.is_some()),
                Self::turn_text_page,
                None,
                cx,
            )
            .into_any_element(),
        )
    }

    /// The muted line under the viewer title: the file's folder within the project, named by its
    /// project folder when there are several, the project name for a file at a single root, or
    /// the full folder outside a project.
    fn file_viewer_subtitle(&self, viewer: &FileViewer) -> String {
        if matches!(viewer.content, FileContent::Browse) {
            return "Project files".to_owned();
        }
        let mut subtitle = viewer.path.parent().map_or_default(|parent| {
            let folder = match self
                .project_folders
                .as_ref()
                .and_then(|folders| folders.display(parent))
            {
                Some(relative) if relative.as_os_str().is_empty() => {
                    self.project_name.as_deref().map_or_else(
                        || parent.file_name().unwrap_or_default().to_string_lossy(),
                        Into::into,
                    )
                }
                Some(relative) => relative.to_string_lossy().into_owned().into(),
                None => parent.to_string_lossy(),
            };
            crate::format::without_control_and_bidi(&folder)
        });
        if let FileContent::GitChanges(_, truncated, _) = &viewer.content {
            subtitle.push_str(" · Changes");
            if let Some(status) = self
                .file_tree
                .as_ref()
                .and_then(|tree| tree.status(&viewer.path))
            {
                subtitle.push_str(" · ");
                subtitle.push_str(tree::git_status(status).1);
            }
            if *truncated {
                subtitle.push_str(" (truncated)");
            }
        }
        subtitle
    }

    pub(super) fn render_file_viewer(
        &self,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tree_progress = crate::interaction_motion::panel_progress(
            "file-tree-slide",
            self.file_browser_visible(),
            window,
            cx,
        );
        let Some(viewer) = &self.file_viewer else {
            return div().into_any_element();
        };
        let theme = cx.hull_theme();
        let path = viewer.path.clone();
        let label = crate::format::without_control_and_bidi(&path.to_string_lossy());
        let tooltip = label.clone();
        let close_path = path.clone();
        let close_browse = matches!(viewer.content, FileContent::Browse);
        let tree_visible = self.file_browser_visible();
        let title = path.file_name().map_or_else(
            || label.clone(),
            |name| crate::format::without_control_and_bidi(&name.to_string_lossy()),
        );
        let subtitle = self.file_viewer_subtitle(viewer);
        let git_status = self
            .file_tree
            .as_ref()
            .and_then(|tree| tree.status(&viewer.path));
        let showing_changes = matches!(viewer.content, FileContent::GitChanges(..));
        let open_file_menu =
            (!close_browse && git_status != Some(GitFileStatus::Deleted)).then(|| {
                let (path, saved_evidence, weak) =
                    (path.clone(), viewer.saved_evidence, cx.weak_entity());
                std::rc::Rc::new(
                    move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                        let target = if saved_evidence {
                            MenuTarget::SavedEvidence
                        } else {
                            MenuTarget::File
                        };
                        file_menu(menu, &path, target, &weak, window, cx)
                    },
                )
            });
        div()
            .id("file-viewer")
            .debug_selector(|| "file-viewer".into())
            .track_focus(&self.file_panel_focus)
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .when(narrow, |panel| panel.w_full().min_w_0())
            .when(!narrow, |panel| {
                panel
                    .w(px(self.file_panel_width(FileDivider::Viewer, window)))
                    .flex_shrink_0()
            })
            .bg(theme.bg)
            .when(matches!(viewer.content, FileContent::Pdf(_)), |panel| {
                panel
                    .key_context("PdfViewer")
                    .on_action(cx.listener(|this, _: &PreviousPdfPage, window, cx| {
                        this.turn_pdf_page(-1, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &NextPdfPage, window, cx| {
                        this.turn_pdf_page(1, window, cx);
                    }))
            })
            .child(
                div()
                    .h(px(FILE_VIEWER_HEADER_HEIGHT))
                    .bg(theme.surface)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .pl(px(spacing::MD))
                    .pr(px(spacing::SM))
                    .gap(px(spacing::XS))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .size(px(CONTROL_HEIGHT))
                            .flex_shrink_0()
                            .mr(px(spacing::COMPACT - spacing::XS))
                            .rounded(px(FILE_VIEWER_HEADER_ICON_RADIUS))
                            .bg(theme.bg)
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::FileText).text_color(theme.text_muted)),
                    )
                    .child(
                        div()
                            .id("file-viewer-path")
                            .role(gpui::Role::Label)
                            .aria_label(label.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip.clone()).build(window, cx)
                            })
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(crate::theme::BODY_SIZE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::LABEL_SIZE))
                                    .text_color(theme.text_muted)
                                    .truncate()
                                    .child(subtitle),
                            )
                            .map(|path| match open_file_menu.clone() {
                                Some(menu) => path
                                    .context_menu(move |popup, window, cx| menu(popup, window, cx))
                                    .into_any_element(),
                                None => path.into_any_element(),
                            }),
                    )
                    .when_some(git_status, |header, status| {
                        let file_path = viewer.path.clone();
                        let changes_path = viewer.path.clone();
                        header
                            .when(status != GitFileStatus::Deleted, |header| {
                                header.child(
                                    crate::components::action_button(
                                        "show-file-preview",
                                        crate::components::ActionVariant::Default,
                                        crate::components::ActionSize::Small,
                                    )
                                    .label("File")
                                    .selected(!showing_changes)
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            if this.active {
                                                this.open_confirmed_file(
                                                    file_path.clone(),
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                                )
                            })
                            .child(
                                crate::components::action_button(
                                    "show-file-changes",
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Small,
                                )
                                .label("Changes")
                                .selected(showing_changes)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if this.active {
                                            this.request_git_diff(changes_path.clone(), window, cx);
                                        }
                                    },
                                )),
                            )
                    })
                    .when(
                        !matches!(viewer.content, FileContent::Browse) && self.origin.is_some(),
                        |header| {
                            let path = viewer.path.clone();
                            let tree = self.file_tree.as_ref();
                            let tree_identity = tree.map(|tree| tree.identity.clone());
                            let tree_visible = tree.is_some_and(|tree| tree.visible);
                            let label = if tree_visible {
                                "Hide project files"
                            } else {
                                "Show project files"
                            };
                            let toggle = cx.listener(move |this, _, window, cx| {
                                if !this.active
                                    || !this.file_viewer.as_ref().is_some_and(|viewer| {
                                        viewer.path == path
                                            && !matches!(viewer.content, FileContent::Browse)
                                    })
                                {
                                    return;
                                }
                                match (&mut this.file_tree, &tree_identity) {
                                    (Some(tree), Some(identity))
                                        if std::rc::Rc::ptr_eq(&tree.identity, identity)
                                            && tree.visible == tree_visible =>
                                    {
                                        tree.visible = !tree_visible;
                                        cx.emit(FilePreviewEvent::BrowserVisibilityChanged);
                                        cx.notify();
                                    }
                                    (None, None) => this.open_project_files(window, cx),
                                    _ => {}
                                }
                            });
                            header.child(
                                super::header::header_button("toggle-project-file-tree")
                                    .accessibility_label(label)
                                    .child(Icon::new(IconName::PanelLeft))
                                    .selected(tree_visible)
                                    .tooltip(label)
                                    .on_click(toggle),
                            )
                        },
                    )
                    .child(
                        super::header::header_button("close-file-viewer")
                            .accessibility_label("Close file")
                            .child(Icon::new(IconName::Close))
                            .tooltip("Close file")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.active
                                    && this.file_viewer.as_ref().is_some_and(|viewer| {
                                        viewer.path == close_path
                                            && matches!(viewer.content, FileContent::Browse)
                                                == close_browse
                                    })
                                {
                                    this.close_file_viewer(window, cx);
                                }
                            })),
                    ),
            )
            .when_some(self.stale.clone(), |panel, reason| {
                panel.child(
                    div()
                        .id("file-viewer-stale")
                        .role(gpui::Role::Status)
                        .aria_label("Couldn’t refresh this file. Showing the last version.")
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(spacing::XS))
                        .px(px(spacing::MD))
                        .py(px(spacing::XS))
                        .bg(theme.surface)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .flex_shrink_0()
                                .text_color(theme.status_waiting),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(crate::format::without_control_and_bidi(&reason)),
                        )
                        .child(
                            crate::components::action_button(
                                "retry-file-refresh",
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Small,
                            )
                            .label("Retry")
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    if this.active {
                                        if this.file_watch.is_none()
                                            && let Some(path) = this
                                                .file_viewer
                                                .as_ref()
                                                .map(|viewer| viewer.path.clone())
                                        {
                                            this.watch_open_file(&path, window, cx);
                                        }
                                        this.refresh_open_file(window, cx);
                                    }
                                },
                            )),
                        ),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(tree_visible || tree_progress > 0., |body| {
                        // The tree slides in from the left edge and back out the same way.
                        let width = self.file_panel_width(FileDivider::Tree, window);
                        body.child(
                            div()
                                .w(px(width * tree_progress))
                                .h_full()
                                .flex_none()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .ml(px(-width * (1. - tree_progress)))
                                        .child(self.render_file_tree(window, cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("file-viewer-content")
                            .debug_selector(|| "file-viewer-content".into())
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(
                                !matches!(
                                    viewer.content,
                                    FileContent::Source(_) | FileContent::GitChanges(..)
                                ),
                                |body| {
                                    body.overflow_y_scroll().p(px(spacing::LG)).when(
                                        tree_visible
                                            && matches!(viewer.content, FileContent::Markdown(_)),
                                        |body| body.px(px(spacing::MD)),
                                    )
                                },
                            )
                            .when(
                                matches!(
                                    viewer.content,
                                    FileContent::Browse
                                        | FileContent::Image(_)
                                        | FileContent::Unsupported
                                        | FileContent::Loading
                                        | FileContent::Error(_)
                                        | FileContent::ResolutionError(_)
                                ),
                                |body| body.flex().flex_col(),
                            )
                            .child(self.render_file_content(viewer, cx))
                            // Rendered Markdown has its own menu for selected text.
                            .map(|content| match open_file_menu {
                                Some(menu)
                                    if !matches!(viewer.content, FileContent::Markdown(_)) =>
                                {
                                    let editor = match &viewer.content {
                                        FileContent::Source(editor)
                                        | FileContent::GitChanges(editor, ..) => {
                                            Some(editor.clone())
                                        }
                                        _ => None,
                                    };
                                    content
                                        .context_menu(move |popup, window, cx| {
                                            let popup = match &editor {
                                                Some(editor) => popup
                                                    .action_context(
                                                        editor.read(cx).focus_handle(cx),
                                                    )
                                                    .menu("Copy", Box::new(Copy))
                                                    .menu("Select All", Box::new(SelectAll))
                                                    .separator(),
                                                None => popup,
                                            };
                                            menu(popup, window, cx)
                                        })
                                        .into_any_element()
                                }
                                _ => content.into_any_element(),
                            }),
                    )
                    .when(tree_visible && tree_progress >= 1., |body| {
                        body.child(self.file_resize_handle(FileDivider::Tree, window, cx))
                    }),
            )
            .when_some(
                match &viewer.content {
                    FileContent::Pdf(pages) => {
                        Some(self.render_pdf_pager(pages, cx).into_any_element())
                    }
                    FileContent::GitChanges(..) => self.render_change_pager(viewer, cx),
                    _ => self.render_text_pager(cx),
                },
                ParentElement::child,
            )
            .into_any_element()
    }

    fn render_file_content(&self, viewer: &FileViewer, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        match &viewer.content {
            FileContent::Browse => div()
                .my_auto()
                .text_size(px(crate::theme::LARGE_BODY_SIZE))
                .text_center()
                .text_color(theme.text_muted)
                .when(
                    !self
                        .file_tree
                        .as_ref()
                        .is_some_and(|tree| tree.visible && tree.is_empty()),
                    |preview| preview.child("Select a file to preview"),
                )
                .into_any_element(),
            FileContent::Loading => div()
                .id("file-viewer-loading")
                .role(gpui::Role::Status)
                .aria_label("Opening file…")
                .debug_selector(|| "file-viewer-loading".into())
                .my_auto()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(spacing::XS))
                .child(crate::hull_spinner::hull_spinner(ICON_SIZE, true, cx))
                .child(
                    div()
                        .debug_selector(|| "file-viewer-loading-label".into())
                        .text_size(px(crate::theme::LARGE_BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Opening file…"),
                )
                .test_support()
                .into_any_element(),
            FileContent::Error(failure) | FileContent::ResolutionError(failure) => {
                file_viewer_error(
                    "Couldn’t open this file.",
                    Some(failure),
                    crate::components::action_button(
                        if matches!(viewer.content, FileContent::ResolutionError(_)) {
                            "retry-file-resolution"
                        } else {
                            "retry-file-viewer"
                        },
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Default,
                    )
                    .on_click(cx.listener({
                        let path = viewer.path.clone();
                        let lines = viewer.lines.clone();
                        let resolve = matches!(viewer.content, FileContent::ResolutionError(_));
                        let failure = failure.clone();
                        move |this, _, window, cx| {
                            if !this.active {
                                return;
                            }
                            match this
                                .file_viewer
                                .as_ref()
                                .filter(|viewer| viewer.path == path)
                            {
                                Some(FileViewer {
                                    content: FileContent::ResolutionError(live),
                                    ..
                                }) if resolve && Arc::ptr_eq(live, &failure) => {
                                    this.request_file(
                                        path.clone(),
                                        lines.clone(),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                                Some(FileViewer {
                                    content: FileContent::Error(live),
                                    ..
                                }) if !resolve && Arc::ptr_eq(live, &failure) => {
                                    this.open_confirmed_file(
                                        path.clone(),
                                        lines.clone(),
                                        window,
                                        cx,
                                    );
                                }
                                _ => {}
                            }
                        }
                    })),
                    theme,
                )
            }
            FileContent::Unsupported => {
                let weak = cx.weak_entity();
                let rendered_path = viewer.path.clone();
                let current_path = move |cx: &gpui::App| {
                    let view = weak.upgrade()?;
                    let view = view.read(cx);
                    if !view.active {
                        return None;
                    }
                    view.file_viewer
                        .as_ref()
                        .filter(|viewer| {
                            viewer.path == rendered_path
                                && matches!(viewer.content, FileContent::Unsupported)
                        })
                        .map(|viewer| viewer.path.clone())
                };
                let open_path = current_path.clone();
                div()
                    .my_auto()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        Icon::new(IconName::FileText)
                            .size(px(FILE_VIEWER_STATUS_ICON_SIZE))
                            .text_color(cx.hull_theme().text_muted),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(crate::theme::LARGE_BODY_SIZE))
                            .line_height(px(FILE_VIEWER_STATUS_LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("This file can’t be previewed in Hull."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(spacing::XS))
                            .child(
                                crate::components::action_button(
                                    "open-file-system",
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Default,
                                )
                                .label("Open in default app")
                                .text_size(px(BODY_SIZE))
                                .on_click(move |_, window, cx| {
                                    if let Some(path) = open_path(cx) {
                                        crate::transcript::links::open_external_file(
                                            path, window, cx,
                                        );
                                    }
                                }),
                            )
                            .child(
                                crate::components::action_button(
                                    "reveal-file-finder",
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Default,
                                )
                                .label("Reveal in Finder")
                                .text_size(px(BODY_SIZE))
                                .on_click(move |_, _, cx| {
                                    if let Some(path) = current_path(cx) {
                                        cx.reveal_path(&path);
                                    }
                                }),
                            ),
                    )
                    .into_any_element()
            }
            FileContent::Image(image) => {
                let image = image.read(cx).clone();
                let weak = cx.entity().downgrade();
                let path = viewer.path.clone();
                let lines = viewer.lines.clone();
                div()
                    .my_auto()
                    .flex_shrink_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        img(image.clone())
                            .max_w_full()
                            .max_h_full()
                            .with_fallback(move || {
                                let weak = weak.clone();
                                let path = path.clone();
                                let image = image.clone();
                                let lines = lines.clone();
                                file_viewer_error(
                                    "Couldn’t open this file.",
                                    None,
                                    crate::components::action_button(
                                        ("retry-file-image", Arc::as_ptr(&image) as usize),
                                        crate::components::ActionVariant::Default,
                                        crate::components::ActionSize::Default,
                                    )
                                    .on_click(
                                        move |_, window, cx| {
                                            // The seat may have closed before the click.
                                            weak.update(cx, |this, cx| {
                                                if this.active
                                                    &&  this.file_viewer.as_ref().is_some_and(|viewer| {
                                                        viewer.path == path
                                                            && matches!(&viewer.content, FileContent::Image(current) if Arc::ptr_eq(current.read(cx), &image))
                                                    })
                                                {
                                                    this.open_confirmed_file(
                                                        path.clone(),
                                                        lines.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })
                                            .ok();
                                        },
                                    ),
                                    theme,
                                )
                            }),
                    )
                    .into_any_element()
            }
            FileContent::Pdf(PdfPages { image: None, .. }) => file_viewer_error(
                "Couldn’t show this page.",
                None,
                crate::components::action_button(
                    "retry-pdf-page",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Default,
                )
                .on_click(cx.listener(|this, _, window, cx| this.turn_pdf_page(0, window, cx))),
                theme,
            ),
            FileContent::Pdf(PdfPages {
                image: Some(image), ..
            }) => {
                let size = image.size(0);
                // `img` takes its pixel height when only the width is relative, so the wrapper
                // holds the page's shape and the image fills it.
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "Rendered sides are capped at a few thousand pixels."
                )]
                let ratio = size.width.0 as f32 / size.height.0 as f32;
                div()
                    .id("pdf-page")
                    .debug_selector(|| "pdf-page".into())
                    .w_full()
                    .aspect_ratio(ratio)
                    .border_1()
                    .border_color(theme.border)
                    .child(img(image.clone()).size_full())
                    .into_any_element()
            }
            FileContent::Source(editor) | FileContent::GitChanges(editor, ..) => {
                Editor::new(editor)
                    .readonly(true)
                    .appearance(false)
                    .bordered(false)
                    .text_size(px(META_SIZE))
                    .line_height(px(FILE_VIEWER_SOURCE_LINE_HEIGHT))
                    .size_full()
                    .into_any_element()
            }
            FileContent::Markdown(text) => {
                let weak = cx.weak_entity();
                let base = viewer.path.parent().map(std::path::Path::to_path_buf);
                // Keep TextView's language-dependent top inset clear of its label.
                let code_block = div()
                    .px(px(spacing::SM))
                    .pb(px(spacing::XS + spacing::XXXS))
                    .text_size(px(META_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .rounded(px(crate::theme::SURFACE_RADIUS))
                    .style()
                    .clone();
                TextView::markdown("file-viewer-markdown", text.clone())
                    .style(
                        TextViewStyle::from_theme(&PreviewTheme::global(cx))
                            .with_heading(|level| match level {
                                1 => div()
                                    .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                                    .line_height(px(crate::theme::PAGE_TITLE_LINE))
                                    .style()
                                    .clone(),
                                2 => div()
                                    .text_size(px(16.))
                                    .line_height(px(21.))
                                    .style()
                                    .clone(),
                                _ => gpui::StyleRefinement::default(),
                            })
                            .with_code_block(code_block),
                    )
                    .image_source(crate::transcript::links::suppress_image)
                    .on_link_click(move |url, _, window, cx| {
                        use crate::transcript::links::{OpenLink, open_browser, resolve_link};
                        match resolve_link(url, base.as_deref()) {
                            Some(OpenLink::File(path, lines)) => {
                                // The panel may have closed before the click.
                                weak.update(cx, |this, cx| {
                                    this.request_file(path, lines, None, window, cx);
                                })
                                .ok();
                            }
                            Some(OpenLink::Html(path, fragment)) => {
                                weak.update(cx, |this, cx| {
                                    this.request_file(path, None, fragment, window, cx);
                                })
                                .ok();
                            }
                            Some(OpenLink::Web(url)) => open_browser(url, cx),
                            None => crate::transcript::links::notify_file_unavailable(window, cx),
                        }
                    })
                    .selectable(true)
                    .text_size(px(crate::theme::LARGE_BODY_SIZE))
                    .line_height(px(FILE_VIEWER_MARKDOWN_LINE_HEIGHT))
                    .w_full()
                    .max_w(px(FILE_VIEWER_MARKDOWN_MAX_WIDTH))
                    .mx_auto()
                    .into_any_element()
            }
        }
    }
}

fn file_viewer_error(
    message: &'static str,
    reason: Option<&str>,
    retry: Button,
    theme: crate::theme::Theme,
) -> gpui::AnyElement {
    div()
        .my_auto()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .mb(px(spacing::SM))
                .child(Icon::new(IconName::TriangleAlert).text_color(theme.status_waiting)),
        )
        .child(
            div()
                .id("file-viewer-error-status")
                .role(gpui::Role::Status)
                .aria_label(message)
                .debug_selector(|| "file-viewer-error-message".into())
                .mb(px(FILE_VIEWER_RETRY_GAP))
                .text_size(px(crate::theme::LARGE_BODY_SIZE))
                .line_height(px(FILE_VIEWER_STATUS_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_center()
                .text_color(theme.text)
                .child(message)
                .test_support(),
        )
        .children(reason.map(|reason| {
            div()
                .debug_selector(|| "file-viewer-error-reason".into())
                .max_w_full()
                .px(px(spacing::MD))
                .mb(px(FILE_VIEWER_RETRY_GAP))
                .text_size(px(crate::theme::BODY_SIZE))
                .text_center()
                .text_color(theme.text_muted)
                .child(crate::format::without_control_and_bidi(reason))
        }))
        .child(retry.label("Retry").w(px(FILE_VIEWER_RETRY_WIDTH)))
        .into_any_element()
}

/// A file's bytes as read, with a PDF parsed once off the UI thread and its first page drawn.
enum ReadFile {
    Bytes(Vec<u8>),
    /// `None` when the PDF could not be parsed, which fails the whole file.
    Pdf(Option<PdfPages>),
}

impl ReadFile {
    async fn parse(
        path: &std::path::Path,
        bytes: Vec<u8>,
        executor: &gpui::BackgroundExecutor,
    ) -> Self {
        if !is_pdf(path) {
            return Self::Bytes(bytes);
        }
        Self::Pdf(
            executor
                .spawn(async move {
                    let document = pdf::PdfDocument::open(&bytes)?;
                    let image = document.render(1);
                    Some(PdfPages {
                        document: Arc::new(document),
                        page: 1,
                        image,
                    })
                })
                .await,
        )
    }

    fn content(
        self,
        path: &std::path::Path,
        first_line: usize,
        lines: Option<CitedLines>,
        render_markdown: bool,
        window: &mut Window,
        cx: &mut Context<FilePreview>,
    ) -> FileContent {
        match self {
            Self::Bytes(bytes) => {
                file_content(path, bytes, first_line, lines, render_markdown, window, cx)
            }
            Self::Pdf(Some(pages)) => FileContent::Pdf(pages),
            Self::Pdf(None) => FileContent::Error("the PDF could not be rendered".into()),
        }
    }
}

fn is_pdf(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// The image format the viewer draws for a lowercase file extension.
fn image_format(extension: &str) -> Option<ImageFormat> {
    match extension {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        "bmp" => Some(ImageFormat::Bmp),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        "svg" => Some(ImageFormat::Svg),
        _ => None,
    }
}

/// Files the viewer reads whole instead of a page at a time.
fn is_complete_format(path: &std::path::Path) -> bool {
    is_pdf(path)
        || path
            .extension()
            .and_then(|value| value.to_str())
            .and_then(|extension| image_format(&extension.to_ascii_lowercase()))
            .is_some()
}

fn evidence_display_path(path: &std::path::Path, media_type: Option<&str>) -> PathBuf {
    let extension = match media_type {
        Some("text/markdown") => Some("md"),
        Some(_) if path.extension().is_some() => None,
        Some("application/pdf") => Some("pdf"),
        Some("image/png") => Some("png"),
        Some("image/jpeg") => Some("jpg"),
        Some("image/gif") => Some("gif"),
        Some("image/webp") => Some("webp"),
        Some("image/bmp") => Some("bmp"),
        Some("image/tiff") => Some("tiff"),
        Some("image/svg+xml") => Some("svg"),
        _ => None,
    };
    extension.map_or_else(
        || path.to_path_buf(),
        |extension| path.with_extension(extension),
    )
}

/// The line range a chunk visibly contributes. A trailing newline terminates the last visible
/// line rather than adding an empty one; a chunk that splits a line repeats that line number in
/// the following chunk so no text is implied to have been skipped.
fn text_page_line_count(bytes: &[u8]) -> usize {
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    if bytes.last() == Some(&b'\n') {
        newlines.max(1)
    } else {
        newlines + 1
    }
}

fn cited_lines_in_page(
    cited: &CitedLines,
    first_line: usize,
    last_line: usize,
) -> Option<CitedLines> {
    let first = first_line.max(*cited.start());
    let last = last_line.min(*cited.end());
    (first <= last).then(|| (first - first_line + 1)..=(last - first_line + 1))
}

fn file_content(
    path: &std::path::Path,
    bytes: Vec<u8>,
    first_line: usize,
    lines: Option<CitedLines>,
    render_markdown: bool,
    window: &mut Window,
    cx: &mut Context<FilePreview>,
) -> FileContent {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(format) = image_format(&extension) {
        // A closing split still draws its image. Release the decoded asset with its last viewer.
        return FileContent::Image(crate::transcript::images::claimed(format, bytes, cx));
    }
    // Any UTF-8 file without NUL bytes is text, whatever its extension.
    let Ok(text) = String::from_utf8(bytes) else {
        return FileContent::Unsupported;
    };
    if text.contains('\0') {
        return FileContent::Unsupported;
    }
    // The rendered preview has no source lines to cite, so a cited Markdown file opens as source.
    if render_markdown && lines.is_none() && matches!(extension.as_str(), "md" | "markdown" | "mdx")
    {
        return FileContent::Markdown(text.into());
    }
    let language = (text.len() <= crate::components::MAX_CODE_BLOCK_HIGHLIGHT_BYTES)
        .then(|| {
            // Extensionless files such as Makefile or .zshrc go by their name.
            let file_name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .trim_start_matches('.')
                .to_ascii_lowercase();
            let key = if extension.is_empty() {
                file_name.as_str()
            } else {
                extension.as_str()
            };
            let name = match key {
                "zshrc" | "zprofile" | "zshenv" | "bashrc" | "bash_profile" | "profile" => "sh",
                "h" => "c",
                "hpp" | "cc" | "hh" => "cpp",
                "jsx" | "mjs" | "cjs" => "javascript",
                "yml" => "yaml",
                "zsh" | "bash" => "sh",
                "htm" => "html",
                name => name,
            };
            gpui_component::highlighter::LanguageRegistry::singleton()
                .language(name)
                .map(|config| config.name)
        })
        .flatten();
    let cited_bytes = lines.as_ref().and_then(|lines| line_bytes(&text, lines));
    let editor = cx.new(|cx| {
        let editor = EditorState::new(window, cx)
            .soft_wrap(false)
            .folding(false)
            // The file menu carries Copy and Select All.
            .context_menu(false)
            .first_line_number(first_line)
            .default_value(text);
        if let Some(language) = language {
            editor.language(language)
        } else {
            editor
        }
    });
    if let (Some(lines), Some(bytes)) = (lines, cited_bytes) {
        editor.update(cx, |state, cx| {
            state.create_line_decorations_collection(Rc::new(CitedBand(lines.clone())), cx);
            state.create_gutter_decorations_collection(
                vec![GutterDecoration::new(bytes).with_color(cx.hull_theme().accent.into())],
                cx,
            );
            state.set_gutter_decorations_width(px(CITED_MARKER_WIDTH), cx);
            // Leave a few lines of context above the first cited line.
            let top = lines.start().saturating_sub(1 + CITED_LINES_ABOVE);
            state.set_scroll_offset(
                gpui::point(px(0.), px(-(top as f32) * FILE_VIEWER_SOURCE_LINE_HEIGHT)),
                cx,
            );
        });
    }
    FileContent::Source(editor)
}

/// Gives a source view new text, keeping its scroll position and a selection that still reads
/// the same.
fn replace_text(
    editor: &Entity<EditorState>,
    text: &str,
    window: &mut Window,
    cx: &mut Context<FilePreview>,
) {
    editor.update(cx, |state, cx| {
        let (scroll, selection) = (state.scroll_offset(), state.selected_range());
        let reversed = state.is_selection_reversed();
        let old = state.value();
        if old.as_str() == text {
            return;
        }
        let keep = old.get(selection.clone()) == text.get(selection.clone())
            && text.get(selection.clone()).is_some();
        state.set_value(text.to_owned(), window, cx);
        state.set_scroll_offset(scroll, cx);
        if keep {
            state.set_selected_range_with_direction(selection, reversed, cx);
        }
    });
}

fn git_diff_content(
    text: String,
    truncated: bool,
    window: &mut Window,
    cx: &mut Context<FilePreview>,
) -> FileContent {
    match file_content(
        std::path::Path::new("changes.diff"),
        text.into_bytes(),
        1,
        None,
        true,
        window,
        cx,
    ) {
        FileContent::Source(editor) => {
            // The diff's own line numbers say nothing about the file.
            editor.update(cx, |state, cx| state.set_line_number(false, window, cx));
            let lines = removed_lines(&editor, cx);
            let removed = editor.update(cx, |state, cx| {
                state.create_decorations_collection(lines, cx)
            });
            FileContent::GitChanges(editor, truncated, removed)
        }
        _ => FileContent::Error("The changes could not be shown as text.".into()),
    }
}

/// The kit's diff grammar colors removed lines as keywords; they should read as removals.
fn removed_lines(editor: &Entity<EditorState>, cx: &gpui::App) -> Vec<TextDecoration> {
    let style = gpui::HighlightStyle {
        color: Some(cx.hull_theme().status_error.into()),
        ..Default::default()
    };
    let mut end = 0;
    let text = editor.read(cx).value();
    text.split_inclusive('\n')
        .filter_map(|line| {
            let start = end;
            end += line.len();
            line.starts_with('-')
                .then(|| TextDecoration::new(start..end, style))
        })
        .collect()
}

/// The byte range of the cited lines, or `None` when the file ends before them.
fn line_bytes(text: &str, lines: &CitedLines) -> Option<std::ops::Range<usize>> {
    let mut start = None;
    let mut offset = 0;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let number = index + 1;
        if number == *lines.start() {
            start = Some(offset);
        }
        offset += line.len();
        if number == *lines.end() {
            return start.map(|start| start..offset);
        }
    }
    start.map(|start| start..offset)
}

/// Washes the cited lines, gutter included, with the accent.
struct CitedBand(CitedLines);

impl LineDecorationProvider for CitedBand {
    fn line_decorations(
        &self,
        rows: std::ops::Range<usize>,
        cx: &gpui::App,
    ) -> Vec<LineDecoration> {
        let band: gpui::Hsla = cx.hull_theme().accent.into();
        // Rows are 0-based and the cited lines are 1-based.
        (rows.start.max(self.0.start() - 1)..rows.end.min(*self.0.end()))
            .map(|row| LineDecoration::new(row).with_background(band.opacity(CITED_BAND_ALPHA)))
            .collect()
    }
}

fn bytes_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}
