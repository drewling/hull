#!/usr/bin/env python3
"""Package a Windows release and verify its signature against the publisher pin."""

import argparse
from hashlib import file_digest
import json
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile


EXECUTABLES = (
    "hull-app.exe",
    "hull.exe",
    "hull-updater.exe",
    "cua-driver/cua-driver.exe",
    "cua-driver/cua-driver-uia.exe",
    "cua-driver/cua-cursor-theme.exe",
)
SUPPORT_FILES = (
    "LICENSE",
    "README.txt",
    "cua-driver/LICENSE",
    "cua-driver/THIRD_PARTY_NOTICES.md",
    "licenses/hound-3.5.1.txt",
)
ARCHIVE_LIMIT = 512 * 1024 * 1024
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")


def sha256(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def stage_assets(args, folder):
    archive = folder / f"Hull-{args.tag}-windows-x64.zip"
    with ZipFile(archive, "w", compression=ZIP_DEFLATED) as package:
        for name in (*EXECUTABLES, *SUPPORT_FILES):
            with (args.layout / name).open("rb") as source, package.open(name, "w") as member:
                shutil.copyfileobj(source, member)
        checksums = []
        for name in EXECUTABLES:
            with package.open(name) as executable:
                checksums.append(f"{file_digest(executable, 'sha256').hexdigest()}  {name}\n")
        package.writestr("SHA256SUMS.txt", "".join(checksums))
        if sum(member.file_size for member in package.infolist()) > ARCHIVE_LIMIT:
            raise ValueError("Windows payload exceeds the updater's unpacked size limit")

    length = archive.stat().st_size
    if length > ARCHIVE_LIMIT:
        raise ValueError("Windows ZIP exceeds the updater's download size limit")
    manifest = folder / "windows-release.json"
    signature = folder / "windows-release.sig"
    digest = sha256(archive)
    manifest.write_bytes(json.dumps({
        "schema": 1,
        "product": "hull",
        "platform": "windows-x64",
        "version": args.tag,
        "archive": archive.name,
        "archive_bytes": length,
        "sha256": digest,
    }, separators=(",", ":")).encode("ascii"))
    subprocess.run([
        args.openssl, "pkeyutl", "-sign", "-rawin", "-inkey", args.signing_key,
        "-in", manifest, "-out", signature,
    ], check=True, stdin=subprocess.DEVNULL)
    if signature.stat().st_size != 64:
        raise ValueError("expected a 64-byte Ed25519 manifest signature")
    with TemporaryDirectory(prefix="hull-publisher-") as scratch:
        public_key = Path(scratch) / "publisher.der"
        public_key.write_bytes(ED25519_SPKI_PREFIX + args.publisher_key.read_bytes())
        subprocess.run([
            args.openssl, "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
            "-inkey", public_key, "-in", manifest, "-sigfile", signature,
        ], check=True, stdin=subprocess.DEVNULL)
    (folder / "SHA256SUMS.txt").write_bytes(f"{digest}  {archive.name}\n".encode("ascii"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--layout", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path, help="new asset directory")
    parser.add_argument("--signing-key", required=True, type=Path, help="publisher Ed25519 PEM key")
    parser.add_argument("--publisher-key", required=True, type=Path, help="32-byte pinned public key")
    parser.add_argument("--openssl", default="openssl")
    args = parser.parse_args()
    if len(args.tag) > 100 or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?", args.tag):
        parser.error("expected a vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-PRERELEASE tag")
    if args.publisher_key.stat().st_size != 32:
        parser.error("expected a raw 32-byte Ed25519 publisher pin")
    if args.output.exists():
        parser.error("output directory already exists")
    args.layout = args.layout.resolve(strict=True)
    signer = args.signing_key.resolve(strict=True)
    for name in (*EXECUTABLES, *SUPPORT_FILES):
        input_file = args.layout / name
        if input_file.resolve() != input_file or not input_file.is_file():
            parser.error(f"expected a regular release input: {name}")
        if input_file.samefile(signer):
            parser.error(f"a release input points to the signer: {name}")
    with TemporaryDirectory(prefix="hull-release-", dir=args.output.parent) as scratch:
        assets = Path(scratch) / "assets"
        assets.mkdir()
        stage_assets(args, assets)
        assets.rename(args.output)


if __name__ == "__main__":
    main()
