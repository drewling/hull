use gpui::{Context, IntoElement, div, prelude::*, px};
use gpui_component::{
    Selectable,
    button::{Button, ButtonVariants},
};

use crate::{
    components::settings_section,
    idle_preferences::IdlePreferences,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};

pub(super) fn render(cx: &mut Context<super::SettingsView>) -> impl IntoElement {
    let selected = cx
        .try_global::<IdlePreferences>()
        .map_or(300, |value| value.after.as_secs());
    let error = cx
        .try_global::<IdlePreferences>()
        .and_then(|value| value.error.clone());
    let content = div()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(div().flex().flex_wrap().gap(px(spacing::SM)).children(
            [1_u64, 5, 15, 60].into_iter().map(|minutes| {
                Button::new(format!("idle-after-{minutes}"))
                    .ghost()
                    .label(format!("{minutes} min"))
                    .selected(selected == minutes * 60)
                    .tooltip(format!(
                        "Release inactive chat resources after {minutes} minutes"
                    ))
                    .on_click(move |_, _, cx| {
                        cx.update_default_global::<IdlePreferences, _>(|preferences, _| {
                            preferences.set_minutes(
                                &crate::voice_preferences::preferences_path(),
                                minutes,
                            );
                        });
                    })
            }),
        ))
        .when_some(error, |content, error| {
            content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().status_error)
                    .child(format!("Could not load or save idle timeout: {error}")),
            )
        });
    settings_section(
        "Idle chats",
        "Release inactive chat history from memory after this time. Reopening or new work reloads it. Runs and shell processes already stop at turn end; drafts and saved state stay intact.",
        None,
        content,
        cx,
    )
}
