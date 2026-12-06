#!/usr/bin/env python3
"""Exercise the same changelog policy embedded in the GitHub workflow."""
from pathlib import Path
import subprocess
import tempfile
import textwrap


ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = (ROOT / ".github/workflows/changelog.yml").read_text(encoding="utf-8")
POLICY = textwrap.dedent(WORKFLOW.split("        run: |\n", 1)[1])


class Repository:
    def __init__(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.git("init", "-q")
        self.git("config", "user.name", "CI test")
        self.git("config", "user.email", "ci@example.invalid")

    def git(self, *arguments):
        return subprocess.run(("git", *arguments), cwd=self.root, check=True, capture_output=True, text=True).stdout.strip()

    def write(self, path, text):
        destination = self.root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(text, encoding="utf-8")

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-m", message)
        return self.git("rev-parse", "HEAD")

    def check(self):
        return subprocess.run(("python3", "-c", POLICY), cwd=self.root, capture_output=True, text=True)

    def close(self):
        self.temporary.cleanup()


def expect_failure(repository):
    result = repository.check()
    assert result.returncode != 0, "expected changelog gate failure"


repository = Repository()
try:
    changelog = "# Changelog\n\n## [Unreleased]\n\n- Existing feature.\n"
    repository.write("CHANGELOG.md", changelog)
    repository.write("crates/app/src/lib.rs", "pub fn app() {}\n")
    base = repository.commit("base")

    repository.write("docs/guide.md", "# Guide\n")
    repository.commit("docs")
    assert repository.check().returncode == 0

    repository.git("reset", "--hard", base)
    repository.write("crates/app/src/lib.rs", "pub fn changed() {}\n")
    repository.commit("product without note")
    expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("crates/app/src/lib.rs", "pub fn changed() {}\n")
    repository.write("CHANGELOG.md", changelog + "- New feature.\n")
    repository.commit("product with note")
    assert repository.check().returncode == 0

    for hidden in ("<!--\n- Hidden feature.\n-->\n", "<!--\n- Hidden feature.\n", "- ...\n"):
        repository.git("reset", "--hard", base)
        repository.write("crates/app/src/lib.rs", "pub fn changed() {}\n")
        repository.write("CHANGELOG.md", changelog + hidden)
        repository.commit("no visible note")
        expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n## [0.1.0]\n\n- Existing feature.\n")
    repository.commit("release preparation")
    assert repository.check().returncode == 0

    repository.git("reset", "--hard", base)
    repository.write("crates/app/src/lib.rs", "pub fn changed() {}\n")
    repository.write("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n## [0.1.0]\n\n- Existing feature.\n")
    repository.commit("mixed release")
    expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("crates/app/src/lib.rs", "pub fn changed() {}\n")
    repository.write("CHANGELOG.md", changelog + "\n## [0.1.0]\n\n- Older release addition.\n")
    repository.commit("product with older release note")
    expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("crates/app/src/tests.rs", "#[test] fn works() {}\n")
    repository.commit("test module")
    assert repository.check().returncode == 0

    repository.git("reset", "--hard", base)
    repository.write("docs/.keep", "")
    repository.git("mv", "crates/app/src/lib.rs", "docs/moved.md")
    repository.commit("rename product file")
    expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("scripts/macos/Info.plist", "<plist/>\n")
    repository.commit("shipped asset")
    expect_failure(repository)

    repository.git("reset", "--hard", base)
    repository.write("CHANGELOG.md", changelog + "\n## [Unreleased]\n\n- Duplicate.\n")
    repository.commit("duplicate unreleased")
    expect_failure(repository)
finally:
    repository.close()

print("PASS changelog gate")
