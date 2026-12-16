#!/usr/bin/env python3
"""A memory measurement must not pass when a Rust build overlaps it."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

sys.dont_write_bytecode = True
LOADER = SourceFileLoader("measure_seats", str(Path(__file__).resolve().parents[1] / "measure-seats"))
MEASURE = module_from_spec(spec_from_loader(LOADER.name, LOADER))
LOADER.exec_module(MEASURE)


class QuietMachine(unittest.TestCase):
    def measure(self, processes):
        """Run an empty measurement while `ps` reports each entry in turn, then the last one."""
        listings = iter(processes)
        latest = [""]

        def listing(*_):
            latest[0] = next(listings, latest[0])
            return latest[0]

        with mock.patch.object(MEASURE, "command_output", listing), MEASURE.quiet_machine():
            pass

    def test_a_build_before_or_during_the_measurement_fails_it(self):
        self.measure(["/sbin/launchd\n/opt/homebrew/bin/sccache"])
        with self.assertRaisesRegex(SystemExit, "is running"):
            self.measure(["/toolchain/bin/cargo"])
        with self.assertRaisesRegex(SystemExit, "ran during"):
            self.measure(["/sbin/launchd", "/toolchain/bin/rustc"])

    def test_a_real_cargo_process_is_seen(self):
        build = subprocess.Popen(["cargo", "30"], executable="/bin/sleep")
        self.addCleanup(build.wait)
        self.addCleanup(build.kill)
        self.assertTrue(MEASURE.building())


if __name__ == "__main__":
    unittest.main()
