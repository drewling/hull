from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path


WORKSPACE = Path(__file__).resolve().parents[2]
CAPTURE = WORKSPACE / "scripts" / "ui-capture" / "capture.sh"
SCENARIO = WORKSPACE / "scripts" / "ui-capture" / "workbench.scn"


class UiCaptureTests(unittest.TestCase):
    def test_shared_dev_binary_requires_offscreen_mode_before_helpers(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            home = Path(temporary)
            output = home / "capture-output"
            env = os.environ.copy()
            env["HOME"] = str(home)
            env["HULL_APP_BIN"] = str(home / ".hull-target-dev" / "release" / "hull-app")
            env.pop("HULL_CAPTURE_OFFSCREEN", None)
            env.pop("HULL_CAPTURE_TOOLS", None)

            result = subprocess.run(
                [
                    "bash",
                    str(CAPTURE),
                    str(output),
                    "light",
                    "760x480",
                    str(SCENARIO),
                    "--",
                    "--data-dir",
                    str(home),
                ],
                check=False,
                capture_output=True,
                text=True,
                env=env,
            )

            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn("HULL_CAPTURE_OFFSCREEN=1 is required", result.stderr)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
