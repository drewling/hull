import importlib.util
from pathlib import Path
import unittest


AGENT_PATH = Path(__file__).resolve().parents[1] / "macos" / "dev-proof-agent.py"
SPEC = importlib.util.spec_from_file_location("dev_proof_agent", AGENT_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"Could not load proof agent module: {AGENT_PATH}")
AGENT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(AGENT)


class DevProofAgentPlistTests(unittest.TestCase):
    def test_launch_agent_uses_repo_root_as_working_directory(self):
        canonical_root = Path("/repo")
        plist = AGENT.build_plist(
            python="/usr/bin/python3",
            runner=Path("/automation/scripts/dev-proof-runner.py"),
            automation_root=Path("/automation"),
            canonical_root=canonical_root,
            proof_root=Path("/proof"),
            target_root=Path("/target"),
            home=Path("/home/tester"),
        )

        self.assertEqual(plist["WorkingDirectory"], str(canonical_root))
        self.assertFalse(plist["RunAtLoad"])


if __name__ == "__main__":
    unittest.main()
