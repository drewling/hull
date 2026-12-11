use gpui::{App, WeakEntity, Window};
#[cfg(unix)]
use std::path::Path;
use std::{borrow::Cow, path::PathBuf, sync::Arc};

use super::{TranscriptEvent, TranscriptView, without_control_and_bidi};

pub(crate) fn suppress_image(_: &gpui::SharedUri) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(|_, _| None))
}

#[derive(Debug, PartialEq)]
enum LinkTarget {
    File(PathBuf),
    Web(String),
}

/// Bare extensions that make a slash-free word a file mention, like `README.md`.
const FILE_EXTENSIONS: &[&str] = &[
    "c", "cc", "cfg", "conf", "cpp", "cs", "css", "csv", "dart", "env", "gif", "go", "gradle", "h",
    "hpp", "html", "ini", "java", "jpeg", "jpg", "js", "json", "jsonl", "jsx", "kt", "lock", "log",
    "lua", "md", "mdx", "mjs", "pdf", "php", "plist", "png", "py", "rb", "rs", "scss", "sh", "sql",
    "svelte", "svg", "swift", "toml", "ts", "tsx", "txt", "vue", "xml", "yaml", "yml", "zig",
    "zsh",
];

/// Lines a link cites, 1-based and inclusive.
pub(crate) type CitedLines = std::ops::RangeInclusive<usize>;

fn line_number(value: &str) -> Option<usize> {
    let value = value.strip_prefix('L').unwrap_or(value);
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
        .filter(|line| *line > 0)
}

/// `12` or `12-20` (`L12-L20` in a `#L` suffix).
fn cited_range(value: &str) -> Option<CitedLines> {
    let (start, end) = value
        .split_once('-')
        .map_or((value, value), |(start, end)| (start, end));
    let (start, end) = (line_number(start)?, line_number(end)?);
    (start <= end).then_some(start..=end)
}

/// Splits a trailing `:line`, `:line:column`, `:12-20` or `#L12`/`#L12-L20` location off a path.
fn split_location(value: &str) -> (&str, Option<CitedLines>) {
    if let Some((head, lines)) = value.rsplit_once("#L")
        && let Some(lines) = cited_range(lines)
    {
        return (head, Some(lines));
    }
    let Some((head, tail)) = value.rsplit_once(':') else {
        return (value, None);
    };
    if tail.starts_with('L') {
        return (value, None);
    }
    if line_number(tail).is_some()
        && let Some((path, line)) = head.rsplit_once(':')
        && let Some(line) = line_number(line)
    {
        // `path:line:column`: the column is dropped.
        return (path, Some(line..=line));
    }
    cited_range(tail).map_or((value, None), |lines| (head, Some(lines)))
}

fn without_location(value: &str) -> &str {
    split_location(value).0
}

#[cfg(windows)]
fn has_windows_drive_root(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn markdown_file_destination(path: &str) -> Cow<'_, str> {
    // Markdown treats a backslash before punctuation as an escape. Preserve the user's
    // spelling in the label and use separators Windows also accepts in the destination.
    #[cfg(windows)]
    if path.contains('\\') {
        return Cow::Owned(path.replace('\\', "/"));
    }
    Cow::Borrowed(path)
}

/// Whether a word reads as a local file path an agent mentioned, such as `src/main.rs:12`,
/// `~/notes.md`, `/tmp/out.log` or `Cargo.toml`.
fn looks_like_path(word: &str) -> bool {
    let path = without_location(word);
    #[cfg(windows)]
    let normalized = {
        let path = if has_windows_drive_root(path) {
            &path[2..]
        } else {
            path
        };
        if path.contains('\\') {
            Cow::Owned(path.replace('\\', "/"))
        } else {
            Cow::Borrowed(path)
        }
    };
    #[cfg(windows)]
    let path = normalized.as_ref();
    if path.is_empty()
        || !path
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-~@+ ".contains(c))
        || path.contains("//")
        || path.ends_with('/')
    {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name
        .rsplit_once('.')
        .filter(|(stem, extension)| {
            !stem.is_empty()
                && (1..=8).contains(&extension.len())
                && extension.chars().any(char::is_alphabetic)
                && extension.chars().all(char::is_alphanumeric)
        })
        .map(|(stem, extension)| (stem, extension.to_ascii_lowercase()));
    if ["/", "~/", "./", "../"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
    {
        return path.len() > 2 && (extension.is_some() || path[1..].contains('/'));
    }
    if path.contains(' ') {
        return false;
    }
    match extension {
        // A dotted first segment is a schemeless URL such as github.com/org/repo; a leading dot
        // is a hidden folder such as .claude.
        Some(_) if path.contains('/') => {
            let first = path.split('/').next().unwrap_or("");
            first.starts_with('.') || !first.contains('.')
        }
        // Product names such as Node.js read like files; real file names rarely start uppercase.
        Some((stem, extension)) => {
            FILE_EXTENSIONS.contains(&extension.as_str())
                && !(extension == "js" && stem.starts_with(char::is_uppercase))
        }
        None => false,
    }
}

/// Turns file paths mentioned in assistant Markdown into links, so every mention opens in the
/// file viewer. Existing links, URLs and fenced code are left alone; an inline code span that
/// holds exactly one path becomes a link around the code.
pub(crate) fn linkify_paths(text: &str) -> Cow<'_, str> {
    let mut output = String::with_capacity(text.len());
    let mut changed = false;
    let mut fence: Option<(u8, usize)> = None;
    for line in text.split_inclusive('\n') {
        if let Some((marker, length)) = fence {
            output.push_str(line);
            if crate::transcript::presentation::message_content::closing_fence(line, marker, length)
            {
                fence = None;
            }
            continue;
        }
        if let Some((marker, length, _)) =
            crate::transcript::presentation::message_content::opening_fence(line)
        {
            output.push_str(line);
            fence = Some((marker, length));
            continue;
        }
        changed |= linkify_line(line, &mut output);
    }
    if changed {
        Cow::Owned(output)
    } else {
        Cow::Borrowed(text)
    }
}

fn linkify_line(line: &str, output: &mut String) -> bool {
    let mut plain = String::new();
    let mut changed = false;
    let mut bracket_depth = 0_i32;
    let mut remaining = line;
    while let Some(start) = remaining.find('`') {
        plain.push_str(&remaining[..start]);
        let ticks = remaining[start..]
            .bytes()
            .take_while(|byte| *byte == b'`')
            .count();
        let delimiter = &remaining[start..start + ticks];
        let after = &remaining[start + ticks..];
        let Some(end) = closing_inline_code(after, delimiter) else {
            plain.push_str(&remaining[start..]);
            remaining = "";
            break;
        };
        changed |= linkify_plain(&plain, output, &mut bracket_depth);
        plain.clear();
        let code = &after[..end];
        if ticks == 1 && !code.contains('`') && bracket_depth == 0 && looks_like_path(code.trim()) {
            output.push_str(&format!(
                "[{delimiter}{code}{delimiter}](<{}>)",
                markdown_file_destination(code.trim())
            ));
            changed = true;
        } else {
            output.push_str(delimiter);
            output.push_str(code);
            output.push_str(delimiter);
        }
        remaining = &after[end + ticks..];
    }
    plain.push_str(remaining);
    changed | linkify_plain(&plain, output, &mut bracket_depth)
}

fn closing_inline_code(text: &str, delimiter: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(found) = text[offset..].find(delimiter) {
        let index = offset + found;
        let after = &text[index + delimiter.len()..];
        if !after.starts_with('`') {
            return Some(index);
        }
        offset = index + delimiter.len();
    }
    None
}

fn linkify_plain(line: &str, output: &mut String, bracket_depth: &mut i32) -> bool {
    // Words inside `[link text]` stay as they are.
    let mut changed = false;
    let mut rest = line;
    while !rest.is_empty() {
        while !rest.is_empty() {
            let start = rest
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(rest.len());
            output.push_str(&rest[..start]);
            rest = &rest[start..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let (word, tail) = rest.split_at(end);
            rest = tail;
            let inside_link_text = *bracket_depth > 0;
            *bracket_depth += word.matches('[').count() as i32 - word.matches(']').count() as i32;
            let leading = word.len() - word.trim_start_matches(['(', '"', '\'', '*', '_']).len();
            let core = word[leading..]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'', '*', '_']);
            if inside_link_text
                || core.is_empty()
                || ["](", "://", "[", "]", "<", ">", "|"]
                    .iter()
                    .any(|mark| word.contains(mark))
                || !looks_like_path(core)
            {
                output.push_str(word);
                continue;
            }
            changed = true;
            output.push_str(&word[..leading]);
            output.push_str(&format!("[{core}](<{}>)", markdown_file_destination(core)));
            output.push_str(&word[leading + core.len()..]);
        }
    }
    changed
}

/// Byte ranges of file paths in plain text, such as a user's or seat's message, using the same
/// detection as assistant Markdown. Surrounding quotes, brackets, backticks and punctuation
/// stay outside the range.
pub(crate) fn path_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut offset = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let start = offset;
        offset += word.len();
        let word = word.trim_end();
        let leading = word.len()
            - word
                .trim_start_matches(['(', '"', '\'', '*', '_', '`'])
                .len();
        let core = word[leading..]
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'', '*', '_', '`']);
        if !core.is_empty()
            && !["://", "[", "]", "<", ">", "|"]
                .iter()
                .any(|mark| core.contains(mark))
            && looks_like_path(core)
        {
            ranges.push(start + leading..start + leading + core.len());
        }
    }
    ranges
}

fn link_target(value: &str) -> Option<LinkTarget> {
    if without_control_and_bidi(value) != value {
        return None;
    }
    let value = value.trim();
    let value = if value.contains("://") {
        value
    } else {
        without_location(value)
    };
    if value.is_empty() || value.starts_with('#') {
        return None;
    }
    // A rooted Windows drive path looks like a custom URL scheme to Url::parse.
    #[cfg(windows)]
    if has_windows_drive_root(value) {
        return decode_file_target(value);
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
        Err(url::ParseError::RelativeUrlWithoutBase) => decode_file_target(value),
        Err(_) => None,
    }
}

fn decode_file_target(value: &str) -> Option<LinkTarget> {
    if !valid_escapes(value) {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?;
    (without_control_and_bidi(&decoded) == decoded)
        .then(|| LinkTarget::File(PathBuf::from(decoded.as_ref())))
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

/// Where a clicked link leads: a local file, with any cited lines, or a web page.
pub(crate) enum OpenLink {
    File(PathBuf, Option<CitedLines>),
    Web(String),
}

/// Resolves a clicked link, joining a relative path to `base`. Unsafe destinations resolve to
/// nothing.
pub(crate) fn resolve_link(value: &str, base: Option<&std::path::Path>) -> Option<OpenLink> {
    match link_target(value)? {
        LinkTarget::File(path) => {
            let path = if path.is_relative() {
                base.map_or(path.clone(), |base| base.join(path))
            } else {
                path
            };
            let label = path.to_str()?;
            if without_control_and_bidi(label) != label {
                return None;
            }
            let lines = if value.contains("://") {
                None
            } else {
                split_location(value.trim()).1
            };
            Some(OpenLink::File(path, lines))
        }
        LinkTarget::Web(url) => Some(OpenLink::Web(url)),
    }
}

pub(crate) fn open_link(
    weak: &WeakEntity<TranscriptView>,
    value: &str,
    base: Option<&std::path::Path>,
    _window: &mut Window,
    cx: &mut App,
) {
    match resolve_link(value, base) {
        Some(OpenLink::File(path, lines)) => {
            let Some(transcript) = weak.upgrade() else {
                return;
            };
            let target = transcript.read(cx).target;
            transcript.update(cx, |_, cx| {
                cx.emit(TranscriptEvent::OpenFileRequested {
                    target,
                    path,
                    lines,
                });
            });
        }
        Some(OpenLink::Web(url)) => open_browser(url, cx),
        None => {}
    }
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

#[cfg(unix)]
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

#[cfg(windows)]
pub(crate) fn open_external_file(path: PathBuf, window: &mut Window, cx: &mut App) {
    let valid = path.is_absolute()
        && path
            .to_str()
            .is_some_and(|text| without_control_and_bidi(text) == text)
        && path.is_file();
    if valid {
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

#[cfg(unix)]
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
    #[test]
    fn locations_name_the_cited_lines() {
        for (value, path, lines) in [
            ("src/main.rs:184", "src/main.rs", Some(184..=184)),
            ("src/main.rs:184:9", "src/main.rs", Some(184..=184)),
            ("src/main.rs:8-10", "src/main.rs", Some(8..=10)),
            ("README.md#L30", "README.md", Some(30..=30)),
            ("README.md#L30-L36", "README.md", Some(30..=36)),
            ("README.md#L30-36", "README.md", Some(30..=36)),
            ("src/main.rs", "src/main.rs", None),
            ("src/main.rs:0", "src/main.rs:0", None),
            ("src/main.rs:10-8", "src/main.rs:10-8", None),
        ] {
            assert_eq!(super::split_location(value), (path, lines), "{value}");
        }
    }

    #[test]
    fn plain_messages_link_only_the_path() {
        let text = "Check (src/main.rs:12), `~/notes.md` and github.com/x/y.rs, not Node.js.\nAlso /tmp/out.log from .claude/skills/release/SKILL.md";
        let paths: Vec<_> = super::path_ranges(text)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(
            paths,
            [
                "src/main.rs:12",
                "~/notes.md",
                "/tmp/out.log",
                ".claude/skills/release/SKILL.md"
            ]
        );
    }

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
        #[cfg(not(windows))]
        assert_eq!(
            link_target("file:///tmp/a%20b.md"),
            Some(LinkTarget::File(PathBuf::from("/tmp/a b.md")))
        );
        #[cfg(windows)]
        assert_eq!(
            link_target("file:///C:/tmp/a%20b.md"),
            Some(LinkTarget::File(PathBuf::from(r"C:\tmp\a b.md")))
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

    #[cfg(unix)]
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
    fn file_mentions_become_links_and_other_text_stays_the_same() {
        use super::linkify_paths;
        for (input, expected) in [
            (
                "See src/main.rs:12.",
                "See [src/main.rs:12](<src/main.rs:12>).",
            ),
            (
                "Edit `~/My Notes/a b.md` now",
                "Edit [`~/My Notes/a b.md`](<~/My Notes/a b.md>) now",
            ),
            (
                "Open ~/notes.md and **README.md**",
                "Open [~/notes.md](<~/notes.md>) and **[README.md](<README.md>)**",
            ),
            ("(/tmp/out.log)", "([/tmp/out.log](</tmp/out.log>))"),
            (
                "```sh\nls a.rs\n```\nthen b.rs",
                "```sh\nls a.rs\n```\nthen [b.rs](<b.rs>)",
            ),
            (
                "````\nsrc/main.rs\n````\nthen b.rs",
                "````\nsrc/main.rs\n````\nthen [b.rs](<b.rs>)",
            ),
            ("é `a.rs` `b.rs`", "é [`a.rs`](<a.rs>) [`b.rs`](<b.rs>)"),
        ] {
            assert_eq!(linkify_paths(input), expected);
        }
        for unchanged in [
            "and/or e.g. 1/2 v1.2 Node.js example.com",
            "[a.rs](a.rs) https://x.dev/a.rs <b.rs>",
            "`let x = 1;` `ls src/a.rs` and an unclosed `src/a.rs",
            "``src/main.rs`` and ```src/lib.rs```",
            "[see `src/main.rs`](https://example.com)",
            "[see `src/main.rs` file.rs here](https://example.com)",
            "````\nsrc/main.rs\n```\nstill code\n````",
            "```\nsrc/main.rs\n```\n~~~\ncat `pwd`/src/a.rs\n~~~\n",
            "[open the main.rs file](https://x.dev) github.com/drewling/hull",
        ] {
            assert_eq!(linkify_paths(unchanged), unchanged);
        }
        assert_eq!(
            link_target("src/main.rs:12:4"),
            Some(LinkTarget::File(PathBuf::from("src/main.rs")))
        );
        assert_eq!(
            link_target("a.rs#L3-L9"),
            Some(LinkTarget::File(PathBuf::from("a.rs")))
        );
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

    #[cfg(windows)]
    #[test]
    fn windows_drive_paths_open_as_files_and_mentions_become_links() {
        let report = r"C:\Nested notes\Café report.md";
        let located = format!("{report}:12:3");
        assert_eq!(link_target(&located), Some(LinkTarget::File(report.into())));
        assert_eq!(
            link_target("D:/Nested%20notes/Caf%C3%A9%20report.md"),
            Some(LinkTarget::File("D:/Nested notes/Café report.md".into()))
        );
        let mention = format!("Open `{located}` now");
        assert_eq!(
            super::linkify_paths(&mention),
            format!("Open [`{located}`](<{}>) now", located.replace('\\', "/"))
        );
        let plain = r"See D:\notes.md and docs\release.md.";
        let visible: Vec<_> = super::path_ranges(plain)
            .into_iter()
            .map(|range| &plain[range])
            .collect();
        assert_eq!(visible, [r"D:\notes.md", r"docs\release.md"]);
        assert_eq!(link_target("D:drive-relative.md"), None);
        assert_eq!(link_target("D:/notes%0A.md"), None);
    }
}
