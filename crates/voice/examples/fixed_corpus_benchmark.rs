use std::{
    env,
    error::Error,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use hull_core::{
    AudioDisclosure, PcmChunk, PcmFormat, Transcriber, TranscriptionRequest, VoiceCancellation,
    VoiceLimits, VoiceSessionId,
};
use hull_voice::{ParakeetModelFiles, ParakeetTranscriber, benchmark};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SAMPLE_RATE_HZ: u32 = 16_000;
const CHUNK_SAMPLES: usize = 1_600;
const MAX_AUDIO_SECONDS: u64 = 30;
const MAX_AUDIO_PCM_BYTES: u64 = SAMPLE_RATE_HZ as u64 * 2 * MAX_AUDIO_SECONDS;
const MAX_WAV_FILE_BYTES: u64 = MAX_AUDIO_PCM_BYTES + 1_024;
const MAX_CHUNK_SECONDS: u64 = 2;
const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024;
const SHERPA_ONNX_VERSION: &str = "2.0.0";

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
    let clips = benchmark::read_manifest(&options.manifest)?
        .into_iter()
        .map(|row| {
            let wav_path = options.audio_dir.join(format!("{}.wav", row.id));
            Clip {
                id: row.id,
                speaker_id: row.speaker_id,
                reference: row.reference,
                pcm_sha256: row.pcm_sha256,
                wav_path,
            }
        })
        .collect::<Vec<_>>();
    let provenance = json!({
        "runtime_checkout": runtime_checkout_provenance()?,
        "manifest_sha256": sha256_file(&options.manifest)?,
        "model_files_sha256": model_file_hashes(&options.model_dir)?,
        "sherpa_onnx_version": SHERPA_ONNX_VERSION,
    });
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
    report_json(options, model_load_ms, &results, &provenance)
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
        let (hypothesis, latency_ms) = transcribe(transcriber, samples).await?;
        let raw_reference = raw_words(&clip.reference);
        let raw_hypothesis = raw_words(&hypothesis);
        let normalized_reference = benchmark::normalized_words(&clip.reference);
        let normalized_hypothesis = benchmark::normalized_words(&hypothesis);
        results.push(ResultRow {
            id: clip.id,
            speaker_id: clip.speaker_id,
            reference: clip.reference,
            hypothesis,
            latency_ms,
            raw_edits: benchmark::edit_distance(&raw_reference, &raw_hypothesis),
            raw_reference_words: raw_reference.len(),
            normalized_edits: benchmark::edit_distance(
                &normalized_reference,
                &normalized_hypothesis,
            ),
            normalized_reference_words: normalized_reference.len(),
        });
    }
    Ok(results)
}

fn report_json(
    options: &Options,
    model_load_ms: f64,
    results: &[ResultRow],
    provenance: &Value,
) -> Result<Value, Box<dyn Error>> {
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
    let p50 = benchmark::nearest_rank_percentile(&latencies, 50, 100)
        .ok_or_else(|| invalid_input("could not calculate p50 latency"))?;
    let p95 = benchmark::nearest_rank_percentile(&latencies, 95, 100)
        .ok_or_else(|| invalid_input("could not calculate p95 latency"))?;
    let normalized_wer = benchmark::rate_percent(normalized_edits, normalized_reference_words)
        .ok_or_else(|| invalid_input("normalized WER counts are too large"))?;
    let raw_wer = benchmark::rate_percent(raw_edits, raw_reference_words)
        .ok_or_else(|| invalid_input("raw WER counts are too large"))?;
    let provisional_targets_met = p50 <= 1000.0 && p95 <= 2000.0;
    Ok(json!({
        "schema_version": 2,
        "provenance": provenance,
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
                "latency_sample_count": results.len(),
                "runs_per_clip": 1,
                "percentile_note": "p95 uses one measured run for each of the 100 clips; the separate warm-up run is excluded",
                "provisional_targets_ms": {"p50": 1000, "p95": 2000},
                "provisional_targets_met": provisional_targets_met,
            },
            "endpoint": "final input PCM frame; VAD endpoint not used",
        },
        "wer": {
            "raw": {"edit_count": raw_edits, "reference_word_count": raw_reference_words, "percent": raw_wer},
            "normalized": {
                "normalization": "lowercase; remove ASCII and curly apostrophes without adding boundaries; other punctuation and whitespace delimit words",
                "edit_count": normalized_edits,
                "reference_word_count": normalized_reference_words,
                "percent": normalized_wer,
                "provisional_target_percent": 10.0,
                "provisional_target_met": normalized_wer <= 10.0,
            },
        },
        "utterances": results.iter().map(result_json).collect::<Vec<_>>(),
    }))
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
                _ => return Err(invalid_input(format!("unknown option {flag}")).into()),
            }
        }
        if threads <= 0 {
            return Err(invalid_input("--threads must be positive").into());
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
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_WAV_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_WAV_FILE_BYTES {
        return Err(invalid_input("WAV exceeds the 30-second input limit").into());
    }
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
    if data.len() as u64 > MAX_AUDIO_PCM_BYTES {
        return Err(invalid_input("WAV PCM exceeds the 30-second input limit").into());
    }
    let samples = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect();
    let digest = hex_encode(&Sha256::digest(data));
    Ok((samples, digest))
}

fn raw_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn elapsed_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(*byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(*byte & 0x0f)]));
    }
    encoded
}

fn model_file_hashes(model_dir: &Path) -> Result<Value, Box<dyn Error>> {
    let mut hashes = serde_json::Map::new();
    for name in [
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "joiner.int8.onnx",
        "tokens.txt",
    ] {
        hashes.insert(
            name.to_owned(),
            Value::String(sha256_file(&model_dir.join(name))?),
        );
    }
    Ok(Value::Object(hashes))
}

fn runtime_checkout_provenance() -> Result<Value, Box<dyn Error>> {
    let revision = git_output(&["rev-parse", "HEAD"])?;
    if revision.is_empty() {
        return Err(invalid_input("runtime checkout revision is empty").into());
    }
    let status = git_output(&["status", "--porcelain", "--untracked-files=normal"])?;
    Ok(json!({
        "scope": "runtime checkout metadata only; does not identify the source used to build a prebuilt binary",
        "git_revision": revision,
        "working_tree_dirty": !status.trim().is_empty(),
    }))
}

fn git_output(arguments: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()?;
    if !output.status.success() {
        return Err(invalid_input("could not determine runtime checkout metadata").into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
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
    use super::*;

    #[test]
    fn oversized_wav_is_rejected_before_parsing() -> Result<(), Box<dyn Error>> {
        let path = env::temp_dir().join(format!(
            "hull-voice-benchmark-oversized-{}.wav",
            std::process::id()
        ));
        let file = fs::File::create(&path)?;
        file.set_len(MAX_WAV_FILE_BYTES + 1)?;
        drop(file);

        let result = read_wav_pcm(&path);
        fs::remove_file(&path)?;
        let error = result
            .err()
            .ok_or_else(|| invalid_input("oversized WAV was accepted"))?;
        assert!(
            error
                .to_string()
                .contains("WAV exceeds the 30-second input limit")
        );
        Ok(())
    }
}
