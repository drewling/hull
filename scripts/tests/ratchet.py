import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / "scripts/ratchet/check.py"


class RatchetTests(unittest.TestCase):
    def compare(self, baseline: str, observed: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "baseline.txt"
            path.write_text(baseline)
            return subprocess.run(
                [sys.executable, str(CHECKER), "--baseline", str(path)],
                input=observed,
                text=True,
                capture_output=True,
                check=False,
            )

    def test_ratchet_allows_decreases_and_rejects_quality_growth(self) -> None:
        baseline = (
            "app_env_read 48\nclippy:too_many_lines 4\n"
            "file:crates/app/src/large.rs 650\n"
        )
        self.assertEqual(
            self.compare(baseline, "app_env_read 47\nclippy:too_many_lines 3\n").returncode,
            0,
        )
        self.assertEqual(
            self.compare(baseline, "app_env_read 48\nclippy:too_many_lines 4\n").returncode,
            0,
        )
        self.assertNotEqual(
            self.compare(baseline, "clippy:too_many_lines 4\n").returncode,
            0,
        )
        self.assertNotEqual(
            self.compare(baseline, "app_env_read 49\nclippy:too_many_lines 4\n").returncode,
            0,
        )
        self.assertNotEqual(
            self.compare(baseline, "app_env_read 48\nclippy:too_many_lines 5\n").returncode,
            0,
        )
        self.assertNotEqual(
            self.compare(
                baseline,
                "app_env_read 48\nclippy:too_many_lines 4\nfile:crates/app/src/large.rs 651\n",
            ).returncode,
            0,
        )
        self.assertNotEqual(
            self.compare(
                baseline,
                "app_env_read 48\nclippy:too_many_lines 4\nfile:crates/app/src/new.rs 601\n",
            ).returncode,
            0,
        )


if __name__ == "__main__":
    unittest.main()
