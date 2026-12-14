//! Updates belong to the installation, independent of the active workspace.
use super::{State, Update};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{digest, signature};
use semver::Version;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const RELEASES: &str = "https://github.com/ihsanbudiman/aether/releases";
const DESKTOP: &str = "rune-api-client";
const CLI: &str = "rune-run";
const VERSION: &str = env!("CARGO_PKG_VERSION");
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub struct Updater {
    pub managed: bool,
    pub automatic: bool,
    pub busy: bool,
    pub message: String,
    pub restart: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Startup,
    Install,
    Automatic(bool),
}

impl State {
    pub fn update_app(&mut self, action: Action) {
        if self.updater.busy || self.updater.restart {
            return;
        }
        let Some(sink) = self.sink.clone() else {
            return;
        };
        self.updater.busy = true;
        std::thread::spawn(move || {
            let mut status = Updater::default();
            if let Err(message) = status.run(action) {
                status.message = message.into();
            }
            sink.post(Update::Release(status));
        });
    }

    pub(super) fn received_release(&mut self, status: Updater) {
        if status.restart {
            self.notify(&status.message);
        }
        self.updater = status;
    }
}

impl Updater {
    fn run(&mut self, action: Action) -> Result<()> {
        let Ok(exe) = std::env::current_exe() else {
            return Ok(());
        };
        let Some(root) = installation(&exe) else {
            return Ok(());
        };
        self.managed = true;
        let automatic = root.join("automatic");
        self.automatic = automatic.is_file();
        let _lock = lock_current(&root, &exe)?;
        match action {
            Action::Startup if !self.automatic => return Ok(()),
            Action::Automatic(enable) => {
                if enable && !self.automatic {
                    File::create_new(&automatic).map_err(|_| "Could not enable updates.")?;
                } else if !enable && self.automatic {
                    fs::remove_file(automatic).map_err(|_| "Could not disable updates.")?;
                }
                self.automatic = enable;
                if !enable {
                    return Ok(());
                }
            }
            _ => {}
        }
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .user_agent(concat!("Aether/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "Could not start update check.")?;
        let mut manifest = String::new();
        client
            .get(format!(
                "{RELEASES}/latest/download/stable-linux-x86_64.txt"
            ))
            .timeout(Duration::from_secs(20))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|_| "Could not check GitHub Releases.")?
            .take(1025)
            .read_to_string(&mut manifest)
            .map_err(|_| "Could not read release.")?;
        let release = Release::verify(&manifest, &public_key())?;
        if !release.newer_than(VERSION) {
            self.message = "Aether is up to date.".into();
            return Ok(());
        }
        let response = client
            .get(format!(
                "{RELEASES}/download/v{}/{}.tar.xz",
                release.version,
                release.package()
            ))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|_| "Update download failed.")?;
        release.install(&root, response)?;
        self.restart = true;
        self.message = format!("Aether {} installed. Restart to use it.", release.version);
        Ok(())
    }
}

fn installation(exe: &Path) -> Option<PathBuf> {
    let root = exe.parent()?.parent()?;
    (exe.file_name()? == DESKTOP
        && root.file_name()? == ".aether-client"
        && exe.parent()?.file_name()?.to_str()?.starts_with("build."))
    .then(|| root.to_owned())
}

// Both installer scripts also hold this directory lock. An older process
// must never apply a download over an already upgraded installation.
fn lock_current(root: &Path, exe: &Path) -> Result<File> {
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

fn public_key() -> Vec<u8> {
    // Ed25519 SubjectPublicKeyInfo is a fixed DER prefix and a 32-byte key.
    let pem = include_str!("../../../packaging/release.pub");
    let der = STANDARD.decode(pem.lines().nth(1).unwrap()).unwrap();
    der[12..].to_vec()
}

struct Release {
    version: Version,
    hash: String,
}

impl Release {
    fn verify(manifest: &str, key: &[u8]) -> Result<Self> {
        const INVALID: &str = "Invalid release signature or metadata.";
        if manifest.len() > 1024 {
            return Err(INVALID);
        }
        let (line, encoded) = manifest.trim_end().split_once('\n').ok_or(INVALID)?;
        let sig = STANDARD.decode(encoded).map_err(|_| INVALID)?;
        signature::UnparsedPublicKey::new(&signature::ED25519, key)
            .verify(line.as_bytes(), &sig)
            .map_err(|_| INVALID)?;
        let (version, hash) = line.split_once(' ').ok_or(INVALID)?;
        let version = Version::parse(version).map_err(|_| INVALID)?;
        if !version.pre.is_empty()
            || !version.build.is_empty()
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(INVALID);
        }
        Ok(Self {
            version,
            hash: hash.into(),
        })
    }

    fn newer_than(&self, current: &str) -> bool {
        self.version > Version::parse(current).unwrap()
    }

    fn package(&self) -> String {
        format!("rune-api-client-{}-linux-x86_64", self.version)
    }

    fn install(&self, root: &Path, mut source: impl Read) -> Result<()> {
        const DISK: &str = "Cannot write update. Check space and permissions.";
        const INVALID: &str = "Update archive failed verification.";
        let stage = tempfile::tempdir_in(root).map_err(|_| DISK)?;
        let archive = stage.path().join("download.tar.xz");
        let mut file = File::create(&archive).map_err(|_| DISK)?;
        let mut hash = digest::Context::new(&digest::SHA256);
        let mut remaining = 256 * 1024 * 1024usize;
        let mut buffer = [0; 65536];
        loop {
            let count = source
                .read(&mut buffer)
                .map_err(|_| "Update download interrupted.")?;
            if count == 0 {
                break;
            }
            remaining = remaining.checked_sub(count).ok_or(INVALID)?;
            hash.update(&buffer[..count]);
            file.write_all(&buffer[..count]).map_err(|_| DISK)?;
        }
        drop(file);
        if hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            != self.hash
        {
            return Err(INVALID);
        }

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
    use ring::signature::KeyPair;

    #[test]
    fn only_signed_newer_stable_versions_qualify() {
        assert_eq!(public_key().len(), 32);
        let pair = signature::Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let sign = |version: &str| {
            let line = format!("{version} {}", "a".repeat(64));
            format!("{line}\n{}\n", STANDARD.encode(pair.sign(line.as_bytes())))
        };
        let check = |text: &str| Release::verify(text, pair.public_key().as_ref());
        let signed = sign("0.10.0");
        let release = check(&signed).unwrap();
        assert!(release.newer_than("0.9.9"));
        assert!(!release.newer_than("0.10.0"));
        assert!(!release.newer_than("1.0.0"));
        assert!(check(&signed.replacen("0.10", "0.11", 1)).is_err());
        assert!(check(&signed.replacen("aaa", "aaa0", 1)).is_err());
        assert!(Release::verify(&signed, &public_key()).is_err());
        for bad in ["1.0.0-beta", "1.0.0+build", "0.1", "01.0.0", "../../"] {
            assert!(check(&sign(bad)).is_err());
        }
    }

    #[test]
    fn failed_download_keeps_both_binaries_and_success_switches_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join(".aether-client");
        let old = root.join("build.12345678");
        fs::create_dir_all(&old).unwrap();
        symlink("build.12345678", root.join("current")).unwrap();
        let exe = old.join(DESKTOP);
        assert_eq!(installation(&exe).unwrap(), root);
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
        assert!(release.install(&root, &archive.stdout[..10]).is_err());
        let check = |expected: &str| {
            for name in [DESKTOP, CLI] {
                assert_eq!(
                    fs::read_to_string(root.join("current").join(name)).unwrap(),
                    expected
                );
            }
        };
        check("original");
        release.install(&root, archive.stdout.as_slice()).unwrap();
        check("replacement");
        drop(lock);
        assert!(lock_current(&root, &exe).is_err());
    }
}
