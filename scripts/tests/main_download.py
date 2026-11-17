#!/usr/bin/env python3
"""Exercise release-note selection in the main-download workflow without publishing."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap

ROOT = Path(__file__).resolve().parents[2]
SHA = "0123456789abcdef0123456789abcdef01234567"


def step_script(name):
    workflow = (ROOT / ".github/workflows/main-download.yml").read_text()
    step = workflow.split(f"      - name: {name}\n", 1)[1]
    run = step.split("        run: |\n", 1)[1].split("\n      - name:", 1)[0]
    return textwrap.dedent(run)


def run_notes(directory, pulls):
    directory = Path(directory)
    (directory / "pulls.json").write_text(json.dumps(pulls))
    gh = directory / "gh"
    gh.write_text('#!/usr/bin/env python3\nimport os, sys\nsys.stdout.write(open(os.environ["MOCK_PULLS"]).read())\n')
    gh.chmod(0o755)
    env = dict(os.environ, PATH=f"{directory}:{os.environ['PATH']}", SOURCE_SHA=SHA,
               GITHUB_REPOSITORY="example/hull", RUNNER_TEMP=str(directory),
               MOCK_PULLS=str(directory / "pulls.json"))
    subprocess.run(["bash", "-eu", "-c", step_script("Read merged release notes")], env=env, check=True)
    return (directory / "hull-curated-notes.md").read_text()


def pull(body, sha=SHA):
    return {"merge_commit_sha": sha, "merged_at": "2026-01-01", "body": body}


with tempfile.TemporaryDirectory(prefix="hull-release-notes-") as directory:
    body = "## What changed\n### Fixed\n- Questions continue after an answer.\n## Show it\nTests\n"
    assert run_notes(directory, [pull(body)]) == "### Fixed\n- Questions continue after an answer.\n"
    assert run_notes(directory, [pull("## What changed\nInternal details only.\n")]) == ""
    assert run_notes(directory, [pull(body, "a" * 40)]) == ""
    assert run_notes(directory, [pull(body), pull(body)]) == ""
    assert run_notes(directory, [pull("## What changed\n### Fixed\nNot a bullet.\n")]) == ""
    assert run_notes(directory, [{"merge_commit_sha": SHA, "merged_at": None, "body": body}]) == ""
    assert run_notes(directory, [pull("## What changed\n### Fixed\n" + "- item\n" * 9)]) == ""
    gate = step_script("Require successful Rust CI")
    for conclusion in ("failure", "cancelled"):
        result = subprocess.run(["bash", "-c", gate], env=dict(os.environ, CI_CONCLUSION=conclusion),
                                capture_output=True, text=True)
        assert result.returncode != 0
    subprocess.run(["bash", "-c", gate], env=dict(os.environ, CI_CONCLUSION="success"), check=True)

with tempfile.TemporaryDirectory(prefix="hull-release-tags-") as directory:
    root = Path(directory)
    source, remote = root / "source", root / "remote.git"
    subprocess.run(["git", "init", "-q", str(source)], check=True)
    subprocess.run(["git", "init", "-q", "--bare", str(remote)], check=True)
    def git(*args):
        return subprocess.run(["git", *args], cwd=source, check=True, capture_output=True, text=True).stdout.strip()
    git("config", "user.name", "Hull test")
    git("config", "user.email", "test@example.invalid")
    git("config", "commit.gpgsign", "false")
    git("config", "core.hooksPath", "/dev/null")
    git("remote", "add", "origin", str(remote))
    (source / "file").write_text("first")
    git("add", "file")
    git("commit", "-qm", "first")
    first = git("rev-parse", "HEAD")
    (source / "file").write_text("second")
    git("commit", "-qam", "second")
    second = git("rev-parse", "HEAD")
    git("tag", f"dev-{first}", second)
    git("push", "-q", "origin", f"refs/tags/dev-{first}")
    gh = root / "gh"
    gh.write_text('#!/usr/bin/env python3\nimport os,sys\nif sys.argv[1:3] == ["release", "view"]: sys.exit(1)\nopen(os.environ["MOCK_CALLS"], "w").write(" ".join(sys.argv[1:]))\n')
    gh.chmod(0o755)
    (root / "hull-curated-notes.md").write_text("")
    env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", RUNNER_TEMP=str(root),
               GITHUB_REPOSITORY="example/hull", MOCK_CALLS=str(root / "calls"))
    script = step_script("Publish without replacing releases")
    result = subprocess.run(["bash", "-c", script], cwd=source,
                            env=dict(env, SOURCE_SHA=first), capture_output=True, text=True)
    assert result.returncode != 0 and not (root / "calls").exists()
    subprocess.run(["bash", "-c", script], cwd=source, env=dict(env, SOURCE_SHA=second), check=True)
    assert git("ls-remote", "origin", f"refs/tags/dev-{second}").split()[0] == second
    call = (root / "calls").read_text()
    assert "--verify-tag" in call and "--prerelease" in call
    notes = (root / "hull-main-release-notes.md").read_text()
    assert second in notes and "not notarized" in notes and "older than current main" in notes
    assert "plain-language summary is not available" in notes
    assert f"/compare/{first}...{second}" in notes
print("PASS main download: CI gate, release notes, immutable tag checks")
