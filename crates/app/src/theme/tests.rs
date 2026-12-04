use super::Theme;
use crate::view_model::AppSeatStatus;
use gpui::{IntoElement, Modifiers, Render, WindowAppearance, div, point, prelude::*, px, size};
use std::{cell::RefCell, rc::Rc};

struct ListRowHoverHarness {
    transitions: Rc<RefCell<Vec<bool>>>,
}

impl Render for ListRowHoverHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let transitions = self.transitions.clone();
        let theme = Theme::for_appearance(WindowAppearance::Light, false);
        div().size_full().child(
            theme
                .list_row(div().id("list-row").h(px(40.)), false)
                .on_hover(move |hovered, _, _| {
                    transitions.borrow_mut().push(*hovered);
                }),
        )
    }
}

#[gpui::test]
fn list_row_hover_covers_its_full_width_without_a_real_pointer(cx: &mut gpui::TestAppContext) {
    let transitions = Rc::new(RefCell::new(Vec::new()));
    let (view, cx) = cx.add_window_view(|_, _| ListRowHoverHarness {
        transitions: transitions.clone(),
    });
    cx.simulate_resize(size(px(320.), px(120.)));
    cx.run_until_parked();
    cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(point(px(400.), px(80.)), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(point(px(319.), px(1.)), None, Modifiers::default());
    cx.run_until_parked();

    assert_eq!(&*transitions.borrow(), &[true, false, true]);
    drop(view);
}

thread_local! {
    static GLASS_TINTS: RefCell<Vec<(String, gpui::Hsla)>> = const { RefCell::new(Vec::new()) };
    static GLASS_RADII: RefCell<Vec<(String, gpui::Pixels)>> = const { RefCell::new(Vec::new()) };
}

struct GlassStateHarness {
    ink: Rc<RefCell<Vec<(&'static str, gpui::Hsla)>>>,
}

impl Render for GlassStateHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        use gpui_component::{Disableable as _, Selectable as _, button::ButtonVariants as _};
        let ink = self.ink.clone();
        let icon = move |state| {
            let ink = ink.clone();
            gpui::canvas(
                move |_, window, _| ink.borrow_mut().push((state, window.text_style().color)),
                |_, (), _, _| {},
            )
            .size(px(8.))
        };
        div()
            .child(
                gpui_component::button::Button::new("glass-icon-enabled")
                    .ghost()
                    .glass()
                    .child(icon("enabled")),
            )
            .child(
                gpui_component::button::Button::new("glass-icon-disabled")
                    .ghost()
                    .glass()
                    .disabled(true)
                    .child(icon("disabled")),
            )
            .child(
                gpui_component::button::Button::new("glass-enabled")
                    .primary()
                    .glass()
                    .label("Enabled"),
            )
            .child(
                gpui_component::button::Button::new("glass-disabled")
                    .primary()
                    .glass()
                    .disabled(true)
                    .label("Disabled")
                    .child(icon("primary-disabled")),
            )
            .child(
                gpui_component::button::Button::new("glass-selected")
                    .primary()
                    .glass()
                    .selected(true)
                    .label("Selected"),
            )
    }
}

#[gpui::test]
fn native_glass_uses_disabled_and_selected_material_roles(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(gpui_component::button::ButtonGlass(|_, id, _, tint| {
            GLASS_TINTS.with_borrow_mut(|tints| tints.push((id, tint)));
            Some(div().into_any_element())
        }));
    });
    GLASS_TINTS.with_borrow_mut(Vec::clear);
    let ink = Rc::new(RefCell::new(Vec::new()));
    let (_, window) = cx.add_window_view(|_, _| GlassStateHarness { ink: ink.clone() });
    let (foreground, primary_disabled) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let theme = gpui_component::Theme::global(cx);
        (
            theme.colors.foreground,
            theme.disabled_primary_foreground.unwrap(),
        )
    });
    let ink = ink.borrow();
    let color = |name| ink.iter().find(|(state, _)| *state == name).unwrap().1;
    let enabled_ink = color("enabled");
    let disabled_ink = color("disabled");
    assert_eq!(
        color("primary-disabled"),
        primary_disabled,
        "disabled Primary Glass keeps its semantic ink"
    );
    assert_eq!(
        enabled_ink, foreground,
        "enabled glass icon uses full primary ink"
    );
    assert_eq!(
        disabled_ink,
        foreground.opacity(0.5),
        "disabled glass icon uses half-opacity primary ink"
    );
    GLASS_TINTS.with_borrow(|tints| {
        let tint = |name: &str| tints.iter().find(|(id, _)| id.contains(name)).unwrap().1;
        let enabled = tint("glass-enabled");
        let disabled = tint("glass-disabled");
        let selected = tint("glass-selected");
        assert!(
            disabled.a < enabled.a,
            "disabled material must not use the enabled tint"
        );
        assert_ne!(
            selected, enabled,
            "selected material must use its selected role"
        );
    });
}

#[gpui::test]
fn shared_buttons_use_glass_and_24_28_point_sizes(cx: &mut gpui::TestAppContext) {
    use crate::components::{ActionSize, ActionVariant, action_button};

    struct Harness;
    impl Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .child(
                    action_button(
                        "shared-button-small",
                        ActionVariant::Outline,
                        ActionSize::Small,
                    )
                    .label("Compact")
                    .debug_selector(|| "shared-button-small".to_owned()),
                )
                .child(
                    action_button(
                        "shared-button-medium",
                        ActionVariant::Outline,
                        ActionSize::Default,
                    )
                    .label("Regular")
                    .debug_selector(|| "shared-button-medium".to_owned()),
                )
                .child(
                    action_button("send", ActionVariant::Primary, ActionSize::Default)
                        .rounded_full(),
                )
                .child(action_button(
                    "square",
                    ActionVariant::IconSquare,
                    ActionSize::Default,
                ))
                .child(
                    action_button("pill", ActionVariant::Primary, ActionSize::Default)
                        .label("Connect"),
                )
        }
    }
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(gpui_component::button::ButtonGlass(|_, id, radius, _| {
            GLASS_RADII.with_borrow_mut(|radii| radii.push((id, radius)));
            Some(div().into_any_element())
        }));
    });
    GLASS_RADII.with_borrow_mut(Vec::clear);
    let (_, window) = cx.add_window_view(|_, _| Harness);
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        window
            .debug_bounds("shared-button-small")
            .unwrap()
            .size
            .height,
        px(24.),
    );
    assert_eq!(
        window
            .debug_bounds("shared-button-medium")
            .unwrap()
            .size
            .height,
        px(28.),
    );
    GLASS_RADII.with_borrow(|radii| {
        let radius = |name: &str| radii.iter().find(|(id, _)| id.contains(name)).unwrap().1;
        assert!(radius("attach") >= px(12.));
        assert!(radius("mic") >= px(14.));
        assert!(radius("send") >= px(14.));
        assert_eq!(radius("square"), px(crate::theme::CONTROL_RADIUS));
        assert_eq!(radius("pill"), px(crate::theme::CONTROL_HEIGHT / 2.));
    });
}

#[gpui::test]
fn primary_hover_and_press_stay_distinct_and_readable(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        for increased_contrast in [false, true] {
            let theme = Theme::for_appearance(appearance, increased_contrast);
            cx.update(|cx| {
                theme.apply_to_kit(cx);
                let colors = &gpui_component::Theme::global(cx).colors;
                assert_ne!(colors.button_primary_hover, colors.button_primary_active);
                for fill in [colors.button_primary_hover, colors.button_primary_active] {
                    assert_ne!(fill, colors.button_primary);
                    let fill: gpui::Rgba = fill.into();
                    assert_eq!(fill.a, 1.0, "fill must not inherit its host surface");
                    assert!(contrast_ratio(colors.button_primary_foreground.into(), fill) >= 4.5);
                }
            });
        }
    }
}

#[test]
fn pressed_selected_action_remains_distinct_and_readable_in_both_themes() {
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        let theme = Theme::for_appearance(appearance, false);
        assert_ne!(theme.pressed, theme.selected);
        assert_ne!(theme.pressed, theme.hover);
        assert!(contrast_ratio(theme.text, theme.pressed) >= 4.5);
    }
}

#[test]
fn dark_text_tokens_meet_minimum_contrast_on_all_surfaces() {
    let dark = Theme::for_appearance(WindowAppearance::Dark, false);
    let text_tokens = [
        ("text", dark.text),
        ("faint text", dark.text_faint),
        ("accent", dark.accent),
    ];
    let surfaces = [
        ("background", dark.bg),
        ("surface", dark.surface),
        ("raised", dark.raised),
        ("hover", dark.hover),
        ("selected", dark.selected),
    ];

    for (token_name, token) in text_tokens {
        for (surface_name, surface) in surfaces {
            let ratio = contrast_ratio(token, surface);
            assert!(
                ratio >= 4.5,
                "{token_name} on {surface_name} has contrast {ratio:.2}:1"
            );
        }
    }
}

#[test]
fn dark_skeleton_fill_remains_visible_on_loading_surfaces() {
    for appearance in [WindowAppearance::Dark, WindowAppearance::VibrantDark] {
        for increase_contrast in [false, true] {
            let theme = Theme::for_appearance(appearance, increase_contrast);
            let minimum = if increase_contrast { 3.0 } else { 2.0 };

            for (surface_name, surface) in [("background", theme.bg), ("surface", theme.surface)] {
                let ratio = contrast_ratio(theme.skeleton_fill(), surface);
                assert!(
                    ratio >= minimum,
                    "skeleton on {surface_name} has contrast {ratio:.2}:1 in {appearance:?}, increased={increase_contrast}"
                );
            }
        }
    }
}

#[test]
fn status_marks_keep_three_to_one_contrast_on_roster_surfaces() {
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        for increase_contrast in [false, true] {
            let theme = Theme::for_appearance(appearance, increase_contrast);
            for status in [
                AppSeatStatus::Running,
                AppSeatStatus::Waiting,
                AppSeatStatus::Idle,
                AppSeatStatus::Unknown,
                AppSeatStatus::Failed,
                AppSeatStatus::Stale,
            ] {
                let color = theme.status_mark_color(status, increase_contrast);
                for background in [theme.surface, theme.hover, theme.selected] {
                    assert!(
                        contrast_ratio(composite(color, background), background) >= 3.0,
                        "{status:?} on {background:?} in {appearance:?}, increased={increase_contrast}"
                    );
                }
            }
        }
    }
}

fn contrast_ratio(foreground: gpui::Rgba, background: gpui::Rgba) -> f32 {
    let foreground = relative_luminance(foreground);
    let background = relative_luminance(background);
    let (lighter, darker) = if foreground > background {
        (foreground, background)
    } else {
        (background, foreground)
    };
    (lighter + 0.05) / (darker + 0.05)
}

fn relative_luminance(color: gpui::Rgba) -> f32 {
    fn linearize(channel: f32) -> f32 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }

    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}

fn composite(foreground: gpui::Rgba, background: gpui::Rgba) -> gpui::Rgba {
    let alpha = foreground.a;
    gpui::Rgba {
        r: foreground.r * alpha + background.r * (1.0 - alpha),
        g: foreground.g * alpha + background.g * (1.0 - alpha),
        b: foreground.b * alpha + background.b * (1.0 - alpha),
        a: 1.0,
    }
}
