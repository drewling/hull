from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path


WORKSPACE = Path(__file__).resolve().parents[2]


class ClippyWorkspaceRustcTests(unittest.TestCase):
    def test_uses_clippy_driver_next_to_rustc(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            toolchain = root / "toolchain"
            toolchain.mkdir()
            rustc = toolchain / "rustc"
            rustc.touch()
            driver = toolchain / "clippy-driver"
            output = root / "driver-args.txt"
            driver.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_CLIPPY_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            driver.chmod(0o755)
            env = os.environ.copy()
            env["HULL_CLIPPY_TEST_OUTPUT"] = str(output)

            completed = subprocess.run(
                [
                    str(WORKSPACE / "scripts" / "clippy-workspace-rustc"),
                    str(rustc),
                    "--crate-name",
                    "probe",
                ],
                check=False,
                capture_output=True,
                text=True,
                env=env,
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                [str(rustc), "--crate-name", "probe"],
            )


if __name__ == "__main__":
    unittest.main()
