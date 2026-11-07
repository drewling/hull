use super::*;

impl AppShell {
    pub(in crate::shell) fn render_away_content(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        shell: &gpui::WeakEntity<AppShell>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.focus_away_done_when_pending(window, cx);
        self.mark_visible_away_snapshot(cx);
        let content = self.render_away_header(theme, shell);
        let content = if self.away.interval.is_some() {
            self.render_loaded_away_content(content, theme, shell, cx)
        } else {
            self.render_unloaded_away_content(content, theme, cx)
        };
        div()
            .id("away-briefing-scroll")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .py(px(spacing::XL))
                        .child(content),
                ),
            )
            .into_any_element()
    }

    fn focus_away_done_when_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.away.focus_done_pending {
            self.away.focus_done_pending = false;
            let done_focus = window
                .with_id("away-briefing-scroll", |window| {
                    window.with_id(std::any::type_name::<Button>(), |window| {
                        window
                            .use_keyed_state("away-briefing-dismiss", cx, |_, cx| cx.focus_handle())
                    })
                })
                .read(cx)
                .clone();
            #[cfg(test)]
            let _ = self.away.done_focus.replace(done_focus.clone());
            cx.on_next_frame(window, move |shell, window, cx| {
                if shell.destination == AppDestination::AwayBriefing {
                    done_focus.focus(window, cx);
                }
            });
        }
    }

    fn mark_visible_away_snapshot(&self, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.away.snapshot_high_water
            && should_mark_snapshot_seen(self.destination, snapshot, &self.away)
        {
            let weak = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |shell, _cx| {
                    if should_mark_snapshot_seen(shell.destination, snapshot, &shell.away) {
                        shell.away.seen_snapshot = Some(snapshot);
                    }
                });
            });
        }
    }

    fn render_away_header(&self, theme: &Theme, shell: &gpui::WeakEntity<AppShell>) -> gpui::Div {
        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(page_title("While you were away"))
                .child(
                    Button::new("away-briefing-dismiss")
                        .label("Done")
                        .small()
                        .ghost()
                        .on_click({
                            let weak = shell.clone();
                            move |_, window, cx| {
                                let _ = weak.update(cx, |shell, cx| {
                                    shell.dismiss_away_briefing(window, cx);
                                });
                            }
                        }),
                ),
        );
        if let Some(interval) = &self.away.interval {
            let away_since = crate::format::local_month_day_time(interval.started_at);
            let label = match interval.ended {
                Some(end) => format!(
                    "Away since {away_since} · Returned {}",
                    crate::format::local_month_day_time(end.returned_at)
                ),
                None => format!("Away since {away_since}"),
            };
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        if let Some(error) = &self.away.status_error {
            content = content.child(div().text_color(theme.status_waiting).child(error.clone()));
        }
        content = content.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Only recorded activity is shown."),
        );
        content
    }

    fn render_loaded_away_content(
        &mut self,
        mut content: gpui::Div,
        theme: &Theme,
        shell: &gpui::WeakEntity<AppShell>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        #[cfg(any(test, feature = "offscreen-capture"))]
        let long_reference = self
            .away
            .capture_scenario
            .is_some_and(AwayCaptureScenario::has_long_reference);
        #[cfg(not(any(test, feature = "offscreen-capture")))]
        let long_reference = false;
        for item in &self.away.items {
            let project = briefing_project_destination(item.project, &self.project_items);
            content = content.child(briefing_item(item, theme, shell, long_reference, project));
        }
        if let Some(notice) = self.render_away_incomplete_notice(theme, cx) {
            content = content.child(notice);
        }
        if self.away.briefing_error.is_some() {
            let message = if self.away.items.is_empty() {
                BRIEFING_LOAD_ERROR
            } else {
                "Some items could not be loaded."
            };
            content = content.child(self.render_away_retry(message, theme, cx));
        } else if self.away.page_loading {
            content = content.child(loading_state(
                "Loading what happened while you were away…",
                theme,
            ));
        } else if self.away.items.is_empty() && self.away.context.is_some() {
            content = content.child(empty_state(
                IconName::Inbox,
                "Nothing to show from your time away.",
                "Hull lists what happened here after you step away and come back.",
                theme,
            ));
        }
        content
    }

    fn render_away_incomplete_notice(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let incomplete = self.away.briefing_incomplete.as_ref()?;
        let mut message = format!(
            "One recorded event was too large to read, so some activity may be missing. {} projects were checked in full and {} were not.",
            incomplete.fully_scanned_projects.len(),
            incomplete.projects_not_fully_scanned.len(),
        );
        if incomplete.tool_activity_may_be_incomplete {
            message.push_str(" Tool activity may be incomplete too.");
        }
        let mut notice = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .pt(px(spacing::MD))
            .text_size(px(META_SIZE))
            .text_color(theme.status_waiting)
            .child("Briefing is incomplete.")
            .child(message);
        if self.away.briefing_error.is_none() {
            notice = notice.child(
                Button::new("away-briefing-retry-incomplete")
                    .label(if self.away.page_loading {
                        "Retrying…"
                    } else {
                        "Try again"
                    })
                    .small()
                    .ghost()
                    .disabled(self.away.page_loading)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.retry_away_briefing(cx);
                    })),
            );
        }
        Some(notice)
    }

    fn render_unloaded_away_content(
        &mut self,
        content: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.away.briefing_error.is_some() {
            return content.child(self.render_away_retry(BRIEFING_LOAD_ERROR, theme, cx));
        }
        if self.away.returned_interval == ReturnedIntervalState::Checked {
            return content.child(empty_state(
                IconName::Calendar,
                "No time away recorded yet.",
                "Turn on Away when you leave and Hull will brief you here.",
                theme,
            ));
        }
        if self.away.returned_interval == ReturnedIntervalState::Loading {
            return content.child(loading_state(
                "Loading what happened while you were away…",
                theme,
            ));
        }
        content
    }

    fn render_away_retry(
        &mut self,
        message: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let can_retry = self.host_runtime_data().is_some()
            || cfg!(any(test, feature = "offscreen-capture")) && self.capture_mode;
        if can_retry {
            error_state(
                "away-briefing-retry",
                message,
                self.away.page_loading,
                cx.listener(|shell, _, _, cx| shell.retry_away_briefing(cx)),
                theme,
            )
            .into_any_element()
        } else {
            div()
                .text_color(theme.status_error)
                .child(message)
                .into_any_element()
        }
    }
}

fn briefing_item(
    item: &BriefingItem,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    long_reference: bool,
    project: Option<&hull_runtime::ProjectListItem>,
) -> impl IntoElement {
    let kind = match item.kind {
        BriefingKind::WorkCompleted => "Work completed",
        BriefingKind::DecisionAnswered => "Decision answered",
        BriefingKind::Failure => "A failure was recorded",
        BriefingKind::Blocked => "Work is blocked",
        BriefingKind::Waiting => "Waiting for a response",
        BriefingKind::Uncertain => "Outcome uncertain",
    };
    let project_reference = project.map_or_else(
        || "Project activity".to_owned(),
        |project| format!("Project: {}", project.name),
    );
    let marker_color = match item.kind {
        BriefingKind::Failure => theme.status_error,
        BriefingKind::Blocked | BriefingKind::Uncertain => theme.status_waiting,
        BriefingKind::WorkCompleted | BriefingKind::DecisionAnswered | BriefingKind::Waiting => {
            theme.text_faint
        }
    };
    let mut reference_labels = vec![project_reference];
    if item.task.is_some() {
        reference_labels.push("Task activity".to_owned());
    }
    if item.decision.is_some() {
        reference_labels.push("Decision activity".to_owned());
    }
    if item.run.is_some() {
        reference_labels.push("Run activity".to_owned());
    }
    let references = if long_reference {
        "A very long recorded reference path showing how lengthy activity details wrap and truncate in the Away briefing at a compact window width".to_owned()
    } else {
        reference_labels.join(" · ")
    };
    let evidence_count = (!item.evidence.is_empty()).then(|| {
        let count = item.evidence.len();
        let label = if count == 1 { "item" } else { "items" };
        format!("{count} evidence {label}")
    });
    let mut heading = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .child(
                    div()
                        .size(px(spacing::SM))
                        .rounded_full()
                        .bg(marker_color)
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().flex_1().truncate().child(kind)),
        );
    if let Some(actions) = briefing_item_actions(item, shell, project) {
        heading = heading.child(actions);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .w_full()
        .min_h(px(INBOX_DECISION_ROW_HEIGHT))
        .border_b_1()
        .border_color(theme.border)
        .py(px(spacing::MD))
        .child(heading)
        .child(briefing_facts(item, theme))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(div().min_w_0().flex_1().truncate().child(references))
                .when_some(evidence_count, |line, count| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_faint)
                            .child(count),
                    )
                }),
        )
}

fn briefing_item_actions(
    item: &BriefingItem,
    shell: &gpui::WeakEntity<AppShell>,
    project: Option<&hull_runtime::ProjectListItem>,
) -> Option<gpui::AnyElement> {
    let mut actions = div()
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .flex_shrink_0();
    let mut has_action = false;
    if let Some(decision) = item.decision {
        let weak = shell.clone();
        let project = item.project;
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-decision-{cursor}"))
                .label("Open decision")
                .small()
                .secondary()
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.open_inbox_decision(project, decision, window, cx);
                    });
                }),
        );
        has_action = true;
    }
    if let Some(project) = project {
        let weak = shell.clone();
        let project_id = project.id;
        let project_name = project.name.clone();
        let project_context = format!("Open project {project_name}");
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-project-{cursor}"))
                .label("Open project")
                .small()
                .ghost()
                .accessibility_label(project_context.clone())
                .tooltip(project_context)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        shell.switch_project(project_id, project_name.clone(), cx);
                    });
                }),
        );
        has_action = true;
    }
    has_action.then(|| actions.into_any_element())
}

pub(super) fn briefing_project_destination(
    project: hull_core::ProjectId,
    projects: &[hull_runtime::ProjectListItem],
) -> Option<&hull_runtime::ProjectListItem> {
    projects.iter().find(|candidate| candidate.id == project)
}

fn briefing_facts(item: &BriefingItem, theme: &Theme) -> impl IntoElement {
    let mut facts = div().w_full().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(summary) = &item.summary {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_size(px(BODY_SIZE))
                .child(summary.clone()),
        );
    }
    if let Some(reason) = &item.reason {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.text_faint)
                        .child("Why"),
                )
                .child(div().min_w_0().line_clamp(2).child(reason.clone())),
        );
    }
    if let Some(detail) = &item.detail {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .line_clamp(2)
                .child(detail.clone()),
        );
    }
    if item.summary.is_none() && item.detail.is_none() && item.reason.is_none() {
        facts = facts.child(
            empty_state_note("No details recorded.", theme)
                .w_full()
                .min_w_0(),
        );
    }
    facts
}
