//! The contract between the daemon and a search window: locks, IPC, and snapshots.

use crate::paths::Paths;
use anyhow::{Context, Result};
use chibipop::config::{Config, ProfileSession};
use chibipop::search::{SearchIdentity, SearchMode};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const PROFILE_CATALOG_LIMIT: u64 = 1024 * 1024;
pub const MAX_SEARCH_TEXT_BYTES: usize = 64 * 1024;
const PROFILE_CATALOG_DIRECTORY: &str = "search-catalog";
const SEARCH_IPC_DIRECTORY: &str = "search-ipc";
const IPC_STARTUP_TIMEOUT: Duration = Duration::from_secs(2);
const IPC_RETRY_INTERVAL: Duration = Duration::from_millis(20);
const IPC_READ_TIMEOUT: Duration = Duration::from_millis(100);
const IPC_ACTIVATE: u8 = 0;
const IPC_ACTIVATE_WITH_TEXT: u8 = 1;
const IPC_INVALIDATE: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IpcRequest {
    Activate(Option<String>),
    Invalidate,
}

pub fn validate_search_text(text: &str) -> io::Result<()> {
    if text.len() > MAX_SEARCH_TEXT_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            format!("search text exceeds {MAX_SEARCH_TEXT_BYTES} bytes")));
    }
    Ok(())
}

fn encode_activation(text: Option<&str>) -> io::Result<Vec<u8>> {
    if let Some(text) = text {
        validate_search_text(text)?;
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.push(IPC_ACTIVATE_WITH_TEXT);
        bytes.extend_from_slice(text.as_bytes());
        Ok(bytes)
    } else {
        Ok(vec![IPC_ACTIVATE])
    }
}

pub fn decode_ipc_request(bytes: &[u8]) -> Option<IpcRequest> {
    match bytes {
        [IPC_ACTIVATE] => Some(IpcRequest::Activate(None)),
        [IPC_INVALIDATE] => Some(IpcRequest::Invalidate),
        [IPC_ACTIVATE_WITH_TEXT, text @ ..] if text.len() <= MAX_SEARCH_TEXT_BYTES => {
            String::from_utf8(text.to_vec()).ok().map(|text| IpcRequest::Activate(Some(text)))
        }
        _ => None,
    }
}

fn private_search_ipc_directory(paths: &Paths) -> io::Result<PathBuf> {
    let runtime = paths.runtime_dir().map_err(io::Error::other)?;
    fs::create_dir_all(runtime)?;
    let directory = runtime.join(SEARCH_IPC_DIRECTORY);
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let runtime_metadata = fs::metadata(runtime)?;
    let owner = fs::metadata("/proc/self")?.uid();
    let metadata = fs::symlink_metadata(&directory)?;
    if runtime_metadata.uid() != owner || !metadata.file_type().is_dir() || metadata.uid() != owner {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,
            "search IPC directory is not a directory owned by this user"));
    }
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    Ok(directory)
}

fn search_identity_key(identity: &SearchIdentity, display: &str) -> String {
    let mut digest = Sha256::new();
    digest.update([match identity.mode {
        SearchMode::Dictionary => 0,
        SearchMode::Sentence => 1,
    }]);
    digest.update((identity.profile_id.len() as u64).to_le_bytes());
    digest.update(identity.profile_id.as_bytes());
    digest.update((display.len() as u64).to_le_bytes());
    digest.update(display.as_bytes());
    let digest = digest.finalize();
    let mut key = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(key, "{byte:02x}");
    }
    key
}

pub fn search_lock_name(identity: &SearchIdentity, display: &str) -> String {
    format!("search-{}.lock", search_identity_key(identity, display))
}

fn search_ipc_path(paths: &Paths, identity: &SearchIdentity, display: &str) -> io::Result<PathBuf> {
    Ok(private_search_ipc_directory(paths)?
        .join(format!("{}.sock", search_identity_key(identity, display))))
}

fn send_ipc_request(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let socket = UnixDatagram::unbound()?;
    let sent = socket.send_to(bytes, path)?;
    if sent != bytes.len() {
        return Err(io::Error::new(io::ErrorKind::WriteZero, "search IPC sent a partial datagram"));
    }
    Ok(())
}

pub fn activate_existing(
    paths: &Paths,
    identity: &SearchIdentity,
    text: Option<&str>,
) -> io::Result<()> {
    let bytes = encode_activation(text)?;
    let display = crate::paths::display_name().map_err(io::Error::other)?;
    let path = search_ipc_path(paths, identity, &display)?;
    let deadline = Instant::now() + IPC_STARTUP_TIMEOUT;
    loop {
        match send_ipc_request(&path, &bytes) {
            Ok(()) => return Ok(()),
            Err(error) if matches!(error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock)
                && Instant::now() < deadline => thread::sleep(IPC_RETRY_INTERVAL),
            Err(error) => return Err(error),
        }
    }
}

pub fn invalidate_existing(paths: &Paths, identity: &SearchIdentity) -> io::Result<()> {
    let display = crate::paths::display_name().map_err(io::Error::other)?;
    let path = search_ipc_path(paths, identity, &display)?;
    send_ipc_request(&path, &[IPC_INVALIDATE])
}

pub struct SearchIpcServer {
    pub path: PathBuf,
    pub socket: Arc<UnixDatagram>,
}

impl SearchIpcServer {
    pub fn bind(paths: &Paths, identity: &SearchIdentity, display: &str) -> io::Result<Self> {
        let path = search_ipc_path(paths, identity, display)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let socket = UnixDatagram::bind(&path)?;
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .and_then(|()| socket.set_read_timeout(Some(IPC_READ_TIMEOUT)))
        {
            drop(socket);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(Self { path, socket: Arc::new(socket) })
    }
}

impl Drop for SearchIpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn focus_path(paths: &Paths) -> Result<PathBuf> {
    let display = crate::paths::display_name()?;
    Ok(paths.runtime_dir()?.join(format!("search-focus-{}.lock", crate::lock::sanitize(&display))))
}

pub fn is_focused(paths: &Paths) -> Result<bool> {
    focus::is_held(&focus_path(paths)?).context("probing search focus")
}

fn profile_catalog_directory(paths: &Paths) -> io::Result<PathBuf> {
    let runtime = paths.runtime_dir().map_err(io::Error::other)?;
    let directory = runtime.join(PROFILE_CATALOG_DIRECTORY);
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    Ok(directory)
}

pub fn write_snapshot(paths: &Paths, session: &ProfileSession) -> io::Result<PathBuf> {
    let serialized = session.catalog.config.to_toml().map_err(io::Error::other)?;
    if serialized.len() as u64 > PROFILE_CATALOG_LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "profile catalog exceeds 1 MiB"));
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = profile_catalog_directory(paths)?;
    for _ in 0..32 {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("search-catalog-{}-{counter}.toml", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(serialized.as_bytes()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "cannot allocate a profile catalog snapshot"))
}

pub fn take_snapshot(paths: &Paths, path: &Path) -> Result<Config> {
    let directory = profile_catalog_directory(paths)?;
    anyhow::ensure!(path.parent() == Some(directory.as_path()),
        "profile catalog snapshot is outside its private directory");
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    anyhow::ensure!(name.starts_with("search-catalog-") && name.ends_with(".toml"),
        "profile catalog snapshot has an invalid name");
    let read = || -> Result<Vec<u8>> {
        let file = File::open(path).context("opening profile catalog snapshot")?;
        anyhow::ensure!(file.metadata()?.file_type().is_file(),
            "profile catalog snapshot is not a regular file");
        let mut bytes = Vec::new();
        file.take(PROFILE_CATALOG_LIMIT + 1).read_to_end(&mut bytes)
            .context("reading profile catalog snapshot")?;
        anyhow::ensure!(bytes.len() as u64 <= PROFILE_CATALOG_LIMIT,
            "profile catalog snapshot exceeds 1 MiB");
        Ok(bytes)
    };
    let bytes = read();
    let removed = fs::remove_file(path).context("removing profile catalog snapshot");
    let bytes = bytes?;
    removed?;
    let text = std::str::from_utf8(&bytes).context("profile catalog snapshot is not UTF-8")?;
    Config::from_toml(text).context("parsing profile catalog snapshot")
}

/// Reads the search text that the daemon pipes to a new window.
pub fn read_search_stdin(reader: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    let limit = MAX_SEARCH_TEXT_BYTES as u64;
    reader.take(limit + 1).read_to_end(&mut bytes).context("reading search text from stdin")?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "search stdin exceeds {limit} bytes");
    String::from_utf8(bytes).context("search stdin is not UTF-8")
}

pub mod focus {
    use std::fs::{File, TryLockError};
    use std::io;
    use std::path::Path;

    pub fn prepare(path: &Path) -> io::Result<()> {
        File::options().read(true).write(true).create(true).truncate(false).open(path)?;
        Ok(())
    }

    pub struct Lease(File);

    impl Lease {
        /// Publishers share the lock. Only a brief, nonblocking observer can
        /// hold the exclusive lock, so acquisition cannot miss a racing probe.
        pub fn acquire(path: &Path) -> io::Result<Self> {
            let file = File::open(path)?;
            file.lock_shared()?;
            Ok(Self(file))
        }
    }

    impl Drop for Lease {
        /// Release inherited copies too, as the daemon's InstanceLock does.
        fn drop(&mut self) {
            let _ = self.0.unlock();
        }
    }

    pub fn is_held(path: &Path) -> io::Result<bool> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        match file.try_lock() {
            Ok(()) => { file.unlock()?; Ok(false) }
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn search_stdin_preserves_unicode_and_line_breaks() {
        let text = "猫。\n犬を見た。";
        assert_eq!(read_search_stdin(Cursor::new(text.as_bytes())).unwrap(), text);
    }
}
