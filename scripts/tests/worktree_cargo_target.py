"""Every worktree shares one Cargo check target unless the caller sets one."""
import os
import subprocess
import tempfile
from pathlib import Path

repository = Path(__file__).resolve().parents[2]
helper = repository / "scripts/worktree-cargo-target"


def run_git(*arguments: str, cwd=None) -> None:
    subprocess.run(
        ["git", *arguments], cwd=cwd, check=True, capture_output=True, text=True
    )


with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    home = root / "home"
    home.mkdir()
    repo = root / "repo"
    repo.mkdir()
    run_git("init", "--quiet", "-b", "main", cwd=repo)
    run_git("config", "user.name", "Worktree target test", cwd=repo)
    run_git("config", "user.email", "worktree-target@example.invalid", cwd=repo)
    run_git("commit", "--allow-empty", "--quiet", "-m", "base", cwd=repo)

    worktrees = []
    for parent, branch in (("left", "left-lane"), ("right", "right-lane")):
        path = root / parent / "same-name"
        path.parent.mkdir()
        run_git("worktree", "add", "--quiet", "-b", branch, str(path), "main", cwd=repo)
        worktrees.append(path)

    environment = {**os.environ, "HOME": str(home)}
    environment.pop("CARGO_TARGET_DIR", None)
    targets = []
    for worktree in worktrees:
        result = subprocess.run(
            [str(helper)],
            cwd=worktree,
            env=environment,
            check=True,
            capture_output=True,
            text=True,
        )
        target = result.stdout.strip()
        assert target == f"{home.resolve()}/.hull-targets.noindex/shared-check", target
        assert Path(target).is_dir(), "the shared target is created as needed"
        targets.append(target)
    assert targets[0] == targets[1], "worktrees share one check target"
    explicit = str(root / "caller-target")
    result = subprocess.run(
        [str(helper)],
        cwd=worktrees[0],
        env={**environment, "CARGO_TARGET_DIR": explicit},
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout.strip() == explicit, "an explicit Cargo target must be preserved"

    relative = "relative-target"
    nested = worktrees[0] / "nested"
    nested.mkdir()
    for cwd in (worktrees[0], nested):
        result = subprocess.run(
            [str(helper)],
            cwd=cwd,
            env={**environment, "CARGO_TARGET_DIR": relative},
            check=True,
            capture_output=True,
            text=True,
        )
        expected = str((worktrees[0] / relative).resolve())
        assert result.stdout.strip() == expected, (
            "a relative target must be anchored to the worktree root from every cwd"
        )

    outside = root / "outside"
    outside.mkdir()
    fake_bin = root / "bin"
    fake_bin.mkdir()
    target_record = root / "selected-target"
    fake_cargo = fake_bin / "cargo"
    fake_cargo.write_text(
        "#!/usr/bin/env bash\n"
        'printf "%s\\n" "$CARGO_TARGET_DIR" > "$TARGET_RECORD"\n'
        'echo "intentional cargo stub stop" >&2\n'
        "exit 73\n"
    )
    fake_cargo.chmod(0o755)
    outside_environment = {
        **environment,
        "PATH": f"{fake_bin}:{environment['PATH']}",
        "TARGET_RECORD": str(target_record),
    }
    outside_environment.pop("HULL_DEV_TARGET", None)
    result = subprocess.run(
        [str(repository / "scripts/ui-capture/dev.sh"), "build"],
        cwd=outside,
        env=outside_environment,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 73, result.stderr
    assert "intentional cargo stub stop" in result.stderr
    selected_target = target_record.read_text().strip()
    expected_target = f"{home}/.hull-targets.noindex/dev-branch"
    assert selected_target == expected_target, (
        "a local dev.sh build uses the shared branch target, not main's dev app or the check target"
    )

print("PASS worktree targets: shared default, explicit override, and lane entry points")
