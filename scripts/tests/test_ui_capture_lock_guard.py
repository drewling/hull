from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path


CAPTURE = Path(__file__).resolve().parents[1] / "ui-capture" / "capture.sh"
SCENARIO = Path(__file__).resolve().parents[1] / "ui-capture" / "retry-runtime-error.scn"
OBSERVED_FRONT_ASN = "ASN:0x0-0x52052:"
OBSERVED_INFO = (
    '"Universal Control" ASN:0x0-0x52052: (in front) \n'
    "    bundleID=[ NULL ] \n"
    "    bundle path=[ NULL ] \n"
    "    executable path=[ NULL ] \n"
    " !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none \n"
)


def _info_block(name: str, asn: str = "ASN:0x0-0x1234:") -> str:
    return (
        f'"{name}" {asn} (in front) \n'
        "    bundleID=[ NULL ] \n"
        "    bundle path=[ NULL ] \n"
        "    executable path=[ NULL ] \n"
        " !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none \n"
    )


DEFAULT_INFO = _info_block("Finder")


class CaptureLockGuardTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hull-lock-guard-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.home = self.root / "home"
        self.scratch = self.home / ".jcode" / "scratch"
        self.scratch.mkdir(parents=True)
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.commands = self.root / "commands"
        self.commands.mkdir()
        self._write_tool_commands()
        self._write_mock_commands()

    def _write_tool_commands(self) -> None:
        names = ("keys", "wid", "park", "preflight")
        future_mtime = max(os.stat(CAPTURE.parent / f"{name}.swift").st_mtime for name in names) + 10
        for name in names:
            tool = self.tools / name
            tool.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            tool.chmod(0o755)
            os.utime(tool, (future_mtime, future_mtime))

    def _write_mock_commands(self) -> None:
        scripts = {
            "lsappinfo": """#!/bin/sh
case "$1" in
  front) status=${LSAPPINFO_FRONT_STATUS:-0}; output=${LSAPPINFO_FRONT_OUTPUT-ASN:0x0-0x1234:} ;;
  info) status=${LSAPPINFO_INFO_STATUS:-0}; output=${LSAPPINFO_INFO_OUTPUT-'"Finder" ASN:0x0-0x1234: (in front)'} ;;
  *) exit 99 ;;
esac
[ "$status" -eq 0 ] || exit "$status"
printf '%s\\n' "$output"
""",
            "shasum": """#!/bin/sh
printf '%s  %s\\n' '0000000000000000000000000000000000000000000000000000000000000000' "$2"
""",
            "codesign": "#!/bin/sh\nexit 0\n",
            "env": """#!/bin/sh
printf '%s\\n' "$*" > "$CAPTURE_LAUNCH_MARKER"
exit 0
""",
            "seq": "#!/bin/sh\nprintf '1\\n'\n",
        }
        for name, content in scripts.items():
            command = self.commands / name
            command.write_text(content, encoding="utf-8")
            command.chmod(0o755)

    def _run_capture(
        self,
        name: str,
        *,
        front_status: int = 0,
        front_output: str = "ASN:0x0-0x1234:",
        info_status: int = 0,
        info_output: str = DEFAULT_INFO,
    ) -> tuple[subprocess.CompletedProcess[str], Path]:
        run = self.scratch / name
        run.mkdir()
        fault = run / "runtime-error"
        fault.write_text("fault fixture", encoding="utf-8")
        app = run / "hull-app"
        app.write_text("fake signed proof binary", encoding="utf-8")
        output = run / "output"
        launch_marker = run / "launch-marker"
        environment = os.environ.copy()
        environment.update(
            {
                "HOME": str(self.home),
                "PATH": f"{self.commands}:/usr/bin:/bin",
                "HULL_CAPTURE_TOOLS": str(self.tools),
                "HULL_CAPTURE_ACTIVATE_PID": "1",
                "HULL_CAPTURE_EXPECTED_SHA256": "0" * 64,
                "HULL_CAPTURE_ORIGIN": "0,0",
                "HULL_APP_BIN": str(app),
                "LSAPPINFO_FRONT_STATUS": str(front_status),
                "LSAPPINFO_FRONT_OUTPUT": front_output,
                "LSAPPINFO_INFO_STATUS": str(info_status),
                "LSAPPINFO_INFO_OUTPUT": info_output,
                "CAPTURE_LAUNCH_MARKER": str(launch_marker),
            }
        )
        result = subprocess.run(
            [
                str(CAPTURE),
                str(output),
                "light",
                "1152x768",
                str(SCENARIO),
                "--",
                "--data-dir",
                str(fault),
            ],
            check=False,
            capture_output=True,
            text=True,
            env=environment,
        )
        return result, launch_marker

    def test_probe_failures_and_unknown_states_stop_before_launch(self) -> None:
        cases = (
            ("front-command-failed", 23, "ASN:0x0-0x1234:", 0, DEFAULT_INFO),
            ("front-empty", 0, "", 0, DEFAULT_INFO),
            (
                "front-multiline",
                0,
                "ASN:0x0-0x1234:\nASN:0x0-0x5678:",
                0,
                DEFAULT_INFO,
            ),
            ("front-malformed", 0, "not-an-asn", 0, DEFAULT_INFO),
            ("front-short-token", 0, "0x1234", 0, DEFAULT_INFO),
            ("info-command-failed", 0, "ASN:0x0-0x1234:", 23, DEFAULT_INFO),
            ("info-empty", 0, "ASN:0x0-0x1234:", 0, ""),
            ("info-malformed", 0, "ASN:0x0-0x1234:", 0, "front application unavailable"),
            ("info-unclosed-name", 0, "ASN:0x0-0x1234:", 0, '"Finder ASN:0x0-0x1234: (in front)'),
            ("info-empty-name", 0, "ASN:0x0-0x1234:", 0, _info_block("")),
            (
                "info-asn-mismatch",
                0,
                "ASN:0x0-0x1234:",
                0,
                _info_block("Finder", "ASN:0x0-0x5678:"),
            ),
            (
                "info-not-front",
                0,
                "ASN:0x0-0x1234:",
                0,
                '"Finder" ASN:0x0-0x1234: (not in front)\n    bundleID=[ NULL ]',
            ),
            (
                "info-ambiguous-header",
                0,
                "ASN:0x0-0x1234:",
                0,
                _info_block("Finder") + _info_block("Safari"),
            ),
            ("loginwindow", 0, "ASN:0x0-0x1234:", 0, _info_block("loginwindow")),
            ("screen-saver", 0, "ASN:0x0-0x1234:", 0, _info_block("ScreenSaverEngine")),
            ("security-agent", 0, "ASN:0x0-0x1234:", 0, _info_block("SecurityAgent")),
            ("lock-screen", 0, "ASN:0x0-0x1234:", 0, _info_block("Lock Screen")),
        )
        locked_names = {"loginwindow", "screen-saver", "security-agent", "lock-screen"}
        for name, front_status, front_output, info_status, info_output in cases:
            with self.subTest(name=name):
                result, launch_marker = self._run_capture(
                    name,
                    front_status=front_status,
                    front_output=front_output,
                    info_status=info_status,
                    info_output=info_output,
                )
                self.assertEqual(result.returncode, 3, result.stderr)
                self.assertFalse(launch_marker.exists(), result.stdout + result.stderr)
                self.assertFalse((self.scratch / name / "output").exists())
                if name in locked_names:
                    self.assertIn("screen is locked or at the login screen", result.stderr)

    def test_observed_lsappinfo_header_matches_front_asn(self) -> None:
        result, launch_marker = self._run_capture(
            "observed-lsappinfo-block",
            front_output=OBSERVED_FRONT_ASN,
            info_output=OBSERVED_INFO,
        )
        self.assertEqual(result.returncode, 4, result.stderr)
        self.assertTrue(launch_marker.exists())

    def test_valid_unlocked_name_reaches_only_the_mock_launch_command(self) -> None:
        result, launch_marker = self._run_capture("unlocked-control")
        self.assertEqual(result.returncode, 4, result.stderr)
        self.assertTrue(launch_marker.exists())
        self.assertTrue((self.scratch / "unlocked-control" / "output").is_dir())
        self.assertIn("no window for pid", result.stderr)


if __name__ == "__main__":
    unittest.main()
