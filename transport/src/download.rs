//! Keep partial bytes in a private sibling of the destination. Only a complete
//! download can acquire the requested name, even if another writer races us.
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    fs::File,
    io::{AsyncWriteExt, BufWriter},
};

pub(super) struct Download {
    file: BufWriter<File>,
    staging: TempPath,
    destination: PathBuf,
}

const EXISTS: &str = "The download destination already exists. Choose another filename.";
const CREATE: &str = "Cannot create the download. Check the folder and permissions.";
const WRITE: &str = "Could not write the download. Check disk space and permissions.";

impl Download {
    pub(super) fn new(destination: PathBuf) -> Result<Self, String> {
        // Fail before sending a potentially non-idempotent request if the path
        // already exists. The final no-clobber operation enforces this again.
        match destination.symlink_metadata() {
            Ok(_) => return Err(EXISTS.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(CREATE.into()),
        }
        let dir = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let (file, staging) = NamedTempFile::new_in(dir).map_err(|_| CREATE)?.into_parts();
        Ok(Self {
            file: BufWriter::with_capacity(64 * 1024, File::from_std(file)),
            staging,
            destination,
        })
    }

    pub(super) async fn append(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.file.write_all(chunk).await.map_err(|_| WRITE.into())
    }

    pub(super) async fn finish(mut self) -> Result<(), String> {
        self.file.flush().await.map_err(|_| WRITE)?;
        self.file.get_ref().sync_data().await.map_err(|_| WRITE)?;
        drop(self.file);
        // No await after publishing. A cancelled operation must never publish a
        // destination in the background after notifying the user.
        self.staging
            .persist_noclobber(self.destination)
            .map_err(|e| match e.error.kind() {
                ErrorKind::AlreadyExists => EXISTS.into(),
                _ => WRITE.into(),
            })
    }
}
