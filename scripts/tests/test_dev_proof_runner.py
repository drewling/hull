from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path
from typing import Any


WORKSPACE = Path(__file__).resolve().parents[2]
RUNNER_PATH = WORKSPACE / "scripts" / "dev-proof-runner.py"
SPEC = importlib.util.spec_from_file_location("dev_proof_runner", RUNNER_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"could not load {RUNNER_PATH}")
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)

PNG = b"\x89PNG\r\n\x1a\nproof-fixture"


def create_completed_attempt(root: Path) -> tuple[Path, dict[str, Any]]:
    run_dir = root / "attempt-1"
    manifest: dict[str, Any] = {
        "status": "complete",
        "integrity_version": 1,
        "fixture_fingerprints": {"123": "source-fixture-fingerprint"},
        "fixture_snapshots": {},
        "capture_outputs": {},
    }
    for theme in ("light", "dark"):
        key = f"123:{theme}"
        data_dir = run_dir / "captures" / "pr-123" / f"{theme}-data"
        data_dir.mkdir(parents=True)
        (data_dir / "hull.sqlite").write_bytes(b"fixture database")
        (data_dir / "project-id").write_text("fixture-project\n", encoding="utf-8")
        manifest["fixture_snapshots"][key] = RUNNER.directory_file_hashes(data_dir)

        output_dir = run_dir / "captures" / "pr-123" / theme
        output_dir.mkdir(parents=True)
        (output_dir / "app.log").write_text("capture completed\n", encoding="utf-8")
        (output_dir / "home.png").write_bytes(PNG)
        manifest["capture_outputs"][key] = RUNNER.directory_file_hashes(output_dir)
    RUNNER.write_json(run_dir / "provenance.json", manifest)
    return run_dir, manifest


class ProofRunnerResumeIntegrityTests(unittest.TestCase):
    def test_completed_attempt_is_reused_only_while_all_artifacts_match(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            run_dir, manifest = create_completed_attempt(root)
            self.assertTrue(RUNNER.completed_artifacts_valid(run_dir, manifest))
            self.assertEqual(RUNNER.next_attempt(root), run_dir)

            image = run_dir / "captures" / "pr-123" / "light" / "home.png"
            image.write_bytes(PNG + b"changed")
            self.assertFalse(RUNNER.completed_artifacts_valid(run_dir, manifest))

            next_run = RUNNER.next_attempt(root)
            self.assertEqual(next_run, root / "attempt-2")
            self.assertTrue(image.exists())
            self.assertEqual(image.read_bytes(), PNG + b"changed")

    def test_changed_fixture_snapshot_is_not_reused(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            run_dir, manifest = create_completed_attempt(root)
            database = run_dir / "captures" / "pr-123" / "light-data" / "hull.sqlite"
            database.write_bytes(b"changed database")

            self.assertFalse(RUNNER.completed_artifacts_valid(run_dir, manifest))
            self.assertEqual(RUNNER.next_attempt(root), root / "attempt-2")
            self.assertEqual(database.read_bytes(), b"changed database")

    def test_legacy_completed_attempt_without_integrity_records_is_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            run_dir = root / "attempt-1"
            output = run_dir / "captures" / "pr-123" / "light"
            output.mkdir(parents=True)
            (output / "home.png").write_bytes(PNG)
            RUNNER.write_json(
                run_dir / "provenance.json",
                {"status": "complete", "fixture_fingerprints": {"123": "legacy-fixture"}},
            )

            self.assertEqual(RUNNER.next_attempt(root), root / "attempt-2")
            self.assertEqual((output / "home.png").read_bytes(), PNG)

    def test_completed_attempt_without_visual_fixtures_can_be_reused(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            run_dir = root / "attempt-1"
            run_dir.mkdir()
            RUNNER.write_json(
                run_dir / "provenance.json",
                {"status": "complete", "fixture_fingerprints": {}},
            )

            self.assertEqual(RUNNER.next_attempt(root), run_dir)


if __name__ == "__main__":
    unittest.main()
