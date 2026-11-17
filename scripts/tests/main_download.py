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


def run_long_codesign_verification(directory, package_script):
    start = package_script.index("verify_development_app() {")
    end = package_script.index("\n}", start) + 2
    verifier = package_script[start:end].replace("/usr/libexec/PlistBuddy", "plistbuddy")
    tools = Path(directory) / "sign-tools"
    tools.mkdir()
    codesign = tools / "codesign"
    codesign.write_text(
        "#!/usr/bin/env python3\n"
        "import sys\n"
        "if '--verify' in sys.argv:\n"
        "    raise SystemExit(0)\n"
        "if '-dv' in sys.argv:\n"
        "    print('Identifier=com.hull.desktop.app')\n"
        "    print('Authority=Apple Development: Hull Test (ABCDE)')\n"
        "    for _ in range(100_000): print('Verbose signer details that fill pipe buffers')\n"
        "    raise SystemExit(0)\n"
        "raise SystemExit(2)\n"
    )
    codesign.chmod(0o755)
    plistbuddy = tools / "plistbuddy"
    plistbuddy.write_text(chr(10).join(["#!/bin/sh", "echo com.hull.desktop.app", ""]))
    plistbuddy.chmod(0o755)
    app = Path(directory) / "Hull.app"
    executable = app / "Contents/MacOS/hull-app"
    executable.parent.mkdir(parents=True)
    executable.touch()
    env = dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}", TEST_APP=str(app))
    script = chr(10).join(["set -euo pipefail", verifier, 'verify_development_app "$TEST_APP"', ""])
    result = subprocess.run(["bash", "-c", script], env=env, text=True, capture_output=True)
    assert result.returncode == 0, f"long codesign verification failed (exit {result.returncode}): {result.stderr!r}"
    assert result.stdout == "" and result.stderr == "", "signature verification leaked details"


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


def setup_repository(root):
    root = Path(root)
    source, remote = root / "source", root / "remote.git"
    subprocess.run(["git", "init", "-q", str(source)], check=True)
    subprocess.run(["git", "init", "-q", "--bare", str(remote)], check=True)

    def git(*args):
        return subprocess.run(["git", *args], cwd=source, check=True,
                              capture_output=True, text=True).stdout.strip()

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
    return source, remote, git, first, second


def install_publish_gh(root):
    gh = Path(root) / "gh"
    gh.write_text('''#!/usr/bin/env python3
import hashlib, json, os, pathlib, sys
args = sys.argv[1:]
with open(os.environ["MOCK_CALLS"], "a") as calls:
    calls.write(json.dumps(args) + "\\n")
if args[:1] == ["api"]:
    for release in json.loads(pathlib.Path(os.environ["MOCK_RELEASES"]).read_text()):
        print(json.dumps(release))
    sys.exit(0)
if args[:2] == ["release", "download"]:
    directory = pathlib.Path(args[args.index("--dir") + 1])
    archive_name = f"Hull-dev-{os.environ['SOURCE_SHA']}-macos-arm64.zip"
    archive = b"verified existing archive"
    (directory / archive_name).write_bytes(archive)
    digest = hashlib.sha256(archive).hexdigest()
    if os.environ.get("MOCK_BAD_CHECKSUM") == "1":
        digest = "0" * 64
    (directory / "SHA256SUMS.txt").write_text(digest + "  " + archive_name + "\\n")
    sys.exit(0)
if args[:2] == ["release", "create"]:
    sys.exit(0)
sys.exit(1)
''')
    gh.chmod(0o755)
    return gh


def release_record(tag, source_sha, release_id=1):
    return {
        "id": release_id,
        "tag_name": tag,
        "body": f"## Development build\nSource commit: `{source_sha}`\n",
    }


def run_publish(root, source, source_sha, run_number, releases, attempt="1", bad_checksum=False):
    root = Path(root)
    release_file = root / "releases.json"
    release_file.write_text(json.dumps(releases))
    (root / "hull-curated-notes.md").write_text("")
    env = dict(
        os.environ,
        PATH=f"{root}:{os.environ['PATH']}",
        RUNNER_TEMP=str(root),
        GITHUB_REPOSITORY="example/hull",
        GITHUB_RUN_NUMBER=str(run_number),
        GITHUB_RUN_ID="441",
        GITHUB_RUN_ATTEMPT=attempt,
        SOURCE_SHA=source_sha,
        MOCK_CALLS=str(root / "calls"),
        MOCK_RELEASES=str(release_file),
        MOCK_BAD_CHECKSUM="1" if bad_checksum else "0",
    )
    return subprocess.run(
        ["bash", "-c", step_script("Publish without replacing releases")],
        cwd=source, env=env, capture_output=True, text=True,
    )


def call_log(root):
    path = Path(root) / "calls"
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line]


condition = publish_condition()
concurrency = re.search(
    r"(?m)^    concurrency:\n      group: (.+)\n      cancel-in-progress: (.+)$",
    WORKFLOW,
)
assert concurrency, "publish job must serialize by source SHA without canceling active runs"
concurrency_group, cancel_in_progress = concurrency.groups()
head_sha_expression = "${{ github.event.workflow_run.head_sha }}"
assert concurrency_group == f"main-download-{head_sha_expression}"
assert cancel_in_progress == "false"

same_sha_first_run = concurrency_group.replace(head_sha_expression, SHA)
same_sha_rerun = concurrency_group.replace(head_sha_expression, SHA)
different_sha = concurrency_group.replace(head_sha_expression, "f" * 40)
assert same_sha_first_run == same_sha_rerun
assert different_sha != same_sha_first_run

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
assert '[[ "$GITHUB_RUN_NUMBER" =~ ^[1-9][0-9]{0,5}$ ]]' in WORKFLOW
assert 'build_number=$(printf \'%06d\' "$GITHUB_RUN_NUMBER")' in WORKFLOW
assert 'release_tag="dev-$build_number"' in WORKFLOW
assert 'release_title="Development build #$build_number · $short_sha (not notarized)"' in WORKFLOW
assert 'archive="$RUNNER_TEMP/Hull-dev-$SOURCE_SHA-macos-arm64.zip"' in WORKFLOW
assert 'git tag -a "$release_tag" "$SOURCE_SHA" -m "Development build #$build_number"' in WORKFLOW
assert "gh api --paginate" in WORKFLOW and "Source commit: `{source_sha}`" in WORKFLOW
assert '[ "$(git rev-parse HEAD)" = "$SOURCE_SHA" ]' in WORKFLOW
assert 'shasum -a 256 "$(basename "$archive")" > SHA256SUMS.txt' in WORKFLOW
assert '(cd "$verify_dir" && shasum -a 256 -c SHA256SUMS.txt)' in WORKFLOW
assert 'scripts/sign-dev "$app"' in WORKFLOW
assert 'codesign --verify --deep --strict "$app_path"' in WORKFLOW
assert 'codesign --verify --strict "$app_path/Contents/MacOS/hull-app"' in WORKFLOW
assert '$1 == "Authority" && $2 ~ /^Apple Development:/ && !found' in WORKFLOW
assert 'codesign --force --sign -' not in WORKFLOW
package_script = step_script("Package a shared Apple Development-signed app")
with tempfile.TemporaryDirectory(prefix="hull-signature-sigpipe-") as directory:
    run_long_codesign_verification(directory, package_script)
assert package_script.index('scripts/sign-dev "$app"') < package_script.index('ditto -c -k')
assert 'ditto -x -k "$archive" "$verification_dir"' in package_script
assert 'verify_development_app "$verification_dir/Hull.app"' in package_script
assert "grep -Fq" not in package_script
assert " | grep " not in package_script and " | awk" not in package_script
assert '<<< "$app_details"' in package_script
assert '<<< "$executable_details"' in package_script
assert "END {if (found) print authority}" in package_script
publish_script = step_script("Publish without replacing releases")
assert "signed with an Apple Development identity" in publish_script
assert "ad-hoc" not in publish_script and "Developer ID" not in publish_script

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
    source, remote, git, first, second = setup_repository(root)
    install_publish_gh(root)
    result = run_publish(root, source, second, 58, [])
    assert result.returncode == 0, result.stderr
    refs = git("ls-remote", "--tags", "origin", "refs/tags/dev-000058", "refs/tags/dev-000058^{}").splitlines()
    ref_values = {line.split()[1]: line.split()[0] for line in refs}
    assert ref_values["refs/tags/dev-000058"]
    assert ref_values["refs/tags/dev-000058^{}"] == second
    assert git("cat-file", "-t", "refs/tags/dev-000058") == "tag"
    assert git("ls-remote", "origin", f"refs/tags/dev-{second}") == ""
    calls = call_log(root)
    create = [call for call in calls if call[:2] == ["release", "create"]]
    assert len(create) == 1
    assert create[0][2] == "dev-000058"
    assert "--verify-tag" in create[0] and "--prerelease" in create[0]
    assert create[0][create[0].index("--title") + 1] == f"Development build #000058 · {second[:12]} (not notarized)"
    assert f"Hull-dev-{second}-macos-arm64.zip" in " ".join(create[0])
    assert any(Path(argument).name == "SHA256SUMS.txt" for argument in create[0])
    notes = (root / "hull-main-release-notes.md").read_text()
    assert "Main download workflow run: [#000058](https://github.com/example/hull/actions/runs/441)." in notes
    assert second in notes and "Apple Development identity" in notes and "not notarized" in notes
    assert "ad-hoc" not in notes and "Developer ID" not in notes
    assert "older than current main" in notes
    assert "plain-language summary is not available" in notes
    assert f"/compare/{first}...{second}" in notes

with tempfile.TemporaryDirectory(prefix="hull-release-tag-collision-") as directory:
    root = Path(directory)
    source, remote, git, first, second = setup_repository(root)
    git("tag", "-a", "dev-000058", second, "-m", "occupied")
    git("push", "-q", "origin", "refs/tags/dev-000058")
    install_publish_gh(root)
    result = run_publish(root, source, first, 58, [])
    assert result.returncode != 0
    assert "different commit" in result.stderr
    assert call_log(root) == []
    assert git("ls-remote", "origin", f"refs/tags/dev-{first}") == ""

with tempfile.TemporaryDirectory(prefix="hull-release-rerun-") as directory:
    root = Path(directory)
    source, remote, git, first, second = setup_repository(root)
    git("tag", "-a", "dev-000057", first, "-m", "Development build #000057")
    git("push", "-q", "origin", "refs/tags/dev-000057")
    install_publish_gh(root)
    current_release = release_record("dev-000057", first, 57)
    retry = run_publish(root, source, first, 57, [current_release], attempt="2")
    assert retry.returncode == 0, retry.stderr
    assert "already exists under dev-000057" in retry.stdout
    duplicate_run = run_publish(root, source, first, 58, [current_release])
    assert duplicate_run.returncode == 0, duplicate_run.stderr
    assert "already exists under dev-000057" in duplicate_run.stdout
    assert not any(call[:2] == ["release", "create"] for call in call_log(root))
    assert git("ls-remote", "origin", "refs/tags/dev-000058") == ""

with tempfile.TemporaryDirectory(prefix="hull-release-legacy-idempotence-") as directory:
    root = Path(directory)
    source, remote, git, first, second = setup_repository(root)
    legacy_tag = f"dev-{first}"
    git("tag", legacy_tag, first)
    git("push", "-q", "origin", f"refs/tags/{legacy_tag}")
    install_publish_gh(root)
    result = run_publish(root, source, first, 58, [release_record(legacy_tag, first, 55)])
    assert result.returncode == 0, result.stderr
    assert f"already exists under {legacy_tag}" in result.stdout
    assert not any(call[:2] == ["release", "create"] for call in call_log(root))
    assert git("ls-remote", "origin", "refs/tags/dev-000058") == ""

with tempfile.TemporaryDirectory(prefix="hull-release-invalid-checksum-") as directory:
    root = Path(directory)
    source, remote, git, first, second = setup_repository(root)
    git("tag", "-a", "dev-000057", first, "-m", "Development build #000057")
    git("push", "-q", "origin", "refs/tags/dev-000057")
    install_publish_gh(root)
    result = run_publish(root, source, first, 58, [release_record("dev-000057", first, 57)], bad_checksum=True)
    assert result.returncode != 0
    assert not any(call[:2] == ["release", "create"] for call in call_log(root))
    assert git("ls-remote", "origin", "refs/tags/dev-000058") == ""

with tempfile.TemporaryDirectory(prefix="hull-release-invalid-run-number-") as directory:
    root = Path(directory)
    source, remote, git, first, second = setup_repository(root)
    install_publish_gh(root)
    result = run_publish(root, source, first, 1_000_000, [])
    assert result.returncode != 0
    assert "six-digit tag range" in result.stderr
    assert call_log(root) == []

print("PASS main download: trigger filters, per-source-SHA concurrency, chronological tag collision checks, commit idempotence, SHA asset names, long-output signing verification, Apple Development contract, notes, and checksum verification")
