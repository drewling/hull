"""Keep developer Cargo lanes isolated by Git worktree, not checkout basename."""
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
        assert target.startswith(f"{home}/.hull-target-worktree-"), target
        targets.append(target)
    assert targets[0] != targets[1], "same-basename worktrees must not share a target"
    stable = subprocess.run(
        [str(helper)],
        cwd=worktrees[0],
        env=environment,
        check=True,
        capture_output=True,
        text=True,
    )
    assert stable.stdout.strip() == targets[0], "a worktree target must remain stable"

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
    expected_target = subprocess.run(
        [str(helper)],
        cwd=repository,
        env=outside_environment,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    assert selected_target == expected_target, (
        "absolute dev.sh build must derive its target from the script worktree"
    )

check = (repository / "scripts/check").read_text()
ratchet = (repository / "scripts/lint-ratchet").read_text()
capture = (repository / "scripts/ui-capture/dev.sh").read_text()
assert "scripts/worktree-cargo-target" in check
assert "scripts/worktree-cargo-target" in ratchet
assert '"$ROOT/scripts/worktree-cargo-target"' in capture
assert 'if [[ -n ${HULL_DEV_TARGET:-} ]]' in capture
assert 'elif [[ -n ${CARGO_TARGET_DIR:-} ]]' in capture
assert 'elif [[ ${1:-} == build ]]' in capture
assert capture.index('if [[ -n ${HULL_DEV_TARGET:-} ]]') < capture.index(
    'elif [[ -n ${CARGO_TARGET_DIR:-} ]]'
) < capture.index('elif [[ ${1:-} == build ]]')
assert 'TARGET=$HOME/.hull-target-dev' in capture
assert "CARGO_TARGET_DIR" in check and "CARGO_TARGET_DIR" in ratchet
assert 'HULL_DEV_TARGET="$HOME/.hull-target-dev"' in (
    repository / ".github/workflows/dev-build.yml"
).read_text()
assert 'CARGO_TARGET_DIR=$HOME/.hull-ci-target-$RUNNER_NAME' in (
    repository / ".github/workflows/ci.yml"
).read_text()
print("PASS worktree targets: distinct identities, explicit override, and lane entry points")
