#!/usr/bin/env python3
"""Prepare the pinned LibriSpeech subset or validate it without network access."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import wave

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_MANIFEST = ROOT / "crates/voice/benchmark/librispeech-test-clean-100.tsv"
DATASET = "openslr/librispeech_asr"
REVISION = "71cacbfb7e2354c4226d01e70d77d5fca3d04ba1"
SAMPLE_RATE = 16000
PROVISIONAL_TARGETS = {
    "warm_final_text_p50_ms": 1000,
    "warm_final_text_p95_ms": 2000,
    "normalized_wer_percent": 10.0,
}
REQUEST_TIMEOUT_SECONDS = 30
MAX_AUDIO_DOWNLOAD_BYTES = 32 * 1024 * 1024
MAX_METADATA_RESPONSE_BYTES = 16 * 1024 * 1024
METADATA_PAGE_SIZE = 100
MAX_METADATA_PAGES = 100
MAX_METADATA_ROWS = METADATA_PAGE_SIZE * MAX_METADATA_PAGES
MAX_AUDIO_DURATION_SECONDS = 120
MAX_PCM_BYTES = SAMPLE_RATE * 2 * MAX_AUDIO_DURATION_SECONDS
MAX_WAV_BYTES = MAX_PCM_BYTES + 44
FFMPEG_TIMEOUT_SECONDS = 60
TRUSTED_HOSTS = {
    "datasets-server.huggingface.co",
    "huggingface.co",
    "cas-server.xethub.hf.co",
    "cas-server.xethub-eu.hf.co",
    "transfer.xethub.hf.co",
    "transfer.xethub-eu.hf.co",
    "us.aws.cdn.hf.co",
    "us.gcp.cdn.hf.co",
    "cdn-lfs-us-1.hf.co",
    "cdn-lfs-eu-1.hf.co",
}


def validate_huggingface_url(url: str) -> None:
    parsed = urllib.parse.urlsplit(url)
    try:
        port = parsed.port
    except ValueError as error:
        raise ValueError("Hugging Face URL has an invalid port") from error
    if (
        parsed.scheme != "https"
        or parsed.hostname not in TRUSTED_HOSTS
        or parsed.username is not None
        or parsed.password is not None
        or port not in (None, 443)
    ):
        raise ValueError("refusing URL outside the HTTPS Hugging Face host allowlist")


class TrustedRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        validate_huggingface_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def open_huggingface_url(url: str, *, timeout: int = REQUEST_TIMEOUT_SECONDS):
    validate_huggingface_url(url)
    request = urllib.request.Request(url, headers={"User-Agent": "Hull-voice-benchmark/1.0"})
    opener = urllib.request.build_opener(TrustedRedirectHandler())
    return opener.open(request, timeout=timeout)


def download_audio(url: str, target: pathlib.Path) -> None:
    with open_huggingface_url(url) as response, target.open("wb") as output:
        content_length = response.headers.get("Content-Length")
        if content_length is not None:
            try:
                content_length = int(content_length)
            except ValueError as error:
                raise ValueError("audio response has an invalid Content-Length") from error
            if content_length < 0:
                raise ValueError("audio response has a negative Content-Length")
            if content_length > MAX_AUDIO_DOWNLOAD_BYTES:
                raise ValueError("audio download exceeds the 32 MiB per-clip limit")
        total = 0
        while True:
            chunk = response.read(64 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > MAX_AUDIO_DOWNLOAD_BYTES:
                raise ValueError("audio download exceeds the 32 MiB per-clip limit")
            output.write(chunk)


def read_limited(response, limit: int, description: str) -> bytes:
    chunks = []
    total = 0
    while True:
        chunk = response.read(min(64 * 1024, limit - total + 1))
        if not chunk:
            break
        total += len(chunk)
        if total > limit:
            raise ValueError(f"{description} exceeds the {limit}-byte limit")
        chunks.append(chunk)
    return b"".join(chunks)


def read_manifest(path: pathlib.Path) -> list[dict[str, object]]:
    rows: list[dict[str, object]] = []
    with path.open(encoding="utf-8", newline="") as stream:
        header = stream.readline().rstrip("\n").split("\t")
        if header != ["id", "speaker_id", "reference", "pcm_sha256"]:
            raise ValueError("manifest header must be id, speaker_id, reference, pcm_sha256")
        for number, line in enumerate(stream, 2):
            fields = line.rstrip("\n").split("\t")
            if len(fields) != 4:
                raise ValueError(f"manifest line {number} must have four tab-separated fields")
            utterance_id, speaker, reference, digest = fields
            if (
                not utterance_id
                or re.fullmatch(r"[0-9]+-[0-9]+-[0-9]+", utterance_id) is None
                or not reference
                or not speaker
                or not speaker.isascii()
                or not speaker.isdecimal()
            ):
                raise ValueError(f"manifest line {number} has an empty or invalid field")
            if len(digest) != 64 or any(char not in "0123456789abcdef" for char in digest):
                raise ValueError(f"manifest line {number} has an invalid lowercase SHA-256")
            rows.append({"id": utterance_id, "speaker_id": int(speaker), "reference": reference, "pcm_sha256": digest})
    if len(rows) != 100:
        raise ValueError(f"manifest must contain exactly 100 rows, found {len(rows)}")
    ids = [str(row["id"]) for row in rows]
    if len(set(ids)) != len(ids):
        raise ValueError("manifest contains duplicate utterance IDs")
    return rows


def dry_run(manifest: pathlib.Path) -> None:
    rows = read_manifest(manifest)
    speakers = {int(row["speaker_id"]) for row in rows}
    if len(speakers) < 30:
        raise ValueError(f"expected a speaker-stratified set, found only {len(speakers)} speakers")
    max_words = max(len(str(row["reference"]).split()) for row in rows)
    if max_words > 12:
        raise ValueError(f"manifest has a reference longer than 12 words: {max_words}")
    print(json.dumps({
        "mode": "dry_run",
        "dataset": DATASET,
        "dataset_revision": REVISION,
        "split": "test-clean",
        "utterance_count": len(rows),
        "speaker_count": len(speakers),
        "max_reference_words": max_words,
        "provisional_targets": PROVISIONAL_TARGETS,
        "model_loaded": False,
        "audio_downloaded": False,
    }, indent=2, sort_keys=True))


def get_row_metadata(wanted: dict[str, dict[str, object]]) -> dict[str, dict[str, object]]:
    offset = 0
    found: dict[str, dict[str, object]] = {}
    pages_read = 0
    while len(found) < len(wanted) and pages_read < MAX_METADATA_PAGES:
        query = urllib.parse.urlencode({
            "dataset": DATASET,
            "config": "clean",
            "split": "test",
            "offset": offset,
            "length": 100,
            "revision": REVISION,
        })
        url = f"https://datasets-server.huggingface.co/rows?{query}"
        for attempt in range(4):
            try:
                with open_huggingface_url(url) as response:
                    payload = json.loads(read_limited(
                        response, MAX_METADATA_RESPONSE_BYTES, "metadata response"
                    ))
                break
            except urllib.error.HTTPError as error:
                if error.code < 500 or attempt == 3:
                    raise
                time.sleep(2**attempt)
            except (urllib.error.URLError, TimeoutError):
                if attempt == 3:
                    raise
                time.sleep(2**attempt)
        if not isinstance(payload, dict):
            raise ValueError("metadata response must be a JSON object")
        page = payload.get("rows", [])
        if not isinstance(page, list) or len(page) > METADATA_PAGE_SIZE:
            raise ValueError("metadata response has an invalid or oversized rows page")
        if not page:
            break
        if offset + len(page) > MAX_METADATA_ROWS:
            raise ValueError("metadata pagination exceeds the 10000-row limit")
        for entry in page:
            if not isinstance(entry, dict) or not isinstance(entry.get("row"), dict):
                raise ValueError("metadata response has an invalid row entry")
            row = entry.get("row", {})
            utterance_id = row.get("id")
            if utterance_id in wanted:
                found[utterance_id] = row
        offset += len(page)
        pages_read += 1
        total = payload.get("num_rows_total", 0)
        if not isinstance(total, int) or isinstance(total, bool) or total < 0:
            raise ValueError("metadata response has an invalid total row count")
        if not total or offset >= total:
            break
    if len(found) < len(wanted) and pages_read >= MAX_METADATA_PAGES:
        raise ValueError(f"metadata pagination exceeded the {MAX_METADATA_PAGES}-page limit")
    missing = sorted(set(wanted) - set(found))
    if missing:
        raise ValueError(f"dataset revision did not return manifest IDs: {', '.join(missing[:5])}")
    return found


def prepare(manifest: pathlib.Path, output_dir: pathlib.Path) -> None:
    rows = read_manifest(manifest)
    wanted = {str(row["id"]): row for row in rows}
    metadata = get_row_metadata(wanted)
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise RuntimeError("ffmpeg is required for prepare; dry-run does not need it")
    output_dir.mkdir(parents=True, exist_ok=True)
    for row in rows:
        utterance_id = str(row["id"])
        source = metadata[utterance_id]
        if source.get("speaker_id") != row["speaker_id"] or source.get("text") != row["reference"]:
            raise ValueError(f"pinned metadata changed for {utterance_id}")
        audio = source.get("audio")
        url = audio[0].get("src") if isinstance(audio, list) and audio and isinstance(audio[0], dict) else None
        if not isinstance(url, str) or not url.startswith("https://"):
            raise ValueError(f"no HTTPS audio URL for {utterance_id}")
        target = output_dir / f"{utterance_id}.wav"
        if target.exists():
            if wav_matches(target, str(row["pcm_sha256"])):
                continue
            raise ValueError(f"refusing to overwrite existing mismatched file {target}")
        with tempfile.TemporaryDirectory(prefix="hull-voice-") as temporary:
            temporary_path = pathlib.Path(temporary)
            flac_path = temporary_path / "source.flac"
            pcm_path = temporary_path / "audio.pcm"
            for attempt in range(4):
                try:
                    flac_path.unlink(missing_ok=True)
                    download_audio(url, flac_path)
                    break
                except urllib.error.HTTPError as error:
                    if error.code < 500 or attempt == 3:
                        raise
                    time.sleep(2**attempt)
                except (urllib.error.URLError, TimeoutError):
                    if attempt == 3:
                        raise
                    time.sleep(2**attempt)
            convert_audio(ffmpeg, flac_path, pcm_path)
            with pcm_path.open("rb") as decoded_audio:
                pcm = read_limited(decoded_audio, MAX_PCM_BYTES, "decoded PCM")
            actual_hash = hashlib.sha256(pcm).hexdigest()
            if actual_hash != row["pcm_sha256"]:
                raise ValueError(f"PCM SHA-256 mismatch for {utterance_id}: {actual_hash}")
            staged = temporary_path / "audio.wav"
            with wave.open(str(staged), "wb") as wav:
                wav.setnchannels(1)
                wav.setsampwidth(2)
                wav.setframerate(SAMPLE_RATE)
                wav.writeframes(pcm)
            os.replace(staged, target)
    print(json.dumps({
        "mode": "prepare",
        "utterance_count": len(rows),
        "output_dir": str(output_dir.resolve()),
        "sample_rate_hz": SAMPLE_RATE,
        "channels": 1,
        "sample_format": "signed 16-bit little-endian PCM WAV",
        "pcm_sha256_verified": True,
    }, indent=2, sort_keys=True))


def wav_matches(path: pathlib.Path, expected_hash: str) -> bool:
    try:
        if path.stat().st_size > MAX_WAV_BYTES:
            return False
        with wave.open(str(path), "rb") as wav:
            if (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) != (1, 2, SAMPLE_RATE):
                return False
            if wav.getnframes() * 2 > MAX_PCM_BYTES:
                return False
            pcm = wav.readframes(wav.getnframes())
        return hashlib.sha256(pcm).hexdigest() == expected_hash
    except (OSError, wave.Error):
        return False


def convert_audio(ffmpeg: str, source: pathlib.Path, destination: pathlib.Path) -> None:
    try:
        subprocess.run([
            ffmpeg, "-nostdin", "-v", "error", "-i", str(source),
            "-f", "s16le", "-acodec", "pcm_s16le", "-ac", "1", "-ar", str(SAMPLE_RATE),
            "-fs", str(MAX_PCM_BYTES), str(destination),
        ], check=True, timeout=FFMPEG_TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"ffmpeg conversion exceeded the {FFMPEG_TIMEOUT_SECONDS}-second limit") from error
    if destination.stat().st_size > MAX_PCM_BYTES:
        raise ValueError(f"decoded PCM exceeds the {MAX_AUDIO_DURATION_SECONDS}-second limit")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=pathlib.Path, default=DEFAULT_MANIFEST)
    subparsers = parser.add_subparsers(dest="command", required=True)
    subparsers.add_parser("dry-run", help="validate the pinned list without network or model access")
    prepare_parser = subparsers.add_parser("prepare", help="download and verify only the pinned 100 clips")
    prepare_parser.add_argument("--output-dir", type=pathlib.Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "dry-run":
            dry_run(args.manifest)
        else:
            prepare(args.manifest, args.output_dir)
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"voice benchmark: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
