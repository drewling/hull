use std::sync::Arc;
use std::time::Duration;

use futures_util::io::AsyncReadExt;
use gpui::{
    Context, FontWeight, Image, ImageFormat, Render, Task, Window, WindowAppearance, div,
    http_client::{AsyncBody, HttpClient, HttpRequestExt, Method, RedirectPolicy, StatusCode},
    img,
    prelude::*,
    px,
};
use gpui_component::{
    Sizable,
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
    ReleaseInformationUnavailable,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
enum UpdateCheckError {
    ReleaseInformationUnavailable,
    RequestFailed(&'static str),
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
        let client = cx.http_client();
        self.update_task = Some(cx.spawn(async move |this, cx| {
            let result = fetch_update_status(client).await;
            if let Err(error) = &result {
                tracing::warn!(?error, "could not check for Hull updates");
            }

            let _ = this.update(cx, |this, cx| {
                this.update_status = match result {
                    Ok(Some(version)) => UpdateStatus::Available(version),
                    Ok(None) => UpdateStatus::UpToDate,
                    Err(UpdateCheckError::ReleaseInformationUnavailable) => {
                        UpdateStatus::ReleaseInformationUnavailable
                    }
                    Err(UpdateCheckError::RequestFailed(_)) => UpdateStatus::Unavailable,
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
            UpdateStatus::ReleaseInformationUnavailable => {
                "Release information is unavailable.".to_owned()
            }
            UpdateStatus::Unavailable => "Couldn't check for updates. Try again.".to_owned(),
        };
        let status_color = match &self.update_status {
            UpdateStatus::UpToDate | UpdateStatus::Available(_) => self.theme.status_running,
            UpdateStatus::Idle
            | UpdateStatus::Checking
            | UpdateStatus::ReleaseInformationUnavailable
            | UpdateStatus::Unavailable => self.theme.text_muted,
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
                    .w_full()
                    .px(px(spacing::SM))
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        Button::new("about-check-for-updates")
                            .debug_selector(|| "about-check-for-updates".to_owned())
                            .label(if is_checking {
                                "Checking…"
                            } else {
                                "Check for Updates"
                            })
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx))),
                    )
                    .child(
                        div()
                            .id("about-update-status")
                            .role(gpui::Role::Status)
                            .w_full()
                            .min_w_0()
                            .text_size(px(META_SIZE))
                            .text_color(status_color)
                            .text_center()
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

async fn fetch_update_status(
    client: Arc<dyn HttpClient>,
) -> Result<Option<String>, UpdateCheckError> {
    let request = gpui::http_client::Builder::new()
        .method(Method::GET)
        .uri(RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", concat!("Hull/", env!("CARGO_PKG_VERSION")))
        .header("X-GitHub-Api-Version", "2026-03-10")
        .follow_redirects(RedirectPolicy::FollowLimit(5))
        .timeout(Duration::from_secs(10))
        .body(AsyncBody::empty())
        .map_err(|_| UpdateCheckError::RequestFailed("could not build request"))?;
    let mut response = client
        .send(request)
        .await
        .map_err(|_| UpdateCheckError::RequestFailed("request failed"))?;

    if response.status() == StatusCode::NOT_FOUND {
        return Err(UpdateCheckError::ReleaseInformationUnavailable);
    }
    if !response.status().is_success() {
        return Err(UpdateCheckError::RequestFailed(
            "release metadata request was not successful",
        ));
    }

    if response
        .headers()
        .get("content-length")
        .and_then(|length| length.to_str().ok())
        .and_then(|length| length.parse::<usize>().ok())
        .is_some_and(|length| length > MAX_RELEASE_RESPONSE_BYTES)
    {
        return Err(UpdateCheckError::RequestFailed(
            "release metadata was too large",
        ));
    }

    let mut body = Vec::new();
    let mut chunk = [0; 8 * 1024];
    loop {
        let count = response
            .body_mut()
            .read(&mut chunk)
            .await
            .map_err(|_| UpdateCheckError::RequestFailed("response failed"))?;
        if count == 0 {
            break;
        }
        if body.len().saturating_add(count) > MAX_RELEASE_RESPONSE_BYTES {
            return Err(UpdateCheckError::RequestFailed(
                "release metadata was too large",
            ));
        }
        body.extend_from_slice(&chunk[..count]);
    }

    let release: LatestRelease = serde_json::from_slice(&body)
        .map_err(|_| UpdateCheckError::RequestFailed("release metadata was invalid"))?;
    let ordering = compare_release_tag(&release.tag_name, env!("CARGO_PKG_VERSION")).ok_or(
        UpdateCheckError::RequestFailed("release version was invalid"),
    )?;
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
    use super::{AboutWindow, UpdateStatus};
    use gpui::http_client::{AsyncBody, FakeHttpClient, Method, Response, StatusCode};
    use std::{
        cmp::Ordering,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering as AtomicOrdering},
        },
    };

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

    #[gpui::test]
    fn about_update_button_uses_gpui_http_client_and_reports_a_404(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let request_count = Arc::new(AtomicUsize::new(0));
        let observed_requests = Arc::clone(&request_count);
        let client = FakeHttpClient::create(move |request| {
            let observed_requests = Arc::clone(&observed_requests);
            async move {
                assert_eq!(request.method(), Method::GET);
                assert_eq!(
                    request.uri().path(),
                    "/repos/tayoonabule/hull/releases/latest"
                );
                observed_requests.fetch_add(1, AtomicOrdering::Relaxed);
                Ok(Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(AsyncBody::empty())
                    .expect("build fake 404 response"))
            }
        });
        test_cx.update(|cx| cx.set_http_client(client));

        let (about, window) = test_cx.add_window_view(|window, _| {
            let appearance = crate::theme::effective_appearance(window.appearance());
            AboutWindow::new(appearance)
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        let check_button_is_mounted = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Check for Updates")
                        && snapshot.role() == Some(gpui::Role::Button)
                })
        });
        assert!(
            check_button_is_mounted,
            "the mounted About test tree contains the check button"
        );
        let check_button = window
            .debug_bounds("about-check-for-updates")
            .expect("About check button is rendered");
        window.simulate_click(check_button.center(), gpui::Modifiers::default());
        window.run_until_parked();

        assert_eq!(request_count.load(AtomicOrdering::Relaxed), 1);
        assert!(window.update(|_, cx| {
            about.update(cx, |about, _| {
                about.update_status == UpdateStatus::ReleaseInformationUnavailable
            })
        }));
    }
}
