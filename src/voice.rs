//! Смена голоса: сдвиг высоты (с автотюном), тембр, «робот», фильтры, искажение,
//! шумы и сигналы рации. Все голоса — наборы параметров одной и той же цепочки эффектов.
//! Обработка идёт в моно на частоте 48 кГц, после остальной обработки микрофона.

use crate::config::VoiceCfg;
use crate::dsp::{smooth_coef, Biquad, FS};
use std::f32::consts::TAU;

/// Размер кольца для сдвига высоты (степень двойки).
const BUF: usize = 4096;
/// Длина «зерна» сдвигателя высоты, отсчётов (25 мс).
const GRAIN: f32 = 1200.0;
const COMB_MAX: usize = 2048;
const SPACE_BUF: usize = 8192;

// Общий буфер ранних отражений и хвоста. Разные длины отводов дают более
// рассеянный хвост, а движение короткого отвода добавляет хорус.
struct Space {
    buf: Vec<f32>,
    pos: usize,
    phase: f32,
    damp: f32,
}

impl Space {
    fn new() -> Self {
        Self {
            buf: vec![0.0; SPACE_BUF],
            pos: 0,
            phase: 0.0,
            damp: 0.0,
        }
    }

    fn sample(&mut self, x: f32, amount: f32) -> f32 {
        let p = self.pos;
        let tap = |n: usize| self.buf[(p + SPACE_BUF - n) & (SPACE_BUF - 1)];
        let delay = 830.0 + 62.0 * self.phase.sin();
        let n = delay as usize;
        let chorus = tap(n) + (tap(n + 1) - tap(n)) * (delay - n as f32);
        let tail = 0.34 * tap(2351) - 0.29 * tap(3989) + 0.37 * tap(6173);
        self.damp += 0.21 * (tail - self.damp);
        self.buf[p] = x + 0.69 * self.damp;
        self.pos = (p + 1) & (SPACE_BUF - 1);
        self.phase += TAU * 0.65 / FS;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
        x * (1.0 - 0.35 * amount) + amount * (0.37 * chorus + tail)
    }
}

fn amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

// ───────────────────────────── Автотюн ─────────────────────────────

const YIN_BUF: usize = 1024;
const YIN_W: usize = 480;
const TAU_MIN: usize = 10;
const TAU_MAX: usize = 240;
const FS_D: f32 = 12_000.0; // частота после децимации в 4 раза
const HOP: usize = 64; // шаг анализа, отсчётов при 12 кГц (≈5 мс)
const DECIMATOR_ALPHA: f32 = 0.42;
const MISSES_BEFORE_RELEASE: u8 = 8;

struct Autotune {
    dec: [f32; YIN_BUF],
    pos: usize,
    decimator: [f32; 3],
    acc: f32,
    acc_n: u32,
    hop_cnt: usize,
    missed_hops: u8,
    /// Целевое отношение частот (1.0 — не трогать)
    target: f32,
    /// Текущее сглаженное отношение
    ratio: f32,
}

impl Autotune {
    fn new() -> Self {
        Self {
            dec: [0.0; YIN_BUF],
            pos: 0,
            decimator: [0.0; 3],
            acc: 0.0,
            acc_n: 0,
            hop_cnt: 0,
            missed_hops: 0,
            target: 1.0,
            ratio: 1.0,
        }
    }

    /// Принять отсчёт; раз в шаг анализа обновляет целевое отношение частот.
    fn push(&mut self, x: f32, key: u8, scale: u8) {
        let mut filtered = x;
        for state in &mut self.decimator {
            *state += DECIMATOR_ALPHA * (filtered - *state);
            filtered = *state;
        }
        self.acc += filtered;
        self.acc_n += 1;
        if self.acc_n < 4 {
            return;
        }
        self.dec[self.pos] = self.acc * 0.25;
        self.pos = (self.pos + 1) % YIN_BUF;
        self.acc = 0.0;
        self.acc_n = 0;
        self.hop_cnt += 1;
        if self.hop_cnt < HOP {
            return;
        }
        self.hop_cnt = 0;
        self.target = match self.detect() {
            Some(f0) if (50.0..=1_100.0).contains(&f0) => {
                self.missed_hops = 0;
                let midi = 69.0 + 12.0 * (f0 / 440.0).log2();
                let note = nearest_note(midi, key, scale);
                let target_hz = 440.0 * ((note - 69.0) / 12.0).exp2();
                (target_hz / f0).clamp(0.7, 1.4)
            }
            _ => {
                self.missed_hops = self.missed_hops.saturating_add(1);
                if self.missed_hops >= MISSES_BEFORE_RELEASE {
                    1.0
                } else {
                    self.target
                }
            }
        };
    }

    /// Определение основного тона (упрощённый метод YIN) по последним ~35 мс. None — нет голоса.
    fn detect(&self) -> Option<f32> {
        const N: usize = YIN_W + TAU_MAX + 1;
        let mut x = [0f32; N];
        for i in 0..N {
            x[i] = self.dec[(self.pos + YIN_BUF - N + i) % YIN_BUF];
        }
        let mut energy = 0.0f32;
        for v in &x[..YIN_W] {
            energy += v * v;
        }
        if (energy / YIN_W as f32).sqrt() < 0.003 {
            return None;
        }
        let mut d = [0f32; TAU_MAX + 1];
        for tau in 1..=TAU_MAX {
            let mut sum = 0.0f32;
            for j in 0..YIN_W {
                let df = x[j] - x[j + tau];
                sum += df * df;
            }
            d[tau] = sum;
        }
        let mut cm = [1f32; TAU_MAX + 1];
        let mut run = 0.0f32;
        for tau in 1..=TAU_MAX {
            run += d[tau];
            cm[tau] = if run > 0.0 {
                d[tau] * tau as f32 / run
            } else {
                1.0
            };
        }
        let mut tau = TAU_MIN;
        let mut found = None;
        while tau < TAU_MAX {
            if cm[tau] < 0.15 {
                while tau + 1 < TAU_MAX && cm[tau + 1] < cm[tau] {
                    tau += 1;
                }
                found = Some(tau);
                break;
            }
            tau += 1;
        }
        let tau = found?;
        let (a, b, c) = (cm[tau - 1], cm[tau], cm[tau + 1]);
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-9 {
            0.5 * (a - c) / denom
        } else {
            0.0
        };
        Some(FS_D / (tau as f32 + shift.clamp(-1.0, 1.0)))
    }
}

/// Ближайшая допустимая нота (в MIDI) для тональности и лада.
fn nearest_note(midi: f32, key: u8, scale: u8) -> f32 {
    const MAJOR: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
    const MINOR: [i32; 7] = [0, 2, 3, 5, 7, 8, 10];
    let base = midi.round() as i32;
    let mut best = base;
    let mut best_dist = f32::MAX;
    for k in (base - 6)..=(base + 6) {
        let pc = (k - key as i32).rem_euclid(12);
        let allowed = match scale {
            1 => MAJOR.contains(&pc),
            2 => MINOR.contains(&pc),
            _ => true,
        };
        if allowed {
            let dist = (k as f32 - midi).abs();
            if dist < best_dist {
                best_dist = dist;
                best = k;
            }
        }
    }
    best as f32
}

// ───────────────────────────── Цепочка эффектов ─────────────────────────────

pub struct VoiceFx {
    p: VoiceCfg,
    space: Space,
    space_mix: f32,
    glitch: f32,
    glitch_left: u32,
    glitch_gain: f32,
    drive: (f32, f32),
    crush_levels: f32,
    noise_gain: f32,
    out_gain: f32,
    // сдвиг высоты
    buf: Vec<f32>,
    w: usize,
    phase: f32,
    base_ratio: f32,
    ratio_cur: f32,
    at: Autotune,
    at_coef: f32,
    // тембр и фильтры
    tone: [Biquad; 3],
    hp: Biquad,
    lp: Biquad,
    // генераторы
    rm_ph: f32,
    vib_ph: f32,
    trem_ph: f32,
    // гребёнка
    comb: Vec<f32>,
    cw: usize,
    // «битовая» грубость
    crush_hold: f32,
    crush_cnt: f32,
    // шум
    rng: u32,
    // речь и сигналы рации
    env: f32,
    env_rel: f32,
    speaking: bool,
    quiet_left: i32,
    beep_ph: f32,
    beep_hz: f32,
    beep_left: i32,
}

impl VoiceFx {
    pub fn new() -> Self {
        let mut fx = Self {
            p: VoiceCfg::default(),
            space: Space::new(),
            space_mix: 0.0,
            glitch: 0.0,
            glitch_left: 0,
            glitch_gain: 1.0,
            drive: (0.0, 1.0),
            crush_levels: 0.0,
            noise_gain: 0.0,
            out_gain: 1.0,
            buf: vec![0.0; BUF],
            w: 0,
            phase: 0.0,
            base_ratio: 1.0,
            ratio_cur: 1.0,
            at: Autotune::new(),
            at_coef: smooth_coef(25.0),
            tone: [Biquad::identity(); 3],
            hp: Biquad::identity(),
            lp: Biquad::identity(),
            rm_ph: 0.0,
            vib_ph: 0.0,
            trem_ph: 0.0,
            comb: vec![0.0; COMB_MAX],
            cw: 0,
            crush_hold: 0.0,
            crush_cnt: 0.0,
            rng: 0x1234_5678,
            env: 0.0,
            env_rel: smooth_coef(80.0),
            speaking: false,
            quiet_left: 0,
            beep_ph: 0.0,
            beep_hz: 1000.0,
            beep_left: 0,
        };
        let p = fx.p.clone();
        fx.update(&p);
        fx
    }

    /// Сбросить историю при включении голоса после выключения.
    pub fn clear_history(&mut self) {
        self.buf.fill(0.0);
        self.comb.fill(0.0);
        self.space.buf.fill(0.0);
        self.space.damp = 0.0;
        self.at = Autotune::new();
        self.ratio_cur = 1.0;
    }

    /// Применить новые параметры голоса (состояние фильтров и задержек сохраняется).
    pub fn update(&mut self, p: &VoiceCfg) {
        if p.id != self.p.id || (!self.p.autotune && p.autotune) {
            self.at = Autotune::new();
            self.ratio_cur = 1.0;
        }
        if p.id != self.p.id || (p.space > 0.0 && self.space_mix == 0.0) {
            self.space.buf.fill(0.0);
            self.space.damp = 0.0;
        }
        if p.id != self.p.id || p.glitch <= 0.0 {
            self.glitch_left = 0;
            self.glitch_gain = 1.0;
        }
        if !p.beeps {
            self.beep_left = 0;
        }
        self.p = p.clone();
        self.space_mix = p.space.clamp(0.0, 1.0);
        self.glitch = p.glitch.clamp(0.0, 1.0);
        self.drive = if p.drive_db > 0.0 {
            let gain = amplitude(p.drive_db);
            (gain, gain.tanh().max(0.2).recip())
        } else {
            (0.0, 1.0)
        };
        self.crush_levels = if p.crush_bits < 15.5 {
            (p.crush_bits.clamp(2.0, 16.0) - 1.0).exp2()
        } else {
            0.0
        };
        self.noise_gain = if p.noise_db > -89.0 {
            amplitude(p.noise_db)
        } else {
            0.0
        };
        self.out_gain = amplitude(p.out_db);
        self.base_ratio = (p.pitch_st / 12.0).exp2();
        self.at_coef = smooth_coef(p.at_speed_ms.max(1.0));
        self.tone[0].set_coeffs(&Biquad::low_shelf(200.0, p.tone_low_db));
        self.tone[1].set_coeffs(&Biquad::peaking(1500.0, 0.9, p.tone_mid_db));
        self.tone[2].set_coeffs(&Biquad::high_shelf(6000.0, p.tone_high_db));
        let q = std::f32::consts::FRAC_1_SQRT_2;
        if p.hp_hz > 0.0 {
            self.hp
                .set_coeffs(&Biquad::highpass(p.hp_hz.clamp(20.0, 8000.0), q));
        }
        if p.lp_hz > 0.0 {
            self.lp
                .set_coeffs(&Biquad::lowpass(p.lp_hz.clamp(300.0, 20000.0), q));
        }
    }

    /// Обработать стерео-буфер (interleaved, 48 кГц): результат в моно, продублированный в оба канала.
    pub fn process(&mut self, buf: &mut [f32]) {
        for fr in buf.chunks_exact_mut(2) {
            let x = (fr[0] + fr[1]) * 0.5;
            let y = self.sample(x);
            fr[0] = y;
            fr[1] = y;
        }
    }

    #[inline]
    fn noise(&mut self) -> f32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let mut pos = self.w as f32 - delay;
        if pos < 0.0 {
            pos += BUF as f32;
        }
        let fl = pos.floor();
        let i0 = fl as usize % BUF;
        let i1 = (i0 + 1) % BUF;
        let frac = pos - fl;
        self.buf[i0] * (1.0 - frac) + self.buf[i1] * frac
    }

    /// Сдвиг высоты двумя «головками» задержки с плавным перекрытием.
    fn shift(&mut self, x: f32, ratio: f32) -> f32 {
        self.buf[self.w] = x;
        self.w = (self.w + 1) % BUF;
        self.phase += (1.0 - ratio) / GRAIN;
        self.phase -= self.phase.floor();
        let p2 = (self.phase + 0.5).fract();
        let d1 = self.phase * GRAIN + 2.0;
        let d2 = p2 * GRAIN + 2.0;
        let g1 = 0.5 - 0.5 * (TAU * self.phase).cos();
        let g2 = 0.5 - 0.5 * (TAU * p2).cos();
        self.read(d1) * g1 + self.read(d2) * g2
    }

    fn sample(&mut self, x: f32) -> f32 {
        let p = &self.p;
        let (autotune, at_key, at_scale, at_strength) =
            (p.autotune, p.at_key, p.at_scale, p.at_strength);
        let (vib_hz, vib_cents) = (p.vibrato_hz, p.vibrato_cents);
        let (robot_hz, robot_mix) = (p.robot_hz, p.robot_mix);
        let (comb_ms, comb_fb) = (p.comb_ms, p.comb_fb);
        let crush_div = p.crush_div;
        let (hp_on, lp_on) = (p.hp_hz > 0.0, p.lp_hz > 0.0);
        let (trem_hz, trem_depth) = (p.trem_hz, p.trem_depth);
        let (noise_speaking, beeps) = (p.noise_speaking, p.beeps);
        let wet = p.wet;

        // ── речь (для шума и сигналов рации) ──
        let a = x.abs();
        self.env = if a > self.env {
            a
        } else {
            self.env + (a - self.env) * self.env_rel
        };
        if self.env > 0.006 {
            self.quiet_left = (0.25 * FS) as i32;
            if !self.speaking {
                self.speaking = true;
                if beeps {
                    self.beep_hz = 1100.0;
                    self.beep_ph = 0.0;
                    self.beep_left = (0.07 * FS) as i32;
                }
            }
        } else if self.speaking && self.env < 0.003 {
            self.quiet_left -= 1;
            if self.quiet_left <= 0 {
                self.speaking = false;
                if beeps {
                    self.beep_hz = 780.0;
                    self.beep_ph = 0.0;
                    self.beep_left = (0.07 * FS) as i32;
                }
            }
        }

        // ── высота: сдвиг, автотюн, вибрато ──
        let mut target = self.base_ratio;
        if autotune {
            self.at.push(x, at_key, at_scale);
            self.at.ratio += (self.at.target - self.at.ratio) * self.at_coef;
            target *= 1.0 + (self.at.ratio - 1.0) * at_strength.clamp(0.0, 1.0);
        }
        if vib_hz > 0.0 && vib_cents > 0.0 {
            self.vib_ph = (self.vib_ph + TAU * vib_hz / FS).rem_euclid(TAU);
            target *= (vib_cents / 1200.0 * self.vib_ph.sin()).exp2();
        }
        self.ratio_cur += (target - self.ratio_cur) * 0.002;
        let mut y = if (self.ratio_cur - 1.0).abs() > 1e-3 {
            self.shift(x, self.ratio_cur)
        } else {
            // без сдвига просто пишем в кольцо, чтобы при включении не было «мусора»
            self.buf[self.w] = x;
            self.w = (self.w + 1) % BUF;
            x
        };

        // ── тембр ──
        for b in self.tone.iter_mut() {
            y = b.process(0, y);
        }

        // ── кольцевая модуляция («робот») ──
        if robot_hz > 0.0 && robot_mix > 0.0 {
            self.rm_ph = (self.rm_ph + TAU * robot_hz / FS).rem_euclid(TAU);
            let m = robot_mix.clamp(0.0, 1.0);
            y *= (1.0 - m) + m * self.rm_ph.sin();
        }

        // ── гребёнка (металлический оттенок) ──
        if comb_ms > 0.0 {
            let dn = ((comb_ms * 0.001 * FS) as usize).clamp(1, COMB_MAX - 1);
            let fb = comb_fb.clamp(0.0, 0.92);
            let delayed = self.comb[(self.cw + COMB_MAX - dn) % COMB_MAX];
            let out = y + fb * delayed;
            self.comb[self.cw] = out;
            self.cw = (self.cw + 1) % COMB_MAX;
            y = out * (1.0 - 0.5 * fb);
        }

        // ── грубость: понижение частоты и разрядности ──
        if crush_div > 1.0 {
            self.crush_cnt -= 1.0;
            if self.crush_cnt <= 0.0 {
                self.crush_hold = y;
                self.crush_cnt += crush_div;
            }
            y = self.crush_hold;
        }
        if self.crush_levels > 0.0 {
            y = (y * self.crush_levels).round() / self.crush_levels;
        }
        if self.glitch > 0.0 {
            if self.glitch_left == 0 && x.abs() > 0.008 && self.noise() > 0.999_87 {
                self.glitch_left = (FS * (0.024 + 0.038 * self.glitch)) as u32;
            }
            let depth = if self.glitch_left > 0 {
                self.glitch_left -= 1;
                self.glitch
            } else {
                0.0
            };
            self.glitch_gain += (1.0 - depth - self.glitch_gain) * 0.025;
            y *= self.glitch_gain;
        }

        // ── фильтры ──
        if hp_on {
            y = self.hp.process(0, y);
        }
        if lp_on {
            y = self.lp.process(0, y);
        }

        // ── искажение ──
        if self.drive.0 > 0.0 {
            y = (y * self.drive.0).tanh() * self.drive.1;
        }

        // ── тремоло ──
        if trem_hz > 0.0 && trem_depth > 0.0 {
            self.trem_ph = (self.trem_ph + TAU * trem_hz / FS).rem_euclid(TAU);
            y *= 1.0 - trem_depth.clamp(0.0, 1.0) * (0.5 + 0.5 * self.trem_ph.sin());
        }

        // ── шум ──
        if self.space_mix > 0.0 {
            y = self.space.sample(y, self.space_mix);
        }
        if self.noise_gain > 0.0 && (!noise_speaking || self.speaking) {
            let n = self.noise();
            y += n * self.noise_gain;
        }

        // ── сигналы рации ──
        if self.beep_left > 0 {
            self.beep_ph = (self.beep_ph + TAU * self.beep_hz / FS).rem_euclid(TAU);
            // короткое нарастание и затухание, чтобы не было щелчков
            let total = 0.07 * FS;
            let elapsed = total - self.beep_left as f32;
            let fade = (elapsed / 200.0)
                .min(self.beep_left as f32 / 200.0)
                .clamp(0.0, 1.0);
            y += self.beep_ph.sin() * 0.18 * fade;
            self.beep_left -= 1;
        }

        // ── смешивание ──
        let w = wet.clamp(0.0, 1.0);
        let out = x * (1.0 - w) + y * w;
        out * self.out_gain
    }
}

#[cfg(test)]
mod autotune_tests {
    use super::*;

    fn feed_tone(autotune: &mut Autotune, frequency: f32, amplitude: f32, seconds: f32) {
        let samples = (FS * seconds) as usize;
        for index in 0..samples {
            let phase = TAU * frequency * index as f32 / FS;
            autotune.push(amplitude * phase.sin(), 9, 0);
        }
    }

    #[test]
    fn detects_singing_range_and_quiet_tones() {
        for frequency in [55.0, 82.41, 220.0, 440.0, 880.0] {
            let mut autotune = Autotune::new();
            feed_tone(&mut autotune, frequency, 0.08, 0.25);
            let detected = autotune.detect().expect("tone should be detected");
            let relative_error = (detected - frequency).abs() / frequency;
            assert!(
                relative_error < 0.025,
                "expected {frequency} Hz, detected {detected} Hz"
            );
        }

        let mut quiet = Autotune::new();
        feed_tone(&mut quiet, 220.0, 0.005, 0.25);
        let detected = quiet.detect().expect("quiet tone should be detected");
        assert!((detected - 220.0).abs() < 5.0, "detected {detected} Hz");
    }

    #[test]
    fn corrects_detuned_a4_toward_chromatic_target() {
        let mut autotune = Autotune::new();
        feed_tone(&mut autotune, 450.0, 0.08, 0.25);
        let expected = 440.0 / 450.0;
        assert!(
            (autotune.target - expected).abs() < 0.015,
            "expected ratio {expected}, got {}",
            autotune.target
        );
    }

    #[test]
    fn keeps_the_fundamental_when_upper_harmonics_are_louder() {
        let mut autotune = Autotune::new();
        for index in 0..(FS * 0.25) as usize {
            let phase = TAU * 130.81 * index as f32 / FS;
            let voice =
                0.015 * phase.sin() + 0.08 * (2.0 * phase).sin() + 0.035 * (3.0 * phase).sin();
            autotune.push(voice, 9, 0);
        }

        let detected = autotune
            .detect()
            .expect("harmonic voice should be detected");
        assert!(
            (detected - 130.81).abs() < 5.0,
            "expected the fundamental, detected {detected} Hz"
        );
    }

    #[test]
    fn holds_pitch_through_brief_gaps_then_returns_to_unity() {
        let mut autotune = Autotune::new();
        feed_tone(&mut autotune, 450.0, 0.08, 0.25);
        let tuned_ratio = autotune.target;
        assert!((tuned_ratio - 1.0).abs() > 0.01);

        feed_tone(&mut autotune, 0.0, 0.0, 0.02);
        assert_eq!(autotune.target, tuned_ratio);

        feed_tone(&mut autotune, 0.0, 0.0, 0.15);
        assert_eq!(autotune.target, 1.0);
    }

    #[test]
    fn rejects_unvoiced_noise() {
        let mut autotune = Autotune::new();
        let mut random = 0x1357_9bdf_u32;
        for _ in 0..(FS * 0.25) as usize {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            let sample = (random as f32 / u32::MAX as f32) * 0.06 - 0.03;
            autotune.push(sample, 9, 0);
        }
        assert!(autotune.detect().is_none());
    }

    #[test]
    fn re_enabling_autotune_discards_stale_pitch() {
        let mut fx = VoiceFx::new();
        let mut preset = VoiceCfg {
            id: "test".into(),
            autotune: true,
            ..Default::default()
        };
        fx.update(&preset);
        fx.at.target = 0.9;
        fx.at.ratio = 0.9;
        fx.ratio_cur = 0.9;

        preset.autotune = false;
        fx.update(&preset);
        preset.autotune = true;
        fx.update(&preset);

        assert_eq!(fx.at.target, 1.0);
        assert_eq!(fx.at.ratio, 1.0);
        assert_eq!(fx.ratio_cur, 1.0);
    }
}
