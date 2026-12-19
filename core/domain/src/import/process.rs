//! Console child processes (ffmpeg, ffprobe): stdout as a stream, stderr collected in the
//! background, and killed with this process (a kill-on-close job object) so a crash never
//! leaves ffmpeg running.

use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::error::{CoreError, Result};
use crate::lock;

const STDERR_CAP: usize = 64 * 1024;

struct Job(HANDLE);

// SAFETY: a job object handle may be used from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; the handle is only passed to thread-safe Win32 calls.
unsafe impl Sync for Job {}

/// One job for every child, killed when this process exits. Null if it could not be made.
fn kill_on_close_job() -> HANDLE {
    static JOB: OnceLock<Job> = OnceLock::new();
    JOB.get_or_init(|| {
        // SAFETY: plain Win32 calls with valid arguments; a null result is handled by callers.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            Job(job)
        }
    })
    .0
}

pub struct ChildProcess {
    child: Child,
    stdout: Option<ChildStdout>,
    stderr_text: Arc<Mutex<String>>,
    stderr_thread: Option<JoinHandle<()>>,
    exit_code: Option<i32>,
}

impl ChildProcess {
    pub fn spawn(exe: &Path, args: &[&std::ffi::OsStr]) -> Result<Self> {
        let mut child = Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| {
                let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                CoreError::internal(format!("could not start {name}: {e}"))
            })?;
        let job = kill_on_close_job();
        if !job.is_null() {
            // SAFETY: both handles are valid for the duration of the call.
            unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) };
        }
        let stdout = child.stdout.take();
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let stderr_text = Arc::new(Mutex::new(String::new()));
        let collected = Arc::clone(&stderr_text);
        let stderr_thread = std::thread::Builder::new()
            .name("mixcore child stderr".into())
            .spawn(move || {
                let mut buffer = [0u8; 4096];
                while let Ok(got) = stderr.read(&mut buffer) {
                    if got == 0 {
                        break;
                    }
                    let mut text = lock(&collected);
                    if text.len() < STDERR_CAP {
                        let take = got.min(STDERR_CAP - text.len());
                        text.push_str(&String::from_utf8_lossy(&buffer[..take]));
                    }
                }
            })
            .map_err(|e| CoreError::internal(format!("could not start a reader thread: {e}")))?;
        Ok(Self { child, stdout, stderr_text, stderr_thread: Some(stderr_thread), exit_code: None })
    }

    /// Reads up to `buffer.len()` bytes of stdout. Returns 0 once the child has closed it.
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let Some(stdout) = self.stdout.as_mut() else { return Ok(0) };
        match stdout.read(buffer) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(0),
            Err(e) => Err(CoreError::internal(format!("read from child process: {e}"))),
        }
    }

    /// Reads stdout to the end.
    pub fn read_all(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        if let Some(stdout) = self.stdout.as_mut() {
            stdout.read_to_end(&mut out).map_err(|e| CoreError::internal(format!("read from child process: {e}")))?;
        }
        Ok(out)
    }

    /// Waits for the child to exit and returns its exit code.
    pub fn wait(&mut self) -> Result<i32> {
        if let Some(code) = self.exit_code {
            return Ok(code);
        }
        self.stdout = None;
        let status = self.child.wait()?;
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
        let code = status.code().unwrap_or(-1);
        self.exit_code = Some(code);
        Ok(code)
    }

    pub fn kill(&mut self) {
        if self.exit_code.is_none() {
            let _ = self.child.kill();
        }
    }

    /// What the child wrote to stderr (first 64 KiB), trailing line breaks removed. Complete once
    /// `wait` has returned.
    pub fn error_output(&self) -> String {
        lock(&self.stderr_text).trim_end_matches(['\r', '\n']).to_owned()
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.stdout = None;
        if self.exit_code.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
    }
}
