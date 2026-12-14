use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

pub(super) const PLATFORM: &str = "linux-x86_64";
pub(super) const EXTENSION: &str = "tar.xz";
const DESKTOP: &str = "rune-api-client";
const CLI: &str = "rune-run";

pub(super) fn preference(root: &Path) -> Result<(PathBuf, bool)> {
    Ok((root.join("automatic"), true))
}

pub(super) fn relaunch(root: &Path, _: &Path) -> PathBuf {
    root.join("current").join(DESKTOP)
}

pub(super) fn installation(exe: &Path) -> Option<PathBuf> {
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    let root = exe.parent()?.parent()?;
    (exe.file_name()? == DESKTOP
        && root.file_name()? == ".aether-client"
        && exe.parent()?.file_name()?.to_str()?.starts_with("build."))
    .then(|| root.to_owned())
}

// Both installer scripts also hold this directory lock. An older process
// must never apply a download over an already upgraded installation.
pub(super) fn lock_current(root: &Path, exe: &Path) -> Result<File> {
    let lock = File::open(root).map_err(|_| "Installation unavailable.")?;
    lock.try_lock()
        .map_err(|_| "Another update is in progress.")?;
    if root
        .join("current")
        .join(DESKTOP)
        .canonicalize()
        .ok()
        .as_deref()
        != Some(exe)
    {
        return Err("Installation changed. Restart Aether.");
    }
    Ok(lock)
}

impl Release {
    pub(super) fn activate(
        &self,
        root: &Path,
        stage: &tempfile::TempDir,
        archive: &Path,
        _running: SystemTime,
    ) -> Result<()> {
        // Extract only the two signed executables, never run a downloaded installer.
        let build = tempfile::Builder::new()
            .prefix("build.")
            .rand_bytes(8)
            .tempdir_in(root)
            .map_err(|_| DISK)?;
        let status = Command::new("/usr/bin/tar")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir(build.path())
            .arg("-xJf")
            .arg(archive)
            .arg("--strip-components=1")
            .args([DESKTOP, CLI].map(|name| format!("{}/{name}", self.package())))
            .status()
            .map_err(|_| "Install tar and xz to update Aether.")?;
        if !status.success() {
            return Err(INVALID);
        }
        for name in [DESKTOP, CLI] {
            let path = build.path().join(name);
            let meta = path.symlink_metadata().map_err(|_| INVALID)?;
            if !meta.is_file() || meta.len() == 0 || meta.permissions().mode() & 0o111 == 0 {
                return Err(INVALID);
            }
        }
        let current = root.join("current");
        let old = fs::read_link(&current).map_err(|_| DISK)?;
        let link = stage.path().join("next");
        symlink(build.path().file_name().unwrap(), &link).map_err(|_| DISK)?;
        fs::rename(link, current).map_err(|_| DISK)?;
        let _ = build.keep();
        if old.file_name() == Some(old.as_os_str())
            && old.to_string_lossy().starts_with("build.")
            && !root.join(&old).is_symlink()
        {
            let old = root.join(old);
            for name in [DESKTOP, CLI] {
                let _ = fs::remove_file(old.join(name));
            }
            let _ = fs::remove_dir(old);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_download_keeps_both_binaries_and_success_switches_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join(".aether-client");
        let old = root.join("build.12345678");
        fs::create_dir_all(&old).unwrap();
        symlink("build.12345678", root.join("current")).unwrap();
        let exe = old.join(DESKTOP);
        assert_eq!(
            installation(&exe).as_deref(),
            cfg!(target_arch = "x86_64").then_some(root.as_path())
        );
        assert!(installation(Path::new("/usr/bin/rune-api-client")).is_none());
        let mut release = Release {
            version: Version::new(1, 0, 0),
            hash: String::new(),
        };
        let package = dir.path().join(release.package());
        fs::create_dir(&package).unwrap();
        for name in [DESKTOP, CLI] {
            fs::write(old.join(name), "original").unwrap();
            let file = package.join(name);
            fs::write(&file, "replacement").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let lock = lock_current(&root, &exe).unwrap();
        assert!(lock_current(&root, &exe).is_err());
        drop(lock);
        let running = exe.metadata().unwrap().modified().unwrap();
        let archive = Command::new("tar")
            .current_dir(dir.path())
            .args(["-cJf", "-", &release.package()])
            .output()
            .unwrap();
        assert!(archive.status.success());
        release.hash = digest::digest(&digest::SHA256, &archive.stdout)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(
            release
                .install(&root, &archive.stdout[..10], &exe, running)
                .is_err()
        );
        let check = |expected: &str| {
            for name in [DESKTOP, CLI] {
                assert_eq!(
                    fs::read_to_string(root.join("current").join(name)).unwrap(),
                    expected
                );
            }
        };
        check("original");
        release
            .install(&root, archive.stdout.as_slice(), &exe, running)
            .unwrap();
        check("replacement");
        assert!(lock_current(&root, &exe).is_err());
    }
}
