use super::*;

#[cfg(target_os = "macos")]
pub(super) const PLATFORM: &str = "macos-arm64";
#[cfg(windows)]
pub(super) const PLATFORM: &str = "windows-x86_64";
pub(super) const EXTENSION: &str = "zip";
#[cfg(target_os = "macos")]
const APP: &str = "Aether API Client.app";
#[cfg(windows)]
const APP: &str = "Aether API Client.exe";

pub(super) fn installation(exe: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if cfg!(target_arch = "aarch64")
        && exe.ends_with("Aether API Client.app/Contents/MacOS/Aether API Client")
    {
        return Some(exe.ancestors().nth(4)?.to_owned());
    }
    #[cfg(windows)]
    if cfg!(target_arch = "x86_64") && exe.file_name()? == APP {
        return Some(exe.parent()?.to_owned());
    }
    None
}

pub(super) fn preference(_: &Path) -> Result<(PathBuf, bool)> {
    let dir = storage::data_dir().map_err(|_| DISK)?;
    Ok((dir.join("automatic-updates-disabled"), false))
}

pub(super) fn relaunch(_: &Path, exe: &Path) -> PathBuf {
    exe.to_owned()
}

pub(super) fn lock_current(root: &Path, _exe: &Path) -> Result<File> {
    #[cfg(target_os = "macos")]
    let lock = File::open(root.join(APP));
    #[cfg(windows)]
    let lock = update_lock(root);
    let lock = lock.map_err(|_| DISK)?;
    lock.try_lock()
        .map_err(|_| "Another update is in progress.")?;
    #[cfg(windows)]
    lock.set_len(0).map_err(|_| DISK)?;
    Ok(lock)
}

impl Release {
    pub(super) fn activate(
        &self,
        root: &Path,
        stage: &tempfile::TempDir,
        archive: &Path,
        running: SystemTime,
    ) -> Result<()> {
        let extracted = stage.path().join("contents");
        fs::create_dir(&extracted).map_err(|_| DISK)?;
        #[cfg(target_os = "macos")]
        let status = Command::new("/usr/bin/ditto")
            .env_clear()
            .args(["-x", "-k"])
            .arg(archive)
            .arg(&extracted)
            .status();
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::CommandExt;
            let system = std::env::var_os("SystemRoot").ok_or("Cannot locate Windows.")?;
            Command::new(PathBuf::from(system).join("System32/tar.exe"))
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .current_dir(&extracted)
                .arg("-xf")
                .arg(archive)
                .arg(format!("{}/{APP}", self.package()))
                .status()
        };
        if !status.is_ok_and(|s| s.success()) {
            return Err("Cannot extract the signed update.");
        }
        let new = extracted.join(self.package()).join(APP);
        replace(&new, &root.join(APP), running)
    }
}

#[cfg(target_os = "macos")]
fn replace(new: &Path, current: &Path, running: SystemTime) -> Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let binary = new.join("Contents/MacOS/Aether API Client");
    if !binary.is_file()
        || !Command::new("/usr/bin/codesign")
            .env_clear()
            .args(["--verify", "--strict"])
            .arg(new)
            .status()
            .is_ok_and(|s| s.success())
    {
        return Err("The Mac app did not pass signature verification.");
    }
    if current
        .join("Contents/MacOS/Aether API Client")
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        != Some(running)
    {
        return Err(CHANGED);
    }
    // Swap on the same volume so a failed update never leaves a missing app.
    renameat_with(CWD, new, CWD, current, RenameFlags::EXCHANGE).map_err(|_| DISK)
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
#[test]
fn verified_zip_swaps_a_disposable_bundle_only_after_hash_and_signature_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut release = Release {
        version: Version::new(1, 2, 3),
        hash: String::new(),
    };
    let package = root.join(release.package());
    let contents = package.join(APP).join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    let binary = "Contents/MacOS/Aether API Client";
    fs::copy("/usr/bin/true", package.join(APP).join(binary)).unwrap();
    fs::write(
        contents.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>test.aether.fixture</string>
        <key>CFBundleExecutable</key><string>Aether API Client</string>
        <key>CFBundlePackageType</key><string>APPL</string>
        </dict></plist>"#,
    )
    .unwrap();
    let current = root.join(APP);
    fs::create_dir_all(current.join("Contents/MacOS")).unwrap();
    let exe = current.join(binary);
    fs::write(&exe, "original").unwrap();
    assert_eq!(installation(&exe).as_deref(), Some(root));
    assert!(installation(Path::new("/tmp/desktop")).is_none());
    let running = exe.metadata().unwrap().modified().unwrap();
    let archive = root.join("test.zip");
    let zip = || {
        assert!(
            Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(&package)
                .arg(&archive)
                .status()
                .unwrap()
                .success()
        );
        fs::read(&archive).unwrap()
    };
    let hash = |data: &[u8]| {
        digest::digest(&digest::SHA256, data)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let invalid = zip();
    release.hash = hash(&invalid);
    assert!(release.install(root, &invalid[..], &exe, running).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"original");
    assert!(
        Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(package.join(APP))
            .status()
            .unwrap()
            .success()
    );
    let data = zip();
    release.hash = hash(&data);
    assert!(release.install(root, &data[..10], &exe, running).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"original");
    assert_eq!(
        release.install(root, &data[..], &exe, SystemTime::UNIX_EPOCH),
        Err(CHANGED)
    );
    assert_eq!(fs::read(&exe).unwrap(), b"original");
    release.install(root, &data[..], &exe, running).unwrap();
    assert_eq!(
        fs::read(&exe).unwrap(),
        fs::read(package.join(APP).join(binary)).unwrap()
    );
}

#[cfg(windows)]
use windows::{replace, update_lock};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::finish_windows_update;
#[cfg(windows)]
pub(super) use windows::{keep_installation_lock, previous_update_failed, request_restart};
