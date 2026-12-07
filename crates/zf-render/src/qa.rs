//! Render QA (PLAN §3.6): the flicker metric and the loop-seam check, measured on the CPU from each
//! frame's pre-quantisation linear colour and its delivered palette colour.
//!
//! **Flicker** is the cell-change rate in static regions. A cell (internal pixel) is *static*
//! between two consecutive frames when every channel of its pre-quantisation linear colour, in a
//! gamma-2 encoding (`sqrt`), moves by less than `FLICKER_STATIC_TOLERANCE` (1/255: under one 8-bit
//! display step). Flicker is the share of static cells whose delivered palette colour changes, over
//! every consecutive frame pair of the render plus, for a loop, the wrap pair (last frame to first).
//! Real motion and real light changes move the linear colour by more than the tolerance, so they
//! never count; what counts is dither or quantisation noise: a palette pixel that changes although
//! the picture under it did not. Dithering is stable in world space, so a cell whose linear colour
//! is exactly unchanged can never flicker; the metric catches tiny drifts that cross a dither
//! threshold (a fine palette ramp under a barely moving light, for example).
//!
//! **Loop seam** compares the change across the wrap pair with the change a loop may have there:
//! the larger of the typical change between consecutive frames (their median) and the two steps
//! next to the wrap (first frame to second, second-to-last to last). The neighbours matter for a
//! clip that is still most of the time: its median is near 0, yet motion that flows across the
//! wrap changes as much as the steps beside it. A cut still stands out against both. Every change
//! is the mean absolute RGB difference of the delivered palette colours over every internal pixel,
//! from 0 to 1 (`frame_change` at internal resolution). A seamless loop has a ratio around 1 or
//! less.

use serde::Serialize;

/// Largest per-channel move of a static cell's `sqrt(linear colour)` between two frames.
pub const FLICKER_STATIC_TOLERANCE: f32 = 1.0 / 255.0;
/// Highest flicker a render may have: the share of static cells whose palette colour changes.
/// The approved north-star clips measure 0.0082 (lake: ripples far below a display step moving the
/// water's ramp dither), 0.0076 (campfire) and 0.0003 (rain) over whole clips on an Apple M4; this
/// is about 1.8 times the worst. A world-unstable dither or a crawling ramp scores 0.05 and more.
pub const FLICKER_MAX: f64 = 0.015;
/// Highest loop-seam ratio (wrap change over the larger of the median frame-to-frame change and
/// the steps next to the wrap) a loop may have.
/// The north-star clips measure 0.76 (lake), 1.15 (campfire) and 0.86 (rain) over whole clips;
/// this is about 1.75 times the worst. A loop that cuts instead of flowing scores 10 and more.
pub const LOOP_SEAM_MAX: f64 = 2.0;
/// Typical changes below this count as this much, so a still loop with a jump at the wrap gives a
/// large finite ratio instead of an infinite one.
const MIN_TYPICAL: f64 = 1e-6;

/// The flicker metric of a render.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlickerQa {
    /// Flickering cells over static cells, 0 when no cell was static.
    pub value: f64,
    /// `FLICKER_MAX`.
    pub threshold: f64,
    /// `FLICKER_STATIC_TOLERANCE`.
    pub static_tolerance: f64,
    /// Static cells summed over every measured frame pair.
    pub static_cells: u64,
    /// Static cells whose palette colour changed.
    pub flickering_cells: u64,
    /// Frame pairs measured (the wrap pair included).
    pub pairs: u32,
    pub passed: bool,
}

/// The loop-seam check of a loop.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoopSeamQa {
    /// `seam / max(typical, neighbours)` (floored at 1e-6).
    pub value: f64,
    /// Change from the last frame to the first, 0 to 1.
    pub seam: f64,
    /// Median change between consecutive frames, 0 to 1.
    pub typical: f64,
    /// Larger of the first and the last consecutive-frame steps (the steps next to the wrap).
    pub neighbours: f64,
    /// `LOOP_SEAM_MAX`.
    pub threshold: f64,
    pub passed: bool,
}

/// QA of a render: flicker always, the loop seam when the wrap pair was measured.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Qa {
    pub flicker: FlickerQa,
    pub loop_seam: Option<LoopSeamQa>,
    /// Every check under its threshold.
    pub passed: bool,
}

/// One frame reduced to what QA compares, per internal pixel.
#[derive(Clone, Default)]
struct Cells {
    /// `sqrt` of the pre-quantisation linear RGB, 3 floats per cell.
    enc: Vec<f32>,
    /// Delivered RGB, 3 bytes per cell.
    rgb: Vec<u8>,
}

/// Accumulates QA over frames pushed in display order; see the module docs.
pub struct QaMeter {
    width: usize,
    height: usize,
    scale: usize,
    first: Option<Cells>,
    prev: Option<Cells>,
    spare: Cells,
    /// The next frame does not follow the previous one (`gap`).
    broken: bool,
    static_cells: u64,
    flickering_cells: u64,
    pairs: u32,
    steps: Vec<f64>,
}

impl QaMeter {
    /// A meter for frames of `width` x `height` internal pixels upscaled by `scale`.
    pub fn new(width: u32, height: u32, scale: u32) -> Self {
        Self {
            width: width as usize,
            height: height as usize,
            scale: scale as usize,
            first: None,
            prev: None,
            spare: Cells::default(),
            broken: false,
            static_cells: 0,
            flickering_cells: 0,
            pairs: 0,
            steps: Vec::new(),
        }
    }

    /// Add the next frame: `rgba` is the delivered RGBA8 frame (internal size times scale), `hdr`
    /// its pre-quantisation linear colour, 4 floats per internal pixel (alpha ignored).
    pub fn push(&mut self, rgba: &[u8], hdr: &[f32]) {
        let (w, h, s) = (self.width, self.height, self.scale);
        assert_eq!(hdr.len(), w * h * 4, "hdr is 4 floats per internal pixel");
        assert_eq!(rgba.len(), w * s * h * s * 4, "rgba is the upscaled frame");
        let mut cur = std::mem::take(&mut self.spare);
        // Plain indexed loops: this runs on every frame, in debug test builds too.
        cur.enc.resize(w * h * 3, 0.0);
        cur.rgb.resize(w * h * 3, 0);
        for i in 0..w * h {
            cur.enc[i * 3] = enc(hdr[i * 4]);
            cur.enc[i * 3 + 1] = enc(hdr[i * 4 + 1]);
            cur.enc[i * 3 + 2] = enc(hdr[i * 4 + 2]);
        }
        for y in 0..h {
            let row = y * s * w * s * 4;
            for x in 0..w {
                let (i, o) = (row + x * s * 4, (y * w + x) * 3);
                cur.rgb[o..o + 3].copy_from_slice(&rgba[i..i + 3]);
            }
        }
        if let Some(prev) = self.prev.take() {
            if !self.broken {
                self.pair(&prev, &cur, true);
            }
            if self.first.is_none() {
                self.first = Some(prev);
            } else {
                self.spare = prev;
            }
        }
        self.broken = false;
        self.prev = Some(cur);
    }

    /// The next frame pushed does not follow the last one: no pair is formed across the gap.
    pub fn gap(&mut self) {
        self.broken = true;
    }

    /// The QA of every pushed frame; with `wrap`, the pair from the last frame to the first is
    /// measured too and the loop seam is reported.
    pub fn finish(mut self, wrap: bool) -> Qa {
        let mut seam = None;
        if wrap && let (Some(first), Some(last)) = (self.first.take(), self.prev.take()) {
            seam = Some(self.pair(&last, &first, false));
        }
        let value = if self.static_cells == 0 {
            0.0
        } else {
            self.flickering_cells as f64 / self.static_cells as f64
        };
        let flicker = FlickerQa {
            value,
            threshold: FLICKER_MAX,
            static_tolerance: f64::from(FLICKER_STATIC_TOLERANCE),
            static_cells: self.static_cells,
            flickering_cells: self.flickering_cells,
            pairs: self.pairs,
            passed: value <= FLICKER_MAX,
        };
        let loop_seam = seam.map(|seam| {
            let neighbours = match (self.steps.first(), self.steps.last()) {
                (Some(a), Some(b)) => a.max(*b),
                _ => 0.0,
            };
            let typical = median(&mut self.steps);
            let value = seam / typical.max(neighbours).max(MIN_TYPICAL);
            LoopSeamQa {
                value,
                seam,
                typical,
                neighbours,
                threshold: LOOP_SEAM_MAX,
                passed: value <= LOOP_SEAM_MAX,
            }
        });
        let passed = flicker.passed && loop_seam.as_ref().is_none_or(|s| s.passed);
        Qa {
            flicker,
            loop_seam,
            passed,
        }
    }

    /// Count static and flickering cells from `a` to `b`; returns the change between them and,
    /// when `step`, records it as a consecutive-frame step.
    fn pair(&mut self, a: &Cells, b: &Cells, step: bool) -> f64 {
        let (mut stat, mut flick, mut diff) = (0u64, 0u64, 0u64);
        let t = FLICKER_STATIC_TOLERANCE;
        let (ea, eb, ca, cb) = (&a.enc[..], &b.enc[..], &a.rgb[..], &b.rgb[..]);
        for i in (0..ea.len()).step_by(3) {
            let still = (ea[i] - eb[i]).abs() < t
                && (ea[i + 1] - eb[i + 1]).abs() < t
                && (ea[i + 2] - eb[i + 2]).abs() < t;
            let d = u64::from(ca[i].abs_diff(cb[i]))
                + u64::from(ca[i + 1].abs_diff(cb[i + 1]))
                + u64::from(ca[i + 2].abs_diff(cb[i + 2]));
            stat += u64::from(still);
            flick += u64::from(still && d > 0);
            diff += d;
        }
        self.static_cells += stat;
        self.flickering_cells += flick;
        self.pairs += 1;
        let change = diff as f64 / (a.rgb.len() as f64 * 255.0);
        if step {
            self.steps.push(change);
        }
        change
    }
}

/// Gamma-2 encoding of a linear channel (negative values count as 0).
fn enc(v: f32) -> f32 {
    v.max(0.0).sqrt()
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x1 frame at scale 1 with the given linear grey levels and delivered greys.
    fn push(m: &mut QaMeter, lin: [f32; 2], out: [u8; 2]) {
        let hdr = [lin[0], lin[0], lin[0], 0.0, lin[1], lin[1], lin[1], 0.0];
        let rgba = [out[0], out[0], out[0], 255, out[1], out[1], out[1], 255];
        m.push(&rgba, &hdr);
    }

    #[test]
    fn counts_palette_changes_of_static_cells_only() {
        let mut m = QaMeter::new(2, 1, 1);
        // Cell 0 static but its palette colour toggles; cell 1 moves for real.
        push(&mut m, [0.25, 0.1], [10, 10]);
        push(&mut m, [0.2501, 0.5], [20, 90]);
        push(&mut m, [0.25, 0.1], [10, 10]);
        let qa = m.finish(false);
        assert_eq!(qa.flicker.pairs, 2);
        assert_eq!(qa.flicker.static_cells, 2);
        assert_eq!(qa.flicker.flickering_cells, 2);
        assert_eq!(qa.flicker.value, 1.0);
        assert!(!qa.passed);
        assert!(qa.loop_seam.is_none());
    }

    #[test]
    fn the_wrap_pair_counts_and_a_jump_there_fails_the_seam() {
        let mut m = QaMeter::new(2, 1, 1);
        for k in 0..5u8 {
            push(&mut m, [0.1 * f32::from(k), 0.0], [10 * k, 0]);
        }
        let qa = m.finish(true);
        assert_eq!(qa.flicker.pairs, 5);
        let seam = qa.loop_seam.expect("seam");
        // Steps of 10 on one channel triple of two cells; the wrap jumps 40.
        assert!((seam.typical - 30.0 / (6.0 * 255.0)).abs() < 1e-12);
        assert!((seam.value - 4.0).abs() < 1e-9, "{seam:?}");
        assert!(!seam.passed);
    }

    #[test]
    fn a_mostly_still_loop_that_moves_across_the_wrap_passes() {
        // Still for most of the clip (median step 0), moving at both ends and across the wrap
        // with the same step: a seamless loop.
        let mut m = QaMeter::new(2, 1, 1);
        for v in [30u8, 40, 40, 40, 40, 40, 40, 40, 30, 20] {
            push(&mut m, [f32::from(v) / 255.0, 0.0], [v, 0]);
        }
        let seam = m.finish(true).loop_seam.expect("seam");
        assert_eq!(seam.typical, 0.0);
        assert!((seam.value - 1.0).abs() < 1e-9, "{seam:?}");
        assert!(seam.passed);
    }

    #[test]
    fn a_still_loop_that_cuts_at_the_wrap_fails() {
        // Still next to the wrap on both sides, but the last frame differs from the first.
        let mut m = QaMeter::new(2, 1, 1);
        for v in [0u8, 0, 60, 60, 60, 60] {
            push(&mut m, [f32::from(v) / 255.0, 0.0], [v, 0]);
        }
        let seam = m.finish(true).loop_seam.expect("seam");
        assert!(seam.value > 100.0, "{seam:?}");
        assert!(!seam.passed);
    }

    #[test]
    fn a_gap_forms_no_pair() {
        let mut m = QaMeter::new(2, 1, 1);
        push(&mut m, [0.0, 0.0], [0, 0]);
        m.gap();
        push(&mut m, [0.0, 0.0], [50, 50]);
        let qa = m.finish(false);
        assert_eq!(qa.flicker.pairs, 0);
        assert_eq!(qa.flicker.value, 0.0);
        assert!(qa.passed);
    }
}
