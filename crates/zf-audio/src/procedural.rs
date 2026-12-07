//! Procedural sounds: the fallback when earshot is not installed or fails (beds chosen by words in
//! the description, one-shot noise hits), and the spark crackles, which are always procedural so
//! every pop can be placed on its own.

use crate::{Rng, SR, Stereo, samples};

/// What a bed sounds like, picked from words in its description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedKind {
    Fire,
    Rain,
    Water,
    Wind,
    Room,
}

impl BedKind {
    pub fn from_words(want: &str) -> BedKind {
        let w = want.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|k| w.contains(k));
        if has(&["fire", "crackl", "campfire", "hearth", "ember"]) {
            BedKind::Fire
        } else if has(&["rain", "drizzle", "storm", "shower"]) {
            BedKind::Rain
        } else if has(&[
            "water", "river", "stream", "ocean", "sea", "wave", "lake", "brook",
        ]) {
            BedKind::Water
        } else if has(&["wind", "breeze", "gust", "air", "snow"]) {
            BedKind::Wind
        } else {
            BedKind::Room
        }
    }
}

/// One-pole lowpass coefficient for a cutoff in Hz.
fn one_pole(hz: f64) -> f32 {
    (1.0 - (-2.0 * std::f64::consts::PI * hz / f64::from(SR)).exp()) as f32
}

/// State-variable bandpass (Chamberlin), resonant.
struct Band {
    f: f32,
    q: f32,
    lo: f32,
    bp: f32,
}

impl Band {
    fn new(hz: f64, q: f64) -> Band {
        Band {
            f: (2.0 * (std::f64::consts::PI * hz / f64::from(SR)).sin()) as f32,
            q: (1.0 / q) as f32,
            lo: 0.0,
            bp: 0.0,
        }
    }

    fn step(&mut self, x: f32) -> f32 {
        self.lo += self.f * self.bp;
        let hi = x - self.lo - self.q * self.bp;
        self.bp += self.f * hi;
        self.bp
    }
}

/// Equal-power pan of a mono signal, `pan` in -1 (left) .. 1 (right).
pub fn pan(m: &[f32], pan: f32) -> Stereo {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    let (gl, gr) = (a.cos(), a.sin());
    Stereo {
        l: m.iter().map(|v| v * gl).collect(),
        r: m.iter().map(|v| v * gr).collect(),
    }
}

/// A sound resampled by `ratio` (above 1 is higher and shorter), linear interpolation.
pub fn repitch(s: &Stereo, ratio: f64) -> Stereo {
    if (ratio - 1.0).abs() < 1e-9 || s.is_empty() {
        return s.clone();
    }
    let n = ((s.len() as f64) / ratio).floor() as usize;
    let at = |ch: &[f32], x: f64| {
        let i = x.floor() as usize;
        let f = (x - i as f64) as f32;
        let a = ch[i.min(ch.len() - 1)];
        let b = ch[(i + 1).min(ch.len() - 1)];
        a + (b - a) * f
    };
    Stereo {
        l: (0..n).map(|k| at(&s.l, k as f64 * ratio)).collect(),
        r: (0..n).map(|k| at(&s.r, k as f64 * ratio)).collect(),
    }
}

/// One spark crackle: a few ms of resonant noise, mono.
pub fn crackle(rng: &mut Rng) -> Vec<f32> {
    let n = samples(rng.range(0.004, 0.018));
    let mut band = Band::new(rng.range(1500.0, 5200.0), rng.range(2.0, 6.0));
    let tau = n as f64 / 4.0;
    (0..n)
        .map(|i| {
            let env = (-(i as f64) / tau).exp() as f32;
            band.step((rng.f64() as f32 * 2.0 - 1.0) * env) * 1.6
        })
        .collect()
}

/// A water drop plop: a falling sine chirp with a click, mono.
pub fn plop(rng: &mut Rng) -> Vec<f32> {
    let n = samples(0.12);
    let (f0, f1) = (rng.range(900.0, 1300.0), rng.range(280.0, 420.0));
    let mut phase = 0.0_f64;
    (0..n)
        .map(|i| {
            let t = i as f64 / f64::from(SR);
            let f = f1 + (f0 - f1) * (-t / 0.02).exp();
            phase += 2.0 * std::f64::consts::PI * f / f64::from(SR);
            let env = (t / 0.002).min(1.0) * (-t / 0.035).exp();
            let click = if i < 48 { (rng.f64() - 0.5) * 0.6 } else { 0.0 };
            (phase.sin() * env * 0.8 + click) as f32
        })
        .collect()
}

/// A one-shot hit for a cue's description: decaying noise, dark for thuds, bright for clicks.
pub fn hit(want: &str, dur_s: f64, seed: u32) -> Stereo {
    let w = want.to_lowercase();
    let dark = [
        "thud", "boom", "door", "drum", "impact", "hit", "knock", "stomp", "rumble",
    ]
    .iter()
    .any(|k| w.contains(k));
    let mut rng = Rng::new(seed, 0x0C0E);
    let n = samples(dur_s.clamp(0.05, 10.0));
    let mut band = Band::new(if dark { 140.0 } else { 3200.0 }, 1.5);
    let tau = (n as f64 / 5.0).min(f64::from(SR) * 0.4);
    let m: Vec<f32> = (0..n)
        .map(|i| {
            let env = (-(i as f64) / tau).exp() as f32;
            band.step((rng.f64() as f32 * 2.0 - 1.0) * env) * if dark { 3.0 } else { 1.2 }
        })
        .collect();
    pan(&m, 0.0)
}

/// A bed of `len` samples. With `looped`, its end flows into its start.
pub fn bed(kind: BedKind, len: usize, seed: u32, looped: bool) -> Stereo {
    let mut out = Stereo::silence(len);
    for (c, ch) in [&mut out.l, &mut out.r].into_iter().enumerate() {
        let mut rng = Rng::new(seed, 0xBED0 + c as u32);
        let (mut lp, mut lp2, mut brown) = (0.0_f32, 0.0_f32, 0.0_f32);
        let (cut, gain) = match kind {
            BedKind::Fire => (one_pole(350.0), 0.9),
            BedKind::Rain => (one_pole(6000.0), 0.35),
            BedKind::Water => (one_pole(900.0), 0.6),
            BedKind::Wind => (one_pole(500.0), 0.8),
            BedKind::Room => (one_pole(250.0), 0.25),
        };
        let hp = one_pole(400.0);
        for (i, v) in ch.iter_mut().enumerate() {
            let white = rng.f64() as f32 * 2.0 - 1.0;
            brown = (brown + white * 0.02) * 0.998;
            let src = if kind == BedKind::Rain {
                white
            } else {
                brown * 1.5
            };
            lp += (src - lp) * cut;
            let mut x = lp;
            if kind == BedKind::Rain {
                lp2 += (lp - lp2) * hp;
                x = lp - lp2;
            }
            // Slow swell so the bed breathes; whole cycles over a loop.
            let t = i as f64 / len.max(1) as f64;
            let cycles = (len as f64 / f64::from(SR) / 6.0).round().max(1.0);
            let swell = 0.8 + 0.2 * (2.0 * std::f64::consts::PI * cycles * t + c as f64).sin();
            *v = x * gain * swell as f32;
        }
    }
    if kind == BedKind::Fire {
        let mut rng = Rng::new(seed, 0xF1BE);
        let pops = (len as f64 / f64::from(SR) * 7.0) as usize;
        for _ in 0..pops {
            let at = rng.below(len as u32) as usize;
            let p = pan(&crackle(&mut rng), rng.range(-0.5, 0.5) as f32);
            out.mix_in(&p, at, rng.range(0.2, 0.7) as f32);
        }
        out.fit(len, looped);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(s: &Stereo) -> f32 {
        (s.l.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
    }

    #[test]
    fn words_pick_the_bed() {
        assert_eq!(BedKind::from_words("Crackling campfire"), BedKind::Fire);
        assert_eq!(BedKind::from_words("steady rain on a roof"), BedKind::Rain);
        assert_eq!(BedKind::from_words("a quiet lake"), BedKind::Water);
        assert_eq!(BedKind::from_words("cold wind"), BedKind::Wind);
        assert_eq!(BedKind::from_words("night"), BedKind::Room);
    }

    #[test]
    fn beds_are_audible_bounded_and_deterministic() {
        for k in [
            BedKind::Fire,
            BedKind::Rain,
            BedKind::Water,
            BedKind::Wind,
            BedKind::Room,
        ] {
            let a = bed(k, 48_000, 1, true);
            assert_eq!(a.len(), 48_000);
            assert!(
                rms(&a) > 0.005 && a.peak() < 1.5,
                "{k:?} rms {} peak {}",
                rms(&a),
                a.peak()
            );
            assert_eq!(a, bed(k, 48_000, 1, true));
            assert_ne!(a, bed(k, 48_000, 2, true));
        }
    }

    #[test]
    fn one_shots_are_short_and_audible() {
        let mut r = Rng::new(1, 1);
        let c = crackle(&mut r);
        assert!(c.len() < samples(0.02) && c.iter().any(|v| v.abs() > 0.05));
        let p = plop(&mut r);
        assert!(p.iter().any(|v| v.abs() > 0.3));
        assert!(rms(&hit("a door thud", 0.5, 1)) > 0.005);
        assert!(rms(&hit("a click", 0.5, 1)) > 0.005);
    }

    #[test]
    fn pan_and_repitch() {
        let p = pan(&[1.0], -1.0);
        assert!((p.l[0] - 1.0).abs() < 1e-6 && p.r[0].abs() < 1e-6);
        let s = Stereo::from_mono(&vec![0.5; 1000]);
        assert_eq!(repitch(&s, 2.0).len(), 500);
        assert_eq!(repitch(&s, 1.0), s);
    }
}
