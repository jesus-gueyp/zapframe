//! Pitch tracking (YIN) and TD-PSOLA pitch / formant shifting.
//!
//! Tracker: the clip is low-passed at 5 kHz and decimated by 4 (12 kHz); every 10 ms a 256-sample
//! YIN difference function gives the cumulative mean normalised difference, the first dip under
//! 0.15 (or the global minimum under 0.25) is refined by parabolic interpolation to an f0 in
//! 60-500 Hz, quiet frames are unvoiced, and a 3-point median removes octave glitches.
//!
//! PSOLA: pitch marks follow the tracked f0 and snap to the local waveform peak; unvoiced stretches
//! get marks at a fixed 5 ms period. Grains of two periods (Hann) are overlap-added at the
//! synthesis period (analysis period / ratio, or a constant one), choosing the nearest analysis
//! mark so duration is kept; the sum is normalised by the window sum. Unvoiced grains keep their
//! period, so consonants pass through.
//!
//! Formant shift independent of pitch: resample the clip by `alpha` (pitch and formants both move
//! by `alpha`, duration by `1/alpha`), then PSOLA with a pitch ratio of `ratio/alpha` and a time
//! stretch of `alpha`: the formants stay at `alpha`, the pitch lands on `ratio`, the duration is
//! the original.

use super::dsp::{Biquad, lowpass4};
use crate::SR;

/// Tracker hop in samples (10 ms).
pub(super) const HOP: usize = 480;
const DECIM: usize = 4;
const WIN: usize = 256;
const F_MIN: f64 = 60.0;
const F_MAX: f64 = 500.0;
/// Analysis period of unvoiced stretches (5 ms).
const UNVOICED_PERIOD: usize = 240;

/// f0 in Hz per 10 ms hop (frame `i` is centred on sample `i * HOP`); 0 means unvoiced.
pub(super) fn track(x: &[f32]) -> Vec<f32> {
    let frames = x.len() / HOP + 1;
    let mut lp = x.to_vec();
    Biquad::lowpass(5000.0, std::f64::consts::FRAC_1_SQRT_2).process(&mut lp);
    let d: Vec<f32> = lp.iter().step_by(DECIM).copied().collect();
    let dsr = f64::from(SR) / DECIM as f64;
    let lag_min = (dsr / F_MAX).floor() as usize;
    let lag_max = (dsr / F_MIN).ceil() as usize;
    let at = |k: isize| {
        usize::try_from(k)
            .ok()
            .and_then(|k| d.get(k))
            .copied()
            .unwrap_or(0.0)
    };
    let start_of = |i: usize| (i * HOP / DECIM) as isize - (WIN / 2) as isize;

    let rms: Vec<f32> = (0..frames)
        .map(|i| {
            let s = start_of(i);
            let e: f32 = (0..WIN as isize).map(|j| at(s + j).powi(2)).sum();
            (e / WIN as f32).sqrt()
        })
        .collect();
    let loudest = rms.iter().fold(0.0_f32, |m, &v| m.max(v));

    let mut seg = vec![0.0_f32; WIN + lag_max + 1];
    let mut cm = vec![1.0_f64; lag_max + 1];
    let raw: Vec<f32> = (0..frames)
        .map(|i| {
            if loudest <= 0.0 || rms[i] < 0.02 * loudest {
                return 0.0;
            }
            let s = start_of(i);
            for (j, v) in seg.iter_mut().enumerate() {
                *v = at(s + j as isize);
            }
            let mut running = 0.0;
            for tau in 1..=lag_max {
                let diff: f64 = (0..WIN)
                    .map(|j| f64::from(seg[j] - seg[j + tau]).powi(2))
                    .sum();
                running += diff;
                cm[tau] = if running > 0.0 {
                    diff * tau as f64 / running
                } else {
                    1.0
                };
            }
            let mut best = None;
            let mut tau = lag_min;
            while tau < lag_max {
                if cm[tau] < 0.15 {
                    while tau + 1 < lag_max && cm[tau + 1] < cm[tau] {
                        tau += 1;
                    }
                    best = Some(tau);
                    break;
                }
                tau += 1;
            }
            if best.is_none() {
                let m = (lag_min..lag_max).min_by(|&a, &b| cm[a].total_cmp(&cm[b]));
                best = m.filter(|&m| cm[m] < 0.25);
            }
            let Some(t) = best else { return 0.0 };
            let (s0, s1, s2) = (cm[t - 1], cm[t], cm[t + 1]);
            let den = s0 - 2.0 * s1 + s2;
            let shift = if den.abs() > 1e-12 {
                (0.5 * (s0 - s2) / den).clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let f = dsr / (t as f64 + shift);
            if (F_MIN..=F_MAX).contains(&f) {
                f as f32
            } else {
                0.0
            }
        })
        .collect();

    let mut out = raw.clone();
    for i in 1..frames.saturating_sub(1) {
        let (a, b, c) = (raw[i - 1], raw[i], raw[i + 1]);
        if a > 0.0 && b > 0.0 && c > 0.0 {
            out[i] = a.max(b).min(a.min(b).max(c));
        } else if b > 0.0 && a == 0.0 && c == 0.0 {
            out[i] = 0.0;
        }
    }
    out
}

/// f0 around sample `pos` (linear between voiced hops, else the nearest hop; 0 = unvoiced).
fn f0_at(f0: &[f32], pos: usize) -> f64 {
    let fi = pos as f64 / HOP as f64;
    let i0 = (fi.floor() as usize).min(f0.len() - 1);
    let i1 = (i0 + 1).min(f0.len() - 1);
    let (a, b) = (f64::from(f0[i0]), f64::from(f0[i1]));
    let frac = fi - i0 as f64;
    if a > 0.0 && b > 0.0 {
        a + (b - a) * frac
    } else if frac < 0.5 {
        a
    } else {
        b
    }
}

/// A pitch mark: grain centre, local period in samples, voiced flag.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mark {
    pos: usize,
    period: usize,
    voiced: bool,
}

/// Pitch marks of `x` from its f0 track.
pub(super) fn marks(x: &[f32], f0: &[f32]) -> Vec<Mark> {
    let n = x.len();
    let mut out: Vec<Mark> = Vec::new();
    let mut t = 0.0_f64;
    while (t as usize) < n {
        let p = (t.round() as usize).min(n - 1);
        let f = f0_at(f0, p);
        if f > 0.0 {
            let period = (f64::from(SR) / f).round() as usize;
            let (lo, hi) = (p.saturating_sub(period / 4), (p + period / 4).min(n - 1));
            let peak = (lo..=hi)
                .max_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs()))
                .unwrap_or(p);
            let pos = match out.last() {
                Some(last) if peak < last.pos + period / 2 => p.max(last.pos + 1),
                _ => peak,
            };
            out.push(Mark {
                pos,
                period,
                voiced: true,
            });
            t = pos as f64 + period as f64;
        } else {
            out.push(Mark {
                pos: p,
                period: UNVOICED_PERIOD,
                voiced: false,
            });
            t = p as f64 + UNVOICED_PERIOD as f64;
        }
    }
    out
}

/// What pitch the synthesis grains aim for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Target {
    /// Multiply the pitch by this ratio.
    Ratio(f64),
    /// Force a constant pitch in Hz (monotone).
    Fixed(f64),
}

/// TD-PSOLA. The output lasts `stretch` times the input.
pub(super) fn psola(x: &[f32], marks: &[Mark], target: Target, stretch: f64) -> Vec<f32> {
    let out_len = (x.len() as f64 * stretch).round() as usize;
    let mut acc = vec![0.0_f32; out_len];
    let mut wsum = vec![0.0_f32; out_len];
    if marks.is_empty() {
        return acc;
    }
    let (mut s, mut k) = (0.0_f64, 0usize);
    while s < out_len as f64 {
        let a = s / stretch;
        while k + 1 < marks.len()
            && (marks[k + 1].pos as f64 - a).abs() < (marks[k].pos as f64 - a).abs()
        {
            k += 1;
        }
        let m = marks[k];
        let step = match (m.voiced, target) {
            (true, Target::Ratio(r)) => m.period as f64 / r,
            (true, Target::Fixed(hz)) => f64::from(SR) / hz,
            (false, _) => m.period as f64,
        };
        let centre = s.round() as isize;
        let half = m.period as isize;
        for j in -half..=half {
            let (src, dst) = (m.pos as isize + j, centre + j);
            if src < 0 || dst < 0 {
                continue;
            }
            let (Some(&v), Some(slot)) = (x.get(src as usize), acc.get_mut(dst as usize)) else {
                continue;
            };
            let w = 0.5 + 0.5 * (std::f64::consts::PI * j as f64 / half as f64).cos() as f32;
            *slot += v * w;
            wsum[dst as usize] += w;
        }
        s += step.max(8.0);
    }
    for (v, w) in acc.iter_mut().zip(&wsum) {
        *v /= w.max(0.2);
    }
    acc
}

/// Resample by `alpha` (output sample `i` reads input position `i * alpha`, cubic).
fn resample(x: &[f32], alpha: f64) -> Vec<f32> {
    let mut src = x.to_vec();
    if alpha > 1.0 {
        lowpass4(&mut src, 0.45 * f64::from(SR) / alpha);
    }
    let get = |i: isize| src[i.clamp(0, src.len() as isize - 1) as usize];
    (0..(x.len() as f64 / alpha) as usize)
        .map(|i| {
            let p = i as f64 * alpha;
            let i0 = p.floor() as isize;
            let t = (p - i0 as f64) as f32;
            let (y0, y1, y2, y3) = (get(i0 - 1), get(i0), get(i0 + 1), get(i0 + 2));
            y1 + 0.5
                * t
                * (y2 - y0
                    + t * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3 + t * (3.0 * (y1 - y2) + y3 - y0)))
        })
        .collect()
}

/// Shift the pitch by `ratio` and the formants by `formant`, keeping the duration.
pub(super) fn shift(x: &[f32], ratio: f64, formant: f64) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    if (formant - 1.0).abs() < 1e-6 {
        if (ratio - 1.0).abs() < 1e-6 {
            return x.to_vec();
        }
        return psola(x, &marks(x, &track(x)), Target::Ratio(ratio), 1.0);
    }
    let y = resample(x, formant);
    let mut out = psola(
        &y,
        &marks(&y, &track(&y)),
        Target::Ratio(ratio / formant),
        formant,
    );
    out.resize(x.len(), 0.0);
    out
}

/// Force a constant pitch of `hz` (monotone), keeping formants and duration.
pub(super) fn monotone(x: &[f32], hz: f64) -> Vec<f32> {
    if x.is_empty() {
        return Vec::new();
    }
    psola(x, &marks(x, &track(x)), Target::Fixed(hz), 1.0)
}
