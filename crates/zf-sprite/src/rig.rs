//! Bone rig: motions and keyframes that pose a sprite's `parts`, and the CPU rasteriser that turns
//! a pose into palette indices.
//!
//! A [`Bone`] moves one part. Its pose is a rotation about the bone's pivot plus a whole-pixel
//! translation, and a child bone's pose is composed on top of its parent's (`W = W_parent . L`,
//! the pivots being rest-pose coordinates). The pose per frame is the sum of the instance's
//! [`Motion`]s and keyframe [`Track`]s on that bone. Everything is a pure function of time, and every
//! periodic signal has a period that divides the clip when the clip loops, so frame 0 follows the
//! last frame without a seam.
//!
//! Rasterising keeps pixel art clean (no blur, no sub-pixel colours): a part that does not rotate is
//! copied cell by cell at a whole-pixel offset, exactly as `expand` placed it. When any part
//! rotates, the frame is built RotSprite style: every part is upscaled 8x with the edge-aware Scale2x
//! (EPX) filter applied three times, rotated and placed at 1/8 pixel precision with nearest
//! neighbour, composited by `z`, and the result is reduced to the pixel grid by taking the majority
//! colour of each 8x8 block (a block is transparent when fewer than half of its samples are
//! opaque). Finally the sprite's outline is re-drawn around the posed silhouette.

use crate::expand::Expanded;
use crate::model::{Bone, Sprite};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use zf_core::Issue;

/// Raster value of a transparent cell.
pub const NO_CELL: u32 = u32::MAX;
/// Oversampling of the rotation raster (three Scale2x passes).
const UP: usize = 8;
/// A rotation smaller than this (degrees) is treated as none, so a loop's exact zero stays zero.
const MIN_DEG: f64 = 1e-3;
/// Lag and damping bounds of `follow`.
pub const FOLLOW_LAG_RANGE: (f64, f64) = (0.02, 10.0);
pub const FOLLOW_DAMPING_RANGE: (f64, f64) = (0.05, 1.5);

fn default_gain() -> f64 {
    1.0
}
fn default_damping() -> f64 {
    0.5
}
fn default_counter() -> f64 {
    2.0
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Axis of a `bob`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Side to side.
    X,
    /// Up and down (the default).
    Y,
}

/// Rotation back and forth: `amplitude_deg * sin(2 pi (t / period_s + phase))`. Positive degrees
/// turn clockwise on screen. Use it for a tail, an arm, a head tilt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sway {
    /// Part id of the bone to rotate.
    pub bone: String,
    /// Peak rotation in degrees.
    pub amplitude_deg: f64,
    /// Seconds per cycle. With `canvas.loop` it snaps to a whole number of cycles per clip.
    pub period_s: f64,
    /// Start of the cycle as a fraction of it (0.25 starts at the positive peak). Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub phase: f64,
}

/// Translation back and forth: `round(amplitude_px * sin(2 pi (t / period_s + phase)))` pixels on
/// one axis. Whole pixels, so keep amplitudes small (1 to 2 px); it is the step of the silhouette.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bob {
    /// Part id of the bone to move.
    pub bone: String,
    /// Peak displacement in pixels.
    pub amplitude_px: f64,
    /// Seconds per cycle. With `canvas.loop` it snaps to a whole number of cycles per clip.
    pub period_s: f64,
    /// Start of the cycle as a fraction of it. Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub phase: f64,
    /// `y` (up and down, the default) or `x`.
    #[serde(default = "default_axis")]
    pub axis: Axis,
}

fn default_axis() -> Axis {
    Axis::Y
}

/// A short flick that returns to rest: a half-sine pulse of `amplitude_deg` lasting `duration_s`,
/// repeated about every `every_s`. The pulse times are a deterministic function of `seed`, one pulse
/// at a random time inside each of `round(clip / every_s)` equal slots of the clip, so the schedule
/// repeats exactly when the clip loops. Use it for an ear, a whisker, a blink of the tail tip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Twitch {
    /// Part id of the bone to flick.
    pub bone: String,
    /// Peak rotation of a flick in degrees (negative flicks the other way).
    pub amplitude_deg: f64,
    /// Average seconds between flicks. The clip holds `round(duration / every_s)` of them (at
    /// least one); with `canvas.loop` the interval snaps to that count.
    pub every_s: f64,
    /// Seconds one flick lasts; 0.15 to 0.4 reads as a twitch. At most `every_s`.
    pub duration_s: f64,
    /// Seed of the schedule. Different bones should use different seeds. Default 0.
    #[serde(default)]
    pub seed: u32,
}

/// Follow-through: the bone trails its parent's motion. A damped spring (natural frequency
/// `1 / lag_s`, damping ratio `damping`) tracks the parent bone's own rotation, and the bone is
/// rotated by `gain * (spring - parent rotation)`, so its direction in the world follows the parent
/// with a delay of about `2 * damping * lag_s` and, with `damping` below 0.7, overshoots a little.
/// Chain it down a tail (each segment follows the one before) and the tip whips after the root.
/// The bone needs a `parent` bone that moves (by a sway, twitch, keyframes or another follow). The
/// spring is replayed deterministically at build time, settled onto the loop, so it is loop-safe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    /// Part id of the bone that trails. It must have a `parent` bone.
    pub bone: String,
    /// Seconds of spring lag, 0.02 to 10. About 0.1 is snappy, 0.4 a heavy tail.
    pub lag_s: f64,
    /// Damping ratio, 0.05 to 1.5. 0.3 to 0.6 is springy, 1 is critically damped. Default 0.5.
    #[serde(default = "default_damping")]
    pub damping: f64,
    /// Strength of the trailing, 1 follows exactly, more exaggerates. Default 1.
    #[serde(default = "default_gain")]
    pub gain: f64,
}

/// Weight shift: the body moves side to side by `amplitude_px * sin(..)` pixels (whole pixels) and
/// the head leans the other way by `counter_deg * sin(..)` degrees to keep its balance. Put `body`
/// on the root bone so everything above it moves along.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WeightShift {
    /// Part id of the body bone that slides.
    pub body: String,
    /// Part id of the head bone that counter-rotates. Absent: the head only travels with the body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Peak sideways displacement of the body in pixels (1 to 2 for a cat or a person).
    pub amplitude_px: f64,
    /// Seconds per cycle (a slow 4 to 8). With `canvas.loop` it snaps to a whole number per clip.
    pub period_s: f64,
    /// Start of the cycle as a fraction of it. Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub phase: f64,
    /// Peak counter-rotation of the head in degrees. Default 2.
    #[serde(default = "default_counter")]
    pub counter_deg: f64,
}

/// A procedural motion on one bone (or a pair, for `weight_shift`). The `type` field selects the
/// variant. Motions on the same bone add up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Motion {
    /// Rotate back and forth.
    Sway(Sway),
    /// Translate back and forth.
    Bob(Bob),
    /// Flick and return, at scheduled random times.
    Twitch(Twitch),
    /// Trail the parent bone like a spring.
    Follow(Follow),
    /// Slide the body and counter-rotate the head.
    WeightShift(WeightShift),
}

/// Easing of the segment that starts at a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    /// Constant speed (the default).
    #[default]
    Linear,
    /// Smoothstep: slow out of the key, slow into the next one.
    EaseInOut,
}

/// A keyframe: the bone's pose at time `t`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Time in seconds, within the clip. Strictly increasing along the track.
    pub t: f64,
    /// Rotation in degrees (clockwise positive). Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub deg: f64,
    /// Horizontal translation in pixels, rounded to whole pixels after interpolation. Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dx: f64,
    /// Vertical translation in pixels, rounded like `dx`. Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dy: f64,
    /// Easing from this key to the next. Default `linear`.
    #[serde(default)]
    pub ease: Ease,
}

/// Keyframes of one bone. Values between keys are interpolated; with `canvas.loop` the track wraps
/// from its last key back to its first (over the clip's end), so it loops; without it the pose is
/// held before the first and after the last key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// Part id of the bone.
    pub bone: String,
    /// At least one key, sorted by `t`.
    pub keys: Vec<Key>,
}

/// A step of a [`VariantTrack`]: from time `t` the part shows `variant`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantKey {
    /// Time in seconds, within the clip. Strictly increasing along the track.
    pub t: f64,
    /// Id of one of the part's `variants` to show from `t` on, or `null` to go back to the part's
    /// own `grid`.
    #[serde(default)]
    pub variant: Option<String>,
}

/// Which variant of a part is shown over time (blink, lick, mouth open). Switching is step-wise:
/// there is no interpolation, a key holds until the next one. Before the first key the part shows
/// its own `grid`; with `canvas.loop` the last key holds across the clip's end and into the start
/// until the first key, so the track loops. The part does not need a bone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantTrack {
    /// Id of the part (a part of the sprite that has `variants`).
    pub part: String,
    /// At least one key, sorted by `t` (strictly increasing).
    pub keys: Vec<VariantKey>,
}

impl Motion {
    /// The bones this motion drives or reads, as `(json field, part id)`.
    pub fn bones(&self) -> Vec<(&'static str, &str)> {
        match self {
            Motion::Sway(m) => vec![("bone", &m.bone)],
            Motion::Bob(m) => vec![("bone", &m.bone)],
            Motion::Twitch(m) => vec![("bone", &m.bone)],
            Motion::Follow(m) => vec![("bone", &m.bone)],
            Motion::WeightShift(m) => {
                let mut v: Vec<(&'static str, &str)> = vec![("body", &m.body)];
                if let Some(h) = &m.head {
                    v.push(("head", h));
                }
                v
            }
        }
    }

    /// The periodic signal's period field: `(json field, seconds)`. `follow` has none.
    pub fn period(&self) -> Option<(&'static str, f64)> {
        match self {
            Motion::Sway(m) => Some(("period_s", m.period_s)),
            Motion::Bob(m) => Some(("period_s", m.period_s)),
            Motion::Twitch(m) => Some(("every_s", m.every_s)),
            Motion::WeightShift(m) => Some(("period_s", m.period_s)),
            Motion::Follow(_) => None,
        }
    }

    /// A copy with the period field replaced by `f(period)` (used to snap onto a loop).
    pub fn map_period(&self, f: impl Fn(f64) -> f64) -> Motion {
        let mut m = self.clone();
        match &mut m {
            Motion::Sway(x) => x.period_s = f(x.period_s),
            Motion::Bob(x) => x.period_s = f(x.period_s),
            Motion::Twitch(x) => x.every_s = f(x.every_s),
            Motion::WeightShift(x) => x.period_s = f(x.period_s),
            Motion::Follow(_) => {}
        }
        m
    }

    /// Name of the variant, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Motion::Sway(_) => "sway",
            Motion::Bob(_) => "bob",
            Motion::Twitch(_) => "twitch",
            Motion::Follow(_) => "follow",
            Motion::WeightShift(_) => "weight_shift",
        }
    }
}

type Fail = (&'static str, String, String);

/// Rig checks of a sprite (`scene.sprite.rig_*`), called from `validate` with the composite size.
pub(crate) fn validate_bones(
    sprite: &Sprite,
    w: usize,
    h: usize,
    push: &mut impl FnMut(Fail, String),
) {
    if sprite.bones.is_empty() {
        return;
    }
    if sprite.parts.is_empty() {
        push(
            (
                "scene.sprite.rig_needs_parts",
                "`bones` need a sprite built from `parts`".to_string(),
                "Split the grid into `parts` (a body, a head, a tail) and give each part that moves a bone."
                    .to_string(),
            ),
            "/bones".to_string(),
        );
        return;
    }
    let ids: Vec<&str> = sprite.parts.iter().map(|p| p.id.as_str()).collect();
    let mut seen: Vec<&str> = Vec::new();
    for (i, b) in sprite.bones.iter().enumerate() {
        let bp = format!("/bones/{i}");
        if !ids.contains(&b.part.as_str()) {
            push(
                (
                    "scene.sprite.rig_unknown_part",
                    format!("bone part `{}` is not a part of the sprite", b.part),
                    format!("Set `part` to one of the part ids: {}.", ids.join(", ")),
                ),
                format!("{bp}/part"),
            );
        } else if seen.contains(&b.part.as_str()) {
            push(
                (
                    "scene.sprite.rig_duplicate_bone",
                    format!("part `{}` has more than one bone", b.part),
                    "Give each part at most one bone; split the part in two to move it in two pieces."
                        .to_string(),
                ),
                format!("{bp}/part"),
            );
        }
        seen.push(&b.part);
        let [px, py] = b.pivot;
        if !px.is_finite()
            || !py.is_finite()
            || px < 0.0
            || py < 0.0
            || px > w as f64
            || py > h as f64
        {
            push(
                (
                    "scene.sprite.rig_pivot",
                    format!(
                        "pivot [{px}, {py}] of bone `{}` is outside the {w}x{h} sprite",
                        b.part
                    ),
                    format!(
                        "Put the pivot inside the composite: x from 0 to {w}, y from 0 to {h} (same coordinates as `at`, before the outline's growth)."
                    ),
                ),
                format!("{bp}/pivot"),
            );
        }
        if let Some(parent) = &b.parent
            && !sprite.bones.iter().any(|o| &o.part == parent)
        {
            push(
                (
                    "scene.sprite.rig_unknown_parent",
                    format!("parent `{parent}` of bone `{}` has no bone", b.part),
                    "Set `parent` to the part id of another bone, or remove it to hang the bone off the root."
                        .to_string(),
                ),
                format!("{bp}/parent"),
            );
        }
    }
    // Cycles: follow the parent links from every bone.
    let parent_of = |part: &str| {
        sprite
            .bones
            .iter()
            .find(|b| b.part == part)
            .and_then(|b| b.parent.as_deref())
    };
    let mut reported: BTreeSet<&str> = BTreeSet::new();
    for (i, b) in sprite.bones.iter().enumerate() {
        let mut cur = b.parent.as_deref();
        let mut steps = 0;
        while let Some(p) = cur {
            if p == b.part {
                if reported.insert(&b.part) {
                    push(
                        (
                            "scene.sprite.rig_cycle",
                            format!("bone `{}` is its own ancestor", b.part),
                            "Bones form a tree: a bone's `parent` chain must end at a bone without a parent."
                                .to_string(),
                        ),
                        format!("/bones/{i}/parent"),
                    );
                }
                break;
            }
            steps += 1;
            if steps > sprite.bones.len() {
                break;
            }
            cur = parent_of(p);
        }
    }
}

/// Motion checks of a `sprite_instance` (`scene.layer.motion_*`), with paths relative to the layer.
/// `duration_s` is the clip length.
pub fn validate_motions(
    sprite: &Sprite,
    motions: &[Motion],
    tracks: &[Track],
    variant_tracks: &[VariantTrack],
    duration_s: f64,
) -> Vec<Issue> {
    let mut out = Vec::new();
    let bones: Vec<&str> = sprite.bones.iter().map(|b| b.part.as_str()).collect();
    let bone_hint = if bones.is_empty() {
        format!(
            "sprite `{}` has no `bones`; add a `bones` list to the sprite (one bone per part that moves).",
            sprite.id
        )
    } else {
        format!("use a part id that has a bone: {}.", bones.join(", "))
    };
    let mut bad = |code: &str, path: String, msg: String, hint: String| {
        out.push(Issue::new(code, path, msg, hint));
    };
    let finite = |v: f64| v.is_finite();
    for (i, m) in motions.iter().enumerate() {
        let mp = format!("/motions/{i}");
        for (field, id) in m.bones() {
            if !bones.contains(&id) {
                bad(
                    "scene.layer.motion_unknown_bone",
                    format!("{mp}/{field}"),
                    format!(
                        "{} references `{id}`, which is not a bone of sprite `{}`",
                        m.kind(),
                        sprite.id
                    ),
                    format!("Set `{field}` to a bone: {bone_hint}"),
                );
            }
        }
        let positive = |v: f64| finite(v) && v > 0.0;
        if let Some((field, p)) = m.period()
            && !positive(p)
        {
            bad(
                "scene.layer.motion_period",
                format!("{mp}/{field}"),
                format!("{} {field} {p} is not above 0", m.kind()),
                format!("Set `{field}` to a positive number of seconds."),
            );
        }
        let amp = match m {
            Motion::Sway(x) => Some(x.amplitude_deg),
            Motion::Bob(x) => Some(x.amplitude_px),
            Motion::Twitch(x) => Some(x.amplitude_deg),
            Motion::WeightShift(x) => Some(x.amplitude_px),
            Motion::Follow(_) => None,
        };
        if let Some(a) = amp
            && !finite(a)
        {
            bad(
                "scene.layer.motion_value",
                mp.clone(),
                format!("{} has a non-finite amplitude", m.kind()),
                "Use a finite number for the amplitude.".to_string(),
            );
        }
        match m {
            Motion::Twitch(x) => {
                if !positive(x.duration_s) || (positive(x.every_s) && x.duration_s > x.every_s) {
                    bad(
                        "scene.layer.motion_period",
                        format!("{mp}/duration_s"),
                        format!(
                            "twitch duration_s {} must be above 0 and at most every_s ({})",
                            x.duration_s, x.every_s
                        ),
                        "Set `duration_s` between 0 and `every_s`; 0.15 to 0.4 s reads as a twitch.".to_string(),
                    );
                }
            }
            Motion::Follow(x) => {
                if !finite(x.lag_s) || x.lag_s < FOLLOW_LAG_RANGE.0 || x.lag_s > FOLLOW_LAG_RANGE.1
                {
                    bad(
                        "scene.layer.motion_period",
                        format!("{mp}/lag_s"),
                        format!("follow lag_s {} is outside {} to {}", x.lag_s, FOLLOW_LAG_RANGE.0, FOLLOW_LAG_RANGE.1),
                        "Set `lag_s` between 0.02 and 10 seconds; about 0.1 is snappy, 0.4 a heavy tail.".to_string(),
                    );
                }
                if !finite(x.damping)
                    || x.damping < FOLLOW_DAMPING_RANGE.0
                    || x.damping > FOLLOW_DAMPING_RANGE.1
                {
                    bad(
                        "scene.layer.motion_value",
                        format!("{mp}/damping"),
                        format!("follow damping {} is outside {} to {}", x.damping, FOLLOW_DAMPING_RANGE.0, FOLLOW_DAMPING_RANGE.1),
                        "Set `damping` between 0.05 and 1.5; 0.3 to 0.6 is springy, 1 critically damped.".to_string(),
                    );
                }
                if !finite(x.gain) {
                    bad(
                        "scene.layer.motion_value",
                        format!("{mp}/gain"),
                        "follow gain is not finite".to_string(),
                        "Use a finite `gain`; 1 follows exactly.".to_string(),
                    );
                }
                match sprite.bones.iter().find(|b| b.part == x.bone) {
                    Some(b) if b.parent.is_none() => bad(
                        "scene.layer.motion_follow_root",
                        format!("{mp}/bone"),
                        format!("follow bone `{}` has no parent bone to trail", x.bone),
                        "Give the bone a `parent` in the sprite's `bones`: follow-through trails the parent's motion.".to_string(),
                    ),
                    _ => {}
                }
            }
            Motion::WeightShift(x) => {
                if !finite(x.counter_deg) || !finite(x.phase) {
                    bad(
                        "scene.layer.motion_value",
                        mp.clone(),
                        "weight_shift has a non-finite value".to_string(),
                        "Use finite numbers for `counter_deg` and `phase`.".to_string(),
                    );
                }
            }
            Motion::Sway(Sway { phase, .. }) | Motion::Bob(Bob { phase, .. }) => {
                if !finite(*phase) {
                    bad(
                        "scene.layer.motion_value",
                        format!("{mp}/phase"),
                        format!("{} phase is not finite", m.kind()),
                        "Use a finite `phase` (a fraction of a cycle).".to_string(),
                    );
                }
            }
        }
    }
    for (i, tr) in tracks.iter().enumerate() {
        let tp = format!("/keyframes/{i}");
        if !bones.contains(&tr.bone.as_str()) {
            bad(
                "scene.layer.motion_unknown_bone",
                format!("{tp}/bone"),
                format!(
                    "keyframes reference `{}`, which is not a bone of sprite `{}`",
                    tr.bone, sprite.id
                ),
                format!("Set `bone` to a bone: {bone_hint}"),
            );
        }
        if tr.keys.is_empty() {
            bad(
                "scene.layer.motion_keyframes",
                format!("{tp}/keys"),
                format!("keyframe track of `{}` has no keys", tr.bone),
                "List at least one key `{ \"t\": 0, \"deg\": 0 }`.".to_string(),
            );
        }
        for (j, k) in tr.keys.iter().enumerate() {
            let kp = format!("{tp}/keys/{j}");
            if !finite(k.t) || k.t < 0.0 || k.t > duration_s {
                bad(
                    "scene.layer.motion_keyframes",
                    format!("{kp}/t"),
                    format!("key time {} is outside the clip (0 to {duration_s} s)", k.t),
                    "Keep every key `t` between 0 and the scene's `duration_s`.".to_string(),
                );
            } else if j > 0 && k.t <= tr.keys[j - 1].t {
                bad(
                    "scene.layer.motion_keyframes",
                    format!("{kp}/t"),
                    format!(
                        "key time {} is not after the previous key ({})",
                        k.t,
                        tr.keys[j - 1].t
                    ),
                    "Sort the keys by `t`, strictly increasing.".to_string(),
                );
            }
            if !finite(k.deg) || !finite(k.dx) || !finite(k.dy) {
                bad(
                    "scene.layer.motion_value",
                    kp,
                    "key has a non-finite value".to_string(),
                    "Use finite numbers for `deg`, `dx` and `dy`.".to_string(),
                );
            }
        }
    }
    let mut seen_parts: Vec<&str> = Vec::new();
    for (i, vt) in variant_tracks.iter().enumerate() {
        let tp = format!("/variant_tracks/{i}");
        let part = sprite.parts.iter().find(|p| p.id == vt.part);
        if part.is_none() {
            let ids: Vec<&str> = sprite
                .parts
                .iter()
                .filter(|p| !p.variants.is_empty())
                .map(|p| p.id.as_str())
                .collect();
            bad(
                "scene.layer.variant_unknown_part",
                format!("{tp}/part"),
                format!(
                    "variant track references `{}`, which is not a part of sprite `{}`",
                    vt.part, sprite.id
                ),
                if ids.is_empty() {
                    format!(
                        "sprite `{}` has no part with `variants`; add `variants` to a part first.",
                        sprite.id
                    )
                } else {
                    format!("Set `part` to a part with variants: {}.", ids.join(", "))
                },
            );
        } else if seen_parts.contains(&vt.part.as_str()) {
            bad(
                "scene.layer.variant_track_duplicate",
                format!("{tp}/part"),
                format!(
                    "part `{}` already has a variant track on this instance",
                    vt.part
                ),
                "Merge the keys into one track per part.".to_string(),
            );
        }
        seen_parts.push(&vt.part);
        if vt.keys.is_empty() {
            bad(
                "scene.layer.variant_keyframes",
                format!("{tp}/keys"),
                format!("variant track of `{}` has no keys", vt.part),
                "List at least one key `{ \"t\": 0, \"variant\": \"eyes_closed\" }`.".to_string(),
            );
        }
        for (j, k) in vt.keys.iter().enumerate() {
            let kp = format!("{tp}/keys/{j}");
            if !finite(k.t) || k.t < 0.0 || k.t > duration_s {
                bad(
                    "scene.layer.variant_keyframes",
                    format!("{kp}/t"),
                    format!("key time {} is outside the clip (0 to {duration_s} s)", k.t),
                    "Keep every key `t` between 0 and the scene's `duration_s`.".to_string(),
                );
            } else if j > 0 && k.t <= vt.keys[j - 1].t {
                bad(
                    "scene.layer.variant_keyframes",
                    format!("{kp}/t"),
                    format!(
                        "key time {} is not after the previous key ({})",
                        k.t,
                        vt.keys[j - 1].t
                    ),
                    "Sort the keys by `t`, strictly increasing.".to_string(),
                );
            }
            if let (Some(part), Some(v)) = (part, &k.variant)
                && !part.variants.iter().any(|x| x.id == *v)
            {
                let ids: Vec<&str> = part.variants.iter().map(|x| x.id.as_str()).collect();
                bad(
                    "scene.layer.variant_unknown",
                    format!("{kp}/variant"),
                    format!("part `{}` has no variant `{v}`", part.id),
                    if ids.is_empty() {
                        format!(
                            "Add `{v}` to the part's `variants`, or use null for the part's own grid."
                        )
                    } else {
                        format!(
                            "Use one of: {}, or null for the part's own grid.",
                            ids.join(", ")
                        )
                    },
                );
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Evaluation

/// Clip facts the rig needs.
#[derive(Debug, Clone, Copy)]
pub struct Clip {
    pub duration_s: f64,
    pub fps: f64,
    /// `canvas.loop`: every signal wraps over the clip.
    pub looped: bool,
}

/// World transform of a part: rotation by `deg` (clockwise positive on screen) about the origin of
/// the composite, then translation by `(tx, ty)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartPose {
    pub deg: f64,
    pub tx: f64,
    pub ty: f64,
}

const IDENTITY: PartPose = PartPose {
    deg: 0.0,
    tx: 0.0,
    ty: 0.0,
};

/// Size of the raster the rig draws into and where the composite sits in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    /// Columns and rows of the canvas left of and above the composite's top-left cell.
    pub left: usize,
    pub top: usize,
}

enum Sig {
    Sway {
        a: f64,
        p: f64,
        ph: f64,
    },
    Bob {
        a: f64,
        p: f64,
        ph: f64,
        axis: Axis,
    },
    /// Pulse start times (seconds), duration, amplitude.
    Twitch {
        starts: Vec<f64>,
        dur: f64,
        a: f64,
    },
    Keys(Vec<Key>),
    Shift {
        a: f64,
        p: f64,
        ph: f64,
    },
    Counter {
        a: f64,
        p: f64,
        ph: f64,
    },
    Follow {
        table: usize,
        gain: f64,
    },
}

struct BoneRt {
    parent: Option<usize>,
    pivot: [f64; 2],
    sigs: Vec<Sig>,
}

/// One sampled spring response over the clip.
struct Table {
    /// Spring state at each solver step.
    values: Vec<f64>,
}

/// A rig bound to a sprite: evaluates poses and rasterises them.
pub struct Rig {
    /// Per part (draw order): its own grid at index 0, then its variants.
    frames: Vec<Vec<RFrame>>,
    /// Per part: the variant track as `(t, frame index)` (0 is the part's own grid).
    vtracks: Vec<Vec<(f64, usize)>>,
    bones: Vec<BoneRt>,
    /// Bone index of each part.
    bone_of_part: Vec<Option<usize>>,
    tables: Vec<Table>,
    steps_per_clip: usize,
    clip: Clip,
    pad: i32,
    outline: Option<u32>,
    canvas: Canvas,
    moving: bool,
    rest_bounds: Option<[usize; 4]>,
}

/// A grid a part can show: its own or a variant, placed in the final grid.
struct RFrame {
    x: i32,
    y: i32,
    width: usize,
    height: usize,
    cells: Vec<Option<u32>>,
    /// Opaque bounds in its own cells.
    bounds: Option<[usize; 4]>,
    /// Scale2x^3 raster of a boned part's frame (`UP * width` by `UP * height`); empty otherwise.
    up: Vec<u32>,
}

fn mulberry(seed: u32) -> f64 {
    let a = seed.wrapping_add(0x6D2B_79F5);
    let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
    f64::from(t ^ (t >> 14)) / 4_294_967_296.0
}

/// Pulse start times of a twitch over a clip of `t_clip` seconds.
fn twitch_starts(every_s: f64, duration_s: f64, seed: u32, t_clip: f64) -> Vec<f64> {
    let n = ((t_clip / every_s).round() as usize).max(1);
    let slot = t_clip / n as f64;
    (0..n)
        .map(|k| {
            let r = mulberry(
                seed ^ (k as u32)
                    .wrapping_mul(0x9E37_79B1)
                    .wrapping_add(0x85EB_CA6B),
            );
            k as f64 * slot + r * (slot - duration_s).max(0.0)
        })
        .collect()
}

fn ease(e: Ease, u: f64) -> f64 {
    match e {
        Ease::Linear => u,
        Ease::EaseInOut => u * u * (3.0 - 2.0 * u),
    }
}

/// Keyframe value `(deg, dx, dy)` at `t`.
fn key_value(keys: &[Key], t: f64, clip: Clip) -> (f64, f64, f64) {
    let v = |k: &Key| (k.deg, k.dx, k.dy);
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
        return (0.0, 0.0, 0.0);
    };
    if keys.len() == 1 {
        return v(first);
    }
    let dur = clip.duration_s;
    let (a, b, ta, tb, tt);
    if clip.looped {
        let tc = t.rem_euclid(dur);
        if tc >= last.t {
            (a, b, ta, tb, tt) = (last, first, last.t, first.t + dur, tc);
        } else if tc < first.t {
            (a, b, ta, tb, tt) = (last, first, last.t - dur, first.t, tc);
        } else {
            let i = keys.partition_point(|k| k.t <= tc) - 1;
            (a, b, ta, tb, tt) = (&keys[i], &keys[i + 1], keys[i].t, keys[i + 1].t, tc);
        }
    } else if t <= first.t {
        return v(first);
    } else if t >= last.t {
        return v(last);
    } else {
        let i = keys.partition_point(|k| k.t <= t) - 1;
        (a, b, ta, tb, tt) = (&keys[i], &keys[i + 1], keys[i].t, keys[i + 1].t, t);
    }
    let span = tb - ta;
    let u = if span > 1e-12 {
        ease(a.ease, ((tt - ta) / span).clamp(0.0, 1.0))
    } else {
        1.0
    };
    (
        a.deg + (b.deg - a.deg) * u,
        a.dx + (b.dx - a.dx) * u,
        a.dy + (b.dy - a.dy) * u,
    )
}

impl Rig {
    /// Build the rig of `sprite` for an instance with these (already loop-snapped) `motions` and
    /// keyframe `tracks`. `headroom` is the extra rows to keep above the sprite (a breath lifts a
    /// block of rows that high). Fails on a bone name the sprite does not have.
    pub fn new(
        expanded: &Expanded,
        sprite: &Sprite,
        motions: &[Motion],
        tracks: &[Track],
        variant_tracks: &[VariantTrack],
        clip: Clip,
        headroom: usize,
    ) -> Result<Rig, String> {
        let part_idx = |id: &str| expanded.parts.iter().position(|p| p.id == id);
        let pad = expanded.pad as f64;
        // Bones in parent-first order.
        let mut order: Vec<&Bone> = Vec::new();
        let mut left: Vec<&Bone> = sprite.bones.iter().collect();
        while !left.is_empty() {
            let before = left.len();
            let mut rest = Vec::new();
            for b in left {
                let ready = match &b.parent {
                    None => true,
                    Some(p) => order.iter().any(|o| &o.part == p),
                };
                if ready {
                    order.push(b);
                } else {
                    rest.push(b);
                }
            }
            left = rest;
            if left.len() == before {
                return Err("bone parents form a cycle".to_string());
            }
        }
        let bone_idx = |id: &str| order.iter().position(|b| b.part == id);
        let mut bones = Vec::new();
        let mut bone_of_part = vec![None; expanded.parts.len()];
        for (bi, b) in order.iter().enumerate() {
            let part = part_idx(&b.part).ok_or_else(|| format!("unknown part `{}`", b.part))?;
            bone_of_part[part] = Some(bi);
            bones.push(BoneRt {
                parent: b.parent.as_deref().and_then(bone_idx),
                pivot: [b.pivot[0] + pad, b.pivot[1] + pad],
                sigs: Vec::new(),
            });
        }
        let frames = (clip.duration_s * clip.fps).round().max(1.0) as usize;
        let mut rig = Rig {
            frames: Vec::new(),
            vtracks: vec![Vec::new(); expanded.parts.len()],
            bones,
            bone_of_part,
            tables: Vec::new(),
            steps_per_clip: frames,
            clip,
            pad: expanded.pad as i32,
            outline: expanded.outline,
            canvas: Canvas {
                width: expanded.width,
                height: expanded.height,
                left: 0,
                top: 0,
            },
            moving: false,
            rest_bounds: None,
        };
        let find = |id: &str| bone_idx(id).ok_or_else(|| format!("unknown bone `{id}`"));
        // Non-follow signals first, then the follow springs in bone order.
        let mut follows: Vec<(usize, &Follow)> = Vec::new();
        for m in motions {
            match m {
                Motion::Sway(x) => {
                    let b = find(&x.bone)?;
                    rig.bones[b].sigs.push(Sig::Sway {
                        a: x.amplitude_deg,
                        p: x.period_s,
                        ph: x.phase,
                    });
                }
                Motion::Bob(x) => {
                    let b = find(&x.bone)?;
                    rig.bones[b].sigs.push(Sig::Bob {
                        a: x.amplitude_px,
                        p: x.period_s,
                        ph: x.phase,
                        axis: x.axis,
                    });
                }
                Motion::Twitch(x) => {
                    let b = find(&x.bone)?;
                    rig.bones[b].sigs.push(Sig::Twitch {
                        starts: twitch_starts(x.every_s, x.duration_s, x.seed, clip.duration_s),
                        dur: x.duration_s,
                        a: x.amplitude_deg,
                    });
                }
                Motion::WeightShift(x) => {
                    let b = find(&x.body)?;
                    rig.bones[b].sigs.push(Sig::Shift {
                        a: x.amplitude_px,
                        p: x.period_s,
                        ph: x.phase,
                    });
                    if let Some(h) = &x.head {
                        let hb = find(h)?;
                        rig.bones[hb].sigs.push(Sig::Counter {
                            a: -x.counter_deg * x.amplitude_px.signum(),
                            p: x.period_s,
                            ph: x.phase,
                        });
                    }
                }
                Motion::Follow(x) => follows.push((find(&x.bone)?, x)),
            }
        }
        for tr in tracks {
            let b = find(&tr.bone)?;
            rig.bones[b].sigs.push(Sig::Keys(tr.keys.clone()));
        }
        follows.sort_by_key(|(b, _)| *b);
        for (b, f) in follows {
            let parent = rig.bones[b]
                .parent
                .ok_or_else(|| format!("follow bone `{}` has no parent", f.bone))?;
            let table = rig.follow_table(parent, f);
            rig.tables.push(table);
            let idx = rig.tables.len() - 1;
            rig.bones[b].sigs.push(Sig::Follow {
                table: idx,
                gain: f.gain,
            });
        }
        for vt in variant_tracks {
            let i = part_idx(&vt.part).ok_or_else(|| format!("unknown part `{}`", vt.part))?;
            let ex = &expanded.parts[i];
            let mut keys = Vec::new();
            for k in &vt.keys {
                let fi = match &k.variant {
                    None => 0,
                    Some(v) => {
                        1 + ex
                            .variants
                            .iter()
                            .position(|x| x.id == *v)
                            .ok_or_else(|| format!("part `{}` has no variant `{v}`", vt.part))?
                    }
                };
                keys.push((k.t, fi));
            }
            rig.vtracks[i] = keys;
        }
        rig.moving = rig.bones.iter().any(|b| !b.sigs.is_empty())
            || rig.vtracks.iter().any(|v| !v.is_empty());

        let boned_moving = |i: usize| rig.bone_of_part[i].is_some() && rig.moving;
        rig.frames = expanded
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let own = (p.x, p.y, p.width, p.height, &p.cells);
                std::iter::once(own)
                    .chain(
                        p.variants
                            .iter()
                            .map(|v| (v.x, v.y, v.width, v.height, &v.cells)),
                    )
                    .map(|(x, y, width, height, cells)| RFrame {
                        x,
                        y,
                        width,
                        height,
                        cells: cells.clone(),
                        bounds: opaque_bounds(cells, width, height),
                        up: if boned_moving(i) {
                            upscale8(cells, width, height)
                        } else {
                            Vec::new()
                        },
                    })
                    .collect()
            })
            .collect();
        rig.rest_bounds = composite_bounds(expanded);
        if rig.moving {
            rig.canvas = rig.measure_canvas(expanded.width, expanded.height, headroom);
        }
        Ok(rig)
    }

    /// Whether any motion or keyframe is set (otherwise the sprite is just its rest pose).
    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// The raster size and the composite's place in it.
    pub fn canvas(&self) -> Canvas {
        self.canvas
    }

    /// Opaque bounds `[x0, y0, x1, y1)` of the rest pose in canvas cells (`None` when empty).
    pub fn rest_bounds(&self) -> Option<[usize; 4]> {
        self.rest_bounds.map(|[x0, y0, x1, y1]| {
            [
                x0 + self.canvas.left,
                y0 + self.canvas.top,
                x1 + self.canvas.left,
                y1 + self.canvas.top,
            ]
        })
    }

    /// Local pose of bone `b` at `t`: rotation degrees and whole-pixel translation.
    fn local(&self, b: usize, t: f64) -> (f64, f64, f64) {
        let (mut deg, mut dx, mut dy) = (0.0, 0.0, 0.0);
        for s in &self.bones[b].sigs {
            match s {
                Sig::Sway { a, p, ph } => deg += a * (TAU * (t / p + ph)).sin(),
                Sig::Bob { a, p, ph, axis } => {
                    let v = a * (TAU * (t / p + ph)).sin();
                    match axis {
                        Axis::X => dx += v,
                        Axis::Y => dy += v,
                    }
                }
                Sig::Twitch { starts, dur, a } => {
                    let period = self.clip.duration_s;
                    for s0 in starts {
                        let tau = (t - s0).rem_euclid(period);
                        if tau < *dur {
                            deg += a * (PI * tau / dur).sin();
                        }
                    }
                }
                Sig::Keys(keys) => {
                    let (d, x, y) = key_value(keys, t, self.clip);
                    deg += d;
                    dx += x;
                    dy += y;
                }
                Sig::Shift { a, p, ph } => dx += a * (TAU * (t / p + ph)).sin(),
                Sig::Counter { a, p, ph } => deg += a * (TAU * (t / p + ph)).sin(),
                Sig::Follow { table, gain } => {
                    if let Some(tab) = self.tables.get(*table) {
                        // The spring tracks the parent's rotation; the bone gets the difference.
                        let parent = self.bones[b].parent.expect("follow has a parent");
                        let driver = self.local(parent, t).0;
                        deg += gain * (self.table_at(tab, t) - driver);
                    }
                }
            }
        }
        (deg, dx.round(), dy.round())
    }

    /// Index into `frames[part]` shown at `t` (0 is the part's own grid). Step-wise: the last key
    /// at or before `t` holds; before the first key a looped clip shows the last key, otherwise the
    /// part's own grid.
    fn frame_at(&self, part: usize, t: f64) -> usize {
        const EPS: f64 = 1e-9;
        let keys = &self.vtracks[part];
        let tc = if self.clip.looped {
            t.rem_euclid(self.clip.duration_s)
        } else {
            t
        };
        match keys.iter().rposition(|(kt, _)| *kt <= tc + EPS) {
            Some(i) => keys[i].1,
            None if self.clip.looped => keys.last().map_or(0, |k| k.1),
            None => 0,
        }
    }

    fn table_at(&self, tab: &Table, t: f64) -> f64 {
        let m = tab.values.len();
        if self.clip.looped {
            let n = m as f64;
            let u = (t / self.clip.duration_s).rem_euclid(1.0) * n;
            let i = (u.floor() as usize).min(m - 1);
            let f = u - u.floor();
            let a = tab.values[i];
            let b = tab.values[(i + 1) % m];
            a + (b - a) * f
        } else {
            let u = (t / self.clip.duration_s).clamp(0.0, 1.0) * (m - 1) as f64;
            let i = (u.floor() as usize).min(m - 1);
            let f = u - u.floor();
            let a = tab.values[i];
            let b = tab.values[(i + 1).min(m - 1)];
            a + (b - a) * f
        }
    }

    /// Replay the spring that makes bone `f.bone` trail `parent`, settled onto the loop.
    fn follow_table(&self, parent: usize, f: &Follow) -> Table {
        let c = self.clip;
        let frames = self.steps_per_clip;
        let omega = 1.0 / f.lag_s;
        let zeta = f.damping;
        let sub = (((omega / c.fps) / 0.15).ceil() as usize).clamp(2, 64);
        let m = frames * sub;
        let dt = c.duration_s / m as f64;
        let loops = if c.looped {
            ((10.0 / (zeta * omega * c.duration_s)).ceil() as usize + 1).clamp(3, 200)
        } else {
            1
        };
        let drive = |t: f64| self.local(parent, t).0;
        let mut phi = drive(0.0);
        let mut vel = 0.0;
        let mut values = Vec::with_capacity(m + 1);
        for l in 0..loops {
            for i in 0..m {
                let t = i as f64 * dt;
                if l == loops - 1 {
                    values.push(phi);
                }
                let x = drive(t);
                let acc = omega * omega * (x - phi) - 2.0 * zeta * omega * vel;
                vel += acc * dt;
                phi += vel * dt;
            }
        }
        if !c.looped {
            values.push(phi);
        }
        Table { values }
    }

    /// World poses of every part at `t`, in part (draw) order. Parts without a bone stay at rest.
    pub fn pose(&self, t: f64) -> Vec<PartPose> {
        let mut world: Vec<PartPose> = Vec::with_capacity(self.bones.len());
        for (bi, b) in self.bones.iter().enumerate() {
            let (deg, dx, dy) = self.local(bi, t);
            let th = deg.to_radians();
            let (s, c) = th.sin_cos();
            let [px, py] = b.pivot;
            // Local: x -> R(th)(x - P) + P + d  =  R(th) x + (P + d - R(th) P).
            let lx = px + dx - (c * px - s * py);
            let ly = py + dy - (s * px + c * py);
            let w = match b.parent {
                None => PartPose {
                    deg,
                    tx: lx,
                    ty: ly,
                },
                Some(p) => {
                    let pw = world[p];
                    let (ps, pc) = pw.deg.to_radians().sin_cos();
                    PartPose {
                        deg: pw.deg + deg,
                        tx: pc * lx - ps * ly + pw.tx,
                        ty: ps * lx + pc * ly + pw.ty,
                    }
                }
            };
            world.push(w);
        }
        (0..self.frames.len())
            .map(|i| match self.bone_of_part[i] {
                Some(b) => {
                    let mut w = world[b];
                    if w.deg.abs() < MIN_DEG {
                        w.deg = 0.0;
                    }
                    w
                }
                None => IDENTITY,
            })
            .collect()
    }

    /// Canvas big enough for every frame's posed parts, the outline and the breath headroom.
    fn measure_canvas(&self, w: usize, h: usize, headroom: usize) -> Canvas {
        let frames = self.steps_per_clip;
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for n in 0..frames {
            let poses = self.pose(n as f64 / self.clip.fps);
            for (i, (fs, pose)) in self.frames.iter().zip(&poses).enumerate() {
                if self.bone_of_part[i].is_none() {
                    continue;
                }
                let p = &fs[self.frame_at(i, n as f64 / self.clip.fps)];
                let Some([ox0, oy0, ox1, oy1]) = p.bounds else {
                    continue;
                };
                let (sx, sy) = (f64::from(p.x), f64::from(p.y));
                let corners = [
                    (sx + ox0 as f64, sy + oy0 as f64),
                    (sx + ox1 as f64, sy + oy0 as f64),
                    (sx + ox0 as f64, sy + oy1 as f64),
                    (sx + ox1 as f64, sy + oy1 as f64),
                ];
                let (s, c) = pose.deg.to_radians().sin_cos();
                let (tx, ty) = if pose.deg == 0.0 {
                    (pose.tx.round(), pose.ty.round())
                } else {
                    (pose.tx, pose.ty)
                };
                for (cx, cy) in corners {
                    let (wx, wy) = (c * cx - s * cy + tx, s * cx + c * cy + ty);
                    x0 = x0.min(wx);
                    y0 = y0.min(wy);
                    x1 = x1.max(wx);
                    y1 = y1.max(wy);
                }
            }
        }
        // The outline grows the posed silhouette by `pad`; whatever sticks out of the composite
        // (which already holds the rest pose and its outline) needs canvas.
        let pad = f64::from(self.pad);
        let need = |v: f64| v.max(0.0).ceil() as usize;
        let (left, top, right, bottom) = if x1 >= x0 {
            (
                need(pad - x0 - 1e-9),
                need(pad - y0 - 1e-9),
                need(x1 + pad - w as f64 - 1e-9),
                need(y1 + pad - h as f64 - 1e-9),
            )
        } else {
            (0, 0, 0, 0)
        };
        let top = top + headroom;
        Canvas {
            width: left + w + right,
            height: top + h + bottom,
            left,
            top,
        }
    }

    /// The canvas cells (row-major indices into a [`Rig::canvas`] raster) each part covers at `t`,
    /// in part (draw) order: the frame it shows at `t` (variant tracks apply), placed by its pose
    /// when `posed`, at rest otherwise. Rotated parts are sampled at cell centres (nearest), which
    /// is enough to measure overlaps; [`Rig::raster`] draws the exact picture.
    pub fn part_cells(&self, t: f64, posed: bool) -> Vec<Vec<usize>> {
        let cv = self.canvas;
        let poses = if posed {
            self.pose(t)
        } else {
            vec![IDENTITY; self.frames.len()]
        };
        let (left, top) = (cv.left as f64, cv.top as f64);
        self.frames
            .iter()
            .enumerate()
            .map(|(i, fs)| {
                let p = &fs[self.frame_at(i, t)];
                let pose = poses[i];
                let mut out = Vec::new();
                if pose.deg == 0.0 {
                    let ox = p.x + pose.tx.round() as i32 + cv.left as i32;
                    let oy = p.y + pose.ty.round() as i32 + cv.top as i32;
                    for y in 0..p.height {
                        for x in 0..p.width {
                            let (cx, cy) = (ox + x as i32, oy + y as i32);
                            if p.cells[y * p.width + x].is_some()
                                && cx >= 0
                                && cy >= 0
                                && (cx as usize) < cv.width
                                && (cy as usize) < cv.height
                            {
                                out.push(cy as usize * cv.width + cx as usize);
                            }
                        }
                    }
                    return out;
                }
                let (s, c) = pose.deg.to_radians().sin_cos();
                let (ox, oy) = (f64::from(p.x), f64::from(p.y));
                for yy in 0..cv.height {
                    for xx in 0..cv.width {
                        let qx = xx as f64 + 0.5 - left - pose.tx;
                        let qy = yy as f64 + 0.5 - top - pose.ty;
                        let lx = c * qx + s * qy - ox;
                        let ly = -s * qx + c * qy - oy;
                        if lx < 0.0 || ly < 0.0 {
                            continue;
                        }
                        let (ix, iy) = (lx as usize, ly as usize);
                        if ix < p.width && iy < p.height && p.cells[iy * p.width + ix].is_some() {
                            out.push(yy * cv.width + xx);
                        }
                    }
                }
                out
            })
            .collect()
    }

    /// The posed sprite at `t`: `canvas().width * canvas().height` palette indices (`NO_CELL` for
    /// transparent), row-major, outline included.
    pub fn raster(&self, t: f64) -> Vec<u32> {
        let cv = self.canvas;
        let poses = self.pose(t);
        let rotated = poses.iter().any(|p| p.deg != 0.0);
        let mut out = if rotated {
            self.raster_rotated(&poses, t)
        } else {
            let mut out = vec![NO_CELL; cv.width * cv.height];
            for (i, fs) in self.frames.iter().enumerate() {
                let p = &fs[self.frame_at(i, t)];
                let ox = p.x + poses[i].tx.round() as i32 + cv.left as i32;
                let oy = p.y + poses[i].ty.round() as i32 + cv.top as i32;
                for y in 0..p.height {
                    for x in 0..p.width {
                        if let Some(c) = p.cells[y * p.width + x] {
                            let (cx, cy) = (ox + x as i32, oy + y as i32);
                            if cx >= 0
                                && cy >= 0
                                && (cx as usize) < cv.width
                                && (cy as usize) < cv.height
                            {
                                out[cy as usize * cv.width + cx as usize] = c;
                            }
                        }
                    }
                }
            }
            out
        };
        if let Some(oc) = self.outline {
            add_outline(&mut out, cv.width, cv.height, oc);
        }
        out
    }

    fn raster_rotated(&self, poses: &[PartPose], t: f64) -> Vec<u32> {
        let cv = self.canvas;
        let (w8, h8) = (cv.width * UP, cv.height * UP);
        let mut big = vec![NO_CELL; w8 * h8];
        for (i, fs) in self.frames.iter().enumerate() {
            let p = &fs[self.frame_at(i, t)];
            let pose = poses[i];
            if pose.deg == 0.0 {
                let ox = p.x + pose.tx.round() as i32 + cv.left as i32;
                let oy = p.y + pose.ty.round() as i32 + cv.top as i32;
                for y in 0..p.height {
                    for x in 0..p.width {
                        let Some(c) = p.cells[y * p.width + x] else {
                            continue;
                        };
                        let (cx, cy) = (ox + x as i32, oy + y as i32);
                        if cx < 0 || cy < 0 || cx as usize >= cv.width || cy as usize >= cv.height {
                            continue;
                        }
                        for dy in 0..UP {
                            let row = (cy as usize * UP + dy) * w8 + cx as usize * UP;
                            big[row..row + UP].fill(c);
                        }
                    }
                }
                continue;
            }
            let up = &p.up;
            let (uw, uh) = (p.width * UP, p.height * UP);
            let (s, c) = pose.deg.to_radians().sin_cos();
            let (ox, oy) = (f64::from(p.x), f64::from(p.y));
            // Bounds of the rotated part in canvas cells.
            let corners = [
                (0.0, 0.0),
                (p.width as f64, 0.0),
                (0.0, p.height as f64),
                (p.width as f64, p.height as f64),
            ];
            let (mut bx0, mut by0, mut bx1, mut by1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for (cx, cy) in corners {
                let (x, y) = (cx + ox, cy + oy);
                let wx = c * x - s * y + pose.tx + cv.left as f64;
                let wy = s * x + c * y + pose.ty + cv.top as f64;
                bx0 = bx0.min(wx);
                by0 = by0.min(wy);
                bx1 = bx1.max(wx);
                by1 = by1.max(wy);
            }
            let px0 = ((bx0 * UP as f64).floor() as i64 - 1).max(0) as usize;
            let py0 = ((by0 * UP as f64).floor() as i64 - 1).max(0) as usize;
            let px1 = (((bx1 * UP as f64).ceil() as i64) + 1)
                .min(w8 as i64)
                .max(0) as usize;
            let py1 = (((by1 * UP as f64).ceil() as i64) + 1)
                .min(h8 as i64)
                .max(0) as usize;
            for yy in py0..py1 {
                for xx in px0..px1 {
                    // Pixel centre in composite cells, back through the inverse transform.
                    let qx = (xx as f64 + 0.5) / UP as f64 - cv.left as f64 - pose.tx;
                    let qy = (yy as f64 + 0.5) / UP as f64 - cv.top as f64 - pose.ty;
                    let lx = (c * qx + s * qy - ox) * UP as f64;
                    let ly = (-s * qx + c * qy - oy) * UP as f64;
                    if lx < 0.0 || ly < 0.0 {
                        continue;
                    }
                    let (ix, iy) = (lx as usize, ly as usize);
                    if ix >= uw || iy >= uh {
                        continue;
                    }
                    let v = up[iy * uw + ix];
                    if v != NO_CELL {
                        big[yy * w8 + xx] = v;
                    }
                }
            }
        }
        downsample(&big, cv.width, cv.height)
    }
}

/// Opaque bounds `[x0, y0, x1, y1)` of a part's cells.
fn opaque_bounds(cells: &[Option<u32>], width: usize, height: usize) -> Option<[usize; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..height {
        for x in 0..width {
            if cells[y * width + x].is_some() {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x1 > x0).then_some([x0, y0, x1, y1])
}

fn composite_bounds(e: &Expanded) -> Option<[usize; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..e.height {
        for x in 0..e.width {
            if e.cells[y * e.width + x].is_some() {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x1 > x0).then_some([x0, y0, x1, y1])
}

/// Three Scale2x (EPX) passes: `8w` by `8h`. Neighbours outside the part repeat the edge cell, so a
/// part's cut edge stays straight.
fn upscale8(cells: &[Option<u32>], w: usize, h: usize) -> Vec<u32> {
    let mut cur: Vec<u32> = cells.iter().map(|c| c.unwrap_or(NO_CELL)).collect();
    let (mut cw, mut ch) = (w, h);
    for _ in 0..3 {
        let mut next = vec![NO_CELL; cw * 2 * ch * 2];
        for y in 0..ch {
            for x in 0..cw {
                let p = cur[y * cw + x];
                let a = if y > 0 { cur[(y - 1) * cw + x] } else { p };
                let d = if y + 1 < ch { cur[(y + 1) * cw + x] } else { p };
                let c = if x > 0 { cur[y * cw + x - 1] } else { p };
                let b = if x + 1 < cw { cur[y * cw + x + 1] } else { p };
                let (mut e0, mut e1, mut e2, mut e3) = (p, p, p, p);
                if c == a && c != d && a != b {
                    e0 = a;
                }
                if a == b && a != c && b != d {
                    e1 = b;
                }
                if d == c && d != b && c != a {
                    e2 = c;
                }
                if b == d && b != a && d != c {
                    e3 = d;
                }
                let o = 2 * y * (cw * 2) + 2 * x;
                next[o] = e0;
                next[o + 1] = e1;
                next[o + cw * 2] = e2;
                next[o + cw * 2 + 1] = e3;
            }
        }
        cur = next;
        cw *= 2;
        ch *= 2;
    }
    cur
}

/// Majority colour of every 8x8 block; transparent when under half of it is opaque.
fn downsample(big: &[u32], w: usize, h: usize) -> Vec<u32> {
    let w8 = w * UP;
    let mut out = vec![NO_CELL; w * h];
    let mut tally: Vec<(u32, u32)> = Vec::with_capacity(UP * UP);
    for y in 0..h {
        for x in 0..w {
            tally.clear();
            let mut opaque = 0;
            for dy in 0..UP {
                let row = (y * UP + dy) * w8 + x * UP;
                for &v in &big[row..row + UP] {
                    if v == NO_CELL {
                        continue;
                    }
                    opaque += 1;
                    match tally.iter_mut().find(|(c, _)| *c == v) {
                        Some(e) => e.1 += 1,
                        None => tally.push((v, 1)),
                    }
                }
            }
            if opaque * 2 >= UP * UP {
                let mut best = tally[0];
                for e in &tally[1..] {
                    if e.1 > best.1 {
                        best = *e;
                    }
                }
                out[y * w + x] = best.0;
            }
        }
    }
    out
}

/// Colour the transparent cells that touch an opaque cell on a side.
fn add_outline(cells: &mut [u32], w: usize, h: usize, colour: u32) {
    let opaque = |cells: &[u32], x: i64, y: i64| {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && cells[y as usize * w + x as usize] != NO_CELL
    };
    let mut edge = Vec::new();
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            if !opaque(cells, x, y)
                && (opaque(cells, x - 1, y)
                    || opaque(cells, x + 1, y)
                    || opaque(cells, x, y - 1)
                    || opaque(cells, x, y + 1))
            {
                edge.push(y as usize * w + x as usize);
            }
        }
    }
    for i in edge {
        cells[i] = colour;
    }
}
