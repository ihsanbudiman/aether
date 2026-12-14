use super::*;
use std::sync::OnceLock;

// The signed new image waits for the running desktop to exit. Windows cannot
// replace a mapped executable. Keep the old launch path intact until then.
const HELPER: &str = ".aether-update.exe";
const LOCK: &str = ".aether-update.lock";
// The helper and the desktop share the lock file. Zero is an ordinary
// shutdown, one requests a restart, and two records a failed replacement.
const RESTART: u64 = 1;
const REPLACE_FAILED: u64 = 2;
static INSTALLATION: OnceLock<File> = OnceLock::new();

pub(super) fn update_lock(root: &Path) -> std::io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(LOCK))
}

pub(crate) fn previous_update_failed(root: &Path) -> bool {
    let Ok(lock) = File::options().read(true).write(true).open(root.join(LOCK)) else {
        return false;
    };
    if lock.try_lock().is_err() || !lock.metadata().is_ok_and(|m| m.len() == REPLACE_FAILED) {
        return false;
    }
    let _ = lock.set_len(0);
    true
}

pub(crate) fn keep_installation_lock(lock: File) -> Result<()> {
    INSTALLATION.set(lock).map_err(|_| CHANGED)
}

pub(crate) fn request_restart(_: &Path) -> bool {
    INSTALLATION
        .get()
        .is_some_and(|lock| lock.set_len(RESTART).is_ok())
}

fn stamp(time: SystemTime) -> Result<String> {
    Ok(time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| CHANGED)?
        .as_nanos()
        .to_string())
}

pub(super) fn replace(new: &Path, current: &Path, running: SystemTime) -> Result<()> {
    if !new.is_file() || new.metadata().map_err(|_| INVALID)?.len() == 0 {
        return Err(INVALID);
    }
    let root = current.parent().ok_or(DISK)?;
    let helper = root.join(HELPER);
    fs::rename(new, &helper).map_err(|_| DISK)?;
    Command::new(helper)
        .arg("--finish-update")
        .arg(stamp(running)?)
        .spawn()
        .map_err(|_| "Cannot start the update helper.")?;
    Ok(())
}

pub(crate) fn finish_windows_update() {
    let Ok(helper) = std::env::current_exe() else {
        return;
    };
    if helper.file_name().is_none_or(|name| name != HELPER) {
        return;
    }
    let Some(root) = helper.parent() else { return };
    let Ok(lock) = update_lock(root) else { return };
    if lock.lock().is_err() {
        return;
    }
    let restart = lock.metadata().is_ok_and(|m| m.len() == RESTART);
    let current = root.join(APP);
    let expected = std::env::args().nth(2);
    // The OS can release the file lock just before it unmaps the old image.
    for _ in 0..50 {
        let Ok(time) = current.metadata().and_then(|m| m.modified()) else {
            return;
        };
        if stamp(time).ok() != expected {
            return;
        }
        if fs::rename(&helper, &current).is_ok() {
            drop(lock);
            if restart {
                let _ = Command::new(current).spawn();
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Report the failure on the next launch, even when relaunching the old
    // executable now. A competing instance may still have it mapped.
    let _ = lock.set_len(REPLACE_FAILED);
    drop(lock);
    if restart {
        let _ = Command::new(current).spawn();
    }
}

#[cfg(test)]
#[test]
fn helper_failure_is_read_once_after_the_installation_lock_is_released() {
    let root = tempfile::tempdir().unwrap();
    assert!(!previous_update_failed(root.path()));
    let lock = update_lock(root.path()).unwrap();
    lock.set_len(RESTART).unwrap();
    assert!(!previous_update_failed(root.path()));
    lock.lock().unwrap();
    lock.set_len(REPLACE_FAILED).unwrap();
    assert!(!previous_update_failed(root.path()));
    drop(lock);
    assert!(previous_update_failed(root.path()));
    assert!(!previous_update_failed(root.path()));
}
