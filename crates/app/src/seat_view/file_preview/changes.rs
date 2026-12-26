//! Every changed file's diff in one read-only view.

use std::path::{Path, PathBuf};

use gpui::{Context, Entity, HighlightStyle, Window, px};
use gpui_component::input::{EditorState, TextDecoration};
use hull_runtime::{GitDiffs, GitFileStatus};

use super::{
    FILE_VIEWER_SOURCE_LINE_HEIGHT, FileContent, FilePreview, FileViewer, file_content,
    replace_text, tree,
};
use crate::{
    format::without_control_and_bidi, runtime_data::RuntimeHostData, theme::ActiveHullTheme as _,
};

/// What the view holds of the changed files, in list order.
pub(in crate::seat_view) struct ChangesRead {
    /// Each shown file and the line its heading is on.
    files: Vec<(PathBuf, usize)>,
    /// How many changed files come before the first one shown.
    first: usize,
    /// Where the read stopped, and how many changed files there were then.
    end: usize,
    total: usize,
}

impl ChangesRead {
    /// Whether the file at `index` in the list lies beyond what was read.
    fn outside(&self, index: usize) -> bool {
        index < self.first || (self.end < self.total && index >= self.end)
    }

    /// The file on screen with `line` at the top, and how far into it that is.
    fn file_at(&self, line: usize) -> Option<(&Path, usize)> {
        let (path, heading) = self.files.iter().rev().find(|(_, at)| *at <= line)?;
        Some((path, line - heading))
    }

    /// The line `down` lines into `path`, short of the file after it.
    fn line_in(&self, path: &Path, down: usize) -> Option<usize> {
        let index = self.files.iter().position(|(shown, _)| shown == path)?;
        let line = self.files[index].1 + down;
        Some(match self.files.get(index + 1) {
            Some((_, next)) => line.min(next - 1),
            None => line,
        })
    }

    fn line_of(&self, path: &Path) -> Option<usize> {
        self.files
            .iter()
            .find(|(shown, _)| shown == path)
            .map(|(_, line)| *line)
    }
}

/// The diffs from `first` on, moved down to start at `wanted` when that read stops short of it.
async fn read_changes(
    data: &RuntimeHostData,
    files: &[(PathBuf, PathBuf)],
    mut first: usize,
    wanted: Option<usize>,
) -> Result<(usize, GitDiffs), String> {
    loop {
        let rest = files.get(first..).unwrap_or_default().to_vec();
        let diffs = data.git_diffs(rest).await?;
        match wanted {
            Some(wanted) if wanted >= first + diffs.read && wanted < files.len() => first = wanted,
            _ => return Ok((first, diffs)),
        }
    }
}

fn scroll_to_line(editor: &Entity<EditorState>, line: usize, cx: &mut Context<FilePreview>) {
    editor.update(cx, |state, cx| {
        let top = -(line as f32) * FILE_VIEWER_SOURCE_LINE_HEIGHT;
        state.set_scroll_offset(gpui::point(px(0.), px(top)), cx);
    });
}

#[derive(Default)]
struct Document {
    text: String,
    lines: usize,
    decorations: Vec<TextDecoration>,
}

impl Document {
    fn line(&mut self, line: &str, style: Option<HighlightStyle>) {
        let start = self.text.len();
        self.text.push_str(line);
        if let Some(style) = style {
            self.decorations
                .push(TextDecoration::new(start..self.text.len(), style));
        }
        self.text.push('\n');
        self.lines += 1;
    }
}

impl FilePreview {
    /// Each changed file with the project folder Git reads it from, in list order.
    fn changed_files(&self) -> Vec<(PathBuf, PathBuf)> {
        self.file_tree.as_ref().map_or_else(Vec::new, |tree| {
            tree.changed_paths()
                .filter_map(|path| Some((tree.git_root_for(path)?, path.clone())))
                .collect()
        })
    }

    /// Shows all changes because the user asked, scrolled to `pick` when they chose a file.
    pub(super) fn show_changes(
        &mut self,
        pick: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut from = 0;
        if let Some(path) = &pick
            && let Some(viewer) = &mut self.file_viewer
            && let FileContent::GitChanges(editor, read, _) = &viewer.content
        {
            if let Some(line) = read.line_of(path) {
                scroll_to_line(editor, line, cx);
                viewer.path.clone_from(path);
                self.watch_open_file(path, window, cx);
                self.focus_file_preview(window, cx);
                cx.notify();
                return;
            }
            let index = self
                .file_tree
                .as_ref()
                .and_then(|tree| tree.changed_paths().position(|changed| changed == path));
            from = index.filter(|index| read.outside(*index)).unwrap_or(0);
        }
        self.load_changes(pick, from, window, cx);
        self.focus_file_preview(window, cx);
    }

    /// Holds the loading view until a Git status read says what there is to show.
    pub(super) fn await_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &self.file_tree else {
            return;
        };
        let root = tree.root().to_path_buf();
        self.file_request_task = None;
        self.clear_open_file_state();
        self.file_viewer = Some(FileViewer {
            path: root,
            saved_evidence: false,
            lines: None,
            content: FileContent::LoadingChanges,
        });
        self.focus_file_preview(window, cx);
        cx.notify();
    }

    /// Reads the changes from `from` on, leaving focus where it is.
    fn load_changes(
        &mut self,
        pick: Option<PathBuf>,
        from: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.changed_files();
        let Some(tree) = &self.file_tree else {
            return;
        };
        let shown = pick.clone().unwrap_or_else(|| tree.root().to_path_buf());
        self.file_request_task = None;
        self.clear_open_file_state();
        self.file_viewer = Some(FileViewer {
            path: shown.clone(),
            saved_evidence: false,
            lines: None,
            content: FileContent::LoadingChanges,
        });
        if let Some(path) = &pick {
            self.watch_open_file(path, window, cx);
        }
        let data = self.data.clone();
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let wanted = pick
                .as_ref()
                .and_then(|pick| files.iter().position(|(_, path)| path == pick));
            let result = read_changes(&data, &files, from, wanted).await;
            this.update_in(cx, |this, window, cx| {
                if !this.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path == shown && matches!(viewer.content, FileContent::LoadingChanges)
                }) {
                    return;
                }
                let content = match result {
                    // Cleared since the status was read.
                    Ok((0, diffs)) if diffs.files.is_empty() && diffs.read >= files.len() => {
                        if let Some(tree) = &mut this.file_tree {
                            tree.visible = true;
                        }
                        FileContent::Browse
                    }
                    Ok((first, diffs)) => {
                        this.changes_content(first, files.len(), diffs, window, cx)
                    }
                    Err(reason) => FileContent::ChangesError(reason.into()),
                };
                if let FileContent::GitChanges(editor, read, _) = &content
                    && let Some(line) = pick.as_ref().and_then(|pick| read.line_of(pick))
                {
                    scroll_to_line(editor, line, cx);
                }
                if let Some(viewer) = &mut this.file_viewer {
                    viewer.content = content;
                }
                if std::mem::take(&mut this.refresh_after_initial_load) {
                    this.refresh_open_file(window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reads the shown diffs again, keeping them on screen until the new ones arrive.
    fn reload_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Replacing a read in flight would let steady writes keep it from ever landing.
        if self.reload_task.is_some() {
            self.changes_reload_queued = true;
            return;
        }
        let Some(FileContent::GitChanges(_, read, _)) =
            self.file_viewer.as_ref().map(|viewer| &viewer.content)
        else {
            return;
        };
        let files = self.changed_files();
        let first = if read.first == 0 {
            0
        } else {
            let top = read.files.first().map(|(path, _)| path);
            files
                .iter()
                .position(|(_, path)| Some(path) == top)
                .unwrap_or(0)
        };
        let data = self.data.clone();
        self.reload_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read_changes(&data, &files, first, None).await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((first, diffs)) => {
                        let (document, new) = this.changes_document(first, files.len(), diffs, cx);
                        let Some(FileContent::GitChanges(editor, read, decorations)) =
                            this.file_viewer.as_mut().map(|viewer| &mut viewer.content)
                        else {
                            this.reload_task = None;
                            return;
                        };
                        let offset = editor.read(cx).scroll_offset();
                        let lines = -f32::from(offset.y) / FILE_VIEWER_SOURCE_LINE_HEIGHT;
                        let top = read.file_at(lines.max(0.) as usize);
                        let kept = top.and_then(|(path, down)| new.line_in(path, down));
                        replace_text(editor, &document.text, window, cx);
                        decorations.set(document.decorations, cx);
                        if let Some(line) = kept {
                            let y = -(line as f32 + lines.fract()) * FILE_VIEWER_SOURCE_LINE_HEIGHT;
                            editor.update(cx, |state, cx| {
                                state.set_scroll_offset(gpui::point(offset.x, px(y)), cx);
                            });
                        }
                        *read = new;
                        this.stale = None;
                    }
                    Err(reason) => {
                        this.stale = Some(
                            format!("Couldn’t refresh; showing the last version. {reason}").into(),
                        );
                    }
                }
                // Removing the task drops it, so it comes last.
                this.reload_task = None;
                if std::mem::take(&mut this.changes_reload_queued) {
                    this.reload_changes(window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Catches the view up with a Git status that has just been read in full.
    pub(super) fn changes_settled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        let clean = tree.changed_paths().next().is_none();
        let Some(viewer) = &mut self.file_viewer else {
            return;
        };
        match viewer.content {
            // Still waiting for this status: nothing has been read yet.
            FileContent::LoadingChanges if self.file_viewer_task.is_none() && clean => {
                tree.visible = true;
                viewer.content = FileContent::Browse;
            }
            FileContent::LoadingChanges if self.file_viewer_task.is_none() => {
                self.load_changes(None, 0, window, cx);
            }
            FileContent::LoadingChanges => self.refresh_after_initial_load = true,
            FileContent::GitChanges(..) if clean => {
                tree.visible = true;
                viewer.path = tree.root().to_path_buf();
                viewer.content = FileContent::Browse;
                self.clear_open_file_state();
            }
            FileContent::GitChanges(..) => {
                if tree.status(&viewer.path).is_none() && viewer.path != tree.root() {
                    viewer.path = tree.root().to_path_buf();
                    self.file_watch = None;
                }
                self.reload_changes(window, cx);
            }
            FileContent::Browse if tree.changes_only() && !clean => {
                self.load_changes(None, 0, window, cx);
            }
            _ => {}
        }
    }

    fn changes_content(
        &self,
        first: usize,
        total: usize,
        diffs: GitDiffs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FileContent {
        let (document, read) = self.changes_document(first, total, diffs, cx);
        // No extension, so no grammar: it stops colouring partway through a long diff.
        let content = file_content(
            Path::new("changes"),
            document.text.into_bytes(),
            1,
            None,
            true,
            window,
            cx,
        );
        let FileContent::Source(editor) = content else {
            return FileContent::Error("The changes could not be shown as text.".into());
        };
        // The diff's own line numbers say nothing about the files.
        editor.update(cx, |state, cx| state.set_line_number(false, window, cx));
        let decorations = editor.update(cx, |state, cx| {
            state.create_decorations_collection(document.decorations, cx)
        });
        FileContent::GitChanges(editor, read, decorations)
    }

    /// One text holding each file's diff under its name and state.
    fn changes_document(
        &self,
        first: usize,
        total: usize,
        diffs: GitDiffs,
        cx: &gpui::App,
    ) -> (Document, ChangesRead) {
        let heading = HighlightStyle {
            font_weight: Some(gpui::FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let theme = cx.hull_theme();
        let color = |color: gpui::Rgba| HighlightStyle {
            color: Some(color.into()),
            ..Default::default()
        };
        let (added, removed, hunk) = (
            color(theme.status_running),
            color(theme.status_error),
            color(theme.text_muted),
        );
        let mut document = Document::default();
        let mut files = Vec::with_capacity(diffs.files.len());
        if first > 0 {
            let earlier = if first == 1 {
                "1 earlier file isn’t shown. Choose it in the list to read it.".to_owned()
            } else {
                format!("{first} earlier files aren’t shown. Choose one in the list to read it.")
            };
            document.line(&earlier, None);
            document.line("", None);
        }
        let rest = total.saturating_sub(first + diffs.read);
        for (path, diff) in diffs.files {
            if !files.is_empty() {
                document.line("", None);
            }
            files.push((path.clone(), document.lines));
            let shown = self
                .project_folders
                .as_ref()
                .and_then(|folders| folders.display(&path))
                .unwrap_or_else(|| path.clone());
            let mut name = without_control_and_bidi(&shown.to_string_lossy());
            if let Some(status) = self.file_tree.as_ref().and_then(|tree| tree.status(&path)) {
                name.push_str(" · ");
                name.push_str(tree::git_status(status).1);
            }
            if diff.as_ref().is_ok_and(|diff| diff.truncated) {
                name.push_str(" (truncated)");
            }
            document.line(&name, Some(heading));
            // Git calls a file text when the NUL comes late, but the viewer cannot hold one.
            let diff = diff.and_then(|diff| {
                if diff.text.contains('\0') {
                    Err("It has binary content.".to_owned())
                } else {
                    Ok(diff)
                }
            });
            match diff {
                Ok(diff) => {
                    let text = diff.text.strip_suffix('\n').unwrap_or(&diff.text);
                    for line in text.split('\n') {
                        let line = line.strip_suffix('\r').unwrap_or(line);
                        let style = match line.as_bytes().first() {
                            Some(b'+') => Some(added),
                            Some(b'-') => Some(removed),
                            Some(b'@') => Some(hunk),
                            _ => None,
                        };
                        document.line(line, style);
                    }
                }
                Err(reason) => {
                    let reason = without_control_and_bidi(&reason.replace('\n', " "));
                    document.line(&format!("Couldn’t show this diff. {reason}"), None);
                }
            }
        }
        if rest > 0 {
            let more = if rest == 1 {
                "1 more file isn’t shown. Choose it in the list to read it.".to_owned()
            } else {
                format!(
                    "{rest} more files aren’t shown. Choose one in the list to read from there."
                )
            };
            document.line("", None);
            document.line(&more, None);
        }
        let read = ChangesRead {
            files,
            first,
            end: first + diffs.read,
            total,
        };
        (document, read)
    }

    /// The file picked from all changes, when there is one on disk to open.
    pub(super) fn picked_change(&self) -> Option<PathBuf> {
        let viewer = self
            .file_viewer
            .as_ref()
            .filter(|viewer| matches!(viewer.content, FileContent::GitChanges(..)))?;
        let status = self.file_tree.as_ref()?.status(&viewer.path)?;
        (status != GitFileStatus::Deleted).then(|| viewer.path.clone())
    }
}
