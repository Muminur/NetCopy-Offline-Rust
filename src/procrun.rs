//! Run a chatty child process: drain both pipes, stream lines, stay cancellable.

use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(100);

pub enum Outcome {
    Exited(ExitStatus),
    /// `stop` was set; the child and everything it started have been killed
    Cancelled,
}

/// Run `cmd` to completion, passing every stdout/stderr line to `on_line` as it
/// arrives. Both `\r` and `\n` end a line, so in-place progress updates count.
pub fn run_streamed(
    cmd: &mut Command,
    stop: &AtomicBool,
    mut on_line: impl FnMut(String),
) -> io::Result<Outcome> {
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut tree = ProcessTree::new(child);
    let (tx, rx) = channel();
    if let Some(p) = tree.child.stdout.take() {
        pump(p, tx.clone());
    }
    if let Some(p) = tree.child.stderr.take() {
        pump(p, tx.clone());
    }
    drop(tx); // rx disconnects once both pipes are closed

    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Outcome::Cancelled); // dropping `tree` kills it
        }
        match rx.recv_timeout(POLL) {
            Ok(line) => on_line(line),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    loop {
        if let Some(status) = tree.child.try_wait()? {
            return Ok(Outcome::Exited(status));
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(Outcome::Cancelled);
        }
        std::thread::sleep(POLL);
    }
}

fn pump(pipe: impl Read + Send + 'static, tx: Sender<String>) {
    std::thread::spawn(move || {
        let mut pipe = BufReader::new(pipe);
        let mut line: Vec<u8> = Vec::new();
        let flush = |line: &mut Vec<u8>| {
            if !line.is_empty() {
                // lossy: piped yt-dlp output uses the ANSI code page
                let _ = tx.send(String::from_utf8_lossy(line).into_owned());
                line.clear();
            }
        };
        loop {
            let n = match pipe.fill_buf() {
                Ok([]) => break,
                Ok(buf) => {
                    for &b in buf {
                        if b == b'\r' || b == b'\n' {
                            flush(&mut line);
                        } else {
                            line.push(b);
                        }
                    }
                    buf.len()
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => 0,
                Err(_) => break,
            };
            pipe.consume(n);
        }
        flush(&mut line);
    });
}

/// A child plus its descendants; whatever is still running is killed on drop.
/// The standalone yt-dlp.exe works in a child process and starts ffmpeg, so
/// killing only the direct child would leave the download running. On Windows
/// the job object also takes the tree down when this app exits or is killed.
struct ProcessTree {
    child: Child,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl ProcessTree {
    fn new(child: Child) -> Self {
        ProcessTree {
            #[cfg(windows)]
            job: job::Job::containing(&child),
            child,
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.job.take()); // closing the job kills every process in it
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct Job(#[allow(dead_code)] OwnedHandle); // held only to be closed

    impl Job {
        /// None if Windows refuses; the caller still kills the direct child.
        pub fn containing(child: &Child) -> Option<Job> {
            // SAFETY: plain Win32 calls on handles owned here or by `child`,
            // with a correctly sized, initialised limit structure.
            unsafe {
                let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if raw.is_null() {
                    return None;
                }
                let job = OwnedHandle::from_raw_handle(raw);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(info).cast(),
                    std::mem::size_of_val(&info) as u32,
                ) != 0
                    && AssignProcessToJobObject(raw, child.as_raw_handle()) != 0;
                ok.then_some(Job(job))
            }
        }
    }
}