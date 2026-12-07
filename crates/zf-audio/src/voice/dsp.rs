//! Small DSP building blocks of the voice presets: RBJ biquads, a de-noise gate, saturation,
//! bitcrush, ring modulation, tremolo, a feedback comb and a Freeverb-style stereo reverb.
//! Everything is deterministic and works on mono `f32` slices at [`crate::SR`].

use crate::{SR, Stereo, samples};
use std::f64::consts::PI;

/// One RBJ biquad section (transposed direct form II, `f64` state).
#[derive(Debug, Clone, Copy)]
pub(super) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 3]) -> Biquad {
        Biquad {
            b0: b[0] / a[0],
            b1: b[1] / a[0],
            b2: b[2] / a[0],
            a1: a[1] / a[0],
            a2: a[2] / a[0],
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Sine, cosine and `alpha` of the cutoff `f` for quality `q`.
    fn trig(f: f64, q: f64) -> (f64, f64, f64) {
        let w0 = 2.0 * PI * f / f64::from(SR);
        let (s, c) = w0.sin_cos();
        (s, c, s / (2.0 * q))
    }

    pub(super) fn lowpass(f: f64, q: f64) -> Biquad {
        let (_, c, al) = Self::trig(f, q);
        Self::new(
            [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0],
            [1.0 + al, -2.0 * c, 1.0 - al],
        )
    }

    pub(super) fn highpass(f: f64, q: f64) -> Biquad {
        let (_, c, al) = Self::trig(f, q);
        Self::new(
            [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
            [1.0 + al, -2.0 * c, 1.0 - al],
        )
    }

    pub(super) fn peaking(f: f64, q: f64, gain_db: f64) -> Biquad {
        let a = 10f64.powf(gain_db / 40.0);
        let (_, c, al) = Self::trig(f, q);
        Self::new(
            [1.0 + al * a, -2.0 * c, 1.0 - al * a],
            [1.0 + al / a, -2.0 * c, 1.0 - al / a],
        )
    }

    pub(super) fn low_shelf(f: f64, gain_db: f64) -> Biquad {
        let a = 10f64.powf(gain_db / 40.0);
        let (_, c, al) = Self::trig(f, 1.0 / 2f64.sqrt());
        let k = 2.0 * a.sqrt() * al;
        Self::new(
            [
                a * ((a + 1.0) - (a - 1.0) * c + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                a * ((a + 1.0) - (a - 1.0) * c - k),
            ],
            [
                (a + 1.0) + (a - 1.0) * c + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * c),
                (a + 1.0) + (a - 1.0) * c - k,
            ],
        )
    }

    pub(super) fn high_shelf(f: f64, gain_db: f64) -> Biquad {
        let a = 10f64.powf(gain_db / 40.0);
        let (_, c, al) = Self::trig(f, 1.0 / 2f64.sqrt());
        let k = 2.0 * a.sqrt() * al;
        Self::new(
            [
                a * ((a + 1.0) + (a - 1.0) * c + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - k),
            ],
            [
                (a + 1.0) - (a - 1.0) * c + k,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - k,
            ],
        )
    }

    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub(super) fn process(&mut self, x: &mut [f32]) {
        for v in x {
            *v = self.tick(f64::from(*v)) as f32;
        }
    }
}

/// 4th-order Butterworth low-pass (two sections).
pub(super) fn lowpass4(x: &mut [f32], f: f64) {
    Biquad::lowpass(f, 0.5412).process(x);
    Biquad::lowpass(f, 1.3066).process(x);
}

/// 4th-order Butterworth high-pass (two sections).
pub(super) fn highpass4(x: &mut [f32], f: f64) {
    Biquad::highpass(f, 0.5412).process(x);
    Biquad::highpass(f, 1.3066).process(x);
}

/// De-noise gate. The threshold comes from the clip's own noise floor (the 10th percentile of
/// its 10 ms RMS track, times 3, capped at a tenth of the loud level), so a clip with speech
/// keeps every word; a clip that never gets louder than about -40 dBFS is treated as noise only
/// and is silenced. The gate looks 10 ms ahead, holds 80 ms and releases over about 40 ms, so
/// word edges and short pauses are not chopped.
pub(super) fn gate(x: &[f32]) -> Vec<f32> {
    const HOP: usize = 480;
    let n = x.len();
    if n <= HOP {
        return x.to_vec();
    }
    let k = 1.0 - (-1.0 / (0.010 * f64::from(SR))).exp();
    let mut ms = x[..HOP].iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / HOP as f64;
    let rms: Vec<f32> = x
        .iter()
        .map(|&v| {
            ms += k * (f64::from(v).powi(2) - ms);
            ms.sqrt() as f32
        })
        .collect();
    let mut sampled: Vec<f32> = rms.iter().skip(HOP / 2).step_by(HOP).copied().collect();
    sampled.sort_by(f32::total_cmp);
    let p10 = sampled[sampled.len() / 10];
    let p95 = sampled[(sampled.len() * 95 / 100).min(sampled.len() - 1)];
    let mut thr = p10.max(1e-5) * 3.0;
    if p95 >= 0.01 {
        thr = thr.min(p95 * 0.1);
    }
    let thr = thr.max(1e-4);

    let hold_len = samples(0.080);
    let (mut open, mut hold) = (false, 0usize);
    let opened: Vec<bool> = rms
        .iter()
        .map(|&r| {
            let level = if open { thr * 0.7 } else { thr };
            if r > level {
                open = true;
                hold = hold_len;
            } else if hold > 0 {
                hold -= 1;
            } else {
                open = false;
            }
            open
        })
        .collect();

    let look = samples(0.010);
    let attack = 1.0 - (-1.0 / (0.002 * f64::from(SR))).exp();
    let release = 1.0 - (-1.0 / (0.040 * f64::from(SR))).exp();
    let mut g = if opened[look.min(n - 1)] { 1.0 } else { 0.0 };
    x.iter()
        .enumerate()
        .map(|(i, &v)| {
            let (target, c) = if opened[(i + look).min(n - 1)] {
                (1.0, attack)
            } else {
                (0.0, release)
            };
            g += (target - g) * c;
            (f64::from(v) * g) as f32
        })
        .collect()
}

/// `tanh` saturation with `drive`; normalised so a full-scale input stays at full scale.
pub(super) fn saturate(x: &mut [f32], drive: f32) {
    let norm = drive.tanh();
    for v in x {
        *v = (*v * drive).tanh() / norm;
    }
}

/// Light bitcrush: quantise to `bits` and hold every sample for `hold` samples.
pub(super) fn bitcrush(x: &mut [f32], bits: u32, hold: usize) {
    let levels = (1u32 << (bits - 1)) as f32;
    let mut held = 0.0;
    for (i, v) in x.iter_mut().enumerate() {
        if i % hold.max(1) == 0 {
            held = (*v * levels).round() / levels;
        }
        *v = held;
    }
}

/// Ring modulation by a `hz` sine, `mix` of it blended with the dry signal.
pub(super) fn ring_mod(x: &mut [f32], hz: f64, mix: f32) {
    for (i, v) in x.iter_mut().enumerate() {
        let carrier = (2.0 * PI * hz * i as f64 / f64::from(SR)).sin() as f32;
        *v = *v * (1.0 - mix) + *v * carrier * mix;
    }
}

/// Amplitude modulation at `hz`: gain swings between `1 - depth` and 1 (growl at about 30 Hz).
pub(super) fn tremolo(x: &mut [f32], hz: f64, depth: f32) {
    for (i, v) in x.iter_mut().enumerate() {
        let lfo = 0.5 + 0.5 * (2.0 * PI * hz * i as f64 / f64::from(SR)).sin() as f32;
        *v *= 1.0 - depth + depth * lfo;
    }
}

/// Feedback comb `y[n] = x[n] + g y[n - delay]`: a metallic ring at `SR / delay` Hz.
pub(super) fn feedback_comb(x: &mut [f32], delay: usize, g: f32) {
    for i in delay..x.len() {
        x[i] += g * x[i - delay];
    }
}

/// Freeverb parameters.
pub(super) struct ReverbCfg {
    /// Comb feedback (room size), 0..1.
    pub feedback: f32,
    /// High-frequency damping in the combs, 0..1.
    pub damp: f32,
    /// Wet level (Freeverb's own x3 scale is applied on top).
    pub wet: f32,
    /// Stereo width, 0 (mono) .. 1.
    pub width: f32,
    /// Seconds appended after the input for the tail.
    pub tail: f64,
}

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Comb {
        Comb {
            buf: vec![0.0; len],
            idx: 0,
            store: 0.0,
        }
    }

    fn tick(&mut self, x: f32, fb: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = x + self.store * fb;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Allpass {
        Allpass {
            buf: vec![0.0; len],
            idx: 0,
        }
    }

    fn tick(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        self.buf[self.idx] = x + b * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        b - x
    }
}

/// Freeverb tunings at 44.1 kHz.
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;

/// One channel of the reverb: eight parallel damped combs into four series allpasses.
fn reverb_channel(x: &[f32], total: usize, cfg: &ReverbCfg, spread: usize) -> Vec<f32> {
    let scale = f64::from(SR) / 44_100.0;
    let len = |n: usize| (((n + spread) as f64 * scale).round() as usize).max(1);
    let mut combs: Vec<Comb> = COMBS.iter().map(|&n| Comb::new(len(n))).collect();
    let mut aps: Vec<Allpass> = ALLPASSES.iter().map(|&n| Allpass::new(len(n))).collect();
    (0..total)
        .map(|i| {
            let input = x.get(i).copied().unwrap_or(0.0) * 0.015;
            let mut out: f32 = combs
                .iter_mut()
                .map(|c| c.tick(input, cfg.feedback, cfg.damp))
                .sum();
            for ap in &mut aps {
                out = ap.tick(out);
            }
            out
        })
        .collect()
}

/// Stereo reverb of a mono signal: `x` dry in both channels plus the wet tail, `cfg.tail`
/// seconds longer than the input and faded out over the last quarter second.
pub(super) fn reverb(x: &[f32], cfg: &ReverbCfg) -> Stereo {
    let total = x.len() + samples(cfg.tail);
    let wl = reverb_channel(x, total, cfg, 0);
    let wr = reverb_channel(x, total, cfg, SPREAD);
    let wet = cfg.wet * 3.0;
    let w1 = wet * (cfg.width / 2.0 + 0.5);
    let w2 = wet * (1.0 - cfg.width) / 2.0;
    let fade = samples(0.25).min(total);
    let mut out = Stereo::silence(total);
    for i in 0..total {
        let dry = x.get(i).copied().unwrap_or(0.0);
        let tail = if i + fade > total {
            (total - i) as f32 / fade as f32
        } else {
            1.0
        };
        out.l[i] = dry + tail * (wl[i] * w1 + wr[i] * w2);
        out.r[i] = dry + tail * (wr[i] * w1 + wl[i] * w2);
    }
    out
}
