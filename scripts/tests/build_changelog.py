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

    def test_names_keep_version_links_and_tag_filtering(self):
        notes = "## v1.2.4 (2026-12-10) — Special Delivery\n## v1.2.3 (2026-12-09)\n"
        sections = build_changelog.release_sections(notes, {"v1.2.3"})
        self.assertEqual([(v, name) for v, _, name, _ in sections], [("v1.2.3", "")])
        self.assertEqual(build_changelog.release_sections(notes, set(), True)[0][2], "Special Delivery")

    def test_rejects_non_version_release_headings(self):
        changelog = "## v1.2.3~preview (2026-12-09)\n\n### New\n\n- Nope\n"
        self.assertEqual(build_changelog.release_sections(changelog, set(), True), [])

    def test_section_reuses_the_pages_heading_rules(self):
        changelog = "## v1.2.3 (2026-12-09) — A title\n\n### Fixed\n\n- A fix\n"
        version, _, title, body = build_changelog.section(changelog, "v1.2.3")
        self.assertEqual((version, title), ("v1.2.3", "A title"))
        self.assertIn("- A fix", body)
        with self.assertRaises(ValueError):
            build_changelog.section("## v1.2.3\n", "v1.2.3")


if __name__ == "__main__":
    unittest.main()
