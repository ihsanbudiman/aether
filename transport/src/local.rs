//! Local paths are explicit selections. Expansion of request templates must
//! never turn a variable supplied by a collection into a file to upload.
use std::{fs::File, io::Read, path::Path};

pub const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
const MAX_PEM_BYTES: usize = 4 * 1024 * 1024;

#[cfg(unix)]
fn open_local(path: &str) -> std::io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    // A FIFO opened for reading can block indefinitely without O_NONBLOCK.
    Ok(File::from(open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    )?))
}

#[cfg(windows)]
fn open_local(path: &str) -> std::io::Result<File> {
    use std::path::{Component, Prefix};
    // Only drive paths are local file selections. Do not open device
    // namespaces, named pipes or a network share when reading an upload.
    if let Some(Component::Prefix(prefix)) = Path::new(path).components().next()
        && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    {
        return File::open(path);
    }
    Err(std::io::ErrorKind::InvalidInput.into())
}

fn read(path: &str, limit: usize, label: &str) -> Result<Vec<u8>, String> {
    if !Path::new(path).is_absolute() || path.contains("{{") {
        return Err(format!("Select an absolute local path for the {label}."));
    }
    let unavailable =
        || format!("Cannot read the {label}. Check that the file exists and is readable.");
    let oversized = || format!("The {label} exceeds the size limit.");
    // Check the opened handle so the metadata belongs to the bytes we read.
    let file = open_local(path).map_err(|_| unavailable())?;
    let meta = file.metadata().map_err(|_| unavailable())?;
    if !meta.is_file() {
        return Err(format!("Select a regular file for the {label}."));
    }
    if meta.len() > limit as u64 {
        return Err(oversized());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() > limit {
        return Err(oversized());
    }
    Ok(bytes)
}

pub(super) fn upload(path: &str, remaining: usize) -> Result<Vec<u8>, String> {
    read(path, remaining, "upload")
}

pub(super) fn pem(path: &str, label: &str) -> Result<Vec<u8>, String> {
    read(path, MAX_PEM_BYTES, label)
}
