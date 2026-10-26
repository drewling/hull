from __future__ import annotations

import os
import tempfile
import time
import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from prune_cargo_deps import prune_cargo_deps


class PruneCargoDepsTests(unittest.TestCase):
    def test_pruning_requires_oversized_directory_and_preserves_recent_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            deps = Path(temporary) / "deps"
            deps.mkdir()
            stale = deps / "stale.o"
            recent = deps / "recent.rlib"
            stale.write_bytes(b"old object")
            recent.write_bytes(b"recent library")
            now = time.time()
            os.utime(stale, (now - 3 * 60 * 60, now - 3 * 60 * 60))
            os.utime(recent, (now - 60, now - 60))

            below_limit = prune_cargo_deps(
                deps,
                now=now,
                max_deps_bytes=1_000_000,
            )
            self.assertEqual(below_limit.removed_files, 0)
            self.assertTrue(stale.exists())

            result = prune_cargo_deps(deps, now=now, max_deps_bytes=1)
            self.assertEqual(result.removed_files, 1)
            self.assertEqual(result.removed_bytes, len(b"old object"))
            self.assertFalse(stale.exists())
            self.assertTrue(recent.exists())

    def test_pruning_leaves_symlinks_and_non_stale_files_untouched(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            deps = root / "deps"
            nested = deps / "nested"
            nested.mkdir(parents=True)
            target = root / "outside.o"
            target.write_bytes(b"outside")
            link = nested / "linked.o"
            link.symlink_to(target)
            old = nested / "old.rmeta"
            old.write_bytes(b"stale")
            fresh = nested / "fresh.o"
            fresh.write_bytes(b"fresh")
            now = time.time()
            os.utime(target, (now - 3 * 60 * 60, now - 3 * 60 * 60))
            os.utime(old, (now - 3 * 60 * 60, now - 3 * 60 * 60))

            result = prune_cargo_deps(deps, now=now, max_deps_bytes=0)

            self.assertEqual(result.removed_files, 1)
            self.assertTrue(target.exists())
            self.assertTrue(link.is_symlink())
            self.assertFalse(old.exists())
            self.assertTrue(fresh.exists())


if __name__ == "__main__":
    unittest.main()
