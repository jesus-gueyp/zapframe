//! zapframe's soundtrack: procedural music (`music`), voice FX presets (`voice`), earshot ambience
//! and cues, sounds triggered by the scene's events, the mixer and EBU R128 loudness with a
//! true-peak limiter. Everything works on 48 kHz stereo `f32` buffers.

pub mod earshot;
pub mod events;
pub mod io;
pub mod levels;
pub mod loudness;
pub mod music;
pub mod procedural;
pub mod recipes;
pub mod soundtrack;
pub mod voice;

/// Sample rate of every buffer.
pub const SR: u32 = 48_000;

/// A stereo buffer at [`SR`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stereo {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
}

impl Stereo {
    /// `len` samples of silence.
    pub fn silence(len: usize) -> Stereo {
        Stereo {
            l: vec![0.0; len],
            r: vec![0.0; len],
        }
    }

    /// The same mono signal in both channels.
    pub fn from_mono(m: &[f32]) -> Stereo {
        Stereo {
            l: m.to_vec(),
            r: m.to_vec(),
        }
    }

    pub fn len(&self) -> usize {
        self.l.len()
    }

    pub fn is_empty(&self) -> bool {
        self.l.is_empty()
    }

    /// Mix `src * gain` in starting at sample `at`, growing this buffer when `src` runs past its
    /// end.
    pub fn mix_in(&mut self, src: &Stereo, at: usize, gain: f32) {
        let end = at + src.len();
        if end > self.len() {
            self.l.resize(end, 0.0);
            self.r.resize(end, 0.0);
        }
        for i in 0..src.len() {
            self.l[at + i] += src.l[i] * gain;
            self.r[at + i] += src.r[i] * gain;
        }
    }

    /// Make the buffer exactly `len` samples. With `looped`, the samples past `len` (tails of
    /// sounds that run over the end) are folded back onto the start, so the end flows into the
    /// start; otherwise they are cut with a 10 ms fade.
    pub fn fit(&mut self, len: usize, looped: bool) {
        if looped && self.len() > len && len > 0 {
            for i in len..self.len() {
                let j = i % len;
                self.l[j] += self.l[i];
                self.r[j] += self.r[i];
            }
        } else if !looped && self.len() > len {
            let fade = (SR as usize / 100).min(len);
            for k in 0..fade {
                let g = (fade - k) as f32 / fade as f32;
                self.l[len - fade + k] *= g;
                self.r[len - fade + k] *= g;
            }
        }
        self.l.resize(len, 0.0);
        self.r.resize(len, 0.0);
    }

    /// Largest absolute sample value.
    pub fn peak(&self) -> f32 {
        self.l
            .iter()
            .chain(&self.r)
            .fold(0.0_f32, |m, v| m.max(v.abs()))
    }
}

/// Linear gain of a level in dB.
pub fn db_to_gain(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// Number of samples in `seconds` (rounded).
pub fn samples(seconds: f64) -> usize {
    (seconds * f64::from(SR)).round().max(0.0) as usize
}

/// Deterministic random numbers (SplitMix64): the same seed always gives the same sequence on
/// every platform.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// A generator for `seed`, kept apart from others by `stream` (e.g. one stream per voice).
    pub fn new(seed: u32, stream: u32) -> Rng {
        Rng((u64::from(seed) << 32 | u64::from(stream)) ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `[lo, hi)`.
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f64()
    }

    /// Uniform integer in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u32) -> u32 {
        (self.next_u64() % u64::from(n.max(1))) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_folds_tails_in_a_loop_and_fades_them_otherwise() {
        let mut a = Stereo::from_mono(&[1.0, 1.0, 1.0, 1.0, 0.5]);
        a.fit(4, true);
        assert_eq!(a.l, [1.5, 1.0, 1.0, 1.0]);
        let mut b = Stereo::from_mono(&vec![1.0; 1000]);
        b.fit(900, false);
        assert_eq!(b.len(), 900);
        assert!(b.l[899] < 0.01 && b.l[0] == 1.0);
    }

    #[test]
    fn rng_is_deterministic_and_streams_differ() {
        let (mut a, mut b, mut c) = (Rng::new(7, 0), Rng::new(7, 0), Rng::new(7, 1));
        let x: Vec<u64> = (0..4).map(|_| a.next_u64()).collect();
        let y: Vec<u64> = (0..4).map(|_| b.next_u64()).collect();
        assert_eq!(x, y);
        assert_ne!(x[0], c.next_u64());
        assert!((0..1000).all(|_| (0.0..1.0).contains(&a.f64())));
    }
}
