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

    def test_machine_without_identity_does_not_attempt_signing(self):
        self.command("security", "exit 1")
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

    @unittest.skipUnless(os.uname().sysname == "Darwin", "macOS signing hook")
    def test_only_a_link_invocation_signs_the_compiler_output(self):
        (self.root / "hull-deadbeef").touch()
        self.command("rustc", 'exit "${COMPILE_STATUS:-0}"')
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


if __name__ == "__main__":
    unittest.main()
