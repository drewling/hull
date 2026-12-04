use gpui::{App, WeakEntity, Window};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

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

pub(crate) fn open_link(
    weak: &WeakEntity<TranscriptView>,
    value: &str,
    base: Option<&std::path::Path>,
    _window: &mut Window,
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
            transcript.update(cx, |_, cx| {
                cx.emit(TranscriptEvent::OpenFileRequested { target, path });
            });
            return;
        }
        LinkTarget::Web(url) => url,
    };
    open_browser(url, cx);
}

pub(crate) fn review_web_destination(value: &str) -> Option<String> {
    match link_target(value)? {
        LinkTarget::Web(destination) => Some(destination),
        LinkTarget::File(_) => None,
    }
}

pub(crate) fn open_browser(url: String, cx: &mut App) {
    if let Some(LinkTarget::Web(url)) = link_target(&url) {
        cx.open_url(&url);
    }
}

pub(crate) fn open_external_file(path: PathBuf, window: &mut Window, cx: &mut App) {
    let Some(label) = path.to_str() else {
        return;
    };
    if !path.is_absolute() || without_control_and_bidi(label) != label {
        return;
    }
    if let Some(path) = safe_external_file(&path) {
        cx.open_with_system(&path);
    } else {
        use crate::toast_stack::ToastWindowExt as _;
        window.push_toast(
            crate::toast_stack::Notice::error()
                .message("Couldn’t open this file.")
                .with_dismiss("external-file-open-dismiss"),
            cx,
        );
    }
}

fn safe_external_file(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;

    let canonical = path.canonicalize().ok()?;
    let text = canonical.to_str()?;
    if without_control_and_bidi(text) != text
        || [path, canonical.as_path()].into_iter().any(|path| {
            path.ancestors().any(|part| {
                part.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        matches!(
                            extension.to_ascii_lowercase().as_str(),
                            "app"
                                | "command"
                                | "sh"
                                | "zsh"
                                | "bash"
                                | "pkg"
                                | "dmg"
                                | "scpt"
                                | "workflow"
                                | "terminal"
                                | "jar"
                                | "exe"
                                | "bat"
                                | "py"
                                | "pl"
                                | "rb"
                                | "js"
                        )
                    })
            })
        })
    {
        return None;
    }
    let metadata = canonical.metadata().ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 == 0).then_some(canonical)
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
    fn system_open_refuses_executables_and_symlinks_to_them() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let directory = tempfile::tempdir().unwrap();
        let document = directory.path().join("report.pdf");
        std::fs::write(&document, b"document").unwrap();
        assert_eq!(
            super::safe_external_file(&document),
            document.canonicalize().ok()
        );

        for name in [
            "file.app",
            "run.command",
            "run.sh",
            "run.zsh",
            "run.bash",
            "installer.pkg",
            "image.dmg",
            "script.scpt",
            "flow.workflow",
            "session.terminal",
            "program.jar",
            "program.exe",
            "run.bat",
            "run.PY",
            "run.pl",
            "run.rb",
            "run.js",
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, b"test").unwrap();
            assert!(super::safe_external_file(&path).is_none(), "{name}");
        }
        let executable = directory.path().join("program");
        std::fs::write(&executable, b"test").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = directory.path().join("report.txt");
        symlink(&executable, &link).unwrap();
        assert!(super::safe_external_file(&executable).is_none());
        assert!(super::safe_external_file(&link).is_none());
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
