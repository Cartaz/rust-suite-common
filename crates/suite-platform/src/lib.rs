//! Shared Linux desktop platform primitives:
//! - XDG Base Directory paths with 0700/0600 permissions
//! - Durable atomic file writes (replace + collision-free hardlink)
//! - Non-blocking `flock(2)` file locks
//! - Bounded in-memory log ring buffer for UI log viewers

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::Zoned;
use rustix::fs::{FlockOperation, flock};
use tempfile::NamedTempFile;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("lock already held: {0}")]
    LockBusy(PathBuf),
}

/// XDG directories scoped to a single application name.
#[derive(Debug, Clone)]
pub struct XdgPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl XdgPaths {
    pub fn for_app(app_name: &str) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        let resolve = |var: &str, fallback_rel: &str| -> PathBuf {
            match std::env::var_os(var) {
                Some(v) if !v.is_empty() => PathBuf::from(v).join(app_name),
                _ => home.join(fallback_rel).join(app_name),
            }
        };

        let runtime_dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(v) if !v.is_empty() => PathBuf::from(v).join(app_name),
            _ => std::env::temp_dir().join(app_name),
        };

        Self {
            config_dir: resolve("XDG_CONFIG_HOME", ".config"),
            data_dir: resolve("XDG_DATA_HOME", ".local/share"),
            cache_dir: resolve("XDG_CACHE_HOME", ".cache"),
            state_dir: resolve("XDG_STATE_HOME", ".local/state"),
            runtime_dir,
        }
    }

    pub fn ensure_config_and_data(&self) -> Result<(), PlatformError> {
        ensure_dir_0700(&self.config_dir)?;
        ensure_dir_0700(&self.data_dir)?;
        Ok(())
    }
}

pub fn ensure_dir_0700(dir: &Path) -> Result<(), PlatformError> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Atomically write `content` to `path` via temp file in the same directory,
/// `fsync`, rename, and parent-directory `fsync`.
pub fn atomic_write_bytes(path: &Path, content: &[u8], mode: u32) -> Result<(), PlatformError> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;

    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;

    tmp.persist(path).map_err(|e| PlatformError::Io(e.error))?;

    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub fn atomic_write_text(path: &Path, content: &str) -> Result<(), PlatformError> {
    atomic_write_bytes(path, content.as_bytes(), 0o600)
}

/// Collision-free atomic write using `hard_link` (never overwrites existing files).
pub fn atomic_write_unique_hardlink(
    dir: &Path,
    stem: &str,
    ext: &str,
    content: &[u8],
    mode: u32,
) -> Result<PathBuf, PlatformError> {
    fs::create_dir_all(dir)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;

    let tmp_path = tmp.path().to_path_buf();
    for attempt in 1..=10_000u32 {
        let candidate = if attempt == 1 {
            dir.join(format!("{stem}.{ext}"))
        } else {
            dir.join(format!("{stem}-{attempt}.{ext}"))
        };
        match fs::hard_link(&tmp_path, &candidate) {
            Ok(()) => {
                drop(tmp);
                if let Ok(d) = File::open(dir) {
                    let _ = d.sync_all();
                }
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(PlatformError::Io(err)),
        }
    }
    Err(PlatformError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique filename",
    )))
}

/// RAII non-blocking exclusive `flock(2)` lock.
pub struct FileLock {
    _file: File,
}

impl FileLock {
    pub fn try_acquire(path: &Path) -> Result<Self, PlatformError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            ensure_dir_0700(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        flock(&file, FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| PlatformError::LockBusy(path.to_path_buf()))?;
        Ok(Self { _file: file })
    }

    /// Acquires an exclusive non-blocking `flock(2)` and records the current PID
    /// inside the lock file.
    pub fn try_acquire_with_pid(path: &Path) -> Result<Self, PlatformError> {
        let mut lock = Self::try_acquire(path)?;
        lock._file.set_len(0)?;
        lock._file.seek(SeekFrom::Start(0))?;
        writeln!(lock._file, "{}", std::process::id())?;
        lock._file.flush()?;
        Ok(lock)
    }

    /// Explicitly unlocks and closes the lock file.
    pub fn release(self) {
        let _ = flock(&self._file, FlockOperation::Unlock);
        drop(self._file);
    }
}

/// Single log line displayed in an application log viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub time: String,
    pub level: &'static str,
    pub message: String,
}

/// Thread-safe bounded ring buffer of log lines.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<VecDeque<LogEntry>>>,
    capacity: usize,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(capacity))),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&self, level: &'static str, message: impl Into<String>) {
        let now = Zoned::now();
        let time = now.strftime("%H:%M:%S").to_string();
        let entry = LogEntry {
            time,
            level,
            message: message.into(),
        };
        if let Ok(mut guard) = self.inner.lock() {
            if guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
    }

    pub fn info(&self, message: impl Into<String>) {
        self.push("INFO", message);
    }

    pub fn warn(&self, message: impl Into<String>) {
        self.push("WARNING", message);
    }

    pub fn error(&self, message: impl Into<String>) {
        self.push("ERROR", message);
    }

    pub fn debug(&self, message: impl Into<String>) {
        self.push("DEBUG", message);
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.inner
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn format_all(&self) -> String {
        self.snapshot()
            .into_iter()
            .map(|e| format!("{} [{}] {}", e.time, e.level, e.message))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_without_leftover_temps() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        atomic_write_text(&file, r#"{"a":1}"#).unwrap();
        atomic_write_text(&file, r#"{"a":2}"#).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"a":2}"#);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn bare_relative_filename_does_not_fail_enoent() {
        let dir = tempfile::tempdir().unwrap();
        let prev = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir.path()).unwrap();
        let res_write = atomic_write_text(Path::new("bare.json"), "ok");
        let res_lock = FileLock::try_acquire(Path::new("bare.lock"));
        std::env::set_current_dir(prev).unwrap();
        assert!(res_write.is_ok());
        assert!(res_lock.is_ok());
    }

    #[test]
    fn log_buffer_respects_capacity() {
        let buf = LogBuffer::new(3);
        for i in 0..5 {
            buf.info(format!("msg {i}"));
        }
        let entries = buf.snapshot();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].message, "msg 2");
        assert_eq!(entries[2].message, "msg 4");
    }
}
