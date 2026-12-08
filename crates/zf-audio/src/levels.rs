//! Light descriptors of each part of a soundtrack, measured where it sits in the mix (no models):
//! where it starts, how loud it is and where it falls silent. They let QA catch an empty, buried or
//! clipped part, or a bed that drops out, without listening.

use crate::Stereo;
use serde::Serialize;

/// Length of the windows silences are found in (s).
pub const WINDOW_S: f64 = 0.05;
/// Shortest silence listed (s).
pub const MIN_SILENCE_S: f64 = 0.2;
/// A window this far under the part's own RMS (dB), or under -70 dBFS, is silent.
pub const SILENCE_BELOW_RMS_DB: f64 = 30.0;

/// What a part looks like in the delivered mix. Levels include the part's `gain_db` and the
/// loudness normalization (before the true-peak limiter).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Levels {
    /// Clip time where the part first reaches 20 dB under its own peak (s); `None` when silent.
    pub onset_s: Option<f64>,
    /// Sample peak (dBFS); `-inf` (null) when silent.
    pub peak_dbfs: f64,
    /// RMS over the part's span in the clip (dBFS).
    pub rms_dbfs: f64,
    /// Silences of at least 0.2 s inside the span, as `[from, to]` clip seconds (at most 8).
    pub silences: Vec<[f64; 2]>,
}

/// A part placed in the mix, measured before normalization.
#[derive(Debug, Clone, Default)]
pub struct Raw {
    /// Its span in the clip, in samples.
    start: usize,
    end: usize,
    peak: f32,
    sumsq: f64,
    /// First sample at 20 dB under the peak.
    onset: Option<usize>,
    /// Mean square of each [`WINDOW_S`] window of the span.
    windows: Vec<f64>,
}

impl Raw {
    /// Add another placement of the same part (events of one kind).
    pub fn merge(&mut self, o: &Raw) {
        if o.end <= o.start {
            return;
        }
        if self.end <= self.start {
            *self = o.clone();
            return;
        }
        // Spans of merged events are combined into one covering span; windows are rebuilt from
        // the union only for the peak, the sum and the onset (silences are not listed for them).
        self.start = self.start.min(o.start);
        self.end = self.end.max(o.end);
        self.sumsq += o.sumsq;
        if o.peak > self.peak {
            self.peak = o.peak;
        }
        self.onset = match (self.onset, o.onset) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.windows.clear();
    }
}

fn window_len() -> usize {
    crate::samples(WINDOW_S).max(1)
}

/// Measure `src * gain` placed at sample `at` of a clip of `clip_len` samples (what runs past the
/// end is not counted).
pub fn measure(src: &Stereo, at: usize, gain: f32, clip_len: usize) -> Raw {
    let end = (at + src.len()).min(clip_len);
    if end <= at {
        return Raw::default();
    }
    let n = end - at;
    let wl = window_len();
    let mut r = Raw {
        start: at,
        end,
        windows: vec![0.0; n.div_ceil(wl)],
        ..Raw::default()
    };
    for i in 0..n {
        let (l, rr) = (src.l[i] * gain, src.r[i] * gain);
        r.peak = r.peak.max(l.abs()).max(rr.abs());
        let sq = 0.5 * (f64::from(l) * f64::from(l) + f64::from(rr) * f64::from(rr));
        r.sumsq += sq;
        r.windows[i / wl] += sq;
    }
    for (k, w) in r.windows.iter_mut().enumerate() {
        let len = wl.min(n - k * wl);
        *w /= len as f64;
    }
    let threshold = r.peak * 0.1;
    if r.peak > 0.0 {
        r.onset = (0..n)
            .find(|&i| (src.l[i] * gain).abs().max((src.r[i] * gain).abs()) >= threshold)
            .map(|i| at + i);
    }
    r
}

fn db(x: f64) -> f64 {
    if x > 0.0 {
        20.0 * x.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn secs(sample: usize) -> f64 {
    (sample as f64 / f64::from(crate::SR) * 100.0).round() / 100.0
}

/// The delivered levels of `raw`, given the normalization gain `norm_db` applied to the mix.
pub fn levels(raw: &Raw, norm_db: f64) -> Levels {
    let n = raw.end.saturating_sub(raw.start);
    let peak_dbfs = db(f64::from(raw.peak)) + norm_db;
    let rms_dbfs = if n == 0 {
        f64::NEG_INFINITY
    } else {
        db((raw.sumsq / n as f64).sqrt()) + norm_db
    };
    let mut silences = Vec::new();
    if raw.peak > 0.0 {
        let floor = (rms_dbfs - SILENCE_BELOW_RMS_DB).max(-70.0);
        let wl = window_len();
        let min = (MIN_SILENCE_S / WINDOW_S).round() as usize;
        let mut run: Option<usize> = None;
        let windows = raw.windows.len();
        for k in 0..=windows {
            let silent = k < windows && db(raw.windows[k].sqrt()) + norm_db < floor;
            match (silent, run) {
                (true, None) => run = Some(k),
                (false, Some(a)) => {
                    if k - a >= min && silences.len() < 8 {
                        let to = (raw.start + k * wl).min(raw.end);
                        silences.push([secs(raw.start + a * wl), secs(to)]);
                    }
                    run = None;
                }
                _ => {}
            }
        }
    }
    let round = |v: f64| {
        if v.is_finite() {
            (v * 10.0).round() / 10.0
        } else {
            v
        }
    };
    Levels {
        onset_s: raw.onset.map(secs),
        peak_dbfs: round(peak_dbfs),
        rms_dbfs: round(rms_dbfs),
        silences,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SR, samples};

    fn tone(secs: f64, amp: f32) -> Vec<f32> {
        (0..samples(secs))
            .map(|i| amp * (i as f32 * 0.06).sin())
            .collect()
    }

    #[test]
    fn onset_peak_and_rms_follow_the_placement_and_gain() {
        let mut m = vec![0.0; samples(0.5)];
        m.extend(tone(1.0, 0.5));
        let s = Stereo::from_mono(&m);
        let r = measure(&s, samples(2.0), 0.5, samples(10.0));
        let lv = levels(&r, 6.0);
        assert!((lv.onset_s.unwrap() - 2.5).abs() < 0.01, "{lv:?}");
        // 0.5 * 0.5 = 0.25 peak: -12 dBFS, +6 dB normalization.
        assert!((lv.peak_dbfs - (-6.0)).abs() < 0.2, "{lv:?}");
        assert!(lv.rms_dbfs < lv.peak_dbfs);
        // The leading 0.5 s of silence is listed.
        assert_eq!(lv.silences, [[2.0, 2.5]]);
    }

    #[test]
    fn a_dropout_inside_a_bed_is_a_silence_and_short_gaps_are_not() {
        let mut m = tone(1.0, 0.3);
        m.extend(vec![0.0; samples(0.6)]);
        m.extend(tone(1.0, 0.3));
        m.extend(vec![0.0; samples(0.1)]);
        m.extend(tone(1.0, 0.3));
        let lv = levels(&measure(&Stereo::from_mono(&m), 0, 1.0, usize::MAX), 0.0);
        assert_eq!(lv.silences, [[1.0, 1.6]], "{lv:?}");
    }

    #[test]
    fn silence_and_parts_past_the_end() {
        let lv = levels(
            &measure(&Stereo::silence(SR as usize), 0, 1.0, SR as usize),
            0.0,
        );
        assert_eq!(lv.onset_s, None);
        assert_eq!(lv.peak_dbfs, f64::NEG_INFINITY);
        assert!(lv.silences.is_empty());
        let r = measure(&Stereo::from_mono(&tone(1.0, 0.5)), 100, 1.0, 50);
        assert_eq!(levels(&r, 0.0).onset_s, None);
    }

    #[test]
    fn merged_events_keep_the_loudest_peak_and_earliest_onset() {
        let a = measure(
            &Stereo::from_mono(&tone(0.2, 0.2)),
            samples(3.0),
            1.0,
            samples(9.0),
        );
        let b = measure(
            &Stereo::from_mono(&tone(0.2, 0.6)),
            samples(1.0),
            1.0,
            samples(9.0),
        );
        let mut all = Raw::default();
        all.merge(&a);
        all.merge(&b);
        let lv = levels(&all, 0.0);
        assert!((lv.onset_s.unwrap() - 1.0).abs() < 0.01);
        assert!((lv.peak_dbfs - 20.0 * 0.6_f64.log10()).abs() < 0.2);
    }
}
