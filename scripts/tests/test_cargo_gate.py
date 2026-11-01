from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


WORKSPACE = Path(__file__).resolve().parents[2]
CARGO_GATE = WORKSPACE / "scripts" / "cargo-gate"


def run_fake_cargo(
    fake_cargo: Path,
    output: Path,
    root: Path,
    overrides: dict[str, str] | None = None,
    args: tuple[str, ...] = ("check",),
) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    for variable in (
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "HULL_CARGO_GATE_TIMINGS",
    ):
        env.pop(variable, None)
    env.update(
        {
            "CARGO_INCREMENTAL": "1",
            "CARGO_PROFILE_DEV_DEBUG": "full",
            "CARGO_PROFILE_TEST_DEBUG": "full",
            "CARGO_PROFILE_TEST_SPLIT_DEBUGINFO": "packed",
            "CARGO_PROFILE_DEV_INCREMENTAL": "true",
            "CARGO_PROFILE_TEST_INCREMENTAL": "true",
            "CARGO_BUILD_RUSTC_WRAPPER": "dummy-sccache",
            "RUSTC_WRAPPER": "dummy-sccache",
            "CARGO_TARGET_DIR": str(root / "target"),
            "HULL_CARGO_LOCK_PATH": str(root / "cargo.lock"),
            "HULL_GATE_TEST_OUTPUT": str(output),
        }
    )
    if overrides:
        env.update(overrides)

    return subprocess.run(
        [sys.executable, str(CARGO_GATE), str(fake_cargo), *args],
        check=False,
        capture_output=True,
        text=True,
        env=env,
    )


class CargoGateTests(unittest.TestCase):
    def test_cargo_builds_receive_shared_profile_and_incremental_settings(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "environment.txt"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                "printf '%s\\n' \\\n"
                '  "incremental=${CARGO_INCREMENTAL-unset}" \\\n'
                '  "dev_debug=${CARGO_PROFILE_DEV_DEBUG-unset}" \\\n'
                '  "test_debug=${CARGO_PROFILE_TEST_DEBUG-unset}" \\\n'
                '  "dev_incremental=${CARGO_PROFILE_DEV_INCREMENTAL-unset}" \\\n'
                '  "test_incremental=${CARGO_PROFILE_TEST_INCREMENTAL-unset}" \\\n'
                '  "split=${CARGO_PROFILE_TEST_SPLIT_DEBUGINFO-unset}" \\\n'
                '  "wrapper=${CARGO_BUILD_RUSTC_WRAPPER-unset}" \\\n'
                '  "rustc_wrapper=${RUSTC_WRAPPER-unset}" \\\n'
                '  "workspace_wrapper=${CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER-unset}" \\\n'
                '  "legacy_workspace_wrapper=${RUSTC_WORKSPACE_WRAPPER-unset}" > "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)
            completed = run_fake_cargo(fake_cargo, output, root)

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                [
                    "incremental=0",
                    "dev_debug=line-tables-only",
                    "test_debug=line-tables-only",
                    "dev_incremental=false",
                    "test_incremental=false",
                    "split=unpacked",
                    "wrapper=",
                    "rustc_wrapper=",
                    f"workspace_wrapper={WORKSPACE / 'scripts' / 'dev-rustc'}",
                    "legacy_workspace_wrapper=unset",
                ],
            )

    def test_explicit_workspace_wrapper_overrides_are_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" \\\n'
                '  "workspace_wrapper=${CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER-unset}" \\\n'
                '  "legacy_workspace_wrapper=${RUSTC_WORKSPACE_WRAPPER-unset}" > "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            overrides = (
                ("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", "/explicit/cargo-wrapper"),
                ("RUSTC_WORKSPACE_WRAPPER", "/explicit/legacy-wrapper"),
                ("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", ""),
                ("RUSTC_WORKSPACE_WRAPPER", ""),
            )
            for index, (variable, override) in enumerate(overrides):
                with self.subTest(variable=variable, override=override):
                    output = root / f"{variable}-{index}.txt"
                    completed = run_fake_cargo(
                        fake_cargo,
                        output,
                        root,
                        {variable: override},
                    )

                    self.assertEqual(completed.returncode, 0, completed.stderr)
                    values = dict(
                        line.split("=", 1)
                        for line in output.read_text(encoding="utf-8").splitlines()
                    )
                    if variable == "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER":
                        self.assertEqual(values["workspace_wrapper"], override)
                        self.assertEqual(values["legacy_workspace_wrapper"], "unset")
                    else:
                        self.assertEqual(values["workspace_wrapper"], "unset")
                        self.assertEqual(values["legacy_workspace_wrapper"], override)

    def test_clippy_preserves_cargo_options_and_replaces_subcommand(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "arguments.txt"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_GATE_TEST_OUTPUT"\n'
                'printf "workspace=%s\\n" "${CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER-unset}" >> "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            completed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                args=("clippy", "-p", "hull-store", "--all-targets", "--", "-D", "warnings"),
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            arguments = output.read_text(encoding="utf-8").splitlines()
            self.assertEqual(
                arguments,
                [
                    "check",
                    "-p",
                    "hull-store",
                    "--all-targets",
                    "workspace=unset",
                ],
            )

    def test_clippy_lint_args_use_clippy_driver_delimiter(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "arguments.txt"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_GATE_TEST_OUTPUT"\n'
                'printf "clippy_args=%s\\n" "${CLIPPY_ARGS-unset}" >> "$HULL_GATE_TEST_OUTPUT"\n'
                'printf "workspace=%s\\n" "${RUSTC_WORKSPACE_WRAPPER-unset}" >> "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            completed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                args=("clippy", "-p", "hull-store", "--", "-D", "warnings"),
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                [
                    "check",
                    "-p",
                    "hull-store",
                    "clippy_args=-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__",
                    f"workspace={WORKSPACE / 'scripts' / 'clippy-workspace-rustc'}",
                ],
            )

    def test_clippy_fix_implies_no_deps(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "arguments.txt"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_GATE_TEST_OUTPUT"\n'
                'printf "clippy_args=%s\\n" "${CLIPPY_ARGS-unset}" >> "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            completed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                args=("clippy", "--fix", "-p", "hull-store"),
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                ["fix", "-p", "hull-store", "clippy_args=--no-deps__CLIPPY_HACKERY__"],
            )

    def test_clippy_workspace_wrapper_executes_adjacent_driver(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            toolchain = root / "toolchain"
            toolchain.mkdir()
            rustc = toolchain / "rustc"
            rustc.touch()
            driver = toolchain / "clippy-driver"
            output = root / "driver-args.txt"
            driver.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_CLIPPY_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            driver.chmod(0o755)
            env = os.environ.copy()
            env["HULL_CLIPPY_TEST_OUTPUT"] = str(output)

            completed = subprocess.run(
                [str(WORKSPACE / "scripts" / "clippy-workspace-rustc"), str(rustc), "--crate-name", "probe"],
                check=False,
                capture_output=True,
                text=True,
                env=env,
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                [str(rustc), "--crate-name", "probe"],
            )

    def test_clippy_preserves_explicit_workspace_wrapper(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "arguments.txt"
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            completed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                overrides={"RUSTC_WORKSPACE_WRAPPER": "/explicit/wrapper"},
                args=("clippy", "-p", "hull-store"),
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(output.read_text(encoding="utf-8").splitlines(), [
                "clippy", "-p", "hull-store"
            ])

    def test_clippy_preserves_explicit_config_file(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "arguments.txt"
            config = root / "cargo.toml"
            config.write_text(
                '[build]\nrustc-workspace-wrapper = "custom-wrapper"\n',
                encoding="utf-8",
            )
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$@" > "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            completed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                args=("--config", str(config), "clippy", "-p", "hull-store"),
            )

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                output.read_text(encoding="utf-8").splitlines(),
                ["--config", str(config), "clippy", "-p", "hull-store"],
            )

    def test_timing_markers_are_opt_in_and_do_not_change_exec(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_cargo = root / "cargo"
            output = root / "cargo-output.txt"
            (root / "target" / "debug" / "deps").mkdir(parents=True)
            fake_cargo.write_text(
                "#!/bin/sh\n"
                'printf "cargo ran\\n" > "$HULL_GATE_TEST_OUTPUT"\n',
                encoding="utf-8",
            )
            fake_cargo.chmod(0o755)

            default = run_fake_cargo(fake_cargo, output, root)
            self.assertEqual(default.returncode, 0, default.stderr)
            self.assertEqual(default.stderr, "")
            self.assertEqual(output.read_text(encoding="utf-8"), "cargo ran\n")

            timed = run_fake_cargo(
                fake_cargo,
                output,
                root,
                {"HULL_CARGO_GATE_TIMINGS": "1"},
            )

            self.assertEqual(timed.returncode, 0, timed.stderr)
            self.assertEqual(output.read_text(encoding="utf-8"), "cargo ran\n")
            markers = re.findall(
                r"cargo-gate: timing stage=(\w+) elapsed_seconds=(\d+\.\d{6})",
                timed.stderr,
            )
            self.assertEqual(
                [stage for stage, _ in markers],
                ["lock_wait", "prune_preflight"],
            )
            self.assertTrue(all(float(seconds) >= 0 for _, seconds in markers))


if __name__ == "__main__":
    unittest.main()
