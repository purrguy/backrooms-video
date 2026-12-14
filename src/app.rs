use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Instant;

use eframe::egui;
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText, Sense,
    Stroke, StrokeKind,
};

use crate::audio::Audio;
use crate::decode::{self, Decoder, VideoInfo};
use crate::export::{self, ExportMsg};
use crate::sim::{Mode, Sim};

const BG: Color32 = Color32::from_rgb(9, 9, 12);
const PANEL: Color32 = Color32::from_rgb(16, 16, 20);
const PANEL2: Color32 = Color32::from_rgb(20, 20, 25);
const LINE: Color32 = Color32::from_rgb(35, 35, 44);
const TEXT: Color32 = Color32::from_rgb(233, 231, 240);
const MUTED: Color32 = Color32::from_rgb(139, 135, 152);
const DIM: Color32 = Color32::from_rgb(95, 91, 109);
const ACCENT: Color32 = Color32::from_rgb(195, 169, 255);
const ACCENT_LINE: Color32 = Color32::from_rgba_premultiplied(69, 60, 90, 90);
const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(21, 19, 28, 28);
const DANGER: Color32 = Color32::from_rgb(255, 143, 143);
const GREEN: Color32 = Color32::from_rgb(125, 191, 139);

struct Preset {
    name: &'static str,
    tick: f64,
    decay: f32,
    memory: f32,
    blur: f32,
    colors: f32,
    warp: f32,
    text: f32,
    regions: f32,
    audio: f32,
    mode: Mode,
}

const PRESETS: [Preset; 4] = [
    Preset {
        name: "slow rot",
        tick: 5.0,
        decay: 0.35,
        memory: 0.08,
        blur: 0.5,
        colors: 12.0,
        warp: 0.5,
        text: 0.55,
        regions: 0.5,
        audio: 0.25,
        mode: Mode::Decay,
    },
    Preset {
        name: "codec death",
        tick: 1.0,
        decay: 0.8,
        memory: 0.04,
        blur: 0.7,
        colors: 5.0,
        warp: 0.8,
        text: 0.9,
        regions: 0.9,
        audio: 0.9,
        mode: Mode::Chaos,
    },
    Preset {
        name: "long exposure",
        tick: 8.0,
        decay: 0.25,
        memory: 0.03,
        blur: 0.3,
        colors: 20.0,
        warp: 0.4,
        text: 0.35,
        regions: 0.6,
        audio: 0.3,
        mode: Mode::Objects,
    },
    Preset {
        name: "heat death",
        tick: 15.0,
        decay: 0.7,
        memory: 0.05,
        blur: 0.8,
        colors: 4.0,
        warp: 0.9,
        text: 1.0,
        regions: 1.0,
        audio: 1.0,
        mode: Mode::Faces,
    },
];

enum Action {
    Open(PathBuf),
    Seek(f64),
    ResetMemory,
    Restart,
    Preset(usize),
}

pub struct App {
    sim: Option<Sim>,
    decoder: Option<Decoder>,
    video: Option<VideoInfo>,
    texture: Option<egui::TextureHandle>,

    path: Option<PathBuf>,
    path_input: String,
    show_path: bool,
    duration: f64,
    playing: bool,
    ended: bool,
    error: Option<String>,
    needs_upload: bool,
    last_update: Instant,
    audio: Audio,
    audio_started: bool,
    audio_tick: u64,

    export_rx: Option<Receiver<ExportMsg>>,
    export_cancel: Option<Arc<AtomicBool>>,
    export_progress: Option<(u64, u64)>,
    export_notice: Option<String>,
    export_failed: bool,

    active_preset: Option<usize>,
    tick_secs: f64,
    decay: f32,
    memory: f32,
    blur: f32,
    colors: f32,
    warp: f32,
    text: f32,
    regions: f32,
    mode: Mode,
    audio_rot: f32,
}

pub fn install_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = PANEL2;
    visuals.faint_bg_color = PANEL2;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.hyperlink_color = ACCENT;

    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(42, 41, 51);
    visuals.widgets.inactive.weak_bg_fill = PANEL2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, MUTED);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(52, 48, 66);
    visuals.widgets.hovered.weak_bg_fill = PANEL2;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_LINE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);

    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT);

    for widgets in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widgets.corner_radius = CornerRadius::same(6);
    }

    ctx.set_theme(egui::Theme::Dark);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.slider_width = 160.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(11.5));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(9.5));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(15.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(9.5));
    ctx.set_style_of(egui::Theme::Dark, style);
}

impl App {
    pub fn new(initial: Option<PathBuf>) -> Self {
        let mut app = Self {
            sim: None,
            decoder: None,
            video: None,
            texture: None,
            path: None,
            path_input: String::new(),
            show_path: false,
            duration: 0.0,
            playing: false,
            ended: false,
            error: None,
            needs_upload: false,
            last_update: Instant::now(),
            audio: Audio::new(),
            audio_started: false,
            audio_tick: 0,
            export_rx: None,
            export_cancel: None,
            export_progress: None,
            export_notice: None,
            export_failed: false,
            active_preset: Some(0),
            tick_secs: 5.0,
            decay: 0.35,
            memory: 0.08,
            blur: 0.5,
            colors: 12.0,
            warp: 0.5,
            text: 0.6,
            regions: 0.7,
            mode: Mode::Decay,
            audio_rot: 0.35,
        };

        if let Some(path) = initial {
            app.load_video(path);
        }
        app
    }

    fn load_video(&mut self, path: PathBuf) {
        self.audio.stop();
        self.audio_started = false;
        self.audio_tick = 0;
        self.export_notice = None;

        let loaded = decode::probe(&path).and_then(|info| {
            let (w, h) = decode::preview_size(info.width, info.height);
            let decoder = Decoder::spawn(&path, &info, 0.0)?;
            Ok((info, w, h, decoder))
        });

        match loaded {
            Ok((info, w, h, decoder)) => {
                let mut sim = Sim::new(w, h, 0xBADC_0DE5_1234_5678);
                sim.tick_secs = self.tick_secs;
                sim.decay = self.decay;
                sim.memory = self.memory;
                sim.blur = self.blur;
                sim.colors = self.colors;
                sim.warp = self.warp;
                sim.text = self.text;
                sim.regions = self.regions;
                sim.mode = self.mode;
                sim.reset(0.0);

                self.duration = info.duration;
                self.video = Some(info);
                self.sim = Some(sim);
                self.decoder = Some(decoder);
                self.path = Some(path.clone());
                self.path_input = path.display().to_string();
                self.texture = None;
                self.playing = true;
                self.ended = false;
                self.error = None;
                self.needs_upload = true;
                self.last_update = Instant::now();
            }
            Err(error) => {
                self.error = Some(error);
                self.playing = false;
            }
        }
    }

    fn seek(&mut self, t: f64) {
        self.audio.stop();
        self.audio_started = false;
        self.audio_tick = 0;

        let (Some(path), Some(info)) = (self.path.clone(), self.video.clone()) else {
            return;
        };

        let t = if self.duration > 0.0 {
            t.clamp(0.0, self.duration)
        } else {
            t.max(0.0)
        };

        match Decoder::spawn(&path, &info, t) {
            Ok(decoder) => {
                self.decoder = Some(decoder);
                if let Some(sim) = self.sim.as_mut() {
                    sim.reset(t);
                }
                self.playing = true;
                self.ended = false;
                self.error = None;
                self.needs_upload = true;
                self.last_update = Instant::now();
            }
            Err(error) => {
                self.error = Some(error);
                self.playing = false;
            }
        }
    }

    fn toggle_play(&mut self) {
        if self.sim.is_none() {
            return;
        }
        if self.ended {
            self.seek(0.0);
            return;
        }
        self.playing = !self.playing;
        if self.playing {
            self.audio_started = false;
        } else {
            self.audio.stop();
        }
        self.last_update = Instant::now();
    }

    fn start_audio(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(sim) = self.sim.as_ref() else {
            return;
        };
        self.audio.play(&path, sim.time, self.audio_rot);
        self.audio_started = true;
    }

    fn start_export(&mut self) {
        if self.export_rx.is_some() {
            return;
        }

        let (Some(source), Some(info)) = (self.path.clone(), self.video.clone()) else {
            return;
        };
        let Some(current) = self.sim.as_ref() else {
            return;
        };

        let (w, h) = (current.w, current.h);
        let Some(output) = pick_export_path(&source) else {
            return;
        };

        let fps = info.fps.max(1.0);
        let total_frames = if self.duration > 0.0 {
            (self.duration * fps).round() as u64
        } else {
            0
        };

        let mut sim = Sim::new(w, h, 0xBADC_0DE5_1234_5678);
        sim.tick_secs = self.tick_secs;
        sim.decay = self.decay;
        sim.memory = self.memory;
        sim.blur = self.blur;
        sim.colors = self.colors;
        sim.warp = self.warp;
        sim.text = self.text;
        sim.regions = self.regions;
        sim.mode = self.mode;
        sim.reset(0.0);

        let has_audio = export::has_audio(&source);
        let options = export::Options {
            source,
            output: output.clone(),
            width: w,
            height: h,
            fps,
            total_frames,
            audio_rot: self.audio_rot,
            has_audio,
        };

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = Arc::clone(&cancel);
        thread::spawn(move || export::run(options, sim, tx, thread_cancel));

        self.export_rx = Some(rx);
        self.export_cancel = Some(cancel);
        self.export_progress = Some((0, total_frames));
        self.export_notice = None;
        self.export_failed = false;
        self.playing = false;
        self.audio.stop();
        self.audio_started = false;
    }

    fn cancel_export(&mut self) {
        if let Some(cancel) = &self.export_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn poll_export(&mut self) {
        let mut finished: Option<Result<PathBuf, String>> = None;

        if let Some(rx) = &self.export_rx {
            loop {
                match rx.try_recv() {
                    Ok(ExportMsg::Progress { frame, total }) => {
                        self.export_progress = Some((frame, total));
                    }
                    Ok(ExportMsg::Done(path)) => {
                        finished = Some(Ok(path));
                        break;
                    }
                    Ok(ExportMsg::Failed(error)) => {
                        finished = Some(Err(error));
                        break;
                    }
                    Ok(ExportMsg::Cancelled) => {
                        finished = Some(Err("export cancelled".to_owned()));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some(Err("export thread stopped".to_owned()));
                        break;
                    }
                }
            }
        }

        if let Some(result) = finished {
            self.export_rx = None;
            self.export_cancel = None;
            self.export_progress = None;

            match result {
                Ok(path) => {
                    self.export_notice = Some(format!("saved {}", path.display()));
                    self.export_failed = false;
                }
                Err(error) => {
                    self.export_notice = Some(error);
                    self.export_failed = true;
                }
            }
        }
    }

    fn apply_preset(&mut self, index: usize) {
        let preset = &PRESETS[index];
        self.tick_secs = preset.tick;
        self.decay = preset.decay;
        self.memory = preset.memory;
        self.blur = preset.blur;
        self.colors = preset.colors;
        self.warp = preset.warp;
        self.text = preset.text;
        self.regions = preset.regions;
        self.audio_rot = preset.audio;
        self.mode = preset.mode;
        self.active_preset = Some(index);

        if let Some(sim) = self.sim.as_mut() {
            sim.tick_secs = preset.tick;
            sim.decay = preset.decay;
            sim.memory = preset.memory;
            sim.blur = preset.blur;
            sim.colors = preset.colors;
            sim.warp = preset.warp;
            sim.text = preset.text;
            sim.regions = preset.regions;
            sim.mode = preset.mode;
            sim.realign_ticks();
            sim.restart_memory();
        }
        self.needs_upload = true;
        self.audio_started = false;
        self.audio_tick = self.sim.as_ref().map_or(0, |sim| sim.tick_count);
    }

    fn time(&self) -> f64 {
        self.sim.as_ref().map_or(0.0, |sim| sim.time)
    }

    fn next_tick_in(&self) -> f64 {
        let time = self.time();
        let secs = self.tick_secs.max(0.05);
        (((time / secs).floor() + 1.0) * secs - time).max(0.0)
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .next()
        });
        if let Some(path) = dropped {
            self.load_video(path);
            return;
        }

        if ctx.egui_wants_keyboard_input() {
            return;
        }

        let (space, left, right) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
            )
        });

        if space {
            self.toggle_play();
        }
        if left {
            self.seek(self.time() - 5.0);
        }
        if right {
            self.seek(self.time() + 5.0);
        }
    }

    fn advance(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let dt = (now - self.last_update).as_secs_f64().min(0.1);
        self.last_update = now;

        let mut fresh_frame = false;
        let mut tick_now = self.sim.as_ref().map_or(0, |sim| sim.tick_count);

        if self.playing {
            let mut ended = false;

            if let (Some(decoder), Some(sim)) = (self.decoder.as_ref(), self.sim.as_mut()) {
                let (frame, decoder_ended) = decoder.drain();
                if let Some(frame) = frame {
                    sim.set_frame(&frame);
                    fresh_frame = true;
                }
                sim.advance(dt);
                tick_now = sim.tick_count;
                ended = decoder_ended;
            }

            let mut stop = false;
            if let Some(sim) = self.sim.as_mut() {
                if sim.take_dirty() {
                    self.needs_upload = true;
                }
                if ended || (self.duration > 0.0 && sim.time >= self.duration) {
                    if self.duration > 0.0 {
                        sim.time = self.duration;
                    }
                    stop = true;
                }
            }

            if stop {
                self.playing = false;
                self.ended = true;
            }
        }

        if self.playing {
            let tick_changed = tick_now != self.audio_tick;
            if tick_changed {
                self.audio_tick = tick_now;
            }
            if (fresh_frame && !self.audio_started) || tick_changed {
                self.start_audio();
            }
        } else {
            self.audio.stop();
            self.audio_started = false;
        }

        self.upload(ctx);
    }

    fn upload(&mut self, ctx: &egui::Context) {
        if !self.needs_upload {
            return;
        }
        let Some(sim) = self.sim.as_ref() else {
            self.needs_upload = false;
            return;
        };

        let image = egui::ColorImage::from_rgba_premultiplied([sim.w, sim.h], sim.pixels());

        if let Some(texture) = self.texture.as_mut() {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.texture =
                Some(ctx.load_texture("video-frame", image, egui::TextureOptions::LINEAR));
        }
        self.needs_upload = false;
    }

    fn apply_settings(&mut self) {
        let Some(sim) = self.sim.as_mut() else {
            return;
        };

        sim.decay = self.decay;
        sim.memory = self.memory;
        sim.blur = self.blur;
        sim.colors = self.colors;
        sim.warp = self.warp;
        sim.text = self.text;
        sim.regions = self.regions;
        sim.mode = self.mode;

        if (sim.tick_secs - self.tick_secs).abs() > f64::EPSILON {
            sim.tick_secs = self.tick_secs;
            sim.realign_ticks();
        }
    }

    fn rail(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.label(RichText::new("BACKROOMS").size(15.0).strong());
        ui.label(RichText::new("VIDEO MEMORY").size(8.5).color(DIM));
        ui.add_space(18.0);

        Frame::new()
            .fill(PANEL2)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                let (thumb, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), Sense::hover());
                ui.painter().rect_filled(
                    thumb,
                    CornerRadius::same(6),
                    Color32::from_rgb(118, 103, 60),
                );
                for i in 0..7 {
                    let y = thumb.top() + 7.0 + i as f32 * 7.0;
                    ui.painter().line_segment(
                        [
                            egui::pos2(thumb.left() + 2.0, y),
                            egui::pos2(thumb.right() - 2.0, y),
                        ],
                        Stroke::new(1.0, Color32::from_black_alpha(30)),
                    );
                }

                ui.add_space(6.0);
                let name = self
                    .path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .and_then(|name| name.to_str())
                    .unwrap_or("no video loaded");
                ui.label(RichText::new(name).size(11.0));
                let meta = match &self.video {
                    Some(info) => format!(
                        "{} · {}×{} · {:.0}fps",
                        fmt_clock(self.duration),
                        info.width,
                        info.height,
                        info.fps
                    ),
                    None => "drop a file or open below".to_owned(),
                };
                ui.label(RichText::new(meta).size(8.0).monospace().color(DIM));

                if ui
                    .add_sized(
                        [ui.available_width(), 24.0],
                        egui::Button::new(RichText::new("open video").size(9.5))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    if let Some(path) = pick_video_path() {
                        *action = Some(Action::Open(path));
                    } else {
                        self.show_path = true;
                    }
                }

                if !self.show_path && ui.small_button("paste path").clicked() {
                    self.show_path = true;
                }

                if self.show_path {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.path_input)
                            .desired_width(f32::INFINITY)
                            .hint_text("/path/to/video.mp4"),
                    );
                    let enter =
                        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui
                        .add_sized([ui.available_width(), 24.0], egui::Button::new("open"))
                        .clicked()
                        || enter
                    {
                        let text = self.path_input.trim();
                        if !text.is_empty() {
                            *action = Some(Action::Open(PathBuf::from(text)));
                            self.show_path = false;
                        }
                    }
                }
            });

        if let Some(error) = &self.error {
            ui.add_space(6.0);
            ui.label(RichText::new(error).size(8.5).color(DANGER));
        }

        ui.add_space(18.0);
        ui.label(RichText::new("PRESETS").size(8.5).color(DIM));
        ui.add_space(2.0);
        for (index, preset) in PRESETS.iter().enumerate() {
            let active = self.active_preset == Some(index);
            let fill = if active {
                ACCENT_SOFT
            } else {
                Color32::TRANSPARENT
            };
            let stroke = if active {
                Stroke::new(1.0, ACCENT_LINE)
            } else {
                Stroke::new(1.0, Color32::TRANSPARENT)
            };
            let color = if active { TEXT } else { MUTED };

            if ui
                .add_sized(
                    [ui.available_width(), 28.0],
                    egui::Button::new(RichText::new(preset.name).size(11.0).color(color))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(7)),
                )
                .clicked()
            {
                *action = Some(Action::Preset(index));
            }
        }

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.label(
                RichText::new("no ai · no network · offline")
                    .size(8.0)
                    .monospace()
                    .color(DIM),
            );
            ui.label(
                RichText::new(format!(
                    "memory {:.0}% · tile 7/144",
                    self.sim.as_ref().map_or(100.0, |sim| sim.memory_percent())
                ))
                .size(8.0)
                .monospace()
                .color(DIM),
            );
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, GREEN);
                ui.label(RichText::new("local").size(8.0).monospace().color(DIM));
            });
        });
    }

    fn topbar(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.horizontal_centered(|ui| {
            let (status, color) = if self.sim.is_none() {
                ("IDLE", DIM)
            } else if self.playing {
                ("FORGETTING", ACCENT)
            } else {
                ("PAUSED", MUTED)
            };

            Frame::new()
                .fill(if self.playing {
                    ACCENT_SOFT
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(Stroke::new(
                    1.0,
                    if self.playing { ACCENT_LINE } else { LINE },
                ))
                .corner_radius(CornerRadius::same(99))
                .inner_margin(Margin::symmetric(9, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, color);
                        ui.label(RichText::new(status).size(8.5).monospace().color(color));
                    });
                });

            if self.sim.is_some() {
                ui.label(
                    RichText::new(format!("next forget in {:.1}s", self.next_tick_in()))
                        .size(8.5)
                        .monospace()
                        .color(MUTED),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((frame, total)) = self.export_progress {
                    let percent = if total > 0 {
                        (frame as f32 / total as f32 * 100.0).min(100.0) as u32
                    } else {
                        0
                    };
                    ui.label(
                        RichText::new(format!("EXPORTING {percent}%"))
                            .size(8.5)
                            .monospace()
                            .color(ACCENT),
                    );
                    ui.add_space(8.0);
                } else if self.sim.is_some() {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("export").size(9.0).color(ACCENT))
                                .fill(ACCENT_SOFT)
                                .stroke(Stroke::new(1.0, ACCENT_LINE))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        self.start_export();
                    }
                    ui.add_space(6.0);
                }

                if ui
                    .add(
                        egui::Button::new(RichText::new("open video").size(9.0).color(ACCENT))
                            .fill(ACCENT_SOFT)
                            .stroke(Stroke::new(1.0, ACCENT_LINE))
                            .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    if let Some(path) = pick_video_path() {
                        *action = Some(Action::Open(path));
                    } else {
                        self.show_path = true;
                    }
                }
                ui.add_space(8.0);

                let line = if self.sim.is_none() {
                    "drop a video".to_owned()
                } else {
                    format!(
                        "{} · {}",
                        if self.playing { "PLAYING" } else { "PAUSED" },
                        fmt_time(self.time())
                    )
                };
                ui.label(RichText::new(line).size(8.5).monospace().color(DIM));
            });
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("forget").size(14.0).strong());
                ui.label(
                    RichText::new(
                        "Every tick, the memory is damaged, then partly re-grounded in the live frame.",
                    )
                    .size(9.5)
                    .color(DIM),
                );
                ui.add_space(16.0);

                ui.label(RichText::new("MODE").size(8.5).strong().color(DIM));
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    for (mode, label) in [
                        (Mode::Decay, "rot"),
                        (Mode::Faces, "faces"),
                        (Mode::Objects, "objects"),
                        (Mode::Chaos, "chaos"),
                    ] {
                        if ui
                            .selectable_label(
                                self.mode == mode,
                                RichText::new(label).size(9.5).color(if self.mode == mode {
                                    ACCENT
                                } else {
                                    MUTED
                                }),
                            )
                            .clicked()
                        {
                            self.mode = mode;
                            self.active_preset = None;
                            if let Some(sim) = self.sim.as_mut() {
                                sim.mode = mode;
                            }
                        }
                    }
                });
                ui.add_space(14.0);

                ui.spacing_mut().slider_width = ui.available_width();
                let mut changed = false;

                changed |= {
                    slider_label(ui, "tick interval", &format!("{:.1} s", self.tick_secs));
                    ui.add(
                        egui::Slider::new(&mut self.tick_secs, 0.25..=30.0)
                            .logarithmic(true)
                            .show_value(false),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "decay", &format!("{:.2}", self.decay));
                    ui.add(
                        egui::Slider::new(&mut self.decay, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "memory blend", &format!("{:.2}", self.memory));
                    ui.add(
                        egui::Slider::new(&mut self.memory, 0.01..=0.5)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("LOOK").size(8.5).strong().color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("advanced").size(8.0).color(DIM));
                    });
                });
                ui.add_space(4.0);

                changed |= {
                    slider_label(ui, "blur", &format!("{:.2}", self.blur));
                    ui.add(
                        egui::Slider::new(&mut self.blur, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "colours", &format!("{:.0}", self.colors));
                    ui.add(
                        egui::Slider::new(&mut self.colors, 2.0..=32.0)
                            .step_by(1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "warp", &format!("{:.2}", self.warp));
                    ui.add(
                        egui::Slider::new(&mut self.warp, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "text smudge", &format!("{:.2}", self.text));
                    ui.add(
                        egui::Slider::new(&mut self.text, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };
                ui.add_space(8.0);

                changed |= {
                    slider_label(ui, "regions", &format!("{:.2}", self.regions));
                    ui.add(
                        egui::Slider::new(&mut self.regions, 0.0..=1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                };

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("SOUND").size(8.5).strong().color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("ffplay").size(8.0).color(DIM));
                    });
                });
                ui.add_space(4.0);

                slider_label(ui, "audio rot", &format!("{:.2}", self.audio_rot));
                let audio_response = ui.add(
                    egui::Slider::new(&mut self.audio_rot, 0.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true),
                );
                if audio_response.changed() {
                    self.active_preset = None;
                }
                if audio_response.drag_stopped()
                    || (audio_response.changed() && !audio_response.dragged())
                {
                    self.audio_started = false;
                    self.audio_tick = self.sim.as_ref().map_or(0, |sim| sim.tick_count);
                }

                if changed {
                    self.active_preset = None;
                }

                ui.add_space(18.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 32.0],
                        egui::Button::new("reset memory")
                            .fill(ACCENT_SOFT)
                            .stroke(Stroke::new(1.0, ACCENT_LINE))
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    *action = Some(Action::ResetMemory);
                }
                ui.add_space(6.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 32.0],
                        egui::Button::new("restart from 0:00")
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    *action = Some(Action::Restart);
                }

                ui.add_space(10.0);

                if let Some((frame, total)) = self.export_progress {
                    let progress = if total > 0 {
                        (frame as f32 / total as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let label = if total > 0 {
                        format!("exporting {:.0}%", progress * 100.0)
                    } else {
                        format!("exporting frame {frame}")
                    };
                    ui.add(egui::ProgressBar::new(progress).text(label));

                    if ui
                        .add_sized(
                            [ui.available_width(), 26.0],
                            egui::Button::new("cancel export")
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::new(1.0, LINE))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        self.cancel_export();
                    }
                } else if self.sim.is_some() {
                    if ui
                        .add_sized(
                            [ui.available_width(), 32.0],
                            egui::Button::new("export mp4")
                                .fill(ACCENT_SOFT)
                                .stroke(Stroke::new(1.0, ACCENT_LINE))
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .clicked()
                    {
                        self.start_export();
                    }
                }

                if let Some(notice) = &self.export_notice {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(notice)
                            .size(8.5)
                            .color(if self.export_failed { DANGER } else { GREEN }),
                    );
                }

                ui.add_space(16.0);
                ui.label(
                    RichText::new("space  play / pause\n← →    seek 5s\ndrop   open a video")
                        .size(8.0)
                        .monospace()
                        .color(DIM),
                );
            });
    }

    fn transport(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.horizontal_centered(|ui| {
            let (label, color) = if self.playing {
                ("II", ACCENT)
            } else {
                ("▶", ACCENT)
            };

            if ui
                .add_sized(
                    egui::vec2(38.0, 38.0),
                    egui::Button::new(RichText::new(label).size(13.0).color(color))
                        .fill(ACCENT_SOFT)
                        .stroke(Stroke::new(1.0, ACCENT_LINE))
                        .corner_radius(CornerRadius::same(19)),
                )
                .clicked()
            {
                self.toggle_play();
            }

            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "{} / {}",
                    fmt_time(self.time()),
                    fmt_time(self.duration)
                ))
                .size(9.0)
                .monospace()
                .color(MUTED),
            );
            ui.add_space(8.0);

            let width = (ui.available_width() - 78.0).max(100.0);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, 18.0), Sense::click_and_drag());

            let duration = self.duration;
            let progress = if duration > 0.0 {
                (self.time() / duration).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };

            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(5), PANEL2);

            if progress > 0.0 {
                let filled = Rect::from_min_max(
                    rect.min,
                    egui::pos2(rect.left() + rect.width() * progress, rect.bottom()),
                );
                painter.rect_filled(filled, CornerRadius::same(5), ACCENT_SOFT);
            }

            if duration > 0.0 && duration / self.tick_secs < 2_000.0 {
                let mut marker = self.tick_secs;
                while marker < duration {
                    let x = rect.left() + rect.width() * (marker / duration) as f32;
                    painter.line_segment(
                        [
                            egui::pos2(x, rect.top() + 3.0),
                            egui::pos2(x, rect.bottom() - 3.0),
                        ],
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(195, 169, 255, 45)),
                    );
                    marker += self.tick_secs;
                }
            }

            let x = rect.left() + rect.width() * progress;
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                Stroke::new(2.0, ACCENT),
            );

            if response.hovered() {
                if let Some(pointer) = ui.ctx().pointer_hover_pos() {
                    if rect.contains(pointer) {
                        painter.line_segment(
                            [
                                egui::pos2(pointer.x, rect.top()),
                                egui::pos2(pointer.x, rect.bottom()),
                            ],
                            Stroke::new(1.0, Color32::from_gray(180)),
                        );
                    }
                }
            }

            if duration > 0.0 && (response.clicked() || response.drag_stopped()) {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let fraction = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                    *action = Some(Action::Seek(fraction as f64 * duration));
                }
            }

            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("tick {:.1}s", self.tick_secs))
                    .size(8.5)
                    .monospace()
                    .color(MUTED),
            );
        });
    }

    fn preview(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let stage = ui.available_rect_before_wrap();
        let painter = ui.painter();

        painter.rect_filled(stage, CornerRadius::same(12), Color32::from_rgb(18, 16, 12));
        painter.rect_stroke(
            stage,
            CornerRadius::same(12),
            Stroke::new(1.0, Color32::from_rgb(42, 39, 51)),
            StrokeKind::Inside,
        );

        let (Some(sim), Some(texture)) = (self.sim.as_ref(), self.texture.as_ref()) else {
            draw_empty_stage(painter, stage);

            let response = ui
                .interact(stage, ui.scope_id().with("empty-stage"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                if let Some(path) = pick_video_path() {
                    *action = Some(Action::Open(path));
                }
            }

            if let Some(error) = &self.error {
                draw_error_banner(ui.painter(), stage, error);
            }
            return;
        };

        let image_aspect = sim.w as f32 / sim.h as f32;
        let available = stage.size() - egui::vec2(2.0, 2.0);
        let size = if available.x / available.y > image_aspect {
            egui::vec2(available.y * image_aspect, available.y)
        } else {
            egui::vec2(available.x, available.x / image_aspect)
        };

        let image_rect = Rect::from_center_size(stage.center(), size);
        painter.image(
            texture.id(),
            image_rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        let pill = Rect::from_min_size(stage.min + egui::vec2(14.0, 14.0), egui::vec2(184.0, 24.0));
        painter.rect_filled(pill, CornerRadius::same(12), Color32::from_black_alpha(160));
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            format!("memory {:.0}% · reconstructed", sim.memory_percent()),
            FontId::monospace(8.5),
            Color32::from_rgb(220, 215, 232),
        );

        let mut meta = format!(
            "tick {:.1}s · next {:.1}s · {} text",
            self.tick_secs,
            self.next_tick_in(),
            sim.text_tiles
        );
        if matches!(self.mode, Mode::Faces | Mode::Chaos) {
            meta.push_str(&format!(" · {} faces", sim.face_tiles));
        }
        if matches!(self.mode, Mode::Objects | Mode::Chaos) {
            meta.push_str(&format!(" · {} obj", sim.object_tiles));
        }

        painter.text(
            egui::pos2(stage.left() + 16.0, stage.bottom() - 12.0),
            Align2::LEFT_BOTTOM,
            meta,
            FontId::monospace(8.0),
            Color32::from_rgba_unmultiplied(240, 235, 250, 150),
        );
        painter.text(
            egui::pos2(stage.right() - 16.0, stage.bottom() - 12.0),
            Align2::RIGHT_BOTTOM,
            format!(
                "{}×{} preview · {:.0} fps",
                sim.w,
                sim.h,
                self.video.as_ref().map_or(30.0, |info| info.fps)
            ),
            FontId::monospace(8.0),
            Color32::from_rgba_unmultiplied(240, 235, 250, 150),
        );

        if let Some(error) = &self.error {
            draw_error_banner(painter, stage, error);
        }

        if let Some((frame, total)) = self.export_progress {
            let progress = if total > 0 {
                (frame as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rect = Rect::from_center_size(
                egui::pos2(stage.center().x, stage.bottom() - 48.0),
                egui::vec2(340.0, 26.0),
            );
            painter.rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(215));
            painter.rect_filled(
                Rect::from_min_size(
                    rect.min + egui::vec2(3.0, 3.0),
                    egui::vec2((rect.width() - 6.0) * progress, rect.height() - 6.0),
                ),
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(195, 169, 255, 80),
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if total > 0 {
                    format!("exporting {:.0}% · {} / {}", progress * 100.0, frame, total)
                } else {
                    format!("exporting frame {frame}")
                },
                FontId::monospace(8.5),
                Color32::from_rgb(225, 220, 240),
            );
        }

        if let Some(notice) = &self.export_notice {
            draw_notice_banner(painter, stage, notice, self.export_failed);
        }

        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            painter.rect_filled(
                stage,
                CornerRadius::same(12),
                Color32::from_rgba_unmultiplied(8, 8, 12, 150),
            );
            painter.rect_stroke(
                stage.shrink(2.0),
                CornerRadius::same(10),
                Stroke::new(2.0, ACCENT),
                StrokeKind::Inside,
            );
            painter.text(
                stage.center(),
                Align2::CENTER_CENTER,
                "release to open",
                FontId::proportional(16.0),
                ACCENT,
            );
        }
    }

    fn apply_action(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Open(path)) => self.load_video(path),
            Some(Action::Seek(t)) => self.seek(t),
            Some(Action::ResetMemory) => {
                if let Some(sim) = self.sim.as_mut() {
                    sim.restart_memory();
                    self.needs_upload = true;
                }
            }
            Some(Action::Restart) => self.seek(0.0),
            Some(Action::Preset(index)) => self.apply_preset(index),
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut action = None;

        self.poll_export();
        self.handle_input(&ctx);
        self.advance(&ctx);

        egui::Panel::left("rail")
            .exact_size(216.0)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(16, 20)),
            )
            .show(ui, |ui| self.rail(ui, &mut action));

        egui::Panel::right("inspector")
            .exact_size(300.0)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(18, 20)),
            )
            .show(ui, |ui| self.inspector(ui, &mut action));

        egui::Panel::top("topbar")
            .exact_size(54.0)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(ui, |ui| self.topbar(ui, &mut action));

        egui::Panel::bottom("transport")
            .exact_size(82.0)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(18, 10)),
            )
            .show(ui, |ui| self.transport(ui, &mut action));

        egui::CentralPanel::no_frame()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(18)))
            .show(ui, |ui| self.preview(ui, &mut action));

        self.apply_settings();
        let acted = action.is_some();
        self.apply_action(action);

        if self.playing || acted {
            ctx.request_repaint();
        }
    }
}

fn slider_label(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.5).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(9.0).monospace());
        });
    });
    ui.add_space(1.0);
}

fn draw_error_banner(painter: &egui::Painter, stage: Rect, error: &str) {
    let message: String = error
        .lines()
        .next()
        .unwrap_or("could not open video")
        .chars()
        .take(72)
        .collect();
    let width = (message.chars().count() as f32 * 5.2 + 28.0).min(stage.width() - 24.0);
    let rect = Rect::from_center_size(
        egui::pos2(stage.center().x, stage.top() + 36.0),
        egui::vec2(width, 24.0),
    );

    painter.rect_filled(
        rect,
        CornerRadius::same(7),
        Color32::from_rgba_unmultiplied(48, 16, 22, 235),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 120, 120, 110)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        message,
        FontId::monospace(8.0),
        DANGER,
    );
}

fn draw_notice_banner(painter: &egui::Painter, stage: Rect, text: &str, failed: bool) {
    let message: String = text.chars().take(90).collect();
    let color = if failed { DANGER } else { GREEN };
    let background = if failed {
        Color32::from_rgba_unmultiplied(48, 16, 22, 235)
    } else {
        Color32::from_rgba_unmultiplied(16, 38, 24, 235)
    };
    let width = (message.chars().count() as f32 * 5.2 + 28.0).min(stage.width() - 24.0);
    let rect = Rect::from_center_size(
        egui::pos2(stage.center().x, stage.top() + 68.0),
        egui::vec2(width, 24.0),
    );

    painter.rect_filled(rect, CornerRadius::same(7), background);
    painter.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(140, 220, 160, 90)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        message,
        FontId::monospace(8.0),
        color,
    );
}

fn pick_export_path(source: &PathBuf) -> Option<PathBuf> {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "video".to_owned());
    let directory = source
        .parent()
        .filter(|parent| parent.is_dir())
        .map(|parent| parent.to_path_buf())
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let default = directory.join(format!("{stem}.forgotten.mp4"));
    let default_text = default.display().to_string();

    if let Ok(output) = Command::new("kdialog")
        .args([
            "--title",
            "Export video",
            "--getsavefilename",
            &default_text,
            "MP4 video (*.mp4)",
        ])
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(force_mp4(PathBuf::from(path)));
            }
        }
        return None;
    }

    let filename = format!("--filename={default_text}");
    if let Ok(output) = Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title=Export video",
            &filename,
            "--file-filter=MP4 video | *.mp4",
        ])
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(force_mp4(PathBuf::from(path)));
            }
        }
    }

    None
}

fn force_mp4(mut path: PathBuf) -> PathBuf {
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.eq_ignore_ascii_case("mp4"))
        != Some(true)
    {
        path.set_extension("mp4");
    }
    path
}

fn pick_video_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let videos = PathBuf::from(&home).join("Videos");
    let start = if videos.is_dir() {
        format!("{}/", videos.display())
    } else {
        format!("{home}/")
    };

    // KDE first, then the GTK dialog. Both are optional; if neither works the
    // caller falls back to the paste-path field.
    if let Ok(output) = Command::new("kdialog")
        .args([
            "--title",
            "Open video",
            "--getopenfilename",
            &start,
            "Video files (*.mp4 *.mkv *.mov *.webm *.avi *.m4v)",
        ])
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        return None;
    }

    let filter = "Video files | *.mp4 *.mkv *.mov *.webm *.avi *.m4v";
    if let Ok(output) = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Open video",
            &format!("--file-filter={filter}"),
            &format!("--filename={start}"),
        ])
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
    }

    None
}

fn draw_empty_stage(painter: &egui::Painter, rect: Rect) {
    let floor_y = rect.top() + rect.height() * 0.72;
    let wall = Rect::from_min_max(rect.min, egui::pos2(rect.right(), floor_y));
    let floor = Rect::from_min_max(egui::pos2(rect.left(), floor_y), rect.max);

    painter.rect_filled(wall, CornerRadius::same(0), Color32::from_rgb(159, 143, 88));
    painter.rect_filled(floor, CornerRadius::same(0), Color32::from_rgb(79, 67, 37));
    painter.rect_filled(
        Rect::from_min_max(
            egui::pos2(rect.left(), floor_y - 7.0),
            egui::pos2(rect.right(), floor_y),
        ),
        CornerRadius::same(0),
        Color32::from_rgb(91, 76, 44),
    );

    let mut x = rect.left();
    while x < rect.right() {
        painter.line_segment(
            [egui::pos2(x, wall.top()), egui::pos2(x, wall.bottom())],
            Stroke::new(1.0, Color32::from_rgb(150, 134, 82)),
        );
        x += 18.0;
    }

    let door = Rect::from_min_size(
        egui::pos2(
            rect.right() - rect.width() * 0.34,
            floor_y - rect.height() * 0.5,
        ),
        egui::vec2(rect.width() * 0.15, rect.height() * 0.5),
    );
    painter.rect_filled(door, CornerRadius::same(0), Color32::from_rgb(16, 14, 10));

    // Soft vignette from four translucent edges.
    let edge = rect.width().min(rect.height()) * 0.09;
    for band in [
        Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + edge)),
        Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - edge), rect.max),
        Rect::from_min_max(rect.min, egui::pos2(rect.left() + edge, rect.bottom())),
        Rect::from_min_max(egui::pos2(rect.right() - edge, rect.top()), rect.max),
    ] {
        painter.rect_filled(band, CornerRadius::same(0), Color32::from_black_alpha(40));
    }

    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "click or drop a video",
        FontId::proportional(15.0),
        Color32::from_rgba_unmultiplied(255, 250, 230, 150),
    );
    painter.text(
        rect.center() + egui::vec2(0.0, 20.0),
        Align2::CENTER_CENTER,
        "mp4 · mkv · mov · webm",
        FontId::proportional(10.0),
        Color32::from_rgba_unmultiplied(255, 250, 230, 90),
    );
}

fn fmt_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    let hours = (seconds / 3600.0) as u64;
    let minutes = ((seconds % 3600.0) / 60.0) as u64;
    let secs = seconds % 60.0;

    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:04.1}")
    } else {
        format!("{minutes}:{secs:04.1}")
    }
}

fn fmt_clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    let minutes = (seconds / 60.0) as u64;
    let secs = seconds % 60.0;
    format!("{minutes}:{secs:02.0}")
}
