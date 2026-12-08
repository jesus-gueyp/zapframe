//! EBU R128 loudness (the `ebur128` crate) and the final normalization: gain to -15 LUFS, then a
//! look-ahead true-peak limiter that keeps 4x-oversampled peaks at or below -1.5 dBTP. The AAC
//! encode raises sharp transients (chiptune drums, procedural crackles) by up to ~2 dB, so
//! [`aac_safe`] encodes the mix, measures the decoded true peak and lowers the ceiling until the
//! delivered file stays under the -1 dBTP that `verify` checks.

use crate::{SR, Stereo, db_to_gain};
use ebur128::{EbuR128, Mode};
use serde::Serialize;
use zf_core::Issue;

/// Integrated loudness the mix is normalized to (PLAN: -16…-14 LUFS).
pub const TARGET_LUFS: f64 = -15.0;
/// True-peak ceiling of the limiter.
pub const CEILING_DBTP: f64 = -1.5;

/// Loudness of a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Loudness {
    /// Integrated loudness (LUFS); `-inf` (serialized as null) for silence.
    pub integrated_lufs: f64,
    /// Largest true peak of both channels (dBTP).
    pub true_peak_dbtp: f64,
}

/// Measure integrated loudness and true peak.
pub fn measure(s: &Stereo) -> Loudness {
    let mut m = EbuR128::new(2, SR, Mode::I | Mode::TRUE_PEAK).expect("valid ebur128 config");
    m.add_frames_planar_f32(&[&s.l, &s.r])
        .expect("two equal-length channels");
    let tp = m
        .true_peak(0)
        .unwrap_or(0.0)
        .max(m.true_peak(1).unwrap_or(0.0));
    Loudness {
        integrated_lufs: m.loudness_global().unwrap_or(f64::NEG_INFINITY),
        true_peak_dbtp: 20.0 * tp.max(1e-12).log10(),
    }
}

/// Normalize `s` in place to [`TARGET_LUFS`] with true peaks at or below [`CEILING_DBTP`], and
/// return the result's loudness. Fails on a silent buffer.
pub fn normalize(s: &mut Stereo) -> Result<Loudness, Issue> {
    let mut l = measure(s);
    if !l.integrated_lufs.is_finite() {
        return Err(Issue::new(
            "audio.silent",
            "/audio",
            "the soundtrack is silent, so it cannot be normalized",
            "Add music, ambience, cues or voice to `audio`, or remove the `audio` block.",
        ));
    }
    for _ in 0..6 {
        let g = db_to_gain(TARGET_LUFS - l.integrated_lufs);
        for v in s.l.iter_mut().chain(s.r.iter_mut()) {
            *v *= g;
        }
        limit(s, CEILING_DBTP);
        l = measure(s);
        if (l.integrated_lufs - TARGET_LUFS).abs() < 0.2 {
            break;
        }
    }
    Ok(l)
}

/// Bitrate of the AAC round trip in [`aac_safe`]: the social profile, the lowest bitrate whose
/// file `verify` checks for true peak (the master's 320 kbps overshoots less).
pub const AAC_CHECK_KBPS: u32 = 256;
/// Highest true peak accepted after the AAC round trip (0.2 dB under `verify`'s -1 dBTP).
pub const AAC_MAX_DBTP: f64 = -1.2;

/// True peak of `s` after an AAC encode and decode at [`AAC_CHECK_KBPS`]; `None` without ffmpeg.
fn aac_true_peak(s: &Stereo) -> Result<Option<f64>, Issue> {
    let Ok(ffmpeg) = zf_export::find_ffmpeg() else {
        return Ok(None);
    };
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let id = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zapframe-aac-{}-{id}", std::process::id()));
    let fail = |m: String| {
        Issue::new(
            "audio.aac_check",
            "/audio",
            format!("cannot check the mix after AAC encoding: {m}"),
            "Run `zapframe doctor` to check ffmpeg.",
        )
    };
    std::fs::create_dir_all(&dir).map_err(|e| fail(e.to_string()))?;
    let (wav, m4a) = (dir.join("mix.wav"), dir.join("mix.m4a"));
    let run = || -> Result<f64, Issue> {
        crate::io::write_wav(&wav, s).map_err(|e| fail(e.to_string()))?;
        let out = std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-i"])
            .arg(&wav)
            .args([
                "-c:a",
                "aac",
                "-b:a",
                &format!("{AAC_CHECK_KBPS}k"),
                "-ar",
                "48000",
            ])
            .arg(&m4a)
            .output()
            .map_err(|e| fail(e.to_string()))?;
        if !out.status.success() {
            return Err(fail(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(measure(&crate::io::decode(&m4a)?).true_peak_dbtp)
    };
    let r = run();
    let _ = std::fs::remove_dir_all(&dir);
    r.map(Some)
}

/// Lower the limiter ceiling until the mix survives AAC encoding under [`AAC_MAX_DBTP`]; returns
/// the final loudness. Without ffmpeg the mix is left as [`normalize`] made it.
pub fn aac_safe(s: &mut Stereo) -> Result<Loudness, Issue> {
    let mut ceiling = CEILING_DBTP;
    for _ in 0..4 {
        match aac_true_peak(s)? {
            Some(tp) if tp > AAC_MAX_DBTP => {
                ceiling -= tp - AAC_MAX_DBTP + 0.1;
                limit(s, ceiling);
            }
            _ => break,
        }
    }
    Ok(measure(s))
}

/// Taps per side of the 4x interpolation filter.
const HALF_TAPS: usize = 8;

/// Windowed-sinc taps for the fractional positions 1/4, 2/4 and 3/4 between samples.
fn interp_taps() -> [[f32; 2 * HALF_TAPS]; 3] {
    let mut t = [[0.0; 2 * HALF_TAPS]; 3];
    for (p, row) in t.iter_mut().enumerate() {
        let frac = (p + 1) as f64 / 4.0;
        for (k, tap) in row.iter_mut().enumerate() {
            // Sample offset of tap k relative to the interpolated point.
            let x = k as f64 - (HALF_TAPS as f64 - 1.0) - frac;
            let sinc = if x == 0.0 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            let w = x / (HALF_TAPS as f64 + 1.0);
            let win = 0.5 * (1.0 + (std::f64::consts::PI * w).cos());
            *tap = (sinc * win) as f32;
        }
    }
    t
}

/// Per-sample true-peak estimate of both channels (linked): the sample and three interpolated
/// points after it.
fn true_peaks(s: &Stereo) -> Vec<f32> {
    let taps = interp_taps();
    let n = s.len();
    let mut out = vec![0.0_f32; n];
    for ch in [&s.l, &s.r] {
        for i in 0..n {
            let mut p = ch[i].abs();
            for row in &taps {
                let mut acc = 0.0_f32;
                for (k, tap) in row.iter().enumerate() {
                    let j = i as isize + k as isize - (HALF_TAPS as isize - 1);
                    if j >= 0 && (j as usize) < n {
                        acc += ch[j as usize] * tap;
                    }
                }
                p = p.max(acc.abs());
            }
            out[i] = out[i].max(p);
        }
    }
    out
}

/// Look-ahead limiter: the gain is at most `ceiling / peak` at every peak, reaches it over a 2 ms
/// ramp before the peak and recovers over about 80 ms.
fn limit(s: &mut Stereo, ceiling_dbtp: f64) {
    let ceil = db_to_gain(ceiling_dbtp);
    let tp = true_peaks(s);
    if tp.iter().all(|&p| p <= ceil) {
        return;
    }
    let n = s.len();
    let w = (SR as usize / 500).max(1); // 2 ms
    let need: Vec<f32> = tp
        .iter()
        .map(|&p| if p > ceil { ceil / p } else { 1.0 })
        .collect();
    // m[i] = min of need[i .. i + w] (sliding minimum with a monotonic deque, back to front).
    let mut m = vec![1.0_f32; n];
    let mut dq: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for i in (0..n).rev() {
        while dq.back().is_some_and(|&j| need[j] >= need[i]) {
            dq.pop_back();
        }
        dq.push_back(i);
        while dq.front().is_some_and(|&j| j >= i + w) {
            dq.pop_front();
        }
        m[i] = need[*dq.front().expect("just pushed")];
    }
    // g[i] = mean of m[i - w + 1 ..= i]: every term covers sample i, so g[i] <= need[i].
    let mut g = vec![1.0_f32; n];
    let mut sum = 0.0_f64;
    for i in 0..n {
        sum += f64::from(m[i]);
        if i >= w {
            sum -= f64::from(m[i - w]);
        }
        let count = (i + 1).min(w) as f64;
        // Before the window fills, pad with unity gain on the left.
        let pad = (w as f64 - count).max(0.0);
        g[i] = ((sum + pad) / w as f64) as f32;
    }
    // Release: the gain may fall at once (it is already ramped) but rises slowly.
    let rel = 1.0 - (-1.0 / (0.08 * f64::from(SR))).exp() as f32;
    let mut cur = 1.0_f32;
    for (i, gi) in g.iter().enumerate() {
        cur = if *gi < cur {
            *gi
        } else {
            cur + (gi - cur) * rel
        };
        s.l[i] *= cur;
        s.r[i] *= cur;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, amp: f32, seconds: f64) -> Stereo {
        let n = crate::samples(seconds);
        let m: Vec<f32> = (0..n)
            .map(|i| {
                amp * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(SR)).sin() as f32
            })
            .collect();
        Stereo::from_mono(&m)
    }

    #[test]
    fn ebu_reference_tone_measures_minus_23_lufs() {
        // EBU Tech 3341 test 1: a 1 kHz sine at -23 dBFS in both channels reads -23 LUFS.
        let l = measure(&tone(1000.0, db_to_gain(-23.0), 4.0));
        assert!((l.integrated_lufs + 23.0).abs() < 0.1, "{l:?}");
        assert!((l.true_peak_dbtp + 23.0).abs() < 0.1, "{l:?}");
    }

    #[test]
    fn normalize_hits_target_and_ceiling() {
        // Quiet tone with loud clicks: needs gain and limiting.
        let mut s = tone(220.0, 0.05, 6.0);
        for k in 1..6 {
            let i = crate::samples(k as f64);
            s.l[i] = 0.9;
            s.r[i] = -0.9;
        }
        let l = normalize(&mut s).unwrap();
        assert!((l.integrated_lufs - TARGET_LUFS).abs() < 0.3, "{l:?}");
        assert!(l.true_peak_dbtp <= CEILING_DBTP + 0.05, "{l:?}");
        assert_eq!(l, measure(&s));
    }

    #[test]
    fn loud_square_is_limited_without_clipping() {
        let mut s = tone(110.0, 1.0, 3.0);
        s.l.iter_mut()
            .chain(s.r.iter_mut())
            .for_each(|v| *v = v.signum());
        let l = normalize(&mut s).unwrap();
        assert!(l.true_peak_dbtp <= CEILING_DBTP + 0.05, "{l:?}");
        assert!((l.integrated_lufs - TARGET_LUFS).abs() < 0.5, "{l:?}");
    }

    #[test]
    fn silence_cannot_be_normalized() {
        let mut s = Stereo::silence(48_000);
        assert_eq!(normalize(&mut s).unwrap_err().code, "audio.silent");
    }

    #[test]
    fn harsh_transients_stay_under_the_ceiling_after_aac() {
        if zf_export::find_ffmpeg().is_err() {
            return;
        }
        // Chiptune-like pulse bursts: the case where AAC overshoots the limiter most.
        let n = SR as usize * 4;
        let m: Vec<f32> = (0..n)
            .map(|i| {
                let burst = (i / 2400) % 4 == 0;
                let sq = if (i / 40) % 2 == 0 { 1.0 } else { -1.0 };
                if burst { sq } else { sq * 0.1 }
            })
            .collect();
        let mut s = Stereo::from_mono(&m);
        normalize(&mut s).unwrap();
        aac_safe(&mut s).unwrap();
        let tp = aac_true_peak(&s).unwrap().unwrap();
        assert!(tp <= AAC_MAX_DBTP + 0.05, "true peak after AAC {tp}");
        let l = measure(&s).integrated_lufs;
        assert!((-16.0..=-14.0).contains(&l), "loudness {l}");
    }
}
