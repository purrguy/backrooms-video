//! Video probing and decoding.
//!
//! We deliberately do not link against ffmpeg. We shell out to the `ffmpeg`
//! and `ffprobe` binaries and read raw RGBA frames from a pipe. It is a few
//! hundred lines simpler than FFI, and any format ffmpeg can decode works.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Working resolution for the effect. The picture is intentionally soft.
pub const PREVIEW_WIDTH: usize = 960;

#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    pub duration: f64,
}

pub fn preview_size(src_w: usize, src_h: usize) -> (usize, usize) {
    let w = src_w.clamp(2, PREVIEW_WIDTH);
    let mut h = ((w as f64 * src_h as f64 / src_w as f64).round() as usize).max(2);
    if h % 2 != 0 {
        h -= 1;
    }
    (w, h)
}

pub fn probe(path: &Path) -> Result<VideoInfo, String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,avg_frame_rate,duration:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("could not run ffprobe: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffprobe: {}", err.trim()));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut width = 0usize;
    let mut height = 0usize;
    let mut fps = 30.0f64;
    let mut duration = 0.0f64;

    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "width" => width = value.parse().unwrap_or(0),
            "height" => height = value.parse().unwrap_or(0),
            "avg_frame_rate" => fps = parse_rate(value).unwrap_or(30.0),
            "duration" if duration <= 0.0 => duration = value.parse().unwrap_or(0.0),
            _ => {}
        }
    }

    if width == 0 || height == 0 {
        return Err(
            "this file has no video stream (the forgetting player needs a video)".to_owned(),
        );
    }

    Ok(VideoInfo {
        width,
        height,
        fps: fps.clamp(1.0, 240.0),
        duration: duration.max(0.0),
    })
}

fn parse_rate(text: &str) -> Option<f64> {
    if let Some((num, den)) = text.split_once('/') {
        let num: f64 = num.parse().ok()?;
        let den: f64 = den.parse().ok()?;
        if den > 0.0 {
            return Some(num / den);
        }
    }
    text.parse().ok()
}

pub struct Decoder {
    rx: Option<Receiver<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Child>>,
    thread: Option<JoinHandle<()>>,
}

impl Decoder {
    pub fn spawn(path: &Path, info: &VideoInfo, start_secs: f64) -> Result<Self, String> {
        let (w, h) = preview_size(info.width, info.height);
        let frame_len = w * h * 4;
        let fps = info.fps.max(1.0);
        let scale = format!("scale={w}:{h}:flags=fast_bilinear");
        let rate = format!("{fps:.6}");

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);

        if start_secs > 0.01 {
            // Fast input seek. Good enough for scrubbing and tick alignment.
            cmd.arg("-ss").arg(format!("{start_secs:.3}"));
        }

        cmd.arg("-i")
            .arg(path)
            .args(["-an", "-sn", "-dn", "-vf", &scale, "-r", &rate])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start ffmpeg: {e}"))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg did not expose stdout".to_owned())?;

        let child = Arc::new(Mutex::new(child));
        let thread_child = Arc::clone(&child);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);

        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2);

        let thread = thread::spawn(move || {
            let delay = Duration::from_secs_f64(1.0 / fps);
            loop {
                if thread_stop.load(Ordering::Relaxed) {
                    break;
                }

                let mut frame = vec![0u8; frame_len];
                if stdout.read_exact(&mut frame).is_err() {
                    break;
                }
                if tx.send(frame).is_err() {
                    break;
                }

                // Pace the decoder in real time. The UI consumes at its own
                // rate; the small channel provides buffering, not a backlog.
                thread::sleep(delay);
            }

            if let Ok(mut child) = thread_child.lock() {
                let _ = child.kill();
            }
        });

        Ok(Self {
            rx: Some(rx),
            stop,
            child,
            thread: Some(thread),
        })
    }

    /// Pull every ready frame, keeping only the newest. Returns `(frame, ended)`.
    pub fn drain(&self) -> (Option<Vec<u8>>, bool) {
        let Some(rx) = &self.rx else {
            return (None, true);
        };

        let mut latest = None;
        let mut ended = false;
        loop {
            match rx.try_recv() {
                Ok(frame) => latest = Some(frame),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ended = true;
                    break;
                }
            }
        }
        (latest, ended)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);

        // Drop the receiver first: the decoder thread may be blocked in send().
        self.rx.take();

        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
