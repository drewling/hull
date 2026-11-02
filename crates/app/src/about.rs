use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Context, FontWeight, Image, ImageFormat, Render, Task, Window, WindowAppearance, div, img,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};
use semver::Version;
use serde::Deserialize;

use crate::theme::{META_SIZE, TITLE_SIZE, Theme, spacing};

const RELEASE_API: &str = "https://api.github.com/repos/tayoonabule/hull/releases/latest";
const RELEASE_PAGE: &str = "https://github.com/tayoonabule/hull/releases/latest";
const MAX_RELEASE_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(String),
    Unavailable,
}

pub(crate) struct AboutWindow {
    theme: Theme,
    icon: Arc<Image>,
    update_status: UpdateStatus,
    update_task: Option<Task<()>>,
}

impl AboutWindow {
    pub(crate) fn new(appearance: WindowAppearance) -> Self {
        Self {
            theme: Theme::for_appearance(appearance, false),
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../assets/icon/about.png").to_vec(),
            )),
            update_status: UpdateStatus::Idle,
            update_task: None,
        }
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_status == UpdateStatus::Checking {
            return;
        }

        self.update_status = UpdateStatus::Checking;
        let _ = self.update_task.take();
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let result = fetch_update_status().await;
            if let Err(error) = &result {
                tracing::warn!(%error, "could not check for Hull updates");
            }

            let _ = this.update(cx, |this, cx| {
                this.update_status = match result {
                    Ok(Some(version)) => UpdateStatus::Available(version),
                    Ok(None) => UpdateStatus::UpToDate,
                    Err(_) => UpdateStatus::Unavailable,
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for AboutWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_checking = self.update_status == UpdateStatus::Checking;
        let update_text = match &self.update_status {
            UpdateStatus::Idle => {
                "Checks the latest public release from GitHub. Nothing is downloaded.".to_owned()
            }
            UpdateStatus::Checking => "Checking GitHub Releases…".to_owned(),
            UpdateStatus::UpToDate => "Hull is up to date.".to_owned(),
            UpdateStatus::Available(version) => format!("Version {version} is available."),
            UpdateStatus::Unavailable => "Couldn't check for updates. Try again.".to_owned(),
        };
        let status_color = match &self.update_status {
            UpdateStatus::UpToDate | UpdateStatus::Available(_) => self.theme.status_running,
            UpdateStatus::Unavailable => self.theme.status_error,
            UpdateStatus::Idle | UpdateStatus::Checking => self.theme.text_muted,
        };

        div()
            .size_full()
            .bg(self.theme.bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(img(self.icon.clone()).w(px(88.)).h(px(88.)))
            .child(
                div()
                    .text_size(px(TITLE_SIZE + 7.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(self.theme.text)
                    .child("Hull"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Coordinate AI agent teams in one native workspace."),
            )
            .child(
                div()
                    .mt_2()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_faint)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                div()
                    .mt(px(spacing::SM))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        Button::new("about-check-for-updates")
                            .label(if is_checking {
                                "Checking…"
                            } else {
                                "Check for Updates"
                            })
                            .small()
                            .ghost()
                            .disabled(is_checking)
                            .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx))),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(status_color)
                            .child(update_text),
                    )
                    .when(
                        matches!(&self.update_status, UpdateStatus::Available(_)),
                        |this| {
                            this.child(
                                Button::new("about-view-latest-release")
                                    .label("View Release")
                                    .small()
                                    .ghost()
                                    .on_click(|_, _, cx| cx.open_url(RELEASE_PAGE)),
                            )
                        },
                    ),
            )
    }
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
}

async fn fetch_update_status() -> Result<Option<String>, &'static str> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "could not create the request client")?;
    let mut response = client
        .get(RELEASE_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(
            reqwest::header::USER_AGENT,
            concat!("Hull/", env!("CARGO_PKG_VERSION")),
        )
        .header("X-GitHub-Api-Version", "2026-03-10")
        .send()
        .await
        .map_err(|_| "request failed")?
        .error_for_status()
        .map_err(|_| "GitHub did not return release metadata")?;

    if response
        .content_length()
        .is_some_and(|length| length > MAX_RELEASE_RESPONSE_BYTES as u64)
    {
        return Err("release metadata was too large");
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "response failed")? {
        if body.len().saturating_add(chunk.len()) > MAX_RELEASE_RESPONSE_BYTES {
            return Err("release metadata was too large");
        }
        body.extend_from_slice(&chunk);
    }

    let release: LatestRelease =
        serde_json::from_slice(&body).map_err(|_| "release metadata was invalid")?;
    let ordering = compare_release_tag(&release.tag_name, env!("CARGO_PKG_VERSION"))
        .ok_or("release version was invalid")?;
    Ok((ordering.is_gt()).then(|| {
        release
            .tag_name
            .trim()
            .strip_prefix('v')
            .unwrap_or(release.tag_name.trim())
            .to_owned()
    }))
}

fn compare_release_tag(tag: &str, current: &str) -> Option<std::cmp::Ordering> {
    let tag = tag.trim();
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    Some(
        Version::parse(tag)
            .ok()?
            .cmp(&Version::parse(current).ok()?),
    )
}

#[cfg(test)]
mod tests {
    use super::compare_release_tag;
    use std::cmp::Ordering;

    #[test]
    fn update_check_compares_published_versions_semantically() {
        assert_eq!(
            compare_release_tag("v0.1.10", "0.1.9"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_release_tag("v0.1.0", "0.1.0"),
            Some(Ordering::Equal)
        );
        assert_eq!(compare_release_tag("v0.1.0", "0.1.1"), Some(Ordering::Less));
        assert_eq!(compare_release_tag("nightly", "0.1.0"), None);
    }
}
