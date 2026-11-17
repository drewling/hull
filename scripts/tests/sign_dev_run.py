#!/usr/bin/env python3
"""Exercise signing coordination without touching real identities or Keychain items."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class DevSigning(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="hull-sign-test-")
        self.addCleanup(self.directory.cleanup)
        root = Path(self.directory.name).resolve()
        scripts = root / "scripts"
        tools = root / "tools"
        deps = root / "debug" / "deps"
        for path in (scripts, tools, deps):
            path.mkdir(parents=True)
        self.runner = scripts / "sign-dev-run"
        shutil.copy2(ROOT / "scripts/sign-dev-run", self.runner)
        self.binary = deps / "integration-test"
        self.child = root / "debug" / "hull"
        for path in (self.binary, self.child):
            path.write_text("#!/bin/sh\nexit 0\n")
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
        })
        self.tool(tools / "security", '''#!/usr/bin/env python3
import os
print('  1) ' + os.environ['FAKE_FINGERPRINT'] + ' "Apple Development: Synthetic"')
''')
        self.tool(tools / "codesign", '''#!/usr/bin/env python3
import json, os, pathlib, sys
path = pathlib.Path(sys.argv[-1])
signed = pathlib.Path(str(path) + '.signed').exists()
if '--force' in sys.argv:
    pathlib.Path(os.environ['FAKE_BUNDLE_LOG']).write_text(json.dumps(sys.argv[1:]))
elif '--extract-certificates=' in ' '.join(sys.argv):
    if not signed: sys.exit(1)
    prefix = next(x.split('=', 1)[1] for x in sys.argv if x.startswith('--extract-certificates='))
    pathlib.Path(prefix + '0').write_bytes(os.environ['FAKE_CERTIFICATE'].encode())
elif '-dv' in sys.argv:
    print('Identifier=com.hull.desktop.dev', file=sys.stderr)
elif '--verify' in sys.argv:
    sys.exit(0 if signed and not pathlib.Path(str(path) + '.tampered').exists() else 1)
''')
        self.tool(tools / "lsof", '''#!/usr/bin/env python3
import os, sys
sys.exit(0 if os.environ.get('FAKE_IN_USE') == sys.argv[-1] else 1)
''')
        self.tool(scripts / "sign-dev", '''#!/usr/bin/env python3
import os, pathlib, sys, time
time.sleep(0.05)
path = pathlib.Path(sys.argv[1])
with open(os.environ['FAKE_SIGN_LOG'], 'a') as log: log.write(str(path) + '\\n')
pathlib.Path(str(path) + '.signed').touch()
pathlib.Path(str(path) + '.tampered').unlink(missing_ok=True)
''')
        self.log = root / "sign.log"
        self.root = root

    @staticmethod
    def tool(path, content):
        path.write_text(content)
        path.chmod(0o755)

    def test_parallel_tests_sign_harness_and_direct_cli_once(self):
        processes = [subprocess.Popen([self.runner, self.binary], env=self.env) for _ in range(2)]
        self.assertEqual([process.wait(timeout=10) for process in processes], [0, 0])
        self.assertCountEqual(self.log.read_text().splitlines(), [str(self.binary), str(self.child)])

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
        subprocess.run([signer, bundle], env=dict(self.env, FAKE_BUNDLE_LOG=str(log)), check=True)
        arguments = json.loads(log.read_text())
        self.assertEqual(arguments[arguments.index("--identifier") + 1], "com.hull.desktop.app")
        self.assertEqual(arguments[arguments.index("--entitlements") + 1], str(entitlements))
        self.assertEqual(arguments[-1], str(bundle))

    def test_unsigned_in_use_executable_is_not_changed_or_run(self):
        env = dict(self.env, FAKE_IN_USE=str(self.binary))
        result = subprocess.run([self.runner, self.binary], env=env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot sign an executable in use", result.stderr)
        self.assertFalse(self.log.exists())


if __name__ == "__main__":
    unittest.main()
