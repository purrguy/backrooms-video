//! The forgetting model.
//!
//! The picture on screen is not the video frame. It is a `feedback` buffer
//! that gets nudged toward each live frame, then deliberately damaged every
//! tick. Because damage is applied to the already-damaged buffer, errors
//! compound: the image slowly becomes a reconstruction, not a copy.

pub const TILE_COLS: usize = 16;
pub const TILE_ROWS: usize = 9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Decay,
    Faces,
    Objects,
    Chaos,
}

/// Ordered dithering pattern, used when the palette collapses.
const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

pub struct Sim {
    pub w: usize,
    pub h: usize,

    /// Video position in seconds. Advanced by the UI, not by the decoder.
    pub time: f64,

    /// How often the memory is damaged.
    pub tick_secs: f64,
    /// Global strength of a decay tick, 0..1.
    pub decay: f32,
    /// How strongly each new frame overwrites the memory, 0..1.
    pub memory: f32,
    /// How much blur a tick introduces, 0..1.
    pub blur: f32,
    /// Palette size before decay (>= 2).
    pub colors: f32,
    /// How far pixels are displaced by a tick, 0..1.
    pub warp: f32,
    /// How aggressively text-like regions are smudged, 0..1.
    pub text: f32,
    /// How aggressively face/object-like regions are found and doubled, 0..1.
    pub regions: f32,
    /// Number of text-like tiles the last tick thought it saw.
    pub text_tiles: usize,
    pub face_tiles: usize,
    pub object_tiles: usize,
    pub mode: Mode,
    pub tick_count: u64,

    feedback: Vec<u8>,
    frame: Vec<u8>,
    warped: Vec<u8>,
    blur_tmp: Vec<u8>,
    blurred: Vec<u8>,

    has_frame: bool,
    new_frame: bool,
    anchor: bool,
    dirty: bool,
    damage_clock: u8,

    next_tick: f64,
    seed: u64,
    rng: u64,
    ages: [f32; TILE_COLS * TILE_ROWS],
}

impl Sim {
    pub fn new(w: usize, h: usize, seed: u64) -> Self {
        assert!(w >= 2 && h >= 2, "video must be at least 2x2");

        let len = w * h * 4;
        let mut feedback = vec![0u8; len];
        fill_dark(&mut feedback);

        Self {
            w,
            h,
            time: 0.0,
            tick_secs: 3.0,
            decay: 0.45,
            memory: 0.06,
            blur: 0.6,
            colors: 10.0,
            warp: 0.7,
            text: 0.6,
            regions: 0.7,
            text_tiles: 0,
            face_tiles: 0,
            object_tiles: 0,
            mode: Mode::Decay,
            tick_count: 0,
            feedback,
            frame: vec![0u8; len],
            warped: vec![0u8; len],
            blur_tmp: vec![0u8; len],
            blurred: vec![0u8; len],
            has_frame: false,
            new_frame: false,
            anchor: true,
            dirty: true,
            damage_clock: 0,
            next_tick: 3.0,
            seed: seed | 1,
            rng: seed | 1,
            ages: [0.0; TILE_COLS * TILE_ROWS],
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.feedback
    }

    /// A rough 0–100 readout of how much of the picture is still "remembered".
    pub fn memory_percent(&self) -> f32 {
        let average_age = self.ages.iter().sum::<f32>() / self.ages.len().max(1) as f32;
        (100.0 * (1.0 - average_age * 0.85)).clamp(0.0, 100.0)
    }

    /// Feed one decoded RGBA frame from the video.
    pub fn set_frame(&mut self, frame: &[u8]) {
        if frame.len() != self.frame.len() {
            return;
        }
        self.frame.copy_from_slice(frame);
        self.has_frame = true;
        self.new_frame = true;

        if self.anchor {
            // First frame after a seek: re-ground the memory completely.
            self.feedback.copy_from_slice(frame);
            self.anchor = false;
            self.dirty = true;
        }
    }

    /// Move to a new video position and forget everything after it.
    pub fn reset(&mut self, time: f64) {
        fill_dark(&mut self.feedback);
        self.time = time;
        self.has_frame = false;
        self.new_frame = false;
        self.anchor = true;
        self.dirty = true;
        self.damage_clock = 0;
        self.text_tiles = 0;
        self.face_tiles = 0;
        self.object_tiles = 0;
        self.tick_count = 0;
        self.ages = [0.0; TILE_COLS * TILE_ROWS];
        self.rng = (self.seed ^ time.to_bits()) | 1;
        self.next_tick = next_tick_after(time, self.tick_secs);
    }

    /// Drop the accumulated decay but keep playing from the current frame.
    pub fn restart_memory(&mut self) {
        if self.has_frame {
            self.feedback.copy_from_slice(&self.frame);
        } else {
            fill_dark(&mut self.feedback);
            self.anchor = true;
        }
        self.ages = [0.0; TILE_COLS * TILE_ROWS];
        self.rng = self.seed;
        self.next_tick = next_tick_after(self.time, self.tick_secs);
        self.damage_clock = 0;
        self.text_tiles = 0;
        self.face_tiles = 0;
        self.object_tiles = 0;
        self.tick_count = 0;
        self.dirty = true;
    }

    /// Re-align tick boundaries after the interval slider changes.
    pub fn realign_ticks(&mut self) {
        self.next_tick = next_tick_after(self.time, self.tick_secs);
    }

    /// Advance the clock by `dt` seconds and apply any ticks that are due.
    pub fn advance(&mut self, dt: f64) {
        if !self.has_frame {
            return;
        }

        self.time += dt.max(0.0);

        let mut ticks = 0;
        while self.time >= self.next_tick && ticks < 8 {
            self.decay_tick();
            self.next_tick += self.tick_secs.max(0.05);
            ticks += 1;
        }

        if self.new_frame {
            self.blend();
            // Re-damaging every other frame is enough to keep the corruption
            // from washing out, and keeps the CPU cost under a 30 fps budget.
            self.damage_clock ^= 1;
            if self.damage_clock == 0 {
                self.light_damage();
            }
            self.new_frame = false;
            self.dirty = true;
        }
    }

    pub fn take_dirty(&mut self) -> bool {
        let dirty = self.dirty;
        self.dirty = false;
        dirty
    }

    fn rand_f32(&mut self) -> f32 {
        // xorshift64: tiny, deterministic, good enough for texture noise.
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Pull the memory slightly toward the newest video frame.
    fn blend(&mut self) {
        let rate = (self.memory.clamp(0.0, 1.0) * 256.0) as u32;
        if rate == 0 {
            return;
        }
        let inv = 256 - rate;

        for (memory, live) in self
            .feedback
            .chunks_exact_mut(4)
            .zip(self.frame.chunks_exact(4))
        {
            for c in 0..3 {
                memory[c] = ((memory[c] as u32 * inv + live[c] as u32 * rate) >> 8) as u8;
            }
            memory[3] = 255;
        }
    }

    /// A cheap version of the decay, applied to every new frame.
    ///
    /// Without this, the live video would quickly wash the damage out between
    /// ticks. Re-damaging each new frame is what makes the forgetting stick.
    fn light_damage(&mut self) {
        if self.ages.iter().all(|age| *age == 0.0) {
            return;
        }

        let w = self.w;
        let h = self.h;

        warp_pass(
            &self.feedback,
            &mut self.warped,
            w,
            h,
            &self.ages,
            self.seed,
            self.decay * 0.08,
            self.warp,
        );
        quantize_pass(
            &self.warped,
            &self.warped,
            &mut self.feedback,
            w,
            h,
            &self.ages,
            self.seed,
            self.decay * 0.35,
            self.colors,
        );
    }

    /// One act of forgetting: age tiles, warp, blur, collapse the palette.
    fn decay_tick(&mut self) {
        for i in 0..self.ages.len() {
            let roll = self.rand_f32();
            let bump = self.decay * (0.08 + 0.5 * self.rand_f32());
            // A few tiles snap back: the memory re-grounds itself, badly.
            let snap_back = self.rand_f32() < 0.015;

            let age = &mut self.ages[i];
            if roll < 0.6 {
                *age = (*age + bump).min(1.0);
            }
            if snap_back {
                *age = 0.0;
            }
        }

        let radius = 1 + (self.blur * 2.0) as usize;
        let seed = self.seed;
        let decay = self.decay;
        let warp = self.warp;
        let colors = self.colors;
        let w = self.w;
        let h = self.h;

        let Sim {
            feedback,
            warped,
            blur_tmp,
            blurred,
            ages,
            ..
        } = self;

        warp_pass(feedback, warped, w, h, ages, seed, decay, warp);
        blur_h(warped, blur_tmp, w, h, radius);
        blur_v(blur_tmp, blurred, w, h, radius);
        quantize_pass(warped, blurred, feedback, w, h, ages, seed, decay, colors);

        self.smudge_text();

        match self.mode {
            Mode::Decay => {}
            Mode::Faces => self.distort_faces(),
            Mode::Objects => self.duplicate_objects(),
            Mode::Chaos => {
                self.distort_faces();
                self.duplicate_objects();
            }
        }

        self.tick_count += 1;
        self.dirty = true;
    }

    /// Heuristic "text recognition": high local edge density + contrast.
    /// No model, no OCR — just enough to find glyph-like clutter and smear it.
    fn smudge_text(&mut self) {
        self.text_tiles = 0;
        if self.text <= 0.001 || !self.has_frame {
            return;
        }

        let w = self.w;
        let h = self.h;
        let block = 48;
        let cols = w.div_ceil(block);
        let rows = h.div_ceil(block);
        let mut candidates: Vec<(usize, usize, f32)> = Vec::new();

        for by in 0..rows {
            for bx in 0..cols {
                let x0 = bx * block;
                let y0 = by * block;
                let x1 = (x0 + block).min(w);
                let y1 = (y0 + block).min(h);
                if x1 < x0 + 8 || y1 < y0 + 8 {
                    continue;
                }
                let score = text_score(&self.frame, w, x0, y0, x1, y1);
                if score > 0.16 {
                    candidates.push((bx, by, score));
                }
            }
        }

        self.text_tiles = candidates.len();
        if candidates.is_empty() {
            return;
        }

        candidates.sort_by(|a, b| b.2.total_cmp(&a.2));
        let limit = ((candidates.len() as f32) * 0.6).ceil() as usize;

        for (bx, by, score) in candidates.into_iter().take(limit) {
            let chance = self.text * (0.25 + score.min(1.0) * 0.75);
            if self.rand_f32() > chance {
                continue;
            }
            self.smudge_tile(bx * block, by * block, block, score);
        }
    }

    fn smudge_tile(&mut self, x0: usize, y0: usize, block: usize, score: f32) {
        let w = self.w;
        let h = self.h;
        let x1 = (x0 + block).min(w);
        let y1 = (y0 + block).min(h);
        let tw = x1 - x0;
        let th = y1 - y0;
        if tw < 12 || th < 12 {
            return;
        }

        let pw = ((tw as f32) * (0.45 + 0.35 * self.rand_f32())) as usize;
        let ph = ((th as f32) * (0.35 + 0.35 * self.rand_f32())) as usize;
        let pw = pw.clamp(8, tw);
        let ph = ph.clamp(8, th);
        if tw == pw || th == ph {
            return;
        }

        let sx = x0 + (self.rand_f32() * (tw - pw) as f32) as usize;
        let sy = y0 + (self.rand_f32() * (th - ph) as f32) as usize;

        let mut dx = ((self.rand_f32() * 2.0 - 1.0) * tw as f32 * 0.55) as isize;
        if dx.abs() < 3 {
            dx = if self.rand_f32() < 0.5 { -4 } else { 4 };
        }
        let dy = ((self.rand_f32() * 2.0 - 1.0) * th as f32 * 0.12) as isize;

        let feather = ((pw.min(ph) as f32) * 0.22).clamp(2.0, 7.0);
        let strength = 0.55 + 0.4 * score.min(1.0);

        let Sim {
            feedback, blurred, ..
        } = self;

        for (ghost, alpha_scale) in [(0isize, 1.0f32), (dx / 2, 0.35)] {
            let tx = (sx as isize + dx + ghost).clamp(0, w as isize - pw as isize) as usize;
            let ty = (sy as isize + dy).clamp(0, h as isize - ph as isize) as usize;

            for v in 0..ph {
                for u in 0..pw {
                    let edge = u.min(pw - 1 - u).min(v).min(ph - 1 - v) as f32;
                    let t = (edge / feather).min(1.0);
                    let mask = t * t * (3.0 - 2.0 * t);
                    let blend = (mask * strength * alpha_scale).clamp(0.0, 1.0);
                    if blend <= 0.01 {
                        continue;
                    }

                    let si = ((sy + v) * w + (sx + u)) * 4;
                    let di = ((ty + v) * w + (tx + u)) * 4;

                    for c in 0..3 {
                        feedback[di + c] = (feedback[di + c] as f32 * (1.0 - blend)
                            + blurred[si + c] as f32 * blend)
                            as u8;
                    }
                    feedback[di + 3] = 255;
                }
            }
        }
    }

    /// Look for vertically symmetric, detailed patches. Faces are the most
    /// common thing that fits, but a symmetric window or bottle will do.
    fn distort_faces(&mut self) {
        self.face_tiles = 0;
        if self.regions <= 0.001 || !self.has_frame {
            return;
        }

        let w = self.w;
        let h = self.h;
        let block = 96;
        let cols = w.div_ceil(block);
        let rows = h.div_ceil(block);
        let mut faces: Vec<(usize, usize, usize, usize, f32)> = Vec::new();

        for by in 0..rows {
            for bx in 0..cols {
                let x0 = bx * block;
                let y0 = by * block;
                let x1 = (x0 + block).min(w);
                let y1 = (y0 + block).min(h);
                if x1 - x0 < 64 || y1 - y0 < 64 {
                    continue;
                }

                let score = face_score(&self.frame, w, x0, y0, x1, y1);
                if score > 0.10 {
                    faces.push((x0, y0, x1, y1, score));
                }
            }
        }

        self.face_tiles = faces.len();
        faces.sort_by(|a, b| b.4.total_cmp(&a.4));

        for (x0, y0, x1, y1, score) in faces.into_iter().take(3) {
            let chance = self.regions * (0.3 + score.min(1.0) * 0.7);
            if self.rand_f32() > chance {
                continue;
            }
            self.distort_face(x0, y0, x1, y1, score);
        }
    }

    fn distort_face(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, score: f32) {
        let w = self.w;
        let h = self.h;
        let fw = x1 - x0;
        let fh = y1 - y0;

        let eye_y = y0 + fh * 24 / 100;
        let eye_h = (fh * 20 / 100).max(6).min(h.saturating_sub(eye_y));
        let eye_w = (fw * 22 / 100).max(6);
        let left_eye = x0 + fw * 16 / 100;
        let right_eye = x0 + fw * 62 / 100;

        let mouth_y = y0 + fh * 62 / 100;
        let mouth_h = (fh * 18 / 100).max(6).min(h.saturating_sub(mouth_y));
        let mouth_w = (fw * 32 / 100).max(8);
        let mouth_x = x0 + fw * 34 / 100;

        let mirror_eyes = self.rand_f32() < 0.5;
        let ghost = self.rand_f32() < 0.4;
        let ghost_side = if self.rand_f32() < 0.5 { -1isize } else { 1 };
        let mouth_side = if self.rand_f32() < 0.5 { -1isize } else { 1 };
        let strength = 0.3 + 0.4 * score.min(1.0);
        let feather = ((fw.min(fh) as f32) * 0.035).clamp(3.0, 7.0);

        let Sim {
            feedback, blurred, ..
        } = self;

        // Double the eyes: copy each eye patch to the other side, mirrored.
        blit(
            blurred,
            feedback,
            w,
            h,
            left_eye,
            eye_y,
            eye_w,
            eye_h,
            right_eye as isize,
            eye_y as isize - 2,
            eye_w,
            eye_h,
            !mirror_eyes,
            strength,
            feather,
        );
        blit(
            blurred,
            feedback,
            w,
            h,
            right_eye,
            eye_y,
            eye_w,
            eye_h,
            left_eye as isize,
            eye_y as isize + 2,
            eye_w,
            eye_h,
            mirror_eyes,
            strength * 0.9,
            feather,
        );

        // Double the mouth, dropped lower and slightly sideways.
        let mouth_dx = mouth_x as isize + mouth_side * (fw / 10) as isize;
        blit(
            blurred,
            feedback,
            w,
            h,
            mouth_x,
            mouth_y,
            mouth_w,
            mouth_h,
            mouth_dx,
            (mouth_y + fh * 14 / 100) as isize,
            mouth_w,
            mouth_h,
            false,
            strength * 0.8,
            feather,
        );

        // Squash/stretch the whole face.
        let dw = ((fw as f32) * 0.9) as usize;
        let dh = ((fh as f32) * 1.06) as usize;
        let dx = x0 as isize + ((fw - dw) / 2) as isize;
        let dy = y0 as isize - (fh / 20) as isize;
        blit(
            blurred,
            feedback,
            w,
            h,
            x0,
            y0,
            fw,
            fh,
            dx,
            dy,
            dw,
            dh,
            false,
            0.32,
            feather * 1.4,
        );

        // A half-there copy of the face, offset sideways.
        if ghost {
            let gw = (fw / 2).max(8);
            let gx = x0 as isize + ghost_side * (fw as isize / 2);
            blit(
                blurred,
                feedback,
                w,
                h,
                x0,
                y0,
                gw,
                fh,
                gx,
                y0 as isize,
                gw,
                fh,
                true,
                0.18,
                feather,
            );
        }
    }

    /// Find two patches with the same colours in the same arrangement, then
    /// copy one over the other (or double it next to itself).
    fn duplicate_objects(&mut self) {
        self.object_tiles = 0;
        if self.regions <= 0.001 || !self.has_frame {
            return;
        }

        let w = self.w;
        let h = self.h;
        let cell = 32;
        let cols = w / cell;
        let rows = h / cell;
        let mut cells: Vec<(usize, usize, [f32; 27], f32)> = Vec::new();

        for cy in 0..rows {
            for cx in 0..cols {
                let x0 = cx * cell;
                let y0 = cy * cell;
                let x1 = x0 + cell;
                let y1 = y0 + cell;

                let mut sig = [0.0f32; 27];
                for gy in 0..3 {
                    for gx in 0..3 {
                        let sx0 = x0 + cell * gx / 3;
                        let sx1 = x0 + cell * (gx + 1) / 3;
                        let sy0 = y0 + cell * gy / 3;
                        let sy1 = y0 + cell * (gy + 1) / 3;
                        let color = average_color(&self.frame, w, sx0, sy0, sx1, sy1);
                        let k = (gy * 3 + gx) * 3;
                        sig[k..k + 3].copy_from_slice(&color);
                    }
                }

                let detail = detail_score(&self.frame, w, x0, y0, x1, y1)
                    .max(text_score(&self.frame, w, x0, y0, x1, y1) * 0.7);
                if detail > 0.12 {
                    cells.push((x0, y0, sig, detail));
                }
            }
        }

        if cells.len() < 2 {
            return;
        }

        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for i in 0..cells.len() {
            for j in (i + 1)..cells.len() {
                let (xi, yi, sig_i, detail_i) = &cells[i];
                let (xj, yj, sig_j, detail_j) = &cells[j];

                let dx = *xi as isize - *xj as isize;
                let dy = *yi as isize - *yj as isize;
                let dist2 = dx * dx + dy * dy;
                if dist2 < 48 * 48 || dist2 > 320 * 320 {
                    continue;
                }

                let mut diff = 0.0f32;
                for k in 0..27 {
                    diff += (sig_i[k] - sig_j[k]).abs();
                }
                let distance = diff / 27.0;

                if distance < 0.055 {
                    let score = (0.055 - distance) / 0.055 * ((detail_i + detail_j) * 0.5).min(1.0);
                    pairs.push((score, i, j));
                }
            }
        }

        self.object_tiles = pairs.len();
        if pairs.is_empty() {
            return;
        }

        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));

        for (score, i, j) in pairs.into_iter().take(4) {
            if self.rand_f32() > self.regions * (0.4 + score.min(1.0) * 0.6) {
                continue;
            }

            let (x, y, _, _) = cells[i];
            let (mx, my, _, _) = cells[j];
            let sw = 64.min(w);
            let sh = 64.min(h);
            let sx = (x + cell / 2).saturating_sub(sw / 2).min(w - sw);
            let sy = (y + cell / 2).saturating_sub(sh / 2).min(h - sh);

            let use_match = self.rand_f32() < 0.55;
            let mirror = self.rand_f32() < 0.5;
            let jitter_x = ((self.rand_f32() * 2.0 - 1.0) * 10.0) as isize;
            let jitter_y = ((self.rand_f32() * 2.0 - 1.0) * 10.0) as isize;

            let dx = if use_match {
                (mx + cell / 2) as isize - (sw / 2) as isize + jitter_x
            } else {
                sx as isize + sw as isize + 16 + jitter_x
            };
            let dy = if use_match {
                (my + cell / 2) as isize - (sh / 2) as isize + jitter_y
            } else {
                sy as isize + jitter_y
            };

            let alpha = if use_match { 0.45 } else { 0.32 };
            blit(
                &self.blurred,
                &mut self.feedback,
                w,
                h,
                sx,
                sy,
                sw,
                sh,
                dx,
                dy,
                sw,
                sh,
                mirror,
                alpha,
                6.0,
            );
        }
    }
}

fn next_tick_after(time: f64, secs: f64) -> f64 {
    let secs = secs.max(0.05);
    ((time.max(0.0) / secs).floor() + 1.0) * secs
}

fn fill_dark(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&[12, 12, 16, 255]);
    }
}

fn tile_age(ages: &[f32], w: usize, h: usize, x: usize, y: usize) -> f32 {
    let tx = (x * TILE_COLS / w).min(TILE_COLS - 1);
    let ty = (y * TILE_ROWS / h).min(TILE_ROWS - 1);
    ages[ty * TILE_COLS + tx]
}

fn text_score(frame: &[u8], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> f32 {
    let mut min = 255i32;
    let mut max = 0i32;
    let mut edges = 0u32;
    let mut samples = 0u32;
    let step = 2;

    let mut y = y0;
    while y + step < y1 {
        let mut x = x0;
        while x + step < x1 {
            let l = luma_at(frame, w, x, y);
            min = min.min(l);
            max = max.max(l);

            let lx = luma_at(frame, w, x + step, y);
            let ly = luma_at(frame, w, x, y + step);
            if (l - lx).abs() > 18 || (l - ly).abs() > 18 {
                edges += 1;
            }
            samples += 1;
            x += step;
        }
        y += step;
    }

    if samples == 0 {
        return 0.0;
    }

    let edge_ratio = edges as f32 / samples as f32;
    let contrast = (max - min) as f32 / 255.0;

    // Glyphs have a lot of edges packed into a small area and strong contrast.
    // Flat walls and broad gradients score near zero.
    ((edge_ratio - 0.05) / 0.20).clamp(0.0, 1.0) * ((contrast - 0.10) / 0.55).clamp(0.0, 1.0)
}

fn luma_at(buf: &[u8], w: usize, x: usize, y: usize) -> i32 {
    let i = (y * w + x) * 4;
    (buf[i] as i32 * 77 + buf[i + 1] as i32 * 150 + buf[i + 2] as i32 * 29) >> 8
}

fn average_color(frame: &[u8], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> [f32; 3] {
    let mut sum = [0u32; 3];
    let mut count = 0u32;
    let step = 4;

    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let i = (y * w + x) * 4;
            sum[0] += frame[i] as u32;
            sum[1] += frame[i + 1] as u32;
            sum[2] += frame[i + 2] as u32;
            count += 1;
            x += step;
        }
        y += step;
    }

    if count == 0 {
        return [0.5, 0.5, 0.5];
    }

    let scale = 1.0 / (count as f32 * 255.0);
    [
        sum[0] as f32 * scale,
        sum[1] as f32 * scale,
        sum[2] as f32 * scale,
    ]
}

fn detail_score(frame: &[u8], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> f32 {
    let mut sum = 0.0f32;
    let mut sum_sq = 0.0f32;
    let mut count = 0.0f32;
    let step = 2;

    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let luma = luma_at(frame, w, x, y) as f32 / 255.0;
            sum += luma;
            sum_sq += luma * luma;
            count += 1.0;
            x += step;
        }
        y += step;
    }

    if count == 0.0 {
        return 0.0;
    }

    let mean = sum / count;
    let variance = (sum_sq / count - mean * mean).max(0.0);
    (variance.sqrt() * 5.0).clamp(0.0, 1.0)
}

fn face_score(frame: &[u8], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> f32 {
    let mut signature = [[0f32; 3]; 16];

    for gy in 0..4 {
        for gx in 0..4 {
            let sx0 = x0 + (x1 - x0) * gx / 4;
            let sx1 = x0 + (x1 - x0) * (gx + 1) / 4;
            let sy0 = y0 + (y1 - y0) * gy / 4;
            let sy1 = y0 + (y1 - y0) * (gy + 1) / 4;
            signature[gy * 4 + gx] = average_color(frame, w, sx0, sy0, sx1, sy1);
        }
    }

    let mut diff = 0.0f32;
    let mut count = 0.0f32;
    for gy in 0..4 {
        for gx in 0..2 {
            let a = signature[gy * 4 + gx];
            let b = signature[gy * 4 + (3 - gx)];
            for c in 0..3 {
                diff += (a[c] - b[c]).abs();
                count += 1.0;
            }
        }
    }

    let symmetry = (1.0 - diff / count).clamp(0.0, 1.0);
    let detail =
        text_score(frame, w, x0, y0, x1, y1).max(detail_score(frame, w, x0, y0, x1, y1) * 0.8);
    let symmetry_score = ((symmetry - 0.58) / 0.35).clamp(0.0, 1.0);

    symmetry_score * (detail * 3.0).clamp(0.0, 1.0)
}

/// Copy a transformed, feathered patch from `src` into `dst`.
#[allow(clippy::too_many_arguments)]
fn blit(
    src: &[u8],
    dst: &mut [u8],
    w: usize,
    h: usize,
    sx: usize,
    sy: usize,
    sw: usize,
    sh: usize,
    dx: isize,
    dy: isize,
    dw: usize,
    dh: usize,
    mirror: bool,
    alpha: f32,
    feather: f32,
) {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }

    let sw = sw.min(w.saturating_sub(sx));
    let sh = sh.min(h.saturating_sub(sy));
    if sw == 0 || sh == 0 {
        return;
    }

    for v in 0..dh {
        let py = dy + v as isize;
        if py < 0 || py >= h as isize {
            continue;
        }

        for u in 0..dw {
            let px = dx + u as isize;
            if px < 0 || px >= w as isize {
                continue;
            }

            let mut su = (u * sw / dw).min(sw - 1);
            if mirror {
                su = sw - 1 - su;
            }
            let sv = (v * sh / dh).min(sh - 1);

            let si = ((sy + sv) * w + (sx + su)) * 4;
            let di = (py as usize * w + px as usize) * 4;

            let edge = u.min(dw - 1 - u).min(v).min(dh - 1 - v) as f32;
            let mask = if feather > 0.0 {
                let t = (edge / feather).min(1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                1.0
            };

            let blend = (alpha * mask).clamp(0.0, 1.0);
            if blend <= 0.01 {
                continue;
            }

            for c in 0..3 {
                dst[di + c] =
                    (dst[di + c] as f32 * (1.0 - blend) + src[si + c] as f32 * blend) as u8;
            }
            dst[di + 3] = 255;
        }
    }
}

fn hash2(x: u32, y: u32, seed: u64) -> u32 {
    let mut h = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h as u32
}

fn warp_pass(
    src: &[u8],
    dst: &mut [u8],
    w: usize,
    h: usize,
    ages: &[f32],
    seed: u64,
    decay: f32,
    warp: f32,
) {
    let max_x = w as isize - 1;
    let max_y = h as isize - 1;

    for y in 0..h {
        for x in 0..w {
            let age = tile_age(ages, w, h, x, y);
            let strength = (age * decay * warp).clamp(0.0, 1.0);
            let noise = hash2(x as u32, y as u32, seed);

            let dx = (((noise & 0xFF) as f32 / 255.0) - 0.5) * strength * 64.0;
            let dy = ((((noise >> 8) & 0xFF) as f32 / 255.0) - 0.5) * strength * 64.0;

            let sx = (x as isize + dx.round() as isize).clamp(0, max_x) as usize;
            let sy = (y as isize + dy.round() as isize).clamp(0, max_y) as usize;

            // Older tiles also lose colour registration.
            let chroma = (age * decay * 12.0) as isize;
            let rx = (sx as isize + chroma).clamp(0, max_x) as usize;
            let bx = (sx as isize - chroma).clamp(0, max_x) as usize;

            let row = sy * w;
            let di = (y * w + x) * 4;
            let ri = (row + rx) * 4;
            let gi = (row + sx) * 4;
            let bi = (row + bx) * 4;

            dst[di] = src[ri];
            dst[di + 1] = src[gi + 1];
            dst[di + 2] = src[bi + 2];
            dst[di + 3] = 255;
        }
    }
}

fn blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let radius = radius.min(w.saturating_sub(1).max(1));
    let max_x = w as isize - 1;

    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for dx in -(radius as isize)..=(radius as isize) {
                let sx = (x as isize + dx).clamp(0, max_x) as usize;
                let i = (y * w + sx) * 4;
                sum[0] += src[i] as u32;
                sum[1] += src[i + 1] as u32;
                sum[2] += src[i + 2] as u32;
                count += 1;
            }
            let di = (y * w + x) * 4;
            dst[di] = (sum[0] / count) as u8;
            dst[di + 1] = (sum[1] / count) as u8;
            dst[di + 2] = (sum[2] / count) as u8;
            dst[di + 3] = 255;
        }
    }
}

fn blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let radius = radius.min(h.saturating_sub(1).max(1));
    let max_y = h as isize - 1;

    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for dy in -(radius as isize)..=(radius as isize) {
                let sy = (y as isize + dy).clamp(0, max_y) as usize;
                let i = (sy * w + x) * 4;
                sum[0] += src[i] as u32;
                sum[1] += src[i + 1] as u32;
                sum[2] += src[i + 2] as u32;
                count += 1;
            }
            let di = (y * w + x) * 4;
            dst[di] = (sum[0] / count) as u8;
            dst[di + 1] = (sum[1] / count) as u8;
            dst[di + 2] = (sum[2] / count) as u8;
            dst[di + 3] = 255;
        }
    }
}

fn quantize_pass(
    base: &[u8],
    blurred: &[u8],
    dst: &mut [u8],
    w: usize,
    h: usize,
    ages: &[f32],
    seed: u64,
    decay: f32,
    colors: f32,
) {
    for y in 0..h {
        for x in 0..w {
            let age = tile_age(ages, w, h, x, y);
            let mix = (age * decay * 0.9).clamp(0.0, 1.0);

            let levels = (2.0 + (colors.max(2.0) - 2.0) * (1.0 - 0.85 * mix)).clamp(2.0, 64.0);
            let step = 255.0 / (levels - 1.0);
            let dither = (BAYER[(y & 3) * 4 + (x & 3)] as f32 / 16.0 - 0.5) * step;
            let noise = hash2(x as u32, y as u32, seed ^ 0xA5A5_5A5A);

            let i = (y * w + x) * 4;
            for c in 0..3 {
                let base_c = base[i + c] as f32 * (1.0 - mix) + blurred[i + c] as f32 * mix;
                let grain = ((((noise >> (c * 8)) & 0xFF) as f32 / 255.0) - 0.5) * 18.0 * mix;
                let q = ((base_c + dither + grain) / step).round() * step;
                dst[i + c] = q.clamp(0.0, 255.0) as u8;
            }
            dst[i + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                out[i] = (x * 255 / w.max(1)) as u8;
                out[i + 1] = (y * 255 / h.max(1)) as u8;
                out[i + 2] = ((x + y) * 127 / (w + h).max(1)) as u8;
                out[i + 3] = 255;
            }
        }
        out
    }

    #[test]
    fn ticks_change_the_picture() {
        let (w, h) = (96, 54);
        let mut sim = Sim::new(w, h, 7);
        sim.tick_secs = 0.5;
        sim.realign_ticks();
        sim.decay = 1.0;
        sim.memory = 0.0;
        sim.blur = 1.0;
        sim.warp = 1.0;
        sim.colors = 4.0;

        // First frame anchors the memory, second frame gives the tick something to damage.
        sim.set_frame(&gradient(w, h));
        let before = sim.pixels().to_vec();
        sim.advance(0.6);
        sim.set_frame(&gradient(w, h));
        sim.advance(0.6);

        assert_ne!(before, sim.pixels(), "decay must alter the feedback buffer");
        assert!(sim.pixels().chunks_exact(4).all(|px| px[3] == 255));
    }

    #[test]
    fn memory_moves_toward_new_frames() {
        let (w, h) = (32, 18);
        let mut sim = Sim::new(w, h, 3);
        sim.memory = 0.5;
        sim.tick_secs = 100.0;
        sim.realign_ticks();

        let mut black = vec![0u8; w * h * 4];
        for px in black.chunks_exact_mut(4) {
            px[3] = 255;
        }

        sim.set_frame(&black);
        sim.advance(0.01);
        let white = vec![255u8; w * h * 4];
        sim.set_frame(&white);
        sim.advance(0.1);

        let avg = sim
            .pixels()
            .chunks_exact(4)
            .map(|px| px[0] as u32)
            .sum::<u32>()
            / (w * h) as u32;
        assert!(
            (80..=180).contains(&avg),
            "feedback should blend halfway toward white, got {avg}"
        );
    }

    #[test]
    fn text_score_finds_busy_texture_not_flat_walls() {
        let (w, h) = (64, 64);

        let mut flat = vec![120u8; w * h * 4];
        for px in flat.chunks_exact_mut(4) {
            px[3] = 255;
        }

        let mut checker = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let v = if ((x / 4) + (y / 4)) % 2 == 0 {
                    20
                } else {
                    230
                };
                checker[i] = v;
                checker[i + 1] = v;
                checker[i + 2] = v;
                checker[i + 3] = 255;
            }
        }

        let flat_score = text_score(&flat, w, 0, 0, w, h);
        let checker_score = text_score(&checker, w, 0, 0, w, h);

        assert!(flat_score < 0.05, "flat wall scored {flat_score}");
        assert!(checker_score > 0.3, "busy texture scored {checker_score}");
    }

    #[test]
    fn face_score_likes_symmetric_faces() {
        let (w, h) = (96, 96);

        let mut flat = vec![0u8; w * h * 4];
        for px in flat.chunks_exact_mut(4) {
            px.copy_from_slice(&[180, 150, 120, 255]);
        }

        let mut face = flat.clone();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let eye = (24..36).contains(&x) || (60..72).contains(&x);
                let mouth = (40..56).contains(&x) && (66..72).contains(&y);
                if eye && (34..44).contains(&y) {
                    face[i..i + 3].copy_from_slice(&[20, 16, 12]);
                } else if mouth {
                    face[i..i + 3].copy_from_slice(&[90, 28, 24]);
                }
            }
        }

        let flat_score = face_score(&flat, w, 0, 0, w, h);
        let face_like_score = face_score(&face, w, 0, 0, w, h);

        assert!(flat_score < 0.05, "flat patch scored {flat_score}");
        assert!(
            face_like_score > 0.10,
            "symmetric face scored {face_like_score}"
        );
    }

    #[test]
    #[ignore = "perf check; run with --ignored --nocapture"]
    fn perf_at_preview_resolution() {
        let (w, h) = (crate::decode::PREVIEW_WIDTH, 540);
        let mut sim = Sim::new(w, h, 1);
        sim.tick_secs = 3.0;
        sim.realign_ticks();

        let frame = gradient(w, h);
        sim.set_frame(&frame);
        sim.advance(3.1);

        let start = std::time::Instant::now();
        for _ in 0..60 {
            sim.set_frame(&frame);
            sim.advance(1.0 / 30.0);
        }
        println!(
            "{:.2} ms per frame (including ticks)",
            start.elapsed().as_secs_f64() * 1000.0 / 60.0
        );
    }
}
