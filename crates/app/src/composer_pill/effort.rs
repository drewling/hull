use gpui::{Anchor, Context, IntoElement, Styled as _, px};
use gpui_component::{
    Disableable as _, Sizable as _,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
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
        Button::new("composer-effort")
            .small()
            .outline()
            .h(px(CONTROL_HEIGHT_SM))
            .rounded(px(CONTROL_HEIGHT_SM / 2.))
            .px(px(spacing::XS))
            .text_size(px(META_SIZE))
            .label(format!("Effort: {current}"))
            .tooltip("Change reasoning effort for this model route")
            .dropdown_caret(true)
            .disabled(self.status.effort_saving || self.status.sending)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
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
                                let _ = composer.update(cx, |_, cx| {
                                    cx.emit(ComposerEvent::EffortChanged(route, choice));
                                });
                            }),
                    )
                })
            })
    }
}
