#!/usr/bin/env python3
"""Fail when top-level sections on numbered FigCraft pages newly overlap.

Exporting a frame by ID ignores where its section sits, so sections can be dragged over each other while every
registered preview stays identical. This reads page coordinates with FigCraft's CLI and compares the overlaps with
docs/design/layout-baseline.tsv, which lists intentional overlays and existing debt (page, ids, overlap area, reason).
A pair that is not listed, or that overlaps more than its listed area, fails. Overlaps of 5 units or less are ignored.
"""
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

FC = "/Applications/FigCraft.app/Contents/MacOS/figcraft-cli"
TOLERANCE = 5.0
NUMBERED_PAGE = re.compile(r"^\d\d · ")


def overlaps(nodes, tolerance=TOLERANCE):
    """Pairs of (a, b, area) for nodes whose boxes overlap by more than the tolerance on both axes."""
    found = []
    for i, a in enumerate(nodes):
        for b in nodes[i + 1 :]:
            w = min(a["x"] + a["width"], b["x"] + b["width"]) - max(a["x"], b["x"])
            h = min(a["y"] + a["height"], b["y"] + b["height"]) - max(a["y"], b["y"])
            if w > tolerance and h > tolerance:
                found.append((a, b, w * h))
    return found


def read_baseline(path):
    allowed = {}
    if path.exists():
        for line in path.read_text().splitlines():
            if line and not line.startswith("#"):
                page, first, second, area, _reason = line.split("\t", 4)
                allowed[(page, *sorted((int(first), int(second))))] = float(area)
    return allowed


def violations(pages, allowed):
    """Overlapping pairs that the baseline does not allow, as (page, a, b, area)."""
    bad = []
    for page, nodes in pages.items():
        for a, b, area in overlaps(nodes):
            limit = allowed.get((page, *sorted((a["id"], b["id"]))))
            if limit is None or area > limit:
                bad.append((page, a, b, area))
    return bad


def scan(design):
    """Visible top-level sections of each numbered page, with page coordinates."""
    info = json.loads(subprocess.run([FC, "info", "--json", design], check=True, capture_output=True, text=True).stdout)
    ids = {
        frame["id"]: page["name"]
        for page in info["pages"]
        if NUMBERED_PAGE.match(page["name"])
        for frame in page["frames"]
        if frame["type"] == "SECTION"
    }
    with tempfile.TemporaryDirectory() as scratch:
        script = Path(scratch, "bounds.json")
        script.write_text(json.dumps([{"command": "node.get", "params": {"id": i, "fields": ["name", "visible", "absoluteBounds"]}} for i in ids]))
        run = subprocess.run([FC, "run", "--strict", "--in", design, "--out", str(Path(scratch, "out.figcraft")), str(script)], check=True, capture_output=True, text=True)
    pages = {}
    for node_id, line in zip(ids, run.stdout.splitlines()):
        node = json.loads(line)["result"]
        if node.get("visible", True):
            box = node["absoluteBounds"]
            pages.setdefault(ids[node_id], []).append({"id": node_id, "name": node["name"], "x": box["x"], "y": box["y"], "width": box["width"], "height": box["height"]})
    return pages


def main(argv):
    design = argv[1] if len(argv) > 1 else "docs/design/product.figcraft"
    baseline = Path(argv[2] if len(argv) > 2 else "docs/design/layout-baseline.tsv")
    pages = scan(design)
    bad = violations(pages, read_baseline(baseline))
    for page, a, b, area in bad:
        print(f"{page}: sections '{a['name']}' ({a['id']}) and '{b['name']}' ({b['id']}) overlap by {area:.0f} sq units", file=sys.stderr)
    if bad:
        print(f"Move the sections apart, or list an intentional overlay in {baseline} with its reason.", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
