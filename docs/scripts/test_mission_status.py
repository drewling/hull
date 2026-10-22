#!/usr/bin/env python3
"""Offline regression tests for the mission-status command and its projections."""
import contextlib
import importlib.machinery
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("mission-status")
loader = importlib.machinery.SourceFileLoader("mission_status", str(SCRIPT))
spec = importlib.util.spec_from_loader(loader.name, loader)
status = importlib.util.module_from_spec(spec)
loader.exec_module(status)


class MissionStatusTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.names = ["01-research", "03-foundation", "07-autonomy"]
        self.config = {"plan_rule_pr": 100, "legacy_slice_overrides": {}}
        self.write("project.yaml", "kind: project\n")
        self.write(status.MISSION / "mission.yaml", "\n".join("- ref: slices/" + s + "/slice.yaml" for s in self.names))
        self.write(status.MISSION / "status.yaml", "historical_items: []\n")
        self.proof = {"slices": []}
        for name in self.names:
            base = status.MISSION / "slices" / name
            self.write(base / "slice.yaml", "kind: slice\n")
            self.write(base / "SPEC.md", "# Spec\n\n## Proof contract\n- [ ] Retain state.\n\n## Other\n- [ ] Manual note.\n")
            self.write(base / "PROGRESS.md", "# Progress\n\nOwner narrative.\n")
            ready = name.startswith("01")
            self.proof["slices"].append({"id": name, "readiness": {"state": "ready" if ready else "not-ready", "items": [
                {"id": "state", "text": "Retain state.", "state": "accepted" if ready else "pending", "judgment": None}]}})
        self.write(status.MISSION / "slices/03-foundation/PLAN.md", "# Plan\n\n| ID / wave | Work |\n|---|---|\n| F5c / 1 | Interrupted turn |\n\n| Plan item | Delivery PRs |\n|---|---|\n| F5c | #99 |\n")
        self.prs = [self.pr(99, "2026-10-21T01:00:00Z"), self.pr(100, "2026-10-22T01:00:00Z")]

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def pr(self, number, merged, body=""):
        return {"number": number, "title": "Work", "headRefName": "slice-03/work", "mergedAt": merged,
                "mergeCommit": {"oid": str(number).zfill(40)}, "body": body}

    def capture(self, old=None):
        def external(root, *args):
            if args[0] == "rig":
                return json.dumps(self.proof)
            if args[0] == "gh":
                return json.dumps(self.prs)
            return "a" * 40
        with patch.object(status, "run", side_effect=external):
            return status.capture(self.root, self.config, old)

    def render(self, snapshot=None):
        snapshot = snapshot or self.capture()
        outputs = status.project(self.root, snapshot, self.config)
        for path, text in outputs.items():
            self.write(path, text)
        self.write(status.SNAPSHOT, status.json_text(snapshot))
        self.write(status.CONFIG, status.json_text(self.config))
        return snapshot, outputs

    def check(self):
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return status.main(["--root", str(self.root), "--check"])

    def test_refresh_is_byte_idempotent_including_updated_at(self):
        first, outputs = self.render()
        second = self.capture(first)
        self.assertEqual(first, second)
        self.assertEqual(outputs, status.project(self.root, second, self.config))

    def test_ticks_only_accepted_and_preserves_outside_proof_section(self):
        _, outputs = self.render()
        accepted = outputs[status.MISSION / "slices/01-research/SPEC.md"]
        self.assertIn("[x] Retain state.", accepted)
        self.assertIn("[ ] Manual note.", accepted)
        self.assertIn("[ ] Retain state.", outputs[status.MISSION / "slices/03-foundation/SPEC.md"])

    def test_rejected_withdrawn_unknown_and_pending_untick(self):
        text = "## Proof contract\n- [x] A promise.\n"
        for state in ("rejected", "withdrawn", "unknown", "pending"):
            self.assertEqual(status.set_boxes(text, [{"text": "A promise.", "state": state}]), text.replace("[x]", "[ ]"))

    def test_continuations_and_unrelated_checkboxes(self):
        text = "## Proof contract\n- [ ] A long\n  promise.\n\n## More\n- [ ] Other.\n"
        self.assertIn("[x] A long", status.set_boxes(text, [{"text": "A long promise.", "state": "accepted"}]))

    def test_changed_contract_and_new_judgment_fail_offline(self):
        self.render()
        self.assertEqual(self.check(), 0)
        self.write(status.MISSION / "slices/03-foundation/proof/judgments/00000001.md", "New judgment")
        self.assertEqual(self.check(), 1)

    def test_changed_evidence_bytes_fail_offline(self):
        evidence = "docs/report.md"
        self.write(evidence, "Immutable evidence")
        self.proof["slices"][0]["readiness"]["items"][0]["judgment"] = {"evidence": [{"ref": evidence}]}
        self.render()
        self.write(evidence, "Changed evidence")
        self.assertEqual(self.check(), 1)

    def test_generated_drift_is_detected_without_writing(self):
        self.render()
        path = status.MISSION / "slices/01-research/PROGRESS.md"
        self.write(path, (self.root / path).read_text().replace("2", "9", 1))
        before = (self.root / path).read_bytes()
        self.assertEqual(self.check(), 1)
        self.assertEqual(before, (self.root / path).read_bytes())

    def test_narrative_survives_refresh_exactly(self):
        snapshot, _ = self.render()
        path = status.MISSION / "slices/03-foundation/PROGRESS.md"
        narrative = "\nNew owner note with [ ] prose and spacing.  \n"
        self.write(path, (self.root / path).read_text() + narrative)
        rendered = status.project(self.root, snapshot, self.config)[path]
        self.assertTrue(rendered.endswith("Owner narrative.\n" + narrative))

    def test_missing_and_duplicate_markers_are_rejected(self):
        for text in (status.START, status.END, status.START + status.END + status.START + status.END):
            with self.assertRaises(status.StatusError):
                status.block(text, "new")

    def test_future_unknown_plan_id_fails_but_historical_is_tolerated(self):
        self.prs[0]["body"] = "Plan item: 03/NotThere"
        status.project(self.root, self.capture(), self.config)
        self.prs.append(self.pr(101, "2026-10-22T01:00:01Z", "Plan item: 03/NotThere"))
        with self.assertRaisesRegex(status.StatusError, "PR #101"):
            status.project(self.root, self.capture(), self.config)

    def test_same_second_rule_boundary_is_not_retroactive(self):
        self.prs.append(self.pr(101, "2026-10-22T01:00:00Z", "Plan item: 03/NotThere"))
        status.project(self.root, self.capture(), self.config)

    def test_new_scope_must_land_in_plan_same_pr(self):
        self.prs.append(self.pr(101, "2026-10-22T01:00:01Z", "Plan item: 03/F7"))
        snapshot = self.capture()
        with self.assertRaises(status.StatusError):
            status.project(self.root, snapshot, self.config)
        path = status.MISSION / "slices/03-foundation/PLAN.md"
        self.write(path, (self.root / path).read_text().replace("| F5c / 1", "| F7 / 2 | New scope |\n| F5c / 1"))
        outputs = status.project(self.root, snapshot, self.config)
        self.assertIn("| F7 | done | #101 |", outputs[path])

    def test_missing_plan_and_unmerged_delivery_remain_explicit(self):
        snapshot, outputs = self.render()
        self.assertIn("no plan yet", outputs[status.MISSION / "slices/07-autonomy/PROGRESS.md"])
        self.assertIn("| F5c | done | #99 |", outputs[status.MISSION / "slices/03-foundation/PLAN.md"])
        snapshot["merged_prs"] = [p for p in snapshot["merged_prs"] if p["number"] != 99]
        self.assertIn("| F5c | open | #99 |", status.project(self.root, snapshot, self.config)[status.MISSION / "slices/03-foundation/PLAN.md"])

    def test_refresh_aborts_before_any_write_on_failure(self):
        self.render()
        before = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        with patch.object(status, "capture", side_effect=status.StatusError("rig unavailable")):
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(status.main(["--root", str(self.root)]), 1)
        self.assertEqual(before, {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()})

    def test_real_cli_is_offline_with_empty_path(self):
        self.render()
        result = subprocess.run([sys.executable, str(SCRIPT), "--root", str(self.root), "--check"],
                                env={"PATH": ""}, text=True, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_unrelated_table_cannot_satisfy_a_plan_reference(self):
        path = status.MISSION / "slices/03-foundation/PLAN.md"
        self.write(path, (self.root / path).read_text() + "\n| Reference | Notes |\n|---|---|\n| F9 | Not a task |\n")
        self.prs.append(self.pr(101, "2026-10-22T01:00:01Z", "Plan item: 03/F9"))
        with self.assertRaisesRegex(status.StatusError, "F9 does not exist"):
            status.project(self.root, self.capture(), self.config)

    def test_rule_history_cannot_disappear_after_activation(self):
        old = self.capture()
        self.prs = [p for p in self.prs if p["number"] != 100]
        with self.assertRaisesRegex(status.StatusError, "rule merge"):
            self.capture(old)

    def test_post_rule_reference_into_missing_plan_fails(self):
        self.prs.append(self.pr(101, "2026-10-22T01:00:01Z", "Plan item: 07/A1"))
        with self.assertRaisesRegex(status.StatusError, "07-autonomy/A1"):
            status.project(self.root, self.capture(), self.config)

    def test_changed_contract_text_requires_new_capture(self):
        self.render()
        path = status.MISSION / "slices/03-foundation/SPEC.md"
        self.write(path, (self.root / path).read_text().replace("Retain state.", "Retain all state."))
        self.assertEqual(self.check(), 1)

    def test_incomplete_history_and_evidence_escape_fail_closed(self):
        self.prs *= 500
        with self.assertRaisesRegex(status.StatusError, "1000"):
            self.capture()
        self.proof["slices"][0]["readiness"]["items"][0]["judgment"] = {"evidence": [{"ref": "../../secret"}]}
        with self.assertRaisesRegex(status.StatusError, "escapes"):
            status.proof_inputs(self.root, {
                self.names[0]: {"items": [{"evidence": ["../../secret"]}]}})


if __name__ == "__main__":
    unittest.main()
