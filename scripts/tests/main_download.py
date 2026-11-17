#!/usr/bin/env python3
"""Exercise the main-download gate and release contract without publishing."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import textwrap

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = (ROOT / ".github/workflows/main-download.yml").read_text(encoding="utf-8")
SHA = "0123456789abcdef0123456789abcdef01234567"

trigger = re.search(r"(?ms)^on:\n(?P<body>.*?)(?=^[^ \t]|\Z)", WORKFLOW)
assert trigger, "workflow trigger block is missing"
trigger_lines = [line for line in trigger.group("body").splitlines() if line]
assert trigger_lines == [
    "  workflow_run:",
    "    workflows: [Rust CI]",
    "    types: [completed]",
    "    branches: [main]",
], trigger_lines


def publish_condition():
    job = re.search(r"(?ms)^  publish:\s*\n(.*?)(?=^  [a-zA-Z0-9_-]+:|\Z)", WORKFLOW)
    assert job, "publish job is missing"
    condition = re.search(r"(?m)^    if:\s*(.+)$", job.group(1))
    assert condition, "publish job must be gated before runner allocation"
    return condition.group(1)


def condition_matches(expression, context):
    """Evaluate the workflow's deliberately small equality-and gate subset."""
    for comparison in expression.split("&&"):
        left, separator, right = comparison.partition("==")
        assert separator, f"unsupported publish condition: {comparison}"
        left, right = left.strip(), right.strip()
        assert left in context, f"unknown workflow value: {left}"
        if right.startswith("'") and right.endswith("'"):
            expected = right[1:-1]
        else:
            assert right in context, f"unknown workflow value: {right}"
            expected = context[right]
        if context[left] != expected:
            return False
    return True


def step_script(name):
    step = WORKFLOW.split(f"      - name: {name}\n", 1)[1]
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


condition = publish_condition()
same_repository = "example/hull"
for values, expected in [
    ({"event": "push", "head": same_repository, "repository": same_repository,
      "conclusion": "success"}, True),
    ({"event": "push", "head": same_repository, "repository": same_repository,
      "conclusion": "failure"}, False),
    ({"event": "push", "head": same_repository, "repository": same_repository,
      "conclusion": "cancelled"}, False),
    ({"event": "pull_request", "head": same_repository, "repository": same_repository,
      "conclusion": "success"}, False),
    ({"event": "push", "head": "fork/hull", "repository": same_repository,
      "conclusion": "success"}, False),
]:
    context = {
        "github.event.workflow_run.event": values["event"],
        "github.event.workflow_run.head_repository.full_name": values["head"],
        "github.repository": values["repository"],
        "github.event.workflow_run.conclusion": values["conclusion"],
    }
    assert condition_matches(condition, context) is expected, values

assert "skipped rather than failed" in WORKFLOW
assert "CI_CONCLUSION" not in WORKFLOW
assert "Require successful Rust CI" not in WORKFLOW
assert "SOURCE_SHA: ${{ github.event.workflow_run.head_sha }}" in WORKFLOW
assert "ref: ${{ github.event.workflow_run.head_sha }}" in WORKFLOW
assert "build_number=$(printf '%06d' \"$GITHUB_RUN_NUMBER\")" in WORKFLOW
assert 'release_title="Development build #$build_number · $short_sha (not notarized)"' in WORKFLOW
assert 'tag="dev-$SOURCE_SHA"' in WORKFLOW
assert 'archive="$RUNNER_TEMP/Hull-dev-$SOURCE_SHA-macos-arm64.zip"' in WORKFLOW
assert '[ "$(git rev-parse HEAD)" = "$SOURCE_SHA" ]' in WORKFLOW
assert 'shasum -a 256 "$(basename "$archive")" > SHA256SUMS.txt' in WORKFLOW
assert '(cd "$verify_dir" && shasum -a 256 -c SHA256SUMS.txt)' in WORKFLOW

with tempfile.TemporaryDirectory(prefix="hull-release-notes-") as directory:
    body = "## What changed\n### Fixed\n- Questions continue after an answer.\n## Show it\nTests\n"
    assert run_notes(directory, [pull(body)]) == "### Fixed\n- Questions continue after an answer.\n"
    assert run_notes(directory, [pull("## What changed\nInternal details only.\n")]) == ""
    assert run_notes(directory, [pull(body, "a" * 40)]) == ""
    assert run_notes(directory, [pull(body), pull(body)]) == ""
    assert run_notes(directory, [pull("## What changed\n### Fixed\nNot a bullet.\n")]) == ""
    assert run_notes(directory, [{"merge_commit_sha": SHA, "merged_at": None, "body": body}]) == ""
    assert run_notes(directory, [pull("## What changed\n### Fixed\n" + "- item\n" * 9)]) == ""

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
               GITHUB_REPOSITORY="example/hull", GITHUB_RUN_NUMBER="42", GITHUB_RUN_ID="441",
               MOCK_CALLS=str(root / "calls"))
    script = step_script("Publish without replacing releases")
    result = subprocess.run(["bash", "-c", script], cwd=source,
                            env=dict(env, SOURCE_SHA=first), capture_output=True, text=True)
    assert result.returncode != 0 and not (root / "calls").exists()
    subprocess.run(["bash", "-c", script], cwd=source, env=dict(env, SOURCE_SHA=second), check=True)
    assert git("ls-remote", "origin", f"refs/tags/dev-{second}").split()[0] == second
    call = (root / "calls").read_text()
    assert "--verify-tag" in call and "--prerelease" in call
    assert f"--title Development build #000042 · {second[:12]} (not notarized)" in call
    assert f"Hull-dev-{second}-macos-arm64.zip" in call and "SHA256SUMS.txt" in call
    notes = (root / "hull-main-release-notes.md").read_text()
    assert "Main download workflow run: [#000042](https://github.com/example/hull/actions/runs/441)." in notes
    assert second in notes and "not notarized" in notes and "older than current main" in notes
    assert "plain-language summary is not available" in notes
    assert f"/compare/{first}...{second}" in notes

with tempfile.TemporaryDirectory(prefix="hull-release-rerun-") as directory:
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
    (source / "file").write_text("existing")
    git("add", "file")
    git("commit", "-qm", "existing release")
    source_sha = git("rev-parse", "HEAD")
    git("tag", f"dev-{source_sha}", source_sha)
    git("push", "-q", "origin", f"refs/tags/dev-{source_sha}")
    gh = root / "gh"
    gh.write_text('''#!/usr/bin/env python3
import hashlib, os, pathlib, sys
args = sys.argv[1:]
with open(os.environ["MOCK_CALLS"], "a") as calls:
    calls.write(" ".join(args) + "\\n")
if args[:2] == ["release", "view"]:
    sys.exit(0)
if args[:2] == ["release", "download"]:
    directory = pathlib.Path(args[args.index("--dir") + 1])
    name = f"Hull-dev-{os.environ['SOURCE_SHA']}-macos-arm64.zip"
    data = b"existing archive"
    (directory / name).write_bytes(data)
    (directory / "SHA256SUMS.txt").write_text(hashlib.sha256(data).hexdigest() + "  " + name + "\\n")
    sys.exit(0)
sys.exit(0)
''')
    gh.chmod(0o755)
    (root / "hull-curated-notes.md").write_text("")
    env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", RUNNER_TEMP=str(root),
               GITHUB_REPOSITORY="example/hull", GITHUB_RUN_NUMBER="42", GITHUB_RUN_ID="441",
               GITHUB_RUN_ATTEMPT="2", SOURCE_SHA=source_sha, MOCK_CALLS=str(root / "calls"))
    result = subprocess.run(["bash", "-c", step_script("Publish without replacing releases")],
                            cwd=source, env=env, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    assert "already exists with a valid checksum" in result.stdout
    assert "release create" not in (root / "calls").read_text()
print("PASS main download: trigger filters, release order/title, stable SHA URLs, notes, tags and rerun checksum guard")
