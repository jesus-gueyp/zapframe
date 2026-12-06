//! The campfire's smoke: it rises and drifts with the wind, has internal structure with dithered
//! edges instead of a flat silhouette, and thins out with height. The smoke footprint of a frame is
//! the set of pixels that change when the fire's smoke is taken out (the flame, embers and
//! everything else stay the same). GPU tests skip (with a message) when the machine has no adapter.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::{Layer, Scene, parse_str};

fn scene() -> Scene {
    let path = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/north-star/campfire-knight.json"
    ));
    let mut s = parse_str(&std::fs::read_to_string(path).expect("north-star scene exists"))
        .expect("scene parses")
        .data;
    // Pin a dense plume so these engine checks don't depend on the scene's art tuning.
    let sm = fire(&mut s).smoke.as_mut().expect("a smoke block");
    sm.opacity = 0.95;
    sm.amount = 0.8;
    sm.dissipation_per_s = 0.9;
    sm.top_dissipation_per_s = 1.8;
    sm.ragged = 0.6;
    sm.turbulence_scale_px = 12.0;
    s
}

fn renderer(edit: impl FnOnce(&mut Scene)) -> Option<Renderer> {
    let mut s = scene();
    edit(&mut s);
    match Renderer::new(&s) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

fn fire(s: &mut Scene) -> &mut zf_scene::Fire {
    s.layers
        .iter_mut()
        .find_map(|l| match l {
            Layer::Fire(f) => Some(f),
            _ => None,
        })
        .expect("a fire layer")
}

fn frame(r: &mut Renderer, n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut buf).expect("render_frame");
    buf
}

fn px(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = ((y * 4 + 2) * OUT_W as usize + x * 4 + 2) * 4;
    [f[i], f[i + 1], f[i + 2]]
}

/// The plume's region in internal pixels, and the fuel's x.
const X: std::ops::Range<usize> = 40..170;
const Y: std::ops::Range<usize> = 130..300;
const FUEL_X: f64 = 98.0;

/// Smoke footprint of frame `n`: `mask[y - Y.start][x - X.start]` and the colours drawn there.
struct Footprint {
    mask: Vec<Vec<bool>>,
    colors: Vec<[u8; 3]>,
}

impl Footprint {
    fn new(with: &[u8], without: &[u8]) -> Self {
        let mut colors = Vec::new();
        let mask = Y
            .map(|y| {
                X.map(|x| {
                    let d = px(with, x, y) != px(without, x, y);
                    if d {
                        colors.push(px(with, x, y));
                    }
                    d
                })
                .collect()
            })
            .collect();
        Self { mask, colors }
    }

    /// Smoke pixels in rows `y0..y1`.
    fn rows(&self, y0: usize, y1: usize) -> usize {
        (y0..y1)
            .map(|y| self.mask[y - Y.start].iter().filter(|&&m| m).count())
            .sum()
    }

    /// Mean x of the smoke pixels in rows `y0..y1`.
    fn mean_x(&self, y0: usize, y1: usize) -> f64 {
        let (mut sum, mut n) = (0.0f64, 0.0f64);
        for y in y0..y1 {
            for (i, &m) in self.mask[y - Y.start].iter().enumerate() {
                if m {
                    sum += (X.start + i) as f64;
                    n += 1.0;
                }
            }
        }
        sum / n.max(1.0)
    }
}

/// Smoke footprints of `frames` of the scene after `edit`, against the same scene without smoke.
fn footprints(edit: impl Fn(&mut Scene), frames: &[u32]) -> Option<Vec<Footprint>> {
    let mut a = renderer(&edit)?;
    let mut b = renderer(|s| {
        edit(s);
        fire(s).smoke = None;
    })?;
    Some(
        frames
            .iter()
            .map(|&n| Footprint::new(&frame(&mut a, n), &frame(&mut b, n)))
            .collect(),
    )
}

#[allow(dead_code)]
fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let va: f64 = a.iter().map(|x| (x - ma).powi(2)).sum();
    let vb: f64 = b.iter().map(|y| (y - mb).powi(2)).sum();
    cov / (va * vb).sqrt().max(1e-9)
}

#[test]
fn the_smoke_rises_and_drifts_with_the_wind() {
    // The plume's pattern moves up: between two frames 12 apart (0.2 s) the window of the plume
    // best matches the earlier one shifted up (towards smaller y), on most pairs. The lagged
    // correlation of what is seen low in the plume and then high is too noisy to pin; this is the
    // same measurement as one step of optical flow.
    let frames: Vec<u32> = (0..30).flat_map(|k| [180 + 12 * k, 192 + 12 * k]).collect();
    let Some(fp) = footprints(|_| {}, &frames) else {
        return;
    };
    let window = |f: &Footprint, dy: i32| -> Vec<bool> {
        (170..250_i32)
            .flat_map(|y| (65..135).map(move |x| (x, y)))
            .map(|(x, y)| f.mask[(y + dy) as usize - Y.start][x as usize - X.start])
            .collect()
    };
    let mut shifts = Vec::new();
    for pair in fp.chunks(2) {
        // The earlier window shifted by `d` (a point that moved up by `d` was `d` rows lower).
        let later = window(&pair[1], 0);
        let best = (-14..=14_i32)
            .min_by_key(|&d| {
                let earlier = window(&pair[0], d);
                (
                    earlier.iter().zip(&later).filter(|(a, b)| a != b).count(),
                    d.abs(),
                )
            })
            .expect("shifts");
        shifts.push(best);
    }
    let up = shifts.iter().filter(|&&d| d > 0).count();
    let down = shifts.iter().filter(|&&d| d < 0).count();
    eprintln!(
        "pairs matched shifted up {up}, down {down}, still {}",
        shifts.len() - up - down
    );
    assert!(
        up >= 2 * down.max(1) && up * 2 > shifts.len(),
        "up {up}, down {down} of {}",
        shifts.len()
    );
    // Drift: with the wind to the right the upper plume sits to the right of the one with the wind
    // to the left, and of the fuel.
    let wind = |w: f64| {
        footprints(
            |s| {
                if let Some(sm) = fire(s).smoke.as_mut() {
                    sm.wind_px_s = w;
                }
            },
            &[240, 300, 360, 420],
        )
    };
    let (Some(right), Some(left)) = (wind(30.0), wind(-30.0)) else {
        return;
    };
    let mean = |v: &[Footprint]| v.iter().map(|f| f.mean_x(150, 215)).sum::<f64>() / v.len() as f64;
    eprintln!(
        "upper plume x: wind right {:.1}, left {:.1}",
        mean(&right),
        mean(&left)
    );
    assert!(
        mean(&right) > mean(&left) + 6.0 && mean(&right) > FUEL_X,
        "the plume does not drift with the wind ({:.1} vs {:.1})",
        mean(&right),
        mean(&left)
    );
}

#[test]
fn the_smoke_has_internal_structure_and_dithered_edges() {
    let Some(fp) = footprints(|_| {}, &[180, 300, 420]) else {
        return;
    };
    let Some(hard) = footprints(
        |s| {
            if let Some(sm) = fire(s).smoke.as_mut() {
                sm.dither = false;
            }
        },
        &[180, 300, 420],
    ) else {
        return;
    };
    // Dithered edges are made of lone pixels and checker patterns: the share of smoke pixels
    // with no smoke pixel among their 4 neighbours. The same plume without dithering has few.
    let lone = |f: &Footprint| {
        let at = |x: i32, y: i32| {
            (0..X.len() as i32).contains(&x)
                && (0..Y.len() as i32).contains(&y)
                && f.mask[y as usize][x as usize]
        };
        let (mut alone, mut all) = (0usize, 0usize);
        for y in 70..140_i32 {
            for x in 0..X.len() as i32 {
                if at(x, y) {
                    all += 1;
                    alone += usize::from(
                        !(at(x - 1, y) || at(x + 1, y) || at(x, y - 1) || at(x, y + 1)),
                    );
                }
            }
        }
        alone as f64 / all.max(1) as f64
    };
    let (a, b) = (
        fp.iter().map(lone).sum::<f64>() / 3.0,
        hard.iter().map(lone).sum::<f64>() / 3.0,
    );
    eprintln!("share of lone smoke pixels: dithered {a:.3}, plain {b:.3}");
    assert!(
        a >= 0.04 && a > 1.6 * b,
        "{a:.3} of the pixels are lone, plain {b:.3}"
    );
    // More than one flat colour: the shade varies across the plume.
    let mut distinct: Vec<[u8; 3]> = fp[1].colors.clone();
    distinct.sort_unstable();
    distinct.dedup();
    eprintln!("{} distinct smoke colours", distinct.len());
    assert!(
        distinct.len() >= 5,
        "{} distinct smoke colours",
        distinct.len()
    );
}

#[test]
fn the_smoke_dissipates_with_height() {
    let frames: Vec<u32> = (0..12).map(|k| 120 + 40 * k).collect();
    let Some(fp) = footprints(|_| {}, &frames) else {
        return;
    };
    let band = |y0: usize, y1: usize| fp.iter().map(|f| f.rows(y0, y1)).sum::<usize>() as f64;
    let (mid, top) = (band(215, 235), band(150, 170));
    eprintln!("smoke pixels: mid band {mid}, top band {top}");
    assert!(mid > 200.0 && top < 0.6 * mid, "mid {mid}, top {top}");
    // A stronger top dissipation thins the top band further and leaves the base alone.
    let Some(thin) = footprints(
        |s| {
            if let Some(sm) = fire(s).smoke.as_mut() {
                sm.top_dissipation_per_s += 4.0;
            }
        },
        &frames,
    ) else {
        return;
    };
    let top2 = thin.iter().map(|f| f.rows(150, 170)).sum::<usize>() as f64;
    assert!(
        top2 < top,
        "top band {top2} with more dissipation, {top} before"
    );
}
