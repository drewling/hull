import importlib.util
import pathlib
import unittest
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


if __name__ == "__main__":
    unittest.main()
