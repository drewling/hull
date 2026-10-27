use std::{collections::BTreeSet, path::PathBuf};

use gpui::{AnyElement, Context, FontWeight, IntoElement, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Selectable, Sizable, h_flex};
use hull_core::{CommandId, SourcePermissions};
use hull_runtime::{
    ImportAdoptionSelection, ImportCandidate, ImportPreview, ImportSourcePreview, RuntimeError,
};

use crate::shell::runtime_data::user_model::UserModelImportRequest;
use crate::theme::{BODY_SIZE, CONTROL_RADIUS, META_SIZE, SURFACE_RADIUS, Theme, spacing};

use super::UserModelView;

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
    pub(super) selected: BTreeSet<(usize, String)>,
    pub(super) picker_open: bool,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
}

impl UserModelView {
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
        let data = self.data.clone();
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
                    paths: paths.clone(),
                    loading: true,
                    ..ImportPanelState::default()
                };
                cx.notify();
            });
            let result = data.preview_user_model_import(paths).await;
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                view.import_panel.loading = false;
                match result {
                    Ok(preview) => view.import_panel.preview = Some(preview),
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

    fn toggle_import_candidate(&mut self, source: usize, id: String, cx: &mut Context<Self>) {
        let key = (source, id);
        if !self.import_panel.selected.remove(&key) {
            self.import_panel.selected.insert(key);
        }
        cx.notify();
    }

    fn select_all_import_candidates(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.import_panel.preview else {
            return;
        };
        self.import_panel.selected = preview
            .sources()
            .iter()
            .filter(|source| source.error().is_none() && source.decision_schema() == Some(1))
            .flat_map(import_selection_keys)
            .collect();
        cx.notify();
    }

    pub(super) fn adopt_selected_import(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_busy() || self.import_panel.selected.is_empty() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let Some(preview) = self.import_panel.preview.clone() else {
            return;
        };
        if !bundle.snapshot.controls.learn_enabled() {
            self.import_panel.error = Some(
                "Turn on Learn before adopting decisions. Your current model is unchanged."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        let mut selections = Vec::new();
        for source in preview.sources() {
            let candidate_ids: Vec<_> = self
                .import_panel
                .selected
                .iter()
                .filter(|(source_index, _)| *source_index == source.selection_index())
                .map(|(_, candidate_id)| candidate_id.clone())
                .collect();
            if !candidate_ids.is_empty() {
                selections.push(ImportAdoptionSelection::new(
                    source.selection_index(),
                    candidate_ids,
                    SourcePermissions::new(true, true),
                ));
            }
        }
        let selected_count = self.import_panel.selected.len();
        let data = self.data.clone();
        let model = bundle.snapshot.model;
        let expected_state = bundle.snapshot.state_revision;
        let scope = self.scope.clone();
        let paths = self.import_panel.paths.clone();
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
                    paths,
                    preview,
                    selections,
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
        let weak = cx.entity().downgrade();
        let open = weak.clone();
        let section = div()
            .w_full()
            .p(px(spacing::MD))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .border_1()
            .border_color(theme.border)
            .rounded(px(SURFACE_RADIUS))
            .bg(theme.surface)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(spacing::XXS))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Import decisions"),
                            )
                            .child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child("Preview stays on this device until you adopt selected decisions. Adopted decisions can inform Inbox suggestions."),
                            ),
                    )
                    .child(
                        div()
                            .track_focus(&self.import_focus)
                            .tab_stop(true)
                            .rounded(px(CONTROL_RADIUS))
                            .border_1()
                            .border_color(if self.import_focus.is_focused(window) {
                                theme.focus
                            } else {
                                gpui::transparent_black().into()
                            })
                            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    && !event.is_held
                                {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    view.open_import_picker(cx);
                                }
                            }))
                            .child(
                                Button::new("user-model-import-open")
                                    .label(if self.import_panel.preview.is_some() || !self.import_panel.paths.is_empty() {
                                        "Choose files…"
                                    } else {
                                        "Import…"
                                    })
                                    .small()
                                    .outline()
                                    .tab_stop(false)
                                    .disabled(
                                        self.activity.is_busy()
                                            || self.import_panel.loading
                                            || self.import_panel.picker_open,
                                    )
                                    .loading(self.import_panel.loading || self.import_panel.picker_open)
                .on_click(move |_, _, cx| {
                    let _ = open.update(cx, UserModelView::open_import_picker);
                }),
                            ),
                    ),
            );
        let mut section = section;
        if self.import_panel.loading {
            section = section.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Reading selected files locally…"),
            );
        }
        if let Some(error) = &self.import_panel.error {
            section = section.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
        }
        if let Some(preview) = &self.import_panel.preview {
            section = section.child(self.render_import_preview(preview, theme, cx));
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
        let rows = self.render_import_source_rows(sources, theme, cx);
        let controls = self.render_import_controls(learning, theme, cx);
        let mut preview_body = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .child(format!(
                        "Preview · {adoptable} adoptable · {skipped} skipped"
                    ))
                    .child(self.render_select_all(adoptable, cx)),
            )
            .children(rows);
        if learning == Some(false) {
            preview_body = preview_body.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Learning is off. Turn on Learn before adopting decisions."),
            );
        } else if learning.is_none() {
            preview_body = preview_body.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Wait for what Hull has learned to finish loading before adopting."),
            );
        }
        if adoptable == 0 {
            preview_body = preview_body.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No adoptable decisions. Plain text can be previewed but not adopted."),
            );
        }
        preview_body = preview_body.child(controls);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .text_size(px(BODY_SIZE))
            .child(preview_body)
    }

    fn render_import_source_rows(
        &self,
        sources: &[ImportSourcePreview],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for source in sources {
            let Some(path) = self.import_panel.paths.get(source.selection_index()) else {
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
            for (row_index, candidate) in source.candidates().iter().enumerate() {
                rows.push(self.render_import_candidate(
                    source.selection_index(),
                    row_index,
                    candidate,
                    structured,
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
            .label("Select all")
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
            .child(
                h_flex()
                    .gap(px(spacing::XS))
                    .child(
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
                    )
                    .child(
                        Button::new("user-model-import-adopt")
                            .label(format!("Adopt {selected_count} selected"))
                            .small()
                            .disabled(!can_adopt || selected_count == 0 || self.activity.is_busy())
                            .loading(self.activity.is_busy())
                            .on_click(move |_, _, cx| {
                                let _ = adopt.update(cx, UserModelView::adopt_selected_import);
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_import_candidate(
        &self,
        source_index: usize,
        row_index: usize,
        candidate: &ImportCandidate,
        structured: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (source_index, candidate.id().to_owned());
        let selected = !candidate.id().is_empty() && self.import_panel.selected.contains(&key);
        let label = if structured {
            format!(
                "{}  {}\n{} · {} supporting choices",
                if selected { "☑" } else { "☐" },
                candidate.situation(),
                candidate.selection_or_correction().unwrap_or_default(),
                candidate.options().len(),
            )
        } else {
            format!(
                "Preview only · {}\nPlain text cannot be adopted.",
                candidate.situation()
            )
        };
        if !structured || candidate.id().is_empty() || candidate.selection_or_correction().is_none()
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
