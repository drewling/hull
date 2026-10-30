use super::super::*;
use gpui::{
    Context, Entity, EntityId, Render, TestAppContext, VisualTestContext, WindowAppearance,
};

struct ModelMenuHarness {
    props: ComposerPillProps,
    selected: Option<SeatModelTarget>,
}

impl Render for ModelMenuHarness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.props.theme;
        ComposerPill::new(self.props.clone())
            .handlers(ComposerPillHandlers {
                model_menu_open: Some(Rc::new(cx.listener(|this, open: &bool, _, cx| {
                    this.props.model_menu_open = *open;
                    if !open {
                        *this.props.model_menu.borrow_mut() = None;
                    }
                    cx.notify();
                }))),
                model_choice: Some(Rc::new(cx.listener(
                    |this, target: &SeatModelTarget, _, cx| {
                        this.selected = Some(target.clone());
                        this.props.model_menu_open = false;
                        cx.notify();
                    },
                ))),
                ..ComposerPillHandlers::default()
            })
            .model_chip(window, &theme)
    }
}

fn fixture(window: &mut Window, cx: &mut Context<ModelMenuHarness>) -> ModelMenuHarness {
    let focus = cx.focus_handle();
    ModelMenuHarness {
        selected: None,
        props: ComposerPillProps {
            id_prefix: "model-menu-test".to_owned(),
            editor: cx.new(|cx| TextareaState::new(window, cx)),
            input_label: "Work".to_owned(),
            send_label: "Send".to_owned(),
            empty_send_label: "Write work".to_owned(),
            max_width: 720.,
            show_schedule: false,
            show_routine: false,
            routine_selected: false,
            project: "Project".to_owned(),
            seat: "Seat".to_owned(),
            model: "Auto".to_owned(),
            model_choices: vec![
                ModelPickerChoice {
                    label: "Unavailable route".to_owned(),
                    detail: "Configuration changed".to_owned(),
                    target: Some(SeatModelTarget::HostDefault),
                    selected: false,
                    disabled_reason: Some("Choose another model".to_owned()),
                },
                ModelPickerChoice {
                    label: "Auto".to_owned(),
                    detail: "Configured host default".to_owned(),
                    target: Some(SeatModelTarget::HostDefault),
                    selected: true,
                    disabled_reason: None,
                },
            ],
            model_menu_open: false,
            model_menu: Rc::default(),
            model_menu_status: Some(
                "Local session: Unknown. Checked locally when this menu opened.".to_owned(),
            ),
            recovery_notice: None,
            error: None,
            notice: None,
            send_disabled_reason: None,
            progress: None,
            sending: false,
            model_picker_enabled: true,
            theme: Theme::for_appearance(WindowAppearance::Light, false),
            schedule_focus: focus.clone(),
            routine_focus: focus.clone(),
            focus_handles: ComposerPillFocusHandles {
                project: cx.focus_handle(),
                seat: cx.focus_handle(),
                model: focus,
                voice: cx.focus_handle(),
                voice_cancel: cx.focus_handle(),
                voice_stop: cx.focus_handle(),
                voice_discard: cx.focus_handle(),
                send: cx.focus_handle(),
                recovery_actions: Vec::new(),
            },
            focus_mode: ComposerFocusMode::Inline,
        },
    }
}

fn assert_navigation_skips_disabled_routes(
    view: &Entity<ModelMenuHarness>,
    window: &mut VisualTestContext,
) {
    for (key, expected) in [("up", 2), ("down", 1), ("down", 2), ("down", 1)] {
        window.simulate_keystrokes(key);
        window.update(|_, cx| {
            let menu = view
                .read(cx)
                .props
                .model_menu
                .borrow()
                .clone()
                .expect("open menu");
            assert_eq!(
                menu.read(cx).selected,
                expected,
                "skip disabled rows on {key}"
            );
            assert_eq!(view.read(cx).selected, None);
        });
    }
}

fn refresh_menu_after_credential_timeout(
    view: &Entity<ModelMenuHarness>,
    menu_id: EntityId,
    window: &mut VisualTestContext,
) {
    window.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx)
                .props
                .model_menu
                .borrow()
                .as_ref()
                .expect("same open menu")
                .entity_id(),
            menu_id,
        );
    });
    window.update(|_, cx| {
        let choices = view.read(cx).props.model_choices.clone();
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu survives refresh");
        menu.update(cx, |menu, cx| {
            menu.update_contents(
                choices,
                Some("Local session: Unknown (lookup timed out)".to_owned()),
                cx,
            );
        });
        assert!(view.read(cx).props.model_menu_open);
        assert_eq!(menu.entity_id(), menu_id);
        assert_eq!(
            menu.read(cx).status.as_deref(),
            Some("Local session: Unknown (lookup timed out)")
        );
        assert_eq!(menu.read(cx).choices[1].label, "Auto");
        assert!(menu.read(cx).choices[1].disabled_reason.is_none());
    });
}

fn activate_enabled_route_and_restore_focus(
    view: &Entity<ModelMenuHarness>,
    window: &mut VisualTestContext,
) {
    window.run_until_parked();
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert_eq!(view.read(cx).selected, Some(SeatModelTarget::HostDefault));
        assert!(!view.read(cx).props.model_menu_open);
        assert!(view.read(cx).props.focus_handles.model.is_focused(window));
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(view.read(cx).selected, Some(SeatModelTarget::HostDefault));
        assert!(!view.read(cx).props.model_menu_open);
        assert!(view.read(cx).props.focus_handles.model.is_focused(window));
    });
}

#[gpui::test]
fn model_menu_preserves_selection_on_redraw_and_never_activates_disabled_routes(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let (view, window) = cx.add_window_view(fixture);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model chip is rendered");
    window.simulate_click(chip.center(), gpui::Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let menu_id = window.update(|window, cx| {
        assert!(view.read(cx).props.model_menu_open);
        let menu = view
            .read(cx)
            .props
            .model_menu
            .borrow()
            .clone()
            .expect("open menu");
        assert!(
            menu.focus_handle(cx).is_focused(window),
            "opened menu must own keyboard focus"
        );
        assert_eq!(
            menu.read(cx).selected,
            1,
            "saved enabled choice is preselected"
        );
        menu.entity_id()
    });
    assert_navigation_skips_disabled_routes(&view, window);
    refresh_menu_after_credential_timeout(&view, menu_id, window);
    activate_enabled_route_and_restore_focus(&view, window);
}
