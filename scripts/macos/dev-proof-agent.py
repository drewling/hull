#!/usr/bin/env python3
"""Install or inspect Hull's per-user shared-dev proof LaunchAgent."""

from __future__ import annotations

import argparse
import getpass
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys

LABEL = "com.hull.dev-proof"
INTERVAL_SECONDS = 900
DEFAULT_CANONICAL_ROOT = "/Users/light/Documents/GitHub/Hull"
DEFAULT_TARGET = "/Users/light/.hull-target-dev"
DEFAULT_PROOF_ROOT = "/Users/light/.jcode/scratch/hull-dev-proof-automation"


class InstallError(RuntimeError):
    """A safe LaunchAgent install or inspection failure."""


def resolved_executable(name: str) -> str:
    path = shutil.which(name)
    if not path:
        raise InstallError(f"required executable not found on PATH: {name}")
    return str(Path(path).resolve())


def launchd_environment(home: Path, canonical_root: Path, automation_root: Path,
                        proof_root: Path, target_root: Path) -> dict[str, str]:
    inherited_path = os.environ.get("PATH", "")
    paths = [entry for entry in inherited_path.split(os.pathsep) if entry.startswith("/")]
    for entry in ("/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"):
        if entry not in paths:
            paths.append(entry)
    return {
        "HOME": str(home),
        "USER": getpass.getuser(),
        "PATH": os.pathsep.join(paths),
        "HULL_REPO_ROOT": str(canonical_root),
        "HULL_AUTOMATION_ROOT": str(automation_root),
        "HULL_DEV_PROOF_ROOT": str(proof_root),
        "HULL_DEV_TARGET_DIR": str(target_root),
    }


def build_plist(python: str, runner: Path, automation_root: Path, canonical_root: Path,
                proof_root: Path, target_root: Path, home: Path) -> dict[str, object]:
    log = proof_root / "launchd.log"
    return {
        "Label": LABEL,
        "ProgramArguments": [
            python, str(runner), "--run",
            "--automation-root", str(automation_root),
            "--canonical-root", str(canonical_root),
            "--proof-root", str(proof_root),
            "--target-root", str(target_root),
        ],
        "RunAtLoad": False,
        "StartInterval": INTERVAL_SECONDS,
        "EnvironmentVariables": launchd_environment(
            home, canonical_root, automation_root, proof_root, target_root),
        "WorkingDirectory": str(canonical_root),
        "StandardOutPath": str(log),
        "StandardErrorPath": str(log),
    }


def launchctl(domain: str, *arguments: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(["launchctl", *arguments], text=True,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if check and result.returncode:
        detail = (result.stderr or result.stdout).strip()
        raise InstallError(f"launchctl {' '.join(arguments)} failed: {detail}")
    return result


def loaded(domain: str) -> bool:
    return launchctl(domain, "print", f"{domain}/{LABEL}", check=False).returncode == 0


def install(plist_path: Path, data: bytes, domain: str) -> None:
    plist_path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if plist_path.exists():
        if plist_path.read_bytes() != data:
            raise InstallError(f"refusing to overwrite an unrelated LaunchAgent: {plist_path}")
    else:
        descriptor = os.open(plist_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(data)
    if not loaded(domain):
        launchctl(domain, "bootstrap", str(plist_path))
    if not loaded(domain):
        raise InstallError("LaunchAgent was not visible after bootstrap")
    print(f"Installed {LABEL}; first scheduled run is interval-driven, not RunAtLoad.")


def uninstall(plist_path: Path, expected: bytes, domain: str) -> None:
    if not plist_path.exists():
        raise InstallError(f"LaunchAgent plist is missing; refusing to unload by label alone: {plist_path}")
    if plist_path.read_bytes() != expected:
        raise InstallError(f"refusing to remove a LaunchAgent that does not match this installer: {plist_path}")
    if loaded(domain):
        launchctl(domain, "bootout", f"{domain}/{LABEL}")
    plist_path.unlink()
    print(f"Removed {LABEL} and its matching plist.")


def status(plist_path: Path, domain: str) -> int:
    present = plist_path.is_file()
    is_loaded = loaded(domain)
    print(f"plist={'present' if present else 'missing'} loaded={'yes' if is_loaded else 'no'}")
    if is_loaded:
        result = launchctl(domain, "print", f"{domain}/{LABEL}", check=False)
        print(result.stdout.strip())
    return 0 if present and is_loaded else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("install", "uninstall", "status"))
    parser.add_argument("--automation-root", default=str(Path(__file__).resolve().parents[2]))
    parser.add_argument("--canonical-root", default=os.environ.get("HULL_REPO_ROOT", DEFAULT_CANONICAL_ROOT))
    parser.add_argument("--proof-root", default=os.environ.get("HULL_DEV_PROOF_ROOT", DEFAULT_PROOF_ROOT))
    parser.add_argument("--target-root", default=os.environ.get("HULL_DEV_TARGET_DIR", DEFAULT_TARGET))
    args = parser.parse_args()
    try:
        if sys.platform != "darwin":
            raise InstallError("the Hull proof LaunchAgent is supported only on macOS")
        home = Path.home().resolve()
        automation_root = Path(args.automation_root).expanduser().resolve()
        canonical_root = Path(args.canonical_root).expanduser().resolve()
        proof_root = Path(args.proof_root).expanduser()
        target_root = Path(args.target_root).expanduser()
        runner = automation_root / "scripts" / "dev-proof-runner.py"
        if not runner.is_file():
            raise InstallError(f"runner not found: {runner}")
        python = resolved_executable("python3")
        plist = build_plist(python, runner, automation_root, canonical_root,
                            proof_root, target_root, home)
        data = plistlib.dumps(plist, fmt=plistlib.FMT_XML, sort_keys=True)
        plist_path = home / "Library" / "LaunchAgents" / f"{LABEL}.plist"
        domain = f"gui/{os.getuid()}"
        if args.action == "install":
            install(plist_path, data, domain)
        elif args.action == "uninstall":
            uninstall(plist_path, data, domain)
        else:
            return status(plist_path, domain)
    except (InstallError, OSError, plistlib.InvalidFileException) as error:
        print(f"dev-proof-agent: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
