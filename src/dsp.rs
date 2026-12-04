//! Обработка микрофона на частоте 48 кГц (стерео interleaved):
//! до шумоподавления (усиление, фаза, моно, фильтр низких частот) и после него
//! (эквалайзер, гейт по уровню, компрессор).

use crate::config::MicCfg;
use std::f32::consts::PI;

pub const FS: f32 = 48_000.0;

/// Настройки обработки одного микрофона (копия значений из конфига для аудиопотока).
#[derive(Clone, PartialEq)]
pub struct MicParams {
    pub input_gain_db: f32,
    pub invert_phase: bool,
    pub mono: bool,
    pub hpf_on: bool,
    pub hpf_hz: f32,
    pub hpf_steep: bool,
    pub denoise_on: bool,
    pub denoise_amount: f32,
    pub denoise_strong: bool,
    pub gate_on: bool,
    pub gate_threshold: f32,
    pub gate_hold_ms: f32,
    pub gate_depth_db: f32,
    pub gate_attack_ms: f32,
    pub gate_release_ms: f32,
    pub lgate_on: bool,
    pub lgate_threshold_db: f32,
    pub lgate_hold_ms: f32,
    pub lgate_depth_db: f32,
    pub eq_on: bool,
    pub eq_low_db: f32,
    pub eq_mid_db: f32,
    pub eq_high_db: f32,
    pub comp_on: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_attack_ms: f32,
    pub comp_release_ms: f32,
    pub comp_makeup_db: f32,
}

impl From<&MicCfg> for MicParams {
    fn from(m: &MicCfg) -> Self {
        Self {
            input_gain_db: m.input_gain_db,
            invert_phase: m.invert_phase,
            mono: m.mono,
            hpf_on: m.hpf_on,
            hpf_hz: m.hpf_hz,
            hpf_steep: m.hpf_steep,
            denoise_on: m.denoise_on,
            denoise_amount: m.denoise_amount,
            denoise_strong: m.denoise_strong,
            gate_on: m.gate_on,
            gate_threshold: m.gate_threshold,
            gate_hold_ms: m.gate_hold_ms,
            gate_depth_db: m.gate_depth_db,
            gate_attack_ms: m.gate_attack_ms,
            gate_release_ms: m.gate_release_ms,
            lgate_on: m.lgate_on,
            lgate_threshold_db: m.lgate_threshold_db,
            lgate_hold_ms: m.lgate_hold_ms,
            lgate_depth_db: m.lgate_depth_db,
            eq_on: m.eq_on,
            eq_low_db: m.eq_low_db,
            eq_mid_db: m.eq_mid_db,
            eq_high_db: m.eq_high_db,
            comp_on: m.comp_on,
            comp_threshold_db: m.comp_threshold_db,
            comp_ratio: m.comp_ratio,
            comp_attack_ms: m.comp_attack_ms,
            comp_release_ms: m.comp_release_ms,
            comp_makeup_db: m.comp_makeup_db,
        }
    }
}

impl Default for MicParams {
    fn default() -> Self {
        Self::from(&MicCfg::default())
    }
}

/// Коэффициент сглаживания для постоянной времени `ms` на частоте 48 кГц.
pub fn smooth_coef(ms: f32) -> f32 {
    1.0 - (-1.0 / (ms.max(0.05) * 0.001 * FS)).exp()
}

// ───────────────────────────── Бикварды ─────────────────────────────

#[derive(Clone, Copy)]
pub(crate) struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    pub(crate) fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    fn from_coeffs(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        let inv = 1.0 / a0;
        Self {
            b0: b0 * inv,
            b1: b1 * inv,
            b2: b2 * inv,
            a1: a1 * inv,
            a2: a2 * inv,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    /// Заменить коэффициенты, сохранив состояние (чтобы при подстройке не было щелчков).
    pub(crate) fn set_coeffs(&mut self, o: &Biquad) {
        self.b0 = o.b0;
        self.b1 = o.b1;
        self.b2 = o.b2;
        self.a1 = o.a1;
        self.a2 = o.a2;
    }

    pub(crate) fn highpass(f0: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * f0 / FS;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Self::from_coeffs(
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    pub(crate) fn lowpass(f0: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * f0 / FS;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Self::from_coeffs(
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    pub(crate) fn peaking(f0: f32, q: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0);
        let w0 = 2.0 * PI * f0 / FS;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Self::from_coeffs(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    pub(crate) fn low_shelf(f0: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0);
        let w0 = 2.0 * PI * f0 / FS;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / 2.0 * 2f32.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        Self::from_coeffs(
            a * ((a + 1.0) - (a - 1.0) * cos + sa),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - sa),
            (a + 1.0) + (a - 1.0) * cos + sa,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - sa,
        )
    }

    pub(crate) fn high_shelf(f0: f32, db: f32) -> Self {
        let a = 10f32.powf(db / 40.0);
        let w0 = 2.0 * PI * f0 / FS;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / 2.0 * 2f32.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        Self::from_coeffs(
            a * ((a + 1.0) + (a - 1.0) * cos + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - sa),
            (a + 1.0) - (a - 1.0) * cos + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * cos),
            (a + 1.0) - (a - 1.0) * cos - sa,
        )
    }

    #[inline]
    pub(crate) fn process(&mut self, ch: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z1[ch];
        let z1 = self.b1 * x - self.a1 * y + self.z2[ch];
        let z2 = self.b2 * x - self.a2 * y;
        // на тишине состояние фильтра затухает до «денормализованных» чисел, которые сильно нагружают процессор
        self.z1[ch] = if z1.abs() < 1e-18 { 0.0 } else { z1 };
        self.z2[ch] = if z2.abs() < 1e-18 { 0.0 } else { z2 };
        y
    }
}

// ───────────────────────────── Цепочка ─────────────────────────────

pub struct MicDsp {
    p: MicParams,
    in_gain: f32,
    hpf: [Biquad; 2],
    eq: [Biquad; 3],
    // гейт по уровню
    lg_env: f32,
    lg_hold: i32,
    lg_gain: f32,
    lg_attack: f32,
    lg_release: f32,
    lg_decay: f32,
    // компрессор
    c_gr: f32,
    c_attack: f32,
    c_release: f32,
    /// Текущее сжатие компрессора, дБ (для индикатора)
    pub gr_db: f32,
}

impl MicDsp {
    pub fn new() -> Self {
        let mut d = Self {
            p: MicParams::default(),
            in_gain: 1.0,
            hpf: [Biquad::identity(); 2],
            eq: [Biquad::identity(); 3],
            lg_env: 0.0,
            lg_hold: 0,
            lg_gain: 1.0,
            lg_attack: smooth_coef(3.0),
            lg_release: smooth_coef(60.0),
            lg_decay: smooth_coef(50.0),
            c_gr: 0.0,
            c_attack: smooth_coef(10.0),
            c_release: smooth_coef(120.0),
            gr_db: 0.0,
        };
        let p = d.p.clone();
        d.update(&p);
        d
    }

    /// Применить новые настройки (состояние фильтров сохраняется).
    pub fn update(&mut self, p: &MicParams) {
        self.p = p.clone();
        self.in_gain = 10f32.powf(p.input_gain_db / 20.0);
        let hp = Biquad::highpass(p.hpf_hz.clamp(20.0, 600.0), std::f32::consts::FRAC_1_SQRT_2);
        self.hpf[0].set_coeffs(&hp);
        self.hpf[1].set_coeffs(&hp);
        let (low, mid, high) = if p.eq_on {
            (p.eq_low_db, p.eq_mid_db, p.eq_high_db)
        } else {
            (0.0, 0.0, 0.0)
        };
        self.eq[0].set_coeffs(&Biquad::low_shelf(200.0, low));
        self.eq[1].set_coeffs(&Biquad::peaking(1500.0, 0.9, mid));
        self.eq[2].set_coeffs(&Biquad::high_shelf(6000.0, high));
        self.lg_attack = smooth_coef(3.0);
        self.lg_release = smooth_coef(60.0);
        self.c_attack = smooth_coef(p.comp_attack_ms);
        self.c_release = smooth_coef(p.comp_release_ms);
    }

    /// До шумоподавления: усиление на входе, инверсия фазы, моно, фильтр низких частот.
    pub fn pre(&mut self, buf: &mut [f32]) {
        let g = self.in_gain * if self.p.invert_phase { -1.0 } else { 1.0 };
        let steps = if !self.p.hpf_on {
            0
        } else if self.p.hpf_steep {
            2
        } else {
            1
        };
        let mono = self.p.mono;
        if steps == 0 && !mono && (g - 1.0).abs() < 1e-6 {
            return;
        }
        for fr in buf.chunks_exact_mut(2) {
            let (mut l, mut r) = (fr[0] * g, fr[1] * g);
            if mono {
                let m = (l + r) * 0.5;
                l = m;
                r = m;
            }
            for s in 0..steps {
                l = self.hpf[s].process(0, l);
                r = self.hpf[s].process(1, r);
            }
            fr[0] = l;
            fr[1] = r;
        }
    }

    /// После шумоподавления: эквалайзер, гейт по уровню, компрессор.
    pub fn post(&mut self, buf: &mut [f32]) {
        let eq_on = self.p.eq_on;
        let lg_on = self.p.lgate_on;
        let comp_on = self.p.comp_on;
        if !comp_on {
            self.c_gr = 0.0;
            self.gr_db = 0.0;
        }
        if !eq_on && !lg_on && !comp_on {
            return;
        }
        let thr_lin = 10f32.powf(self.p.lgate_threshold_db / 20.0);
        let floor = 10f32.powf(-self.p.lgate_depth_db / 20.0);
        let hold_samples = (self.p.lgate_hold_ms * 0.001 * FS) as i32;
        let comp_thr = self.p.comp_threshold_db;
        let slope = 1.0 - 1.0 / self.p.comp_ratio.max(1.0);
        let makeup = self.p.comp_makeup_db;
        for fr in buf.chunks_exact_mut(2) {
            let (mut l, mut r) = (fr[0], fr[1]);
            if eq_on {
                for b in self.eq.iter_mut() {
                    l = b.process(0, l);
                    r = b.process(1, r);
                }
            }
            if lg_on {
                let lvl = l.abs().max(r.abs());
                if lvl > self.lg_env {
                    self.lg_env = lvl;
                } else {
                    self.lg_env += (lvl - self.lg_env) * self.lg_decay;
                    if self.lg_env < 1e-18 {
                        self.lg_env = 0.0;
                    }
                }
                if self.lg_env > thr_lin {
                    self.lg_hold = hold_samples;
                } else if self.lg_hold > 0 {
                    self.lg_hold -= 1;
                }
                let target = if self.lg_env > thr_lin || self.lg_hold > 0 {
                    1.0
                } else {
                    floor
                };
                let coef = if target > self.lg_gain {
                    self.lg_attack
                } else {
                    self.lg_release
                };
                self.lg_gain += (target - self.lg_gain) * coef;
                l *= self.lg_gain;
                r *= self.lg_gain;
            }
            if comp_on {
                let lvl = l.abs().max(r.abs()).max(1e-6);
                let over = 20.0 * lvl.log10() - comp_thr;
                let target = if over > 0.0 { over * slope } else { 0.0 };
                let coef = if target > self.c_gr {
                    self.c_attack
                } else {
                    self.c_release
                };
                self.c_gr += (target - self.c_gr) * coef;
                if self.c_gr.abs() < 1e-12 {
                    self.c_gr = 0.0;
                }
                let g = 10f32.powf((makeup - self.c_gr) / 20.0);
                l *= g;
                r *= g;
            }
            fr[0] = l;
            fr[1] = r;
        }
        if comp_on {
            self.gr_db = self.c_gr;
        }
    }
}
