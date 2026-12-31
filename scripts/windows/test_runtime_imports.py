"""Exercise the clean-PC dependency check without building Windows binaries."""

from hashlib import sha256
from pathlib import Path
import runpy
import struct
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

packager = runpy.run_path(str(Path(__file__).with_name("package-preview.py")))


def importing(dll: bytes) -> bytes:
    # One PE32+ section, one import descriptor followed by a zero terminator.
    data = bytearray(1024)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 64)
    struct.pack_into("<4sHH12xH", data, 64, b"PE\0\0", 0x8664, 1, 240)
    struct.pack_into("<H", data, 88, 0x20B)
    struct.pack_into("<I", data, 88 + 120, 4096)
    struct.pack_into("<IIII", data, 88 + 240 + 8, 512, 4096, 512, 512)
    struct.pack_into("<I", data, 512 + 12, 4096 + 40)
    data[552:552 + len(dll)] = dll
    return bytes(data)


class RuntimeImports(unittest.TestCase):
    def test_no_visual_cpp_runtime_required(self):
        package = packager["package"]
        sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=packager["ROOT"], text=True).strip()
        with TemporaryDirectory() as folder:
            root = Path(folder)
            good = importing(b"kernel32.dll")
            for name in packager["EXECUTABLES"][:3]:
                (root / name).write_bytes(good)
            driver = root / "driver.zip"
            with ZipFile(driver, "w") as archive:
                for name in packager["FILES"]:
                    if name.startswith("cua-driver/"):
                        archive.writestr(name.replace("cua-driver/", packager["DRIVER_STEM"] + "/"), good)
            with patch.dict(package.__globals__, DRIVER_HASH=sha256(driver.read_bytes()).hexdigest()):
                package(root, driver, root / "valid", sha)
                for dll in (b"VCRUNTIME140.dll", b"concrt140.dll", b"VCOMP140.DLL",
                            b"Mfc140u.dll", b"vccorlib140.dll", b"ucrtbased.dll"):
                    (root / "hull-updater.exe").write_bytes(importing(dll))
                    with self.subTest(dll=dll), self.assertRaisesRegex(ValueError, "runtime DLL"):
                        package(root, driver, root / dll.decode(), sha)
