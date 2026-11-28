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
    if without_control_and_bidi(value) != value {
        return None;
    }
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') {
        return None;
    }
    match url::Url::parse(value) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none() =>
        {
            let decoded = percent_encoding::percent_decode_str(url.as_str()).decode_utf8_lossy();
            (without_control_and_bidi(&decoded) == decoded).then(|| LinkTarget::Web(url.into()))
        }
        Ok(url) if url.scheme() == "file" && valid_escapes(value) => {
            let path = url.to_file_path().ok()?;
            let text = path.to_str()?;
            (without_control_and_bidi(text) == text).then_some(LinkTarget::File(path))
        }
        Ok(_) => None,
        Err(url::ParseError::RelativeUrlWithoutBase) if valid_escapes(value) => {
            let decoded = percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .ok()?;
            (without_control_and_bidi(&decoded) == decoded)
                .then(|| LinkTarget::File(PathBuf::from(decoded.as_ref())))
        }
        Err(_) => None,
    }
}

fn valid_escapes(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.iter().enumerate().all(|(index, byte)| {
        *byte != b'%'
            || bytes
                .get(index + 1..index + 3)
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    })
}

pub(crate) fn confirm_link(
    weak: &WeakEntity<TranscriptView>,
    value: &str,
    base: Option<&std::path::Path>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(target) = link_target(value) else {
        return;
    };
    let url = match target {
        LinkTarget::File(path) => {
            let path = if path.is_relative() {
                base.map_or(path.clone(), |base| base.join(path))
            } else {
                path
            };
            let Some(label) = path.to_str() else { return };
            if without_control_and_bidi(label) != label {
                return;
            }
            let Some(transcript) = weak.upgrade() else {
                return;
            };
            let target = transcript.read(cx).target;
            let weak = weak.clone();
            let response = window.prompt(
                PromptLevel::Info,
                "Open this file in Hull?",
                Some(label),
                &[PromptButton::cancel("Cancel"), PromptButton::new("Open")],
                cx,
            );
            cx.spawn(async move |cx| {
                if response.await == Ok(1) {
                    // A dismissed or retargeted transcript no longer owns this confirmation.
                    weak.update(cx, |view, cx| {
                        if view.target == target {
                            cx.emit(TranscriptEvent::OpenFileRequested { target, path });
                        }
                    })
                    .ok();
                }
            })
            .detach();
            return;
        }
        LinkTarget::Web(url) => url,
    };
    confirm_browser_open(url, window, cx);
}

pub(crate) fn review_web_destination(value: &str) -> Option<String> {
    match link_target(value)? {
        LinkTarget::Web(destination) => Some(destination),
        LinkTarget::File(_) => None,
    }
}

pub(crate) fn confirm_browser_open(url: String, window: &mut Window, cx: &mut App) {
    confirm_open("Open this link in your browser?", &url, window, cx, {
        let url = url.clone();
        move |cx| cx.open_url(&url)
    });
}

pub(crate) fn confirm_external_file(path: PathBuf, window: &mut Window, cx: &mut App) {
    let Some(label) = path.to_str() else {
        return;
    };
    if !path.is_absolute() || without_control_and_bidi(label) != label {
        return;
    }
    let label = label.to_owned();
    confirm_open(
        "Open this file in its default app?",
        &label,
        window,
        cx,
        move |cx| {
            cx.open_with_system(&path);
        },
    );
}

fn confirm_open(
    question: &str,
    destination: &str,
    window: &mut Window,
    cx: &mut App,
    open: impl FnOnce(&mut App) + 'static,
) {
    let response = window.prompt(
        PromptLevel::Info,
        question,
        Some(destination),
        &[PromptButton::cancel("Cancel"), PromptButton::new("Open")],
        cx,
    );
    cx.spawn(async move |cx| {
        if response.await == Ok(1) {
            cx.update(open);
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
    fn review_web_links_never_turn_paths_or_hidden_destinations_into_browser_actions() {
        use super::review_web_destination;
        assert_eq!(
            review_web_destination("https://example.invalid/release"),
            Some("https://example.invalid/release".into()),
        );
        for rejected in [
            "docs/release.md",
            "file:///tmp/release.md",
            "https://example.invalid/%0Ahidden",
            "https://user:password@example.invalid/release",
        ] {
            assert_eq!(review_web_destination(rejected), None);
        }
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
    fn local_link_rejects_controls_and_decodes_relative_paths() {
        assert_eq!(link_target("file:///tmp/a%0Ab.md"), None);
        assert_eq!(link_target("docs/a\u{202e}b.md"), None);
        assert_eq!(link_target("docs/a%20b%0A.md"), None);
        assert_eq!(link_target("docs/a%ZZ.md"), None);
        assert_eq!(
            link_target("docs/a%20b.md"),
            Some(LinkTarget::File(PathBuf::from("docs/a b.md")))
        );
        assert_eq!(
            link_target("../a%2Bb.md"),
            Some(LinkTarget::File(PathBuf::from("../a+b.md")))
        );
    }
}
