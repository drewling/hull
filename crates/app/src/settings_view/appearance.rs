use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WindowAppearance, div, img,
    prelude::FluentBuilder as _, px,
};

use super::SettingsView;
use crate::app_icon::{self, AppIcon};
use crate::components::{
    ActionSize, ActionVariant, action_button, settings_group, settings_page, settings_row,
    settings_row_shell, settings_section,
};
use crate::theme::{ActiveHullTheme as _, META_SIZE, SURFACE_RADIUS, Theme, spacing};
use crate::voice_preferences::VoicePreferences;

/// The theme previews in Molecules > Settings / Theme choice.
const PREVIEW_WIDTH: f32 = 128.0;
const PREVIEW_HEIGHT: f32 = 80.0;

struct AppearanceSaveToast;

impl SettingsView {
    /// Applies a choice at once and saves it, with one Retry toast when saving fails.
    fn save_look(
        &mut self,
        save: impl Fn(&mut VoicePreferences) -> Result<(), String> + Clone + 'static,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        window.remove_toast::<AppearanceSaveToast>(cx);
        let saved = save(cx.global_mut::<VoicePreferences>());
        let system = cx.window_appearance();
        crate::shell::apply_theme(system, cx);
        cx.notify();
        if saved.is_ok() {
            return;
        }
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<AppearanceSaveToast>()
                .message("Couldn’t save appearance.")
                .with_dismiss("dismiss-appearance-save")
                .action(move |_, _| {
                    let (weak, save) = (weak.clone(), save.clone());
                    crate::components::toast_retry("appearance-save-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| view.save_look(save.clone(), window, cx))
                                .ok();
                        },
                    )
                }),
            cx,
        );
    }

    /// Settings and the command palette both choose the theme through here.
    pub(crate) fn choose_appearance(
        &mut self,
        appearance: Option<WindowAppearance>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.save_look(
            move |preferences| preferences.set_appearance(appearance),
            window,
            cx,
        );
    }

    /// Shows `icon` in the Dock at once and saves it for the next launch.
    fn choose_app_icon(
        &mut self,
        icon: AppIcon,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        if !app_icon::apply(icon) {
            window.push_toast(
                crate::toast_stack::Notice::error()
                    .id::<AppearanceSaveToast>()
                    .message("That icon isn’t available."),
                cx,
            );
            return;
        }
        self.save_look(
            move |preferences| preferences.set_app_icon(icon),
            window,
            cx,
        );
    }

    pub(super) fn render_appearance(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let preferences = cx.try_global::<VoicePreferences>();
        let appearance = preferences.and_then(|preferences| preferences.appearance);
        let app_icon = preferences
            .map(|preferences| preferences.app_icon)
            .unwrap_or_default();
        let contrast_chosen =
            preferences.is_some_and(|preferences| preferences.increase_contrast.is_some());
        let transparency_chosen =
            preferences.is_some_and(|preferences| preferences.reduce_transparency.is_some());
        let themes = [
            (None, "System"),
            (Some(WindowAppearance::Light), "Light"),
            (Some(WindowAppearance::Dark), "Dark"),
        ]
        .map(|(choice, label)| {
            let picture = theme_preview(choice)
                .border_1()
                .border_color(theme.border)
                .when(choice == appearance, |preview| {
                    preview.border_2().border_color(theme.accent)
                });
            (choice, label, picture)
        });
        let icons = AppIcon::ALL.map(|icon| {
            let side = px(app_icon::PREVIEW_SIZE);
            let picture = div()
                .border_2()
                .rounded(px(SURFACE_RADIUS + spacing::XXXS))
                .border_color(if icon == app_icon {
                    theme.accent
                } else {
                    gpui::transparent_black().into()
                })
                .p(px(spacing::XXS))
                .child(match app_icon::preview(icon) {
                    Some(image) => img(image).size(side).into_any_element(),
                    None => div().size(side).into_any_element(),
                });
            (icon, icon.label(), picture)
        });
        let themes = radio_choices(
            ("settings-theme", "Theme"),
            themes,
            appearance,
            &self.theme_focus,
            Self::choose_appearance,
            window,
            cx,
        );
        let icons = radio_choices(
            ("settings-app-icon", "App icon"),
            icons,
            app_icon,
            &self.app_icon_focus,
            Self::choose_app_icon,
            window,
            cx,
        );
        let choice_group = |choices: gpui::AnyElement| {
            settings_group(cx).child(settings_row_shell().child(div().w_full().child(choices)))
        };
        let theme_section = settings_section(
            "Theme",
            Some("System follows macOS."),
            choice_group(themes.into_any_element()),
            cx,
        );
        let icon_section = settings_section(
            "App icon",
            Some("Shown in the Dock."),
            choice_group(icons.into_any_element()),
            cx,
        );
        type Save = fn(&mut VoicePreferences, Option<bool>) -> Result<(), String>;
        let switches: [(_, _, _, _, _, _, Save); 2] = [
            (
                "settings-increase-contrast",
                "settings-increase-contrast-follow",
                "Increase contrast",
                "Stronger borders and text.",
                theme.increase_contrast,
                contrast_chosen,
                VoicePreferences::set_increase_contrast,
            ),
            (
                "settings-reduce-transparency",
                "settings-reduce-transparency-follow",
                "Reduce transparency",
                "Solid sidebar and buttons.",
                theme.reduce_transparency,
                transparency_chosen,
                VoicePreferences::set_reduce_transparency,
            ),
        ];
        let mut accessibility = settings_group(cx);
        for (id, follow_id, title, help, on, chosen, save) in switches {
            let weak = cx.weak_entity();
            let switch = crate::components::toggle(id, on, false, cx)
                .accessibility_label(title)
                .on_change(move |checked, _, window, cx| {
                    weak.update(cx, |view, cx| {
                        view.save_look(
                            move |preferences| save(preferences, Some(checked)),
                            window,
                            cx,
                        );
                    })
                    .ok();
                });
            let follow = chosen.then(|| {
                action_button(follow_id, ActionVariant::Default, ActionSize::Default)
                    .label("Follow macOS")
                    .accessibility_label(format!("Follow macOS for {title}"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.save_look(move |preferences| save(preferences, None), window, cx);
                    }))
            });
            accessibility = accessibility.child(
                settings_row(title, Some(help), cx)
                    .children(follow)
                    .child(switch),
            );
        }
        settings_page("Appearance", "Choose how Hull looks.", None, cx)
            .child(theme_section)
            .child(icon_section)
            .child(settings_section(
                "Accessibility",
                Some("Follows macOS until you change it."),
                accessibility,
                cx,
            ))
    }
}

/// A row of pictured choices with one Tab stop: arrows move the choice and wrap.
fn radio_choices<T: Copy + PartialEq + 'static, const N: usize>(
    (id, label): (&'static str, &'static str),
    choices: [(T, &'static str, gpui::Div); N],
    selected: T,
    focus: &gpui::FocusHandle,
    choose: fn(&mut SettingsView, T, &mut gpui::Window, &mut Context<SettingsView>),
    window: &gpui::Window,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement + use<T, N> {
    let theme = cx.hull_theme();
    let values = choices.each_ref().map(|(value, ..)| *value);
    let items = choices
        .into_iter()
        .enumerate()
        .map(|(index, (value, name, picture))| {
            div()
                .id((id, index))
                .role(gpui::Role::RadioButton)
                .aria_toggled(gpui::Toggled::from(value == selected))
                .aria_label(name)
                .min_w(px(app_icon::PREVIEW_SIZE + spacing::SM))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(spacing::XXS))
                .rounded(px(SURFACE_RADIUS))
                .hover(move |style| style.bg(theme.hover))
                .active(move |style| style.bg(theme.selected))
                .child(picture)
                .child(div().text_size(px(META_SIZE)).child(name))
                .on_click(cx.listener(move |view, _, window, cx| {
                    choose(view, value, window, cx);
                }))
        })
        .collect::<Vec<_>>();
    let group = div()
        .id(id)
        .role(gpui::Role::RadioGroup)
        .aria_label(label)
        .flex()
        .flex_wrap()
        .gap(px(spacing::MD))
        .children(items)
        .on_key_down(
            cx.listener(move |view, event: &gpui::KeyDownEvent, window, cx| {
                let forward = match event.keystroke.key.as_str() {
                    "right" | "down" => true,
                    "left" | "up" => false,
                    _ => return,
                };
                let current = values.iter().position(|value| *value == selected);
                if let Some(value) = crate::list_nav::step_wrapping(current, N, forward)
                    .and_then(|next| values.get(next))
                {
                    choose(view, *value, window, cx);
                }
                window.prevent_default();
                cx.stop_propagation();
            }),
        );
    crate::theme::focus_ring_on(group, focus, window, cx)
}

/// A small window drawn in a theme's own colours; System is light on the left, dark on the right.
fn theme_preview(appearance: Option<WindowAppearance>) -> gpui::Div {
    let radius = px(SURFACE_RADIUS - 1.0);
    let (first, second) = match appearance {
        Some(appearance) => (appearance, None),
        None => (WindowAppearance::Light, Some(WindowAppearance::Dark)),
    };
    let split = second.is_some();
    // The sidebar width and the two text bars' share of the page, as drawn.
    let (sidebar, long, short) = if split {
        (24.0, 1.0, 1.0)
    } else {
        (36.0, 0.9, 0.63)
    };
    let page = |appearance| {
        let colors = Theme::for_appearance(appearance, false);
        let bar = |share| {
            div()
                .w(gpui::relative(share))
                .h(px(6.0))
                .rounded_full()
                .bg(colors.selected)
        };
        let pill = if colors.dark {
            colors.raised
        } else {
            colors.surface
        };
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .pl(px(spacing::SM))
            .pr(px(spacing::COMPACT))
            .pt(px(spacing::SM))
            .pb(px(spacing::COMPACT))
            .bg(colors.bg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(bar(long))
                    .child(bar(short)),
            )
            .child(div().w_full().h(px(14.0)).rounded_full().bg(pill))
    };
    div()
        .w(px(PREVIEW_WIDTH))
        .h(px(PREVIEW_HEIGHT))
        .flex()
        .rounded(px(SURFACE_RADIUS))
        .child(
            div()
                .w(px(sidebar))
                .h_full()
                .flex_shrink_0()
                .rounded_l(radius)
                .bg(Theme::for_appearance(first, false).surface),
        )
        .child(
            page(first)
                // The light half ends at the middle of the preview.
                .when(split, |page| {
                    page.flex_none().w(px(PREVIEW_WIDTH / 2.0 - sidebar))
                })
                .when(!split, |page| page.rounded_r(radius)),
        )
        .children(second.map(|appearance| page(appearance).rounded_r(radius)))
}

#[cfg(test)]
mod tests {
    use super::super::SettingsPage;
    use super::*;
    use crate::toast_stack::ToastWindowExt as _;
    use gpui::AppContext as _;

    #[gpui::test]
    fn choosing_appearance_applies_it_and_offers_retry_when_saving_fails(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::theme::init_test_app);
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, b"").unwrap();
        cx.update(|cx| {
            cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
                &blocked,
            )));
        });
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let settings = cx.new(|cx| SettingsView::new(window, cx));
            *capture.borrow_mut() = Some(settings.clone());
            gpui_kit::base::Root::new(settings, window, cx)
        });
        let settings = slot.borrow().clone().unwrap();
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.choose_appearance(Some(WindowAppearance::Dark), window, cx);
            });
            assert!(cx.hull_theme().dark);
            assert!(window.has_toast::<AppearanceSaveToast>(cx));
        });
    }

    #[gpui::test]
    fn arrow_keys_choose_the_app_icon_and_wrap(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
                dir.path(),
            )));
        });
        let (settings, window) = cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.page = SettingsPage::Appearance;
                view.app_icon_focus.focus(window, cx);
                cx.notify();
            });
        });
        window.run_until_parked();
        for (key, expected) in [("left", AppIcon::Ember), ("right", AppIcon::Classic)] {
            window.simulate_keystrokes(key);
            window.update(|_, cx| {
                let preferences = cx.global::<crate::voice_preferences::VoicePreferences>();
                assert_eq!(preferences.app_icon, expected);
            });
        }
    }
}
