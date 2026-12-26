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
}

impl ChangesRead {
    fn line_of(&self, path: &Path) -> Option<usize> {
        self.files
            .iter()
            .find(|(shown, _)| shown == path)
            .map(|(_, line)| *line)
    }
}

/// The diffs from `first` on, moved down to start at `wanted` when one read does not reach it.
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

    /// Shows all changes, scrolled to `pick` when one file was asked for.
    pub(super) fn show_changes(
        &mut self,
        pick: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = &pick
            && let Some(viewer) = &mut self.file_viewer
            && let FileContent::GitChanges(editor, read, _) = &viewer.content
            && let Some(line) = read.line_of(path)
        {
            scroll_to_line(editor, line, cx);
            viewer.path.clone_from(path);
            self.watch_open_file(path, window, cx);
            self.focus_file_preview(window, cx);
            cx.notify();
            return;
        }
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
        self.focus_file_preview(window, cx);
        let data = self.data.clone();
        self.file_viewer_task = Some(cx.spawn_in(window, async move |this, cx| {
            let wanted = pick
                .as_ref()
                .and_then(|pick| files.iter().position(|(_, path)| path == pick));
            let result = read_changes(&data, &files, 0, wanted).await;
            this.update_in(cx, |this, window, cx| {
                if !this.file_viewer.as_ref().is_some_and(|viewer| {
                    viewer.path == shown && matches!(viewer.content, FileContent::LoadingChanges)
                }) {
                    return;
                }
                let content = match result {
                    Ok((_, diffs)) if diffs.files.is_empty() => {
                        FileContent::Error("No uncommitted changes were found.".into())
                    }
                    Ok((first, diffs)) => {
                        this.changes_content(first, files.len(), diffs, window, cx)
                    }
                    Err(reason) => FileContent::Error(reason.into()),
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
                            return;
                        };
                        replace_text(editor, &document.text, window, cx);
                        decorations.set(document.decorations, cx);
                        *read = new;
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
                self.show_changes(None, window, cx);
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
        let content = file_content(
            Path::new("changes.diff"),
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
        // The kit's diff grammar colors removed lines as keywords; they should read as removals.
        let removed = HighlightStyle {
            color: Some(cx.hull_theme().status_error.into()),
            ..Default::default()
        };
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
            match diff {
                Ok(diff) => {
                    let text = diff.text.strip_suffix('\n').unwrap_or(&diff.text);
                    for line in text.split('\n') {
                        let line = line.strip_suffix('\r').unwrap_or(line);
                        document.line(line, line.starts_with('-').then_some(removed));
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
        (document, ChangesRead { files, first })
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
