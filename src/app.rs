use std::path::PathBuf;
use std::time::Instant;

use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke};

use crate::decode::{self, Decoder, VideoInfo};
use crate::sim::Sim;

const BG: Color32 = Color32::from_rgb(7, 7, 9);
const TRACK: Color32 = Color32::from_rgb(30, 30, 35);
const TRACK_FILL: Color32 = Color32::from_rgb(96, 74, 120);
const PLAYHEAD: Color32 = Color32::from_rgb(225, 205, 255);
const TICK_MARK: Color32 = Color32::from_rgba_premultiplied(70, 62, 88, 70);

enum Action {
    Open(PathBuf),
    Seek(f64),
    ResetMemory,
    Restart,
}

pub struct App {
    sim: Option<Sim>,
    decoder: Option<Decoder>,
    video: Option<VideoInfo>,
    texture: Option<egui::TextureHandle>,

    path: Option<PathBuf>,
    path_input: String,
    duration: f64,
    playing: bool,
    ended: bool,
    error: Option<String>,
    needs_upload: bool,
    last_update: Instant,

    tick_secs: f64,
    decay: f32,
    memory: f32,
    blur: f32,
    colors: f32,
    warp: f32,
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
            duration: 0.0,
            playing: false,
            ended: false,
            error: None,
            needs_upload: false,
            last_update: Instant::now(),
            tick_secs: 3.0,
            decay: 0.45,
            memory: 0.06,
            blur: 0.6,
            colors: 10.0,
            warp: 0.7,
        };

        if let Some(path) = initial {
            app.load_video(path);
        }
        app
    }

    fn load_video(&mut self, path: PathBuf) {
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
        self.last_update = Instant::now();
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
            let t = self.sim.as_ref().map_or(0.0, |s| s.time);
            self.seek(t - 5.0);
        }
        if right {
            let t = self.sim.as_ref().map_or(0.0, |s| s.time);
            self.seek(t + 5.0);
        }
    }

    fn advance(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let dt = (now - self.last_update).as_secs_f64().min(0.1);
        self.last_update = now;

        if self.playing {
            let mut ended = false;

            if let (Some(decoder), Some(sim)) = (self.decoder.as_ref(), self.sim.as_mut()) {
                let (frame, decoder_ended) = decoder.drain();
                if let Some(frame) = frame {
                    sim.set_frame(&frame);
                }
                sim.advance(dt);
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

        if (sim.tick_secs - self.tick_secs).abs() > f64::EPSILON {
            sim.tick_secs = self.tick_secs;
            sim.realign_ticks();
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.horizontal(|ui| {
            ui.heading(egui::RichText::new("BACKROOMS").strong());
            ui.separator();

            ui.label("video");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.path_input)
                    .desired_width(460.0)
                    .hint_text("/path/to/video.mp4"),
            );

            let open_clicked = ui.button("open").clicked();
            let enter_pressed =
                response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            if open_clicked || enter_pressed {
                let text = self.path_input.trim();
                if !text.is_empty() {
                    *action = Some(Action::Open(PathBuf::from(text)));
                }
            }

            if let Some(info) = &self.video {
                ui.separator();
                ui.label(format!(
                    "{}×{} · {:.2} fps",
                    info.width, info.height, info.fps
                ));
            }
        });

        if let Some(error) = &self.error {
            ui.colored_label(Color32::from_rgb(245, 120, 120), error);
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.add_space(4.0);
        ui.heading("forget");
        ui.label("Every tick, the memory is damaged, then partly re-grounded in the live frame.");
        ui.add_space(8.0);

        ui.add(
            egui::Slider::new(&mut self.tick_secs, 0.25..=30.0)
                .logarithmic(true)
                .text("tick (s)"),
        );
        ui.add(egui::Slider::new(&mut self.decay, 0.0..=1.0).text("decay"));
        ui.add(egui::Slider::new(&mut self.memory, 0.01..=0.5).text("memory blend"));

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);
        ui.heading("look");
        ui.add(egui::Slider::new(&mut self.blur, 0.0..=1.0).text("blur"));
        ui.add(
            egui::Slider::new(&mut self.colors, 2.0..=32.0)
                .step_by(1.0)
                .text("colours"),
        );
        ui.add(egui::Slider::new(&mut self.warp, 0.0..=1.0).text("warp"));

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(6.0);

        if ui
            .add_sized(
                [ui.available_width(), 28.0],
                egui::Button::new("reset memory"),
            )
            .clicked()
        {
            *action = Some(Action::ResetMemory);
        }
        if ui
            .add_sized(
                [ui.available_width(), 28.0],
                egui::Button::new("restart from 0:00"),
            )
            .clicked()
        {
            *action = Some(Action::Restart);
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(4.0);
        ui.small("space play/pause · ←/→ seek 5s · drop a file anywhere");
    }

    fn transport(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.horizontal(|ui| {
            let label = if self.playing { "pause" } else { "play" };
            if ui.button(label).clicked() {
                self.toggle_play();
            }
            if ui.button("restart").clicked() {
                *action = Some(Action::Restart);
            }

            let time = self.sim.as_ref().map_or(0.0, |s| s.time);
            ui.monospace(format!("{} / {}", fmt_time(time), fmt_time(self.duration)));
            ui.separator();
            ui.label(format!("tick {:.2}s", self.tick_secs));

            if self.ended {
                ui.colored_label(Color32::from_gray(140), "end");
            }
        });

        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 22.0),
            Sense::click_and_drag(),
        );

        let time = self.sim.as_ref().map_or(0.0, |s| s.time);
        let duration = self.duration;
        let progress = if duration > 0.0 {
            (time / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(4), TRACK);

        if progress > 0.0 {
            let filled = Rect::from_min_max(
                rect.min,
                egui::pos2(rect.left() + rect.width() * progress, rect.bottom()),
            );
            painter.rect_filled(filled, CornerRadius::same(4), TRACK_FILL);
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
                    Stroke::new(1.0, TICK_MARK),
                );
                marker += self.tick_secs;
            }
        }

        let x = rect.left() + rect.width() * progress;
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(2.0, PLAYHEAD),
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
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, CornerRadius::same(0), BG);

        let (Some(sim), Some(texture)) = (self.sim.as_ref(), self.texture.as_ref()) else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "drop a video here\nor paste a path above",
                FontId::proportional(18.0),
                Color32::from_gray(110),
            );
            return;
        };

        let image_aspect = sim.w as f32 / sim.h as f32;
        let available = rect.size();
        let size = if available.x / available.y > image_aspect {
            egui::vec2(available.y * image_aspect, available.y)
        } else {
            egui::vec2(available.x, available.x / image_aspect)
        };

        let image_rect = Rect::from_center_size(rect.center(), size);
        ui.painter().image(
            texture.id(),
            image_rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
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
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut action = None;

        self.handle_input(&ctx);
        self.advance(&ctx);

        egui::Panel::top("top")
            .resizable(false)
            .show(ui, |ui| self.top_bar(ui, &mut action));

        egui::Panel::right("inspector")
            .default_size(310.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui, &mut action));
            });

        egui::Panel::bottom("transport")
            .resizable(false)
            .show(ui, |ui| self.transport(ui, &mut action));

        egui::CentralPanel::no_frame().show(ui, |ui| self.preview(ui));

        self.apply_settings();
        let acted = action.is_some();
        self.apply_action(action);

        if self.playing || acted {
            ctx.request_repaint();
        }
    }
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
