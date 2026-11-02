#!/usr/bin/env python3
"""Build one integrated Hull dev app and attach fixture-backed screenshots.

The runner is deliberately non-daemonizing and safe to invoke repeatedly from launchd.
It does not read credential files, launch user-profile data, or interpret scenarios that
can type or activate controls. HULL_REPO_ROOT is passed to the app so Runtime's shared
credential loader can find the canonical checkout, while screenshots use copied fixtures.
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any
from urllib.parse import quote

LABEL = "com.hull.dev-proof"
BUNDLE_ID = "com.hull.desktop.app"
POLL_SECONDS = 900
DEFAULT_CANONICAL_ROOT = "/Users/light/Documents/GitHub/Hull"
DEFAULT_TARGET = "/Users/light/.hull-target-dev"
REQUIRED_MAIN_ANCESTOR = "a9a1dc029cc4e71b75fcff8899458fb8bf6437ae"
DEFAULT_PROOF_ROOT = "/Users/light/.jcode/scratch/hull-dev-proof-automation"
SCREEN_SIZE = "1280x900"


class ProofError(RuntimeError):
    """A safe, actionable failure in the proof pipeline."""


def run(command: list[str], *, cwd: Path | None = None,
        env: dict[str, str] | None = None, check: bool = True,
        capture: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        command,
        cwd=cwd,
        env=env,
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.PIPE if capture else None,
        check=False,
    )
    if check and result.returncode:
        detail = (result.stderr or result.stdout or "").strip()
        raise ProofError(f"command failed ({result.returncode}): {command[0]}: {detail}")
    return result


def write_json(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    temporary = path.with_suffix(path.suffix + ".new")
    temporary.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")
    os.chmod(temporary, 0o600)
    os.replace(temporary, path)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def fixture_fingerprint(fixture: Path) -> str:
    digest = hashlib.sha256()
    try:
        for path in sorted(fixture.iterdir()):
            if path.is_file() and path.name not in {"hull.sqlite-shm", "hull.sqlite.lock"}:
                digest.update(path.name.encode("utf-8"))
                digest.update(b"\0")
                digest.update(bytes.fromhex(sha256_file(path)))
    except OSError as error:
        raise ProofError(f"could not fingerprint fixture {fixture}: {error}") from error
    return digest.hexdigest()


def directory_file_hashes(directory: Path) -> dict[str, str]:
    if directory.is_symlink() or not directory.is_dir():
        raise ProofError(f"artifact directory is missing or unsafe: {directory}")
    hashes: dict[str, str] = {}
    try:
        for path in sorted(directory.iterdir()):
            if path.is_symlink() or not path.is_file():
                raise ProofError(f"unexpected non-file artifact preserved at {path}")
            hashes[path.name] = sha256_file(path)
    except OSError as error:
        raise ProofError(f"could not verify artifacts in {directory}: {error}") from error
    return hashes


def valid_capture_files(directory: Path, hashes: dict[str, str]) -> bool:
    images = [name for name in hashes if name.endswith(".png")]
    if not images:
        return False
    for name in images:
        image = directory / name
        try:
            with image.open("rb") as stream:
                if stream.read(8) != b"\x89PNG\r\n\x1a\n":
                    return False
        except OSError:
            return False
    return True


def completed_artifacts_valid(run_dir: Path, manifest: dict[str, Any]) -> bool:
    fixture_fingerprints = manifest.get("fixture_fingerprints")
    if manifest.get("integrity_version") != 2 or not isinstance(fixture_fingerprints, dict):
        return False
    if not completed_bundle_valid(run_dir, manifest):
        return False
    if not fixture_fingerprints:
        return True
    snapshots = manifest.get("fixture_snapshots")
    captures = manifest.get("capture_outputs")
    if not isinstance(snapshots, dict) or not isinstance(captures, dict):
        return False
    for number in fixture_fingerprints:
        for theme in ("light", "dark"):
            key = f"{number}:{theme}"
            expected_snapshot = snapshots.get(key)
            expected_capture = captures.get(key)
            if not isinstance(expected_snapshot, dict) or not isinstance(expected_capture, dict):
                return False
            data_dir = run_dir / "captures" / f"pr-{number}" / f"{theme}-data"
            output_dir = run_dir / "captures" / f"pr-{number}" / theme
            try:
                actual_snapshot = directory_file_hashes(data_dir)
                actual_capture = directory_file_hashes(output_dir)
            except (OSError, ProofError):
                return False
            if actual_snapshot != expected_snapshot or actual_capture != expected_capture:
                return False
            if not {"hull.sqlite", "project-id"}.issubset(actual_snapshot):
                return False
            if not valid_capture_files(output_dir, actual_capture):
                return False
    return True


def completed_bundle_valid(run_dir: Path, manifest: dict[str, Any]) -> bool:
    app_value = manifest.get("app_bundle")
    app_hash = manifest.get("app_sha256")
    executable_hash = manifest.get("app_executable_sha256")
    binary_value = manifest.get("binary_path")
    binary_hash = manifest.get("binary_sha256")
    if not all(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value)
               for value in (app_hash, executable_hash, binary_hash)):
        return False
    if not isinstance(app_value, str) or not isinstance(binary_value, str):
        return False
    app = Path(app_value).expanduser()
    published_binary = Path(binary_value).expanduser()
    executable = app / "Contents" / "MacOS" / "hull-app"
    try:
        if (app.is_symlink() or not app.is_dir()
                or not app.resolve(strict=True).is_relative_to(run_dir.resolve(strict=True))
                or bundle_digest(app) != app_hash
                or executable.is_symlink() or not executable.is_file()
                or sha256_file(executable) != executable_hash
                or published_binary.is_symlink() or not published_binary.is_file()
                or sha256_file(published_binary) != binary_hash):
            return False
        verify_signed_app(app)
        verify_signed_binary(executable)
        verify_signed_binary(published_binary)
    except (OSError, ProofError, RuntimeError, ValueError):
        return False
    return True


def discover_fixture(root: Path, pr_number: int) -> tuple[Path | None, str | None]:
    candidates: list[Path] = []
    for path in sorted(root.glob(f"hull-{pr_number}-*")):
        if not path.is_dir():
            continue
        scenarios = list(path.glob("SIMULATED-*.scn"))
        if (len(scenarios) == 1 and (path / "hull.sqlite").is_file()
                and (path / "project-id").is_file()):
            candidates.append(path)
    if len(candidates) != 1:
        return None, "no matching fixture" if not candidates else "ambiguous fixtures"
    fixture = candidates[0]
    scenario = next(fixture.glob("SIMULATED-*.scn"))
    if not scenario_is_read_only(scenario):
        return None, "scenario contains an interactive action"
    return fixture, None


def scenario_is_read_only(path: Path) -> bool:
    shots = 0
    for raw_line in path.read_text().splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if re.fullmatch(r"sleep:[0-9]{1,5}", line):
            if int(line.partition(":")[2]) > 10000:
                return False
            continue
        if re.fullmatch(r"shot [A-Za-z0-9][A-Za-z0-9_-]*", line):
            shots += 1
            continue
        return False
    return shots > 0


def eligible_prs(
    payload: list[dict[str, Any]], include_prs: list[int] | None = None,
    integrated_heads: set[str] | None = None,
) -> list[dict[str, Any]]:
    selected = set(include_prs or [])
    explicit_selection = include_prs is not None
    integrated_heads = integrated_heads or set()
    eligible = []
    for pr in payload:
        if pr.get("baseRefName") != "staging":
            continue
        number = pr.get("number")
        head = pr.get("headRefOid")
        if not isinstance(number, int) or not isinstance(head, str) or not re.fullmatch(r"[0-9a-f]{40}", head):
            continue
        if explicit_selection and number not in selected:
            continue
        already_integrated = head in integrated_heads
        if include_prs is None and (pr.get("isDraft") or pr.get("mergeable") != "MERGEABLE"):
            continue
        if explicit_selection and pr.get("mergeable") != "MERGEABLE" and not already_integrated:
            raise ProofError(
                f"requested PR #{number} is not mergeable and its head is not already integrated in dev"
            )
        eligible.append({"number": number, "head": head, "url": pr.get("url", "")})
    if explicit_selection:
        found = {pr["number"] for pr in eligible}
        missing = sorted(selected - found)
        if missing:
            numbers = ", ".join(f"#{number}" for number in missing)
            raise ProofError(f"requested PRs are not open, eligible staging heads: {numbers}")
    return sorted(eligible, key=lambda pr: pr["number"])


def snapshot_fixture(source: Path, destination: Path) -> str:
    if destination.exists():
        raise ProofError(f"refusing to overwrite fixture snapshot: {destination}")
    before = fixture_fingerprint(source)
    destination.mkdir(parents=True, mode=0o700)
    source_db = source / "hull.sqlite"
    target_db = destination / "hull.sqlite"
    source_uri = f"file:{quote(str(source_db))}?mode=ro"
    try:
        with sqlite3.connect(source_uri, uri=True, timeout=30) as src:
            with sqlite3.connect(target_db) as dst:
                src.backup(dst)
        shutil.copyfile(source / "project-id", destination / "project-id")
        os.chmod(target_db, 0o600)
        os.chmod(destination / "project-id", 0o600)
    except (OSError, sqlite3.Error) as error:
        raise ProofError(f"could not snapshot isolated fixture {source.name}: {error}") from error
    after = fixture_fingerprint(source)
    if before != after:
        raise ProofError(f"fixture changed while being snapshotted: {source.name}")
    return sha256_file(target_db)


def bundle_digest(bundle: Path) -> str:
    digest = hashlib.sha256()
    for path in sorted(bundle.rglob("*")):
        relative = path.relative_to(bundle).as_posix()
        digest.update(relative.encode("utf-8"))
        digest.update(b"\0")
        if path.is_symlink():
            digest.update(os.readlink(path).encode("utf-8"))
        elif path.is_file():
            digest.update(bytes.fromhex(sha256_file(path)))
    return digest.hexdigest()


def active_binary_users(binary: Path) -> list[str]:
    users: set[str] = set()
    lsof = shutil.which("lsof")
    if lsof:
        result = run([lsof, "-n", "-t", str(binary)], check=False)
        if result.returncode == 0:
            users.update(line.strip() for line in result.stdout.splitlines() if line.strip().isdigit())
    ps = shutil.which("ps")
    if ps:
        result = run([ps, "-axo", "pid=,command="], check=False)
        if result.returncode == 0:
            for line in result.stdout.splitlines():
                if str(binary) in line:
                    match = re.match(r"\s*(\d+)", line)
                    if match:
                        users.add(match.group(1))
    return sorted(users, key=int)


def run_logged(command: list[str], *, cwd: Path, env: dict[str, str], log: Path) -> None:
    log.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with log.open("a", encoding="utf-8") as stream:
        stream.write("$ " + " ".join(command) + "\n")
        stream.flush()
        result = subprocess.run(command, cwd=cwd, env=env, stdout=stream,
                                stderr=subprocess.STDOUT, text=True, check=False)
    if result.returncode:
        raise ProofError(f"command failed ({result.returncode}); see {log}")


def read_manifest(path: Path) -> dict[str, Any] | None:
    try:
        value = json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return None
    return value if isinstance(value, dict) else None


def next_attempt(fingerprint_root: Path) -> Path:
    fingerprint_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    for attempt in sorted(fingerprint_root.glob("attempt-*")):
        manifest = read_manifest(attempt / "provenance.json")
        if (manifest and manifest.get("status") == "complete"
                and completed_artifacts_valid(attempt, manifest)):
            return attempt
    numbers = [int(path.name.partition("-")[2]) for path in fingerprint_root.glob("attempt-*")
               if path.name.partition("-")[2].isdigit()]
    return fingerprint_root / f"attempt-{max(numbers, default=0) + 1}"


def gh_repo() -> str:
    result = run(["gh", "repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner"])
    repo = result.stdout.strip()
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ProofError("gh did not return a valid repository name")
    return repo


def gh_branch_sha(repo: str, branch: str) -> str:
    result = run(["gh", "api", f"repos/{repo}/branches/{branch}", "--jq", ".commit.sha"])
    value = result.stdout.strip()
    if not re.fullmatch(r"[0-9a-f]{40}", value):
        raise ProofError(f"GitHub returned an invalid {branch} branch SHA")
    return value


def gh_open_staging_prs(repo: str, dev_sha: str,
                        include_prs: list[int] | None = None) -> list[dict[str, Any]]:
    result = run([
        "gh", "pr", "list", "--repo", repo, "--base", "staging", "--state", "open",
        "--limit", "100", "--json", "number,baseRefName,headRefOid,isDraft,mergeable,url",
    ])
    try:
        payload = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ProofError(f"could not parse GitHub PR list: {error}") from error
    if not isinstance(payload, list):
        raise ProofError("GitHub PR list was not an array")
    integrated_heads: set[str] = set()
    if include_prs is not None:
        for pr in payload:
            if (pr.get("number") in include_prs and pr.get("baseRefName") == "staging"
                    and pr.get("mergeable") != "MERGEABLE"):
                head = pr.get("headRefOid")
                if not isinstance(head, str) or not re.fullmatch(r"[0-9a-f]{40}", head):
                    continue
                comparison = run(
                    ["gh", "api", f"repos/{repo}/compare/{head}...{dev_sha}", "--jq", ".status"],
                    check=False,
                )
                if comparison.returncode == 0 and comparison.stdout.strip() in {"ahead", "identical"}:
                    integrated_heads.add(head)
    return eligible_prs(payload, include_prs, integrated_heads)


def fingerprint(dev_sha: str, staging_sha: str, prs: list[dict[str, Any]],
                fixture_hashes: dict[int, str], main_sha: str) -> str:
    identity = {
        "dev": dev_sha,
        "main": main_sha,
        "staging": staging_sha,
        "prs": [{"number": pr["number"], "head": pr["head"]} for pr in prs],
        "fixtures": {str(number): value for number, value in sorted(fixture_hashes.items())},
    }
    encoded = json.dumps(identity, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def integrate(repo_root: Path, repo_slug: str, dev_sha: str, main_sha: str, staging_sha: str,
              prs: list[dict[str, Any]], run_dir: Path, manifest: dict[str, Any]) -> tuple[Path, str, str]:
    source = run_dir / "source"
    if not source.exists():
        run_logged(["gh", "repo", "clone", repo_slug, str(source)], cwd=repo_root,
                   env=dict(os.environ), log=run_dir / "git.log")
    if not (source / ".git").exists():
        raise ProofError(f"integration source clone is incomplete: {source}")
    git = ["git", "-C", str(source)]
    run_logged(git + ["fetch", "origin", "+refs/heads/dev:refs/remotes/origin/dev",
                      "+refs/heads/main:refs/remotes/origin/main",
                      "+refs/heads/staging:refs/remotes/origin/staging"],
               cwd=repo_root, env=dict(os.environ), log=run_dir / "git.log")
    fetched_dev = run(git + ["rev-parse", "refs/remotes/origin/dev"]).stdout.strip()
    fetched_main = run(git + ["rev-parse", "refs/remotes/origin/main"]).stdout.strip()
    fetched_staging = run(git + ["rev-parse", "refs/remotes/origin/staging"]).stdout.strip()
    if fetched_dev != dev_sha or fetched_main != main_sha or fetched_staging != staging_sha:
        raise ProofError("dev, main, or staging moved during discovery; retry on the next interval")
    ancestor = run(git + ["merge-base", "--is-ancestor", REQUIRED_MAIN_ANCESTOR, main_sha], check=False)
    if ancestor.returncode:
        raise ProofError(f"origin/main does not contain required PR #1019 commit {REQUIRED_MAIN_ANCESTOR}")
    run(git + ["checkout", "--detach", dev_sha], cwd=repo_root)
    merge_env = dict(os.environ)
    merge_env.update(GIT_AUTHOR_NAME="Hull Dev Proof", GIT_AUTHOR_EMAIL="dev-proof@hull.invalid",
                     GIT_COMMITTER_NAME="Hull Dev Proof", GIT_COMMITTER_EMAIL="dev-proof@hull.invalid")
    merge_args = git + ["-c", "user.name=Hull Dev Proof", "-c", "user.email=dev-proof@hull.invalid",
                        "merge", "--no-ff", "--no-edit"]
    run_logged(merge_args + [main_sha], cwd=repo_root, env=merge_env, log=run_dir / "git.log")
    run_logged(merge_args + [staging_sha], cwd=repo_root, env=merge_env, log=run_dir / "git.log")
    for pr in prs:
        ref = f"refs/dev-proof/pull/{pr['number']}"
        run_logged(git + ["fetch", "origin", f"+refs/pull/{pr['number']}/head:{ref}"],
                   cwd=repo_root, env=dict(os.environ), log=run_dir / "git.log")
        head = run(git + ["rev-parse", ref]).stdout.strip()
        if head != pr["head"]:
            raise ProofError(f"PR #{pr['number']} head moved during discovery; retry next interval")
        run_logged(merge_args + [ref], cwd=repo_root, env=merge_env, log=run_dir / "git.log")
    for label, revision in [("main", main_sha), ("staging", staging_sha), ("dev", dev_sha),
                            *((f"PR #{pr['number']}", pr["head"]) for pr in prs)]:
        ancestry = run(git + ["merge-base", "--is-ancestor", revision, "HEAD"], check=False)
        if ancestry.returncode:
            raise ProofError(f"integrated source does not contain the discovered {label} revision {revision}")
    commit = run(git + ["rev-parse", "HEAD"]).stdout.strip()
    tree = run(git + ["rev-parse", "HEAD^{tree}"]).stdout.strip()
    manifest.update(main_base=main_sha, source_commit=commit, source_tree=tree, status="integrated")
    write_json(run_dir / "provenance.json", manifest)
    return source, commit, tree


def cargo_target_root(source: Path) -> Path:
    config = source / ".cargo" / "config.toml"
    try:
        values = tomllib.loads(config.read_text(encoding="utf-8"))
        target = values["build"]["target-dir"]
    except (OSError, KeyError, tomllib.TOMLDecodeError) as error:
        raise ProofError(f"could not read Cargo's shared target directory from {config}: {error}") from error
    path = Path(target).expanduser()
    return path if path.is_absolute() else source / path


def preserve_build_artifact(binary: Path, run_dir: Path) -> tuple[str | None, str | None]:
    if not binary.is_file():
        return None, None
    digest = sha256_file(binary)
    retained = run_dir / f"previous-cargo-hull-app-{digest[:12]}"
    if not retained.exists():
        shutil.copy2(binary, retained)
    if sha256_file(retained) != digest:
        raise ProofError("preserved prior Cargo executable failed its SHA-256 check")
    return digest, str(retained)


def publish_binary(source_binary: Path, target_root: Path, run_dir: Path) -> tuple[str, str | None, str | None]:
    destination = target_root / "release" / "hull-app"
    destination.parent.mkdir(parents=True, exist_ok=True)
    new_hash = sha256_file(source_binary)
    previous_hash: str | None = None
    previous_path: str | None = None
    if destination.is_file():
        previous_hash = sha256_file(destination)
        retained = run_dir / f"previous-hull-app-{previous_hash[:12]}"
        if not retained.exists():
            try:
                os.link(destination, retained)
            except OSError as error:
                raise ProofError(f"could not preserve prior shared-dev executable {destination}: {error}") from error
        if sha256_file(retained) != previous_hash:
            raise ProofError("preserved prior shared-dev executable failed its SHA-256 check")
        previous_path = str(retained)
    descriptor, temporary_name = tempfile.mkstemp(prefix=".hull-app.", suffix=".new",
                                                   dir=destination.parent)
    os.close(descriptor)
    temporary = Path(temporary_name)
    try:
        shutil.copy2(source_binary, temporary)
        if sha256_file(temporary) != new_hash:
            raise ProofError("staged shared-dev executable failed its SHA-256 check")
        verify_signed_binary(temporary)
        os.replace(temporary, destination)
        if sha256_file(destination) != new_hash:
            raise ProofError("atomically published shared-dev executable failed its SHA-256 check")
        verify_signed_binary(destination)
    finally:
        temporary.unlink(missing_ok=True)
    return new_hash, previous_hash, previous_path


def prepare_bundle(source: Path, automation_root: Path, run_dir: Path, target_root: Path,
                   env: dict[str, str], manifest: dict[str, Any]) -> tuple[Path, str, str]:
    build_binary = cargo_target_root(source) / "release" / "hull-app"
    published_binary = target_root / "release" / "hull-app"
    if (manifest.get("status") in {"built", "captured", "complete"}
            and manifest.get("binary_path") == str(published_binary)
            and completed_bundle_valid(run_dir, manifest)):
        return (Path(manifest["app_bundle"]), manifest["binary_sha256"],
                manifest["app_sha256"])
    users = active_binary_users(build_binary)
    if users:
        raise ProofError(f"Cargo's shared executable is in use by PIDs {', '.join(users)}; preserving it")
    previous_build_hash, previous_build_path = preserve_build_artifact(build_binary, run_dir)
    build_env = dict(env)
    build_env.pop("CARGO_TARGET_DIR", None)
    build_env["CARGO_BUILD_RUSTC_WRAPPER"] = ""
    build_env["RUSTC_WRAPPER"] = ""
    command = ["cargo", "build", "--release", "-p", "hull-app",
               "--features", "offscreen-capture"]
    run_logged(command, cwd=source, env=build_env, log=run_dir / "build.log")
    if not build_binary.is_file():
        raise ProofError(f"build completed without the expected executable: {build_binary}")
    verify_signed_binary(build_binary)
    app = run_dir / "Hull.app"
    package_script = automation_root / "scripts" / "macos" / "package-app.sh"
    run_logged([str(package_script), str(build_binary), str(app)], cwd=automation_root,
               env=build_env, log=run_dir / "package.log")
    verify_signed_app(app)
    binary_hash, previous_hash, previous_path = publish_binary(build_binary, target_root, run_dir)
    app_hash = bundle_digest(app)
    app_executable = app / "Contents" / "MacOS" / "hull-app"
    app_executable_hash = sha256_file(app_executable)
    verify_signed_binary(app_executable)
    manifest.update(status="built", integrity_version=2, app_bundle=str(app),
                    app_executable_sha256=app_executable_hash,
                    binary_path=str(published_binary), binary_sha256=binary_hash,
                    app_sha256=app_hash, bundle_identifier=BUNDLE_ID,
                    previous_binary_sha256=previous_hash, previous_binary_path=previous_path,
                    previous_cargo_binary_sha256=previous_build_hash,
                    previous_cargo_binary_path=previous_build_path)
    write_json(run_dir / "provenance.json", manifest)
    return app, binary_hash, app_hash


def verify_signed_binary(binary: Path) -> None:
    result = run(["codesign", "-dv", "--verbose=4", str(binary)], check=False)
    details = (result.stdout or "") + (result.stderr or "")
    if "Identifier=com.hull.desktop.app" not in details or "Authority=Apple Development:" not in details:
        raise ProofError(f"dev executable is not signed with the expected identifier and identity: {binary}")
    run(["codesign", "--verify", "--strict", "--verbose=2", str(binary)])


def verify_signed_app(app: Path) -> None:
    run(["codesign", "--verify", "--deep", "--strict", str(app)])
    detail = run(["codesign", "-dv", "--verbose=4", str(app)], check=False)
    output = (detail.stdout or "") + (detail.stderr or "")
    if f"Identifier={BUNDLE_ID}" not in output or "Authority=Apple Development:" not in output:
        raise ProofError("packaged app is missing the expected bundle identifier or Apple Development signature")
    entitlements = run(["codesign", "-d", "--entitlements", ":-", str(app)], check=False)
    if "com.apple.security.device.audio-input" not in (entitlements.stdout or "") + (entitlements.stderr or ""):
        raise ProofError("packaged app is missing the audio-input entitlement")
    plist = run(["/usr/libexec/PlistBuddy", "-c", "Print :NSMicrophoneUsageDescription",
                 str(app / "Contents" / "Info.plist")], check=False)
    if plist.returncode or not plist.stdout.strip():
        raise ProofError("packaged app is missing its microphone prompt description")


def capture_fixture(canonical_root: Path, automation_root: Path, app: Path, fixture: Path, pr_number: int,
                    run_dir: Path, env: dict[str, str], manifest: dict[str, Any],
                    manifest_path: Path) -> list[Path]:
    scenario = next(fixture.glob("SIMULATED-*.scn"))
    if not scenario_is_read_only(scenario):
        raise ProofError(f"scenario is no longer read-only: {scenario.name}")
    capture_script = automation_root / "scripts" / "ui-capture" / "capture.sh"
    expected_fixture = manifest.get("fixture_fingerprints", {}).get(str(pr_number))
    if not expected_fixture or fixture_fingerprint(fixture) != expected_fixture:
        raise ProofError(f"fixture changed since discovery; refusing to capture PR #{pr_number}")
    snapshot_records = manifest.setdefault("fixture_snapshots", {})
    capture_records = manifest.setdefault("capture_outputs", {})
    outputs: list[Path] = []
    for theme in ("light", "dark"):
        key = f"{pr_number}:{theme}"
        data_dir = run_dir / "captures" / f"pr-{pr_number}" / f"{theme}-data"
        if data_dir.exists():
            expected_snapshot = snapshot_records.get(key)
            if not isinstance(expected_snapshot, dict):
                raise ProofError(f"unverified fixture snapshot preserved at {data_dir}")
            actual_snapshot = directory_file_hashes(data_dir)
            if actual_snapshot != expected_snapshot:
                raise ProofError(f"fixture snapshot failed its integrity check; preserved at {data_dir}")
        else:
            snapshot_fixture(fixture, data_dir)
        output = run_dir / "captures" / f"pr-{pr_number}" / theme
        if output.exists():
            expected_capture = capture_records.get(key)
            if not isinstance(expected_capture, dict):
                raise ProofError(f"unverified prior capture preserved at {output}")
            actual_capture = directory_file_hashes(output)
            if actual_capture != expected_capture or not valid_capture_files(output, actual_capture):
                raise ProofError(f"prior capture failed its integrity check; preserved at {output}")
            images = sorted(path for path in output.glob("*.png") if path.is_file())
        else:
            capture_env = dict(env)
            capture_env.update(HULL_APP_BIN=str(app / "Contents" / "MacOS" / "hull-app"),
                               HULL_CAPTURE_OFFSCREEN="1", HULL_CAPTURE_TIMEOUT="120")
            run_logged([str(capture_script), str(output), theme, SCREEN_SIZE, str(scenario),
                        "--", "--data-dir", str(data_dir)], cwd=canonical_root,
                       env=capture_env, log=run_dir / "capture.log")
            images = sorted(output.glob("*.png"))
        if not images:
            raise ProofError(f"capture produced no {theme} screenshots for PR #{pr_number}")
        snapshot_hashes = directory_file_hashes(data_dir)
        capture_hashes = directory_file_hashes(output)
        if not {"hull.sqlite", "project-id"}.issubset(snapshot_hashes):
            raise ProofError(f"fixture snapshot is incomplete; preserved at {data_dir}")
        if not valid_capture_files(output, capture_hashes):
            raise ProofError(f"capture output contains no valid PNG evidence: {output}")
        snapshot_records[key] = snapshot_hashes
        capture_records[key] = capture_hashes
        manifest["integrity_version"] = 2
        write_json(manifest_path, manifest)
        outputs.extend(images)
    return outputs


def comment_marker(fingerprint_value: str, pr_number: int) -> str:
    return f"<!-- hull-dev-proof:{fingerprint_value}:pr-{pr_number} -->"


def existing_comment(repo: str, pr_number: int, marker: str) -> bool:
    result = run(["gh", "api", "--paginate", "--slurp",
                  f"repos/{repo}/issues/{pr_number}/comments"], check=False)
    if result.returncode:
        raise ProofError(f"could not check existing comments on PR #{pr_number}: {result.stderr.strip()}")
    try:
        pages = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ProofError(f"could not parse PR #{pr_number} comments: {error}") from error
    return any(marker in comment.get("body", "") for page in pages for comment in page
               if isinstance(comment, dict))


def attach_proof(repo: str, pr: dict[str, Any], images: list[Path], marker: str,
                 manifest: dict[str, Any], fingerprint_value: str) -> None:
    number = pr["number"]
    if existing_comment(repo, number, marker):
        return
    included = ", ".join(f"#{item['number']} `{item['head'][:12]}`" for item in manifest["prs"])
    body = "\n".join([
        "Automated simulated/offscreen fixture screenshots from the shared-dev app. These are not live-session or user-profile captures.",
        "The app rendered copied, read-only fixture data; the images do not prove live interactive behavior.",
        "",
        f"Integrated source: `{manifest['source_commit']}` (tree `{manifest['source_tree']}`).",
        f"Included PR heads: {included or 'none'}.",
        f"This PR head: `{pr['head']}`.",
        f"Signed app SHA-256: `{manifest['app_sha256']}`.",
        f"Source fingerprint: `{fingerprint_value}`.",
        "",
        marker,
    ])
    command = ["gh", "pr", "comment", str(number), "--repo", repo, "--body", body]
    for image in images:
        theme = "dark" if "/dark/" in image.as_posix() else "light"
        command.extend(["--attach", f"{image}#Simulated offscreen {theme} fixture screenshot"])
    run(command)


def discover_inputs(args: argparse.Namespace) -> tuple[str, str, str, str, list[dict[str, Any]], dict[int, Path], dict[int, str]]:
    repo = gh_repo()
    dev_sha = gh_branch_sha(repo, "dev")
    main_sha = gh_branch_sha(repo, "main")
    staging_sha = gh_branch_sha(repo, "staging")
    prs = gh_open_staging_prs(repo, dev_sha, getattr(args, "include_pr", None))
    fixtures: dict[int, Path] = {}
    fixture_hashes: dict[int, str] = {}
    fixture_root = Path(args.fixture_root).expanduser()
    for pr in prs:
        fixture, reason = discover_fixture(fixture_root, pr["number"])
        if fixture:
            fixtures[pr["number"]] = fixture
            fixture_hashes[pr["number"]] = fixture_fingerprint(fixture)
        else:
            print(f"PR #{pr['number']}: visual proof skipped ({reason})", file=sys.stderr)
    return repo, dev_sha, main_sha, staging_sha, prs, fixtures, fixture_hashes


def process(args: argparse.Namespace) -> int:
    os.umask(0o077)
    repo_root = Path(args.automation_root).expanduser().resolve()
    canonical_root = Path(args.canonical_root).expanduser().resolve()
    proof_root = Path(args.proof_root).expanduser().resolve()
    target_root = Path(args.target_root).expanduser().resolve()
    proof_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    lock_path = proof_root / "runner.lock"
    with lock_path.open("a+") as lock:
        try:
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("another dev-proof run is active; skipping this interval")
            return 0
        env = dict(os.environ)
        env.update(HULL_REPO_ROOT=str(canonical_root), HULL_AUTOMATION_ROOT=str(repo_root),
                   HULL_DEV_PROOF_ROOT=str(proof_root), HULL_DEV_TARGET_DIR=str(target_root))
        repo, dev_sha, main_sha, staging_sha, prs, fixtures, fixture_hashes = discover_inputs(args)
        run_fingerprint = fingerprint(dev_sha, staging_sha, prs, fixture_hashes, main_sha)
        summary = {
            "repo": repo,
            "dev": dev_sha,
            "main": main_sha,
            "staging": staging_sha,
            "fingerprint": run_fingerprint,
            "prs": [{"number": pr["number"], "head": pr["head"],
                     "visual_fixture": pr["number"] in fixtures} for pr in prs],
        }
        if args.dry_run:
            print(json.dumps(summary, indent=2, sort_keys=True))
            return 0
        if not prs:
            print("no eligible open staging PR heads")
            return 0
        fingerprint_root = proof_root / "runs" / run_fingerprint
        run_dir = next_attempt(fingerprint_root)
        manifest_path = run_dir / "provenance.json"
        manifest = read_manifest(manifest_path)
        if manifest and manifest.get("status") == "complete":
            if completed_artifacts_valid(run_dir, manifest):
                print(json.dumps({**summary, "source_commit": manifest.get("source_commit"),
                                  "source_tree": manifest.get("source_tree"),
                                  "binary_sha256": manifest.get("binary_sha256"),
                                  "binary_path": manifest.get("binary_path"),
                                  "app_executable_sha256": manifest.get("app_executable_sha256"),
                                  "app_sha256": manifest.get("app_sha256"),
                                  "app_bundle": manifest.get("app_bundle"),
                                  "run_dir": str(run_dir), "reused": True},
                                 indent=2, sort_keys=True))
                return 0
            # Preserve artifacts that changed after next_attempt checked them.
            run_dir = next_attempt(fingerprint_root)
            manifest_path = run_dir / "provenance.json"
            manifest = read_manifest(manifest_path)
        manifest = manifest or {
            "repo": repo, "dev_base": dev_sha, "main_base": main_sha, "staging_base": staging_sha,
            "prs": prs, "fixture_fingerprints": {str(k): v for k, v in fixture_hashes.items()},
            "fingerprint": run_fingerprint, "automation_commit": run(
                ["git", "-C", str(repo_root), "rev-parse", "HEAD"]).stdout.strip(),
            "status": "started", "integrity_version": 2,
            "created_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        }
        run_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
        write_json(manifest_path, manifest)
        source, source_commit, source_tree = integrate(repo_root, repo, dev_sha, main_sha, staging_sha,
                                                        prs, run_dir, manifest)
        manifest.update(source_commit=source_commit, source_tree=source_tree,
                        status=manifest.get("status", "integrated"))
        app, binary_hash, app_hash = prepare_bundle(source, repo_root, run_dir, target_root, env, manifest)
        manifest.update(binary_sha256=binary_hash, app_sha256=app_hash,
                        app_bundle=str(app), status="built")
        write_json(manifest_path, manifest)
        for pr in prs:
            fixture = fixtures.get(pr["number"])
            if not fixture:
                continue
            images = capture_fixture(canonical_root, repo_root, app, fixture, pr["number"], run_dir, env,
                                     manifest, manifest_path)
            marker = comment_marker(run_fingerprint, pr["number"])
            attach_proof(repo, pr, images, marker, manifest, run_fingerprint)
            manifest.setdefault("attached_prs", []).append(pr["number"])
            write_json(manifest_path, manifest)
        manifest.update(status="complete", binary_sha256=binary_hash, app_sha256=app_hash,
                        app_bundle=str(app))
        write_json(manifest_path, manifest)
        print(json.dumps({**summary, "source_commit": source_commit, "source_tree": source_tree,
                          "binary_sha256": binary_hash, "app_sha256": app_hash,
                          "binary_path": manifest.get("binary_path"),
                          "app_executable_sha256": manifest.get("app_executable_sha256"),
                          "app_bundle": str(app), "run_dir": str(run_dir)}, indent=2, sort_keys=True))
        return 0


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    mode = result.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dry-run", action="store_true", help="list eligible heads and fixtures only")
    mode.add_argument("--run", action="store_true", help="integrate, build, capture, and attach evidence")
    result.add_argument(
        "--include-pr",
        action="append",
        type=int,
        default=None,
        help="run once for selected open staging PRs, including drafts and heads already integrated in dev",
    )
    result.add_argument("--automation-root", default=os.environ.get("HULL_AUTOMATION_ROOT", str(Path(__file__).resolve().parent.parent)))
    result.add_argument("--canonical-root", default=os.environ.get("HULL_REPO_ROOT", DEFAULT_CANONICAL_ROOT))
    result.add_argument("--proof-root", default=os.environ.get("HULL_DEV_PROOF_ROOT", DEFAULT_PROOF_ROOT))
    result.add_argument("--target-root", default=os.environ.get("HULL_DEV_TARGET_DIR", DEFAULT_TARGET))
    result.add_argument("--fixture-root", default="/Users/light/.jcode/scratch")
    return result


def main() -> int:
    try:
        return process(parser().parse_args())
    except ProofError as error:
        print(f"dev-proof: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
