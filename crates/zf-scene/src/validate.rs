//! Semantic validation: every rule JSON Schema cannot express. Collects all errors.

use crate::model::*;
use crate::{SceneSummary, loop_snaps, sim_substeps};
use std::collections::HashSet;
use zf_core::{Issue, Outcome, Reported};

/// A number with at most 4 decimals and no trailing zeros, for messages.
fn trim(v: f64) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Escape a key for use in a JSON pointer.
pub(crate) fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Parse `#rrggbb` (any case).
fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let digits = s.strip_prefix('#')?;
    if digits.len() != 6 || !digits.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(digits, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// sRGB to OKLab.
fn oklab(rgb: [u8; 3]) -> [f64; 3] {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (lin(rgb[0]), lin(rgb[1]), lin(rgb[2]));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

struct Validator<'a> {
    scene: &'a Scene,
    /// Parsed palette; `None` for invalid entries.
    pal: Vec<Option<[u8; 3]>>,
    errors: Vec<Issue>,
    warnings: Vec<Issue>,
}

/// Validate a parsed scene. Returns every error found, or the summary plus warnings.
pub fn validate(scene: &Scene) -> Outcome<SceneSummary> {
    let mut v = Validator {
        scene,
        pal: scene.palette.iter().map(|h| parse_hex(h)).collect(),
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    v.header();
    v.palette();
    v.ids();
    v.colors();
    v.references();
    v.sprites();
    v.geometry();
    v.lighting();
    v.water();
    v.looping();
    v.overlays();
    if !v.errors.is_empty() {
        return Err(v.errors);
    }
    let c = &scene.canvas;
    Ok(Reported {
        data: SceneSummary {
            name: scene.name.clone(),
            duration_s: c.duration_s,
            fps: c.fps,
            frames: (c.duration_s * f64::from(c.fps)).round() as u32,
            internal: [c.internal_w, c.internal_h],
            scale: c.scale,
            palette_len: scene.palette.len(),
            layers: scene.layers.len(),
        },
        warnings: v.warnings,
    })
}

impl Validator<'_> {
    fn err(
        &mut self,
        code: &str,
        path: impl Into<String>,
        msg: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.errors.push(Issue::new(code, path, msg, hint));
    }

    fn warn(
        &mut self,
        code: &str,
        path: impl Into<String>,
        msg: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.warnings.push(Issue::new(code, path, msg, hint));
    }

    fn header(&mut self) {
        let s = self.scene;
        if s.version != 0 {
            self.err(
                "scene.version",
                "/version",
                format!("unsupported version {}", s.version),
                "Set `version` to 0, the only scene format version this build understands.",
            );
        }
        let n = &s.name;
        let kebab = !n.is_empty()
            && n.len() <= 64
            && n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !n.starts_with('-')
            && !n.ends_with('-')
            && !n.contains("--");
        if !kebab {
            self.err(
                "scene.name.invalid",
                "/name",
                format!("invalid name `{n}`"),
                "Use 1 to 64 kebab-case characters (a-z, 0-9, single hyphens, no leading or trailing hyphen), e.g. `lake-drop`.",
            );
        }
        let c = &s.canvas;
        let (w, h) = (
            u64::from(c.internal_w) * u64::from(c.scale),
            u64::from(c.internal_h) * u64::from(c.scale),
        );
        if (w, h) != (1080, 1920) {
            self.err(
                "scene.canvas.output_size",
                "/canvas",
                format!("{}x{} at scale {} gives {w}x{h}, not 1080x1920", c.internal_w, c.internal_h, c.scale),
                "Use a valid combination (internal_w x internal_h x scale): 270x480x4, 360x640x3 or 540x960x2.",
            );
        }
        if c.fps != 30 && c.fps != 60 {
            self.err(
                "scene.canvas.fps",
                "/canvas/fps",
                format!("unsupported fps {}", c.fps),
                "Set `fps` to 30 or 60.",
            );
        }
        if !(5.0..=90.0).contains(&c.duration_s) {
            self.err(
                "scene.canvas.duration_s",
                "/canvas/duration_s",
                format!("duration {} s is outside 5..90", c.duration_s),
                "Set `duration_s` between 5 and 90 seconds.",
            );
        }
    }

    fn palette(&mut self) {
        let n = self.scene.palette.len();
        if !(2..=64).contains(&n) {
            self.err(
                "scene.palette.size",
                "/palette",
                format!("palette has {n} entries"),
                "Use between 2 and 64 palette entries.",
            );
        }
        let mut seen: Vec<(String, usize)> = Vec::new();
        for (i, entry) in self.scene.palette.iter().enumerate() {
            if self.pal[i].is_none() {
                self.err(
                    "scene.palette.invalid_hex",
                    format!("/palette/{i}"),
                    format!("`{entry}` is not a valid colour"),
                    "Write the colour as `#rrggbb` with six hex digits, e.g. `#1a2347`.",
                );
                continue;
            }
            let key = entry.to_ascii_lowercase();
            if let Some((_, first)) = seen.iter().find(|(k, _)| *k == key) {
                let first = *first;
                self.warn(
                    "scene.palette.duplicate",
                    format!("/palette/{i}"),
                    format!("`{entry}` repeats /palette/{first}"),
                    format!("Remove the duplicate entry /palette/{i}, or replace it with a different colour."),
                );
            } else {
                seen.push((key, i));
            }
        }
    }

    fn ids(&mut self) {
        let s = self.scene;
        let mut layers = HashSet::new();
        for (i, l) in s.layers.iter().enumerate() {
            if !layers.insert(l.id()) {
                self.err(
                    "scene.layer.duplicate_id",
                    format!("/layers/{i}/id"),
                    format!("layer id `{}` is used more than once", l.id()),
                    "Give every layer a unique `id`.",
                );
            }
        }
        for (i, o) in s.overlays.iter().enumerate() {
            if !layers.insert(o.id()) {
                self.err(
                    "scene.overlay.duplicate_id",
                    format!("/overlays/{i}/id"),
                    format!(
                        "overlay id `{}` is already used by a layer or overlay",
                        o.id()
                    ),
                    "Give every layer and overlay a unique `id`.",
                );
            }
        }
        let mut lights = HashSet::new();
        for (i, l) in s.lights.iter().enumerate() {
            if !lights.insert(l.id()) {
                self.err(
                    "scene.light.duplicate_id",
                    format!("/lights/{i}/id"),
                    format!("light id `{}` is used more than once", l.id()),
                    "Give every light a unique `id`.",
                );
            }
        }
        let mut sprites = HashSet::new();
        for (i, sp) in s.sprites.iter().enumerate() {
            if !sprites.insert(sp.id.as_str()) {
                self.err(
                    "scene.sprite.duplicate_id",
                    format!("/sprites/{i}/id"),
                    format!("sprite id `{}` is used more than once", sp.id),
                    "Give every sprite a unique `id`.",
                );
            }
        }
    }

    fn nearest(&self, rgb: [u8; 3]) -> Option<(usize, [u8; 3])> {
        let target = oklab(rgb);
        let dist = |c: [u8; 3]| {
            let o = oklab(c);
            (0..3).map(|k| (o[k] - target[k]).powi(2)).sum::<f64>()
        };
        self.pal
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.map(|c| (i, c)))
            .min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
    }

    fn color(&mut self, path: &str, c: &Color) {
        let n = self.pal.len();
        match c {
            Color::Index(i) => {
                if *i as usize >= n {
                    self.err(
                        "scene.color.index_out_of_range",
                        path,
                        format!("palette index {i} does not exist"),
                        format!(
                            "Use a palette index from 0 to {} (the palette has {n} entries).",
                            n.saturating_sub(1)
                        ),
                    );
                }
            }
            Color::Hex(h) => match parse_hex(h) {
                None => self.err(
                    "scene.color.invalid_hex",
                    path,
                    format!("`{h}` is not a valid colour"),
                    "Write the colour as `#rrggbb` with six hex digits, or use a palette index.",
                ),
                Some(rgb) if !self.pal.contains(&Some(rgb)) => {
                    let hint = match self.nearest(rgb) {
                        Some((i, near)) => format!(
                            "Use the nearest palette colour `{}` (palette index {i}), pick another palette colour, or add `{h}` to /palette.",
                            hex(near)
                        ),
                        None => format!(
                            "Add `{h}` to /palette (it has no valid entries to match against)."
                        ),
                    };
                    self.err(
                        "scene.color.not_in_palette",
                        path,
                        format!("`{h}` is not in the palette"),
                        hint,
                    );
                }
                Some(_) => {}
            },
        }
    }

    fn colors(&mut self) {
        let s = self.scene;
        for (i, l) in s.layers.iter().enumerate() {
            let p = format!("/layers/{i}");
            match l {
                Layer::SkyGradient(l) => {
                    for (j, st) in l.gradient.iter().enumerate() {
                        self.color(&format!("{p}/gradient/{j}/color"), &st.color);
                    }
                }
                Layer::Stars(l) => self.color(&format!("{p}/color"), &l.color),
                Layer::Disc(l) => {
                    self.color(&format!("{p}/color"), &l.color);
                    if let Some(h) = &l.halo {
                        self.color(&format!("{p}/halo/color"), &h.color);
                    }
                }
                Layer::Silhouette(l) => self.color(&format!("{p}/color"), &l.color),
                Layer::Water(l) => {
                    self.color(&format!("{p}/color_far"), &l.color_far);
                    self.color(&format!("{p}/color_near"), &l.color_near);
                    self.color(&format!("{p}/drop_color"), &l.drop_color);
                    if let Some(sp) = &l.splash {
                        self.color(&format!("{p}/splash/color"), &sp.color);
                    }
                }
                Layer::Rect(l) => {
                    self.color(&format!("{p}/color"), &l.color);
                    if let Some(c) = &l.edge_color {
                        self.color(&format!("{p}/edge_color"), c);
                    }
                    if let Some(g) = &l.gaps {
                        self.color(&format!("{p}/gaps/color"), &g.color);
                    }
                }
                Layer::SpriteInstance(l) => {
                    if let Some(r) = &l.rim {
                        self.color(&format!("{p}/rim/color"), &r.color);
                    }
                }
            }
        }
        if let Some(a) = &s.atmosphere {
            self.color("/atmosphere/color", &a.color);
        }
        for (i, l) in s.lights.iter().enumerate() {
            let c = match l {
                Light::Ambient(l) => &l.color,
                Light::Directional(l) => &l.color,
                Light::Point(l) => &l.color,
            };
            self.color(&format!("/lights/{i}/color"), c);
        }
    }

    fn references(&mut self) {
        let s = self.scene;
        let sprite_ids: Vec<&str> = s.sprites.iter().map(|sp| sp.id.as_str()).collect();
        let sources: Vec<&str> = s
            .layers
            .iter()
            .filter(|l| matches!(l, Layer::Disc(_)))
            .map(Layer::id)
            .chain(
                s.lights
                    .iter()
                    .filter(|l| matches!(l, Light::Point(_)))
                    .map(Light::id),
            )
            .collect();
        for (i, l) in s.layers.iter().enumerate() {
            match l {
                Layer::SpriteInstance(si) if !sprite_ids.contains(&si.sprite.as_str()) => {
                    let known = if sprite_ids.is_empty() {
                        "no sprites are defined; add one to /sprites".to_string()
                    } else {
                        format!("known sprite ids: {}", sprite_ids.join(", "))
                    };
                    self.err(
                        "scene.sprite_instance.unknown_sprite",
                        format!("/layers/{i}/sprite"),
                        format!("sprite `{}` does not exist", si.sprite),
                        format!("Set `sprite` to the id of an entry in /sprites ({known})."),
                    );
                }
                Layer::Water(w) => {
                    for (j, col) in w.reflection.columns.iter().enumerate() {
                        if !sources.contains(&col.source.as_str()) {
                            self.err(
                                "scene.water.unknown_source",
                                format!("/layers/{i}/reflection/columns/{j}/source"),
                                format!("reflection source `{}` does not exist", col.source),
                                format!(
                                    "Set `source` to the id of a `disc` layer or `point` light ({}).",
                                    if sources.is_empty() { "none defined".to_string() } else { sources.join(", ") }
                                ),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn sprites(&mut self) {
        let n = self.pal.len();
        for (i, sp) in self.scene.sprites.iter().enumerate() {
            let p = format!("/sprites/{i}");
            for (key, idx) in &sp.legend {
                let kp = format!("{p}/legend/{}", escape(key));
                if key.chars().count() != 1 {
                    self.err(
                        "scene.sprite.legend_key",
                        &kp,
                        format!("legend key `{key}` is not a single character"),
                        "Use exactly one character per legend key.",
                    );
                }
                if let Some(idx) = idx
                    && *idx as usize >= n
                {
                    self.err(
                        "scene.sprite.legend_index",
                        &kp,
                        format!("palette index {idx} does not exist"),
                        format!(
                            "Use a palette index from 0 to {}, or null for transparent.",
                            n.saturating_sub(1)
                        ),
                    );
                }
            }
            if sp.grid.is_empty() {
                self.err(
                    "scene.sprite.empty",
                    format!("{p}/grid"),
                    "sprite grid has no rows",
                    "Add at least one row of characters to `grid`.",
                );
            }
            let width = sp.grid.first().map_or(0, |r| r.chars().count());
            for (r, row) in sp.grid.iter().enumerate() {
                let rp = format!("{p}/grid/{r}");
                let w = row.chars().count();
                if w != width {
                    self.err(
                        "scene.sprite.row_width",
                        &rp,
                        format!("row {r} is {w} characters wide, row 0 is {width}"),
                        format!("Pad or trim row {r} to {width} characters so every row has the width of row 0."),
                    );
                }
                let mut missing: Vec<char> = Vec::new();
                for ch in row.chars() {
                    if !sp.legend.contains_key(ch.to_string().as_str()) && !missing.contains(&ch) {
                        missing.push(ch);
                    }
                }
                for ch in missing {
                    let keys: Vec<&str> = sp.legend.keys().map(String::as_str).collect();
                    self.err(
                        "scene.sprite.unknown_char",
                        &rp,
                        format!("character `{ch}` in row {r} is not in the legend"),
                        format!(
                            "Add `{ch}` to the sprite's `legend` (palette index, or null for transparent), or use one of: {}.",
                            keys.join(" ")
                        ),
                    );
                }
            }
        }
    }

    fn geometry(&mut self) {
        let s = self.scene;
        let (w, h) = (
            f64::from(s.canvas.internal_w),
            f64::from(s.canvas.internal_h),
        );
        let mut out: Vec<(String, &str)> = Vec::new();
        for (i, l) in s.layers.iter().enumerate() {
            let p = format!("/layers/{i}");
            let bad = match l {
                Layer::SkyGradient(l) => l.y0 < 0.0 || l.y1 > h,
                Layer::Disc(l) => l.x < 0.0 || l.x > w || l.y < 0.0 || l.y > h,
                Layer::Silhouette(l) => l.base_y < 0.0 || l.base_y > h,
                Layer::Water(l) => l.y0 < 0.0 || l.y1 > h,
                Layer::Rect(l) => l.x0 < 0.0 || l.y0 < 0.0 || l.x1 > w || l.y1 > h,
                Layer::SpriteInstance(l) => l.x < 0.0 || l.x > w || l.y < 0.0 || l.y > h,
                Layer::Stars(l) => {
                    l.x_range[0] < 0.0 || l.x_range[1] > w || l.y_range[0] < 0.0 || l.y_range[1] > h
                }
            };
            if bad {
                out.push((p, "layer"));
            }
        }
        for (i, l) in s.lights.iter().enumerate() {
            if let Light::Point(l) = l
                && (l.x < 0.0 || l.x > w || l.y < 0.0 || l.y > h)
            {
                out.push((format!("/lights/{i}"), "light"));
            }
        }
        for (p, what) in out {
            self.warn(
                "scene.geometry.out_of_bounds",
                p,
                format!("{what} extends outside the {w}x{h} internal canvas"),
                format!("Keep x within 0..{w} and y within 0..{h}; anything outside is clipped."),
            );
        }
    }
}

impl Validator<'_> {
    /// Ranges of lights, rim lights, layer depth and atmosphere.
    fn lighting(&mut self) {
        let s = self.scene;
        for (i, l) in s.lights.iter().enumerate() {
            let at = |f: &str| format!("/lights/{i}/{f}");
            match l {
                Light::Ambient(l) => self.light_strength(&at("strength"), l.strength),
                Light::Directional(l) => {
                    self.light_strength(&at("strength"), l.strength);
                    let len = l.dir.iter().map(|c| c * c).sum::<f64>().sqrt();
                    if !(len > 0.0 && len.is_finite()) {
                        self.err(
                            "scene.light.dir",
                            at("dir"),
                            format!("direction {:?} has no length", l.dir),
                            "Set `dir` to a non-zero vector `[x, y, z]` pointing towards the light, e.g. `[-0.45, 0.35, 0.82]`.",
                        );
                    }
                }
                Light::Point(l) => {
                    if !(0.0..).contains(&l.radius) || l.radius == 0.0 {
                        self.err(
                            "scene.light.radius",
                            at("radius"),
                            format!("radius {} is not above 0", l.radius),
                            "Set `radius` to a positive number of pixels, e.g. 70.",
                        );
                    }
                    if !(0.0..).contains(&l.intensity) {
                        self.err(
                            "scene.light.intensity",
                            at("intensity"),
                            format!("intensity {} is negative", l.intensity),
                            "Set `intensity` to 0 or more.",
                        );
                    }
                    for (j, f) in l.flicker.iter().enumerate() {
                        if !(0.0..).contains(&f.hz) {
                            self.err(
                                "scene.light.flicker_hz",
                                format!("/lights/{i}/flicker/{j}/hz"),
                                format!("flicker frequency {} Hz is negative", f.hz),
                                "Set `hz` to 0 or more.",
                            );
                        }
                    }
                    if !(0.0..=1.0).contains(&l.shadow_strength) {
                        self.err(
                            "scene.light.shadow_strength",
                            at("shadow_strength"),
                            format!("shadow_strength {} is outside 0..1", l.shadow_strength),
                            "Set `shadow_strength` between 0 (black shadow) and 1 (no shadow); the default is 0.15.",
                        );
                    }
                }
            }
        }
        for (i, l) in s.layers.iter().enumerate() {
            if !(0.0..=1.0).contains(&l.depth()) {
                self.err(
                    "scene.layer.depth",
                    format!("/layers/{i}/depth"),
                    format!("depth {} is outside 0..1", l.depth()),
                    "Set `depth` between 0 (near, no haze) and 1 (far, full haze).",
                );
            }
            if let Layer::SpriteInstance(SpriteInstance { rim: Some(r), .. }) = l
                && !(0.0..=1.0).contains(&r.strength)
            {
                self.err(
                    "scene.rim.strength",
                    format!("/layers/{i}/rim/strength"),
                    format!("rim strength {} is outside 0..1", r.strength),
                    "Set the rim `strength` between 0 and 1.",
                );
            }
        }
        if let Some(a) = &s.atmosphere
            && !(0.0..=1.0).contains(&a.strength)
        {
            self.err(
                "scene.atmosphere.strength",
                "/atmosphere/strength",
                format!("atmosphere strength {} is outside 0..1", a.strength),
                "Set `strength` between 0 and 1.",
            );
        }
    }

    /// Ranges of the wave simulation and of the drops.
    fn water(&mut self) {
        let s = self.scene;
        let duration = s.canvas.duration_s;
        let dt = 1.0 / (f64::from(s.canvas.fps.max(1)) * f64::from(sim_substeps(s.canvas.fps)));
        let mut seen = false;
        for (i, l) in s.layers.iter().enumerate() {
            let Layer::Water(w) = l else { continue };
            let at = |f: &str| format!("/layers/{i}/{f}");
            if seen {
                self.warn(
                    "scene.water.extra_layer",
                    format!("/layers/{i}"),
                    "only the first water layer is simulated; this one renders as a flat gradient",
                    "Use a single `water` layer per scene.",
                );
            }
            seen = true;
            if w.y1 <= w.y0 {
                self.err(
                    "scene.water.extent",
                    at("y1"),
                    format!("water spans y {}..{}, which is empty", w.y0, w.y1),
                    "Set `y1` below `y0` (internal pixels grow downwards).",
                );
            }
            let sim = &w.sim;
            if !(1..=4).contains(&sim.grid_scale) {
                self.err(
                    "scene.water.grid_scale",
                    at("sim/grid_scale"),
                    format!("grid_scale {} is outside 1..4", sim.grid_scale),
                    "Set `grid_scale` to 1, 2, 3 or 4 simulation cells per pixel; 2 is a good default.",
                );
            }
            if !(sim.wave_speed_px_s > 0.0 && sim.wave_speed_px_s.is_finite()) {
                self.err(
                    "scene.water.wave_speed",
                    at("sim/wave_speed_px_s"),
                    format!("wave speed {} px/s is not above 0", sim.wave_speed_px_s),
                    "Set `wave_speed_px_s` to a positive number, e.g. 40.",
                );
            }
            if !(sim.damping_per_s >= 0.0 && sim.damping_per_s.is_finite()) {
                self.err(
                    "scene.water.damping",
                    at("sim/damping_per_s"),
                    format!("damping {} per second is negative", sim.damping_per_s),
                    "Set `damping_per_s` to 0 or more, e.g. 0.6.",
                );
            }
            for (name, v) in [
                ("squash_far", sim.squash_far),
                ("squash_near", sim.squash_near),
            ] {
                if !(v > 0.0 && v.is_finite()) {
                    self.err(
                        "scene.water.squash",
                        at(&format!("sim/{name}")),
                        format!("{name} {v} is not above 0"),
                        "Set the squash to a positive number: 1 is a plain circle, below 1 flattens waves vertically.",
                    );
                }
            }
            if !(sim.normal_strength >= 0.0 && sim.normal_strength.is_finite()) {
                self.err(
                    "scene.water.normal_strength",
                    at("sim/normal_strength"),
                    format!("normal_strength {} is negative", sim.normal_strength),
                    "Set `normal_strength` to 0 or more, e.g. 3.",
                );
            }
            let squash = sim.squash_far.max(sim.squash_near);
            let cfl = sim.wave_speed_px_s
                * dt
                * f64::from(sim.grid_scale)
                * (1.0 + squash * squash).sqrt();
            if sim.wave_speed_px_s > 0.0 && (1..=4).contains(&sim.grid_scale) && cfl >= 1.0 {
                let max_speed = sim.wave_speed_px_s / cfl;
                self.err(
                    "scene.water.unstable",
                    at("sim/wave_speed_px_s"),
                    format!(
                        "wave speed {} px/s is too fast for grid_scale {} at {} fps: the simulation would blow up",
                        sim.wave_speed_px_s, sim.grid_scale, s.canvas.fps
                    ),
                    format!(
                        "Lower `wave_speed_px_s` below {max_speed:.1}, or lower `grid_scale` or the squash values."
                    ),
                );
            }
            for (j, d) in w.drops.iter().enumerate() {
                let drop_at = |f: &str| format!("/layers/{i}/drops/{j}/{f}");
                if !(0.0..duration).contains(&d.t_impact) {
                    self.err(
                        "scene.water.drop_time",
                        drop_at("t_impact"),
                        format!("impact time {} s is outside 0..{duration}", d.t_impact),
                        format!("Set `t_impact` from 0 up to, not including, the clip duration {duration} s."),
                    );
                }
                if !(d.radius_px > 0.0 && d.radius_px.is_finite()) {
                    self.err(
                        "scene.water.drop_radius",
                        drop_at("radius_px"),
                        format!("ripple radius {} px is not above 0", d.radius_px),
                        "Set `radius_px` to a positive number of pixels, e.g. 2.5.",
                    );
                }
                if !(d.fall_time_s > 0.0 && d.fall_time_s.is_finite()) {
                    self.err(
                        "scene.water.drop_fall",
                        drop_at("fall_time_s"),
                        format!("fall time {} s is not above 0", d.fall_time_s),
                        "Set `fall_time_s` to a positive number of seconds, e.g. 0.42.",
                    );
                }
            }
        }
    }

    /// Perfect-loop settings and the signals the loop moves.
    fn looping(&mut self) {
        let c = &self.scene.canvas;
        let t = c.duration_s;
        if !(c.loop_crossfade_s > 0.0 && c.loop_crossfade_s <= t / 2.0) {
            self.err(
                "scene.canvas.loop_crossfade",
                "/canvas/loop_crossfade_s",
                format!(
                    "loop crossfade {} s is outside (0, {}]",
                    c.loop_crossfade_s,
                    t / 2.0
                ),
                format!(
                    "Set `loop_crossfade_s` above 0 and at most half the duration ({} s); the default is 0.5.",
                    t / 2.0
                ),
            );
        }
        if c.looped {
            let frames = t * f64::from(c.fps);
            if (frames - frames.round()).abs() > 1e-6 {
                self.err(
                    "scene.canvas.loop_frames",
                    "/canvas/duration_s",
                    format!(
                        "a loop of {t} s at {} fps is {frames} frames, not a whole number",
                        c.fps
                    ),
                    "Set `duration_s` so that `duration_s * fps` is an integer, e.g. 10 at 60 fps.",
                );
            }
        }
        for s in loop_snaps(self.scene) {
            self.warn(
                "scene.loop.snapped",
                s.path,
                format!(
                    "{} {} {} snapped to {} {} to loop over {t} s",
                    s.what,
                    trim(s.old),
                    s.unit,
                    trim(s.new),
                    s.unit
                ),
                format!(
                    "Use a multiple of 1/duration_s ({} Hz) yourself to silence this warning.",
                    trim(1.0 / t)
                ),
            );
        }
    }

    fn light_strength(&mut self, path: &str, strength: f64) {
        if !(0.0..=1.0).contains(&strength) {
            self.err(
                "scene.light.strength",
                path,
                format!("strength {strength} is outside 0..1"),
                "Set `strength` between 0 and 1.",
            );
        }
    }

    fn overlays(&mut self) {
        let duration = self.scene.canvas.duration_s;
        for (i, o) in self.scene.overlays.iter().enumerate() {
            let Overlay::Text(t) = o;
            let at = |f: &str| format!("/overlays/{i}/{f}");
            if t.text.trim().is_empty() {
                self.err(
                    "scene.overlay.text_empty",
                    at("text"),
                    "overlay text is empty",
                    "Write the text to show, or remove the overlay.",
                );
            }
            if !(24..=120).contains(&t.size_px) {
                self.err(
                    "scene.overlay.size_px",
                    at("size_px"),
                    format!("size_px {} is outside 24..120", t.size_px),
                    "Set `size_px` between 24 and 120.",
                );
            }
            if !(0.0..=1920.0).contains(&t.y_px) {
                self.err(
                    "scene.overlay.y_px",
                    at("y_px"),
                    format!("y_px {} is outside 0..1920", t.y_px),
                    "Set `y_px` (the text centre, in 1080x1920 output pixels) between 0 and 1920.",
                );
            }
            if !(t.start_s >= 0.0 && t.start_s < t.end_s && t.end_s <= duration) {
                self.err(
                    "scene.overlay.time",
                    at("end_s"),
                    format!(
                        "times {}..{} s do not satisfy 0 <= start_s < end_s <= {duration}",
                        t.start_s, t.end_s
                    ),
                    format!("Set `start_s` and `end_s` so that 0 <= start_s < end_s <= {duration} (the scene duration)."),
                );
            }
            if !(0.0..=1.0).contains(&t.opacity) {
                self.err(
                    "scene.overlay.opacity",
                    at("opacity"),
                    format!("opacity {} is outside 0..1", t.opacity),
                    "Set `opacity` between 0 and 1.",
                );
            }
            if parse_hex(&t.color).is_none() {
                self.err(
                    "scene.overlay.color",
                    at("color"),
                    format!("`{}` is not a valid colour", t.color),
                    "Write the colour as `#rrggbb` with six hex digits; it need not be in the palette.",
                );
            }
        }
    }
}
