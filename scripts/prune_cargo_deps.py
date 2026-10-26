#!/usr/bin/env python3
"""Prune old Cargo debug deps only when the shared deps directory is oversized."""

from __future__ import annotations

import os
import stat
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path

MAX_DEPS_BYTES = 60_000_000_000
MAX_ARTIFACT_AGE_SECONDS = 2 * 60 * 60


@dataclass(frozen=True)
class PruneResult:
    removed_files: int = 0
    removed_bytes: int = 0


def _directory_size(path: Path) -> int | None:
    try:
        result = subprocess.run(
            ["du", "-sk", str(path)],
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return None
    try:
        return int(result.stdout.split(maxsplit=1)[0]) * 1024
    except (IndexError, ValueError):
        return None


def _files(path: Path):
    pending = [path]
    while pending:
        directory = pending.pop()
        try:
            entries = os.scandir(directory)
        except OSError:
            continue
        with entries:
            for entry in entries:
                try:
                    if entry.is_dir(follow_symlinks=False):
                        pending.append(Path(entry.path))
                    elif entry.is_file(follow_symlinks=False):
                        yield Path(entry.path), entry.stat(follow_symlinks=False)
                except OSError:
                    continue


def prune_cargo_deps(
    deps_dir: Path,
    *,
    now: float | None = None,
    max_deps_bytes: int = MAX_DEPS_BYTES,
    max_age_seconds: int = MAX_ARTIFACT_AGE_SECONDS,
) -> PruneResult:
    """Delete regular deps files older than two hours when deps exceeds its size cap.

    The caller must hold the workspace Cargo gate lock so no other gated build can
    be using these artifacts while they are removed.
    """
    if not deps_dir.is_dir():
        return PruneResult()

    total_bytes = _directory_size(deps_dir)
    if total_bytes is None or total_bytes <= max_deps_bytes:
        return PruneResult()

    cutoff = (time.time() if now is None else now) - max_age_seconds
    removed_files = 0
    removed_bytes = 0
    for path, metadata in _files(deps_dir):
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_mtime >= cutoff:
            continue
        try:
            path.unlink()
        except OSError:
            continue
        removed_files += 1
        removed_bytes += metadata.st_size

    return PruneResult(removed_files, removed_bytes)
