from __future__ import annotations

from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import unittest
from unittest.mock import Mock, patch


SCRIPT = Path(__file__).resolve().parents[1] / "f6-desktop-footprint-matrix"
LOADER = SourceFileLoader("footprint_matrix", str(SCRIPT))
SPEC = spec_from_loader("footprint_matrix", LOADER)
assert SPEC is not None and SPEC.loader is not None
MATRIX = module_from_spec(SPEC)
SPEC.loader.exec_module(MATRIX)


class FootprintMatrixTests(unittest.TestCase):
    def test_twenty_seat_sample_runs_cohort_before_mcp_cycle(self) -> None:
        plan = MATRIX.sample_stage_plan(20, skip_mcp_cycle=False)
        self.assertEqual(
            plan,
            (
                ("cohort", 20, None),
                ("mcp_cycle_1", 1, "start_mcp_cycle_stage"),
                ("mcp_cycle_2", 20, "start_mcp_cycle_stage"),
                ("mcp_cycle_3", 1, "start_mcp_cycle_stage"),
            ),
        )
        self.assertEqual(MATRIX.sample_stage_plan(20, skip_mcp_cycle=True), (("cohort", 20, None),))
        completed = 0
        cumulative = []
        for _name, count, _command in plan:
            completed += count
            cumulative.append(completed)
        self.assertEqual(cumulative, [20, 21, 41, 42])

    def test_capture_stage_returns_the_cumulative_completion_target(self) -> None:
        provider = Mock()
        with (
            patch.object(MATRIX, "require_counts"),
            patch.object(MATRIX, "sample_process"),
            patch.object(MATRIX, "log_json"),
        ):
            for stage_count, expected_completed in ((20, 20), (1, 21), (20, 41), (1, 42)):
                with self.subTest(stage_count=stage_count, expected_completed=expected_completed):
                    idle = {
                        "active_work": 0,
                        "failed_work": 0,
                        "completed_work": expected_completed,
                    }
                    with patch.object(
                        MATRIX,
                        "proof_request",
                        side_effect=lambda _path, command, **_fields: idle if command == "wait_idle" else {},
                    ):
                        completed = MATRIX.capture_stage(
                            "stage",
                            stage_count,
                            Path("proof.sock"),
                            provider,
                            Mock(pid=1),
                            1,
                            Path("."),
                            expected_completed=expected_completed,
                        )
                    self.assertEqual(completed, expected_completed)

    def test_wait_idle_request_timeout_covers_requested_server_wait(self) -> None:
        class Connection:
            timeout: int | None = None

            def __enter__(self):
                return self

            def __exit__(self, *_args):
                return None

            def settimeout(self, timeout: int) -> None:
                self.timeout = timeout

            def connect(self, _path: str) -> None:
                return None

            def sendall(self, _payload: bytes) -> None:
                return None

            def recv(self, _size: int) -> bytes:
                return b'{"ok":true,"result":{}}\n'

        connection = Connection()
        with patch.object(MATRIX.socket, "socket", return_value=connection):
            MATRIX.proof_request(Path("proof.sock"), "wait_idle", timeout_seconds=120)

        self.assertEqual(connection.timeout, 125)


if __name__ == "__main__":
    unittest.main()
