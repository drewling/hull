use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use gpui::{AnyElement, Context, IntoElement, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Selectable, Sizable, h_flex};
use hull_core::{CommandId, SourcePermissions};
use hull_runtime::{
    IMPORT_FILE_WINDOW_SIZE, ImportAdoptionPage, ImportAdoptionSelection, ImportCandidate,
    ImportPreview, ImportSourcePreview, RuntimeError,
};

use crate::shell::runtime_data::user_model::UserModelImportRequest;
use crate::theme::{BODY_SIZE, CONTROL_RADIUS, META_SIZE, Theme, spacing};

use super::UserModelView;
use super::render::setting_row;

#[derive(Clone, Copy)]
enum ImportCandidateMode {
    EditableStructured,
    PlainText,
}

fn import_selection_keys(source: &ImportSourcePreview) -> Vec<(usize, String)> {
    source
        .candidates()
        .iter()
        .filter(|candidate| candidate.selection_or_correction().is_some())
        .map(|candidate| (source.selection_index(), candidate.id().to_owned()))
        .collect()
}

#[derive(Default)]
pub(super) struct ImportPanelState {
    pub(super) paths: Vec<PathBuf>,
    pub(super) preview: Option<ImportPreview>,
    pub(super) page_index: usize,
    pub(super) selected: BTreeSet<(usize, String)>,
    pub(super) adoption_pages: BTreeMap<usize, ImportAdoptionPage>,
    pub(super) picker_open: bool,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
}

impl UserModelView {
    pub(super) fn import_action_disabled(&self) -> bool {
        self.activity.is_busy() || self.import_panel.loading || self.import_panel.picker_open
    }

    pub(super) fn render_import_action(
        &self,
        id: &'static str,
        label: String,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let disabled = self.import_action_disabled();
        let open = cx.entity().downgrade();
        let mut control = div().rounded(px(CONTROL_RADIUS)).border_1().border_color(
            if !disabled && self.import_focus.is_focused(window) {
                theme.focus
            } else {
                gpui::transparent_black().into()
            },
        );
        if disabled {
            // The explicit FocusHandle carries its own tab-stop setting, so a
            // div-level `.tab_stop(false)` cannot disable that tracked handle.
            // Leave it untracked while the action cannot be activated.
            control = control.tab_stop(false);
        } else {
            control = control
                .track_focus(&self.import_focus)
                .tab_stop(true)
                .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.is_held {
                        window.prevent_default();
                        cx.stop_propagation();
                        view.open_import_picker(cx);
                    }
                }));
        }
        control.child(
            Button::new(id)
                .label(label)
                .small()
                .ghost()
                .tab_stop(false)
                .disabled(disabled)
                .loading(self.import_panel.loading || self.import_panel.picker_open)
                .on_click(move |_, _, cx| {
                    let _ = open.update(cx, UserModelView::open_import_picker);
                }),
        )
    }

    pub(super) fn open_import_picker(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_busy() || self.import_panel.loading || self.import_panel.picker_open {
            return;
        }
        self.import_panel.picker_open = true;
        self.import_panel.error = None;
        cx.notify();
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import decisions".into()),
        });
        let selection = self.selection;
        cx.spawn(async move |this, cx| {
            let result = response.await;
            let paths = match result {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                Ok(Ok(Some(_) | None)) => {
                    let _ = this.update(cx, |view, cx| {
                        if view.selection == selection {
                            view.import_panel.picker_open = false;
                            cx.notify();
                        }
                    });
                    return;
                }
                Ok(Err(_)) | Err(_) => {
                    let _ = this.update(cx, |view, cx| {
                        if view.selection == selection {
                            view.import_panel.picker_open = false;
                            view.import_panel.error =
                                Some("The file chooser could not be opened. Try again.".to_owned());
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                view.import_panel = ImportPanelState {
                    paths,
                    ..ImportPanelState::default()
                };
                view.preview_import_page(0, cx);
            });
        })
        .detach();
    }

    pub(super) fn preview_import_page(&mut self, page_index: usize, cx: &mut Context<Self>) {
        if self.activity.is_busy()
            || self.import_panel.loading
            || self.import_panel.paths.is_empty()
        {
            return;
        }
        let page_start = page_index.saturating_mul(IMPORT_FILE_WINDOW_SIZE);
        if page_start >= self.import_panel.paths.len() {
            return;
        }
        let page_end = page_start
            .saturating_add(IMPORT_FILE_WINDOW_SIZE)
            .min(self.import_panel.paths.len());
        let Some(paths) = self
            .import_panel
            .paths
            .get(page_start..page_end)
            .map(<[PathBuf]>::to_vec)
        else {
            return;
        };

        self.import_panel.page_index = page_index;
        self.import_panel.preview = None;
        self.import_panel.loading = true;
        self.import_panel.error = None;
        let data = self.data.clone();
        let selection = self.selection;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data.preview_user_model_import(paths).await;
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection || view.import_panel.page_index != page_index {
                    return;
                }
                view.import_panel.loading = false;
                match result {
                    Ok(preview) => {
                        let page_start = page_index.saturating_mul(IMPORT_FILE_WINDOW_SIZE);
                        let page_end = page_start
                            .saturating_add(IMPORT_FILE_WINDOW_SIZE)
                            .min(view.import_panel.paths.len());
                        let page_paths = view
                            .import_panel
                            .paths
                            .get(page_start..page_end)
                            .map(<[PathBuf]>::to_vec)
                            .unwrap_or_default();
                        let changed = view
                            .import_panel
                            .adoption_pages
                            .get(&page_index)
                            .is_some_and(|saved| !saved.matches_page(&page_paths, &preview));
                        if changed {
                            view.import_panel.selected.retain(|(source_index, _)| {
                                *source_index < page_start || *source_index >= page_end
                            });
                            view.import_panel.adoption_pages.remove(&page_index);
                            view.import_panel.error = Some(
                                "A selected file changed since this preview. Review the updated preview before adopting."
                                    .to_owned(),
                            );
                        }
                        view.import_panel.preview = Some(preview);
                        if !changed {
                            view.cache_current_import_page();
                        }
                    }
                    Err(RuntimeError::UserModelImport(error)) => {
                        view.import_panel.error = Some(error.to_string());
                    }
                    Err(_) => {
                        view.import_panel.error = Some(
                            "Could not preview the selected files. No changes were made. Try again."
                                .to_owned(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_import_candidate(
        &mut self,
        source: usize,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let key = (source, id);
        if !self.import_panel.selected.remove(&key) {
            self.import_panel.selected.insert(key);
        }
        self.cache_current_import_page();
        cx.notify();
    }

    pub(super) fn select_all_import_candidates(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.import_panel.preview else {
            return;
        };
        self.import_panel.selected.extend(
            preview
                .sources()
                .iter()
                .filter(|source| source.error().is_none() && source.decision_schema() == Some(1))
                .flat_map(import_selection_keys),
        );
        self.cache_current_import_page();
        cx.notify();
    }

    fn cache_current_import_page(&mut self) {
        let page_index = self.import_panel.page_index;
        let page_start = page_index.saturating_mul(IMPORT_FILE_WINDOW_SIZE);
        let page_end = page_start
            .saturating_add(IMPORT_FILE_WINDOW_SIZE)
            .min(self.import_panel.paths.len());
        let Some(paths) = self
            .import_panel
            .paths
            .get(page_start..page_end)
            .map(<[PathBuf]>::to_vec)
        else {
            return;
        };
        let Some(preview) = self.import_panel.preview.clone() else {
            return;
        };
        let mut selected_by_source = BTreeMap::<usize, Vec<String>>::new();
        for (source_index, candidate_id) in &self.import_panel.selected {
            if (page_start..page_end).contains(source_index) {
                selected_by_source
                    .entry(source_index - page_start)
                    .or_default()
                    .push(candidate_id.clone());
            }
        }
        if selected_by_source.is_empty() {
            self.import_panel.adoption_pages.remove(&page_index);
            return;
        }
        let selections = preview
            .sources()
            .iter()
            .filter_map(|source| {
                selected_by_source
                    .remove(&source.selection_index())
                    .map(|candidate_ids| {
                        ImportAdoptionSelection::new(
                            source.selection_index(),
                            candidate_ids,
                            SourcePermissions::new(true, true),
                        )
                    })
            })
            .collect();
        self.import_panel.adoption_pages.insert(
            page_index,
            ImportAdoptionPage::new(paths, preview, selections),
        );
    }

    pub(super) fn adopt_selected_import(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_busy() || self.import_panel.selected.is_empty() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let model = bundle.snapshot.model;
        let expected_state = bundle.snapshot.state_revision;
        if !bundle.snapshot.controls.learn_enabled() {
            self.import_panel.error = Some(
                "Turn on Learn before adopting decisions. Your current model is unchanged."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        self.cache_current_import_page();
        let pages: Vec<_> = self.import_panel.adoption_pages.values().cloned().collect();
        if pages.is_empty() {
            return;
        }
        let selected_count = self.import_panel.selected.len();
        let data = self.data.clone();
        let scope = self.scope.clone();
        let selection = self.selection;
        self.activity = super::interaction::UserModelActivity::Mutating;
        self.import_panel.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = data
                .adopt_user_model_import(UserModelImportRequest {
                    command_id: CommandId::new(),
                    model,
                    scope,
                    expected_state,
                    pages,
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                view.activity = super::interaction::UserModelActivity::Idle;
                match outcome.result {
                    Ok(_) => {
                        view.import_panel = ImportPanelState::default();
                        view.notice_is_error = false;
                        view.notice = Some(format!(
                            "Adopted {selected_count} {}. Hull will use them from now on.",
                            if selected_count == 1 { "decision" } else { "decisions" }
                        ));
                        view.reload(cx);
                    }
                    Err(RuntimeError::UserModelImport(
                        hull_runtime::ImportParseError::ChangedSincePreview,
                    )) => {
                        view.import_panel.error = Some(
                            "A selected file changed after preview. Review it again before adopting. Your current model is unchanged.".to_owned(),
                        );
                    }
                    Err(RuntimeError::UserModelImport(error)) => {
                        view.import_panel.error = Some(format!(
                            "{error}. Your current model is unchanged. Review the preview and try again."
                        ));
                    }
                    Err(_) => {
                        view.import_panel.error = Some(
                            "Could not adopt these decisions. Your current model is unchanged. Review the files and try again.".to_owned(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_import_panel(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if self.import_panel.preview.is_some() || !self.import_panel.paths.is_empty() {
            "Choose files…"
        } else {
            "Import decisions…"
        };
        let control = self.render_import_action(
            "user-model-import-open",
            label.to_owned(),
            theme,
            window,
            cx,
        );
        let mut section = div().w_full().flex().flex_col().child(setting_row(
            "Import decisions".to_owned(),
            "Preview stays on this device until you adopt selected decisions.",
            control,
            theme,
        ));
        if self.import_panel.loading {
            section = section.child(
                div()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Reading selected files locally…"),
            );
        }
        if let Some(error) = &self.import_panel.error {
            section = section.child(
                div()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
            if self.import_panel.preview.is_none()
                && self.import_panel.paths.len() > IMPORT_FILE_WINDOW_SIZE
            {
                section = section.child(self.render_import_page_error_recovery(
                    self.import_panel.paths.len(),
                    theme,
                    cx,
                ));
            }
        }
        if let Some(preview) = &self.import_panel.preview {
            section = section.child(
                div()
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(self.render_import_preview(preview, theme, cx)),
            );
        }
        section.into_any_element()
    }

    fn render_import_preview(
        &self,
        preview: &ImportPreview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sources = preview.sources();
        let total_files = self.import_panel.paths.len();
        let page_start = self
            .import_panel
            .page_index
            .saturating_mul(IMPORT_FILE_WINDOW_SIZE);
        let page_end = page_start
            .saturating_add(IMPORT_FILE_WINDOW_SIZE)
            .min(total_files);
        let adoptable = sources
            .iter()
            .filter(|source| source.error().is_none() && source.decision_schema() == Some(1))
            .flat_map(ImportSourcePreview::candidates)
            .filter(|candidate| candidate.selection_or_correction().is_some())
            .count();
        let parsed = preview.candidate_count();
        let skipped = parsed.saturating_sub(adoptable)
            + sources
                .iter()
                .filter(|source| source.error().is_some())
                .count();
        let learning = self
            .bundle
            .as_ref()
            .map(|bundle| bundle.snapshot.controls.learn_enabled());
        let rows = self.render_import_source_rows(sources, page_start, theme, cx);
        let summary_row = h_flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(spacing::XS))
            .text_size(px(META_SIZE))
            .child(format!(
                "Preview · {adoptable} adoptable · {skipped} skipped"
            ))
            .child(self.render_select_all(adoptable, cx));
        let mut preview_body = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(summary_row);
        if total_files > IMPORT_FILE_WINDOW_SIZE {
            preview_body = preview_body
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Files {}-{} of {} · {} remaining",
                            page_start + 1,
                            page_end,
                            total_files,
                            total_files.saturating_sub(page_end),
                        )),
                )
                .child(self.render_import_page_navigation(total_files, theme, cx))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Selections stay checked when you move between pages."),
                );
        }
        preview_body = preview_body.children(rows);
        preview_body =
            preview_body.children(Self::render_import_readiness(learning, adoptable, theme));
        preview_body = preview_body.child(self.render_import_controls(learning, theme, cx));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .text_size(px(BODY_SIZE))
            .child(preview_body)
    }

    fn render_import_readiness(
        learning: Option<bool>,
        adoptable: usize,
        theme: &Theme,
    ) -> Vec<AnyElement> {
        let mut messages = Vec::new();
        if learning == Some(false) {
            messages.push(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Learning is off. Turn on Learn before adopting decisions.")
                    .into_any_element(),
            );
        } else if learning.is_none() {
            messages.push(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Wait for what Hull has learned to finish loading before adopting.")
                    .into_any_element(),
            );
        }
        if adoptable == 0 {
            messages.push(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No adoptable decisions. Plain text can be previewed but not adopted.")
                    .into_any_element(),
            );
        }
        messages
    }

    fn render_import_page_error_recovery(
        &self,
        total_files: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page_start = self
            .import_panel
            .page_index
            .saturating_mul(IMPORT_FILE_WINDOW_SIZE);
        let page_end = page_start
            .saturating_add(IMPORT_FILE_WINDOW_SIZE)
            .min(total_files);
        let retry = cx.entity().downgrade();
        div()
            .w_full()
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Files {}-{} of {total_files}",
                        page_start + 1,
                        page_end
                    )),
            )
            .child(self.render_import_page_navigation(total_files, theme, cx))
            .child(
                Button::new("user-model-import-retry-page")
                    .debug_selector(|| "user-model-import-retry-page".to_owned())
                    .label("Try again")
                    .small()
                    .ghost()
                    .disabled(self.import_panel.loading || self.activity.is_busy())
                    .on_click(move |_, _, cx| {
                        let _ = retry.update(cx, |view, cx| {
                            let page_index = view.import_panel.page_index;
                            view.preview_import_page(page_index, cx);
                        });
                    }),
            )
            .into_any_element()
    }

    fn render_import_page_navigation(
        &self,
        total_files: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page_count = total_files.div_ceil(IMPORT_FILE_WINDOW_SIZE);
        let page_index = self.import_panel.page_index;
        let previous_page = page_index.saturating_sub(1);
        let next_page = page_index.saturating_add(1);
        let previous = cx.entity().downgrade();
        let next = cx.entity().downgrade();
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(spacing::XS))
            .child(
                Button::new("user-model-import-previous-page")
                    .debug_selector(|| "user-model-import-previous-page".to_owned())
                    .label("Previous")
                    .small()
                    .ghost()
                    .disabled(
                        page_index == 0 || self.import_panel.loading || self.activity.is_busy(),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = previous.update(cx, |view, cx| {
                            view.preview_import_page(previous_page, cx);
                        });
                    }),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("Page {} of {page_count}", page_index + 1)),
            )
            .child(
                Button::new("user-model-import-next-page")
                    .debug_selector(|| "user-model-import-next-page".to_owned())
                    .label("Next")
                    .small()
                    .ghost()
                    .disabled(
                        next_page >= page_count
                            || self.import_panel.loading
                            || self.activity.is_busy(),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = next.update(cx, |view, cx| {
                            view.preview_import_page(next_page, cx);
                        });
                    }),
            )
            .into_any_element()
    }

    fn render_import_source_rows(
        &self,
        sources: &[ImportSourcePreview],
        page_start: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for source in sources {
            let source_index = page_start.saturating_add(source.selection_index());
            let Some(path) = self.import_panel.paths.get(source_index) else {
                continue;
            };
            rows.push(
                div()
                    .w_full()
                    .px(px(spacing::SM))
                    .py(px(spacing::XS))
                    .rounded(px(CONTROL_RADIUS))
                    .bg(theme.raised)
                    .text_size(px(META_SIZE))
                    .child(path.display().to_string())
                    .into_any_element(),
            );
            if let Some(error) = source.error() {
                rows.push(
                    div()
                        .pl(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .child(format!("Skipped: {error}"))
                        .into_any_element(),
                );
                continue;
            }
            let structured = source.decision_schema() == Some(1);
            let mode = if structured {
                ImportCandidateMode::EditableStructured
            } else {
                ImportCandidateMode::PlainText
            };
            for (row_index, candidate) in source.candidates().iter().enumerate() {
                rows.push(self.render_import_candidate(
                    source_index,
                    row_index,
                    candidate,
                    mode,
                    theme,
                    cx,
                ));
            }
        }
        rows
    }

    fn render_select_all(&self, adoptable: usize, cx: &mut Context<Self>) -> AnyElement {
        let select_all = cx.entity().downgrade();
        Button::new("user-model-import-select-all")
            .label("Select all on this page")
            .small()
            .ghost()
            .disabled(adoptable == 0 || self.activity.is_busy())
            .on_click(move |_, _, cx| {
                let _ = select_all.update(cx, UserModelView::select_all_import_candidates);
            })
            .into_any_element()
    }

    fn render_import_controls(
        &self,
        learning: Option<bool>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_count = self.import_panel.selected.len();
        let can_adopt = learning == Some(true);
        let cancel = cx.entity().downgrade();
        let adopt = cancel.clone();
        div()
            .pt(px(spacing::XS))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if self.activity.is_busy() {
                        "Saving selected decisions…"
                    } else {
                        "No changes have been made to what Hull has learned."
                    }),
            )
            .child({
                let actions = h_flex().gap(px(spacing::XS)).child(
                    Button::new("user-model-import-cancel")
                        .label("Cancel")
                        .small()
                        .ghost()
                        .disabled(self.activity.is_busy())
                        .on_click(move |_, _, cx| {
                            let _ = cancel.update(cx, |view, cx| {
                                view.import_panel = ImportPanelState::default();
                                cx.notify();
                            });
                        }),
                );
                actions.child(
                    Button::new("user-model-import-adopt")
                        .label(format!("Adopt {selected_count} selected"))
                        .small()
                        .disabled(!can_adopt || selected_count == 0 || self.activity.is_busy())
                        .loading(self.activity.is_busy())
                        .on_click(move |_, _, cx| {
                            let _ = adopt.update(cx, UserModelView::adopt_selected_import);
                        }),
                )
            })
            .into_any_element()
    }

    fn render_import_candidate(
        &self,
        source_index: usize,
        row_index: usize,
        candidate: &ImportCandidate,
        mode: ImportCandidateMode,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (source_index, candidate.id().to_owned());
        let selected = matches!(mode, ImportCandidateMode::EditableStructured)
            && !candidate.id().is_empty()
            && self.import_panel.selected.contains(&key);
        let label = match mode {
            ImportCandidateMode::EditableStructured => format!(
                "{}  {}\n{} · {} supporting choices",
                if selected { "☑" } else { "☐" },
                candidate.situation(),
                candidate.selection_or_correction().unwrap_or_default(),
                candidate.options().len(),
            ),
            ImportCandidateMode::PlainText => format!(
                "Preview only · {}\nPlain text cannot be adopted.",
                candidate.situation()
            ),
        };
        if !matches!(mode, ImportCandidateMode::EditableStructured)
            || candidate.id().is_empty()
            || candidate.selection_or_correction().is_none()
        {
            return div()
                .w_full()
                .p(px(spacing::SM))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(label)
                .into_any_element();
        }
        let weak = cx.entity().downgrade();
        Button::new(format!(
            "user-model-import-candidate-{source_index}-{row_index}"
        ))
        .label(label)
        .small()
        .ghost()
        .w_full()
        .selected(selected)
        .tooltip("Toggle this decision for adoption")
        .on_click(move |_, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.toggle_import_candidate(source_index, key.1.clone(), cx);
            });
        })
        .into_any_element()
    }
}
