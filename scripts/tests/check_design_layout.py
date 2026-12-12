#!/usr/bin/env python3
"""Protect the FigCraft section collision check."""
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import check_design_layout as layout


def section(node_id, x, y, width=100, height=100):
    return {"id": node_id, "name": f"S{node_id}", "x": x, "y": y, "width": width, "height": height}


class CollisionTests(unittest.TestCase):
    def test_moving_a_section_over_another_is_reported(self):
        apart = {"05": [section(1, 0, 0), section(2, 0, 200)]}
        moved = {"05": [section(1, 0, 0), section(2, 0, 20)]}
        self.assertEqual(layout.violations(apart, {}), [])
        self.assertEqual([(page, a["id"], b["id"], area) for page, a, b, area in layout.violations(moved, {})], [("05", 1, 2, 8000.0)])

    def test_touching_and_hairline_overlaps_pass(self):
        pages = {"05": [section(1, 0, 0), section(2, 100, 0), section(3, 0, 95)]}
        self.assertEqual(layout.violations(pages, {}), [])

    def test_listed_debt_passes_until_it_worsens(self):
        allowed = {("05", 1, 2): 8000.0}
        self.assertEqual(layout.violations({"05": [section(1, 0, 0), section(2, 0, 20)]}, allowed), [])
        self.assertEqual(len(layout.violations({"05": [section(1, 0, 0), section(2, 0, 10)]}, allowed)), 1)

    def test_baseline_ignores_comments_and_id_order(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "baseline.tsv")
            path.write_text("# note\n05\t2\t1\t8000\tOverlay\n")
            self.assertEqual(layout.read_baseline(path), {("05", 1, 2): 8000.0})


if __name__ == "__main__":
    unittest.main()
