mod abi;

use serde_json::{json, Value};
use std::{
    sync::{
        mpsc::{self, Receiver, TryRecvError},
        Mutex,
    },
    time::Instant,
};
type Reply = Result<Value, String>;
struct Job {
    id: String,
    start: Instant,
    rx: Receiver<Reply>,
}
static JOB: Mutex<Option<Job>> = Mutex::new(None);
fn dispatch(op: &str, p: &Value) -> Reply {
    let mut slot = JOB.lock().map_err(|_| "worker unavailable")?;
    if op == "poll" {
        let job = slot
            .as_ref()
            .filter(|j| p["request"] == j.id)
            .ok_or("unknown request")?;
        let result = match job.rx.try_recv() {
            Ok(v) => v.map(|v| json!({"done":true,"value":v})),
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
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .to_string();
    let (tx, rx) = mpsc::channel();
    let op = op.to_owned();
    let p = p.clone();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(perform(&op, &p).map_err(|e| e.to_string()));
        })
        .map_err(|_| "cannot spawn worker")?;
    *slot = Some(Job {
        id: id.clone(),
        rx,
        start: Instant::now(),
    });
    Ok(json!({"request":id}))
}
type Outcome<T = Value> = Result<T, Box<dyn std::error::Error>>;

use std::path::{Path, PathBuf};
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
fn perform(op: &str, p: &Value) -> Outcome {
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
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "mov,matroska,webm,avi,image2,jpeg_pipe,png_pipe,webp_pipe,mp4",
        "-i",
    ])
    .arg(path)
    .args(["-map_metadata", "-1", "-map", "0:v:0"]);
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
            ]);
            (".jpg", "image/jpeg")
        }
        "video" => {
            let res = p["resolution"]
                .as_u64()
                .filter(|n| *n == 720 || *n == 1080)
                .ok_or("bad resolution")?;
            cmd.args(["-map","0:a:0?","-vf",&format!("scale='min({},iw)':'min({res},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",res*16/9),"-c:v","libx264","-pix_fmt","yuv420p","-c:a","aac","-movflags","+faststart"]);
            (".mp4", "video/mp4")
        }
        _ => return Err("invalid operation".into()),
    };
    let file = tempfile::Builder::new()
        .prefix("surface-")
        .suffix(ext)
        .tempfile_in(&dir)?
        .into_temp_path();
    let mut child = cmd.arg(&file).spawn()?;
    use wait_timeout::ChildExt;
    match child.wait_timeout(std::time::Duration::from_secs(540))? {
        Some(status) if status.success() => {}
        Some(_) => return Err("conversion failed".into()),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("conversion timed out".into());
        }
    }
    let bytes = file.metadata()?.len();
    if bytes == 0 {
        return Err("empty output".into());
    }
    let path = file.keep()?;
    Ok(json!({"bytes":bytes,"mime":mime,"path":path}))
}
