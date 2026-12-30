//! Routine editor: the form, its schedule fields and the recurrence rules it edits.
use super::labels::weekday_label;
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::dialogs::WindowDialogExt as _;
use gpui_kit::TestSupportExt as _;

const ROUTINE_INSTRUCTION_HEIGHT: f32 = 92.0;
const SEAT_SELECT_WIDTH: f32 = 160.0;
const SCHEDULE_SELECT_WIDTH: f32 = 148.0;
const TIME_INPUT_WIDTH: f32 = 100.0;
const ACTION_WIDTH: f32 = 68.0;
const DELETE_WIDTH: f32 = 136.0;

fn routine_choice_menu(menu: gpui_component::menu::PopupMenu) -> gpui_component::menu::PopupMenu {
    menu.min_w(px(200.)).max_w(px(200.))
}

impl RoutinesView {
    pub(in crate::routines_view) fn render_editor_content(
        &self,
        intent: &Rc<()>,
        owner: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let intent = intent.clone();
        let owner = owner.clone();
        let target_name = self
            .selected_target
            .and_then(|id| self.seat_names.get(&id))
            .map_or("No seat available", |(name, _)| name.as_str());
        div()
            .id("routine-editor-content")
            .key_context("RoutineEditor")
            .capture_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if this
                        .editor_dialog
                        .as_ref()
                        .is_some_and(|(current_owner, current)| {
                            current_owner.as_ref() == Some(&owner) && Rc::ptr_eq(current, &intent)
                        })
                    {
                        this.handle_editor_key_down(event, window, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(spacing::SM))
            .child(
                div()
                    .id("routine-editor-fields")
                    .min_h_0()
                    .overflow_y_scroll()
                    // The scroll area clips its sides too; leave a focus ring room on each.
                    .px(px(3.))
                    .mx(px(-3.))
                    .track_scroll(&self.editor_scroll)
                    .child(self.render_editor_fields(target_name, cx)),
            )
            .when_some(self.editor_error, |panel, error| {
                panel.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .child(error),
                )
            })
            .into_any_element()
    }

    pub(in crate::routines_view) fn render_editor_footer(
        &self,
        intent: &Rc<()>,
        owner: &FocusHandle,
        save: &crate::components::DefaultAction,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let key_intent = intent.clone();
        let key_owner = owner.clone();
        div()
            .id("routine-editor-footer")
            .key_context("RoutineEditor")
            .capture_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if this
                        .editor_dialog
                        .as_ref()
                        .is_some_and(|(current_owner, current)| {
                            current_owner.as_ref() == Some(&key_owner)
                                && Rc::ptr_eq(current, &key_intent)
                        })
                    {
                        this.handle_editor_key_down(event, window, cx);
                    }
                }),
            )
            .w_full()
            .child(self.render_editor_actions(intent, owner, save, cx).w_full())
    }

    pub(in crate::routines_view) fn set_delete_visible(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if visible {
            if let Some((None, intent)) = self.delete_dialog.as_ref() {
                self.mount_delete_dialog(intent.clone(), window, cx);
            }
        } else if let Some((owner, _)) = self.delete_dialog.as_mut()
            && let Some(owner) = owner.take()
        {
            window.close_owned_dialog(&owner, cx);
        }
    }

    pub(in crate::routines_view) fn mount_delete_dialog(
        &mut self,
        intent: Rc<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mounted = Rc::new(std::cell::RefCell::new(None::<FocusHandle>));
        let slot = mounted.clone();
        let rendered_intent = intent.clone();
        let view = cx.weak_entity();
        // Confirming or cancelling clears `confirm_delete` before the dialog leaves, so the
        // routine it names is kept here to draw the exit.
        let named = Rc::new(std::cell::RefCell::new(None));
        let owner = window.open_owned_alert_dialog(cx, move |dialog, _, app| {
            let Some(owner) = slot.borrow().clone() else {
                return dialog;
            };
            let Some(view) = view.upgrade() else {
                return dialog;
            };
            view.update(app, |view, cx| {
                if let Some(routine) = &view.confirm_delete {
                    named.borrow_mut().replace(routine.clone());
                }
                let Some(routine) = named.borrow().clone() else {
                    return dialog;
                };
                view.render_delete_dialog(dialog, (&owner, &rendered_intent), &routine, cx)
            })
        });
        *mounted.borrow_mut() = Some(owner.clone());
        self.delete_dialog = Some((Some(owner), intent));
    }

    fn render_delete_dialog(
        &self,
        dialog: gpui_component::dialog::AlertDialog,
        (owner, intent): (&FocusHandle, &Rc<()>),
        routine: &RoutineDefinition,
        cx: &mut Context<Self>,
    ) -> gpui_component::dialog::AlertDialog {
        let selection = self.selection;
        let id = routine.id;
        let revision = routine.revision;
        let current_owner = owner.clone();
        let current_intent = intent.clone();
        let current = move |view: &RoutinesView| {
            view.selection == selection
                && view
                    .confirm_delete
                    .as_ref()
                    .is_some_and(|routine| routine.id == id && routine.revision == revision)
                && view.delete_dialog.as_ref().is_some_and(|(owner, intent)| {
                    owner.as_ref() == Some(&current_owner) && Rc::ptr_eq(intent, &current_intent)
                })
        };
        let cancel_current = current.clone();
        let cancel_owner = owner.clone();
        let escape_view = cx.weak_entity();
        let escape_current = current.clone();
        let confirm_owner = owner.clone();
        dialog
            .title("Delete routine?")
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .close_button(false)
            .on_ok(|_, _, _| false)
            // Escape clears the pending delete exactly as the Cancel button does.
            .on_cancel(move |_, _, app| {
                escape_view
                    .update(app, |this, cx| {
                        let current = escape_current(this);
                        if current {
                            this.confirm_delete = None;
                            this.delete_dialog = None;
                            cx.notify();
                        }
                        current
                    })
                    .unwrap_or(false)
            })
            .child(
                div()
                    .debug_selector(|| "routine-delete-copy".to_owned())
                    .text_size(px(META_SIZE))
                    .line_height(px(15.0))
                    .child(format!(
                        "\"{}\" will be removed from this project.",
                        routine.work.outcome
                    )),
            )
            .footer(
                crate::components::dialog_footer(cx)
                    .child(
                        action_button(
                            "routine-delete-cancel",
                            ActionVariant::Default,
                            ActionSize::Default,
                        )
                        .label("Cancel")
                        .w(px(ACTION_WIDTH))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if cancel_current(this) {
                                    this.confirm_delete = None;
                                    this.delete_dialog = None;
                                    window.close_owned_dialog(&cancel_owner, cx);
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        action_button(
                            "routine-delete-confirm",
                            ActionVariant::Destructive,
                            ActionSize::Default,
                        )
                        .label("Delete routine")
                        .w(px(DELETE_WIDTH))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if current(this) {
                                    this.delete_dialog = None;
                                    window.close_owned_dialog(&confirm_owner, cx);
                                    this.confirm_delete(cx);
                                }
                            },
                        )),
                    ),
            )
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
                    .flex()
                    .flex_col()
                    .gap(px(spacing::ICON_GAP))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Name"),
                    )
                    .child(Input::new(&self.outcome_input).aria_label("Name").w_full()),
            )
            .child(self.render_instruction(cx))
            .child(self.render_target_picker(target_name, cx))
            .child(self.render_editor_schedule(cx))
            .child(self.render_report_delivery_toggle(cx))
            .when(self.editing.is_none(), |fields| {
                let weak = cx.weak_entity();
                let intent = self
                    .editor_dialog
                    .as_ref()
                    .map(|(_, intent)| intent.clone());
                let enabled = self.create_enabled;
                let status = if enabled {
                    "Enabled"
                } else {
                    "Enabled · starts paused"
                };
                fields.child(
                    crate::components::focus_reveal_region(
                        self.editor_scroll.clone(),
                        &self.create_enabled_focus,
                        &self.create_enabled_was_focused,
                    )
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("routine-enabled-label")
                            .role(gpui::Role::Label)
                            .aria_label(status)
                            .child(status)
                            .test_support(),
                    )
                    .child(
                        crate::components::toggle(
                            "routine-create-enabled",
                            enabled,
                            self.mutation_busy,
                            cx,
                        )
                        .track_focus(&self.create_enabled_focus)
                        .accessibility_label("Enable routine when created")
                        .on_change(move |checked, _, window, cx| {
                            drop(weak.update(cx, |view, cx| {
                                if view.editor_open
                                    && view.editing.is_none()
                                    && !view.mutation_busy
                                    && view.create_enabled == enabled
                                    && view
                                        .editor_dialog
                                        .as_ref()
                                        .zip(intent.as_ref())
                                        .is_some_and(|((_, current), rendered)| {
                                            Rc::ptr_eq(current, rendered)
                                        })
                                {
                                    view.discard_failed_save(window, cx);
                                    view.create_enabled = checked;
                                    cx.notify();
                                }
                            }));
                        }),
                    ),
                )
            })
    }

    fn render_report_delivery_toggle(&self, cx: &mut Context<Self>) -> gpui::Div {
        let weak = cx.weak_entity();
        let intent = self
            .editor_dialog
            .as_ref()
            .map(|(_, intent)| intent.clone());
        let report_requested = self.report_requested;
        crate::components::focus_reveal_region(
            self.editor_scroll.clone(),
            &self.report_requested_focus,
            &self.report_requested_was_focused,
        )
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .id("routine-report-delivery-label")
                .role(gpui::Role::Label)
                .aria_label("Deliver each report")
                .child("Deliver each report")
                .test_support(),
        )
        .child(
            crate::components::toggle(
                "routine-report-delivery",
                report_requested,
                self.mutation_busy,
                cx,
            )
            .track_focus(&self.report_requested_focus)
            .accessibility_label("Deliver each routine report")
            .on_change(move |checked, _, window, cx| {
                drop(weak.update(cx, |view, cx| {
                    if view.editor_open
                        && !view.mutation_busy
                        && view.report_requested == report_requested
                        && view
                            .editor_dialog
                            .as_ref()
                            .zip(intent.as_ref())
                            .is_some_and(|((_, current), rendered)| Rc::ptr_eq(current, rendered))
                    {
                        view.discard_failed_save(window, cx);
                        view.report_requested = checked;
                        cx.notify();
                    }
                }));
            }),
        )
    }

    fn render_target_picker(&self, target_name: &str, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let mut targets = self.seat_names.iter().collect::<Vec<_>>();
        targets.sort_by(|(left_id, (left, _)), (right_id, (right, _))| {
            left.cmp(right).then_with(|| left_id.cmp(right_id))
        });
        let targets = targets
            .into_iter()
            .map(|(id, (name, icon))| (*id, name.clone(), icon.clone()))
            .collect::<Vec<_>>();
        let selected = self.selected_target;
        let weak = cx.weak_entity();
        let mut content = h_flex().items_center().gap(px(spacing::XXS));
        if let Some(id) = selected {
            let icon = self
                .seat_names
                .get(&id)
                .and_then(|(_, icon)| icon.as_deref());
            let (path, tone) = crate::seat_symbol::seat_icon(id, icon);
            content = content.child(
                gpui::svg()
                    .path(path)
                    .size(px(crate::theme::ICON_SIZE))
                    .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
            );
        }
        let button = crate::components::select_trigger("routine-target", targets.is_empty(), cx)
            .accessibility_label("Seat")
            .w(px(SEAT_SELECT_WIDTH))
            .max_w_full()
            .disabled(targets.is_empty())
            .child(content.min_w_0().child(target_name.to_owned()));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child("Seat"),
            )
            .child(button.dropdown_menu(move |menu, _, cx| {
                targets.iter().fold(
                    routine_choice_menu(menu).scrollable(true),
                    |menu, (id, name, icon)| {
                        let id = *id;
                        let weak = weak.clone();
                        let (path, tone) = crate::seat_symbol::seat_icon(id, icon.as_deref());
                        let icon = gpui_component::Icon::empty()
                            .path(path)
                            .text_color(crate::seat_symbol::seat_tone(&cx.hull_theme(), tone));
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .icon(icon)
                                .checked(selected == Some(id))
                                .on_click(move |_, window, cx| {
                                    weak.update(cx, |view, cx| {
                                        if view.selected_target != Some(id) {
                                            view.discard_failed_save(window, cx);
                                            view.selected_target = Some(id);
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            }))
    }

    fn render_instruction(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child("Work instruction"),
            )
            .child(
                Textarea::new(&self.instruction_input)
                    .aria_label("Work instruction")
                    .w_full()
                    .h(px(ROUTINE_INSTRUCTION_HEIGHT)),
            )
    }

    pub(in crate::routines_view) fn render_editor_schedule(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let zone = interval::schedule_zone(
            self.editing
                .as_ref()
                .filter(|_| self.frequency == Frequency::Repeats)
                .map(|r| &r.recurrence),
        );
        let zone_label = zone.iana_name().map_or_else(
            || "Local time".to_owned(),
            |zone| format!("Time zone: {zone}"),
        );
        let choices = [Frequency::Once, Frequency::Repeats];
        let weak = cx.weak_entity();
        let selected = self.frequency;

        let schedule = h_flex()
            .w_full()
            .min_w_0()
            .track_focus(&self.schedule_focus)
            .on_prepaint(crate::components::reveal_focused(
                self.editor_scroll.clone(),
                self.schedule_focus.clone(),
                self.schedule_was_focused.clone(),
            ))
            .flex_wrap()
            .items_end()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Schedule"),
                    )
                    .child(
                        crate::components::select_trigger("routine-frequency", false, cx)
                            .label(self.frequency.label())
                            .w(px(SCHEDULE_SELECT_WIDTH))
                            .max_w_full()
                            .dropdown_menu(move |menu, _, _| {
                                choices.into_iter().fold(
                                    routine_choice_menu(menu),
                                    |menu, frequency| {
                                        let weak = weak.clone();
                                        menu.item(
                                            PopupMenuItem::new(frequency.label())
                                                .checked(frequency == selected)
                                                .on_click(move |_, window, cx| {
                                                    weak.update(cx, |view, cx| {
                                                        view.select_frequency(frequency, window, cx)
                                                    })
                                                    .ok();
                                                }),
                                        )
                                    },
                                )
                            }),
                    ),
            );
        if self.frequency == Frequency::Repeats {
            return self.render_interval(schedule, zone_label, cx);
        }
        let schedule = schedule
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Time"),
                    )
                    .child(
                        InputGroup::new("routine-time-group")
                            .w(px(TIME_INPUT_WIDTH))
                            .invalid(self.time_error_visible)
                            .input(Input::new(&self.time_input).aria_label("Time")),
                    )
                    .when(self.time_error_visible, |field| {
                        field.child(
                            div()
                                .id("routine-time-error")
                                .aria_label(INVALID_TIME_MESSAGE)
                                .test_support()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(INVALID_TIME_MESSAGE),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(zone_label),
            );

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::SM))
            .child(schedule)
            .when(self.frequency == Frequency::Once, |fields| {
                fields.child(
                    crate::components::focus_reveal_region(
                        self.editor_scroll.clone(),
                        &self.date_picker.read(cx).focus_handle(cx),
                        &self.date_was_focused,
                    )
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Date"),
                    )
                    .child(
                        DatePicker::new(&self.date_picker)
                            .placeholder("Choose date")
                            .w_auto()
                            .max_w_full(),
                    ),
                )
            })
    }

    pub(in crate::routines_view) fn editor_save_action(
        &self,
        intent: &Rc<()>,
        owner: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> crate::components::DefaultAction {
        let (save_intent, save_owner) = (intent.clone(), owner.clone());
        let weak = cx.weak_entity();
        let enabled = !(self.editor_save_blocked()
            || parse_clock(&self.time_input.read(cx).value()).is_none_or(|(h, m)| {
                self.frequency == Frequency::Repeats
                    && self.build_editor_recurrence(h, m, cx).is_err()
            })
            || self.selected_target.is_none()
            || self.edit_base_state == super::EditBaseState::Stale);
        crate::components::DefaultAction::new(enabled, move |window, app| {
            weak.update(app, |this, cx| {
                if this
                    .editor_dialog
                    .as_ref()
                    .is_some_and(|(current_owner, current)| {
                        current_owner.as_ref() == Some(&save_owner)
                            && Rc::ptr_eq(current, &save_intent)
                    })
                {
                    this.begin_save(window, cx);
                }
            })
            .ok();
        })
    }

    pub(in crate::routines_view) fn render_editor_actions(
        &self,
        intent: &Rc<()>,
        owner: &FocusHandle,
        save: &crate::components::DefaultAction,
        cx: &mut Context<Self>,
    ) -> gpui_component::dialog::DialogFooter {
        let cancel_intent = intent.clone();
        let cancel_owner = owner.clone();
        crate::components::dialog_footer(cx)
            .child(
                action_button(
                    "routine-editor-cancel",
                    ActionVariant::Default,
                    ActionSize::Default,
                )
                .label("Cancel")
                .w(px(ACTION_WIDTH))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this
                        .editor_dialog
                        .as_ref()
                        .is_some_and(|(current_owner, current)| {
                            current_owner.as_ref() == Some(&cancel_owner)
                                && Rc::ptr_eq(current, &cancel_intent)
                        })
                    {
                        this.close_editor(window, cx);
                    }
                })),
            )
            .child(
                save.button("routine-editor-save")
                    .label(if self.mutation_busy {
                        "Saving…"
                    } else {
                        "Save"
                    }),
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
        Recurrence::Interval { .. } | Recurrence::OneOff { .. } => None,
    }
}

pub(in crate::routines_view) fn one_off_schedule(
    original: Option<&Recurrence>,
    date: jiff::civil::Date,
    time: jiff::civil::Time,
    zone: &jiff::tz::TimeZone,
) -> Result<Recurrence, &'static str> {
    let original = match original {
        Some(Recurrence::OneOff { at }) => Some(*at),
        _ => None,
    };
    local_instant(original, date, time, zone).map(|at| Recurrence::OneOff { at })
}

pub(in crate::routines_view) fn local_instant(
    original: Option<Timestamp>,
    date: jiff::civil::Date,
    time: jiff::civil::Time,
    zone: &jiff::tz::TimeZone,
) -> Result<Timestamp, &'static str> {
    if let Some(at) = original {
        let local = at.as_utc().to_zoned_datetime(zone.clone());
        if local.date() == date && local.hour() == time.hour() && local.minute() == time.minute() {
            return Ok(at);
        }
    }
    let time = zone.to_ambiguous_timestamp(date.to_datetime(time));
    if matches!(time.offset(), jiff::tz::AmbiguousOffset::Gap { .. }) {
        return Err("That time does not exist on the selected date.");
    }
    time.earlier()
        .ok()
        .and_then(Timestamp::from_utc)
        .ok_or("Choose a valid date and time.")
}

pub(in crate::routines_view) fn recurrence_time(recurrence: &Recurrence) -> String {
    let time = match recurrence {
        Recurrence::OneOff { at } | Recurrence::Interval { first: at, .. } => {
            let local = at.as_utc().to_zoned_datetime(jiff::tz::TimeZone::system());
            return local.strftime("%H:%M").to_string();
        }
        Recurrence::Daily { at_local, .. }
        | Recurrence::Weekly { at_local, .. }
        | Recurrence::Monthly { at_local, .. } => at_local,
    };
    format!("{:02}:{:02}", time.hour(), time.minute())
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

impl RoutinesView {
    fn render_interval(
        &self,
        schedule: gpui::Div,
        zone_label: String,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use interval::Field;
        let theme = cx.hull_theme();
        let fields = &self.interval;
        let result = parse_clock(&self.time_input.read(cx).value()).map(|(hour, minute)| {
            fields.snapshot(cx).schedule(
                self.editing.as_ref(),
                self.date_picker.read(cx).date(),
                jiff::civil::time(hour, minute, 0, 0),
            )
        });
        let error = result.as_ref().and_then(|result| result.as_ref().err());
        let message = |field| match error {
            Some((Field::BelowStarted(n), _)) if field == Field::Runs => {
                Some(format!("This routine has already run {n} times."))
            }
            Some((which, message)) if *which == field => Some((*message).to_owned()),
            _ => None,
        };
        let field = |label: &'static str, control: gpui::AnyElement, error: Option<String>| {
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .max_w_full()
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                        .child(label),
                )
                .child(control)
                .when_some(error, |d, e| {
                    d.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(e),
                    )
                })
        };
        let input = |label: &'static str,
                     id: &'static str,
                     state: &Entity<InputState>,
                     error: Option<String>| {
            field(
                label,
                InputGroup::new(id)
                    .w(px(match label {
                        "Every" => 64.,
                        "Runs" | "End time" => 88.,
                        _ => TIME_INPUT_WIDTH,
                    }))
                    .invalid(error.is_some())
                    .input(Input::new(state).aria_label(label))
                    .into_any_element(),
                error,
            )
        };
        let date = |label: &'static str, state: &Entity<DatePickerState>, error| {
            field(
                label,
                DatePicker::new(state)
                    .placeholder("Choose date")
                    .w(px(SCHEDULE_SELECT_WIDTH))
                    .max_w_full()
                    .into_any_element(),
                error,
            )
        };
        let row = || {
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap(px(spacing::SM))
        };
        let selected = fields.ends;
        let ends = self.repeat_select(
            "routine-ends",
            selected.label(),
            SCHEDULE_SELECT_WIDTH,
            [Ends::Never, Ends::Runs, Ends::Time].map(|choice| {
                (
                    choice.label().to_owned(),
                    choice == selected,
                    RepeatChoice::End(choice),
                )
            }),
            cx,
        );
        let limit = row().child(field("Ends", ends, None));
        let limit = match selected {
            Ends::Never => limit,
            Ends::Runs => limit.child(input(
                "Runs",
                "routine-runs",
                &fields.runs,
                message(Field::Runs),
            )),
            Ends::Time => limit
                .child(date("End date", &fields.date, message(Field::Date)))
                .child(input(
                    "End time",
                    "routine-until",
                    &fields.time,
                    message(Field::Time),
                )),
        };
        let singular = fields.every.read(cx).value().trim().parse::<u64>() == Ok(1);
        let unit = self.repeat_select(
            "routine-unit",
            fields.unit.label(singular),
            120.,
            [
                Unit::Minutes,
                Unit::Hours,
                Unit::Days,
                Unit::Weeks,
                Unit::Months,
            ]
            .map(|choice| {
                (
                    choice.label(singular).to_owned(),
                    fields.unit == choice,
                    RepeatChoice::Unit(choice),
                )
            }),
            cx,
        );
        let schedule = schedule
            .items_start()
            .child(input(
                "Every",
                "routine-every",
                &fields.every,
                message(Field::Every),
            ))
            .child(field("Unit", unit, None));
        let schedule = match fields.unit {
            Unit::Months => schedule.child(field(
                "Day of month",
                self.repeat_select(
                    "routine-month-day",
                    fields.month_day.to_string(),
                    88.,
                    (1..=31).map(|day| {
                        (
                            day.to_string(),
                            fields.month_day == day,
                            RepeatChoice::MonthDay(day),
                        )
                    }),
                    cx,
                ),
                None,
            )),
            Unit::Weeks => schedule.child(field(
                "Days",
                self.repeat_select(
                    "routine-days",
                    weekly_pattern_label(&fields.days),
                    SCHEDULE_SELECT_WIDTH,
                    (1..=7).filter_map(|i| {
                        jiff::civil::Weekday::from_monday_one_offset(i)
                            .ok()
                            .map(|day| {
                                (
                                    weekday_label(i).to_owned(),
                                    fields.days.contains(&day),
                                    RepeatChoice::Day(day),
                                )
                            })
                    }),
                    cx,
                ),
                message(Field::Days),
            )),
            _ => schedule,
        };
        let summary = result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|recurrence| {
                schedule_summary(recurrence, self.editing.as_ref(), Timestamp::now())
            });
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(spacing::SM))
            .child(schedule)
            .child(
                row()
                    .child(date("Starts", &self.date_picker, message(Field::First)))
                    .child(input(
                        "Time",
                        "routine-time-group",
                        &self.time_input,
                        self.time_error_visible
                            .then(|| INVALID_TIME_MESSAGE.to_owned()),
                    ))
                    .child(
                        div()
                            .self_end()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(zone_label),
                    ),
            )
            .child(limit)
            .when_some(summary, |fields, summary| {
                fields.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(summary),
                )
            })
    }

    fn repeat_select(
        &self,
        id: &'static str,
        label: impl Into<gpui::SharedString>,
        width: f32,
        choices: impl IntoIterator<Item = (String, bool, RepeatChoice)>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let choices = choices.into_iter().collect::<Vec<_>>();
        let weak = cx.weak_entity();
        crate::components::select_trigger(id, false, cx)
            .label(label)
            .w(px(width))
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(
                    routine_choice_menu(menu),
                    |menu, (label, selected, choice)| {
                        let choice = *choice;
                        let weak = weak.clone();
                        menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(*selected)
                                .on_click(move |_, window, cx| {
                                    // The editor may have closed with its window.
                                    weak.update(cx, |view, cx| {
                                        view.discard_failed_save(window, cx);
                                        let fields = &mut view.interval;
                                        match choice {
                                            RepeatChoice::Unit(unit) => fields.unit = unit,
                                            RepeatChoice::End(end) => fields.ends = end,
                                            RepeatChoice::MonthDay(day) => fields.month_day = day,
                                            RepeatChoice::Day(day) => {
                                                if fields.days.contains(&day) {
                                                    fields.days.retain(|d| *d != day);
                                                } else {
                                                    fields.days.push(day);
                                                    fields
                                                        .days
                                                        .sort_by_key(|d| d.to_monday_one_offset());
                                                }
                                            }
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            })
            .into_any_element()
    }
}

impl Ends {
    fn label(self) -> &'static str {
        match self {
            Self::Runs => "After runs",
            Self::Time => "On date",
            Self::Never => "Never",
        }
    }
}

#[derive(Clone, Copy)]
enum RepeatChoice {
    Unit(Unit),
    End(Ends),
    Day(jiff::civil::Weekday),
    MonthDay(u8),
}
