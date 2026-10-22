#!/usr/bin/env python3
"""Offline regression tests for the mission-status command and its projections."""
import contextlib
import importlib.machinery
import importlib.util
import hashlib
import io
import json
from pathlib import Path
import shutil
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
        self.write(status.MISSION / "mission.yaml", "\n".join("- ref: slices/" + s + "/slice.yaml" for s in self.names)
                   + "\nproofPolicy:\n  judges:\n    - review-reviewer@hull\n")
        self.write("docs/judgment-evidence.md", "Immutable judgment evidence.\n")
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
            if ready:
                self.judgment(name, 1, "state", "accept")
        self.write(status.MISSION / "slices/03-foundation/PLAN.md", "# Plan\n\n| ID / wave | Work |\n|---|---|\n| F5c / 1 | Interrupted turn |\n\n| Plan item | Delivery PRs |\n|---|---|\n| F5c | #99 |\n")
        self.prs = [self.pr(99, "2026-10-21T01:00:00Z"), self.pr(100, "2026-10-22T01:00:00Z")]

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def judgment(self, name, sequence, item, verdict, previous=None, **overrides):
        scope = str(status.MISSION / "slices" / name)
        hash_json = lambda value: hashlib.sha256(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()
        policy_revision = hash_json(["review-reviewer@hull"])
        record = {"version": 1, "scope": scope, "sequence": sequence,
                  "operationId": f"operation-{sequence}", "itemId": item,
                  "itemRevision": hash_json([scope, item, "Retain state.", policy_revision]), "policyRevision": policy_revision,
                  "policySource": str(status.MISSION / "mission.yaml"), "previous": previous,
                  "actor": "review-reviewer@hull", "provenance": "transport:v1",
                  "at": "2026-10-22T01:00:00Z", "verdict": verdict, "reason": "Retained judgment.",
                  "evidence": [{"ref": "docs/judgment-evidence.md", "sha256": hashlib.sha256((self.root / "docs/judgment-evidence.md").read_bytes()).hexdigest()}],
                  "subject": {"kind": "artifact", "ref": "docs/judgment-evidence.md"}, "intent": "d" * 64}
        record.update(overrides)
        record["id"] = hashlib.sha256(json.dumps(record, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()
        lines = []
        for key, value in record.items():
            if key == "evidence":
                lines.append("evidence:")
                for evidence in value:
                    lines.extend(["  - ref: " + json.dumps(evidence["ref"]),
                                  "    sha256: " + json.dumps(evidence["sha256"])])
            elif key == "subject":
                lines.append("subject:")
                lines.extend("  " + k + ": " + json.dumps(v) for k, v in value.items())
            else:
                lines.append(key + ": " + json.dumps(value, ensure_ascii=False))
        self.write(status.MISSION / "slices" / name / "proof/judgments" / f"{sequence:08d}.md",
                   "---\n" + "\n".join(lines) + "\n---\n\nRetained judgment.\n")
        return record["id"]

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

    def test_matching_fingerprints_cannot_hide_stale_pending_states(self):
        # Exact incident: receipts exist while captured rig still reports pending.
        snapshot, _ = self.render()
        name = "03-foundation"
        first = self.judgment(name, 1, "state", "withdraw")
        self.judgment(name, 2, "state", "accept", first)
        self.judgment(name, 3, "rejected-item", "reject")
        self.judgment(name, 4, "withdrawn-item", "withdraw")
        proof = snapshot["slices"][name]
        proof["items"] += [dict(proof["items"][0], id=other) for other in ("rejected-item", "withdrawn-item")]
        self.assertEqual(status.judgment_states(self.root, name),
                         {"state": "accepted", "rejected-item": "rejected", "withdrawn-item": "withdrawn"})
        snapshot["proof_inputs"] = status.proof_inputs(self.root, snapshot["slices"])
        self.write(status.SNAPSHOT, status.json_text(snapshot))
        self.assertEqual(self.check(), 1)

    def test_capture_refuses_branch_only_judgments_before_writing(self):
        self.judgment("03-foundation", 1, "state", "accept")
        before = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        with self.assertRaisesRegex(status.StatusError, "[Mm]erge.*first"):
            self.capture()
        self.assertEqual(before, {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()})

    def test_latest_sequence_wins_per_item_not_global_or_timestamp(self):
        name = "03-foundation"
        first = self.judgment(name, 1, "state", "withdraw")
        self.judgment(name, 2, "state", "accept", first)
        self.judgment(name, 3, "other-item", "reject")
        ready = self.proof["slices"][1]["readiness"]
        ready["items"][0]["state"] = "accepted"
        ready["state"] = "ready"
        _, outputs = self.render()
        self.assertIn("[x] Retain state.", outputs[status.MISSION / "slices" / name / "SPEC.md"])

    def test_withdraw_supersedes_accept_without_falling_back(self):
        name = "03-foundation"
        first = self.judgment(name, 1, "state", "accept")
        self.judgment(name, 2, "state", "withdraw", first)
        self.proof["slices"][1]["readiness"]["items"][0]["state"] = "withdrawn"
        snapshot, outputs = self.render()
        self.assertIn("[ ] Retain state.", outputs[status.MISSION / "slices" / name / "SPEC.md"])
        snapshot["slices"][name]["items"][0]["state"] = "accepted"
        with self.assertRaises(status.StatusError):
            status.project(self.root, snapshot, self.config)

    def test_reject_supersedes_accept_and_invalid_lineage_fails_closed(self):
        name = "03-foundation"
        first = self.judgment(name, 1, "state", "accept")
        self.judgment(name, 2, "state", "reject", first)
        self.proof["slices"][1]["readiness"]["items"][0]["state"] = "rejected"
        self.render()
        self.assertEqual(self.check(), 0)
        self.judgment(name, 2, "state", "accept", "wrong-parent")
        with self.assertRaises(status.StatusError):
            self.capture()

    def test_missing_judgment_cannot_claim_acceptance(self):
        snapshot = self.capture()
        snapshot["slices"]["03-foundation"]["items"][0]["state"] = "accepted"
        with self.assertRaisesRegex(status.StatusError, "pending"):
            status.project(self.root, snapshot, self.config)

    def test_sequence_gap_duplicate_field_and_unknown_verdict_fail_closed(self):
        name = "03-foundation"
        path = status.MISSION / "slices" / name / "proof/judgments/00000001.md"
        self.judgment(name, 2, "state", "accept")
        with self.assertRaises(status.StatusError):
            status.judgment_states(self.root, name)
        (self.root / path.with_name("00000002.md")).unlink()
        self.judgment(name, 1, "state", "unexpected")
        with self.assertRaises(status.StatusError):
            status.judgment_states(self.root, name)
        self.judgment(name, 1, "state", "accept")
        self.write(path, (self.root / path).read_text().replace('verdict: "accept"', 'verdict: "accept"\nverdict: "withdraw"'))
        with self.assertRaises(status.StatusError):
            status.judgment_states(self.root, name)

    def test_bad_receipt_id_cannot_claim_acceptance_with_matching_fingerprints(self):
        snapshot, _ = self.render()
        path = status.MISSION / "slices/01-research/proof/judgments/00000001.md"
        text = (self.root / path).read_text()
        self.write(path, text.replace('id: "', 'id: "0', 1))
        snapshot["proof_inputs"] = status.proof_inputs(self.root, snapshot["slices"])
        self.write(status.SNAPSHOT, status.json_text(snapshot))
        self.assertEqual(self.check(), 1)

    def test_wrong_scope_with_valid_hash_is_rejected(self):
        self.judgment("01-research", 1, "state", "accept", scope="missions/hull-v1/slices/03-foundation")
        with self.assertRaisesRegex(status.StatusError, "scope"):
            self.capture()

    def test_edited_reason_with_old_hash_is_rejected(self):
        self.judgment("03-foundation", 1, "state", "accept")
        path = status.MISSION / "slices/03-foundation/proof/judgments/00000001.md"
        self.write(path, (self.root / path).read_text().replace('reason: "Retained judgment."', 'reason: "Edited judgment."'))
        with self.assertRaises(status.StatusError):
            status.judgment_states(self.root, "03-foundation")

    def test_verdict_edit_invalidates_original_receipt_hash(self):
        self.judgment("03-foundation", 1, "state", "accept")
        path = status.MISSION / "slices/03-foundation/proof/judgments/00000001.md"
        self.write(path, (self.root / path).read_text().replace('verdict: "accept"', 'verdict: "reject"'))
        with self.assertRaisesRegex(status.StatusError, "content hash mismatch"):
            status.judgment_states(self.root, "03-foundation")

    def test_current_revision_policy_actor_and_evidence_fail_closed(self):
        for changes in ({"itemRevision": "0" * 64}, {"policyRevision": "0" * 64},
                        {"actor": "not-a-judge"}, {"policySource": "project.yaml"},
                        {"evidence": [{"ref": "docs/judgment-evidence.md", "sha256": "0" * 64}]}):
            with self.subTest(changes=changes):
                self.judgment("01-research", 1, "state", "accept", **changes)
                with self.assertRaises(status.StatusError):
                    self.capture()

    def test_unknown_yaml_key_type_nesting_and_features_fail_closed(self):
        from mission_status_receipts import ReceiptError, read_receipt
        self.judgment("03-foundation", 1, "state", "accept")
        path = self.root / status.MISSION / "slices/03-foundation/proof/judgments/00000001.md"
        original = path.read_text()
        variants = [original.replace("version: 1", "version: true"),
                    original.replace("version: 1", "version: 1\nunexpected: data"),
                    original.replace("subject:\n", "subject:\n  extra: nested\n"),
                    original.replace('reason: "Retained judgment."', "reason: |-\n  Retained judgment."),
                    original.replace('reason: "Retained judgment."', "reason: &anchor text"),
                    original.replace('reason: "Retained judgment."', "reason: *anchor"),
                    original.replace('reason: "Retained judgment."', "reason: !!str text"),
                    original.replace("evidence:\n", "evidence: {}\n")]
        for text in variants:
            with self.subTest(text=text):
                self.write(path, text)
                with self.assertRaises((ReceiptError, ValueError)):
                    read_receipt(path, str(status.MISSION / "slices/03-foundation"))

    def test_real_slice03_rig_receipts_have_exact_content_hashes(self):
        # Copy actual committed rig receipts, including wrapped plain/quoted reasons,
        # rather than using invented IDs as proof that the hash algorithm agrees.
        source = SCRIPT.resolve().parents[2] / status.MISSION / "slices/03-foundation/proof/judgments"
        target = self.root / status.MISSION / "slices/03-foundation/proof/judgments"
        target.mkdir(parents=True, exist_ok=True)
        for sequence in range(1, 5):
            shutil.copyfile(source / f"{sequence:08d}.md", target / f"{sequence:08d}.md")
        self.assertEqual(status.judgment_states(self.root, "03-foundation"), {
            "item-b86e878d135a517807cb": "accepted",
            "item-40e82c6894ea86a97e91": "rejected",
            "item-cf9268f90e98b3fa455c": "withdrawn"})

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
