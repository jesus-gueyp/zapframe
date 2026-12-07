//! Voice FX presets for the user's own recorded clip: a de-noise gate and high-pass first, then
//! per preset PSOLA pitch / formant shifting (`pitch`), EQ, saturation, ring modulation, comb and
//! reverb (`dsp`). Deterministic, finite and peak-limited to 0.95; the mixer sets loudness later.
//!
//! Chains (after gate and 80 Hz high-pass):
//! - none: nothing else.
//! - deep: pitch -4 st, formants x0.88, low shelf +3 dB at 220 Hz, small room.
//! - high: 150 Hz high-pass, pitch +5 st, formants x1.15, air shelf +2 dB at 5 kHz.
//! - radio: 300-3400 Hz band, +5 dB presence at 1.8 kHz, saturation, a little hiss.
//! - monster: pitch -9 st, formants x0.75, 32 Hz growl, saturation, low shelf, 5 kHz low-pass,
//!   big dark reverb.
//! - robot: monotone 120 Hz PSOLA, 150 Hz ring modulation, 330 Hz metallic comb, light bitcrush.

mod dsp;
mod pitch;

use crate::{Rng, Stereo, db_to_gain};
use dsp::{Biquad, ReverbCfg};
use zf_scene::VoicePreset;

/// Peak ceiling of every preset's output.
const CEILING: f32 = 0.95;

fn semitones(st: f64) -> f64 {
    2f64.powf(st / 12.0)
}

/// Apply `preset` to a mono clip at [`crate::SR`]. The result may be longer than the input
/// (reverb tail, at most about 2 s).
pub fn apply(preset: VoicePreset, input: &[f32]) -> Stereo {
    if input.is_empty() {
        return Stereo::default();
    }
    let clean: Vec<f32> = input
        .iter()
        .map(|&v| if v.is_finite() { v } else { 0.0 })
        .collect();
    let mut x = dsp::gate(&clean);
    Biquad::highpass(80.0, std::f64::consts::FRAC_1_SQRT_2).process(&mut x);

    let mut out = match preset {
        VoicePreset::None => Stereo::from_mono(&x),
        VoicePreset::Deep => {
            let mut y = pitch::shift(&x, semitones(-4.0), 0.88);
            Biquad::low_shelf(220.0, 3.0).process(&mut y);
            dsp::reverb(
                &y,
                &ReverbCfg {
                    feedback: 0.7,
                    damp: 0.5,
                    wet: 0.05,
                    width: 0.6,
                    tail: 0.4,
                },
            )
        }
        VoicePreset::High => {
            dsp::highpass4(&mut x, 150.0);
            let mut y = pitch::shift(&x, semitones(5.0), 1.15);
            Biquad::high_shelf(5000.0, 2.0).process(&mut y);
            Stereo::from_mono(&y)
        }
        VoicePreset::Radio => {
            dsp::highpass4(&mut x, 300.0);
            dsp::lowpass4(&mut x, 3400.0);
            Biquad::peaking(1800.0, 1.0, 5.0).process(&mut x);
            dsp::saturate(&mut x, 3.0);
            let mut rng = Rng::new(0x52, 0);
            let mut hiss: Vec<f32> = x
                .iter()
                .map(|_| rng.range(-1.0, 1.0) as f32 * db_to_gain(-46.0))
                .collect();
            dsp::highpass4(&mut hiss, 500.0);
            dsp::lowpass4(&mut hiss, 4000.0);
            for (v, h) in x.iter_mut().zip(&hiss) {
                *v += h;
            }
            Stereo::from_mono(&x)
        }
        VoicePreset::Monster => {
            let mut y = pitch::shift(&x, semitones(-9.0), 0.75);
            dsp::tremolo(&mut y, 32.0, 0.45);
            dsp::saturate(&mut y, 2.5);
            Biquad::low_shelf(160.0, 4.0).process(&mut y);
            dsp::lowpass4(&mut y, 5000.0);
            dsp::reverb(
                &y,
                &ReverbCfg {
                    feedback: 0.88,
                    damp: 0.7,
                    wet: 0.3,
                    width: 1.0,
                    tail: 2.0,
                },
            )
        }
        VoicePreset::Robot => {
            let mut y = pitch::monotone(&x, 120.0);
            dsp::ring_mod(&mut y, 150.0, 0.5);
            dsp::feedback_comb(&mut y, (f64::from(crate::SR) / 330.0).round() as usize, 0.5);
            dsp::bitcrush(&mut y, 10, 2);
            dsp::lowpass4(&mut y, 7000.0);
            Stereo::from_mono(&y)
        }
    };
    finish(&mut out);
    out
}

/// Replace non-finite samples and scale down when the peak passes [`CEILING`].
fn finish(s: &mut Stereo) {
    for v in s.l.iter_mut().chain(s.r.iter_mut()) {
        if !v.is_finite() {
            *v = 0.0;
        }
    }
    let peak = s.peak();
    if peak > CEILING {
        let g = (CEILING - 0.001) / peak;
        for v in s.l.iter_mut().chain(s.r.iter_mut()) {
            *v *= g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dsp::{Biquad, gate};
    use super::pitch::{shift, track};
    use super::*;
    use crate::{SR, samples};
    use std::f64::consts::PI;

    /// Synthetic speech: a 0.5 s cycle of 0.32 s voiced (glottal pulses at `f0` with 1 % vibrato
    /// through resonators at 700 / 1200 / 2600 Hz), a 40 ms noise burst and a quiet pause.
    fn synth(f0: f64, secs: f64) -> Vec<f32> {
        let n = samples(secs);
        let sr = f64::from(SR);
        let mut rng = Rng::new(3, 0);
        let mut pulses = vec![0.0_f64; n];
        let mut phase = 0.0;
        for (i, p) in pulses.iter_mut().enumerate() {
            let t = i as f64 / sr;
            phase += f0 * (1.0 + 0.01 * (2.0 * PI * 5.0 * t).sin()) / sr;
            if phase >= 1.0 {
                phase -= 1.0;
                *p = 1.0;
            }
        }
        let mut voiced = vec![0.0_f64; n];
        for (fc, bw, gain) in [
            (700.0, 90.0, 1.0),
            (1200.0, 110.0, 0.6),
            (2600.0, 160.0, 0.3),
        ] {
            let r = (-PI * bw / sr).exp();
            let (a1, a2) = (2.0 * r * (2.0 * PI * fc / sr).cos(), -r * r);
            let (mut y1, mut y2) = (0.0, 0.0);
            for (v, p) in voiced.iter_mut().zip(&pulses) {
                let y = p * (1.0 - r) + a1 * y1 + a2 * y2;
                (y2, y1) = (y1, y);
                *v += gain * y;
            }
        }
        let scale = 0.5 / voiced.iter().fold(1e-9_f64, |m, v| m.max(v.abs()));
        let fade = samples(0.02);
        (0..n)
            .map(|i| {
                let c = i % samples(0.5);
                let noise = rng.range(-1.0, 1.0);
                let v = if c < samples(0.32) {
                    let env = (c.min(samples(0.32) - c) as f64 / fade as f64).min(1.0);
                    voiced[i] * scale * env + 0.002 * noise
                } else if c < samples(0.36) {
                    0.15 * noise
                } else {
                    0.002 * noise
                };
                v as f32
            })
            .collect()
    }

    fn median_f0(x: &[f32]) -> f64 {
        let mut v: Vec<f32> = track(x).into_iter().filter(|&f| f > 0.0).collect();
        assert!(v.len() > 20, "too few voiced frames: {}", v.len());
        v.sort_by(f32::total_cmp);
        f64::from(v[v.len() / 2])
    }

    /// Power-weighted mean frequency over short Hann frames (8 ms, so harmonics blur into the
    /// spectral envelope), on a 100 Hz grid up to 6.3 kHz.
    fn centroid(x: &[f32]) -> f64 {
        const N: usize = 384;
        let (mut num, mut den) = (0.0, 0.0);
        for frame in x.chunks(N * 12).filter(|c| c.len() == N * 12) {
            let frame = &frame[..N];
            for k in 1..64 {
                let f = 100.0 * f64::from(k);
                let w = 2.0 * PI * f / f64::from(SR);
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &v) in frame.iter().enumerate() {
                    let hann = 0.5 - 0.5 * (2.0 * PI * i as f64 / N as f64).cos();
                    let (s, c) = (w * i as f64).sin_cos();
                    re += f64::from(v) * hann * c;
                    im += f64::from(v) * hann * s;
                }
                let p = re * re + im * im;
                num += f * p;
                den += p;
            }
        }
        num / den
    }

    #[test]
    fn tracker_finds_the_fundamental() {
        let f = median_f0(&synth(120.0, 2.0));
        assert!((f - 120.0).abs() < 3.6, "f0 {f}");
    }

    #[test]
    fn psola_octave_up_keeps_duration() {
        let x = synth(120.0, 2.0);
        let y = shift(&x, 2.0, 1.0);
        assert!((y.len() as f64 / x.len() as f64 - 1.0).abs() < 0.01);
        let f = median_f0(&y);
        assert!((f - 240.0).abs() < 9.6, "f0 {f}");
    }

    #[test]
    fn formant_shift_keeps_pitch_and_raises_the_centroid() {
        let x = synth(120.0, 2.0);
        let y = shift(&x, 1.0, 1.2);
        assert!((y.len() as f64 / x.len() as f64 - 1.0).abs() < 0.01);
        let f = median_f0(&y);
        assert!((f - 120.0).abs() < 3.6, "f0 {f}");
        let (a, b) = (centroid(&x), centroid(&y));
        assert!(b > a * 1.05, "centroid {a} -> {b}");
    }

    #[test]
    fn lowpass_attenuates_10_khz() {
        let sine: Vec<f32> = (0..9600)
            .map(|i| (2.0 * PI * 10_000.0 * i as f64 / f64::from(SR)).sin() as f32)
            .collect();
        let mut y = sine.clone();
        Biquad::lowpass(1000.0, std::f64::consts::FRAC_1_SQRT_2).process(&mut y);
        let rms = |v: &[f32]| (v.iter().map(|a| a * a).sum::<f32>() / v.len() as f32).sqrt();
        let db = 20.0 * (rms(&y[1000..]) / rms(&sine[1000..])).log10();
        assert!(db < -20.0, "{db} dB");
    }

    #[test]
    fn gate_silences_low_level_noise() {
        let mut rng = Rng::new(9, 0);
        let noise: Vec<f32> = (0..SR).map(|_| rng.range(-0.003, 0.003) as f32).collect();
        let y = gate(&noise);
        assert!(y.iter().all(|v| v.abs() < 1e-4));
    }

    #[test]
    fn gate_keeps_speech() {
        let x = synth(120.0, 2.0);
        let y = gate(&x);
        let voiced = |v: &[f32]| {
            v[samples(0.1)..samples(0.3)]
                .iter()
                .map(|a| a * a)
                .sum::<f32>()
        };
        assert!(voiced(&y) > 0.95 * voiced(&x));
    }

    #[test]
    fn presets_are_deterministic_finite_and_bounded() {
        let x = synth(120.0, 2.0);
        for p in VoicePreset::ALL {
            let a = apply(p, &x);
            assert_eq!(a, apply(p, &x), "{} not deterministic", p.name());
            assert_eq!(a.l.len(), a.r.len());
            assert!(a.l.len() >= x.len() && a.l.len() <= x.len() + samples(2.1));
            assert!(a.l.iter().chain(&a.r).all(|v| v.is_finite()));
            let peak = a.peak();
            assert!(peak > 0.05 && peak <= 0.95, "{}: peak {peak}", p.name());
        }
    }

    #[test]
    fn none_stays_close_to_the_input() {
        let x = synth(120.0, 2.0);
        let y = apply(VoicePreset::None, &x);
        assert_eq!(y.len(), x.len());
        let dot: f64 = x.iter().zip(&y.l).map(|(a, b)| f64::from(a * b)).sum();
        let norm = |v: &[f32]| v.iter().map(|a| f64::from(a * a)).sum::<f64>().sqrt();
        let corr = dot / (norm(&x) * norm(&y.l));
        let ratio = norm(&y.l) / norm(&x);
        assert!(corr > 0.95 && (0.8..1.2).contains(&ratio), "{corr} {ratio}");
    }

    fn write_wav(path: &std::path::Path, s: &Stereo) {
        let data_len = (s.len() * 4) as u32;
        let mut b = Vec::with_capacity(44 + data_len as usize);
        b.extend(b"RIFF");
        b.extend((36 + data_len).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(SR.to_le_bytes());
        b.extend((SR * 4).to_le_bytes());
        b.extend(4u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data_len.to_le_bytes());
        for (l, r) in s.l.iter().zip(&s.r) {
            for v in [l, r] {
                b.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
        }
        std::fs::write(path, b).unwrap();
    }

    /// Writes every preset on the synthetic clip to `$ZF_AUDIO_DEMO_DIR` and prints how long a
    /// 15 s clip takes; run with `--ignored --nocapture`.
    #[test]
    #[ignore = "needs ZF_AUDIO_DEMO_DIR"]
    fn demo_wavs() {
        let Some(dir) = std::env::var_os("ZF_AUDIO_DEMO_DIR") else {
            eprintln!("ZF_AUDIO_DEMO_DIR not set; nothing written");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let x = synth(120.0, 6.0);
        for p in VoicePreset::ALL {
            write_wav(&dir.join(format!("voice_{}.wav", p.name())), &apply(p, &x));
        }
        let long = synth(120.0, 15.0);
        let t = std::time::Instant::now();
        for p in VoicePreset::ALL {
            apply(p, &long);
        }
        eprintln!("all presets on 15 s: {:?}", t.elapsed());
    }
}
