use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use hull_core::{
    AudioDisclosure, PcmChunk, PcmFormat, Transcriber, TranscriptionRequest, VoiceCancellation,
    VoiceLimits, VoiceSessionId,
};
use hull_voice::{ParakeetModelFiles, ParakeetTranscriber};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SAMPLE_RATE_HZ: u32 = 16_000;
const CHUNK_SAMPLES: usize = 1_600;
const MAX_AUDIO_SECONDS: u64 = 30;
const MAX_CHUNK_SECONDS: u64 = 2;
const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
struct Clip {
    id: String,
    speaker_id: u32,
    reference: String,
    pcm_sha256: String,
    wav_path: PathBuf,
}

#[derive(Debug)]
struct ResultRow {
    id: String,
    speaker_id: u32,
    reference: String,
    hypothesis: String,
    latency_ms: f64,
    raw_edits: usize,
    raw_reference_words: usize,
    normalized_edits: usize,
    normalized_reference_words: usize,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let options = Options::parse()?;
    let report = run_benchmark(&options).await?;
    let output = serde_json::to_string_pretty(&report)?;
    if let Some(path) = options.output {
        fs::write(path, output)?;
    } else {
        println!("{output}");
    }
    Ok(())
}

async fn run_benchmark(options: &Options) -> Result<Value, Box<dyn Error>> {
    let clips = read_manifest(&options.manifest, &options.audio_dir)?;
    let model_files = ParakeetModelFiles::new(
        options.model_dir.join("encoder.int8.onnx"),
        options.model_dir.join("decoder.int8.onnx"),
        options.model_dir.join("joiner.int8.onnx"),
        options.model_dir.join("tokens.txt"),
    );
    let load_started = Instant::now();
    let transcriber = ParakeetTranscriber::load(model_files, options.threads).await?;
    let model_load_ms = elapsed_ms(load_started.elapsed());

    let warmup_samples = load_clip(&clips[0])?;
    let _warmup_result = transcribe(&transcriber, warmup_samples).await?;
    let results = transcribe_corpus(&transcriber, clips).await?;
    Ok(report_json(options, model_load_ms, &results))
}

async fn transcribe_corpus(
    transcriber: &ParakeetTranscriber,
    clips: Vec<Clip>,
) -> Result<Vec<ResultRow>, Box<dyn Error>> {
    let mut results = Vec::with_capacity(clips.len());
    for clip in clips {
        let (samples, actual_hash) = read_wav_pcm(&clip.wav_path)?;
        if actual_hash != clip.pcm_sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("PCM hash mismatch for {}: {actual_hash}", clip.id),
            )
            .into());
        }
        let (hypothesis, latency_ms) = transcribe(&transcriber, samples).await?;
        let raw_reference = raw_words(&clip.reference);
        let raw_hypothesis = raw_words(&hypothesis);
        let normalized_reference = normalized_words(&clip.reference);
        let normalized_hypothesis = normalized_words(&hypothesis);
        results.push(ResultRow {
            id: clip.id,
            speaker_id: clip.speaker_id,
            reference: clip.reference,
            hypothesis,
            latency_ms,
            raw_edits: edit_distance(&raw_reference, &raw_hypothesis),
            raw_reference_words: raw_reference.len(),
            normalized_edits: edit_distance(&normalized_reference, &normalized_hypothesis),
            normalized_reference_words: normalized_reference.len(),
        });
    }
    Ok(results)
}

fn report_json(options: &Options, model_load_ms: f64, results: &[ResultRow]) -> Value {
    let latencies = results.iter().map(|row| row.latency_ms).collect::<Vec<_>>();
    let raw_edits = results.iter().map(|row| row.raw_edits).sum::<usize>();
    let raw_reference_words = results
        .iter()
        .map(|row| row.raw_reference_words)
        .sum::<usize>();
    let normalized_edits = results
        .iter()
        .map(|row| row.normalized_edits)
        .sum::<usize>();
    let normalized_reference_words = results
        .iter()
        .map(|row| row.normalized_reference_words)
        .sum::<usize>();
    let p50 = nearest_rank_percentile(&latencies, 0.50);
    let p95 = nearest_rank_percentile(&latencies, 0.95);
    let normalized_wer = rate_percent(normalized_edits, normalized_reference_words);
    let raw_wer = rate_percent(raw_edits, raw_reference_words);
    json!({
        "schema_version": 1,
        "dataset": {
            "name": "LibriSpeech test-clean",
            "metadata_source": "openslr/librispeech_asr",
            "metadata_revision": "71cacbfb7e2354c4226d01e70d77d5fca3d04ba1",
            "utterance_count": results.len(),
            "speaker_count": results.iter().map(|row| row.speaker_id).collect::<std::collections::BTreeSet<_>>().len(),
        },
        "measurement": {
            "engine": "Hull local Parakeet transcriber",
            "hardware_label": options.hardware_label,
            "sample_rate_hz": SAMPLE_RATE_HZ,
            "cold_model_load_ms": model_load_ms,
            "warmup_runs_excluded": 1,
            "warm_final_text_latency": {
                "definition": "from submission of the final PCM chunk through final transcript return; includes offline decode/finalization, excludes capture, VAD, and app draft insertion",
                "percentile_method": "nearest rank",
                "p50_ms": p50,
                "p95_ms": p95,
                "targets_ms": {"p50": 1000, "p95": 2000},
                "meets_targets": p50 <= 1000.0 && p95 <= 2000.0,
            },
            "endpoint": "final input PCM frame; VAD endpoint not used",
        },
        "wer": {
            "raw": {"edit_count": raw_edits, "reference_word_count": raw_reference_words, "percent": raw_wer},
            "normalized": {
                "normalization": "lowercase; retain alphanumeric characters and whitespace token boundaries; strip punctuation",
                "edit_count": normalized_edits,
                "reference_word_count": normalized_reference_words,
                "percent": normalized_wer,
                "target_percent": 10.0,
                "meets_target": normalized_wer <= 10.0,
            },
        },
        "utterances": results.iter().map(result_json).collect::<Vec<_>>(),
    })
}

struct Options {
    manifest: PathBuf,
    audio_dir: PathBuf,
    model_dir: PathBuf,
    threads: i32,
    hardware_label: String,
    output: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self, Box<dyn Error>> {
        let mut manifest = None;
        let mut audio_dir = None;
        let mut model_dir = None;
        let mut output = None;
        let mut threads = 2;
        let mut hardware_label = None;
        let mut args = env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| invalid_input(format!("missing value for {flag}")))?;
            match flag.as_str() {
                "--manifest" => manifest = Some(PathBuf::from(value)),
                "--audio-dir" => audio_dir = Some(PathBuf::from(value)),
                "--model-dir" => model_dir = Some(PathBuf::from(value)),
                "--output" => output = Some(PathBuf::from(value)),
                "--threads" => threads = value.parse()?,
                "--hardware-label" => hardware_label = Some(value),
                _ => return Err(invalid_input(format!("unknown option {flag}"))),
            }
        }
        if threads <= 0 {
            return Err(invalid_input("--threads must be positive"));
        }
        Ok(Self {
            manifest: manifest.ok_or_else(|| invalid_input("--manifest is required"))?,
            audio_dir: audio_dir.ok_or_else(|| invalid_input("--audio-dir is required"))?,
            model_dir: model_dir.ok_or_else(|| invalid_input("--model-dir is required"))?,
            threads,
            hardware_label: hardware_label
                .ok_or_else(|| invalid_input("--hardware-label is required"))?,
            output,
        })
    }
}

fn invalid_input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn read_manifest(path: &Path, audio_dir: &Path) -> Result<Vec<Clip>, Box<dyn Error>> {
    let contents = fs::read_to_string(path)?;
    let mut lines = contents.lines();
    if lines.next() != Some("id\tspeaker_id\treference\tpcm_sha256") {
        return Err(invalid_input("manifest header is invalid").into());
    }
    let mut clips = Vec::new();
    for (line_index, line) in lines.enumerate() {
        let fields = line.split('\t').collect::<Vec<_>>();
        if fields.len() != 4 {
            return Err(invalid_input(format!(
                "manifest row {} must have four fields",
                line_index + 2
            ))
            .into());
        }
        clips.push(Clip {
            id: fields[0].to_owned(),
            speaker_id: fields[1].parse()?,
            reference: fields[2].to_owned(),
            pcm_sha256: fields[3].to_owned(),
            wav_path: audio_dir.join(format!("{}.wav", fields[0])),
        });
    }
    if clips.len() != 100 {
        return Err(invalid_input(format!(
            "expected 100 manifest clips, found {}",
            clips.len()
        ))
        .into());
    }
    Ok(clips)
}

fn load_clip(clip: &Clip) -> Result<Vec<i16>, Box<dyn Error>> {
    let (samples, digest) = read_wav_pcm(&clip.wav_path)?;
    if digest != clip.pcm_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("PCM hash mismatch for {}", clip.id),
        )
        .into());
    }
    Ok(samples)
}

async fn transcribe(
    transcriber: &ParakeetTranscriber,
    samples: Vec<i16>,
) -> Result<(String, f64), Box<dyn Error>> {
    let format = PcmFormat::new(SAMPLE_RATE_HZ, 1)?;
    let limits = VoiceLimits::new(
        u64::from(SAMPLE_RATE_HZ) * MAX_AUDIO_SECONDS,
        u64::from(SAMPLE_RATE_HZ) * MAX_CHUNK_SECONDS,
        MAX_TRANSCRIPT_BYTES,
    )?;
    let request = TranscriptionRequest::new(
        VoiceSessionId::new(),
        format,
        limits,
        AudioDisclosure::LocalOnly,
        VoiceCancellation::new(),
    );
    let mut session = transcriber.start(request).await?;
    let chunk_count = samples.len().div_ceil(CHUNK_SAMPLES);
    for (index, chunk_samples) in samples.chunks(CHUNK_SAMPLES).enumerate() {
        let chunk = PcmChunk::new(format, chunk_samples.to_vec())?;
        if index + 1 == chunk_count {
            let started = Instant::now();
            session.push(chunk).await?;
            let text = session.finish().await?.as_str().to_owned();
            return Ok((text, elapsed_ms(started.elapsed())));
        }
        session.push(chunk).await?;
    }
    Err(invalid_input("WAV contains no PCM samples").into())
}

fn read_wav_pcm(path: &Path) -> Result<(Vec<i16>, String), Box<dyn Error>> {
    let bytes = fs::read(path)?;
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(invalid_input(format!("{} is not a RIFF/WAVE file", path.display())).into());
    }
    let mut offset = 12usize;
    let mut format = None;
    let mut data = None;
    while offset.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let tag = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into()?) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .ok_or_else(|| invalid_input("WAV chunk size overflow"))?;
        let chunk = bytes
            .get(start..end)
            .ok_or_else(|| invalid_input("truncated WAV chunk"))?;
        if tag == b"fmt " && chunk.len() >= 16 {
            format = Some((
                u16::from_le_bytes(chunk[0..2].try_into()?),
                u16::from_le_bytes(chunk[2..4].try_into()?),
                u32::from_le_bytes(chunk[4..8].try_into()?),
                u16::from_le_bytes(chunk[14..16].try_into()?),
            ));
        } else if tag == b"data" {
            data = Some(chunk);
        }
        offset = end + (size % 2);
    }
    let (encoding, channels, sample_rate, bits_per_sample) =
        format.ok_or_else(|| invalid_input("WAV fmt chunk is missing"))?;
    if (encoding, channels, sample_rate, bits_per_sample) != (1, 1, SAMPLE_RATE_HZ, 16) {
        return Err(invalid_input("WAV must be PCM16 mono at 16 kHz").into());
    }
    let data = data.ok_or_else(|| invalid_input("WAV data chunk is missing"))?;
    if data.is_empty() || !data.len().is_multiple_of(2) {
        return Err(invalid_input("WAV data must contain complete non-empty samples").into());
    }
    let samples = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let digest = format!("{:x}", Sha256::digest(data));
    Ok((samples, digest))
}

fn raw_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn normalized_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for character in text.chars().flat_map(char::to_lowercase) {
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

fn edit_distance(reference: &[String], hypothesis: &[String]) -> usize {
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

fn nearest_rank_percentile(values: &[f64], percentile: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (percentile * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn rate_percent(edits: usize, reference_words: usize) -> f64 {
    if reference_words == 0 {
        0.0
    } else {
        edits as f64 * 100.0 / reference_words as f64
    }
}

fn elapsed_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn result_json(row: &ResultRow) -> Value {
    json!({
        "id": row.id,
        "speaker_id": row.speaker_id,
        "reference": row.reference,
        "hypothesis": row.hypothesis,
        "final_text_latency_ms": row.latency_ms,
        "raw_word_edits": row.raw_edits,
        "raw_reference_words": row.raw_reference_words,
        "normalized_word_edits": row.normalized_edits,
        "normalized_reference_words": row.normalized_reference_words,
    })
}

#[cfg(test)]
mod tests {
    use super::{edit_distance, nearest_rank_percentile, normalized_words};

    #[test]
    fn normalized_wer_strips_punctuation_without_merging_words() {
        assert_eq!(
            normalized_words("Hello, WORLD! don't stop."),
            ["hello", "world", "don", "t", "stop"].map(str::to_owned)
        );
    }

    #[test]
    fn edit_distance_counts_insertions_deletions_and_substitutions() {
        let reference = ["one", "two", "three"].map(str::to_owned);
        let hypothesis = ["one", "new", "three", "four"].map(str::to_owned);
        assert_eq!(edit_distance(&reference, &hypothesis), 2);
    }

    #[test]
    fn nearest_rank_percentile_selects_the_ceil_rank() {
        let values = (1..=100).map(f64::from).collect::<Vec<_>>();
        assert_eq!(nearest_rank_percentile(&values, 0.50), 50.0);
        assert_eq!(nearest_rank_percentile(&values, 0.95), 95.0);
    }
}
