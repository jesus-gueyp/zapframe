//! Motion analysis of a sampled reference video: subject masks, per-frame metrics, hold and move
//! segments with their timing, and key-pose selection.
//!
//! Everything here works on already decoded RGB frames (decoding is the caller's job) and is
//! deterministic: no randomness, no floating point reductions whose order depends on the machine.
//! Time is `start + index / fps`; the energy of sample `i` describes the interval from sample
//! `i - 1` to sample `i`, so sample 0 has none.

use serde::Serialize;

pub type Rgb = [u8; 3];

/// At most this many evenly spaced frames feed the median background plate.
pub const MEDIAN_FRAMES: usize = 64;
/// A pixel is subject when some channel differs from the plate by more than this.
pub const MASK_THRESHOLD: u8 = 36;
/// A mask smaller than this share of the frame counts as "no subject in this frame".
pub const MIN_SUBJECT_FRACTION: f64 = 0.000_5;
/// Energy a move must reach to start, as a share of the (smoothed) maximum, and its floor.
pub const ENTER_FRACTION: f64 = 0.25;
pub const ENTER_FLOOR: f64 = 0.04;
/// A move ends when energy drops below `exit = enter * EXIT_RATIO`.
pub const EXIT_RATIO: f64 = 0.5;
/// Moves shorter than this are noise and become holds.
pub const MIN_MOVE_SECONDS: f64 = 0.1;
/// Holds between two moves shorter than this are not holds: the moves merge.
pub const MIN_HOLD_SECONDS: f64 = 0.15;
/// A move's centroid must travel this share of the frame height for speed (not mask change) to
/// describe its ease.
const TRAVEL_FRACTION: f64 = 0.05;
/// An extreme pose must differ from both ends of its move by at least this silhouette distance.
const EXTREME_DISTANCE: f64 = 0.2;

fn r4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Per-pixel median of up to [`MEDIAN_FRAMES`] evenly spaced frames: the empty background of a
/// static camera, as long as the subject covers each pixel in under half of those frames.
pub fn median_plate(frames: &[Vec<Rgb>]) -> Vec<Rgb> {
    let n = frames.len();
    let take = n.min(MEDIAN_FRAMES);
    let picks: Vec<&Vec<Rgb>> = (0..take).map(|k| &frames[k * n / take]).collect();
    let len = frames.first().map_or(0, Vec::len);
    let mut buf = vec![0u8; take];
    (0..len)
        .map(|i| {
            let mut out = [0u8; 3];
            for (c, o) in out.iter_mut().enumerate() {
                for (b, f) in buf.iter_mut().zip(&picks) {
                    *b = f[i][c];
                }
                buf.sort_unstable();
                *o = buf[take / 2];
            }
            out
        })
        .collect()
}

/// Subject mask of `frame` against `plate`: pixels that differ clearly, minus isolated specks
/// (a pixel needs at least 3 subject neighbours of its 8).
pub fn plate_mask(frame: &[Rgb], plate: &[Rgb], w: usize, h: usize) -> Vec<bool> {
    let raw: Vec<bool> = frame
        .iter()
        .zip(plate)
        .map(|(p, q)| {
            p.iter()
                .zip(q)
                .any(|(a, b)| a.abs_diff(*b) > MASK_THRESHOLD)
        })
        .collect();
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if !raw[y * w + x] {
                continue;
            }
            let mut n = 0;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if (dx, dy) != (0, 0)
                        && nx >= 0
                        && ny >= 0
                        && (nx as usize) < w
                        && (ny as usize) < h
                        && raw[ny as usize * w + nx as usize]
                    {
                        n += 1;
                    }
                }
            }
            out[y * w + x] = n >= 3;
        }
    }
    out
}

/// A border pixel differs from the background plate when some channel differs by more than this.
pub const BORDER_THRESHOLD: u8 = 24;
/// The camera is off its resting view in a frame when more than this share of the border ring
/// differs from the median plate. A subject only ever covers part of the ring; a pan, tilt, zoom
/// or shake moves almost all of it.
pub const CAMERA_BORDER_FRACTION: f64 = 0.5;

/// Share of the border ring (`max(2, min(w, h) / 16)` pixels deep) that differs between `a` and
/// `b`.
pub fn border_change(a: &[Rgb], b: &[Rgb], w: usize, h: usize) -> f64 {
    let ring = (w.min(h) / 16).max(2);
    let (mut total, mut changed) = (0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if x >= ring && x + ring < w && y >= ring && y + ring < h {
                continue;
            }
            let (p, q) = (a[y * w + x], b[y * w + x]);
            total += 1;
            if (0..3).any(|c| p[c].abs_diff(q[c]) > BORDER_THRESHOLD) {
                changed += 1;
            }
        }
    }
    changed as f64 / total.max(1) as f64
}

/// Share of frames whose border ring is off the median background plate (see
/// [`CAMERA_BORDER_FRACTION`]), rounded to 4 decimals: how much of the clip the camera spends
/// away from one fixed view. Slow drifts and zooms accumulate against the plate even when
/// consecutive frames barely differ. 0 for fewer than two frames.
pub fn camera_motion(frames: &[Vec<Rgb>], w: usize, h: usize) -> f64 {
    if frames.len() < 2 {
        return 0.0;
    }
    let plate = median_plate(frames);
    let moved = frames
        .iter()
        .filter(|f| border_change(&plate, f, w, h) > CAMERA_BORDER_FRACTION)
        .count();
    r4(moved as f64 / frames.len() as f64)
}

/// What was measured on one sampled frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameMetric {
    pub index: usize,
    /// Seconds into the source video.
    pub t: f64,
    /// Subject bounding box `[x0, y0, x1, y1]` (inclusive, analysis pixels); `None` without subject.
    pub bbox: Option<[usize; 4]>,
    /// Subject centroid `[x, y]` in analysis pixels.
    pub centroid: Option<[f64; 2]>,
    /// Subject share of the frame area, 0 to 1.
    pub area: f64,
    /// Masked frame difference to the previous sample: mean absolute colour change over the
    /// subject of either frame, 0 to 1 (0 = nothing changed, 1 = the whole footprint changed).
    pub energy: f64,
    /// Centroid travel since the previous sample, in frame heights per second.
    pub speed: f64,
}

/// Measure every frame. Masks smaller than [`MIN_SUBJECT_FRACTION`] of the frame are cleared
/// (no subject in that frame) before measuring.
pub fn measure(
    frames: &[Vec<Rgb>],
    masks: &mut [Vec<bool>],
    w: usize,
    h: usize,
    fps: f64,
    start: f64,
) -> Vec<FrameMetric> {
    let min_px = (MIN_SUBJECT_FRACTION * (w * h) as f64).ceil() as usize;
    let mut out: Vec<FrameMetric> = Vec::with_capacity(frames.len());
    for (i, mask) in masks.iter_mut().enumerate() {
        let count = mask.iter().filter(|m| **m).count();
        if count < min_px.max(1) {
            mask.iter_mut().for_each(|m| *m = false);
        }
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        let (mut sx, mut sy, mut n) = (0.0, 0.0, 0usize);
        for (k, m) in mask.iter().enumerate() {
            if *m {
                let (x, y) = (k % w, k / w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                sx += x as f64;
                sy += y as f64;
                n += 1;
            }
        }
        let present = n > 0;
        let centroid = present.then(|| [sx / n as f64, sy / n as f64]);
        out.push(FrameMetric {
            index: i,
            t: r4(start + i as f64 / fps),
            bbox: present.then_some([x0, y0, x1, y1]),
            centroid: centroid.map(|c| [r2(c[0]), r2(c[1])]),
            area: r4(n as f64 / (w * h) as f64),
            energy: 0.0,
            speed: 0.0,
        });
    }
    for i in 1..frames.len() {
        let (a, b) = (&masks[i - 1], &masks[i]);
        let (mut union, mut sum) = (0usize, 0.0f64);
        for k in 0..w * h {
            if a[k] || b[k] {
                union += 1;
                let d = frames[i][k]
                    .iter()
                    .zip(&frames[i - 1][k])
                    .map(|(p, q)| p.abs_diff(*q))
                    .max()
                    .unwrap_or(0);
                sum += f64::from(d) / 255.0;
            }
        }
        out[i].energy = if union == 0 {
            0.0
        } else {
            r4(sum / union as f64)
        };
        if let (Some(p), Some(c)) = (out[i - 1].centroid, out[i].centroid) {
            out[i].speed = r4((c[0] - p[0]).hypot(c[1] - p[1]) / h as f64 * fps);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Hold,
    Move,
}

/// Timing of one move.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MoveInfo {
    /// Time of the fastest part of the move (centre of the plateau within 5% of the peak).
    pub peak_time: f64,
    /// Energy or speed profile the peak was taken from: `speed` when the subject travels,
    /// `energy` otherwise.
    pub profile: &'static str,
    /// Share of the move before the peak (accelerating) and after it (decelerating).
    pub accel_fraction: f64,
    pub decel_fraction: f64,
    /// `linear`, `ease-in` (slow start, abrupt stop), `ease-out` (fast start, slow stop) or
    /// `ease-in-out`.
    pub ease: &'static str,
    pub description: String,
    pub mean_energy: f64,
    pub peak_energy: f64,
    /// Centroid at the start and end of the move and the distance between them, analysis pixels.
    pub from: Option<[f64; 2]>,
    pub to: Option<[f64; 2]>,
    pub distance_px: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Segment {
    pub index: usize,
    pub kind: Kind,
    pub t_start: f64,
    pub t_end: f64,
    pub duration: f64,
    /// First and last sampled frame the segment spans (neighbouring segments share the boundary
    /// sample).
    pub first_sample: usize,
    pub last_sample: usize,
    /// Mean subject centroid over a hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub centroid: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<MoveInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Thresholds {
    /// Energy that starts a move, and the lower one that ends it.
    pub enter: f64,
    pub exit: f64,
    pub min_move_s: f64,
    pub min_hold_s: f64,
}

fn smooth(e: &[f64]) -> Vec<f64> {
    (0..e.len())
        .map(|i| {
            let (a, b) = (e[i.saturating_sub(1)], e[(i + 1).min(e.len() - 1)]);
            0.25 * a + 0.5 * e[i] + 0.25 * b
        })
        .collect()
}

/// Run-length labels over intervals `1..n` (index `i - 1` in the vectors below).
fn runs(labels: &[Kind]) -> Vec<(Kind, usize, usize)> {
    let mut out: Vec<(Kind, usize, usize)> = Vec::new();
    for (i, k) in labels.iter().enumerate() {
        match out.last_mut() {
            Some((lk, _, end)) if lk == k => *end = i,
            _ => out.push((*k, i, i)),
        }
    }
    out
}

/// Split the timeline into alternating hold and move segments. Needs at least 2 samples.
pub fn segment(
    metrics: &[FrameMetric],
    fps: f64,
    start: f64,
    frame_h: usize,
) -> (Vec<Segment>, Thresholds) {
    let n = metrics.len();
    assert!(n >= 2, "segmenting needs at least 2 samples");
    let e: Vec<f64> = metrics[1..].iter().map(|m| m.energy).collect();
    let emax = smooth(&e).into_iter().fold(0.0, f64::max);
    let enter = (ENTER_FRACTION * emax).max(ENTER_FLOOR);
    let exit = enter * EXIT_RATIO;
    let th = Thresholds {
        enter: r4(enter),
        exit: r4(exit),
        min_move_s: MIN_MOVE_SECONDS,
        min_hold_s: MIN_HOLD_SECONDS,
    };
    let min_move = ((MIN_MOVE_SECONDS * fps).ceil() as usize).max(2);
    let min_hold = ((MIN_HOLD_SECONDS * fps).ceil() as usize).max(2);

    // Hysteresis on the raw energy.
    let mut labels = Vec::with_capacity(e.len());
    let mut moving = false;
    for v in &e {
        moving = if moving { *v >= exit } else { *v >= enter };
        labels.push(if moving { Kind::Move } else { Kind::Hold });
    }
    // Minimum durations, until stable.
    loop {
        let rs = runs(&labels);
        let mut changed = false;
        for (idx, (k, a, b)) in rs.iter().enumerate() {
            let len = b - a + 1;
            let interior = idx > 0 && idx + 1 < rs.len();
            let flip = match k {
                Kind::Move => len < min_move,
                Kind::Hold => interior && len < min_hold,
            };
            if flip {
                let to = if *k == Kind::Move {
                    Kind::Hold
                } else {
                    Kind::Move
                };
                labels[*a..=*b].iter_mut().for_each(|l| *l = to);
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }

    let time = |sample: usize| r4(start + sample as f64 / fps);
    let mut segments = Vec::new();
    for (index, (kind, a, b)) in runs(&labels).into_iter().enumerate() {
        // Interval `a` lies between samples `a` and `a + 1`.
        let (first, last) = (a, b + 1);
        let (t_start, t_end) = (time(first), time(last));
        let mut seg = Segment {
            index,
            kind,
            t_start,
            t_end,
            duration: r4(t_end - t_start),
            first_sample: first,
            last_sample: last,
            centroid: None,
            motion: None,
        };
        match kind {
            Kind::Hold => {
                let cs: Vec<[f64; 2]> = metrics[first..=last]
                    .iter()
                    .filter_map(|m| m.centroid)
                    .collect();
                if !cs.is_empty() {
                    let k = cs.len() as f64;
                    seg.centroid = Some([
                        r2(cs.iter().map(|c| c[0]).sum::<f64>() / k),
                        r2(cs.iter().map(|c| c[1]).sum::<f64>() / k),
                    ]);
                }
            }
            Kind::Move => seg.motion = Some(move_info(metrics, first, last, fps, start, frame_h)),
        }
        segments.push(seg);
    }
    (segments, th)
}

fn move_info(
    metrics: &[FrameMetric],
    first: usize,
    last: usize,
    fps: f64,
    start: f64,
    frame_h: usize,
) -> MoveInfo {
    // Intervals first + 1 ..= last of the metrics.
    let range = first + 1..=last;
    let energy: Vec<f64> = range.clone().map(|i| metrics[i].energy).collect();
    let speed: Vec<f64> = range.clone().map(|i| metrics[i].speed).collect();
    let (from, to) = (metrics[first].centroid, metrics[last].centroid);
    let distance = match (from, to) {
        (Some(a), Some(b)) => (b[0] - a[0]).hypot(b[1] - a[1]),
        _ => 0.0,
    };
    let (profile_name, raw) = if distance >= TRAVEL_FRACTION * frame_h as f64 {
        ("speed", speed)
    } else {
        ("energy", energy.clone())
    };
    let sm = smooth(&raw);
    let peak = sm.iter().copied().fold(0.0, f64::max);
    let at = sm.iter().position(|v| *v >= peak).unwrap_or(0);
    let (mut lo, mut hi) = (at, at);
    while lo > 0 && sm[lo - 1] >= 0.95 * peak {
        lo -= 1;
    }
    while hi + 1 < sm.len() && sm[hi + 1] >= 0.95 * peak {
        hi += 1;
    }
    // Interval `i` is centred half a sample before sample `i`.
    let mid = |k: usize| start + ((first + 1 + k) as f64 - 0.5) / fps;
    let peak_time = (mid(lo) + mid(hi)) / 2.0;
    let (t0, t1) = (start + first as f64 / fps, start + last as f64 / fps);
    let accel = ((peak_time - t0) / (t1 - t0)).clamp(0.0, 1.0);
    let mean = sm.iter().sum::<f64>() / sm.len() as f64;
    let flat = if peak > 0.0 { mean / peak } else { 1.0 };
    let ease = if flat >= 0.85 && (0.3..=0.7).contains(&accel) {
        "linear"
    } else if accel < 0.35 {
        "ease-out"
    } else if accel > 0.65 {
        "ease-in"
    } else {
        "ease-in-out"
    };
    let description = format!(
        "{ease}: {} peaks {:.0}% into the move ({:.0}% accelerating, {:.0}% decelerating)",
        profile_name,
        accel * 100.0,
        accel * 100.0,
        (1.0 - accel) * 100.0
    );
    MoveInfo {
        peak_time: r4(peak_time),
        profile: profile_name,
        accel_fraction: r4(accel),
        decel_fraction: r4(1.0 - accel),
        ease,
        description,
        mean_energy: r4(energy.iter().sum::<f64>() / energy.len() as f64),
        peak_energy: r4(energy.iter().copied().fold(0.0, f64::max)),
        from: from.map(|c| [r2(c[0]), r2(c[1])]),
        to: to.map(|c| [r2(c[0]), r2(c[1])]),
        distance_px: r2(distance),
    }
}

/// Index of the segment sample `i` falls in: the one whose interval ends at `i` (sample 0 is in
/// the first segment).
pub fn segment_of(segments: &[Segment], i: usize) -> usize {
    segments
        .iter()
        .position(|s| i > s.first_sample && i <= s.last_sample)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PoseRole {
    /// Midpoint of a hold.
    Hold,
    /// First or last frame of a video that starts or ends mid-move.
    Edge,
    /// The frame inside a move whose silhouette differs most from both ends of the move.
    Extreme,
}

impl PoseRole {
    fn rank(self) -> u8 {
        match self {
            PoseRole::Extreme => 0,
            PoseRole::Edge => 1,
            PoseRole::Hold => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PoseCandidate {
    pub sample: usize,
    pub role: PoseRole,
    pub segment: usize,
}

/// Silhouette distance `1 - IoU` of two masks after aligning the centres of their bounding boxes,
/// so a pure translation has distance 0.
pub fn silhouette_distance(a: (&[bool], [usize; 4]), b: (&[bool], [usize; 4]), w: usize) -> f64 {
    let (ma, ba) = a;
    let (mb, bb) = b;
    let dx = ((ba[0] + ba[2]) as isize - (bb[0] + bb[2]) as isize) / 2;
    let dy = ((ba[1] + ba[3]) as isize - (bb[1] + bb[3]) as isize) / 2;
    let h = ma.len() / w;
    let (mut na, mut inter) = (0usize, 0usize);
    for y in ba[1]..=ba[3] {
        for x in ba[0]..=ba[2] {
            if ma[y * w + x] {
                na += 1;
                let (bx, by) = (x as isize - dx, y as isize - dy);
                if bx >= 0
                    && by >= 0
                    && (bx as usize) < w
                    && (by as usize) < h
                    && mb[by as usize * w + bx as usize]
                {
                    inter += 1;
                }
            }
        }
    }
    let nb = (bb[1]..=bb[3])
        .flat_map(|y| (bb[0]..=bb[2]).map(move |x| (x, y)))
        .filter(|(x, y)| mb[y * w + x])
        .count();
    let union = na + nb - inter;
    if union == 0 {
        0.0
    } else {
        1.0 - inter as f64 / union as f64
    }
}

/// Choose at most `max` key poses: the midpoint of every hold, the end frames of a video that
/// starts or ends mid-move, and the frame inside a move that differs most from both of its ends.
/// Over the cap, the most redundant pose (smallest silhouette distance to another) goes first.
pub fn pick_poses(
    masks: &[Vec<bool>],
    metrics: &[FrameMetric],
    segments: &[Segment],
    w: usize,
    max: usize,
) -> Vec<PoseCandidate> {
    let dist = |i: usize, j: usize| match (metrics[i].bbox, metrics[j].bbox) {
        (Some(a), Some(b)) => silhouette_distance((&masks[i], a), (&masks[j], b), w),
        _ => 1.0,
    };
    let mut cands: Vec<PoseCandidate> = Vec::new();
    let last_seg = segments.len() - 1;
    for s in segments {
        match s.kind {
            Kind::Hold => {
                let mid = (s.first_sample + s.last_sample) / 2;
                // Nearest sample to the midpoint that has a subject.
                let pick = (s.first_sample..=s.last_sample)
                    .filter(|i| metrics[*i].bbox.is_some())
                    .min_by_key(|i| (i.abs_diff(mid), *i));
                if let Some(sample) = pick {
                    cands.push(PoseCandidate {
                        sample,
                        role: PoseRole::Hold,
                        segment: s.index,
                    });
                }
            }
            Kind::Move => {
                let edge = |sample: usize| {
                    metrics[sample].bbox.map(|_| PoseCandidate {
                        sample,
                        role: PoseRole::Edge,
                        segment: s.index,
                    })
                };
                if s.index == 0 {
                    cands.extend(edge(s.first_sample));
                }
                if s.index == last_seg {
                    cands.extend(edge(s.last_sample));
                }
                let mut best: Option<(f64, usize)> = None;
                for i in (s.first_sample + 1..s.last_sample).filter(|i| metrics[*i].bbox.is_some())
                {
                    let d = dist(i, s.first_sample).min(dist(i, s.last_sample));
                    if d >= EXTREME_DISTANCE && best.is_none_or(|(bd, _)| d > bd + 1e-12) {
                        best = Some((d, i));
                    }
                }
                if let Some((_, sample)) = best {
                    cands.push(PoseCandidate {
                        sample,
                        role: PoseRole::Extreme,
                        segment: s.index,
                    });
                }
            }
        }
    }
    cands.sort_by_key(|c| c.sample);
    cands.dedup_by_key(|c| c.sample);
    while cands.len() > max.max(1) {
        let score = |k: usize| {
            let nearest = (0..cands.len())
                .filter(|j| *j != k)
                .map(|j| dist(cands[k].sample, cands[j].sample))
                .fold(f64::INFINITY, f64::min);
            (
                nearest,
                cands[k].role.rank(),
                std::cmp::Reverse(cands[k].sample),
            )
        };
        let drop = (0..cands.len())
            .min_by(|a, b| {
                let (sa, sb) = (score(*a), score(*b));
                sa.0.total_cmp(&sb.0)
                    .then(sa.1.cmp(&sb.1))
                    .then(sa.2.cmp(&sb.2))
            })
            .expect("non-empty");
        cands.remove(drop);
    }
    cands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(e: &[f64]) -> Vec<FrameMetric> {
        e.iter()
            .enumerate()
            .map(|(i, v)| FrameMetric {
                index: i,
                t: i as f64 / 10.0,
                bbox: None,
                centroid: None,
                area: 0.0,
                energy: *v,
                speed: 0.0,
            })
            .collect()
    }

    fn kinds(s: &[Segment]) -> Vec<Kind> {
        s.iter().map(|s| s.kind).collect()
    }

    #[test]
    fn hold_move_hold_with_noise() {
        // 10 fps: noise 0.01, a move over samples 6..=10 (energy up to 0.5), noise again.
        let mut e = vec![0.0, 0.01, 0.0, 0.01, 0.0, 0.01, 0.2, 0.5, 0.5, 0.3, 0.1];
        e.extend([0.01, 0.0, 0.01, 0.0, 0.01]);
        let (s, th) = segment(&metrics(&e), 10.0, 0.0, 100);
        assert_eq!(kinds(&s), [Kind::Hold, Kind::Move, Kind::Hold]);
        assert!((th.enter - 0.1125).abs() < 1e-9, "{th:?}");
        assert_eq!((s[1].first_sample, s[1].last_sample), (5, 10), "{s:?}");
        assert!((s[1].t_start - 0.5).abs() < 1e-9 && (s[1].t_end - 1.0).abs() < 1e-9);
        assert!(
            (s[0].t_end - s[1].t_start).abs() < 1e-9,
            "segments tile the timeline"
        );
    }

    #[test]
    fn short_blips_are_noise_and_short_gaps_merge() {
        // One-interval blip: dropped. Two moves with a 1-interval dip: merged.
        let e = [
            0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.4, 0.4, 0.4, 0.0, 0.4, 0.4, 0.4, 0.0,
            0.0, 0.0, 0.0,
        ];
        let (s, _) = segment(&metrics(&e), 10.0, 0.0, 100);
        assert_eq!(kinds(&s), [Kind::Hold, Kind::Move, Kind::Hold], "{s:?}");
    }

    #[test]
    fn static_video_is_one_hold() {
        let (s, _) = segment(&metrics(&[0.0; 8]), 10.0, 0.0, 100);
        assert_eq!(kinds(&s), [Kind::Hold]);
        assert!((s[0].t_end - 0.7).abs() < 1e-9);
    }

    #[test]
    fn ease_follows_where_the_peak_sits() {
        let ease = |profile: &[f64]| {
            let mut e = vec![0.0; 4];
            e.extend_from_slice(profile);
            e.extend([0.0; 4]);
            let (s, _) = segment(&metrics(&e), 10.0, 0.0, 100);
            s.into_iter().find_map(|s| s.motion).expect("a move").ease
        };
        assert_eq!(ease(&[0.3, 0.35, 0.4, 0.5, 0.6, 0.8, 1.0, 0.35]), "ease-in");
        assert_eq!(
            ease(&[0.35, 1.0, 0.8, 0.6, 0.5, 0.4, 0.35, 0.3]),
            "ease-out"
        );
        assert_eq!(ease(&[0.2, 0.5, 1.0, 1.0, 0.5, 0.2]), "ease-in-out");
        assert_eq!(ease(&[0.5, 0.5, 0.5, 0.5, 0.5, 0.5]), "linear");
    }

    #[test]
    fn silhouette_distance_ignores_translation() {
        let (w, h) = (20, 10);
        let rect = |x0: usize, y0: usize, rw: usize, rh: usize| {
            let mut m = vec![false; w * h];
            for y in y0..y0 + rh {
                for x in x0..x0 + rw {
                    m[y * w + x] = true;
                }
            }
            (m, [x0, y0, x0 + rw - 1, y0 + rh - 1])
        };
        let (a, ba) = rect(1, 1, 4, 4);
        let (b, bb) = rect(10, 3, 4, 4);
        let (c, bc) = rect(10, 3, 8, 2);
        assert!(silhouette_distance((&a, ba), (&b, bb), w) < 1e-9);
        assert!(silhouette_distance((&a, ba), (&c, bc), w) > 0.5);
    }
}
