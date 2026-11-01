from __future__ import annotations

import argparse
import contextlib
import importlib.util
import io
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest.mock import patch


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

    def test_process_reuses_a_completed_attempt_without_rebuilding_or_resetting_it(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            prs = [{"number": 123, "head": "a" * 40}]
            fixture_hashes = {123: "source-fixture-fingerprint"}
            run_fingerprint = RUNNER.fingerprint("d" * 40, "s" * 40, prs, fixture_hashes, "m" * 40)
            proof_root = root / "proof"
            fingerprint_root = proof_root / "runs" / run_fingerprint
            run_dir, manifest = create_completed_attempt(fingerprint_root)
            manifest.update(source_commit="c" * 40, source_tree="t" * 40,
                            binary_sha256="b" * 64, app_sha256="p" * 64,
                            app_bundle=str(run_dir / "Hull.app"))
            RUNNER.write_json(run_dir / "provenance.json", manifest)
            before = RUNNER.directory_file_hashes(run_dir / "captures" / "pr-123" / "light")
            args = argparse.Namespace(
                dry_run=False,
                automation_root=str(root / "automation"),
                canonical_root=str(root / "canonical"),
                proof_root=str(proof_root),
                target_root=str(root / "target"),
                fixture_root=str(root / "fixtures"),
            )

            with patch.object(RUNNER, "discover_inputs", return_value=(
                    "owner/hull", "d" * 40, "m" * 40, "s" * 40, prs, {}, fixture_hashes)), \
                    patch.object(RUNNER, "run", side_effect=AssertionError("completed run should not invoke commands")), \
                    patch.object(RUNNER, "integrate") as integrate, \
                    patch.object(RUNNER, "prepare_bundle") as prepare_bundle, \
                    patch.object(RUNNER, "capture_fixture") as capture_fixture, \
                    patch.object(RUNNER, "attach_proof") as attach_proof, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(RUNNER.process(args), 0)

            integrate.assert_not_called()
            prepare_bundle.assert_not_called()
            capture_fixture.assert_not_called()
            attach_proof.assert_not_called()
            self.assertEqual(RUNNER.read_manifest(run_dir / "provenance.json")["status"], "complete")
            self.assertEqual(RUNNER.directory_file_hashes(run_dir / "captures" / "pr-123" / "light"), before)


class ProofRunnerIntegrationTests(unittest.TestCase):
    @staticmethod
    def git(repository: Path, *args: str) -> str:
        result = subprocess.run(["git", "-C", str(repository), *args], check=True,
                                text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        return result.stdout.strip()

    def test_integrated_source_contains_staging_even_when_pr_head_predates_it(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            remote = root / "origin.git"
            seed = root / "seed"
            subprocess.run(["git", "init", "--bare", str(remote)], check=True,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            self.git(root, "init", "-b", "main", str(seed))
            self.git(seed, "config", "user.name", "Hull test")
            self.git(seed, "config", "user.email", "hull-test@example.invalid")

            def commit_file(name: str, text: str, message: str) -> str:
                (seed / name).write_text(text, encoding="utf-8")
                self.git(seed, "add", name)
                self.git(seed, "commit", "-m", message)
                return self.git(seed, "rev-parse", "HEAD")

            main_sha = commit_file("main.txt", "main\n", "main base")
            self.git(seed, "remote", "add", "origin", str(remote))
            self.git(seed, "push", "origin", "main")
            self.git(seed, "checkout", "-b", "dev", main_sha)
            dev_sha = commit_file("dev.txt", "dev\n", "dev change")
            self.git(seed, "push", "origin", "dev")
            self.git(seed, "checkout", "-b", "staging", main_sha)
            staging_sha = commit_file("staging.txt", "staging\n", "staging change")
            self.git(seed, "push", "origin", "staging")
            self.git(seed, "checkout", "-b", "pr-head", main_sha)
            pr_sha = commit_file("pr.txt", "pr\n", "PR head predating staging")
            self.git(seed, "push", "origin", "pr-head")
            self.git(remote, "update-ref", "refs/pull/123/head", pr_sha)

            run_dir = root / "attempt-1"
            run_dir.mkdir()
            source = run_dir / "source"
            subprocess.run(["git", "clone", str(remote), str(source)], check=True,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            manifest: dict[str, Any] = {"status": "started"}
            with patch.object(RUNNER, "REQUIRED_MAIN_ANCESTOR", main_sha):
                integrated_source, commit, _tree = RUNNER.integrate(
                    root, "owner/hull", dev_sha, main_sha, staging_sha,
                    [{"number": 123, "head": pr_sha}], run_dir, manifest)

            self.assertEqual(integrated_source, source)
            self.assertEqual(self.git(source, "rev-parse", "HEAD"), commit)
            self.assertEqual(self.git(source, "merge-base", "--is-ancestor", staging_sha, "HEAD"), "")
            for path in ("main.txt", "dev.txt", "staging.txt", "pr.txt"):
                self.assertTrue((source / path).is_file(), path)
            self.assertEqual(manifest["status"], "integrated")


class ProofRunnerPresentationTests(unittest.TestCase):
    def test_capture_runs_from_canonical_repo_root(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            canonical_root = root / "canonical"
            automation_root = root / "automation"
            fixture = root / "fixture"
            run_dir = root / "attempt-1"
            for directory in (canonical_root, automation_root, fixture, run_dir):
                directory.mkdir()
            with sqlite3.connect(fixture / "hull.sqlite") as database:
                database.execute("CREATE TABLE fixture_data (value TEXT)")
                database.execute("INSERT INTO fixture_data VALUES ('read-only fixture')")
            (fixture / "project-id").write_text("fixture-project\n", encoding="utf-8")
            scenario = fixture / "SIMULATED-proof.scn"
            scenario.write_text("shot home\n", encoding="utf-8")
            manifest = {"fixture_fingerprints": {"123": RUNNER.fixture_fingerprint(fixture)}}
            manifest_path = run_dir / "provenance.json"
            observed_cwds: list[Path] = []

            def fake_run_logged(command: list[str], *, cwd: Path, env: dict[str, str], log: Path) -> None:
                observed_cwds.append(cwd)
                output = Path(command[1])
                output.mkdir(parents=True)
                (output / "home.png").write_bytes(PNG)

            with patch.object(RUNNER, "run_logged", side_effect=fake_run_logged):
                images = RUNNER.capture_fixture(
                    canonical_root, automation_root, root / "Hull.app", fixture, 123, run_dir,
                    {"HULL_REPO_ROOT": str(canonical_root)}, manifest, manifest_path)

            self.assertEqual(observed_cwds, [canonical_root, canonical_root])
            self.assertEqual(len(images), 2)

    def test_attached_proof_labels_screenshots_as_simulated_offscreen_fixtures(self) -> None:
        images = [Path("/proof/captures/pr-123/light/home.png"),
                  Path("/proof/captures/pr-123/dark/home.png")]
        manifest = {
            "prs": [{"number": 123, "head": "a" * 40}],
            "source_commit": "c" * 40,
            "source_tree": "t" * 40,
            "app_sha256": "b" * 64,
        }
        with patch.object(RUNNER, "existing_comment", return_value=False), \
                patch.object(RUNNER, "run") as run_command:
            RUNNER.attach_proof("owner/hull", {"number": 123, "head": "a" * 40},
                                images, "<!-- proof -->", manifest, "f" * 64)

        command = run_command.call_args.args[0]
        body = command[command.index("--body") + 1]
        attachments = [command[index + 1] for index, value in enumerate(command[:-1])
                       if value == "--attach"]
        self.assertIn("simulated/offscreen fixture screenshots", body)
        self.assertIn("not live-session or user-profile captures", body)
        self.assertTrue(all("Simulated offscreen" in attachment for attachment in attachments))


if __name__ == "__main__":
    unittest.main()
