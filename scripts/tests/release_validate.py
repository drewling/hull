#!/usr/bin/env python3
"""Exercise release tag and changelog validation without publishing."""
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
VALIDATOR = ROOT / "scripts/release_validate.py"
WORKFLOW = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")


def validate(directory: Path, tag: str, changelog: str) -> subprocess.CompletedProcess[str]:
    source = directory / "CHANGELOG.md"
    notes = directory / "notes.md"
    source.write_text(changelog, encoding="utf-8")
    return subprocess.run(["python3", str(VALIDATOR), tag, str(source), str(notes)], capture_output=True, text=True)


with tempfile.TemporaryDirectory(prefix="hull-release-validation-") as temporary:
    directory = Path(temporary)
    changelog = "## [Unreleased]\n\n## [0.2.0-alpha.1]\n\n- Reviewed change.\n\n## [0.1.0]\n\n- Earlier change.\n"
    result = validate(directory, "v0.2.0-alpha.1", changelog)
    assert result.returncode == 0, result.stderr
    assert (directory / "notes.md").read_text(encoding="utf-8") == "- Reviewed change.\n"
    for empty in ("<!--\n## [0.2.0]\n- Hidden note.\n-->", "## [0.2.0]\n\n## Install\n- Other section."):
        assert validate(directory, "v0.2.0", empty).returncode != 0
    for tag in ("0.2.0", "v02.2.0", "v0.2.0-01", "v0.2.0+build.1"):
        result = validate(directory, tag, changelog)
        assert result.returncode != 0, tag
    result = validate(directory, "v0.2.0", "## [Unreleased]\n\n## [0.2.0]\n\n### Fixed\n<!-- no notes -->\n")
    assert result.returncode != 0 and "human-readable" in result.stderr
    result = validate(directory, "v0.2.0", "## [0.2.0]\n\n---\n")
    assert result.returncode != 0 and "human-readable" in result.stderr
    result = validate(directory, "v0.2.0", "## [0.2.0]\n\n- First.\n\n## [0.2.0]\n\n- Second.\n")
    assert result.returncode != 0 and "exactly one" in result.stderr

assert "if: github.ref == 'refs/heads/main'" in WORKFLOW
assert "ref: ${{ github.sha }}" in WORKFLOW
assert "fetch-depth: 0" in WORKFLOW
assert "git -c credential.helper= -c 'credential.helper=!gh auth git-credential' fetch --force --tags origin '+refs/heads/main:refs/remotes/origin/main'" in WORKFLOW
assert "source_sha=$(git rev-parse \"refs/tags/$TAG^{commit}\")" in WORKFLOW
assert '[[ "$version" =~ ^[0-9]+\\.[0-9]+\\.[0-9]+-alpha\\.(0|[1-9][0-9]*)$ ]]' in WORKFLOW
assert '"${tag_peeled:-$tag_ref}" = "$SOURCE_SHA"' in WORKFLOW
