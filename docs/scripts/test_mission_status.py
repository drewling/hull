#!/usr/bin/env python3
"""Small, manually run checks for the merger's status script, not a CI gate."""
import importlib.machinery
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("mission-status")
loader = importlib.machinery.SourceFileLoader("mission_status", str(SCRIPT))
spec = importlib.util.spec_from_loader(loader.name, loader)
status = importlib.util.module_from_spec(spec)
loader.exec_module(status)


class MissionStatusTests(unittest.TestCase):
    def test_only_accepted_boxes_are_ticked(self):
        text = "## Proof contract\n- [x] Retain state.\n\n## Other\n- [ ] Manual note.\n"
        for state in ("accepted", "pending", "rejected", "withdrawn", "unknown"):
            result = status.set_boxes(text, [{"text": "Retain state.", "state": state}])
            self.assertIn("[x] Retain" if state == "accepted" else "[ ] Retain", result)
            self.assertTrue(result.endswith("## Other\n- [ ] Manual note.\n"))

    def test_generated_block_preserves_narrative_and_is_idempotent(self):
        narrative = "# Progress\n\nOwner note.  \n"
        once = status.block(narrative, "Current state")
        self.assertTrue(once.startswith("# Progress\n"))
        self.assertTrue(once.endswith("\nOwner note.  \n"))
        self.assertEqual(status.block(once, "Current state"), once)

    def test_multiline_proof_text(self):
        text = "## Proof contract\n- [ ] A long\n  promise.\n"
        self.assertIn("[x] A long", status.set_boxes(text, [{"text": "A long promise.", "state": "accepted"}]))

    def test_plan_reads_tasks_not_notes_and_missing_plan_is_explicit(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / status.MISSION / "slices/03-foundation/PLAN.md"
            path.parent.mkdir(parents=True)
            path.write_text("| ID / wave | Work |\n|---|---|\n| F5c / 1 | Recovery |\n\n"
                            "| Reference | Notes |\n|---|---|\n| F9 | Not a task |\n")
            self.assertEqual(status.plan(root, "03-foundation")["ids"], ["F5c"])
            self.assertIsNone(status.plan(root, "07-autonomy"))

    def test_latest_item_verdict_matches_captured_state(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home = root / status.MISSION / "slices/03-foundation/proof/judgments"
            home.mkdir(parents=True)
            for sequence, verdict in enumerate(("accept", "withdraw"), 1):
                (home / f"{sequence:08d}.md").write_text(f"---\nitemId: item-a\nverdict: {verdict}\n---\n")
            slices = {"03-foundation": {"items": [{"id": "item-a", "state": "withdrawn"}]}}
            status.validate_judgment_states(root, slices)
            slices["03-foundation"]["items"][0]["state"] = "accepted"
            with self.assertRaises(status.StatusError):
                status.validate_judgment_states(root, slices)


if __name__ == "__main__":
    unittest.main()
