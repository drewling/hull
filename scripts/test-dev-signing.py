#!/usr/bin/env python3
"""Signing boundary tests. Run with python3 scripts/test-dev-signing.py."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent


class DevelopmentSigning(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="hull signing ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.log = self.root / "signing.log"
        self.env = dict(os.environ)
        self.env.pop("HULL_DEV_SIGN_IDENTITY", None)
        self.env.pop("CI", None)
        self.env.update(PATH=f"{self.root}:/usr/bin:/bin", SIGNING_LOG=str(self.log))
        self.command("security", 'printf \'  1) ABCDEF "Apple Development: Test"\\n\'')
        self.command("codesign", 'printf "%s\\n" "$*" >> "$SIGNING_LOG"\n'
                     'case "$1" in --force) echo "replacing existing signature" >&2 ;; esac')

    def command(self, name, body):
        path = self.root / name
        path.write_text(f"#!/bin/sh\n{body}\n")
        path.chmod(0o755)

    def sign(self, name):
        target = self.root / name
        target.touch()
        return subprocess.run(
            [str(SCRIPTS / "sign-dev"), "auto", str(target)],
            env=self.env, capture_output=True, text=True, check=False,
        )

    def test_only_hull_executables_get_their_stable_identifier(self):
        for name, identifier in [
            ("hull", "com.hull.desktop.dev"),
            ("hull-deadbeef", "com.hull.desktop.dev"),
            ("hull-app", "com.hull.desktop.app"),
            ("hull_app-deadbeef", "com.hull.desktop.app"),
        ]:
            with self.subTest(name=name):
                result = self.sign(name)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stderr, "")
                self.assertIn(f"--sign ABCDEF --identifier {identifier}", self.log.read_text())
                self.log.unlink()
        for name in ["build-script-build", "libhull.dylib", "hull_store-deadbeef", "hull-not-a-hash"]:
            with self.subTest(name=name):
                self.assertEqual(self.sign(name).returncode, 0)
                self.assertFalse(self.log.exists())

    def test_local_build_without_identity_fails_clearly(self):
        self.command("security", "exit 1")
        result = self.sign("hull")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no valid Apple Development identity", result.stderr)
        self.assertFalse(self.log.exists())

    def test_ci_without_identity_keeps_adhoc_fallback(self):
        self.command("security", "exit 1")
        self.env["CI"] = "true"
        self.assertEqual(self.sign("hull").returncode, 0)
        self.assertFalse(self.log.exists())

    def test_signing_failure_is_not_silently_reported_as_success(self):
        self.command("codesign", "echo 'signing failed' >&2; exit 23")
        result = self.sign("hull")
        self.assertEqual(result.returncode, 23)
        self.assertIn("signing failed", result.stderr)

    def test_packaged_app_signing_includes_audio_input_entitlement(self):
        target = self.root / "Hull.app"
        target.mkdir()
        result = subprocess.run(
            [str(SCRIPTS / "sign-dev"), "app", str(target)],
            env=self.env, capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        commands = self.log.read_text().splitlines()
        self.assertEqual(len(commands), 2)
        self.assertIn(
            f"--sign ABCDEF --identifier com.hull.desktop.app --entitlements {SCRIPTS / 'macos' / 'Hull.entitlements'} {target}",
            commands[0],
        )
        self.assertEqual(commands[1], f"--verify --deep --strict {target}")

    def test_packaged_app_requires_a_development_identity(self):
        self.command("security", "exit 1")
        target = self.root / "Hull.app"
        target.mkdir()
        result = subprocess.run(
            [str(SCRIPTS / "sign-dev"), "app", str(target)],
            env=self.env, capture_output=True, text=True, check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no valid Apple Development identity", result.stderr)
        self.assertFalse(self.log.exists())

    def test_cache_discovery_never_signs_existing_outputs(self):
        (self.root / "hull-deadbeef").write_text("previous executable")
        self.command("rustc", 'printf "%s\\n" "$@"; exit "${PROBE_STATUS:-0}"')
        for compiler in [None, str(self.root / "rustc")]:
            env = dict(self.env)
            env.pop("CARGO", None)
            env.pop("RUSTC", None)
            if compiler:
                env["RUSTC"] = compiler
            for query in [["-vV"], ["--version"], ["--print=sysroot"],
                          ["--print", "target-libdir"]]:
                with self.subTest(compiler=compiler, query=query):
                    result = subprocess.run(
                        [str(SCRIPTS / "dev-rustc"), *query],
                        env=env, capture_output=True, text=True, check=False,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.splitlines(), query)
                    self.assertFalse(self.log.exists())
            env["PROBE_STATUS"] = "23"
            result = subprocess.run(
                [str(SCRIPTS / "dev-rustc"), "-vV"],
                env=env, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 23)
        self.assertEqual((self.root / "hull-deadbeef").read_text(), "previous executable")

    def test_failed_compilation_never_signs_an_existing_output(self):
        target = self.root / "hull"
        target.write_text("previous executable")
        result = subprocess.run(
            [str(SCRIPTS / "dev-rustc"), "/usr/bin/false", "--crate-name", "hull",
             "--out-dir", str(self.root), "--emit=dep-info,link"],
            env=self.env, capture_output=True, check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.log.exists())
        self.assertEqual(target.read_text(), "previous executable")

    def test_only_app_links_sign_and_test_harnesses_do_not(self):
        (self.root / "hull-deadbeef").touch()
        self.command("rustc", 'exit "${COMPILE_STATUS:-0}"')
        self.command("uname", "printf 'Darwin\\n'")
        test_args = [str(SCRIPTS / "dev-rustc"), str(self.root / "rustc"),
                     "--crate-name", "hull", "--test", "--out-dir", str(self.root),
                     "-C", "extra-filename=-deadbeef", "--emit=dep-info,link"]
        result = subprocess.run(test_args, env=self.env, check=False)
        self.assertEqual(result.returncode, 0)
        self.assertFalse(self.log.exists())

        for compiler in [["/usr/bin/true"], []]:
            with self.subTest(compiler=compiler):
                env = dict(self.env)
                env.pop("RUSTC", None)
                args = [str(SCRIPTS / "dev-rustc"), *compiler, "--crate-name", "hull",
                        "--out-dir", str(self.root), "-C", "extra-filename=-deadbeef"]
                result = subprocess.run(args + ["--emit=dep-info,link"], env=env, check=False)
                self.assertEqual(result.returncode, 0)
                self.assertIn("hull-deadbeef", self.log.read_text())
                self.log.unlink()
                result = subprocess.run(args + ["--emit=dep-info,metadata"], env=env, check=False)
                self.assertEqual(result.returncode, 0)
                self.assertFalse(self.log.exists())
                if not compiler:
                    env["COMPILE_STATUS"] = "23"
                    result = subprocess.run(args + ["--emit=dep-info,link"], env=env, check=False)
                    self.assertEqual(result.returncode, 23)
                    self.assertFalse(self.log.exists())

    def test_capture_rejects_unsigned_ad_hoc_and_wrong_identifier_before_launch(self):
        binary = self.root / "hull-app"
        binary.write_text(
            "#!/bin/sh\nprintf '%s' \"$HULL_DISABLE_OPENAI_SIWC_KEYCHAIN\" "
            "> \"$CAPTURE_MARKER\"\n"
        )
        binary.chmod(0o755)
        scenario = self.root / "empty.scn"
        scenario.write_text("")
        marker = self.root / "launched"
        self.command(
            "codesign",
            r'''case "$1" in
  --verify) [ "$SIGNATURE_MODE" != invalid ] ;;
  -dv)
    case "$SIGNATURE_MODE" in
      adhoc) echo 'Identifier=com.hull.desktop.app' >&2; echo 'Signature=adhoc' >&2 ;;
      suffix) echo 'Identifier=com.hull.desktop.app.other' >&2; echo 'Authority=Apple Development: Test' >&2 ;;
      wrong) echo 'Identifier=com.hull.desktop.dev' >&2; echo 'Authority=Apple Development: Test' >&2 ;;
      valid) echo 'Identifier=com.hull.desktop.app' >&2; echo 'Authority=Apple Development: Test' >&2 ;;
    esac
    ;;
esac''',
        )

        capture = SCRIPTS / "ui-capture" / "capture.sh"
        for mode in ("invalid", "adhoc", "wrong", "suffix"):
            with self.subTest(signature_mode=mode):
                marker.unlink(missing_ok=True)
                env = dict(self.env)
                env.update(
                    CAPTURE_MARKER=str(marker),
                    HULL_APP_BIN=str(binary),
                    HULL_CAPTURE_OFFSCREEN="1",
                    HULL_CAPTURE_TIMEOUT="1",
                    HULL_CAPTURE_TOOLS=str(self.root / "tools"),
                    SIGNATURE_MODE=mode,
                )
                output = self.root / f"capture-{mode}"
                result = subprocess.run(
                    [str(capture), str(output), "light", "800x600", str(scenario)],
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(result.returncode, 7, result.stderr)
                self.assertIn("refusing to launch", result.stderr)
                self.assertFalse(marker.exists())

        env = dict(self.env)
        env.update(
            CAPTURE_MARKER=str(marker),
            HULL_APP_BIN=str(binary),
            HULL_CAPTURE_TOOLS=str(self.root / "tools"),
            SIGNATURE_MODE="invalid",
        )
        env.pop("HULL_CAPTURE_OFFSCREEN", None)
        result = subprocess.run(
            [str(capture), str(self.root / "capture-window-mode"), "light", "800x600", str(scenario)],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertIn("refusing to launch", result.stderr)
        self.assertFalse(marker.exists())

        marker.unlink(missing_ok=True)
        env = dict(self.env)
        env.update(
            CAPTURE_MARKER=str(marker),
            HULL_APP_BIN=str(binary),
            HULL_CAPTURE_OFFSCREEN="1",
            HULL_CAPTURE_TIMEOUT="1",
            HULL_CAPTURE_TOOLS=str(self.root / "tools"),
            SIGNATURE_MODE="valid",
        )
        result = subprocess.run(
            [str(capture), str(self.root / "capture-valid"), "light", "800x600", str(scenario)],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(marker.read_text(), "1")

        marker.unlink()
        result = subprocess.run(
            [
                str(capture),
                str(self.root / "capture-override"),
                "light",
                "800x600",
                str(scenario),
                "HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=0",
            ],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("is fixed for capture runs", result.stderr)
        self.assertFalse(marker.exists())

if __name__ == "__main__":
    unittest.main()
