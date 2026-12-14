//! Updates belong to the installation, independent of the active workspace.
use super::{State, Update};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{digest, signature};
use semver::Version;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::*;
#[cfg(any(target_os = "macos", windows))]
mod native;
#[cfg(windows)]
pub(crate) use native::finish_windows_update;
#[cfg(any(target_os = "macos", windows))]
use native::*;

const RELEASES: &str = "https://github.com/ihsanbudiman/aether/releases";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const DISK: &str = "Cannot write update. Check space and permissions.";
const INVALID: &str = "Update archive failed verification.";
const CHANGED: &str = "Installation changed. Restart Aether.";
const DAY: f64 = 24. * 60. * 60.;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default, Clone)]
pub struct Updater {
    pub managed: bool,
    pub automatic: bool,
    pub busy: bool,
    pub message: String,
    pub restart: Option<PathBuf>,
    pub latest: Option<Version>,
    activation_failed: bool,
    running: Option<SystemTime>,
    next: Option<f64>,
}

#[derive(Clone, Copy)]
pub enum Action {
    Startup,
    Install,
    Automatic(bool),
}

impl State {
    pub fn update_app(&mut self, action: Action) {
        if self.updater.busy || self.updater.restart.is_some() {
            return;
        }
        let Some(sink) = self.sink.clone() else {
            return;
        };
        let mut status = self.updater.clone();
        status.next = None;
        status.message.clear();
        self.updater.busy = true;
        std::thread::spawn(move || {
            if let Err(message) = status.run(action) {
                status.message = message.into();
            }
            sink.post(Update::Release(status));
        });
    }

    pub(super) fn received_release(&mut self, status: Updater) {
        if status.needs_attention() {
            self.notify(&status.message);
        }
        self.updater = status;
    }

    pub(super) fn poll_updates(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        if self.updater.automatic && !self.updater.busy && self.updater.restart.is_none() {
            let due = *self.updater.next.get_or_insert(now + DAY);
            if now >= due {
                self.update_app(Action::Startup);
                return true;
            }
            tx.wake_at(due);
        }
        false
    }

    pub fn restart_to_update(&mut self, tx: &mut rune::Tx) {
        self.restart(tx, false);
    }

    pub(super) fn restart(&mut self, _tx: &mut rune::Tx, discard_secrets: bool) {
        if self.workspace_busy() {
            return;
        }
        let Some(exe) = self.updater.restart.clone() else {
            return;
        };
        if self.runner.running
            || self.refreshes.active()
            || self
                .tabs
                .iter()
                .any(|t| t.running.is_some() || t.needs_confirmation())
            || self.configs.iter().any(|c| c.dirty(&self.ws))
        {
            self.notify("Save or discard edits and finish running requests before restarting.");
            return;
        }
        // Check the staged executable while the current worker still owns
        // any unsaved credentials, including edits the user chose to drop
        // only on a successful restart.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !exe
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                return self.notify("Cannot restart automatically. Close and reopen Aether.");
            }
        }
        self.discard_checkpoints();
        if !self.flush_for(super::Leave::Restart, "", discard_secrets) {
            return;
        }
        // An executable can pass preflight and still fail to launch. On Unix
        // execv releases the close-on-exec writer lock only on success and
        // never runs an invalid binary through a shell. The old process and
        // pending keyring edits survive launch errors.
        #[cfg(unix)]
        if let Ok(path) = std::ffi::CString::new(exe.as_os_str().as_encoded_bytes()) {
            let _ = nix::unistd::execv(&path, &[path.as_c_str()]);
        }
        #[cfg(windows)]
        if request_restart(&exe) {
            // The helper waits for this process to exit.
            if let Some(worker) = self.worker.take() {
                worker.close();
            }
            _tx.quit();
            return;
        }
        self.notify("Cannot restart automatically. Close and reopen Aether.");
    }
}

pub fn open_releases(s: &mut State) {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("/usr/bin/open");
    #[cfg(target_os = "linux")]
    let mut command = Command::new("xdg-open");
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    match command.arg(format!("{RELEASES}/latest")).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(_) => s.notify(RELEASES),
    }
}

fn automatic(marker: &Path, enabled_if_present: bool, action: Action) -> Result<bool> {
    let exists = marker.try_exists().map_err(|_| DISK)?;
    if let Action::Automatic(enable) = action {
        if enable != (exists == enabled_if_present) {
            if exists {
                fs::remove_file(marker).map_err(|_| DISK)?;
            } else {
                File::create_new(marker).map_err(|_| DISK)?;
            }
        }
        return Ok(enable);
    }
    Ok(exists == enabled_if_present)
}

impl Updater {
    pub fn needs_attention(&self) -> bool {
        self.activation_failed || self.available()
    }

    pub fn available(&self) -> bool {
        self.restart.is_some()
            || self
                .latest
                .as_ref()
                .is_some_and(|version| *version > Version::parse(VERSION).unwrap())
    }

    fn run(&mut self, action: Action) -> Result<()> {
        self.activation_failed = false;
        let exe = std::env::current_exe().map_err(|_| CHANGED)?;
        let root = installation(&exe);
        self.managed = root.is_some();
        if let Some(root) = &root {
            let (marker, enabled) = preference(root)?;
            self.automatic = automatic(&marker, enabled, action)?;
            #[cfg(windows)]
            if matches!(action, Action::Startup) && previous_update_failed(root) {
                self.activation_failed = true;
                return Err(
                    "The update could not replace Aether. Close other copies and choose Check and update now in Settings.",
                );
            }
            let modified = exe
                .metadata()
                .and_then(|m| m.modified())
                .map_err(|_| CHANGED)?;
            if *self.running.get_or_insert(modified) != modified {
                return Err(CHANGED);
            }
        }
        if !self.automatic && !matches!(action, Action::Install) {
            return Ok(());
        }
        self.latest = None;
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .user_agent(concat!("Aether/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "Could not start update check.")?;
        let Some(root) = root else {
            return self.check_only(&client);
        };
        let mut manifest = String::new();
        let response = client
            .get(format!("{RELEASES}/latest/download/stable-{PLATFORM}.txt"))
            .timeout(Duration::from_secs(20))
            .send()
            .map_err(|_| "Could not check GitHub Releases.")?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return self.check_only(&client);
        }
        response
            .error_for_status()
            .map_err(|_| "Could not check GitHub Releases.")?
            .take(1025)
            .read_to_string(&mut manifest)
            .map_err(|_| "Could not read release.")?;
        let release = Release::verify(&manifest, &public_key())?;
        self.latest = Some(release.version.clone());
        if !release.newer_than(VERSION) {
            self.message = "Aether is up to date.".into();
            return Ok(());
        }
        let running = self.running.ok_or(CHANGED)?;
        let response = client
            .get(format!(
                "{RELEASES}/download/v{}/Aether-{}-{PLATFORM}.{EXTENSION}",
                release.version, release.version
            ))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|_| "Update download failed.")?;
        release.install(&root, response, &exe, running)?;
        self.restart = Some(relaunch(&root, &exe));
        self.message = format!("Aether {} is ready. Restart to update.", release.version);
        Ok(())
    }

    // Unsigned release data is for display only, never an installation source.
    fn check_only(&mut self, client: &reqwest::blocking::Client) -> Result<()> {
        let mut data = Vec::new();
        client
            .get("https://api.github.com/repos/ihsanbudiman/aether/releases/latest")
            .timeout(Duration::from_secs(20))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|_| "Could not check GitHub Releases.")?
            .take(256 * 1024)
            .read_to_end(&mut data)
            .map_err(|_| "Could not read release.")?;
        self.show_latest(&data)
    }

    fn show_latest(&mut self, data: &[u8]) -> Result<()> {
        #[derive(serde::Deserialize)]
        struct Latest {
            tag_name: String,
            prerelease: bool,
            draft: bool,
        }
        let latest: Latest = serde_json::from_slice(data).map_err(|_| INVALID)?;
        let version = Version::parse(latest.tag_name.strip_prefix('v').ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        if latest.prerelease || latest.draft || !version.pre.is_empty() || !version.build.is_empty()
        {
            return Err(INVALID);
        }
        self.message = if version > Version::parse(VERSION).unwrap() {
            "Update available. Open Release notes for the manual download.".into()
        } else {
            "Aether is up to date.".into()
        };
        self.latest = Some(version);
        Ok(())
    }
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
        // Preserve the original Linux wire format. Native signatures also bind the platform.
        #[cfg(not(target_os = "linux"))]
        let line = line
            .strip_prefix(PLATFORM)
            .and_then(|s| s.strip_prefix(' '))
            .ok_or(INVALID)?;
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

    // Older clients extract these exact paths from the same signed archive.
    fn package(&self) -> String {
        format!("rune-api-client-{}-{PLATFORM}", self.version)
    }

    fn install(
        &self,
        root: &Path,
        mut source: impl Read,
        exe: &Path,
        running: SystemTime,
    ) -> Result<()> {
        let stage = tempfile::tempdir_in(root).map_err(|_| DISK)?;
        let archive = stage.path().join(format!("download.{EXTENSION}"));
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

        let lock = lock_current(root, exe)?;
        if exe.metadata().and_then(|m| m.modified()).ok() != Some(running) {
            return Err(CHANGED);
        }
        self.activate(root, &stage, &archive, running)?;
        #[cfg(windows)]
        keep_installation_lock(lock)?;
        #[cfg(not(windows))]
        drop(lock);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;

    #[cfg(unix)]
    #[test]
    fn successful_restart_releases_the_flushed_writer_for_the_next_process() {
        use std::os::unix::fs::PermissionsExt;
        const PROBE: &str = "AETHER_TEST_RESTART_CHILD";
        if let Some(path) = std::env::var_os(PROBE) {
            assert_eq!(storage::data_dir().unwrap(), Path::new(&path));
            let mut s = super::super::tests::workspace();
            let id = storage::DEFAULT_WORKSPACE;
            s.replace_with(id, crate::persistence::open(id).unwrap());
            s.ws.timeout = 128;
            s.persist();
            let exe = storage::data_dir().unwrap().join("test-replacement");
            fs::write(&exe, "#!/bin/sh\nexit 47\n").unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            s.updater.restart = Some(exe);
            s.restart_to_update(&mut rune::Tx::default());
            panic!("failed to restart: {}", s.notice);
        }
        let dir = tempfile::tempdir().unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env(PROBE, dir.path())
            .env("RUNE_API_DATA_DIR", dir.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(47));
        let store = storage::Store::open_dir(dir.path()).unwrap();
        assert_eq!(store.load().unwrap().timeout, 128);
    }

    #[test]
    fn disabling_checks_survives_relaunch_and_a_manual_check() {
        let dir = tempfile::tempdir().unwrap();
        for positive in [false, true] {
            let marker = dir.path().join(positive.to_string());
            assert_eq!(
                automatic(&marker, positive, Action::Startup).unwrap(),
                !positive
            );
            for enabled in [true, false] {
                assert_eq!(
                    automatic(&marker, positive, Action::Automatic(enabled)).unwrap(),
                    enabled
                );
                for action in [Action::Install, Action::Startup] {
                    assert_eq!(automatic(&marker, positive, action).unwrap(), enabled);
                }
            }
        }
    }

    #[test]
    fn activation_failure_opens_update_settings_without_offering_a_restart() {
        let mut s = State::default();
        s.new_tab();
        s.received_release(Updater {
            managed: true,
            activation_failed: true,
            message: "Replacement failed".into(),
            ..Default::default()
        });
        assert_eq!(s.notice, "Replacement failed");
        assert!(!s.updater.available());
        s.settings();
        assert!(matches!(s.settings_page, crate::settings::Page::Updates));
        assert!(s.updater.restart.is_none());
    }

    #[test]
    fn github_metadata_alone_never_authorizes_an_install() {
        let mut status = Updater::default();
        status
            .show_latest(br#"{"tag_name":"v999.0.0","prerelease":false,"draft":false}"#)
            .unwrap();
        assert_eq!(status.latest, Some(Version::new(999, 0, 0)));
        assert!(status.available());
        assert!(status.restart.is_none());
        for bad in [
            r#"{"tag_name":"v999.0.1","prerelease":true,"draft":false}"#,
            r#"{"tag_name":"v999.0.1","prerelease":false,"draft":true}"#,
            r#"{"tag_name":"v999.0.1-beta","prerelease":false,"draft":false}"#,
        ] {
            assert!(status.show_latest(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn daily_checks_stop_while_disabled_busy_or_waiting_for_restart() {
        let mut s = State::default();
        s.new_tab();
        let mut rt = rune::Runtime::new(s, crate::view, (760., 540.), rune::Env::new(true, 1.));
        rt.update(|s, tx| {
            assert!(!s.poll_updates(1., tx));
            s.updater.automatic = true;
            assert!(!s.poll_updates(2., tx));
            assert!(!s.poll_updates(DAY + 1., tx));
            assert!(s.poll_updates(DAY + 2., tx));
            s.updater.busy = true;
            assert!(!s.poll_updates(DAY + 3., tx));
            s.updater.busy = false;
            s.updater.restart = Some("never-start".into());
            assert!(!s.poll_updates(DAY + 4., tx));
            s.tab_mut().dirty = true;
            s.restart_to_update(tx);
            assert!(s.notice.contains("Save or discard"));
        });
    }

    #[test]
    fn only_signed_newer_stable_versions_qualify() {
        assert_eq!(public_key().len(), 32);
        let pair = signature::Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let sign = |version: &str| {
            let line = format!("{version} {}", "a".repeat(64));
            #[cfg(not(target_os = "linux"))]
            let line = format!("{PLATFORM} {line}");
            format!("{line}\n{}\n", STANDARD.encode(pair.sign(line.as_bytes())))
        };
        let check = |text: &str| Release::verify(text, pair.public_key().as_ref());
        let other = format!("another-platform 0.10.0 {}", "a".repeat(64));
        let cross_platform = format!(
            "{other}\n{}\n",
            STANDARD.encode(pair.sign(other.as_bytes()))
        );
        assert!(check(&cross_platform).is_err());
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
}
