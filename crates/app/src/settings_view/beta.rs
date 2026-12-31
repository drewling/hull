use gpui::{Context, KeyDownEvent, div, prelude::*, px};

use super::{SettingsPage, SettingsView};
use crate::components::{
    DisclosureChevron, settings_group, settings_page, settings_row_box, settings_row_text, toggle,
};
use crate::hull_row::HullRow;
use crate::theme::{
    ActiveHullTheme as _, CONTROL_HEIGHT, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT, spacing,
};

impl SettingsView {
    pub(super) fn render_beta_features(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let features = [
            (
                "Connected computers",
                "Control Hull across your computers.",
                "Not available yet: Hull can’t pair computers.",
                "Nothing is connected, and no other computer can reach this Mac through Hull.",
                "•  An encrypted connection between computers\n•  Pairing with a short code that expires\n•  Your approval on this Mac, for the projects you choose\n•  Separate view and control access that you can revoke\n•  One Inbox that reconnects across computers",
                "Computers and phones will share one pairing and access setup.",
            ),
            (
                "Android companion",
                "Control Hull from a phone.",
                "Not available yet: the app can’t connect to this Mac.",
                "The Android app is a private sample with a simulated computer. It can’t reach this Mac.",
                "•  A secure connection from the phone to this Mac\n•  Pairing and your approval on this Mac\n•  Push notifications",
                "It will use the same pairing and access as Connected computers.",
            ),
        ];
        let mut group = settings_group(cx);
        for (i, ((name, summary, reason, status, needs, shared), focus)) in
            features.into_iter().zip(&self.beta_focus).enumerate()
        {
            let open = self.beta_expanded[i];
            let disclosure = settings_row_box(HullRow::new(name).track_focus(focus))
                .flex_1()
                .gap(px(spacing::XS))
                .pl(px(spacing::XXS))
                .expanded(open)
                .accessibility_label(name)
                .child(
                    div()
                        .size(px(CONTROL_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.text_muted)
                        .child(DisclosureChevron::new(("beta-chevron", i), open, META_SIZE)),
                )
                .child(settings_row_text(name, [summary, reason], cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.beta_expanded[i] = !this.beta_expanded[i];
                    cx.notify();
                }));
            let row = div()
                .flex()
                .items_center()
                .gap(px(spacing::MD))
                .pr(px(spacing::SM))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    this.beta_expanded[i] = match event.keystroke.key.as_str() {
                        "right" => true,
                        "left" => false,
                        _ => return,
                    };
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(disclosure)
                .child(
                    toggle(("beta-switch", i), false, true, cx)
                        .accessibility_label(format!("{name}. {reason}")),
                );
            group = group.child(row);
            if open {
                group = group.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .pl(px(spacing::XXS + CONTROL_HEIGHT + spacing::XS))
                        .pr(px(spacing::SM))
                        .pb(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .child(div().text_color(theme.text).child(status))
                        .child("Still needed:")
                        .child(
                            div()
                                .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT + spacing::XXS))
                                .child(needs),
                        )
                        .child(shared),
                );
            }
        }
        settings_page(
            SettingsPage::BetaFeatures.label(),
            "Early features. None can be turned on yet.",
            None,
            cx,
        )
        .child(group)
    }
}
