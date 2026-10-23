use std::fmt;

const PROPOSAL_SUFFIX_CHARS: usize = 400;

const PROPOSAL_PHRASES: &[&str] = &[
    "my commitment",
    "i commit to",
    "should i",
    "should we",
    "want me to",
    "shall i",
    "shall we",
    "would you like",
    "do you want",
    "can i",
    "may i",
    "which one",
    "which option",
    "recommend",
    "propose",
    "i can help",
    "i can save",
    "i can add",
    "i can change",
    "i can move",
    "i can use",
    "i can create",
    "i can send",
    "i can schedule",
    "i can run",
    "i can update",
    "i could help",
    "i could save",
    "i could add",
    "i could change",
    "i could move",
    "i could use",
    "i could create",
    "i could send",
    "i could schedule",
    "i could run",
    "i could update",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageRole {
    /// A message authored by the assistant.
    Assistant,
    /// A message typed by the user.
    User,
    /// A tool result or tool-authored message.
    Tool,
    /// A non-user, non-assistant transcript message.
    Other,
}

/// Borrowed transcript message used by the local behavior extractor.
pub struct ConversationMessage<'a> {
    role: MessageRole,
    text: &'a str,
    timestamp: Option<&'a str>,
    tool_result: bool,
    display_role: Option<&'a str>,
}

impl<'a> ConversationMessage<'a> {
    /// Creates a transcript message from its role and text.
    #[must_use]
    pub const fn new(role: MessageRole, text: &'a str) -> Self {
        Self {
            role,
            text,
            timestamp: None,
            tool_result: false,
            display_role: None,
        }
    }

    /// Adds the source timestamp required for a user reply to become behavior evidence.
    #[must_use]
    pub const fn with_timestamp(mut self, timestamp: &'a str) -> Self {
        self.timestamp = Some(timestamp);
        self
    }

    /// Marks the message as carrying tool-result content.
    #[must_use]
    pub const fn with_tool_result(mut self) -> Self {
        self.tool_result = true;
        self
    }

    /// Adds the source display role used to exclude synthetic system rows.
    #[must_use]
    pub const fn with_display_role(mut self, display_role: &'a str) -> Self {
        self.display_role = Some(display_role);
        self
    }
}

/// An assistant proposal and its immediately following typed user reply.
pub struct BehaviorPair<'a> {
    proposal: &'a str,
    reply: &'a str,
    timestamp: &'a str,
}

impl BehaviorPair<'_> {
    /// Returns the matched assistant proposal.
    #[must_use]
    pub const fn proposal(&self) -> &str {
        self.proposal
    }

    /// Returns the typed user reply.
    #[must_use]
    pub const fn reply(&self) -> &str {
        self.reply
    }

    /// Returns the user-reply timestamp from its source transcript.
    #[must_use]
    pub const fn timestamp(&self) -> &str {
        self.timestamp
    }
}

impl fmt::Debug for BehaviorPair<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BehaviorPair")
            .field("content", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// Returns whether assistant text contains a recognized choice or action proposal.
#[must_use]
pub fn is_decision_proposal(text: &str) -> bool {
    let suffix = text
        .chars()
        .rev()
        .take(PROPOSAL_SUFFIX_CHARS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>()
        .to_lowercase();

    PROPOSAL_PHRASES
        .iter()
        .any(|phrase| contains_word_bounded(&suffix, phrase))
        || has_option_identifier(&suffix)
}

/// Extracts typed user replies only when immediately preceded by a recognized proposal.
///
/// Tool results, system display rows, relays, automation notices, and unsupported roles cannot
/// create evidence. Returned pairs borrow transcript text and redact their content in `Debug`.
#[must_use]
pub fn extract_behavior_pairs<'a>(
    messages: &'a [ConversationMessage<'a>],
) -> Vec<BehaviorPair<'a>> {
    let mut previous_proposal = None;
    let mut pairs = Vec::new();

    for message in messages {
        match message.role {
            MessageRole::Assistant => {
                previous_proposal = if message.tool_result
                    || is_filtered_display_role(message.display_role)
                    || message.text.trim().is_empty()
                {
                    None
                } else {
                    Some(message.text)
                };
            }
            MessageRole::Tool => previous_proposal = None,
            MessageRole::User => {
                if !is_typed_user_message(message) {
                    previous_proposal = None;
                    continue;
                }
                let Some(timestamp) = message.timestamp else {
                    previous_proposal = None;
                    continue;
                };
                if let Some(proposal) = previous_proposal.take()
                    && is_decision_proposal(proposal)
                {
                    pairs.push(BehaviorPair {
                        proposal,
                        reply: message.text,
                        timestamp,
                    });
                }
            }
            MessageRole::Other => {}
        }
    }

    pairs
}

fn is_typed_user_message(message: &ConversationMessage<'_>) -> bool {
    let text = message.text.trim();
    if text.is_empty()
        || message
            .timestamp
            .is_none_or(|timestamp| timestamp.trim().is_empty())
        || message.tool_result
        || is_filtered_display_role(message.display_role)
        || text.contains("<system-reminder")
        || text.starts_with("<command-")
        || text.starts_with("<local-command")
    {
        return false;
    }

    !text.lines().any(|line| {
        let line = strip_timestamp_prefix(line.trim());
        let lower_line = line.to_ascii_lowercase();
        is_relay_header(line)
            || starts_with_notice(line, &["scheduled", "ambient"])
            || starts_with_notice(
                line,
                &[
                    "todo",
                    "todo reminder",
                    "watchdog",
                    "wake",
                    "wake-up",
                    "sweep",
                ],
            )
            || lower_line.starts_with("[auto]")
            || (lower_line.starts_with("you have ") && lower_line.contains(" incomplete todo"))
            || lower_line.starts_with("background task stalled")
    })
}

fn is_filtered_display_role(display_role: Option<&str>) -> bool {
    matches!(display_role, Some("system" | "background_task"))
}

fn strip_timestamp_prefix(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix('[')
        && let Some((timestamp, remainder)) = rest.split_once(']')
        && (4..=40).contains(&timestamp.chars().count())
    {
        return remainder.trim_start();
    }
    line
}

fn is_relay_header(line: &str) -> bool {
    let Some(address) = line.strip_prefix("From: ") else {
        return false;
    };
    let address = address.split_whitespace().next().unwrap_or_default();
    address
        .split_once('@')
        .is_some_and(|(left, right)| !left.is_empty() && !right.is_empty())
}

fn starts_with_notice(line: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        line.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            && (line.len() == prefix.len()
                || line
                    .get(prefix.len()..)
                    .and_then(|suffix| suffix.chars().next())
                    .is_some_and(char::is_whitespace))
    })
}

fn contains_word_bounded(text: &str, phrase: &str) -> bool {
    let mut search_from = 0;
    while let Some(relative_start) = text[search_from..].find(phrase) {
        let start = search_from + relative_start;
        let end = start + phrase.len();
        let left_is_word = text[..start]
            .chars()
            .next_back()
            .is_some_and(is_word_character);
        let right_is_word = text[end..].chars().next().is_some_and(is_word_character);
        if !left_is_word && !right_is_word {
            return true;
        }
        search_from = end;
    }
    false
}

fn has_option_identifier(text: &str) -> bool {
    let mut search_from = 0;
    while let Some(relative_start) = text[search_from..].find("option ") {
        let start = search_from + relative_start;
        let word_start = start + "option ".len();
        let Some(identifier) = text.get(word_start..) else {
            return false;
        };
        let identifier_len = identifier
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .map(char::len_utf8)
            .sum::<usize>();
        let has_left_boundary = text[..start]
            .chars()
            .next_back()
            .is_none_or(|character| !is_word_character(character));
        let has_right_boundary = identifier
            .get(identifier_len..)
            .and_then(|suffix| suffix.chars().next())
            .is_none_or(|character| !is_word_character(character));
        if identifier_len > 0 && has_left_boundary && has_right_boundary {
            return true;
        }
        search_from = word_start;
    }
    false
}

fn is_word_character(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

#[cfg(test)]
#[path = "matcher_tests.rs"]
mod tests;
