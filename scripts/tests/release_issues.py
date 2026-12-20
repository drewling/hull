#!/usr/bin/env python3
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
LOADER = SourceFileLoader("release_issues", str(ROOT / "scripts/release-issues"))
SPEC = spec_from_loader(LOADER.name, LOADER)
release_issues = module_from_spec(SPEC)
LOADER.exec_module(release_issues)


class ReleaseIssuesTests(unittest.TestCase):
    def test_accepts_the_reviewed_issue_list_or_none(self):
        self.assertEqual(release_issues.numbers("Issues: #12, #34"), [12, 34])
        self.assertEqual(release_issues.numbers("Issues: none"), [])

    def test_rejects_missing_malformed_and_repeated_lists(self):
        for body in ("", "Issues: #12, garbage", "Issues: none #12", "Issues: #12, #12"):
            with self.subTest(body=body), self.assertRaises(ValueError):
                release_issues.numbers(body)


if __name__ == "__main__":
    unittest.main()
