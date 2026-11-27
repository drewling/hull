//! Routine editor: the form, its schedule fields and the recurrence rules it edits.
use super::labels::weekday_label;
use super::*;

const ROUTINE_INSTRUCTION_HEIGHT: f32 = 92.0;
const ROUTINE_INSTRUCTION_ERROR_HEIGHT: f32 = 56.0;
const INLINE_RETRY_WIDTH: f32 = 96.0;

impl RoutinesView {
    pub(in crate::routines_view) fn render_editor(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        if !self.editor_open {
            return div().into_any_element();
        }
        let target_name = self
            .selected_target
            .and_then(|id| self.seat_names.get(&id))
            .map_or("No seat available", |(name, _)| name.as_str());
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_editor_key_down(event, window, cx);
            }))
            .child(
                div()
                    .key_context("RoutineEditor")
                    .track_focus(&self.editor_focus)
                    .tab_group()
                    .tab_stop(false)
                    .w_full()
                    .max_w(px(ROUTINES_EDITOR_MAX_WIDTH))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if self.editing.is_some() {
                                "Edit routine"
                            } else {
                                "New routine"
                            }),
                    )
                    .child(self.render_editor_fields(target_name, cx))
                    .when_some(self.editor_error, |panel, error| {
                        panel.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(error),
                        )
                    })
                    .child(self.render_editor_actions(cx)),
            )
            .into_any_element()
    }

    pub(in crate::routines_view) fn render_delete_confirmation(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let Some(routine) = self.confirm_delete.as_ref() else {
            return div().into_any_element();
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .child(
                div()
                    .w_full()
                    .max_w(px(DIALOG_WIDTH))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Delete routine?"),
                    )
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "\"{}\" will be removed from this project.",
                                routine.work.outcome
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(spacing::XS))
                            .child(
                                Button::new("routine-delete-cancel")
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("routine-delete-confirm")
                                    .label("Delete")
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::routines_view) fn render_editor_fields(
        &self,
        target_name: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Name"),
            )
            .child(Input::new(&self.outcome_input).w_full())
            .child(self.render_instruction(cx))
            .child(self.render_editor_schedule(cx))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Seat"),
                    )
                    .child(
                        Button::new("routine-target")
                            .label(target_name.to_owned())
                            .small()
                            .outline()
                            .disabled(self.seat_names.is_empty())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cycle_target(window, cx)),
                            ),
                    ),
            )
    }

    fn render_instruction(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let failed = !self.instruction_loaded && self.instruction_load_task.is_none();
        let mut field = div().flex().flex_col().gap(px(spacing::XS)).child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Work instruction"),
        );
        field = if !self.instruction_loaded || !self.instruction_editable {
            field.child(
                div()
                    .w_full()
                    .h(px(if failed {
                        ROUTINE_INSTRUCTION_ERROR_HEIGHT
                    } else {
                        ROUTINE_INSTRUCTION_HEIGHT
                    }))
                    .p(px(spacing::SM))
                    .rounded(px(crate::theme::CONTROL_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(crate::theme::BODY_SIZE))
                    .text_color(theme.text_muted)
                    .when(self.instruction_loaded, |field| {
                        field.child("This instruction has multiple parts and can’t be edited here.")
                    }),
            )
        } else {
            field.child(
                Textarea::new(&self.instruction_input)
                    .w_full()
                    .h(px(ROUTINE_INSTRUCTION_HEIGHT)),
            )
        };
        if failed && let Some(editing) = &self.editing {
            let selection = self.selection;
            let editing = editing.clone();
            let retry_id = gpui::ElementId::from("retry-routine-instruction");
            let retry = crate::components::primary_inline_retry(
                Button::new(retry_id.clone()),
                false,
                INLINE_RETRY_WIDTH,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.selection == selection {
                    this.load_instruction(editing.clone(), window, cx);
                }
            }));
            field = field.child(
                crate::components::error_state_with_button(
                    retry_id,
                    "Couldn’t load routine instruction.",
                    retry,
                    cx,
                )
                .w_full()
                .justify_between(),
            );
        }
        field
    }

    pub(in crate::routines_view) fn render_editor_schedule(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let recurrence = self.editing.as_ref().map(|item| &item.recurrence);
        let frequency_changed = self.frequency_change == super::FrequencyChange::UserSelected;
        let frequency_label = editor_frequency_label(self.weekly, frequency_changed, recurrence);
        let zone_name = recurrence.and_then(recurrence_zone_name);
        let one_off = matches!(recurrence, Some(Recurrence::OneOff { .. }));
        let show_custom_days_note = !frequency_changed
            && matches!(recurrence, Some(Recurrence::Weekly { .. }))
            && frequency_label != "Weekdays"
            && frequency_label != "Daily";

        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Schedule"),
                    )
                    .child(
                        Button::new("routine-frequency")
                            .label(frequency_label)
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_weekly(window, cx))),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Time"),
                    )
                    .child(Input::new(&self.time_input).aria_label("Time").w(px(110.)))
                    .when(zone_name.is_none(), |row| {
                        row.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("local time"),
                        )
                    }),
            )
            .when_some(zone_name, |panel, zone| {
                panel.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("Time zone: {zone}")),
                )
            })
            .when(show_custom_days_note, |panel| {
                panel.child(
                    div()
                        .w_full()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Custom days. Choose Daily or Weekdays to replace them."),
                )
            })
            .when(self.weekly.is_none() && one_off, |panel| {
                panel.child(
                    div()
                        .w_full()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("This one-off keeps its scheduled time. Choose Daily or Weekdays to change it."),
                )
            })
    }

    pub(in crate::routines_view) fn render_editor_actions(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        h_flex()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                Button::new("routine-editor-cancel")
                    .label("Cancel")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
            )
            .child(
                Button::new("routine-editor-save")
                    .label(if self.mutation_busy {
                        "Saving…"
                    } else {
                        "Save routine"
                    })
                    .small()
                    .primary()
                    .disabled(
                        self.editor_save_blocked()
                            || self.selected_target.is_none()
                            || self.edit_base_state == super::EditBaseState::Stale,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_save(window, cx);
                    })),
            )
    }
}

pub(in crate::routines_view) fn parse_clock(value: &str) -> Option<(i8, i8)> {
    let (hour, minute) = value.split_once(':')?;
    let hour = hour.parse::<i8>().ok()?;
    let minute = minute.parse::<i8>().ok()?;
    (0..=23).contains(&hour).then_some(())?;
    (0..=59).contains(&minute).then_some(())?;
    Some((hour, minute))
}

pub(in crate::routines_view) fn editor_frequency_label(
    weekly: Option<bool>,
    frequency_touched: bool,
    recurrence: Option<&Recurrence>,
) -> String {
    if !frequency_touched && let Some(recurrence) = recurrence {
        return match recurrence {
            Recurrence::OneOff { .. } => "One-time".to_owned(),
            Recurrence::Daily { .. } => "Daily".to_owned(),
            Recurrence::Monthly { .. } => "Monthly".to_owned(),
            Recurrence::Weekly { weekdays, .. } => weekly_pattern_label(weekdays),
        };
    }
    match weekly {
        Some(true) => "Weekdays".to_owned(),
        Some(false) => "Daily".to_owned(),
        None => "Choose frequency".to_owned(),
    }
}

pub(in crate::routines_view) fn weekly_pattern_label(weekdays: &[jiff::civil::Weekday]) -> String {
    let days = weekdays
        .iter()
        .map(|weekday| weekday_label(weekday.to_monday_one_offset()))
        .collect::<Vec<_>>()
        .join(", ");
    match days.as_str() {
        "Mon, Tue, Wed, Thu, Fri" => "Weekdays".to_owned(),
        "Mon, Tue, Wed, Thu, Fri, Sat, Sun" => "Daily".to_owned(),
        "" => "No days selected".to_owned(),
        _ => days,
    }
}

pub(in crate::routines_view) fn recurrence_zone_name(recurrence: &Recurrence) -> Option<&str> {
    match recurrence {
        Recurrence::Daily { zone, .. }
        | Recurrence::Weekly { zone, .. }
        | Recurrence::Monthly { zone, .. } => Some(zone.name()),
        Recurrence::OneOff { .. } => None,
    }
}

pub(in crate::routines_view) fn edited_recurring_recurrence(
    original: &Recurrence,
    weekly: bool,
    frequency_touched: bool,
    hour: i8,
    minute: i8,
) -> Option<Recurrence> {
    let at_local = match original {
        Recurrence::Daily { at_local, .. }
        | Recurrence::Weekly { at_local, .. }
        | Recurrence::Monthly { at_local, .. }
            if at_local.hour() == hour && at_local.minute() == minute =>
        {
            *at_local
        }
        _ => jiff::civil::time(hour, minute, 0, 0),
    };
    match (original, weekly, frequency_touched) {
        (
            Recurrence::Monthly {
                day_of_month, zone, ..
            },
            _,
            false,
        ) => Some(Recurrence::Monthly {
            day_of_month: *day_of_month,
            at_local,
            zone: zone.clone(),
        }),
        (
            Recurrence::Daily { zone, .. }
            | Recurrence::Weekly { zone, .. }
            | Recurrence::Monthly { zone, .. },
            false,
            _,
        ) => Some(Recurrence::Daily {
            at_local,
            zone: zone.clone(),
        }),
        (
            Recurrence::Daily { zone, .. }
            | Recurrence::Weekly { zone, .. }
            | Recurrence::Monthly { zone, .. },
            true,
            true,
        ) => Some(Recurrence::Weekly {
            weekdays: standard_weekdays(),
            at_local,
            zone: zone.clone(),
        }),
        (Recurrence::Weekly { weekdays, zone, .. }, true, false) => Some(Recurrence::Weekly {
            weekdays: weekdays.clone(),
            at_local,
            zone: zone.clone(),
        }),
        _ => None,
    }
}

pub(in crate::routines_view) fn standard_weekdays() -> Vec<jiff::civil::Weekday> {
    vec![
        jiff::civil::Weekday::Monday,
        jiff::civil::Weekday::Tuesday,
        jiff::civil::Weekday::Wednesday,
        jiff::civil::Weekday::Thursday,
        jiff::civil::Weekday::Friday,
    ]
}

pub(in crate::routines_view) fn make_recurrence(
    weekly: bool,
    hour: i8,
    minute: i8,
) -> Result<Recurrence, ()> {
    let system_zone = jiff::tz::TimeZone::system();
    let zone_name = system_zone.iana_name().unwrap_or("Etc/UTC");
    let zone = ValidatedZone::parse(zone_name).map_err(|_| ())?;
    let at_local = jiff::civil::time(hour, minute, 0, 0);
    if weekly {
        Ok(Recurrence::Weekly {
            weekdays: standard_weekdays(),
            at_local,
            zone,
        })
    } else {
        Ok(Recurrence::Daily { at_local, zone })
    }
}

pub(in crate::routines_view) fn recurrence_time(recurrence: &Recurrence) -> String {
    let time = match recurrence {
        Recurrence::OneOff { at } => {
            let local = at.as_utc().to_zoned(jiff::tz::TimeZone::system());
            return local.strftime("%H:%M").to_string();
        }
        Recurrence::Daily { at_local, .. }
        | Recurrence::Weekly { at_local, .. }
        | Recurrence::Monthly { at_local, .. } => at_local,
    };
    format!("{:02}:{:02}", time.hour(), time.minute())
}

pub(in crate::routines_view) fn unchanged_one_off(
    recurrence: &Recurrence,
    hour: i8,
    minute: i8,
) -> Option<Recurrence> {
    (matches!(recurrence, Recurrence::OneOff { .. })
        && recurrence_time(recurrence) == format!("{hour:02}:{minute:02}"))
    .then(|| recurrence.clone())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::routines_view) enum EditorKeyAction {
    Close,
    Next,
    Previous,
    Unhandled,
}

pub(in crate::routines_view) fn editor_key_action(
    key: &str,
    shift: bool,
    other_modifiers: bool,
) -> EditorKeyAction {
    if key.eq_ignore_ascii_case("escape") && !shift && !other_modifiers {
        EditorKeyAction::Close
    } else if key.eq_ignore_ascii_case("tab") && !other_modifiers {
        if shift {
            EditorKeyAction::Previous
        } else {
            EditorKeyAction::Next
        }
    } else {
        EditorKeyAction::Unhandled
    }
}
