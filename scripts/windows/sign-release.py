"""Sign a checked Windows release archive with the publisher's Ed25519 key."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import stat
import subprocess
from zipfile import ZipFile

from windows_layout import EXECUTABLES, FILES

SPKI_ED25519_PREFIX = bytes.fromhex("302a300506032b6570032100")


def read_regular(path: Path) -> bytes:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
        raise ValueError(f"not a regular non-reparse file: {path}")
    return path.read_bytes()


def openssl_run(openssl: str, *args: str) -> bytes:
    result = subprocess.run([openssl, *args], capture_output=True, check=False)
    if result.returncode != 0:
        raise ValueError("OpenSSL could not sign or verify the Windows release")
    return result.stdout


def sign(build_dir: Path, output: Path, tag: str, source_sha: str,
         private_key: Path, publisher_key: str, openssl: str) -> None:
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+", tag):
        raise ValueError("invalid Hull beta release tag")
    if not re.fullmatch(r"[0-9a-f]{40}", source_sha):
        raise ValueError("invalid source SHA")
    if not re.fullmatch(r"[0-9a-f]{64}", publisher_key):
        raise ValueError("invalid Ed25519 publisher key")
    metadata = json.loads(read_regular(build_dir / "BUILD.json"))
    archive_name = f"Hull-{tag}-windows-x64.zip"
    if (metadata.get("source_sha") != source_sha or metadata.get("release_tag") != tag
            or metadata.get("publisher_key") != publisher_key
            or metadata.get("archive") != archive_name or metadata.get("signed") is not False):
        raise ValueError("Windows build metadata does not match the release")
    archive = build_dir / archive_name
    if archive.lstat().st_size > 512 * 1024 * 1024:
        raise ValueError("Windows archive exceeds the updater size limit")
    archive_bytes = read_regular(archive)
    if sha256(archive_bytes).hexdigest() != metadata.get("archive_sha256"):
        raise ValueError("Windows release archive differs from its build metadata")
    with ZipFile(archive) as package:
        if package.namelist() != list(FILES):
            raise ValueError("Windows release archive has an invalid layout or CRC")
        if (sum(member.file_size for member in package.infolist()) > 512 * 1024 * 1024
                or any(member.is_dir() or member.external_attr >> 16 != 0o100644
                       for member in package.infolist())):
            raise ValueError("Windows release archive has an unsafe entry")
        if package.testzip() is not None:
            raise ValueError("Windows archive failed CRC verification")
        hashes = metadata.get("executables")
        if not isinstance(hashes, dict) or set(hashes) != set(EXECUTABLES):
            raise ValueError("Windows executable hashes are incomplete")
        for name in EXECUTABLES:
            if sha256(package.read(name)).hexdigest() != hashes[name]:
                raise ValueError(f"Windows executable changed: {name}")
        checksums = "".join(f"{hashes[name]}  {name}\n" for name in EXECUTABLES)
        if package.read("SHA256SUMS.txt") != checksums.encode("ascii"):
            raise ValueError("Windows executable checksums do not match")
        readme = package.read("README.txt")
        if archive_name.encode("ascii") not in readme or b"unsigned development preview" in readme:
            raise ValueError("Windows release README is not versioned for this archive")

    read_regular(private_key)
    public_der = openssl_run(openssl, "pkey", "-in", str(private_key), "-pubout", "-outform", "DER")
    if public_der != SPKI_ED25519_PREFIX + bytes.fromhex(publisher_key):
        raise ValueError("private signer does not match the compiled publisher key")

    manifest = json.dumps({
        "schema": 1,
        "product": "hull",
        "platform": "windows-x64",
        "version": tag,
        "archive": archive_name,
        "archive_bytes": len(archive_bytes),
        "sha256": sha256(archive_bytes).hexdigest(),
    }, separators=(",", ":")).encode("ascii") + b"\n"
    if len(manifest) > 4096:
        raise ValueError("Windows release manifest exceeds the updater limit")
    output.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(archive, output / archive_name)
    if sha256(read_regular(output / archive_name)).digest() != sha256(archive_bytes).digest():
        raise ValueError("Windows release archive changed while copying")
    manifest_path = output / "windows-release.json"
    signature_path = output / "windows-release.sig"
    manifest_path.write_bytes(manifest)
    openssl_run(openssl, "pkeyutl", "-sign", "-rawin", "-inkey", str(private_key),
                "-in", str(manifest_path), "-out", str(signature_path))
    if len(read_regular(signature_path)) != 64:
        raise ValueError("Windows release signature must be 64 bytes")
    public_pem = output / "publisher-public.pem"
    try:
        public_pem.write_bytes(openssl_run(openssl, "pkey", "-in", str(private_key), "-pubout"))
        openssl_run(openssl, "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey",
                    str(public_pem), "-in", str(manifest_path), "-sigfile", str(signature_path))
    finally:
        public_pem.unlink(missing_ok=True)
    print(json.dumps({"archive": archive_name, "sha256": sha256(archive_bytes).hexdigest(),
                      "manifest": manifest_path.name, "signature": signature_path.name}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--source-sha", required=True)
    parser.add_argument("--private-key", type=Path, required=True)
    parser.add_argument("--publisher-key", required=True)
    parser.add_argument("--openssl", default="openssl")
    args = parser.parse_args()
    sign(args.build_dir, args.output, args.tag, args.source_sha,
         args.private_key, args.publisher_key, args.openssl)
