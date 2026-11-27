use super::{Composer, ComposerEvent, ProjectScopeChooser};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{Anchor, Context, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_component::{
    Disableable as _, Icon, IconName,
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};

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
        } else {
            theme.text_muted
        };
        let projects = scope.projects.clone();
        let clear = Self::emit(cx, ComposerEvent::ProjectScopeChanged(None));
        let chooser = cx.weak_entity();
        Button::new("hull-project-scope")
            .accessibility_id("hull-project-scope")
            .accessibility_label(format!("Project for this message: {label}"))
            .ghost()
            .disabled(self.status.sending)
            .h(px(24.))
            .max_w(px(180.))
            .rounded(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(ink)
                    .child(Icon::new(IconName::Folder).size(px(14.)).flex_shrink_0())
                    .child(div().min_w_0().truncate().child(label))
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(10.))
                            .flex_shrink_0(),
                    ),
            )
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let clear = clear.clone();
                let menu = menu.min_w(px(280.)).scrollable(true).item(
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
