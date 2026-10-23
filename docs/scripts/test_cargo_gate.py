from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("cargo-gate")


class CargoGateTests(unittest.TestCase):
    def test_child_commands_are_serialized_by_kernel_lock(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lock_path = root / "cargo.lock"
            log_path = root / "order.log"
            first_started = root / "first.started"
            env = os.environ | {"HULL_CARGO_LOCK_PATH": str(lock_path)}
            child = (
                "import pathlib,sys,time; "
                "label,log,marker=sys.argv[1:]; "
                "open(log,'a').write(label+'-start\\n'); "
                "pathlib.Path(marker).touch() if marker else None; "
                "time.sleep(.2); "
                "open(log,'a').write(label+'-end\\n')"
            )
            first = subprocess.Popen(
                [sys.executable, str(SCRIPT), sys.executable, "-c", child,
                 "first", str(log_path), str(first_started)],
                env=env,
            )
            deadline = time.monotonic() + 3
            while not first_started.exists() and time.monotonic() < deadline:
                time.sleep(.01)
            self.assertTrue(first_started.exists(), "first command did not start")

            second = subprocess.run(
                [sys.executable, str(SCRIPT), sys.executable, "-c", child,
                 "second", str(log_path), ""],
                env=env,
                check=False,
                timeout=5,
            )
            self.assertEqual(first.wait(timeout=5), 0)
            self.assertEqual(second.returncode, 0)
            self.assertEqual(
                log_path.read_text(encoding="utf-8").splitlines(),
                ["first-start", "first-end", "second-start", "second-end"],
            )
            self.assertTrue(lock_path.is_file(), "lock inode must remain stable")

    def test_child_exit_status_is_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run(
                [sys.executable, str(SCRIPT), sys.executable, "-c", "raise SystemExit(23)"],
                env=os.environ | {"HULL_CARGO_LOCK_PATH": str(Path(directory) / "cargo.lock")},
                check=False,
                timeout=5,
            )
        self.assertEqual(result.returncode, 23)

    def test_missing_command_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run(
                [sys.executable, str(SCRIPT), str(Path(directory) / "missing-command")],
                env=os.environ | {"HULL_CARGO_LOCK_PATH": str(Path(directory) / "cargo.lock")},
                check=False,
                capture_output=True,
                text=True,
                timeout=5,
            )
        self.assertEqual(result.returncode, 127)
        self.assertIn("command not found", result.stderr)

    def test_legacy_directory_lock_is_not_removed_or_treated_as_a_flock(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            legacy_lock = Path(directory) / "cargo.lock"
            legacy_lock.mkdir()
            result = subprocess.run(
                [sys.executable, str(SCRIPT), sys.executable, "-c", "pass"],
                env=os.environ | {"HULL_CARGO_LOCK_PATH": str(legacy_lock)},
                check=False,
                capture_output=True,
                text=True,
                timeout=5,
            )
            self.assertEqual(result.returncode, 2)
            self.assertIn("legacy directory lock", result.stderr)
            self.assertTrue(legacy_lock.is_dir())


if __name__ == "__main__":
    unittest.main()
