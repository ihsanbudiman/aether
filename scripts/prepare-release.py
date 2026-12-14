"""Validate the complete release before signing. Run only on a fresh artifact directory."""
import hashlib
import re
import shutil
import sys
from pathlib import Path


def prepare(version, dist):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Expected a stable release version")
    prefix = f"Aether-{version}-"
    archives = ("linux-x86_64.tar.xz", "macos-arm64.zip", "windows-x86_64.zip")
    installers = ("linux-x86_64.deb", "macos-arm64.dmg", "windows-x86_64-setup.exe")
    assets = [prefix + suffix for suffix in archives + installers]
    expected = set(assets) | {name + ".sha256" for name in assets}
    actual = {path.name for path in dist.iterdir()}
    if actual != expected:
        raise ValueError(f"Unexpected or missing files: {sorted(actual ^ expected)}")
    for name in assets:
        path = dist / name
        if not path.stat().st_size:
            raise ValueError(f"Empty download: {name}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if (dist / (name + ".sha256")).read_bytes() != f"{digest}  {name}\n".encode():
            raise ValueError(f"Checksum mismatch: {name}")

    # Up to 0.1.1 the client constructs this URL, then verifies the same signed bytes.
    for suffix in archives:
        archive = dist / (prefix + suffix)
        legacy = dist / f"rune-api-client-{version}-{suffix}"
        shutil.copyfile(archive, legacy)
        digest = (dist / (archive.name + ".sha256")).read_text().split()[0]
        (dist / (legacy.name + ".sha256")).write_text(f"{digest}  {legacy.name}\n")


if __name__ == "__main__":
    prepare(sys.argv[1], Path(sys.argv[2]))
