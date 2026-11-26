use gpui::{App, PromptButton, PromptLevel, WeakEntity, Window};
use std::{path::PathBuf, sync::Arc};

use super::{TranscriptEvent, TranscriptView, without_control_and_bidi};

pub(crate) fn suppress_image(_: &gpui::SharedUri) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(|_, _| None))
}

#[derive(Debug, PartialEq)]
enum LinkTarget {
    File(PathBuf),
    Web(String),
}

fn link_target(value: &str) -> Option<LinkTarget> {
    let value = without_control_and_bidi(value);
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') {
        return None;
    }
    match url::Url::parse(value) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Some(LinkTarget::Web(url.into())),
        Ok(url) if url.scheme() == "file" => {
            let path = url.to_file_path().ok()?;
            let path = without_control_and_bidi(path.to_str()?);
            (!path.is_empty()).then(|| LinkTarget::File(PathBuf::from(path)))
        }
        Ok(_) => None,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            Some(LinkTarget::File(PathBuf::from(value)))
        }
        Err(_) => None,
    }
}

pub(crate) fn confirm_link(
    weak: &WeakEntity<TranscriptView>,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(target) = link_target(value) else {
        return;
    };
    let url = match target {
        LinkTarget::File(path) => {
            let _ = weak.update(cx, |view, cx| {
                cx.emit(TranscriptEvent::OpenFileRequested {
                    target: view.target,
                    path,
                });
            });
            return;
        }
        LinkTarget::Web(url) => url,
    };
    let response = window.prompt(
        PromptLevel::Info,
        "Open this link in your browser?",
        Some(&url),
        &[PromptButton::cancel("Cancel"), PromptButton::new("Open")],
        cx,
    );
    cx.spawn(async move |cx| {
        if response.await == Ok(1) {
            cx.update(|cx| cx.open_url(&url));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{LinkTarget, link_target, suppress_image};
    use std::path::PathBuf;

    #[test]
    fn links_keep_local_paths_and_web_urls_but_reject_other_schemes() {
        assert_eq!(
            link_target("docs/readme.md"),
            Some(LinkTarget::File(PathBuf::from("docs/readme.md")))
        );
        assert_eq!(
            link_target("/tmp/readme.md"),
            Some(LinkTarget::File(PathBuf::from("/tmp/readme.md")))
        );
        assert_eq!(
            link_target("file:///tmp/a%20b.md"),
            Some(LinkTarget::File(PathBuf::from("/tmp/a b.md")))
        );
        assert_eq!(
            link_target("https://example.com/a"),
            Some(LinkTarget::Web("https://example.com/a".into()))
        );
        assert_eq!(link_target("javascript:alert(1)"), None);
        assert_eq!(link_target("#section"), None);
    }

    #[test]
    fn markdown_image_sources_never_resolve_to_a_resource() {
        for url in [
            "https://example.com/image.png",
            "file:///tmp/image.png",
            "data:image/png;base64,AAAA",
        ] {
            assert!(matches!(
                suppress_image(&url.into()),
                gpui::ImageSource::Custom(_)
            ));
        }
    }

    #[test]
    fn local_link_strips_encoded_and_literal_control_characters() {
        assert_eq!(
            link_target("file:///tmp/a%0Ab.md"),
            Some(LinkTarget::File(PathBuf::from("/tmp/ab.md")))
        );
        assert_eq!(
            link_target("docs/a\u{202e}b.md"),
            Some(LinkTarget::File(PathBuf::from("docs/ab.md")))
        );
    }
}
