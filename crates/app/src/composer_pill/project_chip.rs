use super::{Composer, ComposerEvent, ProjectScopeChooser};
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT_SM, INLINE_ICON_SIZE, META_SIZE, spacing};
use gpui::{Anchor, Context, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_component::{
    Disableable as _, Icon, IconName,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
};

const PROJECT_CHIP_WIDTH: f32 = 140.0;
const PROJECT_CHOOSER_WIDTH: f32 = 280.0;

impl Composer {
    pub(super) fn project_chip(
        &self,
        scope: &ProjectScopeChooser,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let selected = scope.selected;
        let project = scope.projects.iter().find(|(id, _)| Some(*id) == selected);
        let unavailable = selected.is_some() && project.is_none();
        let label = match project {
            Some((_, name)) => name.clone(),
            None if unavailable => "Project unavailable".to_owned(),
            None => "No project".to_owned(),
        };
        let theme = cx.hull_theme();
        let ink = if unavailable {
            theme.status_error
        } else if selected.is_some() {
            theme.text
        } else {
            theme.text_muted
        };
        let projects = scope.projects.clone();
        let clear = Self::emit(cx, ComposerEvent::ProjectScopeChanged(None));
        let chooser = cx.weak_entity();
        Button::new("hull-project-scope")
            .accessibility_id("hull-project-scope")
            .accessibility_label(format!("Project for this message: {label}"))
            .outline()
            .bg(theme.bg)
            .border_color(theme.border)
            .disabled(self.status.sending)
            .h(px(CONTROL_HEIGHT_SM))
            .w(px(PROJECT_CHIP_WIDTH))
            .rounded(px(CONTROL_HEIGHT_SM / 2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .min_w_0()
                    .gap(px(spacing::XXS))
                    .text_size(px(META_SIZE))
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(INLINE_ICON_SIZE))
                            .text_color(theme.text_muted)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(ink)
                            .child(label),
                    )
                    .child(
                        div()
                            .w(px(spacing::XS))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(spacing::MD))
                                    .text_color(theme.text_muted)
                                    .flex_shrink_0(),
                            ),
                    ),
            )
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let clear = clear.clone();
                let menu = menu
                    .min_w(px(PROJECT_CHOOSER_WIDTH))
                    .max_w(px(PROJECT_CHOOSER_WIDTH))
                    .scrollable(true)
                    .label("Project for this message")
                    .item(
                        PopupMenuItem::new("No project")
                            .checked(selected.is_none())
                            .on_click(move |event, window, cx| clear(event, window, cx)),
                    );
                projects.iter().fold(menu, |menu, (id, name)| {
                    let id = *id;
                    let chooser = chooser.clone();
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(Some(id) == selected)
                            .on_click(move |_, _, cx| {
                                chooser
                                    .update(cx, |_, cx| {
                                        cx.emit(ComposerEvent::ProjectScopeChanged(Some(id)));
                                    })
                                    .ok();
                            }),
                    )
                })
            })
    }
}
