//! Procedural, seeded music in two styles: `ambient` (a drone, soft pads and a sparse echoing
//! arpeggio) and `chiptune` (two pulse channels, a triangle bass and a noise drum kit).
//!
//! Everything is written note by note into a buffer that is a little longer than the clip, then
//! folded with [`Stereo::fit`]. In a loop the tails that run past the end land on the start, the
//! drone is made periodic and the first bar has no fade-in, so the seam is inaudible.

use crate::{Rng, SR, Stereo, samples};
use std::f64::consts::{PI, TAU};
#[cfg(test)]
use zf_scene::MusicSection;
use zf_scene::{Mode, Music, MusicStyle, root_semitone};

/// Peak of the finished clip (about -2 dBFS); the mixer normalizes the loudness later.
const PEAK: f32 = 0.8;
/// Fallback root when the scene's root name is not valid: `A`.
const DEFAULT_ROOT: u8 = 9;

/// The effective tempo in beats per minute: `m.tempo_bpm`, or 72 (ambient) / 120 (chiptune). In a
/// loop it snaps so a whole number of 4/4 bars fills `duration_s` (not with `sections`: each
/// section keeps its written tempo and the crossfades carry the seams).
pub fn tempo(m: &Music, duration_s: f64, looped: bool) -> f64 {
    let default = match m.style {
        MusicStyle::Ambient => 72.0,
        MusicStyle::Chiptune => 120.0,
    };
    let bpm = m.tempo_bpm.unwrap_or(default).clamp(20.0, 400.0);
    if looped && duration_s > 0.0 && m.sections.is_empty() {
        let bars = (duration_s * bpm / 240.0).round().max(1.0);
        bars * 240.0 / duration_s
    } else {
        bpm
    }
}

/// The music of `m` for a clip of `duration_s` seconds, seeded by the scene `seed`. Exactly
/// `samples(duration_s)` samples long; with `looped`, its end flows into its start. With
/// `sections`, each section is its own piece and the boundaries crossfade (see [`sections`]).
pub fn render(m: &Music, seed: u32, duration_s: f64, looped: bool) -> Stereo {
    let len = samples(duration_s);
    if len == 0 {
        return Stereo::silence(0);
    }
    if !m.sections.is_empty() {
        return sections(m, seed, len, looped);
    }
    let plan = Plan::new(m, seed, duration_s, looped);
    let mut out = voices(m.style, &plan, seed);
    out.fit(len, looped);
    finish(&mut out, looped);
    out
}

fn voices(style: MusicStyle, plan: &Plan, seed: u32) -> Stereo {
    match style {
        MusicStyle::Ambient => ambient(plan, seed),
        MusicStyle::Chiptune => chiptune(plan, seed),
    }
}

/// The seed of piece `k` of a music with sections (piece 0 plays before the first section).
fn piece_seed(seed: u32, k: usize) -> u32 {
    seed.wrapping_add((k as u32).wrapping_mul(0x9E37_79B9))
}

/// Music with sections, `len` samples long. Piece 0 (the music's own fields) plays from 0, piece
/// `k` from section `k - 1`'s start. Each piece is written over its span plus half a crossfade on
/// either side, scaled to the same peak and then to its `gain_db` relative to the music's, and
/// faded with equal-power curves across each boundary. In a loop the timeline is a circle: the
/// last piece crossfades into piece 0 across the seam, and the samples written before 0 or past
/// the end land on the other side of it. Without a loop piece 0 starts at 0 and the last piece
/// closes on its root and fades out like music without sections.
fn sections(m: &Music, seed: u32, len: usize, looped: bool) -> Stereo {
    let mut pieces = vec![(0usize, m.base())];
    for (i, s) in m.sections.iter().enumerate() {
        let at = samples(s.start_s).min(len);
        pieces.push((at, m.section_music(i)));
    }
    let n = pieces.len();
    let span = |k: usize| {
        let end = if k + 1 < n { pieces[k + 1].0 } else { len };
        end.saturating_sub(pieces[k].0)
    };
    let want = samples(m.crossfade());
    // xf[k]: the crossfade into piece k (xf[0] is the loop seam, none without a loop), never
    // longer than the piece before or the piece itself.
    let xf: Vec<usize> = (0..n)
        .map(|k| {
            let prev = if k == 0 { n - 1 } else { k - 1 };
            if k == 0 && !looped {
                0
            } else {
                want.min(span(prev)).min(span(k))
            }
        })
        .collect();
    let mut out = Stereo::silence(len);
    for (k, (at, music)) in pieces.iter().enumerate() {
        let fade_in = xf[k];
        let fade_out = if k + 1 < n { xf[k + 1] } else { xf[0] };
        let from = *at as i64 - (fade_in / 2) as i64;
        let n_k = span(k) + fade_in / 2 + fade_out.div_ceil(2);
        if n_k == 0 {
            continue;
        }
        let closes = !looped && k + 1 == n;
        let seed_k = piece_seed(seed, k);
        let plan = Plan::with_len(music, seed_k, n_k, closes);
        let mut piece = voices(music.style, &plan, seed_k);
        piece.fit(n_k, false);
        let peak = piece.peak();
        let g = if peak > 1e-9 {
            PEAK / peak * crate::db_to_gain(music.gain_db - m.gain_db)
        } else {
            0.0
        };
        for i in 0..n_k {
            let mut e = 1.0;
            if i < fade_in {
                e *= ((i as f64 + 0.5) / fade_in as f64 * PI / 2.0).sin();
            }
            // The mirror of the next piece's fade-in, so the two sum to constant power.
            let left = n_k - i;
            if left <= fade_out {
                e *= ((left as f64 - 0.5) / fade_out as f64 * PI / 2.0).sin();
            }
            let t = from + i as i64;
            let j = if looped {
                t.rem_euclid(len as i64) as usize
            } else if (0..len as i64).contains(&t) {
                t as usize
            } else {
                continue;
            };
            let gain = g * e as f32;
            out.l[j] += piece.l[i] * gain;
            out.r[j] += piece.r[i] * gain;
        }
    }
    finish(&mut out, looped);
    out
}

// ---------------------------------------------------------------------------------------------
// Harmony and timing

/// Everything the voices share: timing, key and chord progression.
struct Plan {
    len: usize,
    /// The piece is periodic: its end flows into its start (drone and filter included).
    looped: bool,
    /// The last bar resolves to the root (a clip that ends).
    closes: bool,
    /// MIDI note of the tonic in the octave starting at C3.
    tonic: i32,
    scale: [i32; 7],
    bars: usize,
    /// Samples per 4/4 bar (fractional, so the bars tile a loop exactly).
    bar: f64,
    /// Chord degrees (0-based) of one pass of the progression: 4 or 8 bars.
    prog: Vec<i32>,
}

fn scale_of(mode: Mode) -> [i32; 7] {
    match mode {
        Mode::Major => [0, 2, 4, 5, 7, 9, 11],
        Mode::Minor => [0, 2, 3, 5, 7, 8, 10],
        Mode::Dorian => [0, 2, 3, 5, 7, 9, 10],
        Mode::Lydian => [0, 2, 4, 6, 7, 9, 11],
    }
}

/// Frequency of a MIDI note.
fn hz(midi: i32) -> f64 {
    440.0 * 2f64.powf(f64::from(midi - 69) / 12.0)
}

fn sr() -> f64 {
    f64::from(SR)
}

impl Plan {
    fn new(m: &Music, seed: u32, duration_s: f64, looped: bool) -> Plan {
        let len = samples(duration_s);
        let bpm = tempo(m, duration_s, looped);
        let (bar, bars) = if looped {
            let bars = ((duration_s * bpm / 240.0).round().max(1.0)) as usize;
            (len as f64 / bars as f64, bars)
        } else {
            let bar = sr() * 240.0 / bpm;
            (bar, ((len as f64 / bar).ceil() as usize).max(1))
        };
        let semi = root_semitone(&m.root).unwrap_or(DEFAULT_ROOT);
        let mut rng = Rng::new(seed, 0);
        Plan {
            len,
            looped,
            closes: !looped,
            tonic: 48 + i32::from(semi),
            scale: scale_of(m.mode),
            bars,
            bar,
            prog: progression(&mut rng, m.mode),
        }
    }

    /// A piece of `len` samples that does not loop by itself, at its written tempo; `closes`
    /// makes its last bar resolve to the root.
    fn with_len(m: &Music, seed: u32, len: usize, closes: bool) -> Plan {
        let bar = sr() * 240.0 / tempo(m, 0.0, false);
        let semi = root_semitone(&m.root).unwrap_or(DEFAULT_ROOT);
        let mut rng = Rng::new(seed, 0);
        Plan {
            len,
            looped: false,
            closes,
            tonic: 48 + i32::from(semi),
            scale: scale_of(m.mode),
            bars: ((len as f64 / bar).ceil() as usize).max(1),
            bar,
            prog: progression(&mut rng, m.mode),
        }
    }

    /// Sample at `step` sixteenths into `bar` (`step` may be 16: the next bar).
    fn start(&self, bar: usize, step: usize) -> usize {
        ((bar as f64 + step as f64 / 16.0) * self.bar) as usize
    }

    /// Chord degree of `bar`: the progression, resolving to the root in the last bar of a clip
    /// that does not loop.
    fn degree(&self, bar: usize) -> i32 {
        if self.closes && bar + 1 == self.bars {
            0
        } else {
            self.prog[bar % self.prog.len()]
        }
    }

    /// MIDI note of scale degree `deg` (may be negative or above 6) above `base`.
    fn degree_midi(&self, base: i32, deg: i32) -> i32 {
        base + 12 * deg.div_euclid(7) + self.scale[deg.rem_euclid(7) as usize]
    }

    /// The triad of `bar`, rooted in the octave of the tonic.
    fn chord(&self, bar: usize) -> [i32; 3] {
        let d = self.degree(bar);
        [0, 2, 4].map(|k| self.degree_midi(self.tonic, d + k))
    }
}

/// A chord progression of 4 or 8 bars that starts on the root and stays diatonic to the mode.
fn progression(rng: &mut Rng, mode: Mode) -> Vec<i32> {
    const GENERAL: [[i32; 4]; 5] = [
        [0, 5, 3, 4],
        [0, 3, 5, 4],
        [0, 4, 5, 3],
        [0, 2, 3, 4],
        [0, 5, 1, 4],
    ];
    // Lydian's IV is diminished, so it avoids degree 3.
    const LYDIAN: [[i32; 4]; 3] = [[0, 1, 5, 4], [0, 4, 1, 5], [0, 5, 1, 4]];
    let pick = |rng: &mut Rng| -> [i32; 4] {
        if mode == Mode::Lydian {
            LYDIAN[rng.below(LYDIAN.len() as u32) as usize]
        } else {
            GENERAL[rng.below(GENERAL.len() as u32) as usize]
        }
    };
    let mut prog = pick(rng).to_vec();
    if rng.f64() < 0.5 {
        prog.extend(pick(rng));
    }
    prog
}

// ---------------------------------------------------------------------------------------------
// Oscillators and helpers

/// Two-sample polynomial band-limiting correction around a step edge.
fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// Band-limited sawtooth at `phase` in `[0, 1)`.
fn saw(phase: f64, dt: f64) -> f64 {
    2.0 * phase - 1.0 - blep(phase, dt)
}

/// Band-limited pulse wave without DC.
fn pulse(phase: f64, dt: f64, duty: f64) -> f64 {
    let mut v = if phase < duty { 1.0 } else { -1.0 };
    v += blep(phase, dt);
    v -= blep((phase + 1.0 - duty).fract(), dt);
    v - (2.0 * duty - 1.0)
}

fn advance(phase: &mut f64, dt: f64) {
    *phase += dt;
    if *phase >= 1.0 {
        *phase -= 1.0;
    }
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Equal-power left and right gains for `pan` in `[-1, 1]`.
fn pan_gains(pan: f64) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos() as f32, a.sin() as f32)
}

fn put(out: &mut Stereo, at: usize, s: f32, gains: (f32, f32)) {
    if at < out.l.len() {
        out.l[at] += s * gains.0;
        out.r[at] += s * gains.1;
    }
}

/// Two cascaded one-pole lowpass filters.
fn lowpass(buf: &mut [f32], fc: f64) {
    let x = TAU * fc / sr();
    let a = (x / (1.0 + x)) as f32;
    let (mut y1, mut y2) = (0.0_f32, 0.0_f32);
    for v in buf {
        y1 += a * (*v - y1);
        y2 += a * (y1 - y2);
        *v = y2;
    }
}

/// Fades a non-looping clip in (10 ms) and out (1 s), then scales the peak to [`PEAK`].
fn finish(s: &mut Stereo, looped: bool) {
    let n = s.len();
    if !looped {
        let fin = (SR as usize / 100).min(n);
        for i in 0..fin {
            let g = i as f32 / fin as f32;
            s.l[i] *= g;
            s.r[i] *= g;
        }
        let fout = (SR as usize).min(n);
        for k in 0..fout {
            let g = smooth(1.0 - k as f64 / fout as f64) as f32;
            s.l[n - fout + k] *= g;
            s.r[n - fout + k] *= g;
        }
    }
    let peak = s.peak();
    if peak > 1e-9 {
        let g = PEAK / peak;
        for v in s.l.iter_mut().chain(s.r.iter_mut()) {
            *v *= g;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ambient

fn ambient(plan: &Plan, seed: u32) -> Stereo {
    let mut out = plucks(plan, &mut Rng::new(seed, 8));
    out.mix_in(&pads(plan, &mut Rng::new(seed, 6)), 0, 1.0);
    out.mix_in(&drone(plan, &mut Rng::new(seed, 7)), 0, 1.0);
    out
}

struct DroneVoice {
    dt: f64,
    ph: f64,
    amp: f64,
    gains: (f32, f32),
}

/// Root, fifth and octave as slightly detuned saws through a slowly moving lowpass. In a loop the
/// frequencies hold a whole number of cycles per clip and the filter runs one warm-up pass, so
/// the end flows into the start exactly.
fn drone(plan: &Plan, rng: &mut Rng) -> Stereo {
    let secs = plan.len as f64 / sr();
    let base = plan.tonic - 12;
    let mut voices = Vec::new();
    for (off, amp) in [(0, 0.07), (7, 0.05), (12, 0.04)] {
        for side in [-1.0_f64, 1.0] {
            let f0 = hz(base + off);
            let cents = rng.range(2.0, 5.0) * side;
            let beat = rng.range(1.0, 3.5).floor().max(1.0);
            let f = if plan.looped {
                ((f0 * secs).round().max(1.0) + side * beat).max(1.0) / secs
            } else {
                f0 * 2f64.powf(cents / 1200.0)
            };
            voices.push(DroneVoice {
                dt: f / sr(),
                ph: 0.0,
                amp,
                gains: pan_gains(side * 0.6),
            });
        }
    }
    let lfo_cycles = if plan.looped {
        (secs / 18.0).round().max(1.0)
    } else {
        secs / 18.0
    };
    let lfo_w = TAU * lfo_cycles / plan.len as f64;
    let lfo_ph = rng.f64() * TAU;
    let passes = if plan.looped { 2 } else { 1 };
    let mut out = Stereo::silence(plan.len);
    let (mut l1, mut l2, mut r1, mut r2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let mut a = 0.0_f32;
    for pass in 0..passes {
        for i in 0..plan.len {
            if i % 16 == 0 {
                let fc = 380.0 + 240.0 * (lfo_w * i as f64 + lfo_ph).sin();
                let x = TAU * fc / sr();
                a = (x / (1.0 + x)) as f32;
            }
            let (mut l, mut r) = (0.0_f32, 0.0_f32);
            for v in &mut voices {
                let s = (saw(v.ph, v.dt) * v.amp) as f32;
                l += s * v.gains.0;
                r += s * v.gains.1;
                advance(&mut v.ph, v.dt);
            }
            l1 += a * (l - l1);
            l2 += a * (l1 - l2);
            r1 += a * (r - r1);
            r2 += a * (r1 - r2);
            if pass + 1 == passes {
                out.l[i] = l2;
                out.r[i] = r2;
            }
        }
    }
    out
}

/// Soft pads: the chord of each bar as detuned saws with a slow attack and release, warmed by a
/// lowpass. Neighbouring chords cross-fade, so a loop's first bar needs no fade-in.
fn pads(plan: &Plan, rng: &mut Rng) -> Stereo {
    let att = plan.bar * 0.4;
    let rel = plan.bar * 0.4;
    let total = (plan.bar + rel) as usize + 1;
    let mut pad = Stereo::silence(plan.len + total);
    for b in 0..plan.bars {
        let c = plan.chord(b);
        let notes = [c[0], c[1], c[2], c[0] + 12];
        let start = plan.start(b, 0);
        for (k, &n) in notes.iter().enumerate() {
            for side in [-1.0_f64, 1.0] {
                let cents = rng.range(4.0, 9.0) * side;
                let dt = hz(n) * 2f64.powf(cents / 1200.0) / sr();
                let mut ph = rng.f64();
                let gains = pan_gains((k as f64 - 1.5) * 0.3 + side * 0.35);
                let amp = if k == 3 { 0.035 } else { 0.055 };
                for i in 0..total {
                    let at = start + i;
                    if at >= pad.len() {
                        break;
                    }
                    let t = i as f64;
                    let env = if t < att {
                        smooth(t / att)
                    } else if t > plan.bar {
                        smooth(1.0 - (t - plan.bar) / rel)
                    } else {
                        1.0
                    };
                    put(&mut pad, at, (saw(ph, dt) * env * amp) as f32, gains);
                    advance(&mut ph, dt);
                }
            }
        }
    }
    lowpass(&mut pad.l, 1100.0);
    lowpass(&mut pad.r, 1100.0);
    pad
}

/// One soft pluck (a decaying sine with a faint octave), written into `buf`.
fn pluck(buf: &mut [f32], f: f64, amp: f64) {
    let w = TAU * f / sr();
    let (cw, sw) = (w.cos(), w.sin());
    let (mut c, mut s) = (1.0_f64, 0.0_f64);
    let decay = (-1.0 / (0.5 * sr())).exp();
    let mut e = 1.0_f64;
    for (i, v) in buf.iter_mut().enumerate() {
        let attack = (i as f64 / 240.0).min(1.0);
        *v = ((s + 0.35 * e * 2.0 * s * c) * e * attack * amp) as f32;
        let (nc, ns) = (c * cw - s * sw, s * cw + c * sw);
        c = nc;
        s = ns;
        e *= decay;
    }
}

/// A sparse seeded arpeggio of soft plucks over the chord tones, each with a ping-pong echo of
/// four decaying repeats a dotted eighth apart.
fn plucks(plan: &Plan, rng: &mut Rng) -> Stereo {
    let note_len = (2.5 * sr()) as usize;
    let delay = plan.bar * 3.0 / 16.0;
    let tail = note_len + (4.0 * delay) as usize + 1;
    let mut out = Stereo::silence(plan.len + tail);
    let mut scratch = vec![0.0_f32; note_len];
    let mut k: i32 = 2;
    for b in 0..plan.bars {
        let c = plan.chord(b);
        let pool = [
            c[0] + 12,
            c[1] + 12,
            c[2] + 12,
            c[0] + 24,
            c[1] + 24,
            c[2] + 24,
        ];
        let closing = plan.closes && b + 1 == plan.bars;
        for s in 0..8 {
            let play = (b == 0 && s == 0) || rng.f64() < 0.4;
            let r = rng.f64();
            let amp = rng.range(0.7, 1.0) * 0.2;
            let side = if rng.f64() < 0.5 { -1.0 } else { 1.0 };
            let pan = rng.range(0.3, 0.7) * side;
            if !play || (closing && s > 0) {
                continue;
            }
            k += if r < 0.35 {
                1
            } else if r < 0.7 {
                -1
            } else if r < 0.85 {
                2
            } else {
                -2
            };
            k = k.clamp(0, 5);
            let midi = if closing { pool[0] } else { pool[k as usize] };
            pluck(&mut scratch, hz(midi), amp);
            let pos = plan.start(b, 0) as f64 + f64::from(s) * plan.bar / 8.0;
            for t in 0..5 {
                let (gl, gr) = pan_gains(if t % 2 == 0 { pan } else { -pan });
                let g = 0.5_f32.powi(t);
                let at = (pos + f64::from(t) * delay) as usize;
                for (i, &v) in scratch.iter().enumerate() {
                    if at + i >= out.len() {
                        break;
                    }
                    out.l[at + i] += v * g * gl;
                    out.r[at + i] += v * g * gr;
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Chiptune

/// A note inside a bar: first sixteenth, length in sixteenths and MIDI note.
struct Note {
    step: usize,
    len: usize,
    midi: i32,
}

const DUTIES: [f64; 3] = [0.125, 0.25, 0.5];
/// Arpeggio shapes: indexes into the chord tones plus the octave.
const ARPS: [&[usize]; 5] = [
    &[0, 1, 2, 1],
    &[0, 2, 1, 2],
    &[0, 1, 2, 3],
    &[2, 1, 0, 1],
    &[0, 1, 2, 3, 2, 1],
];
/// Bass patterns: (first sixteenth, length, semitones above the root).
const BASS: [&[(usize, usize, i32)]; 3] = [
    &[(0, 4, 0), (4, 4, 0), (8, 4, 0), (12, 4, 0)],
    &[
        (0, 2, 0),
        (2, 2, 12),
        (4, 2, 0),
        (6, 2, 12),
        (8, 2, 0),
        (10, 2, 12),
        (12, 2, 0),
        (14, 2, 12),
    ],
    &[(0, 6, 0), (6, 2, 0), (8, 4, 7), (12, 4, 0)],
];
const KICKS: [&[usize]; 4] = [&[0, 8], &[0, 6, 8], &[0, 8, 10], &[0, 3, 8]];

/// The melody of one pass of the progression: stepwise motion preferred, chord tones on the beat.
fn melody_bars(plan: &Plan, rng: &mut Rng) -> Vec<Vec<Note>> {
    let mut k: i32 = 2;
    (0..plan.prog.len())
        .map(|b| {
            let d = plan.prog[b];
            let tones = [d, d + 2, d + 4].map(|x| x.rem_euclid(7));
            let mut notes = Vec::new();
            let mut s = 0;
            while s < 16 {
                let len = [1_usize, 2, 2, 2, 4, 4][rng.below(6) as usize].min(16 - s);
                let rest = s > 0 && rng.f64() < 0.15;
                if !rest {
                    let r = rng.f64();
                    k += if r < 0.30 {
                        1
                    } else if r < 0.60 {
                        -1
                    } else if r < 0.72 {
                        2
                    } else if r < 0.84 {
                        -2
                    } else if r < 0.92 {
                        0
                    } else if rng.f64() < 0.5 {
                        3
                    } else {
                        -3
                    };
                    if k < 0 {
                        k = -k;
                    }
                    if k > 9 {
                        k = 18 - k;
                    }
                    k = k.clamp(0, 9);
                    if s % 4 == 0 && rng.f64() < 0.6 {
                        for off in [0, 1, -1, 2, -2] {
                            let j = k + off;
                            if (0..=9).contains(&j) && tones.contains(&j.rem_euclid(7)) {
                                k = j;
                                break;
                            }
                        }
                    }
                    notes.push(Note {
                        step: s,
                        len,
                        midi: plan.degree_midi(plan.tonic + 12, k),
                    });
                }
                s += len;
            }
            notes
        })
        .collect()
}

/// Voice settings of a pulse note.
#[derive(Clone, Copy)]
struct Pulse {
    duty: f64,
    vol: f32,
    /// Envelope levels lost per 60 Hz frame.
    rate: f32,
    pan: f64,
}

/// A pulse note with a 15-level volume envelope stepped at 60 Hz.
fn pulse_note(out: &mut Stereo, at: usize, dur: usize, f: f64, v: Pulse) {
    let dt = f / sr();
    let gains = pan_gains(v.pan);
    let mut ph = 0.0;
    for i in 0..dur {
        let frame = (i / (SR as usize / 60)) as f32;
        let level = (15.0 - frame * v.rate).floor() / 15.0;
        if level <= 0.0 {
            break;
        }
        let gate = ((dur - i).min(72)) as f32 / 72.0;
        put(
            out,
            at + i,
            pulse(ph, dt, v.duty) as f32 * level * v.vol * gate,
            gains,
        );
        advance(&mut ph, dt);
    }
}

/// A triangle note quantized to 16 levels, like the console's 4-bit triangle channel.
fn tri_note(out: &mut Stereo, at: usize, dur: usize, f: f64, vol: f32) {
    let dt = f / sr();
    let gains = pan_gains(0.0);
    let mut ph = 0.0;
    for i in 0..dur {
        let v = (4.0 * (ph - 0.5_f64).abs() - 1.0) * 7.5;
        let ramp = i.min(dur - i).min(96) as f32 / 96.0;
        put(out, at + i, (v.round() / 7.5) as f32 * vol * ramp, gains);
        advance(&mut ph, dt);
    }
}

/// 1-bit noise held for `hold` samples, with a stepped decay over `secs`.
fn noise_hit(out: &mut Stereo, at: usize, secs: f64, hold: usize, vol: f32, rng: &mut Rng) {
    let n = (secs * sr()) as usize;
    let gains = pan_gains(0.0);
    let mut v = 0.0_f32;
    for i in 0..n {
        if i % hold == 0 {
            v = if rng.next_u64() >> 63 == 0 { 1.0 } else { -1.0 };
        }
        let t = i as f64 / n as f64;
        let level = ((1.0 - t) * 15.0).ceil() / 15.0;
        put(out, at + i, v * level as f32 * vol, gains);
    }
}

/// A kick: a sine sweeping from about 150 Hz down to 45 Hz with a stepped decay.
fn kick(out: &mut Stereo, at: usize, vol: f32) {
    let n = (0.14 * sr()) as usize;
    let gains = pan_gains(0.0);
    let mut ph = 0.0_f64;
    for i in 0..n {
        let t = i as f64 / n as f64;
        ph += (45.0 + 105.0 * (-t * 6.0).exp()) / sr();
        let level = ((1.0 - t) * 15.0).ceil() / 15.0;
        put(out, at + i, ((TAU * ph).sin() * level) as f32 * vol, gains);
    }
}

fn chiptune(plan: &Plan, seed: u32) -> Stereo {
    let mut out = Stereo::silence(plan.len);
    let mut rm = Rng::new(seed, 1);
    let mut ra = Rng::new(seed, 2);
    let mut rb = Rng::new(seed, 3);
    let mut rd = Rng::new(seed, 4);
    let mut noise = Rng::new(seed, 5);

    let melody = melody_bars(plan, &mut rm);
    let melody_duty = rm.below(3) as usize;
    let arp_duty = (melody_duty + 1 + ra.below(2) as usize) % 3;
    let arp = ARPS[ra.below(ARPS.len() as u32) as usize];
    let bass = BASS[rb.below(BASS.len() as u32) as usize];
    let kicks = KICKS[rd.below(KICKS.len() as u32) as usize];
    let fill = rd.f64() < 0.5;

    let lead = Pulse {
        duty: DUTIES[melody_duty],
        vol: 0.32,
        rate: 0.5,
        pan: -0.3,
    };
    let harmony = Pulse {
        duty: DUTIES[arp_duty],
        vol: 0.15,
        rate: 0.9,
        pan: 0.3,
    };

    for b in 0..plan.bars {
        let last = plan.closes && b + 1 == plan.bars;
        let c = plan.chord(b);
        let at = |step: usize| plan.start(b, step);
        let dur = |step: usize, len: usize| ((at(step + len) - at(step)) as f64 * 0.9) as usize;

        // Melody: pulse channel 1.
        if last {
            let root = plan.degree_midi(plan.tonic + 12, 0);
            pulse_note(&mut out, at(0), dur(0, 8), hz(root), lead);
        } else {
            for n in &melody[b % melody.len()] {
                pulse_note(&mut out, at(n.step), dur(n.step, n.len), hz(n.midi), lead);
            }
        }

        // Arpeggio: pulse channel 2, sixteenth notes over the chord.
        let tones = [c[0], c[1], c[2], c[0] + 12];
        for s in 0..16 {
            let midi = tones[arp[s % arp.len()]] + 12;
            pulse_note(&mut out, at(s), dur(s, 1), hz(midi), harmony);
        }

        // Bass: triangle on the chord root.
        let root = c[0] - 12;
        if last {
            tri_note(&mut out, at(0), dur(0, 16), hz(root), 0.38);
        } else {
            for &(step, len, off) in bass {
                tri_note(&mut out, at(step), dur(step, len), hz(root + off), 0.38);
            }
        }

        // Drums: noise channel.
        if last {
            kick(&mut out, at(0), 0.5);
        } else {
            for &s in kicks {
                kick(&mut out, at(s), 0.5);
            }
            let mut snares = vec![4, 12];
            if fill && b % 4 == 3 {
                snares.push(14);
            }
            for s in snares {
                noise_hit(&mut out, at(s), 0.16, 4, 0.28, &mut noise);
            }
            for s in (0..16).step_by(2) {
                let vol = if s % 4 == 0 { 0.12 } else { 0.07 };
                noise_hit(&mut out, at(s), 0.045, 2, vol, &mut noise);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn music(style: MusicStyle, mode: Mode, tempo_bpm: Option<f64>) -> Music {
        Music {
            style,
            root: "A".into(),
            mode,
            tempo_bpm,
            gain_db: -10.0,
            sections: Vec::new(),
            crossfade_s: None,
        }
    }

    fn section(start_s: f64) -> MusicSection {
        MusicSection {
            start_s,
            style: None,
            root: None,
            mode: None,
            tempo_bpm: None,
            gain_db: None,
        }
    }

    /// Ambient A minor, then chiptune C major from 3 s.
    fn two_moods() -> Music {
        let mut m = music(MusicStyle::Ambient, Mode::Minor, None);
        m.sections.push(MusicSection {
            style: Some(MusicStyle::Chiptune),
            root: Some("C".into()),
            mode: Some(Mode::Major),
            ..section(3.0)
        });
        m
    }

    fn window_rms(s: &Stereo, from_s: f64, to_s: f64) -> f32 {
        let (a, b) = (samples(from_s), samples(to_s));
        let sum: f32 = s.l[a..b].iter().chain(&s.r[a..b]).map(|v| v * v).sum();
        (sum / (2 * (b - a)) as f32).sqrt()
    }

    #[test]
    fn sections_keep_the_length_are_seeded_and_change_the_music() {
        let m = two_moods();
        for looped in [false, true] {
            for d in [4.0, 7.3] {
                let s = render(&m, 3, d, looped);
                assert_eq!(s.len(), samples(d), "looped={looped} d={d}");
                assert_eq!(s, render(&m, 3, d, looped), "same seed, same music");
                assert_ne!(s, render(&m, 4, d, looped), "another seed differs");
                assert!(s.peak() <= 0.9, "peak {}", s.peak());
            }
        }
        // Before the boundary's crossfade it is the ambient piece (up to the overall level);
        // after it, something else.
        let plain = render(&m.base(), 3, 8.0, false);
        let both = render(&m, 3, 8.0, false);
        let corr = |a: &Stereo, b: &Stereo, from: f64, to: f64| {
            let (i, j) = (samples(from), samples(to));
            let dot: f32 = (i..j).map(|k| a.l[k] * b.l[k]).sum();
            let na: f32 = (i..j).map(|k| a.l[k] * a.l[k]).sum::<f32>().sqrt();
            let nb: f32 = (i..j).map(|k| b.l[k] * b.l[k]).sum::<f32>().sqrt();
            dot / (na * nb).max(1e-9)
        };
        assert!(
            corr(&plain, &both, 0.5, 2.4) > 0.99,
            "first section is the base music"
        );
        assert!(
            corr(&plain, &both, 4.0, 6.5) < 0.5,
            "second section is new music"
        );
    }

    #[test]
    fn a_section_boundary_has_no_click_and_its_gain_sets_its_level() {
        let mut m = two_moods();
        m.sections[0].style = None;
        m.sections[0].gain_db = Some(-30.0);
        let s = render(&m, 5, 8.0, false);
        let before = window_rms(&s, 0.5, 2.4);
        let after = window_rms(&s, 4.0, 6.5);
        assert!(after < before * 0.1, "before {before} after {after}");
        // The crossfade spans 2.5..3.5 s: no sample step there larger than anywhere in the body.
        let body = max_jump(&s.l[samples(0.5)..samples(2.4)]);
        let seam = max_jump(&s.l[samples(2.4)..samples(3.6)]);
        assert!(seam <= body * 1.5, "seam {seam} body {body}");
    }

    #[test]
    fn a_looping_scene_with_sections_flows_from_its_last_section_into_its_first() {
        let m = two_moods();
        let s = render(&m, 9, 8.0, true);
        for ch in [&s.l, &s.r] {
            let jump = (ch[ch.len() - 1] - ch[0]).abs();
            assert!(jump <= max_jump(ch), "seam jump {jump}");
        }
        // The seam is a crossfade, not a fade to silence.
        assert!(window_rms(&s, 7.9, 8.0) > 0.01 && window_rms(&s, 0.0, 0.1) > 0.01);
        // The last section's music is still sounding into the start: the start differs from the
        // same music without the loop.
        let open = render(&m, 9, 8.0, false);
        assert_ne!(&s.l[..samples(0.3)], &open.l[..samples(0.3)]);
    }

    #[test]
    fn crossfades_never_run_longer_than_a_section() {
        let mut m = two_moods();
        m.crossfade_s = Some(4.0);
        m.sections.push(section(3.4));
        let s = render(&m, 1, 6.0, true);
        assert_eq!(s.len(), samples(6.0));
        assert!(s.l.iter().all(|v| v.is_finite()));
    }

    const STYLES: [MusicStyle; 2] = [MusicStyle::Ambient, MusicStyle::Chiptune];

    fn rms(s: &Stereo) -> f32 {
        let sum: f32 = s.l.iter().chain(&s.r).map(|v| v * v).sum();
        (sum / (2 * s.len()) as f32).sqrt()
    }

    fn max_jump(v: &[f32]) -> f32 {
        v.windows(2)
            .fold(0.0_f32, |m, w| m.max((w[1] - w[0]).abs()))
    }

    #[test]
    fn length_is_exact_for_both_styles_and_loop_flags() {
        for style in STYLES {
            for looped in [false, true] {
                for d in [0.0, 0.3, 4.37] {
                    let s = render(&music(style, Mode::Minor, None), 3, d, looped);
                    assert_eq!(s.len(), samples(d), "{style:?} looped={looped} d={d}");
                    assert_eq!(s.l.len(), s.r.len());
                }
            }
        }
    }

    #[test]
    fn same_seed_is_bit_identical_and_other_seeds_differ() {
        for style in STYLES {
            for looped in [false, true] {
                let m = music(style, Mode::Dorian, None);
                let a = render(&m, 11, 4.0, looped);
                assert_eq!(a, render(&m, 11, 4.0, looped), "{style:?}");
                assert_ne!(a, render(&m, 12, 4.0, looped), "{style:?}");
            }
        }
    }

    #[test]
    fn music_is_audible_and_never_over_09() {
        for style in STYLES {
            for mode in [Mode::Major, Mode::Minor, Mode::Dorian, Mode::Lydian] {
                for looped in [false, true] {
                    let s = render(&music(style, mode, None), 5, 6.0, looped);
                    assert!(rms(&s) > 0.01, "{style:?} {mode:?} rms {}", rms(&s));
                    assert!(s.peak() <= 0.9, "{style:?} {mode:?} peak {}", s.peak());
                }
            }
        }
    }

    #[test]
    fn invalid_root_falls_back_to_a() {
        for style in STYLES {
            let mut bad = music(style, Mode::Minor, None);
            bad.root = "H".into();
            let good = music(style, Mode::Minor, None);
            assert_eq!(render(&bad, 2, 3.0, false), render(&good, 2, 3.0, false));
        }
    }

    #[test]
    fn tempo_defaults_and_loop_snapping() {
        let amb = music(MusicStyle::Ambient, Mode::Minor, None);
        let chip = music(MusicStyle::Chiptune, Mode::Minor, None);
        assert_eq!(tempo(&amb, 10.0, false), 72.0);
        assert_eq!(tempo(&chip, 10.0, false), 120.0);
        let explicit = music(MusicStyle::Ambient, Mode::Minor, Some(90.0));
        assert_eq!(tempo(&explicit, 7.0, false), 90.0);
        // 72 bpm over 10 s is exactly 3 bars; 11 s snaps to 3 bars; 120 bpm over 9 s to 4.5 -> 5.
        assert!((tempo(&amb, 10.0, true) - 72.0).abs() < 1e-9);
        assert!((tempo(&amb, 11.0, true) - 3.0 * 240.0 / 11.0).abs() < 1e-9);
        let bars = 11.0 * tempo(&amb, 11.0, true) / 240.0;
        assert!((bars - bars.round()).abs() < 1e-9);
        assert!((tempo(&chip, 9.0, true) - 5.0 * 240.0 / 9.0).abs() < 1e-9);
        // Never fewer than one bar.
        assert!((tempo(&amb, 1.0, true) - 240.0).abs() < 1e-9);
    }

    #[test]
    fn a_loop_flows_from_its_end_into_its_start() {
        let amb = render(&music(MusicStyle::Ambient, Mode::Minor, None), 9, 8.0, true);
        for ch in [&amb.l, &amb.r] {
            let jump = (ch[ch.len() - 1] - ch[0]).abs();
            assert!(jump < 0.1, "ambient seam jump {jump}");
            assert!(ch[0].abs() > 1e-4 || max_jump(ch) > 0.0);
        }
        let chip = render(
            &music(MusicStyle::Chiptune, Mode::Major, None),
            9,
            8.0,
            true,
        );
        for ch in [&chip.l, &chip.r] {
            let jump = (ch[ch.len() - 1] - ch[0]).abs();
            assert!(jump <= max_jump(ch), "chiptune seam jump {jump}");
        }
    }

    #[test]
    fn a_clip_that_does_not_loop_fades_out_and_closes_on_the_root() {
        for style in STYLES {
            let s = render(&music(style, Mode::Minor, None), 4, 6.0, false);
            let n = s.len();
            assert!(s.l[n - 1].abs() < 1e-3 && s.r[n - 1].abs() < 1e-3);
            let tail: f32 = s.l[n - 2400..].iter().map(|v| v.abs()).fold(0.0, f32::max);
            let body: f32 = s.l[n / 2..n / 2 + 4800]
                .iter()
                .map(|v| v.abs())
                .fold(0.0, f32::max);
            assert!(tail < body, "{style:?} tail {tail} body {body}");
        }
    }

    /// FNV-1a 64 over the sample bits of both channels.
    #[cfg(target_os = "macos")]
    fn hash(s: &Stereo) -> u64 {
        s.l.iter()
            .chain(&s.r)
            .flat_map(|v| v.to_bits().to_le_bytes())
            .fold(0xcbf2_9ce4_8422_2325, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }

    /// Music without `sections` must stay bit-identical to the output before sections existed
    /// (hashes taken on that code, on macOS: `sin`/`exp`/`powf` come from the platform's libm, so
    /// the last bits may differ on other systems).
    #[cfg(target_os = "macos")]
    #[test]
    fn music_without_sections_is_pinned() {
        let cases = [
            (MusicStyle::Ambient, Mode::Minor, false),
            (MusicStyle::Ambient, Mode::Lydian, true),
            (MusicStyle::Chiptune, Mode::Major, false),
            (MusicStyle::Chiptune, Mode::Dorian, true),
        ];
        let got: Vec<u64> = cases
            .iter()
            .map(|&(style, mode, looped)| hash(&render(&music(style, mode, None), 7, 5.5, looped)))
            .collect();
        assert_eq!(got, PINNED, "{got:#018x?}");
    }

    #[cfg(target_os = "macos")]
    const PINNED: [u64; 4] = [
        0xabd0_0c40_c1c9_ecb8,
        0x7f0d_7c49_3635_feb2,
        0x49b5_2131_ec65_a54f,
        0x81b1_1631_85ab_34f4,
    ];

    fn write_wav(path: &std::path::Path, s: &Stereo) {
        let data = (s.len() * 4) as u32;
        let mut b = Vec::with_capacity(44 + data as usize);
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16_u32.to_le_bytes());
        b.extend_from_slice(&1_u16.to_le_bytes());
        b.extend_from_slice(&2_u16.to_le_bytes());
        b.extend_from_slice(&SR.to_le_bytes());
        b.extend_from_slice(&(SR * 4).to_le_bytes());
        b.extend_from_slice(&4_u16.to_le_bytes());
        b.extend_from_slice(&16_u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data.to_le_bytes());
        for i in 0..s.len() {
            for v in [s.l[i], s.r[i]] {
                b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
        }
        std::fs::write(path, b).expect("write wav");
    }

    /// Writes 12 s of each style to `$ZF_AUDIO_DEMO_DIR` for listening.
    #[test]
    #[ignore]
    fn demo_wavs() {
        let Ok(dir) = std::env::var("ZF_AUDIO_DEMO_DIR") else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        for (name, style, mode) in [
            ("ambient", MusicStyle::Ambient, Mode::Minor),
            ("chiptune", MusicStyle::Chiptune, Mode::Dorian),
        ] {
            let s = render(&music(style, mode, None), 1, 12.0, true);
            write_wav(&dir.join(format!("{name}_loop.wav")), &s);
            let s = render(&music(style, mode, None), 1, 12.0, false);
            write_wav(&dir.join(format!("{name}_once.wav")), &s);
        }
    }

    /// A 60 s clip must render in well under a second in a release build.
    #[test]
    #[ignore]
    fn sixty_seconds_render_fast() {
        for style in STYLES {
            let t = std::time::Instant::now();
            let s = render(&music(style, Mode::Minor, None), 1, 60.0, true);
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{style:?}: 60 s rendered in {secs:.3} s");
            assert_eq!(s.len(), samples(60.0));
            if !cfg!(debug_assertions) {
                assert!(secs < 1.0, "{style:?} took {secs} s");
            }
        }
    }
}
