mod abi;

use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tempfile::TempPath;

type Reply = Result<Value, String>;
type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

// Keep ownership until PHP collects the response. An abandoned or cancelled
// request must never adopt its output into the application's storage.
struct Output {
    path: TempPath,
    bytes: u64,
    mime: &'static str,
}

impl Output {
    fn claim(self) -> Reply {
        let path = self.path.keep().map_err(|_| "cannot keep converted file")?;
        Ok(json!({"bytes":self.bytes,"mime":self.mime,"path":path}))
    }
}

struct Job {
    id: String,
    start: Instant,
    rx: Receiver<Result<Output, String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

#[no_mangle]
pub extern "C" fn surface_plugin_shutdown() {
    let mut slot = JOB.lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
}

fn dispatch(op: &str, p: &Value) -> Reply {
    let mut slot = JOB.lock().map_err(|_| "worker unavailable")?;
    if op == "poll" {
        let job = slot
            .as_ref()
            .filter(|j| p["request"] == j.id)
            .ok_or("unknown request")?;
        let result = match job.rx.try_recv() {
            Ok(v) => v
                .and_then(Output::claim)
                .map(|v| json!({"done":true,"value":v})),
            Err(TryRecvError::Empty) if job.start.elapsed().as_secs() < 600 => {
                return Ok(json!({"done":false}))
            }
            _ => Err("worker interrupted or timed out".into()),
        };
        *slot = None;
        return result;
    }
    if slot
        .as_ref()
        .is_some_and(|j| j.start.elapsed().as_secs() < 600)
    {
        return Err("busy".into());
    }
    *slot = None;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .to_string();
    let (tx, rx) = mpsc::channel();
    let op = op.to_owned();
    let p = p.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let thread = std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(perform(&op, &p, &cancelled).map_err(|e| e.to_string()));
        })
        .map_err(|_| "cannot spawn worker")?;
    *slot = Some(Job {
        id: id.clone(),
        rx,
        start: Instant::now(),
        stop,
        thread: Some(thread),
    });
    Ok(json!({"request":id}))
}

fn root() -> Outcome<PathBuf> {
    if let Some(dir) = std::env::var_os("SURFACE_DATA_DIR") {
        return Ok(dir.into());
    }
    let id = std::env::var("SURFACE_APP_ID")?;
    if id.is_empty()
        || id.starts_with('.')
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
    {
        return Err("invalid app ID".into());
    }
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var("HOME")?).join("Library/Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or(PathBuf::from(std::env::var("HOME")?).join(".local/share"))
    };
    Ok(base.join(id))
}

fn convert(cmd: &mut Command, stop: &AtomicBool, deadline: Duration) -> Outcome<()> {
    if stop.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // This same thread supervises the converter until it is reaped.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::EINTR));
                }
                Ok(())
            });
        }
    }
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(|_| "FFmpeg unavailable")?;
    let failure = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("conversion failed".into()),
            Err(_) => break "conversion interrupted",
            Ok(None) if stop.load(Ordering::Acquire) => break "cancelled",
            Ok(None) if start.elapsed() >= deadline => break "conversion timed out",
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(failure.into())
}

fn validate(file: &mut File, photo: bool) -> Outcome<u64> {
    let size = file.metadata()?.len();
    if size == 0 {
        return Err("empty output".into());
    }
    let mut head = [0; 12];
    file.rewind()?;
    if size < 32 || file.read_exact(&mut head).is_err() {
        return Err("invalid output".into());
    }
    if photo {
        let mut tail = [0; 2];
        file.seek(SeekFrom::End(-2))?;
        file.read_exact(&mut tail)?;
        if !head.starts_with(&[0xff, 0xd8, 0xff]) || tail != [0xff, 0xd9] {
            return Err("invalid output".into());
        }
    } else {
        if &head[4..8] != b"ftyp" {
            return Err("invalid output".into());
        }
        let (mut header, mut body) = (false, false);
        let mut offset = 0;
        for _ in 0..1024 {
            if offset == size {
                break;
            }
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut head[..8])
                .map_err(|_| "invalid output")?;
            let mut length = u32::from_be_bytes(head[0..4].try_into()?) as u64;
            let mut minimum = 8;
            if length == 1 {
                let mut bytes = [0; 8];
                file.read_exact(&mut bytes).map_err(|_| "invalid output")?;
                length = u64::from_be_bytes(bytes);
                minimum = 16;
            }
            if length < minimum || length > size - offset {
                return Err("invalid output".into());
            }
            if length > minimum {
                header |= &head[4..8] == b"moov";
                body |= &head[4..8] == b"mdat";
            }
            offset += length;
        }
        if !header || !body || offset != size {
            return Err("invalid output".into());
        }
    }
    Ok(size)
}

fn perform(op: &str, p: &Value, stop: &AtomicBool) -> Outcome<Output> {
    let path = Path::new(p["path"].as_str().ok_or("missing file")?);
    let dir = root()?;
    if !path.is_absolute() || !dir.is_absolute() {
        return Err("invalid path".into());
    }
    let dir = dir.canonicalize()?;
    let path = path.canonicalize()?;
    if !path.starts_with(&dir) || !path.is_file() {
        return Err("file outside application data".into());
    }
    let photo = op == "photo";
    let mut cmd = Command::new("ffmpeg");
    cmd.stderr(Stdio::null());
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-y",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        if photo {
            "jpeg_pipe,png_pipe,webp_pipe"
        } else {
            "mov,matroska,webm,avi,mp4"
        },
        "-i",
    ]);
    #[cfg(target_os = "linux")]
    {
        // Pin the opened input and never interpret a user's file name as a
        // sequence pattern. Only the inherited descriptor reaches FFmpeg.
        use std::os::fd::AsRawFd;
        let input = File::open(&path)?;
        if !input.metadata()?.is_file()
            || std::fs::read_link(format!("/proc/self/fd/{}", input.as_raw_fd()))? != path
        {
            return Err("invalid input".into());
        }
        cmd.stdin(input).arg("/proc/self/fd/0");
    }
    #[cfg(not(target_os = "linux"))]
    cmd.stdin(Stdio::null()).arg(&path);
    cmd.args([
        "-map_metadata",
        "-1",
        "-map_metadata:s",
        "-1",
        "-map_chapters",
        "-1",
        "-map",
        "0:v:0",
    ]);
    let (ext, mime) = match op {
        "photo" => {
            let edge = p["maxEdge"]
                .as_u64()
                .filter(|n| (64..=4096).contains(n))
                .ok_or("bad size")?;
            let quality = p["quality"]
                .as_u64()
                .filter(|n| (1..=100).contains(n))
                .ok_or("bad quality")?;
            cmd.args([
                "-frames:v",
                "1",
                "-vf",
                &format!(
                    "scale='min({edge},iw)':'min({edge},ih)':force_original_aspect_ratio=decrease"
                ),
                "-q:v",
                &(31 - quality * 29 / 100).to_string(),
                "-f",
                "mjpeg",
            ]);
            (".jpg", "image/jpeg")
        }
        "video" => {
            let res = p["resolution"]
                .as_u64()
                .filter(|n| *n == 720 || *n == 1080)
                .ok_or("bad resolution")?;
            let wide = res * 16 / 9;
            let filter = format!(
                "scale='min(iw,if(gt(iw,ih),{wide},{res}))':'min(ih,if(gt(iw,ih),{res},{wide}))':force_original_aspect_ratio=decrease:force_divisible_by=2"
            );
            cmd.args([
                "-map",
                "0:a:0?",
                "-vf",
                &filter,
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ]);
            (".mp4", "video/mp4")
        }
        _ => return Err("invalid operation".into()),
    };
    let destination = || {
        tempfile::Builder::new()
            .prefix("surface-")
            .suffix(ext)
            .tempfile_in(&dir)
    };
    #[cfg(not(target_os = "linux"))]
    let (mut file, path) = {
        let (file, path) = destination()?.into_parts();
        cmd.stdout(Stdio::null()).arg(&path);
        (file, path)
    };
    #[cfg(target_os = "linux")]
    let mut file = {
        // Keep partial output unnamed even on a host crash. A regular fd
        // allows the MP4 muxer to seek when it moves the index to the front.
        let file = tempfile::tempfile_in(&dir)?;
        cmd.stdout(file.try_clone()?).arg("/proc/self/fd/1");
        file
    };
    convert(&mut cmd, stop, Duration::from_secs(540))?;
    let bytes = validate(&mut file, photo)?;
    if stop.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    #[cfg(target_os = "linux")]
    let path = {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let fd = std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        let entry = destination()?;
        let name = entry.path().to_owned();
        let target = std::ffi::CString::new(name.as_os_str().as_bytes())?;
        entry.close()?;
        // Link an O_TMPFILE without replacing any existing directory entry.
        if unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                fd.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        } == 0
        {
            TempPath::try_from_path(name)?
        } else {
            // Some filesystems can only emulate anonymous files by unlinking.
            let mut copy = destination()?;
            file.rewind()?;
            while std::io::copy(&mut Read::by_ref(&mut file).take(1024 * 1024), &mut copy)? > 0 {
                if stop.load(Ordering::Acquire) {
                    return Err("cancelled".into());
                }
            }
            if copy.as_file().metadata()?.len() != bytes {
                return Err("incomplete conversion".into());
            }
            copy.into_temp_path()
        }
    };
    Ok(Output { path, bytes, mime })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn bad_outputs() {
        let mut file = tempfile::tempfile().unwrap();
        assert!(validate(&mut file, true).is_err());
        file.write_all(b"\0\0\0\x18ftypmp42\0\0\0\0isommp42\0\0\0\x10moovtruncated")
            .unwrap();
        assert!(validate(&mut file, false).is_err());
        assert!(validate(&mut file, true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn deadline_and_cancellation() {
        let stop = AtomicBool::new(false);
        let mut child = Command::new("sleep");
        child.arg("30");
        let now = Instant::now();
        let e = convert(&mut child, &stop, Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.to_string(), "conversion timed out");
        assert!(now.elapsed() < Duration::from_secs(3));
        stop.store(true, Ordering::Release);
        let e = convert(&mut child, &stop, Duration::from_secs(2)).unwrap_err();
        assert_eq!(e.to_string(), "cancelled");
    }
}
