#!/usr/bin/env python3
"""Keep release-note HTML generation safe for hostile changelog text."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
LOADER = SourceFileLoader("build_changelog", str(ROOT / "scripts/build-changelog"))
SPEC = spec_from_loader(LOADER.name, LOADER)
build_changelog = module_from_spec(SPEC)
LOADER.exec_module(build_changelog)


class BuildChangelogTests(unittest.TestCase):
    def test_links_escape_attribute_quotes(self):
        note = '[read](https://example.invalid/?q="onmouseover="alert)'
        self.assertEqual(
            build_changelog.inline(note),
            '<a href="https://example.invalid/?q=&quot;onmouseover=&quot;alert">read</a>',
        )

    def test_rejects_non_version_release_headings(self):
        changelog = '## v1.2.3" onmouseover="alert(1) (2026-12-09)\n\n### New\n\n- Nope\n'
        self.assertEqual(build_changelog.release_sections(changelog, set(), True), [])


if __name__ == "__main__":
    unittest.main()
