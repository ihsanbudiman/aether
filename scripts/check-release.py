"""Exercise publication with synthetic downloads and a disposable signing key."""
import hashlib
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
VERSION = "1.2.3"
ARCHIVES = {"linux-x86_64": "tar.xz", "macos-arm64": "zip", "windows-x86_64": "zip"}


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        self.prepare = [sys.executable, SCRIPTS / "prepare-release.py", VERSION, self.dist]
        for suffix in ("linux-x86_64.deb", "macos-arm64.dmg", "windows-x86_64-setup.exe",
                       "linux-x86_64.tar.xz", "macos-arm64.zip", "windows-x86_64.zip"):
            name = f"Aether-{VERSION}-{suffix}"
            data = suffix.encode()
            (self.dist / name).write_bytes(data)
            (self.dist / (name + ".sha256")).write_text(f"{hashlib.sha256(data).hexdigest()}  {name}\n")

    def test_incomplete_or_modified_installers_stop_publication(self):
        dmg = self.dist / f"Aether-{VERSION}-macos-arm64.dmg"
        dmg.write_bytes(b"modified")
        for error in ("Checksum mismatch", "Unexpected or missing files"):
            result = subprocess.run(self.prepare, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
            self.assertFalse(list(self.dist.glob("rune-api-client-*")))
            if dmg.exists():
                dmg.rename(self.root / dmg.name)

    def test_old_and_new_clients_can_use_the_same_signed_manifest(self):
        subprocess.run(self.prepare, check=True)
        key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
        public = self.root / "packaging/release.pub"
        public.parent.mkdir()
        subprocess.run(["openssl", "pkey", "-pubout", "-out", public], input=key, check=True)
        subprocess.run([SCRIPTS / "sign-release.sh", VERSION, self.dist], cwd=self.root,
                       env={**os.environ, "AETHER_RELEASE_KEY": key.decode()}, check=True)
        for platform, extension in ARCHIVES.items():
            suffix = f"{VERSION}-{platform}.{extension}"
            data = (self.dist / f"Aether-{suffix}").read_bytes()
            self.assertEqual((self.dist / f"rune-api-client-{suffix}").read_bytes(), data)
            message, signature = (self.dist / f"stable-{platform}.txt").read_text().splitlines()
            prefix = "" if platform == "linux-x86_64" else platform + " "
            self.assertEqual(message, f"{prefix}{VERSION} {hashlib.sha256(data).hexdigest()}")
            self.assertTrue(signature)


if __name__ == "__main__":
    unittest.main()
