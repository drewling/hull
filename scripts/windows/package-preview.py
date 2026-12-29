"""Build an auditable Windows x64 preview or release archive from checked binaries."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import stat
import struct
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


ROOT = Path(__file__).resolve().parents[2]
DRIVER_STEM = "cua-driver-rs-0.73.3-windows-x86_64"
DRIVER_HASH = "c0ee69bde9d6c28b269b75863539708b2fed0dcefd8e3ce88e35bf06aae9c183"
DRIVER_FILES = (
    "cua-driver.exe",
    "cua-driver-uia.exe",
    "cua-cursor-theme.exe",
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
)
EXECUTABLES = (
    "hull-app.exe",
    "hull.exe",
    "hull-updater.exe",
    "cua-driver/cua-driver.exe",
    "cua-driver/cua-driver-uia.exe",
    "cua-driver/cua-cursor-theme.exe",
)
FILES = (*EXECUTABLES, "cua-driver/LICENSE", "cua-driver/THIRD_PARTY_NOTICES.md",
         "licenses/hound-3.5.1.txt", "LICENSE", "README.txt", "SHA256SUMS.txt")


def regular_file(path: Path) -> bytes:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
        raise ValueError(f"not a regular non-reparse file: {path}")
    return path.read_bytes()


def x64_pe(data: bytes, name: str) -> None:
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError(f"not a PE executable: {name}")
    offset = struct.unpack_from("<I", data, 0x3C)[0]
    if offset + 6 > len(data) or data[offset:offset + 6] != b"PE\0\0\x64\x86":
        raise ValueError(f"not a Windows x64 executable: {name}")


def imported_dlls(data: bytes, name: str) -> set[str]:
    x64_pe(data, name)
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    section_count = struct.unpack_from("<H", data, pe + 6)[0]
    optional_size = struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    if struct.unpack_from("<H", data, optional)[0] != 0x20B or optional_size < 128:
        raise ValueError(f"invalid PE32+ header: {name}")
    import_rva = struct.unpack_from("<I", data, optional + 120)[0]
    sections = optional + optional_size

    def file_offset(rva: int) -> int:
        for index in range(section_count):
            section = sections + index * 40
            virtual_size, start, raw_size, raw_start = struct.unpack_from("<IIII", data, section + 8)
            if start <= rva < start + max(virtual_size, raw_size):
                position = raw_start + rva - start
                if position < len(data):
                    return position
        raise ValueError(f"invalid PE import address in {name}")

    if not import_rva:
        return set()
    descriptor = file_offset(import_rva)
    dlls = set()
    for _ in range(512):
        fields = struct.unpack_from("<IIIII", data, descriptor)
        if not any(fields):
            return dlls
        start = file_offset(fields[3])
        end = data.index(b"\0", start, min(start + 256, len(data)))
        dlls.add(data[start:end].decode("ascii").upper())
        descriptor += 20
    raise ValueError(f"too many PE imports in {name}")


def entry(name: str, content: bytes) -> tuple[ZipInfo, bytes]:
    info = ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    info.compress_type = ZIP_DEFLATED
    info.external_attr = 0o100644 << 16
    return info, content


def package(bin_dir: Path, driver_zip: Path, output: Path, source_sha: str,
            release_tag: str | None = None) -> None:
    if not re.fullmatch(r"[0-9a-f]{40}", source_sha):
        raise ValueError("source SHA must be 40 lowercase hexadecimal characters")
    if release_tag is not None and not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+", release_tag):
        raise ValueError("release tag must be a Hull beta version")
    actual_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    if actual_sha != source_sha:
        raise ValueError(f"source checkout is {actual_sha}, expected {source_sha}")

    contents = {name: regular_file(bin_dir / name) for name in EXECUTABLES[:3]}
    driver_bytes = regular_file(driver_zip)
    if sha256(driver_bytes).hexdigest() != DRIVER_HASH:
        raise ValueError("Cua Driver 0.73.3 ZIP failed its pinned SHA-256")
    with ZipFile(driver_zip) as driver:
        for name in DRIVER_FILES:
            contents[f"cua-driver/{name}"] = driver.read(f"{DRIVER_STEM}/{name}")
    # Kept for compatibility with the existing Windows updater's fixed layout.
    contents["licenses/hound-3.5.1.txt"] = regular_file(
        ROOT / "assets" / "licenses" / "hound-3.5.1.txt"
    )
    contents["LICENSE"] = regular_file(ROOT / "LICENSE")
    readme = "windows-release.md" if release_tag else "windows-preview.md"
    contents["README.txt"] = regular_file(ROOT / "docs" / readme)
    if release_tag:
        if contents["README.txt"].count(b"VERSION") != 1:
            raise ValueError("release README must contain one version placeholder")
        contents["README.txt"] = contents["README.txt"].replace(
            b"VERSION", release_tag.encode("ascii")
        )

    hashes = {}
    for name in EXECUTABLES:
        imports = imported_dlls(contents[name], name)
        if any(dll.startswith(("MSVCP", "VCRUNTIME", "API-MS-WIN-CRT"))
               or dll in {"UCRTBASE.DLL", "MSVCRT.DLL"} for dll in imports):
            raise ValueError(f"Windows runtime DLL dependency in {name}")
        hashes[name] = sha256(contents[name]).hexdigest()
    contents["SHA256SUMS.txt"] = "".join(
        f"{hashes[name]}  {name}\n" for name in EXECUTABLES
    ).encode("ascii")
    if len(contents["SHA256SUMS.txt"]) > 1024 or set(contents) != set(FILES):
        raise ValueError("preview contents do not match the managed updater layout")

    output.mkdir(parents=True, exist_ok=True)
    archive_name = (f"Hull-{release_tag}-windows-x64.zip" if release_tag
                    else f"Hull-{source_sha}-windows-x64-preview.zip")
    archive = output / archive_name
    with ZipFile(archive, "x", compression=ZIP_DEFLATED, compresslevel=5) as zip_file:
        for name in FILES:
            info, content = entry(name, contents[name])
            zip_file.writestr(info, content, compresslevel=5)
    with ZipFile(archive) as zip_file:
        if zip_file.namelist() != list(FILES) or zip_file.testzip() is not None:
            raise ValueError("preview ZIP failed final layout or CRC verification")
        for name, digest in hashes.items():
            if sha256(zip_file.read(name)).hexdigest() != digest:
                raise ValueError(f"preview ZIP changed {name}")

    metadata = {
        "source_sha": source_sha,
        "archive": archive.name,
        "archive_sha256": sha256(regular_file(archive)).hexdigest(),
        "executables": hashes,
        "cua_driver_archive_sha256": DRIVER_HASH,
        "signed": False,
    }
    if release_tag:
        metadata["release_tag"] = release_tag
    (output / "BUILD.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(metadata, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--driver-zip", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source-sha", required=True)
    parser.add_argument("--release-tag", help="build a release-named ZIP with release instructions")
    args = parser.parse_args()
    package(args.bin_dir, args.driver_zip, args.output, args.source_sha, args.release_tag)
