#!/usr/bin/env python3
"""Validate a release tag and extract its reviewed changelog section."""
import re
import sys
from pathlib import Path


TAG = re.compile(
    r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    r"(?:-(?:(?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
    r"(?:\.(?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*))*))?\Z"
)
HEADING = re.compile(r"^##[ \t]+(?P<title>[^\r\n]+?)[ \t]*$", re.MULTILINE)


def main() -> None:
    if len(sys.argv) != 4:
        raise SystemExit("usage: release_validate.py vMAJOR.MINOR.PATCH[-PRERELEASE] CHANGELOG.md NOTES.md")
    tag, changelog_path, notes_path = sys.argv[1:]
    if not TAG.fullmatch(tag):
        raise SystemExit(f"Release tag is not SemVer: {tag}")
    version = tag[1:]
    changelog = Path(changelog_path).read_text(encoding="utf-8")
    changelog = re.sub(r"<!--.*?(?:-->|\Z)", "", changelog, flags=re.DOTALL)
    headings = list(HEADING.finditer(changelog))
    matches = [heading for heading in headings if heading.group("title") == f"[{version}]"]
    if len(matches) != 1:
        raise SystemExit(f"CHANGELOG.md must contain exactly one ## [{version}] section")
    heading = matches[0]
    following = next((item for item in headings if item.start() > heading.start()), None)
    notes = changelog[heading.end(): following.start() if following else len(changelog)].strip()
    visible = re.sub(r"(?m)^\s{0,3}#{1,6}\s+.*$", "", notes)
    if not any(character.isalnum() for character in visible):
        raise SystemExit(f"CHANGELOG.md section ## [{version}] needs human-readable release notes")
    Path(notes_path).write_text(notes + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
