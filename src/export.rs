//! Offline export.
//!
//! Decode the source as fast as the CPU can, run the same `Sim` over every
//! frame, and pipe raw RGBA into a second ffmpeg that encodes H.264 and applies
//! the audio decay. No screen capture, no real-time dependency.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;

use crate::audio::filter_chain;
use crate::sim::Sim;

pub enum ExportMsg {
    Progress { frame: u64, total: u64 },
    Done(PathBuf),
    Failed(String),
    Cancelled,
}

pub struct Options {
    pub source: PathBuf,
    pub output: PathBuf,
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    pub total_frames: u64,
    pub audio_rot: f32,
    pub has_audio: bool,
}

pub fn has_audio(path: &Path) -> bool {
    Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .map(|output| {
            output.status.success() && !output.stdout.iter().all(|byte| byte.is_ascii_whitespace())
        })
        .unwrap_or(false)
}

pub fn run(options: Options, mut sim: Sim, tx: Sender<ExportMsg>, cancel: Arc<AtomicBool>) {
    match run_inner(&options, &mut sim, &tx, &cancel) {
        Ok(()) => {
            let _ = tx.send(ExportMsg::Done(options.output.clone()));
        }
        Err(error) if error == "cancelled" => {
            let _ = fs::remove_file(&options.output);
            let _ = tx.send(ExportMsg::Cancelled);
        }
        Err(error) => {
            let _ = fs::remove_file(&options.output);
            let _ = tx.send(ExportMsg::Failed(error));
        }
    }
}

fn run_inner(
    options: &Options,
    sim: &mut Sim,
    tx: &Sender<ExportMsg>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let w = options.width;
    let h = options.height;
    let fps = options.fps.max(1.0);
    let frame_len = w * h * 4;

    let mut decoder = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&options.source)
        .args([
            "-an",
            "-vf",
            &format!("scale={w}:{h}:flags=fast_bilinear"),
            "-r",
            &format!("{fps:.6}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not start decoder: {error}"))?;

    let mut encoder = Command::new("ffmpeg");
    encoder
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{w}x{h}"),
            "-r",
            &format!("{fps:.6}"),
            "-i",
            "pipe:0",
        ])
        .arg("-i")
        .arg(&options.source)
        .args(["-map", "0:v:0"]);

    if options.has_audio {
        encoder
            .args(["-map", "1:a:0", "-c:a", "aac", "-b:a", "160k", "-af"])
            .arg(filter_chain(options.audio_rot));
    } else {
        encoder.arg("-an");
    }

    encoder
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "20",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-shortest",
        ])
        .arg(&options.output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut encoder = encoder
        .spawn()
        .map_err(|error| format!("could not start encoder: {error}"))?;

    let mut input = decoder
        .stdout
        .take()
        .ok_or_else(|| "decoder produced no stdout".to_owned())?;
    let mut output = encoder
        .stdin
        .take()
        .ok_or_else(|| "encoder produced no stdin".to_owned())?;

    let stderr_thread = encoder.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        })
    });

    tx.send(ExportMsg::Progress {
        frame: 0,
        total: options.total_frames,
    })
    .ok();

    let mut frame_buf = vec![0u8; frame_len];
    let mut frame_no = 0u64;
    let step = 1.0 / fps;

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = decoder.kill();
            let _ = encoder.kill();
            return Err("cancelled".to_owned());
        }

        match input.read_exact(&mut frame_buf) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => {
                let _ = decoder.kill();
                let _ = encoder.kill();
                return Err(format!("decode failed at frame {frame_no}: {error}"));
            }
        }

        sim.set_frame(&frame_buf);
        sim.advance(step);

        if let Err(error) = output.write_all(sim.pixels()) {
            let _ = decoder.kill();
            let _ = encoder.kill();
            return Err(format!("encode failed at frame {frame_no}: {error}"));
        }

        frame_no += 1;
        if frame_no % 10 == 0 {
            tx.send(ExportMsg::Progress {
                frame: frame_no,
                total: options.total_frames,
            })
            .ok();
        }
    }

    drop(output);

    let encode_status = encoder
        .wait()
        .map_err(|error| format!("encoder wait failed: {error}"))?;
    let _ = decoder.kill();
    let _ = decoder.wait();

    if !encode_status.success() {
        let stderr = stderr_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        return Err(format!(
            "encoder failed: {}",
            stderr.lines().last().unwrap_or("unknown ffmpeg error")
        ));
    }

    let _ = stderr_thread.and_then(|handle| handle.join().ok());

    tx.send(ExportMsg::Progress {
        frame: frame_no,
        total: frame_no,
    })
    .ok();

    Ok(())
}
