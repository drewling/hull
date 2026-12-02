#!/usr/bin/env python3
"""Protect docs-only classification, exact-head checks, and fork isolation."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import ci_docs_fast_path


class DocsFastPathTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.repository = Path(self.temporary.name)
        self.git("init", "-q")
        hooks = self.repository / "empty-hooks"
        hooks.mkdir()
        self.git("config", "core.hooksPath", str(hooks))
        for key, value in (("user.name", "CI test"), ("user.email", "ci@example.invalid"), ("commit.gpgsign", "false")):
            self.git("config", key, value)
        for path, content in {
            "README.md": "# Hull\n",
            "AGENTS.md": "# Rules\n",
            "docs/alpha-audit.md": "# Audit\n",
            "crates/core/src/lib.rs": "pub fn value() -> u8 { 1 }\n",
            "scripts/check": "#!/bin/sh\nexit 0\n",
            ".github/workflows/ci.yml": "name: Rust CI\n",
        }.items():
            self.write(path, content)
        self.git("add", "-A")
        self.git("commit", "-m", "trusted main")
        self.green_sha = self.git("rev-parse", "HEAD")
        self.green_runs = {"workflow_runs": [self.green_run(self.green_sha)]}
        self.green_jobs = {"jobs": [self.green_job()]}

    def tearDown(self):
        self.temporary.cleanup()

    def git(self, *arguments):
        return subprocess.run(
            ["git", *arguments], cwd=self.repository, check=True, capture_output=True, text=True
        ).stdout.strip()

    def write(self, relative_path, contents):
        path = self.repository / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-m", message)
        return self.git("rev-parse", "HEAD")

    @staticmethod
    def green_run(sha, branch="main"):
        return {
            "id": 91,
            "head_sha": sha,
            "head_branch": branch,
            "head_repository": {"full_name": ci_docs_fast_path.REPOSITORY},
            "event": "push",
            "status": "completed",
            "conclusion": "success",
        }

    @staticmethod
    def green_job():
        return {
            "name": ci_docs_fast_path.JOB_NAME,
            "status": "completed",
            "conclusion": "success",
            "steps": [{"name": name, "conclusion": "success"} for name in ci_docs_fast_path.REQUIRED_STEPS],
        }

    def test_split_ci_authorizes_only_a_successful_full_aggregate(self):
        job = self.green_job()
        job["steps"] = [
            {"name": "Require successful Rust jobs", "conclusion": "success"},
            {"name": "Full compiled checks passed", "conclusion": "success"},
        ]
        jobs = {"jobs": [job]}
        self.assertTrue(ci_docs_fast_path.has_full_successful_job(jobs))
        job["steps"][1]["conclusion"] = "skipped"
        self.assertFalse(ci_docs_fast_path.has_full_successful_job(jobs))
        job["steps"][1]["conclusion"] = "success"
        job["conclusion"] = "failure"
        self.assertFalse(ci_docs_fast_path.has_full_successful_job(jobs))

    def environment(self, sha, **overrides):
        values = {
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_REF": "refs/heads/docs-update",
            "GITHUB_REPOSITORY": ci_docs_fast_path.REPOSITORY,
            "GITHUB_SHA": sha,
        }
        values.update(overrides)
        return values

    def classify(self, environment, runs=None, jobs=None, root=None):
        runs = self.green_runs if runs is None else runs
        jobs = self.green_jobs if jobs is None else jobs

        def api(path):
            return runs if "/actions/workflows/ci.yml/runs?" in path else jobs

        with patch.object(ci_docs_fast_path, "github_api", side_effect=api):
            return ci_docs_fast_path.docs_only_trusted_sha(environment, root or self.repository)

    def test_documentation_add_edit_delete_matches_green_tree(self):
        self.write("docs/alpha-audit.md", "# Updated audit\n")
        self.write("docs/new.md", "# New guide\n")
        (self.repository / "AGENTS.md").unlink()
        candidate = self.commit("documentation only")

        self.assertEqual(self.classify(self.environment(candidate)), self.green_sha)

    def test_code_push_followed_by_docs_push_still_runs_full_checks(self):
        self.write("crates/core/src/lib.rs", "pub fn value() -> u8 { 2 }\n")
        earlier_code_push = self.commit("code change")
        self.write("GOAL.md", "# Updated goal\n")
        candidate = self.commit("later documentation change")

        environment = self.environment(candidate, GITHUB_EVENT_BEFORE=earlier_code_push)
        self.assertIsNone(self.classify(environment))

    def test_mixed_code_and_image_push_keeps_compiled_checks(self):
        self.write("crates/core/src/lib.rs", "pub fn value() -> u8 { 2 }\n")
        self.write("assets/readme/hero.webp", "synthetic image\n")
        candidate = self.commit("code and image change")

        self.assertIsNone(self.classify(self.environment(candidate)))

    def test_code_configuration_and_scripts_changes_run_full_checks(self):
        for path in (".github/workflows/ci.yml", "scripts/check", "Cargo.lock", "crates/core/src/lib.rs"):
            with self.subTest(path=path):
                self.git("reset", "--hard", self.green_sha)
                self.write(path, "changed\n")
                candidate = self.commit("non-documentation change")
                self.assertIsNone(self.classify(self.environment(candidate)))

    def test_executable_markdown_is_not_approved(self):
        (self.repository / "README.md").chmod(0o755)
        candidate = self.commit("make markdown executable")

        self.assertIsNone(self.classify(self.environment(candidate)))

    def test_non_image_asset_metadata_is_not_documentation_only(self):
        self.write("assets/icon/Hull.icon/icon.json", '{"version": 1}\n')
        candidate = self.commit("change icon metadata")

        self.assertIsNone(self.classify(self.environment(candidate)))

    def test_shallow_checkout_fetches_exact_trusted_commit(self):
        self.write("README.md", "# Updated\n")
        candidate = self.commit("documentation only")
        scratch = self.repository / "scratch"
        scratch.mkdir()
        remote, checkout = scratch / "origin.git", scratch / "checkout"
        subprocess.run(["git", "init", "--bare", "-q", str(remote)], check=True)
        self.git("update-ref", "refs/heads/main", self.green_sha)
        self.git("remote", "add", "origin", str(remote))
        self.git("push", "origin", f"{self.green_sha}:refs/heads/main", f"{candidate}:refs/heads/docs")
        subprocess.run(
            ["git", "clone", "--quiet", "--depth=1", "--branch", "docs", f"file://{remote}", str(checkout)],
            check=True,
            capture_output=True,
            text=True,
        )
        missing = subprocess.run(["git", "cat-file", "-e", f"{self.green_sha}^{{commit}}"], cwd=checkout, check=False, capture_output=True)
        self.assertNotEqual(missing.returncode, 0)

        self.assertEqual(self.classify(self.environment(candidate), root=checkout), self.green_sha)

    def test_main_push_reuses_only_exact_full_dispatch(self):
        self.write("crates/core/src/lib.rs", "pub fn value() -> u8 { 2 }\n")
        candidate = self.commit("code change")
        environment = self.environment(candidate, GITHUB_REF="refs/heads/main")
        run = self.green_run(candidate, branch="operator/integration")
        run["event"] = "workflow_dispatch"

        def classify(run, job=None, env=None):
            with patch.object(ci_docs_fast_path, "github_api") as api:
                api.side_effect = lambda path: (
                    {"workflow_runs": [run]} if "/workflows/" in path else {"jobs": [job or self.green_job()]}
                )
                return ci_docs_fast_path.verified_main_push_sha(env or environment, self.repository)

        self.assertEqual(classify(run), candidate)
        for changes in (
            {"head_sha": self.green_sha},
            {"event": "push"},
            {"head_repository": {"full_name": "fork/hull"}},
            {"status": "in_progress"},
            {"conclusion": "failure"},
        ):
            with self.subTest(changes=changes):
                self.assertIsNone(classify(run | changes))
        for step_name in ("Run Clippy", "Run tests"):
            incomplete = self.green_job()
            next(step for step in incomplete["steps"] if step["name"] == step_name)["conclusion"] = "skipped"
            with self.subTest(skipped=step_name):
                self.assertIsNone(classify(run, job=incomplete))
        self.assertIsNone(classify(run, env=environment | {"GITHUB_REF": "refs/heads/other"}))
        self.assertIsNone(classify(run, env=environment | {"GITHUB_REPOSITORY": "fork/hull"}))
        self.write("untracked.txt", "dirty")
        self.assertIsNone(classify(run))

    def test_main_manual_fork_and_tag_events_never_use_fast_path(self):
        self.write("README.md", "# Updated\n")
        candidate = self.commit("documentation only")
        cases = (
            {"GITHUB_REF": "refs/heads/main"},
            {"GITHUB_EVENT_NAME": "workflow_dispatch"},
            {"GITHUB_REPOSITORY": "fork-owner/hull"},
            {"GITHUB_REF": "refs/tags/v1"},
        )
        for changes in cases:
            with self.subTest(changes=changes), patch.object(
                ci_docs_fast_path, "github_api", side_effect=AssertionError("unexpected API call")
            ):
                self.assertIsNone(
                    ci_docs_fast_path.docs_only_trusted_sha(
                        self.environment(candidate, **changes), self.repository
                    )
                )

    def test_missing_renamed_or_incomplete_main_run_falls_back(self):
        self.write("README.md", "# Updated\n")
        candidate = self.commit("documentation only")
        renamed = {"workflow_runs": [self.green_run(self.green_sha, branch="trunk")]}
        incomplete_job = self.green_job()
        incomplete_job["steps"][-1]["conclusion"] = "skipped"
        responses = (
            ({"workflow_runs": []}, self.green_jobs),
            (renamed, self.green_jobs),
            (self.green_runs, {"jobs": [incomplete_job]}),
        )
        for runs, jobs in responses:
            with self.subTest(runs=runs):
                self.assertIsNone(self.classify(self.environment(candidate), runs, jobs))

    def test_dirty_checkout_and_invalid_sha_fall_back(self):
        self.write("README.md", "# Updated\n")
        candidate = self.commit("documentation only")
        (self.repository / "untracked.txt").write_text("untracked\n", encoding="utf-8")
        self.assertIsNone(self.classify(self.environment(candidate)))
        (self.repository / "untracked.txt").unlink()
        self.assertIsNone(self.classify(self.environment("")))

    def test_workflow_keeps_exact_head_check_and_fork_isolation(self):
        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertRegex(workflow, r"(?m)^  push:\n(?:    .*\n)+  workflow_dispatch:")
        self.assertIn("    paths-ignore:", workflow)
        self.assertNotIn('      - "assets/**"', workflow)
        for image_pattern in ('**/*.webp', '**/*.png'):
            self.assertIn(f'      - "{image_pattern}"', workflow)
        # GitHub paths-ignore skips only when every changed path matches; a code
        # path in a mixed code-and-image push still starts the full workflow.
        self.assertNotRegex(workflow, r"(?m)^  pull_request(?:_target)?:")
        self.assertIn("if: github.repository == 'tayoonabule/hull'", workflow)
        self.assertIn("name: fmt, clippy, test", workflow)
        self.assertIn("  actions: read", workflow)
        self.assertIn("ref: ${{ github.sha }}", workflow)
        self.assertIn("needs: [classify, lint, tests]", workflow)
        self.assertIn("name: Full compiled checks passed", workflow)
        self.assertIn('test "$TESTS" = skipped', workflow)
        self.assertIn('test "$TESTS" = success', workflow)
        self.assertIn("shard: [1, 2]", workflow)
        self.assertIn("steps.docs-fast-path.outcome == 'success' && steps.docs-fast-path.outputs.skip_compiled == 'true'", workflow)
        self.assertIn("scripts/check --fast", workflow)
        self.assertIn("            scripts/check\n", workflow)
        self.assertIn("cargo nextest run --locked --workspace --profile ci --partition count:${{ matrix.shard }}/2", workflow)


if __name__ == "__main__":
    unittest.main()
