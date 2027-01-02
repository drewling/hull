use gpui::{App, AppContext as _, WeakEntity, Window};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{TranscriptEvent, TranscriptView, without_control_and_bidi};

#[cfg(windows)]
mod windows;

pub(crate) fn suppress_image(_: &gpui::SharedUri) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(|_, _| None))
}

/// File names carried by a message are exact identities, unlike a dotted word in prose.
pub(crate) fn attached_file_names(message: &hull_core::Message) -> Vec<&str> {
    fn collect<'a>(blocks: &'a [hull_core::ContentBlock], names: &mut Vec<&'a str>) {
        for block in blocks {
            match block {
                hull_core::ContentBlock::File { name, .. } => names.push(name),
                hull_core::ContentBlock::ToolResult(result) => {
                    if let hull_core::ToolOutcome::Success { content } = result.outcome() {
                        collect(content, names);
                    }
                }
                hull_core::ContentBlock::Text { .. }
                | hull_core::ContentBlock::Image { .. }
                | hull_core::ContentBlock::ToolCall(_) => {}
            }
        }
    }

    let mut names = Vec::new();
    collect(message.content(), &mut names);
    names
}

#[derive(Debug, PartialEq)]
enum LinkTarget {
    File(PathBuf),
    Web(String),
}

/// Bare extensions that make a slash-free word a file mention, like `README.md`.
const FILE_EXTENSIONS: &[&str] = &[
    "c", "cc", "cfg", "conf", "cpp", "cs", "css", "csv", "dart", "env", "gif", "go", "gradle", "h",
    "hpp", "htm", "html", "ini", "java", "jpeg", "jpg", "js", "json", "jsonl", "jsx", "kt", "lock",
    "log", "lua", "md", "mdx", "mjs", "pdf", "php", "plist", "png", "py", "rb", "rs", "scss", "sh",
    "sql", "svelte", "svg", "swift", "toml", "ts", "tsx", "txt", "vue", "xml", "yaml", "yml",
    "zig", "zsh",
];

/// Lines a link cites, 1-based and inclusive.
pub(crate) type CitedLines = std::ops::RangeInclusive<usize>;

fn line_number(value: &str) -> Option<usize> {
    let value = value.trim_prefix('L');
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
        .filter(|line| *line > 0)
}

/// `12` or `12-20` (`L12-L20` in a `#L` suffix).
fn cited_range(value: &str) -> Option<CitedLines> {
    let (start, end) = value
        .split_once(['-', '–'])
        .map_or((value, value), |(start, end)| (start, end));
    let (start, end) = (line_number(start)?, line_number(end)?);
    (start <= end).then_some(start..=end)
}

/// Splits a trailing `:line`, `:line:column`, `:12-20`, `#L12`/`#L12-L20` or `#heading` location
/// off a path. A `#` before a dot, slash or space is part of the file name.
fn split_location(value: &str) -> (&str, Option<CitedLines>) {
    if let Some((head, anchor)) = value.rsplit_once('#')
        && !head.is_empty()
        && !anchor.contains(['.', '/', ' '])
    {
        let lines = anchor
            .strip_prefix('L')
            .and_then(|lines| cited_range(lines).or_else(|| cited_range(lines.split_once('C')?.0)));
        return (head, lines);
    }
    let Some((head, tail)) = value.rsplit_once(':') else {
        return (value, None);
    };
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

/// Whether a word reads as a local file path an agent mentioned, such as `src/main.rs:12`,
/// `~/notes.md`, `/tmp/out.log` or `Cargo.toml`.
fn looks_like_path(word: &str, known_file_names: &[&str]) -> bool {
    let path = without_location(word);
    #[cfg(windows)]
    let normalized = path.replace('\\', "/");
    #[cfg(windows)]
    let path = if matches!(normalized.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
    {
        normalized.get(2..).unwrap_or(&normalized)
    } else {
        &normalized
    };
    if !path.contains("://")
        && is_html_path(Path::new(
            path.split_once('#').map_or(path, |(file, _)| file),
        ))
        && path
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-~@+ %#".contains(c))
        && valid_escapes(path)
    {
        return true;
    }
    if path.is_empty()
        || !path
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-~@+ ".contains(c))
        || path.contains("//")
        || path.ends_with('/')
    {
        return false;
    }
    if known_file_names.contains(&path) {
        return true;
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
        // An attached file is an exact identity; ordinary prose still uses the conservative list.
        Some((stem, extension)) => {
            FILE_EXTENSIONS.contains(&extension.as_str())
                && !(extension == "js" && stem.starts_with(char::is_uppercase))
        }
        None => false,
    }
}

/// Turns local paths in assistant Markdown into links. Existing links, URLs and
/// fenced code are left alone. An inline code span that
/// holds exactly one path becomes a link around the code.
pub(crate) fn linkify_paths<'a>(text: &'a str, known_file_names: &[&str]) -> Cow<'a, str> {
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
        changed |= linkify_line(line, known_file_names, &mut output);
    }
    if changed {
        Cow::Owned(output)
    } else {
        Cow::Borrowed(text)
    }
}

fn linkify_line(line: &str, known_file_names: &[&str], output: &mut String) -> bool {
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
        changed |= linkify_plain(&plain, known_file_names, output, &mut bracket_depth);
        plain.clear();
        let code = &after[..end];
        if ticks == 1
            && !code.contains('`')
            && bracket_depth == 0
            && looks_like_path(code.trim(), known_file_names)
        {
            output.push_str(&format!(
                "[{delimiter}{code}{delimiter}](<{}>)",
                code.trim()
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
    changed | linkify_plain(&plain, known_file_names, output, &mut bracket_depth)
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

fn known_file_name_at<'a>(text: &str, known_file_names: &'a [&str]) -> Option<&'a str> {
    known_file_names
        .iter()
        .copied()
        .filter(|name| {
            !name.is_empty()
                && text.starts_with(name)
                && text[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(file_name_boundary)
        })
        .max_by_key(|name| name.len())
}

fn file_name_boundary(character: char) -> bool {
    character.is_whitespace()
        || ['.', ',', ';', ':', '!', '?', ')', '"', '\'', '*'].contains(&character)
}

fn linkify_plain(
    line: &str,
    known_file_names: &[&str],
    output: &mut String,
    bracket_depth: &mut i32,
) -> bool {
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
            if *bracket_depth == 0
                && let Some(name) = known_file_name_at(rest, known_file_names)
            {
                output.push_str(&format!("[{name}](<{name}>)"));
                rest = &rest[name.len()..];
                changed = true;
                continue;
            }
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let (word, tail) = rest.split_at(end);
            rest = tail;
            let inside_link_text = *bracket_depth > 0;
            *bracket_depth += word.bytes().fold(0, |depth, byte| match byte {
                b'[' => depth + 1,
                b']' => depth - 1,
                _ => depth,
            });
            let leading = word.len() - word.trim_start_matches(['(', '"', '\'', '*', '_']).len();
            let core = word[leading..]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'', '*', '_']);
            // Only a path or a known file name can link; most words are neither.
            if inside_link_text
                || core.is_empty()
                || !core.contains(['.', '/']) && !known_file_names.contains(&without_location(core))
                || ["](", "://", "[", "]", "<", ">", "|"]
                    .iter()
                    .any(|mark| word.contains(mark))
                || !looks_like_path(core, known_file_names)
            {
                output.push_str(word);
                continue;
            }
            changed = true;
            output.push_str(&word[..leading]);
            output.push_str(&format!("[{core}](<{core}>)"));
            output.push_str(&word[leading + core.len()..]);
        }
    }
    changed
}

/// Byte ranges of file paths in plain text, such as a user's or seat's message, using the same
/// detection as assistant Markdown. Surrounding quotes, brackets, backticks and punctuation
/// stay outside the range.
pub(crate) fn path_ranges(text: &str, known_file_names: &[&str]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    for name in known_file_names {
        if name.is_empty() {
            continue;
        }
        for (start, _) in text.match_indices(name) {
            let end = start + name.len();
            if text[..start]
                .chars()
                .next_back()
                .is_none_or(file_name_boundary)
                && text[end..].chars().next().is_none_or(file_name_boundary)
            {
                ranges.push(start..end);
            }
        }
    }
    ranges.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    let mut last_end = 0;
    ranges.retain(|range| {
        if range.start < last_end {
            false
        } else {
            last_end = range.end;
            true
        }
    });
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
            && !ranges.iter().any(|range| {
                range.start < start + leading + core.len() && start + leading < range.end
            })
            && !["://", "[", "]", "<", ">", "|"]
                .iter()
                .any(|mark| core.contains(mark))
            && looks_like_path(core, known_file_names)
        {
            ranges.push(start + leading..start + leading + core.len());
        }
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

fn link_target(value: &str) -> Option<LinkTarget> {
    if without_control_and_bidi(value) != value {
        return None;
    }
    let value = value.trim();
    let value = if value.contains("://") && !value.starts_with("file://") {
        value
    } else {
        without_location(value)
    };
    if value.is_empty() || value.starts_with('#') {
        return None;
    }
    #[cfg(windows)]
    if windows::has_native_prefix(Path::new(value)) {
        let path = local_link_path(value)?;
        return windows::is_shell_path(&path).then_some(LinkTarget::File(path));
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
            #[cfg(windows)]
            if !windows::is_shell_path(&path) {
                return None;
            }
            (without_control_and_bidi(text) == text).then_some(LinkTarget::File(path))
        }
        Ok(_) => None,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            local_link_path(value).map(LinkTarget::File)
        }
        Err(_) => None,
    }
}

fn local_link_path(value: &str) -> Option<PathBuf> {
    if !valid_escapes(value) {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?;
    (without_control_and_bidi(&decoded) == decoded).then(|| PathBuf::from(decoded.as_ref()))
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
    Html(PathBuf, Option<String>),
}

/// Resolves a clicked link, joining a relative path to `base`. Unsafe destinations resolve to
/// nothing.
pub(crate) fn resolve_link(value: &str, base: Option<&std::path::Path>) -> Option<OpenLink> {
    let decoded = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?;
    if without_control_and_bidi(&decoded) != decoded {
        return None;
    }
    let (destination, fragment) = match value.split_once('#') {
        Some((path, fragment))
            if (!path.contains("://") || path.starts_with("file://"))
                && is_html_path(Path::new(path))
                && valid_escapes(fragment) =>
        {
            (path, Some(fragment.to_owned()))
        }
        _ => (value, None),
    };
    match link_target(destination)? {
        LinkTarget::File(path) => {
            let path = if path.is_relative() {
                base.map_or(path.clone(), |base| base.join(path))
            } else {
                path
            };
            #[cfg(windows)]
            if !windows::allowed_destination(&path, base) {
                return None;
            }
            let label = path.to_str()?;
            if without_control_and_bidi(label) != label {
                return None;
            }
            let lines = if value.contains("://") && !value.starts_with("file://") {
                None
            } else {
                split_location(value.trim()).1
            };
            if is_html_path(&path) {
                Some(OpenLink::Html(path, fragment))
            } else {
                Some(OpenLink::File(path, lines))
            }
        }
        LinkTarget::Web(url) => Some(OpenLink::Web(url)),
    }
}

/// Opens a clicked link in a message. A relative path resolves against the folder the message was
/// written in, and is refused when that folder is unknown.
pub(crate) fn open_link(
    weak: &WeakEntity<TranscriptView>,
    value: &str,
    context: Option<&hull_core::MessagePathContext>,
    // A reply still streaming has no saved folder; it is read in the seat's folder now.
    live: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let resolved = if live {
        resolve_link(value, None)
    } else {
        resolve_message_link(value, context)
    };
    let (path, lines, fragment) = match resolved {
        Some(OpenLink::File(path, lines)) => (path, lines, None),
        Some(OpenLink::Html(path, fragment)) => (path, None, fragment),
        Some(OpenLink::Web(url)) => return open_browser(url, cx),
        None => {
            let shown = without_control_and_bidi(value);
            // An old message has no saved folder, so a relative path in it leads nowhere.
            let message = if resolve_link(value, None).is_some() {
                format!("Hull doesn’t know which folder {shown} was in. Ask for the full path.")
            } else {
                format!("Hull can’t open this link: {shown}")
            };
            return notify(message, window, cx);
        }
    };
    let Some(transcript) = weak.upgrade() else {
        return;
    };
    // The written path, to look further when it is not where the message's folder puts it.
    let written = match resolve_link(value, None) {
        Some(OpenLink::File(path, _) | OpenLink::Html(path, _)) => path,
        _ => return,
    };
    let modifiers = window.modifiers();
    transcript.update(cx, |view, cx| {
        // The latest click wins: drop a search still running for an earlier one.
        view.link_search = None;
        let target = view.target;
        let Some(context) = context.filter(|_| written.is_relative() && !path.exists()) else {
            cx.emit(file_action(target, path, lines, fragment, modifiers, cx));
            return;
        };
        let (data, context) = (view.data.clone(), context.clone());
        view.link_search = Some(cx.spawn_in(window, async move |this, cx| {
            let found = data
                .find_linked_file(target.project, context.clone(), written)
                .await;
            this.update_in(cx, |_, window, cx| {
                match found.map(|found| message_path(found, Some(&context))) {
                    Ok(Some(path)) => {
                        cx.emit(file_action(target, path, lines, fragment, modifiers, cx));
                    }
                    Ok(None) => notify_file_unavailable(window, cx),
                    Err(error) => notify(error, window, cx),
                }
            })
            .ok();
        }));
    });
}

fn file_action(
    target: super::SeatViewTarget,
    path: PathBuf,
    lines: Option<CitedLines>,
    fragment: Option<String>,
    modifiers: gpui::Modifiers,
    cx: &App,
) -> TranscriptEvent {
    if modifiers.secondary(cx) {
        TranscriptEvent::RevealFileRequested { target, path }
    } else {
        TranscriptEvent::OpenFileRequested {
            target,
            path,
            lines,
            fragment,
        }
    }
}

pub(crate) fn reveal_file(
    data: crate::runtime_data::RuntimeHostData,
    target: super::SeatViewTarget,
    path: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let origin = target.project.map(|project| (project, target.seat));
            let (resolved, _) = data.resolve_seat_path(origin, path).await;
            let looked_for = resolved.as_ref().ok().cloned();
            let file = cx
                .background_spawn(async move {
                    let path = resolved.ok()?;
                    #[cfg(windows)]
                    if !windows::allowed_destination(&path, None) {
                        return None;
                    }
                    let file = shown_target(&path)?;
                    #[cfg(windows)]
                    if !windows::allowed_destination(&file, None) {
                        return None;
                    }
                    Some(file)
                })
                .await;
            // A closed window no longer needs the reveal or notice.
            cx.update(|window, cx| {
                if let Some(file) = file {
                    #[cfg(windows)]
                    let file = dunce::simplified(&file).to_path_buf();
                    cx.reveal_path(&file);
                } else if let Some(path) = looked_for {
                    notify_not_opened(&path, window, cx);
                } else {
                    notify_file_unavailable(window, cx);
                }
            })
            .ok();
        })
        .detach();
}

fn resolve_message_link(
    value: &str,
    context: Option<&hull_core::MessagePathContext>,
) -> Option<OpenLink> {
    #[cfg(windows)]
    if let Some(context) = context
        && let LinkTarget::File(path) = link_target(value)?
        && path.is_absolute()
    {
        return resolve_link(value, Some(&context.working_directory));
    }
    match resolve_link(value, None)? {
        OpenLink::File(path, lines) => Some(OpenLink::File(message_path(path, context)?, lines)),
        OpenLink::Html(path, fragment) => {
            Some(OpenLink::Html(message_path(path, context)?, fragment))
        }
        web => Some(web),
    }
}

/// Where a path in a message leads. A relative path joins the folder the message was written in;
/// without that folder it leads nowhere, so an old message never opens today's file.
pub(crate) fn message_path(
    path: PathBuf,
    context: Option<&hull_core::MessagePathContext>,
) -> Option<PathBuf> {
    let resolved = if path.is_absolute() || path.starts_with("~") {
        path
    } else {
        let context = context?;
        context.folders.resolve(&context.working_directory, &path)
    };
    #[cfg(windows)]
    if !windows::allowed_destination(&resolved, context.map(|c| c.working_directory.as_path())) {
        return None;
    }
    Some(resolved)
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

pub(crate) fn is_html_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
        })
}

#[cfg(windows)]
pub(crate) fn open_html(path: &Path, fragment: Option<&str>, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let (path, fragment) = (path.to_owned(), fragment.map(str::to_owned));
    cx.spawn(async move |cx| {
        let opened = cx
            .background_executor()
            .spawn(async move { windows::open_html(&path, fragment.as_deref()).is_some() })
            .await;
        if !opened {
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| notify_file_unavailable(window, cx))
                    .ok();
            });
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
pub(crate) fn open_html(path: &Path, fragment: Option<&str>, window: &mut Window, cx: &mut App) {
    use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSAppleEventDescriptor, NSString, NSURL};

    let url = safe_external_file(path).and_then(|path| url::Url::from_file_path(path).ok());
    let Some(mut url) = url else {
        notify_not_opened(path, window, cx);
        return;
    };
    url.set_fragment(fragment);
    let workspace = NSWorkspace::sharedWorkspace();
    let browser = NSURL::URLWithString(&NSString::from_str("https://example.com"))
        .and_then(|url| workspace.URLForApplicationToOpenURL(&url));
    let Some(browser) = browser else {
        notify_file_unavailable(window, cx);
        return;
    };
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        if receiver.recv().await == Some(true) {
            cx.update(|cx| {
                // A closed window no longer needs the notice.
                window_handle
                    .update(cx, |_, window, cx| notify_file_unavailable(window, cx))
                    .ok();
            });
        }
    })
    .detach();
    let completion = block2::RcBlock::new(move |_, error: *mut objc2_foundation::NSError| {
        if sender.send(!error.is_null()).is_err() && !error.is_null() {
            tracing::warn!("Couldn’t open HTML in the default browser");
        }
    });
    // Launch Services treats file URLs as documents and drops fragments. Send Get URL instead.
    let get_url = u32::from_be_bytes(*b"GURL");
    let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
        get_url, get_url, None, -1, 0,
    );
    event.setParamDescriptor_forKeyword(
        &NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(url.as_str())),
        u32::from_be_bytes(*b"----"),
    );
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setAppleEvent(Some(&event));
    workspace.openApplicationAtURL_configuration_completionHandler(
        &browser,
        &config,
        Some(&completion),
    );
}

pub(crate) fn open_external_file(path: PathBuf, window: &mut Window, cx: &mut App) {
    let Some(label) = path.to_str() else {
        return;
    };
    if !path.is_absolute() || without_control_and_bidi(label) != label {
        return;
    }
    // Finder reveals a folder, so a bundle folder such as an installer package never launches.
    if let Some((folder, metadata)) = checked_target(&path)
        && metadata.is_dir()
    {
        #[cfg(windows)]
        let folder = dunce::simplified(&folder).to_path_buf();
        cx.reveal_path(&folder);
    } else if let Some(file) = safe_external_file(&path) {
        #[cfg(windows)]
        let file = dunce::simplified(&file).to_path_buf();
        cx.open_with_system(&file);
    } else {
        notify_not_opened(&path, window, cx);
    }
}

/// Says whether the path is missing or refused, and which path that was.
fn notify_not_opened(path: &Path, window: &mut Window, cx: &mut App) {
    // A refused Windows network or device path is never touched again.
    #[cfg(windows)]
    let refused = !windows::is_shell_path(path) || path.exists();
    #[cfg(not(windows))]
    let refused = path.exists();
    let shown = path.to_string_lossy();
    let shown = without_control_and_bidi(&shown);
    let message = if refused {
        format!("Hull won’t open or reveal scripts, apps or programs: {shown}")
    } else {
        format!("Nothing is at {shown}")
    };
    notify(message, window, cx);
}

pub(crate) fn notify_file_unavailable(window: &mut Window, cx: &mut App) {
    notify("Couldn’t open this file.".into(), window, cx);
}

fn notify(message: String, window: &mut Window, cx: &mut App) {
    use crate::toast_stack::ToastWindowExt as _;
    window.push_toast(
        crate::toast_stack::Notice::error()
            .message(message)
            .show_full_message()
            .with_dismiss("external-file-open-dismiss"),
        cx,
    );
}

/// What a reveal or system open may show: a checked folder, or a file that cannot run.
fn shown_target(path: &Path) -> Option<PathBuf> {
    match checked_target(path) {
        Some((folder, metadata)) if metadata.is_dir() => Some(folder),
        _ => safe_external_file(path),
    }
}

pub(crate) fn safe_external_file(path: &Path) -> Option<PathBuf> {
    let (canonical, metadata) = checked_target(path)?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o111 != 0 {
            return None;
        }
    }
    #[cfg(windows)]
    if windows::executable(&canonical) {
        return None;
    }
    Some(canonical)
}

/// The canonical target, unless its path has control or bidi characters or names a script,
/// app or installer anywhere along it.
fn checked_target(path: &Path) -> Option<(PathBuf, std::fs::Metadata)> {
    #[cfg(windows)]
    if !windows::is_shell_path(path) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    #[cfg(windows)]
    if !windows::is_shell_path(&canonical) {
        return None;
    }
    let text = canonical.to_str()?;
    if without_control_and_bidi(text) != text
        || [path, canonical.as_path()].into_iter().any(|path| {
            path.ancestors().any(|part| {
                part.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        let extension = extension.to_ascii_lowercase();
                        #[cfg(windows)]
                        if windows::executable_extension(&extension) {
                            return true;
                        }
                        matches!(
                            extension.as_str(),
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
    Some((canonical, metadata))
}

#[cfg(test)]
mod tests {
    #[gpui::test]
    fn chat_file_shortcut_reveals_instead_of_opening(cx: &mut gpui::TestAppContext) {
        use super::TranscriptEvent;
        use gpui::{Modifiers, OperatingSystem, PlatformInfo, PlatformTarget};
        let target = crate::seat_view::SeatViewTarget {
            project: None,
            seat: hull_core::SeatId::new(),
        };
        let root = tempfile::tempdir().unwrap();
        let context = hull_core::MessagePathContext {
            folders: hull_core::ProjectFolders::new(root.path().to_owned(), vec![]),
            working_directory: root.path().to_owned(),
        };
        let Some(super::OpenLink::File(path, lines)) =
            super::resolve_message_link("my%20brief.md:12", Some(&context))
        else {
            panic!()
        };
        let command = Modifiers::command();
        let ctrl = Modifiers::control();
        for (os, reveal, other) in [
            (OperatingSystem::Mac, command, ctrl),
            (OperatingSystem::Windows, ctrl, command),
        ] {
            cx.set_platform_info(PlatformInfo {
                os,
                target: PlatformTarget::Native,
            });
            cx.update(|cx| {
                let click = |mods| super::file_action(target, path.clone(), lines.clone(), None, mods, cx);
                assert!(matches!(click(reveal), TranscriptEvent::RevealFileRequested { path, .. } if path == root.path().join("my brief.md")));
                for mods in [other, Modifiers::default()] {
                    assert!(matches!(click(mods), TranscriptEvent::OpenFileRequested { lines: Some(lines), .. } if lines == (12..=12)));
                }
            });
        }
    }

    #[test]
    fn message_links_keep_the_original_folder_and_refuse_unknown_context() {
        use super::{OpenLink, resolve_message_link};
        use std::path::PathBuf;
        let context = hull_core::MessagePathContext {
            folders: hull_core::ProjectFolders::new(PathBuf::from("/project"), vec![]),
            working_directory: PathBuf::from("/project/old"),
        };
        assert!(matches!(
            resolve_message_link("brief.md:12", Some(&context)),
            Some(OpenLink::File(path, Some(lines)))
                if path == std::path::Path::new("/project/old/brief.md") && lines == (12..=12)
        ));
        assert!(resolve_message_link("brief.md", None).is_none());
        let absolute = if cfg!(windows) {
            "C:/project/new/brief.md"
        } else {
            "/project/new/brief.md"
        };
        assert!(matches!(
            resolve_message_link(absolute, None),
            Some(OpenLink::File(_, _))
        ));
    }
    #[test]
    fn html_links_resolve_paths_and_preserve_fragments() {
        use super::{OpenLink, resolve_link};
        let base = std::path::Path::new("/project");
        let (file_url, file_path) = if cfg!(windows) {
            ("file:///C:/tmp/my%20page.html#part", "C:/tmp/my page.html")
        } else {
            ("file:///tmp/my%20page.html#part", "/tmp/my page.html")
        };
        for (value, expected, fragment) in [
            (
                "docs/my%20page.html#intro",
                "/project/docs/my page.html",
                Some("intro"),
            ),
            ("/tmp/page.HTM#L12", "/tmp/page.HTM", Some("L12")),
            (file_url, file_path, Some("part")),
            ("index.html", "/project/index.html", None),
        ] {
            assert!(
                matches!(resolve_link(value, Some(base)), Some(OpenLink::Html(path, actual))
                if path == std::path::Path::new(expected) && actual.as_deref() == fragment),
                "{value}"
            );
        }
        assert!(resolve_link("index.html#%0A", Some(base)).is_none());
        assert!(super::linkify_paths("See page.htm#intro", &[]).contains("](<page.htm#intro>)"));
        assert_eq!(super::linkify_paths("`bad>.html`", &[]), "`bad>.html`");
        assert!(
            super::linkify_paths("Open `docs/my page.html#intro`", &[])
                .contains("](<docs/my page.html#intro>)")
        );
        assert!(
            matches!(resolve_link("https://example.com/a.html#section", Some(base)),
            Some(OpenLink::Web(url)) if url.ends_with("#section"))
        );
        assert!(matches!(
            resolve_link("notes.md", Some(base)),
            Some(OpenLink::File(_, _))
        ));
    }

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
            ("src/main.rs#L3C7", "src/main.rs", Some(3..=3)),
            ("src/main.rs:L12", "src/main.rs", Some(12..=12)),
            ("src/main.rs:12–20", "src/main.rs", Some(12..=20)),
            ("docs/guide.md#usage", "docs/guide.md", None),
            ("docs/Road map #4.md", "docs/Road map #4.md", None),
            ("file:///tmp/a.md:3", "file:///tmp/a.md", Some(3..=3)),
            ("src/main.rs:0", "src/main.rs:0", None),
            ("src/main.rs:10-8", "src/main.rs:10-8", None),
        ] {
            assert_eq!(super::split_location(value), (path, lines), "{value}");
        }
    }

    #[test]
    fn plain_messages_link_only_the_path() {
        let text = "Check (src/main.rs:12), `~/notes.md` and github.com/x/y.rs, not Node.js.\nAlso /tmp/out.log from .claude/skills/release/SKILL.md";
        let paths: Vec<_> = super::path_ranges(text, &[])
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
        let text = "Open _draft.md, first design.figcraft and second design.figcraft, then My report.verylongextension and README";
        let paths: Vec<_> = super::path_ranges(
            text,
            &[
                "_draft.md",
                "first design.figcraft",
                "second design.figcraft",
                "My report.verylongextension",
                "README",
            ],
        )
        .into_iter()
        .map(|range| &text[range])
        .collect();
        assert_eq!(
            paths,
            [
                "_draft.md",
                "first design.figcraft",
                "second design.figcraft",
                "My report.verylongextension",
                "README",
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
        assert_eq!(
            link_target(if cfg!(windows) {
                "file:///C:/tmp/a%20b.md"
            } else {
                "file:///tmp/a%20b.md"
            }),
            Some(LinkTarget::File(PathBuf::from(if cfg!(windows) {
                "C:/tmp/a b.md"
            } else {
                "/tmp/a b.md"
            })))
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
        #[cfg(unix)]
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
            assert!(super::shown_target(&path).is_none(), "{name}");
        }
        // A reveal also takes a plain folder, never a bundle.
        for (name, shown) in [("docs", true), ("Tool.app", false)] {
            let path = directory.path().join(name);
            std::fs::create_dir(&path).unwrap();
            assert_eq!(super::shown_target(&path).is_some(), shown, "{name}");
        }
        #[cfg(unix)]
        {
            let executable = directory.path().join("program");
            std::fs::write(&executable, b"test").unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
            let link = directory.path().join("report.txt");
            symlink(&executable, &link).unwrap();
            assert!(super::safe_external_file(&executable).is_none());
            assert!(super::safe_external_file(&link).is_none());
        }
        #[cfg(windows)]
        for name in [
            "run.cmd",
            "run.ps1",
            "open.lnk",
            "open.url",
            "installer.msi",
            "run.scr",
            "run.pyw",
            "install.application",
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, b"test").unwrap();
            assert!(super::safe_external_file(&path).is_none(), "{name}");
        }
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
            ("_src/main.rs_", "_[src/main.rs](<src/main.rs>)_"),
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
            assert_eq!(linkify_paths(input, &[]), expected);
        }
        assert_eq!(
            linkify_paths(
                "Open _draft.md, report.webp, My design.figcraft, document.verylongextension and README",
                &[
                    "_draft.md",
                    "report.webp",
                    "My design.figcraft",
                    "document.verylongextension",
                    "README",
                ],
            ),
            "Open [_draft.md](<_draft.md>), [report.webp](<report.webp>), [My design.figcraft](<My design.figcraft>), [document.verylongextension](<document.verylongextension>) and [README](<README>)"
        );
        let names = ["", "report", "report.final.pdf"];
        assert_eq!(
            linkify_paths("See report.final.pdf.", &names),
            "See [report.final.pdf](<report.final.pdf>)."
        );
        assert_eq!(
            super::path_ranges("See report.final.pdf.", &names),
            vec![4..20]
        );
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
            assert_eq!(linkify_paths(unchanged, &[]), unchanged);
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

    #[cfg(windows)]
    #[test]
    fn windows_file_links_resolve_drive_paths_and_refuse_device_paths() {
        use super::{OpenLink, resolve_link};
        use std::path::Path;

        assert!(matches!(
            resolve_link(r"C:\Reports\readme.md:12", None),
            Some(OpenLink::File(path, Some(lines)))
                if path == Path::new(r"C:\Reports\readme.md") && lines == (12..=12)
        ));
        assert!(matches!(
            resolve_link("C:/Reports/january.html#totals", None),
            Some(OpenLink::Html(path, Some(fragment)))
                if path == Path::new(r"C:\Reports\january.html") && fragment == "totals"
        ));
        assert_eq!(
            super::linkify_paths(r"Read C:\Reports\readme.md:12.", &[]),
            r"Read [C:\Reports\readme.md:12](<C:\Reports\readme.md:12>)."
        );
        assert!(resolve_link(r"\\.\PhysicalDrive0", None).is_none());
        let base = Path::new(r"\\host\share\project");
        for remote in [
            r"\\host\share\notes.txt",
            r"\\?\UNC\host\share\notes.txt",
            "file://host/share/notes.txt",
            r"\\host\share\project\..\notes.txt",
        ] {
            assert!(resolve_link(remote, None).is_none());
            assert!(resolve_link(remote, Some(base)).is_none());
        }
        assert!(
            matches!(resolve_link("notes.txt",Some(base)),Some(OpenLink::File(path,_)) if path==base.join("notes.txt"))
        );
        assert!(resolve_link("../outside.txt", Some(base)).is_none());
        assert!(resolve_link(r"C:\Reports\readme.md:stream", None).is_none());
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
