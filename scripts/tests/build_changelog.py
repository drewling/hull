#!/usr/bin/env python3
"""Keep release-note HTML generation safe for hostile changelog text."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
import json
from pathlib import Path
import re
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]
LOADER = SourceFileLoader("build_changelog", str(ROOT / "scripts/build-changelog"))
SPEC = spec_from_loader(LOADER.name, LOADER)
build_changelog = module_from_spec(SPEC)
LOADER.exec_module(build_changelog)


class BuildChangelogTests(unittest.TestCase):
    def test_pages_download_selector_flattens_pages_and_requires_release_assets(self):
        workflow = (ROOT / ".github/workflows/pages.yml").read_text()
        selector = re.search(r"tag=\$\(jq -sr '(.*?)' \"\$RUNNER_TEMP/releases.json\"\)", workflow, re.DOTALL)
        self.assertIsNotNone(selector)
        download = "https://github.com/drewling/hull/releases/download/"
        pages = [
            [{"tag_name": "v0.1.1-beta.31", "draft": False, "assets": [
                {"name": "Hull-v0.1.1-beta.31-macos-arm64.zip", "browser_download_url": download + "v0.1.1-beta.31/Hull-v0.1.1-beta.31-macos-arm64.zip"},
                {"name": "SHA256SUMS.txt", "browser_download_url": download + "v0.1.1-beta.31/SHA256SUMS.txt"},
            ]}],
            [
                {"tag_name": "v0.1.1-beta.32", "draft": False, "assets": [
                    {"name": "Hull-v0.1.1-beta.32-macos-arm64.zip", "browser_download_url": "https://example.invalid/archive.zip"},
                    {"name": "SHA256SUMS.txt", "browser_download_url": download + "v0.1.1-beta.32/SHA256SUMS.txt"},
                ]},
                {"tag_name": "v0.1.1-beta.33", "draft": False, "assets": [
                    {"name": "Hull-v0.1.1-beta.33-macos-arm64.zip", "browser_download_url": download + "v0.1.1-beta.33/Hull-v0.1.1-beta.33-macos-arm64.zip"},
                    {"name": "SHA256SUMS.txt", "browser_download_url": download + "v0.1.1-beta.33/SHA256SUMS.txt"},
                ]},
            ],
        ]
        result = subprocess.run(
            ["jq", "-sr", selector.group(1)],
            input="\n".join(json.dumps(page) for page in pages),
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(result.stdout.strip(), "v0.1.1-beta.33")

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
