//! Owned subprocess lifecycle management for Linux desktop apps.
//!
//! Guarantees:
//! - Every child is spawned from ONE dedicated long-lived OS thread so Linux's
//!   `PR_SET_PDEATHSIG` (which binds to the *forking thread*, not the process)
//!   only fires when the parent process actually exits/dies (including `SIGKILL`),
//!   never when a short-lived worker thread finishes.
//! - Each child runs in its own session/process group (`setsid`), allowing
//!   clean group teardown (`killpg(SIGTERM)` -> bounded wait -> `killpg(SIGKILL)`).
//! - Isolated Intel oneAPI/SYCL environment builder that never pollutes the
//!   parent process environment.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_ONEAPI_DEVICE_SELECTOR: &str = "level_zero:0";

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("process spawn failed: {0}")]
    Spawn(#[from] io::Error),
    #[error("process spawner thread terminated unexpectedly")]
    SpawnerUnavailable,
}

/// Specification for spawning an owned child process.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub stdout_log: Option<PathBuf>,
}

impl SpawnSpec {
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            env: std::env::vars().collect(),
            cwd: None,
            stdout_log: None,
        }
    }

    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = env;
        self
    }

    pub fn with_stdout_log(mut self, path: impl Into<PathBuf>) -> Self {
        self.stdout_log = Some(path.into());
        self
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }
}

struct SpawnRequest {
    spec: SpawnSpec,
    reply: mpsc::SyncSender<Result<OwnedProcess, ProcessError>>,
}

/// Long-lived dedicated thread that owns `fork`/`exec` so `PR_SET_PDEATHSIG`
/// stays bound to a process-lifetime thread.
pub struct ProcessSpawner {
    tx: mpsc::Sender<SpawnRequest>,
}

impl ProcessSpawner {
    /// Returns the process-global spawner thread (created lazily once).
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ProcessSpawner> = OnceLock::new();
        GLOBAL.get_or_init(Self::start)
    }

    fn start() -> Self {
        let (tx, rx) = mpsc::channel::<SpawnRequest>();
        let parent_pid = std::process::id() as libc::pid_t;
        let _ = thread::Builder::new()
            .name("suite-process-spawner".to_string())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    let res = spawn_on_spawner_thread(req.spec, parent_pid);
                    let _ = req.reply.send(res);
                }
            });
        Self { tx }
    }

    /// Spawns a child process bound to the lifetime of the current process.
    pub fn spawn(&self, spec: SpawnSpec) -> Result<OwnedProcess, ProcessError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(SpawnRequest {
                spec,
                reply: reply_tx,
            })
            .map_err(|_| ProcessError::SpawnerUnavailable)?;
        reply_rx
            .recv()
            .map_err(|_| ProcessError::SpawnerUnavailable)?
    }
}

fn spawn_on_spawner_thread(
    spec: SpawnSpec,
    expected_parent_pid: libc::pid_t,
) -> Result<OwnedProcess, ProcessError> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    cmd.env_clear();
    cmd.envs(&spec.env);
    cmd.stdin(Stdio::null());

    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }

    if let Some(log_path) = &spec.stdout_log {
        if let Some(parent) = log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let stdout_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)?;
        let stderr_file = stdout_file.try_clone()?;
        cmd.stdout(Stdio::from(stdout_file));
        cmd.stderr(Stdio::from(stderr_file));
    } else {
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());
    }

    // SAFETY: `setsid`, `prctl(PR_SET_PDEATHSIG, SIGKILL)`, `getppid`, and `_exit`
    // are async-signal-safe POSIX/Linux system calls invoked strictly between
    // `fork` and `exec`. No heap allocations or locks occur in this closure.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != expected_parent_pid {
                libc::_exit(125);
            }
            Ok(())
        });
    }

    let child = cmd.spawn()?;
    let pid = child.id();
    let pgid = pid as libc::pid_t;
    let reaped = Arc::new(AtomicBool::new(false));
    Ok(OwnedProcess {
        child,
        pid,
        pgid,
        reaped,
    })
}

/// Lock-free handle allowing another thread (e.g. UI cancellation) to signal
/// `SIGTERM` to the owned process group without blocking.
#[derive(Debug, Clone)]
pub struct StopHandle {
    pgid: libc::pid_t,
    reaped: Arc<AtomicBool>,
}

impl StopHandle {
    /// Sends `SIGTERM` to the process group without waiting.
    pub fn signal_stop(&self) {
        if self.reaped.load(Ordering::Acquire) || self.pgid <= 0 {
            return;
        }
        // SAFETY: sending SIGTERM to the child's own dedicated process group (`-pgid`).
        unsafe {
            let _ = libc::kill(-self.pgid, libc::SIGTERM);
        }
    }
}

/// An owned child process in its own process group with guaranteed cleanup.
#[derive(Debug)]
pub struct OwnedProcess {
    child: Child,
    pid: u32,
    pgid: libc::pid_t,
    reaped: Arc<AtomicBool>,
}

impl OwnedProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn pgid(&self) -> i32 {
        self.pgid
    }

    pub fn stop_handle(&self) -> StopHandle {
        StopHandle {
            pgid: self.pgid,
            reaped: Arc::clone(&self.reaped),
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.reaped.store(true, Ordering::Release);
        }
        Ok(status)
    }

    /// Sends `SIGTERM` to the process group without blocking.
    pub fn signal_stop(&self) {
        self.stop_handle().signal_stop();
    }

    /// Terminates the entire process group (`SIGTERM` -> bounded wait -> `SIGKILL`)
    /// and reaps the child. Idempotent.
    pub fn stop_and_reap(&mut self, grace: Duration) {
        if self.pgid > 0 {
            // Signal the entire process group even if the leader already exited
            // so surviving helper children are never orphaned.
            // SAFETY: `-pgid` targets the dedicated session/process group created by `setsid()`.
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGTERM);
            }
        } else {
            let _ = self.child.kill();
        }

        if self.wait_bounded(grace) {
            return;
        }

        if self.pgid > 0 {
            // SAFETY: escalate to SIGKILL on the dedicated process group after grace timeout.
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGKILL);
            }
        } else {
            let _ = self.child.kill();
        }
        let _ = self.wait_bounded(Duration::from_secs(3));
    }

    fn wait_bounded(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    self.reaped.store(true, Ordering::Release);
                    return true;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    self.reaped.store(true, Ordering::Release);
                    return true;
                }
            }
        }
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if !self.reaped.load(Ordering::Acquire) {
            self.stop_and_reap(Duration::from_secs(2));
        }
    }
}

/// Resolves Intel oneAPI environment variables once in a clean subshell without
/// mutating the parent process environment.
pub fn cached_oneapi_env() -> &'static HashMap<String, String> {
    static ONEAPI_ENV: OnceLock<HashMap<String, String>> = OnceLock::new();
    ONEAPI_ENV.get_or_init(|| {
        let setvars = Path::new("/opt/intel/oneapi/setvars.sh");
        if !setvars.is_file() {
            return HashMap::new();
        }
        let output = Command::new("bash")
            .args([
                "-c",
                "export OCL_ICD_FILENAMES=\"${OCL_ICD_FILENAMES:-}\"; \
                 export ZES_ENABLE_SYSMAN=1; \
                 SETVARS_ARGS=\"--force\" source /opt/intel/oneapi/setvars.sh >/dev/null 2>&1 && env -0",
            ])
            .stdin(Stdio::null())
            .output();
        let Ok(out) = output else {
            return HashMap::new();
        };
        if !out.status.success() {
            return HashMap::new();
        }
        let mut parsed = HashMap::new();
        for entry in out.stdout.split(|&b| b == 0) {
            if entry.is_empty() {
                continue;
            }
            if let Some(pos) = entry.iter().position(|&b| b == b'=') {
                let k = String::from_utf8_lossy(&entry[..pos]).into_owned();
                let v = String::from_utf8_lossy(&entry[pos + 1..]).into_owned();
                parsed.insert(k, v);
            }
        }
        parsed
    })
}

/// Builds an isolated environment map for SYCL binaries (`llama-server`, `whisper-server`).
///
/// - Respects an explicit `ONEAPI_DEVICE_SELECTOR` already present in `base_env`,
///   otherwise defaults to `level_zero:0`.
/// - Sets `GGML_SYCL=1` and `ZES_ENABLE_SYSMAN=1`.
/// - Prepends any existing directories in `extra_lib_dirs` to `LD_LIBRARY_PATH`
///   without duplicates.
pub fn build_sycl_env(
    base_env: Option<&HashMap<String, String>>,
    extra_lib_dirs: &[PathBuf],
    merge_oneapi_setvars: bool,
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = match base_env {
        Some(map) => map.clone(),
        None => std::env::vars().collect(),
    };

    if merge_oneapi_setvars {
        let oneapi = cached_oneapi_env();
        if let Some(oneapi_ld) = oneapi.get("LD_LIBRARY_PATH") {
            let existing = env.get("LD_LIBRARY_PATH").cloned().unwrap_or_default();
            let merged = merge_colon_paths(oneapi_ld, &existing);
            if !merged.is_empty() {
                env.insert("LD_LIBRARY_PATH".to_string(), merged);
            }
        }
        for key in [
            "ONEAPI_ROOT",
            "CMPLR_ROOT",
            "MKLROOT",
            "OCL_ICD_FILENAMES",
            "SYCL_CACHE_PERSISTENT",
        ] {
            if !env.contains_key(key)
                && let Some(val) = oneapi.get(key)
            {
                env.insert(key.to_string(), val.clone());
            }
        }
    }

    for lib_dir in extra_lib_dirs.iter().rev() {
        if lib_dir.is_dir() {
            let lib_str = lib_dir.to_string_lossy();
            let existing = env.get("LD_LIBRARY_PATH").cloned().unwrap_or_default();
            let merged = merge_colon_paths(&lib_str, &existing);
            env.insert("LD_LIBRARY_PATH".to_string(), merged);
        }
    }

    let has_selector = env
        .get("ONEAPI_DEVICE_SELECTOR")
        .is_some_and(|v| !v.trim().is_empty());
    if !has_selector {
        env.insert(
            "ONEAPI_DEVICE_SELECTOR".to_string(),
            DEFAULT_ONEAPI_DEVICE_SELECTOR.to_string(),
        );
    }
    env.insert("GGML_SYCL".to_string(), "1".to_string());
    env.insert("ZES_ENABLE_SYSMAN".to_string(), "1".to_string());
    env
}

fn merge_colon_paths(front: &str, back: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in front.split(':').chain(back.split(':')) {
        if !segment.is_empty() && !parts.contains(&segment) {
            parts.push(segment);
        }
    }
    parts.join(":")
}

/// Rotates a single subprocess log file by unlinking it if it exceeds `max_bytes`,
/// then returns the starting byte offset for the upcoming process instance.
pub fn prepare_log_start_offset(log_path: &Path, max_bytes: u64) -> io::Result<u64> {
    if let Some(parent) = log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    if let Ok(meta) = fs::metadata(log_path) {
        if meta.len() > max_bytes {
            let _ = fs::remove_file(log_path);
            return Ok(0);
        }
        return Ok(meta.len());
    }
    Ok(0)
}

/// Reads the bounded tail (last `max_chars` characters) written to `log_path`
/// since `start_offset`.
pub fn read_log_tail_from_offset(log_path: &Path, start_offset: u64, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let Ok(mut file) = File::open(log_path) else {
        return String::new();
    };
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let seek_pos = start_offset.min(meta.len());
    if file.seek(SeekFrom::Start(seek_pos)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        text.into_owned()
    } else {
        text.chars().skip(total_chars - max_chars).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawner_runs_and_stops_owned_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("child.log");
        let spec = SpawnSpec::new(
            "sh",
            vec!["-c".to_string(), "echo started; sleep 30".to_string()],
        )
        .with_stdout_log(&log_path);

        let mut proc = ProcessSpawner::global().spawn(spec).unwrap();
        assert!(proc.pid() > 0);
        assert_eq!(proc.pgid(), proc.pid() as i32);
        thread::sleep(Duration::from_millis(80));
        assert!(proc.try_wait().unwrap().is_none());

        proc.stop_and_reap(Duration::from_secs(2));
        let tail = read_log_tail_from_offset(&log_path, 0, 200);
        assert!(tail.contains("started"));
    }

    #[test]
    fn sycl_env_respects_user_selector_and_deduplicates_lib_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let mut base = HashMap::new();
        base.insert("ONEAPI_DEVICE_SELECTOR".into(), "level_zero:1".into());
        base.insert("LD_LIBRARY_PATH".into(), "/usr/lib".into());

        let env = build_sycl_env(Some(&base), &[dir.path().to_path_buf()], false);
        assert_eq!(env.get("ONEAPI_DEVICE_SELECTOR").unwrap(), "level_zero:1");
        assert_eq!(env.get("GGML_SYCL").unwrap(), "1");
        assert_eq!(env.get("ZES_ENABLE_SYSMAN").unwrap(), "1");
        let ld = env.get("LD_LIBRARY_PATH").unwrap();
        assert!(ld.starts_with(&dir.path().to_string_lossy().to_string()));
        assert!(ld.ends_with("/usr/lib"));
    }

    #[test]
    fn sycl_env_defaults_selector_when_unset() {
        let base = HashMap::new();
        let env = build_sycl_env(Some(&base), &[], false);
        assert_eq!(
            env.get("ONEAPI_DEVICE_SELECTOR").unwrap(),
            DEFAULT_ONEAPI_DEVICE_SELECTOR
        );
    }

    #[test]
    fn child_survives_caller_worker_thread_exit() {
        let mut proc = thread::spawn(|| {
            let spec = SpawnSpec::new("sleep", vec!["10".to_string()]);
            ProcessSpawner::global().spawn(spec).unwrap()
        })
        .join()
        .unwrap();

        // Caller thread has exited; PR_SET_PDEATHSIG must NOT have killed the child.
        thread::sleep(Duration::from_millis(120));
        assert!(proc.try_wait().unwrap().is_none());
        proc.stop_and_reap(Duration::from_secs(2));
    }
}
