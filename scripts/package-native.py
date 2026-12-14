"""Package and check the macOS and Windows release binaries from the workspace root."""
import hashlib
import json
import plistlib
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

APP = "Aether API Client"
TARGETS = {"macos-arm64": "aarch64-apple-darwin", "windows-x86_64": "x86_64-pc-windows-msvc"}


def run(*args):
    subprocess.run(args, check=True)


def mac_app(stage, binary, version):
    app = stage / f"{APP}.app"
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    shutil.copy(binary, contents / "MacOS" / APP)
    icons = stage.parent / "Aether.iconset"
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            pixels = str(size * scale)
            run("sips", "-s", "format", "png", "-z", pixels, pixels, "packaging/rune-api-client.svg",
                "--out", icons / f"icon_{size}x{size}{suffix}.png")
    run("iconutil", "-c", "icns", icons, "-o", contents / "Resources/Aether.icns")
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleName": APP,
        "CFBundleExecutable": APP,
        "CFBundleIdentifier": "com.github.ihsanbudiman.aether",
        "CFBundlePackageType": "APPL",
        "CFBundleIconFile": "Aether.icns",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "NSHighResolutionCapable": True,
    }))
    run("codesign", "--force", "--sign", "-", app)


def check_windows_update(binary, root):
    # Use a disposable launch path. No restart flag: the helper must never open the UI.
    import msvcrt
    folder = root / "update"
    folder.mkdir()
    current = folder / binary.name
    current.write_bytes(b"old version")
    helper = folder / ".aether-update.exe"
    shutil.copy(binary, helper)
    with (folder / ".aether-update.lock").open("w+b") as lock:
        msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        process = subprocess.Popen([helper, "--finish-update", str(current.stat().st_mtime_ns)])
        try:
            process.wait(timeout=0.5)
            raise RuntimeError("Update did not wait for the running app")
        except subprocess.TimeoutExpired:
            pass
        msvcrt.locking(lock.fileno(), msvcrt.LK_UNLCK, 1)
    if process.wait(timeout=15) != 0 or current.read_bytes() != binary.read_bytes():
        raise RuntimeError("Desktop update failed")

    # A second instance may keep the executable open past the retry limit.
    # Leave the restart flag clear so the fixture never launches the desktop.
    current.write_bytes(b"version still in use")
    shutil.copy(binary, helper)
    with current.open("rb") as opened:
        subprocess.run([helper, "--finish-update", str(current.stat().st_mtime_ns)],
                       timeout=15, check=True)
        if opened.read() != b"version still in use" or (folder / ".aether-update.lock").stat().st_size != 2:
            raise RuntimeError("A blocked Windows replacement was not reported")


def package(platform, root):
    target = TARGETS[platform]
    if f"host: {target}" not in subprocess.check_output(["rustc", "-vV"], text=True).splitlines():
        raise SystemExit(f"Expected a native {target} Rust toolchain")
    metadata = root / "metadata.json"
    with metadata.open("wb") as output:
        subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1",
                        "--filter-platform", target], stdout=output, check=True)
    data = json.loads(metadata.read_bytes())
    version = next(p["version"] for p in data["packages"]
                   if p["name"] == "desktop" and p["id"] in data["workspace_members"])
    build = Path(data["target_directory"]) / "release"
    stage = root / f"rune-api-client-{version}-{platform}"
    stage.mkdir()
    run(sys.executable, "scripts/package-licenses.py", metadata, stage / "THIRD_PARTY_LICENSES.txt",
        f"cargo metadata --locked --filter-platform {target}",
        datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))
    mac = platform == "macos-arm64"
    cli = "rune-run" if mac else "rune-run.exe"
    shutil.copy(build / cli, stage / cli)
    if mac:
        mac_app(stage, build / "desktop", version)
    else:
        shutil.copy(build / "desktop.exe", stage / f"{APP}.exe")

    dist = Path("target/dist")
    dist.mkdir(parents=True, exist_ok=True)
    archive = Path(shutil.make_archive(str(dist / stage.name), "zip", root, stage.name))
    check = root / "check"
    if mac:
        run("ditto", "-x", "-k", archive, check)
        run("codesign", "--verify", "--strict", check / stage.name / f"{APP}.app")
    else:
        shutil.unpack_archive(archive, check)
        if (check / stage.name / f"{APP}.exe").stat().st_size == 0:
            raise SystemExit("Empty Windows executable")
        check_windows_update(check / stage.name / f"{APP}.exe", root)
    binary = check / stage.name / cli
    if subprocess.check_output([binary, "--version"], text=True).strip() != f"rune-run {version}":
        raise SystemExit("CLI version does not match desktop version")
    run(sys.executable, "scripts/check-runner.py", binary)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_suffix(".zip.sha256").write_bytes(f"{digest}  {archive.name}\n".encode())
    print(archive)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        package(sys.argv[1], Path(tmp))
