import io
import importlib.util
import json
import pathlib
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import urllib.request


SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "voice-benchmark.py"
SPEC = importlib.util.spec_from_file_location("voice_benchmark", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
voice_benchmark = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(voice_benchmark)


class VoiceBenchmarkSafetyTests(unittest.TestCase):
    def test_manifest_ids_are_safe_and_unique(self):
        rows = voice_benchmark.read_manifest(voice_benchmark.DEFAULT_MANIFEST)
        self.assertEqual(len(rows), 100)
        ids = [row["id"] for row in rows]
        self.assertEqual(len(ids), len(set(ids)))

    def test_only_trusted_https_hosts_and_default_port_are_accepted(self):
        voice_benchmark.validate_huggingface_url(
            "https://datasets-server.huggingface.co/rows?offset=0"
        )
        voice_benchmark.validate_huggingface_url(
            "https://transfer.xethub.hf.co/audio.flac?signature=example"
        )
        for url in (
            "http://datasets-server.huggingface.co/rows",
            "https://huggingface.co.attacker.invalid/file",
            "https://user@huggingface.co/file",
            "https://huggingface.co:8443/file",
        ):
            with self.subTest(url=url), self.assertRaises(ValueError):
                voice_benchmark.validate_huggingface_url(url)

    def test_redirect_handler_rejects_untrusted_destination(self):
        handler = voice_benchmark.TrustedRedirectHandler()
        request = urllib.request.Request("https://datasets-server.huggingface.co/rows")
        with self.assertRaises(ValueError):
            handler.redirect_request(
                request,
                None,
                302,
                "Found",
                {},
                "https://attacker.invalid/audio.flac",
            )

    def test_metadata_body_and_pagination_are_bounded(self):
        with self.assertRaisesRegex(ValueError, "metadata response exceeds"):
            voice_benchmark.read_limited(io.BytesIO(b"x" * 9), 8, "metadata response")

        with (
            patch.object(voice_benchmark, "MAX_METADATA_RESPONSE_BYTES", 8),
            patch.object(
                voice_benchmark,
                "open_huggingface_url",
                side_effect=lambda _url: io.BytesIO(b"x" * 9),
            ),
            self.assertRaisesRegex(ValueError, "metadata response exceeds"),
        ):
            voice_benchmark.get_row_metadata({"wanted": {}})

        payload = json.dumps({
            "rows": [{"row": {"id": "not-wanted"}}],
            "num_rows_total": 1000,
        }).encode()
        with (
            patch.object(voice_benchmark, "MAX_METADATA_PAGES", 2),
            patch.object(
                voice_benchmark,
                "open_huggingface_url",
                side_effect=lambda _url: io.BytesIO(payload),
            ) as open_url,
            self.assertRaisesRegex(ValueError, "2-page limit"),
        ):
            voice_benchmark.get_row_metadata({"wanted": {}})
        self.assertEqual(open_url.call_count, 2)

    def test_compressed_audio_content_length_is_bounded(self):
        response = io.BytesIO(b"")
        response.headers = {"Content-Length": "2"}
        with tempfile.TemporaryDirectory() as temporary:
            target = pathlib.Path(temporary) / "clip.flac"
            with (
                patch.object(voice_benchmark, "MAX_AUDIO_DOWNLOAD_BYTES", 1),
                patch.object(voice_benchmark, "open_huggingface_url", return_value=response),
                self.assertRaisesRegex(ValueError, "32 MiB per-clip limit"),
            ):
                voice_benchmark.download_audio("https://huggingface.co/audio", target)

    def test_existing_wav_size_is_checked_before_reading(self):
        with tempfile.TemporaryDirectory() as temporary:
            wav = pathlib.Path(temporary) / "large.wav"
            wav.write_bytes(b"x" * 9)
            with patch.object(voice_benchmark, "MAX_WAV_BYTES", 8):
                self.assertFalse(voice_benchmark.wav_matches(wav, "0" * 64))

    def test_ffmpeg_conversion_has_timeout_and_pcm_size_ceiling(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = pathlib.Path(temporary) / "source.flac"
            destination = pathlib.Path(temporary) / "audio.pcm"

            with patch.object(
                voice_benchmark.subprocess,
                "run",
                side_effect=subprocess.TimeoutExpired("ffmpeg", 60),
            ) as run:
                with self.assertRaisesRegex(ValueError, "60-second limit"):
                    voice_benchmark.convert_audio("ffmpeg", source, destination)
                self.assertEqual(run.call_args.kwargs["timeout"], 60)

            def write_oversized_output(command, **_kwargs):
                pathlib.Path(command[-1]).write_bytes(b"x" * 5)

            with (
                patch.object(voice_benchmark, "MAX_PCM_BYTES", 4),
                patch.object(voice_benchmark.subprocess, "run", side_effect=write_oversized_output) as run,
                self.assertRaisesRegex(ValueError, "120-second limit"),
            ):
                voice_benchmark.convert_audio("ffmpeg", source, destination)
            command = run.call_args.args[0]
            self.assertEqual(command[command.index("-fs") + 1], "4")


if __name__ == "__main__":
    unittest.main()
