//! What a result is called: its own first sentence, with the next one as its summary.

use hull_core::ProjectCompletedWorkItem;

/// The title and summary of a delivered result, free of Markdown and file paths.
pub(in crate::shell) fn result_words(item: &ProjectCompletedWorkItem) -> (String, Option<String>) {
    words(
        item.result_preview.as_deref().unwrap_or_default(),
        item.result_preview_has_more,
    )
}

fn words(markdown: &str, cut: bool) -> (String, Option<String>) {
    let (mut lines, headings) = report_lines(markdown);
    let mut text = plain_text(&lines.join("\n"));
    // A report that is only a heading is named by it.
    if text.trim().is_empty() {
        lines = headings;
        text = plain_text(&lines.join("\n"));
    }
    let mut sentences = sentences(&text);
    // The Store cut the preview, so a sentence that runs to its end may be unfinished.
    if cut
        && lines.last().copied() == markdown.lines().next_back()
        && let Some(last) = sentences.last_mut()
    {
        *last = cut_text(last);
    }
    let mut sentences = sentences.into_iter();
    let title = sentences.next().map_or_else(
        || "Result".to_owned(),
        |sentence| sentence.trim_end_matches(['.', ':']).to_owned(),
    );
    (title, sentences.next())
}

/// A report's prose lines and its heading lines, leaving out tables and code blocks.
fn report_lines(markdown: &str) -> (Vec<&str>, Vec<&str>) {
    let mut fenced = false;
    let (mut prose, mut headings) = (Vec::new(), Vec::new());
    for line in markdown.lines() {
        let start = line.trim_start();
        if start.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && !start.starts_with('|') {
            // `#12` is a number, not a heading.
            if start.starts_with('#') && start.trim_start_matches('#').starts_with(' ') {
                headings.push(line);
            } else {
                prose.push(line);
            }
        }
    }
    (prose, headings)
}

/// Markdown as plain text, with links as their labels and files by name.
fn plain_text(markdown: &str) -> String {
    let text = match gpui_kit::base::text::editor_host::parse_markdown(markdown, Default::default())
    {
        Ok(blocks) => blocks
            .iter()
            .map(|block| block.text())
            .collect::<Vec<_>>()
            .join("\n"),
        Err(_) => {
            tracing::warn!("could not parse delivered result preview");
            String::new()
        }
    };
    text.lines()
        .map(|line| {
            line.split_whitespace()
                .map(file_name_for_path)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .map(|line| crate::format::without_control_and_bidi(&line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Keep the parent label for relative files with common names. Web addresses and words such as
/// `and/or` stay.
fn file_name_for_path(word: &str) -> String {
    let path = word
        .trim_start_matches(|c: char| "([{<\"'“‘".contains(c))
        .trim_end_matches(|c: char| ".,;:!?)]}>\"'”’".contains(c));
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    let is_path = path.contains('/')
        && !path.contains("://")
        && (["/", "~/", "./", "../"]
            .iter()
            .any(|start| path.starts_with(start))
            || name.contains('.')
            || path.matches('/').count() > 1);
    if !is_path || name.is_empty() {
        return word.to_owned();
    }
    if !path.starts_with(['/', '~'])
        && let Some(parent) = std::path::Path::new(path)
            .parent()
            .and_then(|p| p.file_name())
    {
        return word.replacen(path, &format!("{} · {name}", parent.display()), 1);
    }
    word.replacen(path, name, 1)
}

/// Lines end sentences, as do `.`, `!` and `?` before a capital or a digit.
fn sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    for line in text.lines() {
        let mut sentence = String::new();
        for word in line.split_whitespace() {
            if sentence.ends_with(['.', '!', '?'])
                && word.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
            {
                sentences.push(std::mem::take(&mut sentence));
            }
            if !sentence.is_empty() {
                sentence.push(' ');
            }
            sentence.push_str(word);
        }
        if !sentence.is_empty() {
            sentences.push(sentence);
        }
    }
    sentences
}

/// Text cut by the Store: back to the last whole word, then an ellipsis.
fn cut_text(text: &str) -> String {
    let text = text.trim_end();
    let whole = text
        .rsplit_once(char::is_whitespace)
        .map_or(text, |(head, _)| head);
    format!("{}…", whole.trim_end())
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn a_result_is_named_by_its_first_sentence_without_markdown_or_paths() {
        assert_eq!(
            words(
                "## Summary\n\n**Install instructions** checked. They work on a clean Mac, e.g. a new one. Details follow.",
                false
            ),
            (
                "Install instructions checked".to_owned(),
                Some("They work on a clean Mac, e.g. a new one.".to_owned())
            )
        );
        assert_eq!(
            words(
                "Saved `/Users/a/work/plan.md` and [notes](docs/notes.md) in light/dark.\n- Read https://example.com/a/b.html next",
                false
            ),
            (
                "Saved plan.md and notes in light/dark".to_owned(),
                Some("Read https://example.com/a/b.html next".to_owned())
            )
        );
        assert_eq!(
            words("Done. The rest of th", true),
            ("Done".to_owned(), Some("The rest of…".to_owned()))
        );
        for region in ["north", "south"] {
            let report = format!("`{region}/stock.csv` — 2 data rows:\n\n- oak: 8 units");
            assert_eq!(
                words(&report, false).0,
                format!("{region} · stock.csv — 2 data rows")
            );
        }
        // A heading names a report with no prose, whole even when the Store cut what followed it.
        assert_eq!(
            words("## Release checklist ready\n\n| step | st", true),
            ("Release checklist ready".to_owned(), None)
        );
        assert_eq!(words("#12 is fixed.", false).0, "#12 is fixed");
        assert_eq!(words("", false), ("Result".to_owned(), None));
    }
}
