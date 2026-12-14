# Backrooms Video

A small, local Linux app that plays a video and slowly **forgets** it.

Every tick, the picture is warped, blurred and colour-collapsed, then partly
refreshed from the live video. Because the damage is applied to the
already-damaged picture, errors compound. After a few minutes the video looks
like something trying to reconstruct it from memory.

No AI, no network, no cloud, no telemetry. The video never leaves your disk.

```
cargo run --release -- /path/to/video.mp4
```

![status](https://img.shields.io/badge/status-v0.1%20prototype-6b4f8a)

## What it does

- Plays any format `ffmpeg` can decode.
- Native file picker (`zenity`/`kdialog`) plus drag-and-drop.
- Forgets on a timer you choose (0.25s to 30s).
- Warps pixels, shifts colour channels, blurs, and collapses the palette each
  tick. Different tiles of the screen age at different rates.
- Finds text-like patches using edge density and contrast (no OCR, no AI) and
  copies them sideways with feathered, blurred edges.
- **Modes:** `rot` (text smudge), `faces` (finds vertically symmetric, detailed
  patches and doubles eyes/mouths), `objects` (finds patches with the same
  colours in the same arrangement and copies/doubles them), and `chaos`.
- **Sound rot:** lowpass, bit reduction, vibrato and echo. The audio restarts
  and gets re-damaged on every forget tick.
- **Export:** renders the effect offline from 0:00 at preview resolution
  (960px) and encodes a deliberately small H.264 + AAC MP4 (CRF 30, 96k
  audio, slow preset), with the same audio rot.
- Keeps a little of the live video in the memory, so it never fully dies.
- Click the timeline to seek; memory resets and rebuilds from there.

## Controls

| Input | Action |
|---|---|
| `space` | play / pause |
| `←` / `→` | seek 5s |
| click **open video** | native file picker |
| drop a file | open it |
| click the empty stage | native file picker |
| click timeline | seek |
| mode buttons | rot / faces / objects / chaos |
| sliders | tune decay, regions, text and sound |
| **export** / **export mp4** | save a processed MP4 |

Video files only (`mp4`, `mkv`, `mov`, `webm`, `avi`, `m4v`). For music and
other media, use a normal player like VLC.

## Requirements

- Linux (X11 or Wayland)
- Rust stable (built with 1.100)
- `ffmpeg` and `ffprobe` on `PATH`

Arch:

```sh
sudo pacman -S ffmpeg
cargo build --release
./target/release/backrooms-video /path/to/video.mp4
```

The app deliberately shells out to `ffmpeg` instead of linking it. That keeps
the Rust build free of FFI and makes every format ffmpeg supports work for
free.

## How it works

```
ffmpeg ──raw RGBA frames──► decode thread ──► Sim
                                               │
                          every tick: warp → blur → quantize
                                               │
                          every frame: memory ← live frame (small blend)
                                               │
                                               ▼
                                         egui texture
```

- `src/decode.rs` probes the video and streams raw RGBA frames from `ffmpeg`.
- `src/sim.rs` owns the feedback buffer and all decay math. It has no UI or
  video dependencies, so it can be tested and reused for export later.
- `src/audio.rs` runs a filtered `ffplay` next to the video. It is restarted on
  ticks and seeks so the sound decays with the picture.
- `src/export.rs` decodes the source as fast as possible, runs the same `Sim`
  over every frame, and pipes raw RGBA into a second ffmpeg that encodes
  H.264 + AAC.
- `src/app.rs` is the egui UI, playback clock and file handling.

The effect is intentionally CPU-side for now: 960 px wide, tuned for 30 fps on
a desktop CPU. The same simulation is the plan for offline export and a GPU
port.

## Size

- Source: under 200 KB.
- Built binary: roughly 8 MB.
- Build cache (`target/`): a few GB, ignored by git, `cargo clean` reclaims it.
- Models: none.

## Limitations / next

- [x] audio, and audio decay (lowpass / bitcrush / wobble)
- [x] face/object modes using colour and symmetry matching
- [x] deterministic MP4 export
- [ ] custom event timestamps, not just regular ticks
- [ ] GPU shader pass (`wgpu` or `glow`) for 1080p+ preview
- [ ] frame-accurate seeking (current seek is fast/approximate)
- [ ] project save/load with presets

The audio is deliberately approximate: it restarts on ticks and seeks, so it
is not sample-accurate to the video. Export is fixed at the 960px preview
resolution.

## License

No license yet. Personal project.
