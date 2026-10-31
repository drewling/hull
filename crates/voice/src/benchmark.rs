//! Shared validation and metrics for the fixed-corpus voice benchmark.

use std::{collections::HashSet, fs, io, path::Path};

pub const MANIFEST_HEADER: &str = "id\tspeaker_id\treference\tpcm_sha256";
pub const EXPECTED_CLIP_COUNT: usize = 100;

/// One trusted row from the checked-in benchmark manifest.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BenchmarkClip {
    pub id: String,
    pub speaker_id: u32,
    pub reference: String,
    pub pcm_sha256: String,
}

/// Reads and validates a benchmark manifest before any clip path is constructed.
///
/// # Errors
///
/// Returns `InvalidData` if the header, row count, IDs, references, hashes, or IDs' uniqueness
/// do not match the fixed manifest contract.
pub fn read_manifest(path: &Path) -> io::Result<Vec<BenchmarkClip>> {
    let contents = fs::read_to_string(path)?;
    parse_manifest(&contents)
}

/// Parses the fixed-corpus manifest and rejects IDs that could escape the audio directory.
///
/// # Errors
///
/// Returns `InvalidData` if the manifest does not contain exactly 100 unique, valid rows.
pub fn parse_manifest(contents: &str) -> io::Result<Vec<BenchmarkClip>> {
    let mut lines = contents.lines();
    if lines.next() != Some(MANIFEST_HEADER) {
        return Err(invalid_data("manifest header is invalid"));
    }

    let mut clips = Vec::with_capacity(EXPECTED_CLIP_COUNT);
    let mut ids = HashSet::with_capacity(EXPECTED_CLIP_COUNT);
    for (line_index, line) in lines.enumerate() {
        let fields = line.split('\t').collect::<Vec<_>>();
        if fields.len() != 4 {
            return Err(invalid_data(format!(
                "manifest row {} must have four fields",
                line_index + 2
            )));
        }

        let id = fields[0];
        let id_components = id.split('-').collect::<Vec<_>>();
        if id_components.len() != 3
            || id_components.iter().any(|component| {
                component.is_empty() || !component.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err(invalid_data(format!(
                "manifest row {} has an invalid utterance ID",
                line_index + 2
            )));
        }
        if !ids.insert(id) {
            return Err(invalid_data(format!(
                "manifest row {} duplicates an utterance ID",
                line_index + 2
            )));
        }

        let speaker = fields[1];
        if speaker.is_empty() || !speaker.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid_data(format!(
                "manifest row {} has an invalid speaker ID",
                line_index + 2
            )));
        }
        let speaker_id = speaker.parse().map_err(|_| {
            invalid_data(format!(
                "manifest row {} has an unrepresentable speaker ID",
                line_index + 2
            ))
        })?;

        let reference = fields[2];
        if reference.is_empty() {
            return Err(invalid_data(format!(
                "manifest row {} has an empty reference",
                line_index + 2
            )));
        }

        let pcm_sha256 = fields[3];
        if pcm_sha256.len() != 64
            || !pcm_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid_data(format!(
                "manifest row {} has an invalid lowercase SHA-256",
                line_index + 2
            )));
        }

        clips.push(BenchmarkClip {
            id: id.to_owned(),
            speaker_id,
            reference: reference.to_owned(),
            pcm_sha256: pcm_sha256.to_owned(),
        });
    }

    if clips.len() != EXPECTED_CLIP_COUNT {
        return Err(invalid_data(format!(
            "expected {EXPECTED_CLIP_COUNT} manifest clips, found {}",
            clips.len()
        )));
    }
    Ok(clips)
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Lowercases, removes apostrophes, and treats other punctuation as token boundaries.
#[must_use]
pub fn normalized_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for character in text.chars().flat_map(char::to_lowercase) {
        if matches!(character, '\'' | '\u{2019}') {
            continue;
        }
        if character.is_alphanumeric() {
            current.push(character);
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Computes word-level Levenshtein distance with memory proportional to the hypothesis length.
#[must_use]
pub fn edit_distance<T: Eq>(reference: &[T], hypothesis: &[T]) -> usize {
    let mut previous = (0..=hypothesis.len()).collect::<Vec<_>>();
    for (row, reference_word) in reference.iter().enumerate() {
        let mut current = Vec::with_capacity(hypothesis.len() + 1);
        current.push(row + 1);
        for (column, hypothesis_word) in hypothesis.iter().enumerate() {
            let substitution = previous[column] + usize::from(reference_word != hypothesis_word);
            let deletion = previous[column + 1] + 1;
            let insertion = current[column] + 1;
            current.push(substitution.min(deletion).min(insertion));
        }
        previous = current;
    }
    previous[hypothesis.len()]
}

/// Returns the nearest-rank percentile for a rational percentile in `[1/denominator, 1]`.
#[must_use]
pub fn nearest_rank_percentile(values: &[f64], numerator: u32, denominator: u32) -> Option<f64> {
    if values.is_empty() || denominator == 0 || numerator == 0 || numerator > denominator {
        return None;
    }
    if values.iter().any(|value| !value.is_finite()) {
        return None;
    }

    let count = u64::try_from(values.len()).ok()?;
    let scaled_rank = count.checked_mul(u64::from(numerator))?;
    let denominator = u64::from(denominator);
    let quotient = scaled_rank / denominator;
    let round_up = u64::from(scaled_rank % denominator != 0);
    let rank = quotient + round_up;
    let index = usize::try_from(rank.checked_sub(1)?).ok()?;

    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(index).copied()
}

/// Converts edit counts to a percentage, returning `None` if the inputs cannot be represented.
#[must_use]
pub fn rate_percent(edits: usize, reference_words: usize) -> Option<f64> {
    if reference_words == 0 {
        return Some(0.0);
    }
    let edits = f64::from(u32::try_from(edits).ok()?);
    let reference_words = f64::from(u32::try_from(reference_words).ok()?);
    Some(edits * 100.0 / reference_words)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{
        EXPECTED_CLIP_COUNT, edit_distance, nearest_rank_percentile, normalized_words,
        parse_manifest, rate_percent,
    };

    const PINNED_MANIFEST: &str = include_str!("../benchmark/librispeech-test-clean-100.tsv");

    #[test]
    fn checked_in_manifest_has_expected_header_rows_hashes_and_unique_ids() {
        let clips = parse_manifest(PINNED_MANIFEST).expect("checked-in manifest is valid");
        assert_eq!(clips.len(), EXPECTED_CLIP_COUNT);
        let mut ids = std::collections::HashSet::new();
        for clip in clips {
            assert!(ids.insert(clip.id));
            assert_eq!(clip.pcm_sha256.len(), 64);
            assert!(
                clip.pcm_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
        }
    }

    #[test]
    fn manifest_rejects_path_traversal_duplicate_ids_and_malformed_hashes() {
        let valid = || {
            let mut manifest = String::from("id\tspeaker_id\treference\tpcm_sha256\n");
            for index in 0..EXPECTED_CLIP_COUNT {
                writeln!(
                    &mut manifest,
                    "100-200-{index:04}\t100\tshort phrase\t{}",
                    "a".repeat(64)
                )
                .expect("writing to an in-memory String is infallible");
            }
            manifest
        };

        let mut traversal = valid();
        traversal = traversal.replacen("100-200-0000", "../escape", 1);
        assert!(parse_manifest(&traversal).is_err());

        let mut duplicate = valid();
        duplicate = duplicate.replacen("100-200-0001", "100-200-0000", 1);
        assert!(parse_manifest(&duplicate).is_err());

        let mut bad_hash = valid();
        bad_hash = bad_hash.replacen(&"a".repeat(64), &"z".repeat(64), 1);
        assert!(parse_manifest(&bad_hash).is_err());
    }

    #[test]
    fn normalized_words_remove_ascii_and_curly_apostrophes() {
        assert_eq!(
            normalized_words("Hello, WORLD! don't stop; rock’n’roll."),
            ["hello", "world", "dont", "stop", "rocknroll"].map(str::to_owned)
        );
    }

    #[test]
    fn edit_distance_counts_word_insertions_deletions_and_substitutions() {
        let reference = ["one", "two", "three"];
        let hypothesis = ["one", "new", "three", "four"];
        assert_eq!(edit_distance(&reference, &hypothesis), 2);
    }

    #[test]
    fn nearest_rank_percentile_uses_checked_rational_ranks() {
        let values = (1..=100).map(f64::from).collect::<Vec<_>>();
        assert_eq!(nearest_rank_percentile(&values, 50, 100), Some(50.0));
        assert_eq!(nearest_rank_percentile(&values, 95, 100), Some(95.0));
        assert_eq!(nearest_rank_percentile(&[], 95, 100), None);
        assert_eq!(nearest_rank_percentile(&values, 101, 100), None);
    }

    #[test]
    fn rate_percent_checks_integer_conversion() {
        assert_eq!(rate_percent(1, 4), Some(25.0));
        assert_eq!(rate_percent(1, 0), Some(0.0));
        assert_eq!(rate_percent(usize::MAX, 4), None);
    }
}
