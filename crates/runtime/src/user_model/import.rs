use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use hull_core::ContentHash;
use serde::Deserialize;
use thiserror::Error;

pub(super) const MAX_IMPORT_FILE_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_IMPORT_ITEMS: usize = 1_000;
/// Maximum number of selected files read by one preview or adoption call.
pub const IMPORT_FILE_WINDOW_SIZE: usize = 5;
const MAX_TEXT_BYTES: usize = 4 * 1024;
const MAX_OPTION_BYTES: usize = 1024;
const MAX_OPTIONS: usize = 16;

/// A source candidate stays pending until the user makes an explicit import decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportCandidateState {
    /// Parsed and previewable, but not yet adopted into the user model.
    Pending,
}

/// Untrusted, local-only content extracted from one explicitly selected file.
#[derive(Clone, Eq, PartialEq)]
pub struct ImportCandidate {
    id: String,
    situation: String,
    options: Vec<String>,
    selection_or_correction: Option<String>,
    rationale: Option<String>,
    state: ImportCandidateState,
}

impl ImportCandidate {
    /// Returns the stable ID within the selected source.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the candidate's situation text for a local preview.
    #[must_use]
    pub fn situation(&self) -> &str {
        &self.situation
    }

    /// Returns the candidate's available alternatives.
    #[must_use]
    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// Returns a selected answer for structured records, if one was supplied.
    #[must_use]
    pub fn selection_or_correction(&self) -> Option<&str> {
        self.selection_or_correction.as_deref()
    }

    /// Returns an optional rationale for structured records.
    #[must_use]
    pub fn rationale(&self) -> Option<&str> {
        self.rationale.as_deref()
    }

    /// Returns the explicit import decision state.
    #[must_use]
    pub const fn state(&self) -> ImportCandidateState {
        self.state
    }
}

impl fmt::Debug for ImportCandidate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImportCandidate")
            .field("id", &"[REDACTED]")
            .field("content", &"[REDACTED]")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// A local preview of explicitly selected files. Paths are not retained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportPreview {
    sources: Vec<ImportSourcePreview>,
    candidate_count: usize,
    previewed_at: hull_core::Timestamp,
}

impl ImportPreview {
    /// Returns the number of parsed candidates across all selected sources.
    #[must_use]
    pub const fn candidate_count(&self) -> usize {
        self.candidate_count
    }

    /// Returns the stable timestamp used for source and episode records from this preview.
    #[must_use]
    pub const fn previewed_at(&self) -> hull_core::Timestamp {
        self.previewed_at
    }

    /// Returns per-selection results in the order the files were supplied.
    #[must_use]
    pub fn sources(&self) -> &[ImportSourcePreview] {
        &self.sources
    }
}

/// The result for one explicitly selected file, identified only by selection order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportSourcePreview {
    selection_index: usize,
    candidates: Vec<ImportCandidate>,
    error: Option<ImportParseError>,
    content_hash: Option<ContentHash>,
    parser_version: Option<&'static str>,
    decision_schema: Option<u32>,
}

/// Explicit owner selection and permissions for one source in a prior preview.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportAdoptionSelection {
    pub(super) selection_index: usize,
    pub(super) candidate_ids: Vec<String>,
    pub(super) permissions: hull_core::SourcePermissions,
}

impl ImportAdoptionSelection {
    /// Creates an adoption choice for selected candidate IDs from one preview source.
    #[must_use]
    pub const fn new(
        selection_index: usize,
        candidate_ids: Vec<String>,
        permissions: hull_core::SourcePermissions,
    ) -> Self {
        Self {
            selection_index,
            candidate_ids,
            permissions,
        }
    }
}

/// A bounded preview page and its explicit choices, ready for one atomic multi-page adoption.
///
/// The page keeps only selected candidates in memory. Original paths and source hashes remain
/// attached so Runtime can re-read and verify each selected source immediately before adoption.
#[derive(Clone)]
pub struct ImportAdoptionPage {
    pub(super) paths: Vec<PathBuf>,
    pub(super) preview: ImportPreview,
    pub(super) selections: Vec<ImportAdoptionSelection>,
}

impl ImportAdoptionPage {
    /// Creates a page request, retaining only the candidates selected for adoption.
    #[must_use]
    pub fn new(
        paths: Vec<PathBuf>,
        mut preview: ImportPreview,
        selections: Vec<ImportAdoptionSelection>,
    ) -> Self {
        let selected_by_source: BTreeMap<_, BTreeSet<_>> = selections
            .iter()
            .map(|selection| {
                (
                    selection.selection_index,
                    selection.candidate_ids.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        for source in &mut preview.sources {
            if let Some(selected) = selected_by_source.get(&source.selection_index) {
                source
                    .candidates
                    .retain(|candidate| selected.contains(candidate.id()));
            } else {
                source.candidates.clear();
            }
        }
        preview.candidate_count = preview
            .sources
            .iter()
            .map(|source| source.candidates.len())
            .sum();
        Self {
            paths,
            preview,
            selections,
        }
    }

    /// Returns whether the selected sources still match a freshly loaded page.
    #[must_use]
    pub fn matches_page(&self, paths: &[PathBuf], preview: &ImportPreview) -> bool {
        if self.paths != paths || self.selections.is_empty() {
            return false;
        }
        self.selections.iter().all(|selection| {
            let Some(previous) = self.preview.sources.get(selection.selection_index) else {
                return false;
            };
            let Some(current) = preview.sources.get(selection.selection_index) else {
                return false;
            };
            previous.selection_index == current.selection_index
                && previous.content_hash == current.content_hash
                && previous.parser_version == current.parser_version
                && previous.decision_schema == current.decision_schema
                && previous.error == current.error
                && selection.candidate_ids.iter().all(|candidate_id| {
                    let previous_candidate = previous
                        .candidates()
                        .iter()
                        .find(|candidate| candidate.id() == candidate_id);
                    let current_candidate = current
                        .candidates()
                        .iter()
                        .find(|candidate| candidate.id() == candidate_id);
                    previous_candidate.is_some() && previous_candidate == current_candidate
                })
        })
    }

    /// Returns the number of selected candidates held by this page.
    #[must_use]
    pub fn selected_candidate_count(&self) -> usize {
        self.selections
            .iter()
            .map(|selection| selection.candidate_ids.len())
            .sum()
    }
}

impl ImportSourcePreview {
    /// Returns this file's zero-based position in the selection list.
    #[must_use]
    pub const fn selection_index(&self) -> usize {
        self.selection_index
    }

    /// Returns candidates parsed from this file. All remain pending.
    #[must_use]
    pub fn candidates(&self) -> &[ImportCandidate] {
        &self.candidates
    }

    /// Returns a fixed-category error without exposing the file path or contents.
    #[must_use]
    pub const fn error(&self) -> Option<ImportParseError> {
        self.error
    }

    /// Returns the content hash captured during local preview, when the file was readable.
    #[must_use]
    pub const fn content_hash(&self) -> Option<&ContentHash> {
        self.content_hash.as_ref()
    }

    /// Returns the parser contract used for this preview.
    #[must_use]
    pub const fn parser_version(&self) -> Option<&'static str> {
        self.parser_version
    }

    /// Returns the structured decision schema version, or `None` for plain text.
    #[must_use]
    pub const fn decision_schema(&self) -> Option<u32> {
        self.decision_schema
    }
}

pub(super) const DECISION_PARSER_VERSION: &str = "decision-jsonl-v1";

/// Fixed import failure categories. These deliberately omit paths and selected text.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ImportParseError {
    /// The selected filename does not use a supported local format.
    #[error("unsupported import format")]
    UnsupportedFormat,
    /// The selected file exceeds the accepted per-file byte bound.
    #[error("import exceeds the file size limit")]
    FileTooLarge,
    /// The selected file is not valid UTF-8.
    #[error("import is not valid UTF-8")]
    InvalidUtf8,
    /// The selected file exceeds the accepted candidate bound.
    #[error("import exceeds the candidate limit")]
    TooManyCandidates,
    /// A source contains the same structured candidate identity more than once.
    #[error("structured import contains duplicate candidate identities")]
    DuplicateCandidateId,
    /// The selected path does not resolve to a regular non-symlink file.
    #[error("selected import is not a regular file")]
    InvalidSelectedFile,
    /// The selected file could not be read.
    #[error("selected import could not be read")]
    ReadFailed,
    /// A structured JSONL row is malformed or has unknown fields.
    #[error("structured import contains an invalid record")]
    InvalidRecord,
    /// A structured JSONL row uses a schema revision this parser does not support.
    #[error("structured import schema revision is unsupported")]
    UnsupportedSchemaVersion,
    /// A required field is empty or exceeds its accepted byte bound.
    #[error("structured import field is invalid")]
    InvalidField,
    /// A structured import contains more alternatives than the accepted bound.
    #[error("structured import has too many options")]
    TooManyOptions,
    /// The selected source contains no usable candidates.
    #[error("import contains no candidates")]
    EmptyImport,
    /// No files were selected for preview.
    #[error("no import files were selected")]
    EmptySelection,
    /// The number of selected files exceeds the accepted batch bound.
    #[error("import selection exceeds the file count limit")]
    TooManyFiles,
    /// The selected file changed after its preview was created.
    #[error("import source changed after preview")]
    ChangedSincePreview,
    /// The selection contains a candidate that cannot be adopted as a decision.
    #[error("selected import candidate is not an adoptable decision")]
    NotAdoptable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionRecordV1 {
    schema_version: u32,
    decision_id: String,
    situation: String,
    #[serde(default)]
    options: Vec<String>,
    selection_or_correction: String,
    #[serde(default)]
    rationale: Option<String>,
}

/// Parses UTF-8 `.txt`, `.md`, or version-1 decision JSONL bytes into pending candidates.
///
/// Version-1 JSONL records use `schema_version`, `decision_id`, `situation`, `options`,
/// `selection_or_correction`, and optional `rationale`. Unknown fields are rejected so embedded
/// metadata cannot silently acquire authority. Parsed content is returned only to the caller and
/// never included in errors or debug output.
///
/// # Errors
/// Returns a fixed-category error for unsupported formats, invalid UTF-8, oversized sources,
/// malformed records, unsupported schema revisions, invalid field bounds, or empty input.
pub fn parse_import_bytes(
    file_name: &str,
    bytes: &[u8],
) -> Result<Vec<ImportCandidate>, ImportParseError> {
    if bytes.len() > MAX_IMPORT_FILE_BYTES {
        return Err(ImportParseError::FileTooLarge);
    }
    let extension = file_name.rsplit_once('.').map(|(_, ext)| ext);
    let extension = extension.ok_or(ImportParseError::UnsupportedFormat)?;
    let format = match extension.to_ascii_lowercase().as_str() {
        "txt" | "md" => ImportFormat::Text,
        "jsonl" => ImportFormat::DecisionJsonl,
        _ => return Err(ImportParseError::UnsupportedFormat),
    };
    let text = std::str::from_utf8(bytes).map_err(|_| ImportParseError::InvalidUtf8)?;

    let mut candidates = match format {
        ImportFormat::Text => parse_text(text)?,
        ImportFormat::DecisionJsonl => parse_decision_jsonl(text)?,
    };
    if candidates.is_empty() {
        return Err(ImportParseError::EmptyImport);
    }
    if candidates.len() > MAX_IMPORT_ITEMS {
        return Err(ImportParseError::TooManyCandidates);
    }
    for (index, candidate) in candidates.iter_mut().enumerate() {
        if candidate.id.is_empty() {
            candidate.id = format!("candidate-{}", index + 1);
        }
    }
    Ok(candidates)
}

#[derive(Clone, Copy)]
enum ImportFormat {
    Text,
    DecisionJsonl,
}

/// Reads only an explicitly selected regular file and stops at the per-file byte cap.
///
/// # Errors
/// Returns a fixed-category error for symlinks, non-files, unreadable files, or oversized input.
pub fn read_selected_file(path: &Path) -> Result<Vec<u8>, ImportParseError> {
    let selected_metadata = fs::symlink_metadata(path).map_err(|_| ImportParseError::ReadFailed)?;
    if selected_metadata.file_type().is_symlink() || !selected_metadata.is_file() {
        return Err(ImportParseError::InvalidSelectedFile);
    }

    let file = File::open(path).map_err(|_| ImportParseError::ReadFailed)?;
    let opened_metadata = file.metadata().map_err(|_| ImportParseError::ReadFailed)?;
    if !opened_metadata.is_file() {
        return Err(ImportParseError::InvalidSelectedFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if selected_metadata.dev() != opened_metadata.dev()
            || selected_metadata.ino() != opened_metadata.ino()
        {
            return Err(ImportParseError::InvalidSelectedFile);
        }
    }

    let mut bytes = Vec::with_capacity(
        MAX_IMPORT_FILE_BYTES
            .min(usize::try_from(opened_metadata.len()).unwrap_or(MAX_IMPORT_FILE_BYTES)),
    );
    file.take(u64::try_from(MAX_IMPORT_FILE_BYTES + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .map_err(|_| ImportParseError::ReadFailed)?;
    if bytes.len() > MAX_IMPORT_FILE_BYTES {
        return Err(ImportParseError::FileTooLarge);
    }
    Ok(bytes)
}

/// Reads and parses a bounded selection of local files without adopting any candidates.
///
/// The batch accepts at most five files, each no larger than [`MAX_IMPORT_FILE_BYTES`],
/// and at most [`MAX_IMPORT_ITEMS`] candidates in total. A file-level failure is retained
/// as a fixed-category error for that selection while other files continue to preview.
/// Paths are used only for the read and format check and are not retained in the result.
///
/// # Errors
/// Returns [`ImportParseError::EmptySelection`] for no files and
/// [`ImportParseError::TooManyFiles`] when the file-count limit is exceeded.
pub fn preview_selected_files(
    paths: &[std::path::PathBuf],
) -> Result<ImportPreview, ImportParseError> {
    if paths.is_empty() {
        return Err(ImportParseError::EmptySelection);
    }
    if paths.len() > IMPORT_FILE_WINDOW_SIZE {
        return Err(ImportParseError::TooManyFiles);
    }

    let mut candidate_count = 0usize;
    let mut sources = Vec::with_capacity(paths.len());
    for (selection_index, path) in paths.iter().enumerate() {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let read = read_selected_file(path);
        let content_hash = read.as_ref().ok().map(|bytes| ContentHash::sha256(bytes));
        let parsed = read.and_then(|bytes| parse_import_bytes(file_name, &bytes));
        let decision_schema = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("jsonl"))
            .then_some(1);
        let (candidates, error) = match parsed {
            Ok(candidates)
                if candidate_count.saturating_add(candidates.len()) <= MAX_IMPORT_ITEMS =>
            {
                candidate_count += candidates.len();
                (candidates, None)
            }
            Ok(_) => (Vec::new(), Some(ImportParseError::TooManyCandidates)),
            Err(error) => (Vec::new(), Some(error)),
        };
        sources.push(ImportSourcePreview {
            selection_index,
            candidates,
            error,
            content_hash,
            parser_version: (decision_schema == Some(1)).then_some(DECISION_PARSER_VERSION),
            decision_schema,
        });
    }

    Ok(ImportPreview {
        sources,
        candidate_count,
        previewed_at: hull_core::Timestamp::now(),
    })
}

fn parse_text(text: &str) -> Result<Vec<ImportCandidate>, ImportParseError> {
    let mut candidates = Vec::new();
    let mut paragraph = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            push_text_candidate(&mut candidates, &mut paragraph)?;
        } else {
            paragraph.push(line.trim_end());
        }
    }
    push_text_candidate(&mut candidates, &mut paragraph)?;
    Ok(candidates)
}

fn push_text_candidate(
    candidates: &mut Vec<ImportCandidate>,
    paragraph: &mut Vec<&str>,
) -> Result<(), ImportParseError> {
    let situation = paragraph.join("\n").trim().to_owned();
    paragraph.clear();
    if situation.is_empty() {
        return Ok(());
    }
    if situation.len() > MAX_TEXT_BYTES {
        return Err(ImportParseError::InvalidField);
    }
    if candidates.len() == MAX_IMPORT_ITEMS {
        return Err(ImportParseError::TooManyCandidates);
    }
    candidates.push(ImportCandidate {
        id: String::new(),
        situation,
        options: Vec::new(),
        selection_or_correction: None,
        rationale: None,
        state: ImportCandidateState::Pending,
    });
    Ok(())
}

fn parse_decision_jsonl(text: &str) -> Result<Vec<ImportCandidate>, ImportParseError> {
    let mut candidates = Vec::new();
    let mut ids = BTreeSet::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if candidates.len() == MAX_IMPORT_ITEMS {
            return Err(ImportParseError::TooManyCandidates);
        }
        let record: DecisionRecordV1 =
            serde_json::from_str(line).map_err(|_| ImportParseError::InvalidRecord)?;
        if record.schema_version != 1 {
            return Err(ImportParseError::UnsupportedSchemaVersion);
        }
        validate_field(&record.decision_id, 128, false)?;
        if !ids.insert(record.decision_id.clone()) {
            return Err(ImportParseError::DuplicateCandidateId);
        }
        validate_field(&record.situation, MAX_TEXT_BYTES, false)?;
        validate_field(&record.selection_or_correction, MAX_TEXT_BYTES, false)?;
        if record.options.len() > MAX_OPTIONS {
            return Err(ImportParseError::TooManyOptions);
        }
        for option in &record.options {
            validate_field(option, MAX_OPTION_BYTES, false)?;
        }
        if let Some(rationale) = &record.rationale {
            validate_field(rationale, MAX_TEXT_BYTES, true)?;
        }
        candidates.push(ImportCandidate {
            id: record.decision_id,
            situation: record.situation,
            options: record.options,
            selection_or_correction: Some(record.selection_or_correction),
            rationale: record.rationale,
            state: ImportCandidateState::Pending,
        });
    }
    Ok(candidates)
}

fn validate_field(
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> Result<(), ImportParseError> {
    if value.len() > max_bytes || (!allow_empty && value.trim().is_empty()) {
        return Err(ImportParseError::InvalidField);
    }
    Ok(())
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
