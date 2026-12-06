#!/usr/bin/env python3
"""Reuse exact green main candidates or classify docs against a fully green tree."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

REPOSITORY = "tayoonabule/hull"
JOB_NAME = "fmt, clippy, test"
REQUIRED_STEPS = (
    "Check out source",
    "Install Rust (rust-toolchain.toml)",
    "Check formatting",
    "Run Clippy",
    "Quality ratchet",
    "Run tests",
)
ROOT_DOCUMENTS = {"README.md", "CHANGELOG.md", "AGENTS.md", "CLAUDE.md", "GOAL.md", "DECISIONS.md"}
SHA_PATTERN = re.compile(r"[0-9a-f]{40}\Z")


def command(arguments, root=None, text=False):
    try:
        result = subprocess.run(
            arguments, cwd=root, capture_output=True, check=False, text=text, timeout=20
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return result.stdout if result.returncode == 0 else None


def github_api(path):
    body = command(["gh", "api", path], text=True)
    try:
        return json.loads(body) if body is not None else None
    except json.JSONDecodeError:
        return None


def has_full_successful_job(response):
    jobs = response.get("jobs") if isinstance(response, dict) else None
    if not isinstance(jobs, list):
        return False
    for job in jobs:
        if not isinstance(job, dict) or job.get("name") != JOB_NAME:
            continue
        if job.get("status") != "completed" or job.get("conclusion") != "success":
            continue
        steps = job.get("steps")
        if not isinstance(steps, list):
            continue
        conclusions = {
            step.get("name"): step.get("conclusion")
            for step in steps
            if isinstance(step, dict)
        }
        if all(conclusions.get(name) == "success" for name in REQUIRED_STEPS):
            return True
        # The split workflow validates all shards in the aggregate; the marker
        # is skipped when the workflow reused a previously green tree.
        if (
            conclusions.get("Require successful Rust jobs") == "success"
            and conclusions.get("Full compiled checks passed") == "success"
        ):
            return True
    return False


def trusted_main_sha():
    endpoint = "repos/tayoonabule/hull/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed&per_page=20"
    response = github_api(endpoint)
    runs = response.get("workflow_runs") if isinstance(response, dict) else None
    if not isinstance(runs, list):
        return None
    for run in runs:
        if not isinstance(run, dict):
            continue
        sha = run.get("head_sha")
        repository = run.get("head_repository")
        run_id = run.get("id")
        if (
            run.get("event") != "push"
            or run.get("head_branch") != "main"
            or run.get("status") != "completed"
            or run.get("conclusion") != "success"
            or not isinstance(repository, dict)
            or repository.get("full_name") != REPOSITORY
            or not isinstance(run_id, int)
            or isinstance(run_id, bool)
            or not isinstance(sha, str)
            or not SHA_PATTERN.fullmatch(sha)
        ):
            continue
        jobs = github_api(f"repos/{REPOSITORY}/actions/runs/{run_id}/jobs?per_page=100")
        return sha if has_full_successful_job(jobs) else None
    return None


def verified_main_push_sha(environment, root=Path.cwd()):
    sha = environment.get("GITHUB_SHA", "")
    if (
        environment.get("GITHUB_EVENT_NAME") != "push"
        or environment.get("GITHUB_REF") != "refs/heads/main"
        or environment.get("GITHUB_REPOSITORY") != REPOSITORY
        or not SHA_PATTERN.fullmatch(sha)
    ):
        return None
    head = command(["git", "rev-parse", "HEAD"], root, text=True)
    status = command(["git", "status", "--porcelain", "--untracked-files=all"], root)
    if head is None or head.strip() != sha or status != b"":
        return None
    response = github_api(
        f"repos/{REPOSITORY}/actions/workflows/ci.yml/runs?event=workflow_dispatch&status=completed&head_sha={sha}&per_page=100"
    )
    runs = response.get("workflow_runs") if isinstance(response, dict) else None
    if not isinstance(runs, list):
        return None
    for run in runs:
        if not isinstance(run, dict):
            continue
        repository = run.get("head_repository")
        run_id = run.get("id")
        if (
            run.get("event") != "workflow_dispatch"
            or run.get("head_sha") != sha
            or run.get("status") != "completed"
            or run.get("conclusion") != "success"
            or not isinstance(repository, dict)
            or repository.get("full_name") != REPOSITORY
            or not isinstance(run_id, int)
            or isinstance(run_id, bool)
        ):
            continue
        jobs = github_api(f"repos/{REPOSITORY}/actions/runs/{run_id}/jobs?per_page=100")
        if has_full_successful_job(jobs):
            return sha
    return None


def approved_document(path):
    parts = path.split("/")
    if path.startswith("/") or any(part in {"", ".", ".."} for part in parts):
        return False
    if any(ord(character) < 32 or ord(character) == 127 for character in path):
        return False
    if path in ROOT_DOCUMENTS:
        return True
    if not path.endswith(".md"):
        return False
    return (
        parts[0] == "docs"
        or (len(parts) == 3 and parts[0] == "crates" and parts[2] == "README.md")
        or (parts[0] == "scripts" and len(parts) >= 3 and parts[-1] == "README.md")
    )


def changed_documents_only(root, base_sha, candidate_sha):
    output = command(
        ["git", "diff", "--raw", "-z", "--no-renames", "--no-abbrev", base_sha, candidate_sha, "--"],
        root,
    )
    fields = output.split(b"\0") if output is not None else []
    if fields and fields[-1] == b"":
        fields.pop()
    if not fields or len(fields) % 2:
        return False
    for header, raw_path in zip(fields[::2], fields[1::2]):
        try:
            metadata = header.decode("ascii").split()
            path = raw_path.decode("utf-8")
        except UnicodeDecodeError:
            return False
        if len(metadata) != 5 or not metadata[0].startswith(":"):
            return False
        old_mode, new_mode, status = metadata[0][1:], metadata[1], metadata[4]
        if not approved_document(path) or status not in {"A", "D", "M"}:
            return False
        modes = {"A": ("000000", "100644"), "D": ("100644", "000000"), "M": ("100644", "100644")}
        if (old_mode, new_mode) != modes[status]:
            return False
    return True


def docs_only_trusted_sha(environment, root=Path.cwd()):
    reference = environment.get("GITHUB_REF", "")
    if (
        environment.get("GITHUB_EVENT_NAME") != "push"
        or not reference.startswith("refs/heads/")
        or reference == "refs/heads/main"
        or environment.get("GITHUB_REPOSITORY") != REPOSITORY
    ):
        return None
    candidate_sha = environment.get("GITHUB_SHA", "")
    if not SHA_PATTERN.fullmatch(candidate_sha):
        return None
    head = command(["git", "rev-parse", "HEAD"], root, text=True)
    status = command(["git", "status", "--porcelain", "--untracked-files=all"], root)
    if head is None or head.strip() != candidate_sha or status != b"":
        return None
    base_sha = trusted_main_sha()
    if base_sha is None:
        return None
    if command(["git", "cat-file", "-e", f"{base_sha}^{{commit}}"], root) is None:
        if command(["git", "fetch", "--no-tags", "--depth=1", "origin", base_sha], root) is None:
            return None
    if command(["git", "cat-file", "-e", f"{base_sha}^{{commit}}"], root) is None:
        return None
    return base_sha if changed_documents_only(root, base_sha, candidate_sha) else None


def main():
    try:
        base_sha = verified_main_push_sha(os.environ) or docs_only_trusted_sha(os.environ)
    except Exception:  # Any uncertain classification must select full CI.
        base_sha = None
    skip_compiled = base_sha is not None
    output_path = os.environ.get("GITHUB_OUTPUT")
    if output_path:
        with open(output_path, "a", encoding="utf-8") as output:
            output.write(f"skip_compiled={'true' if skip_compiled else 'false'}\n")
            if base_sha:
                output.write(f"trusted_main_sha={base_sha}\n")
    outcome = "may skip compiled checks" if base_sha else "full CI required"
    print(f"{outcome}: {base_sha or 'no trusted full CI result'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
