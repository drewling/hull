use gpui::{Anchor, Context, DismissEvent, Focusable as _, IntoElement, prelude::*, px};
use gpui_component::{
    Disableable as _, Sizable as _,
    button::Button,
    menu::{PopupMenu, PopupMenuItem},
};
use hull_runtime::{ProviderEffort, RouteId};

use super::{Composer, ComposerEvent};
use crate::theme::{CONTROL_HEIGHT_SM, META_SIZE, spacing};

const EFFORT_MENU_WIDTH: f32 = 160.0;

impl Composer {
    pub(super) fn effort_chip(
        &self,
        route: &RouteId,
        effort: Option<ProviderEffort>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let choices = [
            (None, "Default"),
            (Some(ProviderEffort::Low), "Low"),
            (Some(ProviderEffort::Medium), "Medium"),
            (Some(ProviderEffort::High), "High"),
        ];
        let current = choices
            .iter()
            .find_map(|(choice, label)| (*choice == effort).then_some(*label))
            .unwrap_or("Default");
        let route = route.clone();
        let composer = cx.weak_entity();
        let disabled = self.status.effort_saving || self.status.sending;
        let id = format!("{}.effort", self.config.id_prefix);
        let trigger = Button::new(id.clone())
            .small()
            .outline()
            .h(px(CONTROL_HEIGHT_SM))
            .rounded(px(CONTROL_HEIGHT_SM / 2.))
            .px(px(spacing::XS))
            .text_size(px(META_SIZE))
            .label(format!("Effort: {current}"))
            .tooltip("Change reasoning effort for this model route")
            .dropdown_caret(true)
            .tab_stop(false)
            .disabled(disabled);
        if disabled {
            return trigger.into_any_element();
        }
        let trigger_focus = self.focus.effort.clone();
        let return_focus = trigger_focus.clone();
        gpui_kit::base::Popover::new(format!("{id}.popover"))
            .anchor(Anchor::BottomLeft)
            .trigger_with(move |_, window, cx| {
                crate::theme::focus_ring(trigger, &trigger_focus, window, cx).into_any_element()
            })
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                window
                    .use_keyed_state(format!("{id}.menu"), cx, |window, cx| {
                        let menu = PopupMenu::build(window, cx, |menu, _, _| {
                            let menu = menu
                                .min_w(px(EFFORT_MENU_WIDTH))
                                .max_w(px(EFFORT_MENU_WIDTH));
                            choices.into_iter().fold(menu, |menu, (choice, label)| {
                                let route = route.clone();
                                let composer = composer.clone();
                                menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(choice == effort)
                                        .on_click(move |_, _, cx| {
                                            let route = route.clone();
                                            // The composer can close before an open menu is activated.
                                            drop(composer.update(cx, |_, cx| {
                                                cx.emit(ComposerEvent::EffortChanged(
                                                    route, choice,
                                                ));
                                            }));
                                        }),
                                )
                            })
                        });
                        let focus_menu = menu.clone();
                        window.on_next_frame(move |window, cx| {
                            focus_menu.focus_handle(cx).focus(window, cx);
                        });
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                let focus = return_focus.clone();
                                if popover
                                    .update(cx, |state, cx| state.dismiss(window, cx))
                                    .is_ok()
                                {
                                    focus.focus(window, cx);
                                }
                            })
                            .detach();
                        menu
                    })
                    .read(cx)
                    .clone()
            })
            .into_any_element()
    }
}
