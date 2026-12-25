#!/usr/bin/env python3
"""Exercise signing coordination without touching real identities or Keychain items."""
import hashlib
import os
import pwd
import signal
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
TEST_PROCESS_TIMEOUT_SECONDS = 30


class DevSigning(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="hull-sign-test-")
        self.addCleanup(self.directory.cleanup)
        root = Path(self.directory.name).resolve()
        scripts = root / "scripts"
        tools = root / "tools"
        deps = root / "debug" / "deps"
        scratch_home = root / "home"
        scratch_tmp = root / "tmp"
        for path in (scripts, tools, deps, scratch_home, scratch_tmp):
            path.mkdir(parents=True)
        self.runner = scripts / "sign-dev-run"
        shutil.copy2(ROOT / "scripts/sign-dev-run", self.runner)
        self.binary = deps / "integration-test"
        self.child = root / "debug" / "hull"
        self.scratch_home = str(scratch_home)
        self.scratch_tmp = str(scratch_tmp)
        self.helper_env_log = root / "helper-env.log"
        self.app_env_log = root / "app-env.log"
        for path in (self.binary, self.child):
            path.write_text("#!/bin/sh\nprintf '%s|%s\\n' \"$HOME\" \"$TMPDIR\" > \"$FAKE_APP_ENV_LOG\"\n")
            path.chmod(0o755)
        certificate = b"synthetic development certificate"
        fingerprint = hashlib.sha1(certificate).hexdigest().upper()
        self.env = os.environ.copy()
        self.env.update({
            "PATH": str(tools) + os.pathsep + self.env["PATH"],
            "HULL_DEV_SIGN_IDENTITY": fingerprint,
            "FAKE_FINGERPRINT": fingerprint,
            "FAKE_CERTIFICATE": certificate.decode(),
            "FAKE_SIGN_LOG": str(root / "sign.log"),
            "FAKE_HELPER_ENV_LOG": str(self.helper_env_log),
            "FAKE_APP_ENV_LOG": str(self.app_env_log),
            "HOME": self.scratch_home,
            "TMPDIR": self.scratch_tmp,
        })
        self.tool(tools / "security", '''#!/usr/bin/env python3
import os
with open(os.environ['FAKE_HELPER_ENV_LOG'], 'a') as log:
    log.write('security|' + os.environ['HOME'] + '|' + os.environ['TMPDIR'] + '\\n')
print('  1) ' + os.environ['FAKE_FINGERPRINT'] + ' "Developer ID Application: Synthetic (TESTTEAM01)"')
''')
        self.tool(tools / "codesign", '''#!/usr/bin/env python3
import json, os, pathlib, sys
with open(os.environ['FAKE_HELPER_ENV_LOG'], 'a') as log:
    log.write('codesign|' + os.environ['HOME'] + '|' + os.environ['TMPDIR'] + '\\n')
path = pathlib.Path(sys.argv[-1])
signed = pathlib.Path(str(path) + '.signed').exists()
if '--force' in sys.argv:
    pathlib.Path(os.environ['FAKE_BUNDLE_LOG']).write_text(json.dumps(sys.argv[1:]))
elif '--extract-certificates=' in ' '.join(sys.argv):
    if not signed: sys.exit(1)
    prefix = next(x.split('=', 1)[1] for x in sys.argv if x.startswith('--extract-certificates='))
    pathlib.Path(prefix + '0').write_bytes(os.environ['FAKE_CERTIFICATE'].encode())
elif '-dv' in sys.argv:
    print('Identifier=com.hull.desktop.app', file=sys.stderr)
elif '--verify' in sys.argv:
    import time
    marker = os.environ.get('FAKE_VERIFY_MARKER')
    if marker: pathlib.Path(marker).touch()
    ready = os.environ.get('FAKE_VERIFY_READY')
    release = os.environ.get('FAKE_VERIFY_RELEASE')
    if ready and release and not pathlib.Path(ready).exists():
        pathlib.Path(ready).touch()
        while not pathlib.Path(release).exists(): time.sleep(0.01)
    sys.exit(0 if signed and not pathlib.Path(str(path) + '.tampered').exists() else 1)
''')
        self.tool(tools / "lsof", '''#!/usr/bin/env python3
import os, sys
if os.environ.get('FAKE_LSOF_ERROR'):
    print('lsof failed', file=sys.stderr)
    sys.exit(2)
mode = os.environ.get('FAKE_OPEN_MODE') if os.environ.get('FAKE_IN_USE') == sys.argv[-1] else None
if mode:
    print('p123')
    print('ftxt' if mode == 'execute' else 'f3')
    print('a' + (' ' if mode == 'execute' else mode))
    sys.exit(0)
sys.exit(1)
''')
        self.tool(scripts / "sign-dev", '''#!/usr/bin/env python3
import os, pathlib, sys, time
time.sleep(0.05)
with open(os.environ['FAKE_HELPER_ENV_LOG'], 'a') as log: log.write('sign-dev|' + os.environ['HOME'] + '|' + os.environ['TMPDIR'] + '\\n')
path = pathlib.Path(sys.argv[1])
with open(os.environ['FAKE_SIGN_LOG'], 'a') as log: log.write(str(path) + '\\n')
pathlib.Path(str(path) + '.signed').touch()
pathlib.Path(str(path) + '.tampered').unlink(missing_ok=True)
''')
        self.log = root / "sign.log"
        self.root = root

    @staticmethod
    def terminate_process_group(process):
        if process.poll() is not None and process.returncode == 0:
            return
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            return
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        if process.poll() is None:
            process.wait()

    @staticmethod
    def tool(path, content):
        path.write_text(content)
        path.chmod(0o755)

    def test_parallel_tests_sign_harness_and_direct_cli_once(self):
        processes = []
        for _ in range(2):
            process = subprocess.Popen(
                [self.runner, self.binary], env=self.env, start_new_session=True,
            )
            processes.append(process)
            self.addCleanup(self.terminate_process_group, process)
        deadline = time.monotonic() + TEST_PROCESS_TIMEOUT_SECONDS
        return_codes = [
            process.wait(timeout=max(0, deadline - time.monotonic()))
            for process in processes
        ]
        self.assertEqual(return_codes, [0, 0])
        self.assertCountEqual(self.log.read_text().splitlines(), [str(self.binary), str(self.child)])

    def test_suite_stops_before_running_tests_when_cli_signing_fails(self):
        suite = self.runner.with_name("test")
        shutil.copy2(ROOT / "scripts/test", suite)
        cargo_log = self.root / "cargo.log"
        self.tool(self.root / "tools" / "cargo", '#!/bin/sh\necho "$*" >> "$FAKE_CARGO_LOG"\n')
        result = subprocess.run([suite], env=dict(
            self.env, GITHUB_ACTIONS="true", CARGO_TARGET_DIR=str(self.root),
            FAKE_CARGO_LOG=str(cargo_log), FAKE_LSOF_ERROR="1",
        ), capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot sign an executable in use", result.stderr)
        self.assertNotIn("nextest run", cargo_log.read_text())

    def test_only_a_simple_package_filter_or_explicit_package_scopes_the_build(self):
        suite = self.runner.with_name("test")
        shutil.copy2(ROOT / "scripts/test", suite)
        for package, tests in (("store", ("saves_a_row", "shared_name", "foo", "target_only")),
                               ("runtime", ("sends_a_message", "shared_name", "foobar"))):
            source = self.root / "crates" / package / "src"
            source.mkdir(parents=True)
            (source / "lib.rs").write_text("\n".join(f"fn {test}() {{}}" for test in tests))
        integration = self.root / "crates" / "runtime" / "tests"
        integration.mkdir()
        (integration / "target_only_suffix.rs").write_text("fn unrelated() {}")
        cargo_log = self.root / "cargo.log"
        self.tool(self.root / "tools" / "cargo", '#!/bin/sh\necho "$*" >> "$FAKE_CARGO_LOG"\n')
        for arguments, scope in (
            (("-E", "package(hull-runtime)"), "-p hull-runtime"),
            (("-p", "hull-store", "-E", "test(saves_a_row)"), "-p hull-store"),
            (("--workspace", "--exclude", "hull-app", "--profile", "ci"), "--workspace --exclude hull-app"),
            (("-E", "test(saves_a_row)"), "-p hull-store"),
            (("-E", "package(hull-runtime) and test(saves_a)"), "--workspace"),
            ("not test(saves_a_row)", "--workspace"),
            ("test(/saves.*/)", "--workspace"),
            ("test(shared_name)", "--workspace"),
            ("test(foo)", "--workspace"),
            ("test(target_only)", "--workspace"),
            (("-E", "test(saves_a_row)", "-E", "test(sends_a_message)"), "--workspace"),
            ("test(missing)", "--workspace"),
        ):
            arguments = arguments if isinstance(arguments, tuple) else ("-E", arguments)
            with self.subTest(arguments=arguments):
                cargo_log.unlink(missing_ok=True)
                subprocess.run([suite, *arguments], env=dict(
                    self.env, GITHUB_ACTIONS="true", CARGO_TARGET_DIR=str(self.root),
                    FAKE_CARGO_LOG=str(cargo_log),
                ), check=True, capture_output=True)
                build, *_, tests = cargo_log.read_text().splitlines()
                self.assertIn(f"--locked {scope} --list-type", build)
                self.assertTrue(tests.endswith(" ".join(arguments[-2:])), tests)
                self.assertNotIn(" -p ", tests)
                self.assertNotIn(" --workspace", tests)
                self.assertNotIn(" --exclude", tests)

    def test_signing_helpers_use_account_home_but_child_keeps_scratch_home(self):
        subprocess.run([self.runner, self.binary], env=self.env, check=True)
        account_home = pwd.getpwuid(os.getuid()).pw_dir
        helper_entries = self.helper_env_log.read_text().splitlines()
        self.assertIn(f"security|{account_home}|{self.scratch_tmp}", helper_entries)
        self.assertIn(f"codesign|{account_home}|{self.scratch_tmp}", helper_entries)
        self.assertIn(f"sign-dev|{account_home}|{self.scratch_tmp}", helper_entries)
        self.assertEqual(
            self.app_env_log.read_text().splitlines(),
            [f"{self.scratch_home}|{self.scratch_tmp}"],
        )

    def test_parallel_verification_finishes_before_signing(self):
        ready, release, started = (self.root / name for name in ('ready', 'release', 'started'))
        first = subprocess.Popen([self.runner, self.binary], env=dict(
            self.env, FAKE_VERIFY_READY=str(ready), FAKE_VERIFY_RELEASE=str(release),
        ), start_new_session=True)
        self.addCleanup(self.terminate_process_group, first)
        deadline = time.monotonic() + TEST_PROCESS_TIMEOUT_SECONDS
        while not ready.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(ready.exists())
        second = subprocess.Popen([self.runner, self.binary], env=dict(
            self.env, FAKE_VERIFY_MARKER=str(started),
        ), start_new_session=True)
        self.addCleanup(self.terminate_process_group, second)
        deadline = time.monotonic() + TEST_PROCESS_TIMEOUT_SECONDS
        while not started.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(started.exists())
        time.sleep(1)
        self.assertFalse(self.log.exists(), 'signing must wait for another verifier')
        release.touch()
        self.assertEqual(first.wait(timeout=TEST_PROCESS_TIMEOUT_SECONDS), 0)
        self.assertEqual(second.wait(timeout=TEST_PROCESS_TIMEOUT_SECONDS), 0)
        self.assertEqual(self.log.read_text().splitlines().count(str(self.binary)), 1)

    def test_matching_certificate_does_not_hide_an_invalid_signature(self):
        subprocess.run([self.runner, self.binary], env=self.env, check=True)
        Path(str(self.binary) + '.tampered').touch()
        subprocess.run([self.runner, self.binary], env=self.env, check=True)
        self.assertEqual(self.log.read_text().splitlines().count(str(self.binary)), 2)
        self.assertFalse(Path(str(self.binary) + '.tampered').exists())

    def test_bundle_uses_application_identity_and_entitlements(self):
        import json

        scripts = self.root / "bundle-scripts"
        (scripts / "macos").mkdir(parents=True)
        signer = scripts / "sign-dev"
        shutil.copy2(ROOT / "scripts/sign-dev", signer)
        entitlements = scripts / "macos/Hull.entitlements"
        entitlements.write_text("synthetic")
        bundle = self.root / "Hull.app"
        bundle.mkdir()
        log = self.root / "bundle-sign.json"
        env = dict(self.env, FAKE_BUNDLE_LOG=str(log), HULL_RELEASE_TEAM="TESTTEAM01",
                   HULL_DEV_SIGN_IDENTITY="-")
        subprocess.run([signer, bundle], env=env, check=True)
        arguments = json.loads(log.read_text())
        self.assertEqual(arguments[arguments.index("--identifier") + 1], "com.hull.desktop.app")
        self.assertEqual(arguments[arguments.index("--entitlements") + 1], str(entitlements))
        self.assertEqual(arguments[-1], str(bundle))
        self.assertEqual(arguments[arguments.index("--sign") + 1], self.env["FAKE_FINGERPRINT"])
        self.assertIn("--timestamp", arguments)
        self.assertEqual(arguments[arguments.index("--options") + 1], "runtime")
        # Without it the desktop worker's Apple events to browsers are refused.
        worker = self.root / "hull-desktop"
        worker.touch()
        subprocess.run([signer, worker], env=env, check=True)
        self.assertIn(str(entitlements), json.loads(log.read_text()))
        env["HULL_RELEASE_TEAM"] = "WRONGTEAM0"
        self.assertNotEqual(subprocess.run([signer, bundle], env=env, capture_output=True).returncode, 0)

    def test_unsigned_in_use_executable_is_not_changed_or_run(self):
        for mode in ('execute', 'w', 'u', '?'):
            with self.subTest(mode=mode):
                env = dict(self.env, FAKE_IN_USE=str(self.binary), FAKE_OPEN_MODE=mode)
                result = subprocess.run([self.runner, self.binary], env=env, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("cannot sign an executable in use", result.stderr)
                self.assertFalse(self.log.exists())

    def test_lsof_errors_refuse_to_sign(self):
        result = subprocess.run([self.runner, self.binary], env=dict(
            self.env, FAKE_LSOF_ERROR='1',
        ), capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('cannot sign an executable in use', result.stderr)
        self.assertFalse(self.log.exists())

    def test_read_only_open_does_not_block_signing(self):
        env = dict(self.env, FAKE_IN_USE=str(self.binary), FAKE_OPEN_MODE='r')
        subprocess.run([self.runner, self.binary], env=env, check=True)
        self.assertEqual(self.log.read_text().splitlines().count(str(self.binary)), 1)


if __name__ == "__main__":
    unittest.main()
