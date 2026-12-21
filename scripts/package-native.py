"""Package and check the macOS and Windows release binaries from the workspace root."""
import base64
import hashlib
import json
import os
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
    shutil.copy(stage / "THIRD_PARTY_LICENSES.txt", contents / "Resources")
    run("codesign", "--force", "--sign", "-", app)


def mac_dmg(stage, output):
    import dmgbuild

    app = stage / f"{APP}.app"
    background = stage.parent / "background.png"
    retina = stage.parent / "background@2x.png"
    # sips does not load external images from SVG files.
    svg = stage.parent / "background.svg"
    template = Path("packaging/dmg-background.svg").read_text()
    artwork = Path("packaging/aether-dark.webp")
    if template.count(f'xlink:href="{artwork.name}"') != 1:
        raise SystemExit("Missing Aether portrait in the DMG template")
    portrait = base64.b64encode(artwork.read_bytes()).decode("ascii")
    svg.write_text(template.replace(artwork.name, f"data:image/webp;base64,{portrait}"))
    run("sips", "-s", "format", "png", svg, "--out", retina)
    run("sips", "-Z", "720", retina, "--out", background)
    dmgbuild.build_dmg(str(output), APP, settings={
        "format": "UDZO",
        "files": [str(app)],
        "symlinks": {"Applications": "/Applications"},
        "icon": str(app / "Contents/Resources/Aether.icns"),
        "background": str(background),
        "window_rect": ((120, 120), (720, 360)),
        "icon_size": 104,
        "text_size": 14,
        "icon_locations": {app.name: (108, 168), "Applications": (308, 168)},
    })
    mount = stage.parent / "mounted"
    mount.mkdir()
    run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, output)
    try:
        run("codesign", "--verify", "--strict", mount / app.name)
        if (mount / "Applications").readlink() != Path("/Applications"):
            raise SystemExit("Wrong DMG install destination")
        if not (mount / ".DS_Store").is_file() or not (mount / ".background.tiff").is_file():
            raise SystemExit("Missing DMG layout")
    finally:
        run("hdiutil", "detach", mount)


def windows_setup(stage, output, version):
    from PIL import Image

    compiler = shutil.which("ISCC.exe") or Path(os.environ["ProgramFiles(x86)"]) / "Inno Setup 6/ISCC.exe"
    icon = stage.parent / "Aether.ico"
    with Image.open("design/logos/02-port.png") as image:
        image.save(icon)
    run(compiler, f"/DAppVersion={version}", f"/DStage={stage}", f"/DAppIcon={icon}",
        f"/O{output.parent}", f"/F{output.stem}", "packaging/windows.iss")


def checksum(path):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    path.with_name(path.name + ".sha256").write_bytes(f"{digest}  {path.name}\n".encode())
    print(path)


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
    mac = platform == "macos-arm64"
    rustc = subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
    intel_mac = mac and "host: x86_64-apple-darwin" in rustc
    if not intel_mac and f"host: {target}" not in rustc:
        raise SystemExit(f"Unexpected Rust host for {platform}")
    metadata = root / "metadata.json"
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]
    if intel_mac:
        command.extend(["--filter-platform", "x86_64-apple-darwin"])
    with metadata.open("wb") as output:
        subprocess.run(command, stdout=output, check=True)
    data = json.loads(metadata.read_bytes())
    version = next(p["version"] for p in data["packages"]
                   if p["name"] == "desktop" and p["id"] in data["workspace_members"])
    target_dir = Path(data["target_directory"])
    build = (target_dir / target if intel_mac else target_dir) / "release"
    stage = root / f"rune-api-client-{version}-{platform}"
    stage.mkdir()
    run(sys.executable, "scripts/package-licenses.py", metadata, stage / "THIRD_PARTY_LICENSES.txt",
        " ".join(command), datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))
    cli = "rune-run" if mac else "rune-run.exe"
    if intel_mac:
        # Run the extracted CLI on the Intel host without dropping the Apple silicon slice.
        run("lipo", "-create", build / cli, target_dir / "release" / cli, "-output", stage / cli)
        run("codesign", "--force", "--sign", "-", stage / cli)
    else:
        shutil.copy(build / cli, stage / cli)
    if mac:
        mac_app(stage, build / "desktop", version)
    else:
        shutil.copy(build / "desktop.exe", stage / f"{APP}.exe")

    dist = target_dir / "dist"
    dist.mkdir(parents=True, exist_ok=True)
    # Keep the original folder inside the ZIP for clients released before the rename.
    name = f"Aether-{version}-{platform}"
    archive = Path(shutil.make_archive(str(dist / name), "zip", root, stage.name))
    check = root / "check"
    if mac:
        run("ditto", "-x", "-k", archive, check)
        app = check / stage.name / f"{APP}.app"
        run("lipo", app / "Contents/MacOS" / APP, "-verify_arch", "arm64")
        architectures = ["arm64", "x86_64"] if intel_mac else ["arm64"]
        run("lipo", check / stage.name / cli, "-verify_arch", *architectures)
        run("codesign", "--verify", "--strict", app)
    else:
        shutil.unpack_archive(archive, check)
        if (check / stage.name / f"{APP}.exe").stat().st_size == 0:
            raise SystemExit("Empty Windows executable")
        check_windows_update(check / stage.name / f"{APP}.exe", root)
    binary = check / stage.name / cli
    if subprocess.check_output([binary, "--version"], text=True).strip() != f"rune-run {version}":
        raise SystemExit("CLI version does not match desktop version")
    run(sys.executable, "scripts/check-runner.py", binary)
    checksum(archive)
    if mac:
        installer = dist / f"{name}.dmg"
        mac_dmg(stage, installer)
    else:
        installer = dist / f"{name}-setup.exe"
        windows_setup(stage, installer, version)
    checksum(installer)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        package(sys.argv[1], Path(tmp))
