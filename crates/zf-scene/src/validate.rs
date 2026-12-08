//! Semantic validation: every rule JSON Schema cannot express. Collects all errors.

use crate::model::*;
use crate::{
    CLOTH_MAX_SIDE, FIRE_GRID, GLASS_DROP_ASPECT, GLASS_FADE_S, MAX_BOKEH, MAX_GLASS_CELLS,
    MAX_GLASS_DROPS, MAX_PARTICLES, SceneSummary, glass_cycle, loop_snaps, sim_substeps,
};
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
    v.effects();
    v.looping();
    v.overlays();
    v.audio();
    // Time windows, opacity and the scene fade (see timeline.rs).
    let (errors, warnings) = crate::timeline::check(scene);
    v.errors.extend(errors);
    v.warnings.extend(warnings);
    if let Some(f) = &scene.fade {
        v.color("/fade/color", &f.color);
    }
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
                Layer::Particles(l) => {
                    for (j, c) in l.ramp.iter().enumerate() {
                        self.color(&format!("{p}/ramp/{j}"), c);
                    }
                }
                Layer::Fire(l) => {
                    for (j, c) in l.ramp.iter().enumerate() {
                        self.color(&format!("{p}/ramp/{j}"), c);
                    }
                    if let Some(sm) = &l.smoke {
                        for (j, c) in sm.colors.iter().enumerate() {
                            self.color(&format!("{p}/smoke/colors/{j}"), c);
                        }
                        if let Some(c) = &sm.warm_color {
                            self.color(&format!("{p}/smoke/warm_color"), c);
                        }
                    }
                }
                Layer::Cloth(l) => {
                    for (j, c) in l.colors.iter().enumerate() {
                        self.color(&format!("{p}/colors/{j}"), c);
                    }
                }
                Layer::Bokeh(l) => {
                    for (j, c) in l.warm.iter().enumerate() {
                        self.color(&format!("{p}/warm/{j}"), c);
                    }
                    for (j, c) in l.cool.iter().enumerate() {
                        self.color(&format!("{p}/cool/{j}"), c);
                    }
                }
                Layer::Glass(l) => {
                    if let Some(c) = &l.tint {
                        self.color(&format!("{p}/tint"), c);
                    }
                    if let Some(c) = &l.highlight {
                        self.color(&format!("{p}/highlight"), c);
                    }
                    if let Some(m) = &l.mist {
                        self.color(&format!("{p}/mist/color"), &m.color);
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
        let fires: Vec<&str> = s
            .layers
            .iter()
            .filter(|l| matches!(l, Layer::Fire(_)))
            .map(Layer::id)
            .collect();
        for (i, l) in s.lights.iter().enumerate() {
            let Light::Point(p) = l else { continue };
            let Some(id) = &p.driven_by else { continue };
            if !fires.contains(&id.as_str()) {
                self.err(
                    "scene.light.driven_by",
                    format!("/lights/{i}/driven_by"),
                    format!("`{id}` is not a `fire` layer"),
                    format!(
                        "Set `driven_by` to the id of a `fire` layer ({}).",
                        if fires.is_empty() {
                            "none defined; add one to /layers".to_string()
                        } else {
                            fires.join(", ")
                        }
                    ),
                );
            }
        }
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
                Layer::Glass(g) => {
                    if let Some(id) = &g.light
                        && !s.lights.iter().any(|l| {
                            l.id() == id && matches!(l, Light::Point(_) | Light::Directional(_))
                        })
                    {
                        self.err(
                            "scene.glass.light",
                            format!("/layers/{i}/light"),
                            format!("`{id}` is not a `point` or `directional` light"),
                            "Set `light` to the id of a `point` or `directional` light in /lights, or remove it.",
                        );
                    }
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
        for (i, sp) in self.scene.sprites.iter().enumerate() {
            for issue in zf_sprite::validate(sp, &self.scene.palette) {
                self.err(
                    &issue.code,
                    format!("/sprites/{i}{}", issue.path),
                    issue.message,
                    issue.hint,
                );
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
                Layer::Fire(l) => l.x0 < 0.0 || l.y0 < 0.0 || l.x1 > w || l.y1 > h,
                Layer::Cloth(l) => l.x < 0.0 || l.x > w || l.y < 0.0 || l.y > h,
                Layer::Bokeh(l) => {
                    l.x_range[0] < 0.0 || l.x_range[1] > w || l.y_range[0] < 0.0 || l.y_range[1] > h
                }
                Layer::Glass(l) => l.x0 < 0.0 || l.y0 < 0.0 || l.x1 > w || l.y1 > h,
                // Particles are born off-canvas on purpose (rain), and die off it.
                Layer::Particles(_) => false,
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
                    if !(l.height_px > 0.0 && l.height_px.is_finite()) {
                        self.err(
                            "scene.light.height",
                            at("height_px"),
                            format!("height_px {} is not above 0", l.height_px),
                            "Set `height_px` to a positive number of pixels; the default is 12.",
                        );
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
            if let Layer::SpriteInstance(si) = l
                && (!si.motions.is_empty()
                    || !si.keyframes.is_empty()
                    || !si.variant_tracks.is_empty())
                && let Some(sp) = self.scene.sprites.iter().find(|p| p.id == si.sprite)
            {
                for issue in zf_sprite::validate_motions(
                    sp,
                    &si.motions,
                    &si.keyframes,
                    &si.variant_tracks,
                    self.scene.canvas.duration_s,
                ) {
                    self.err(
                        &issue.code,
                        format!("/layers/{i}{}", issue.path),
                        issue.message,
                        issue.hint,
                    );
                }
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

    /// Wind of a particle emitter or a cloth.
    fn wind(&mut self, code: &str, path: &str, w: &Wind) {
        for (name, v, min_zero) in [
            ("accel_px_s2", w.accel_px_s2, false),
            ("gust", w.gust, true),
            ("gust_hz", w.gust_hz, true),
            ("phase", w.phase, false),
        ] {
            if !v.is_finite() || (min_zero && v < 0.0) {
                self.err(
                    code,
                    format!("{path}/{name}"),
                    format!("wind {name} {v} is not allowed"),
                    if min_zero {
                        "Set `gust` and `gust_hz` to 0 or more."
                    } else {
                        "Set `accel_px_s2` and `phase` to finite numbers, e.g. 40 and 0."
                    },
                );
            }
        }
    }

    /// A colour list of `lo..=hi` entries.
    fn color_count(&mut self, code: &str, path: &str, n: usize, lo: usize, hi: usize) {
        if !(lo..=hi).contains(&n) {
            self.err(
                code,
                path,
                format!("{n} colours given, expected {lo} to {hi}"),
                format!("List between {lo} and {hi} palette colours."),
            );
        }
    }

    /// Ranges of the particle, fire and cloth layers.
    fn effects(&mut self) {
        let s = self.scene;
        for (i, l) in s.layers.iter().enumerate() {
            let p = format!("/layers/{i}");
            match l {
                Layer::Particles(l) => self.particles(&p, l),
                Layer::Fire(l) => self.fire(&p, l),
                Layer::Cloth(l) => self.cloth(&p, l),
                Layer::Bokeh(l) => self.bokeh(&p, l),
                Layer::Glass(l) => self.glass(&p, l),
                _ => {}
            }
        }
    }

    fn particles(&mut self, p: &str, l: &Particles) {
        self.color_count(
            "scene.particles.ramp",
            &format!("{p}/ramp"),
            l.ramp.len(),
            1,
            8,
        );
        let prm = l.params();
        let range = |r: [f64; 2]| r[0].is_finite() && r[1].is_finite() && r[0] <= r[1];
        let bad_emitter = match &l.emitter {
            Emitter::Point(e) => !(e.x.is_finite() && e.y.is_finite()),
            Emitter::Line(e) => ![e.x0, e.y0, e.x1, e.y1].iter().all(|v| v.is_finite()),
            Emitter::Rect(e) => {
                !(e.x0.is_finite() && e.y0.is_finite() && e.x0 < e.x1 && e.y0 < e.y1)
            }
        };
        if bad_emitter {
            self.err(
                "scene.particles.emitter",
                format!("{p}/emitter"),
                "the emitter has a non-finite coordinate or an empty rectangle",
                "Give finite coordinates; a `rect` needs `x0 < x1` and `y0 < y1` (y grows downwards).",
            );
        }
        if !(prm.rate > 0.0 && prm.rate.is_finite()) {
            self.err(
                "scene.particles.rate",
                format!("{p}/rate_per_s"),
                format!("rate {} per second is not above 0", prm.rate),
                "Set `rate_per_s` to a positive number, e.g. 40.",
            );
        }
        if !(range(prm.life) && prm.life[0] > 0.0) {
            self.err(
                "scene.particles.life",
                format!("{p}/life_s"),
                format!(
                    "lifetime {:?} s is not `[min, max]` with 0 < min <= max",
                    prm.life
                ),
                "Set `life_s` to `[min, max]` seconds with 0 < min <= max, e.g. `[1.5, 3]`.",
            );
        }
        for (name, r) in [("vx_px_s", prm.vx), ("vy_px_s", prm.vy)] {
            if !range(r) {
                self.err(
                    "scene.particles.velocity",
                    format!("{p}/{name}"),
                    format!("velocity range {r:?} is not `[min, max]` with min <= max"),
                    "Set the velocity to `[min, max]` pixels per second with min <= max.",
                );
            }
        }
        if !(prm.drag >= 0.0 && prm.drag.is_finite()) || !prm.gravity.is_finite() {
            self.err(
                "scene.particles.physics",
                format!("{p}/drag_per_s"),
                format!(
                    "drag {} and gravity {} must be finite and drag 0 or more",
                    prm.drag, prm.gravity
                ),
                "Set `drag_per_s` to 0 or more and `gravity_px_s2` to a finite number.",
            );
        }
        if !(1..=2).contains(&prm.size) {
            self.err(
                "scene.particles.size",
                format!("{p}/size_px"),
                format!("size {} px is not 1 or 2", prm.size),
                "Set `size_px` to 1 or 2.",
            );
        }
        if prm.trail > 32 {
            self.err(
                "scene.particles.trail",
                format!("{p}/trail_px"),
                format!("trail {} px is longer than 32", prm.trail),
                "Set `trail_px` between 0 and 32.",
            );
        }
        if prm.ground_y.is_some_and(|g| !g.is_finite()) {
            self.err(
                "scene.particles.ground",
                format!("{p}/ground_y"),
                "ground_y is not a finite number",
                "Set `ground_y` to the internal y where particles die.",
            );
        }
        if let Some(w) = &l.wind {
            self.wind("scene.particles.wind", &format!("{p}/wind"), w);
        }
        if range(prm.life) && prm.rate > 0.0 && prm.rate.is_finite() && prm.slots() > MAX_PARTICLES
        {
            self.err(
                "scene.particles.count",
                format!("{p}/rate_per_s"),
                format!(
                    "rate {} per second with lifetimes up to {} s needs {} particles, above {MAX_PARTICLES}",
                    prm.rate,
                    prm.life[1],
                    prm.slots()
                ),
                format!("Lower `rate_per_s` or `life_s` so that `rate * max life` is at most {MAX_PARTICLES}."),
            );
        }
    }

    fn fire(&mut self, p: &str, l: &Fire) {
        let (lo, hi) = FIRE_GRID;
        if !l.grid.iter().all(|g| (lo..=hi).contains(g)) {
            self.err(
                "scene.fire.grid",
                format!("{p}/grid"),
                format!("grid {:?} has a side outside {lo}..{hi}", l.grid),
                "Set `grid` to `[width, height]` cells, each 8 to 128, e.g. `[64, 96]`.",
            );
        }
        if !(l.x0.is_finite() && l.y0.is_finite() && l.x0 < l.x1 && l.y0 < l.y1) {
            self.err(
                "scene.fire.region",
                p,
                format!("region x {}..{}, y {}..{} is empty", l.x0, l.x1, l.y0, l.y1),
                "Set `x0 < x1` and `y0 < y1` (y grows downwards); the fuel burns just above `y1`.",
            );
        }
        let src = &l.source;
        if !(src.x >= l.x0 && src.x <= l.x1) {
            self.err(
                "scene.fire.source",
                format!("{p}/source/x"),
                format!(
                    "fuel x {} is outside the region x {}..{}",
                    src.x, l.x0, l.x1
                ),
                "Put the fuel strip's centre `x` inside the fire's region.",
            );
        }
        if !(src.half_width_px > 0.0 && src.half_width_px.is_finite()) {
            self.err(
                "scene.fire.source",
                format!("{p}/source/half_width_px"),
                format!("fuel half width {} px is not above 0", src.half_width_px),
                "Set `half_width_px` to a positive number of pixels, e.g. 6.",
            );
        }
        if !(0.0..=2.0).contains(&src.strength) {
            self.err(
                "scene.fire.source",
                format!("{p}/source/strength"),
                format!("fuel strength {} is outside 0..2", src.strength),
                "Set `strength` between 0 (dead fire) and 2; about 1 burns like a campfire.",
            );
        }
        if !(0.0..=1.0).contains(&src.jitter) {
            self.err(
                "scene.fire.source",
                format!("{p}/source/jitter"),
                format!("jitter {} is outside 0..1", src.jitter),
                "Set `jitter` between 0 (steady fuel) and 1.",
            );
        }
        self.color_count("scene.fire.ramp", &format!("{p}/ramp"), l.ramp.len(), 2, 8);
        if let Some(sm) = &l.smoke {
            self.color_count(
                "scene.fire.smoke",
                &format!("{p}/smoke/colors"),
                sm.colors.len(),
                1,
                6,
            );
            if !(0.0..=1.0).contains(&sm.opacity)
                || !(sm.amount >= 0.0 && sm.amount.is_finite())
                || !(sm.start_px >= 0.0 && sm.start_px.is_finite())
            {
                self.err(
                    "scene.fire.smoke",
                    format!("{p}/smoke"),
                    format!(
                        "smoke opacity {}, amount {} or start_px {} is out of range",
                        sm.opacity, sm.amount, sm.start_px
                    ),
                    "Set smoke `opacity` between 0 and 1 and `amount` and `start_px` to 0 or more.",
                );
            }
            if !(1..=4).contains(&sm.detail) {
                self.err(
                    "scene.fire.smoke.detail",
                    format!("{p}/smoke/detail"),
                    format!("smoke detail {} is outside 1..4", sm.detail),
                    "Set smoke `detail` between 1 (density on the fluid grid) and 4.",
                );
            }
            let ranged = [
                ("turbulence_px_s", sm.turbulence_px_s, 0.0, 400.0),
                ("turbulence_scale_px", sm.turbulence_scale_px, 2.0, 1000.0),
                ("wind_px_s", sm.wind_px_s, -400.0, 400.0),
                ("dissipation_per_s", sm.dissipation_per_s, 0.0, 1000.0),
                (
                    "top_dissipation_per_s",
                    sm.top_dissipation_per_s,
                    0.0,
                    1000.0,
                ),
                ("ragged", sm.ragged, 0.0, 1.0),
                ("self_shadow", sm.self_shadow, 0.0, 1.0),
                ("warm_px", sm.warm_px, 1.0, 10000.0),
                ("warm_strength", sm.warm_strength, 0.0, 1.0),
            ];
            for (name, v, lo, hi) in ranged {
                if !(lo..=hi).contains(&v) {
                    self.err(
                        "scene.fire.smoke.param",
                        format!("{p}/smoke/{name}"),
                        format!("smoke {name} {v} is outside {lo}..{hi}"),
                        format!("Set smoke `{name}` between {lo} and {hi}."),
                    );
                }
            }
        }
        for (name, v) in [
            ("buoyancy", l.buoyancy),
            ("vorticity", l.vorticity),
            ("cooling_per_s", l.cooling_per_s),
            ("drag_per_s", l.drag_per_s),
            ("viscosity", l.viscosity),
        ] {
            if !(v >= 0.0 && v.is_finite()) {
                self.err(
                    "scene.fire.param",
                    format!("{p}/{name}"),
                    format!("{name} {v} is negative"),
                    format!("Set `{name}` to 0 or more."),
                );
            }
        }
        for (name, v, hi) in [("flame_min", l.flame_min, 1.0), ("lick", l.lick, 2.0)] {
            if !(0.0..=hi).contains(&v) {
                self.err(
                    "scene.fire.param",
                    format!("{p}/{name}"),
                    format!("{name} {v} is outside 0..{hi}"),
                    format!("Set `{name}` between 0 and {hi}."),
                );
            }
        }
    }

    fn cloth(&mut self, p: &str, l: &Cloth) {
        if !(2..=CLOTH_MAX_SIDE).contains(&l.cols) || !(2..=CLOTH_MAX_SIDE).contains(&l.rows) {
            self.err(
                "scene.cloth.size",
                p,
                format!(
                    "{}x{} points is outside 2..{CLOTH_MAX_SIDE} per side",
                    l.cols, l.rows
                ),
                format!("Set `cols` and `rows` between 2 and {CLOTH_MAX_SIDE}."),
            );
        }
        if !(l.spacing_px > 0.0 && l.spacing_px.is_finite()) {
            self.err(
                "scene.cloth.spacing",
                format!("{p}/spacing_px"),
                format!("spacing {} px is not above 0", l.spacing_px),
                "Set `spacing_px` to a positive number of pixels, e.g. 3.",
            );
        }
        self.color_count(
            "scene.cloth.colors",
            &format!("{p}/colors"),
            l.colors.len(),
            1,
            8,
        );
        if !(l.stiffness > 0.0 && l.stiffness <= 1.0) {
            self.err(
                "scene.cloth.stiffness",
                format!("{p}/stiffness"),
                format!("stiffness {} is outside (0, 1]", l.stiffness),
                "Set `stiffness` above 0 and at most 1; the default is 0.45.",
            );
        }
        if !(l.damping_per_s >= 0.0 && l.damping_per_s.is_finite()) || !l.gravity_px_s2.is_finite()
        {
            self.err(
                "scene.cloth.physics",
                format!("{p}/damping_per_s"),
                format!(
                    "damping {} and gravity {} must be finite and damping 0 or more",
                    l.damping_per_s, l.gravity_px_s2
                ),
                "Set `damping_per_s` to 0 or more and `gravity_px_s2` to a finite number.",
            );
        }
        if let Some(w) = &l.wind {
            self.wind("scene.cloth.wind", &format!("{p}/wind"), w);
        }
    }

    /// A `[min, max]` range: finite, ordered and at least `lo`, at most `hi`.
    fn range_ok(r: [f64; 2], lo: f64, hi: f64) -> bool {
        r.iter().all(|v| v.is_finite() && (lo..=hi).contains(v)) && r[0] <= r[1]
    }

    fn bokeh(&mut self, p: &str, l: &Bokeh) {
        if !(1..=MAX_BOKEH).contains(&l.count) {
            self.err(
                "scene.bokeh.count",
                format!("{p}/count"),
                format!("{} discs is outside 1..{MAX_BOKEH}", l.count),
                format!("Set `count` between 1 and {MAX_BOKEH}."),
            );
        }
        for (name, r) in [("x_range", l.x_range), ("y_range", l.y_range)] {
            if !Self::range_ok(r, f64::MIN, f64::MAX) {
                self.err(
                    "scene.bokeh.region",
                    format!("{p}/{name}"),
                    format!("{name} {r:?} is not `[min, max]` with min <= max"),
                    "Give finite `[min, max]` ranges of internal pixels for the disc centres.",
                );
            }
        }
        if !Self::range_ok(l.radius_px, 1.0, 256.0) {
            self.err(
                "scene.bokeh.radius",
                format!("{p}/radius_px"),
                format!("radius {:?} is not `[min, max]` within 1..256", l.radius_px),
                "Set `radius_px` to `[min, max]` pixels with 1 <= min <= max, e.g. `[4, 12]`.",
            );
        }
        if l.warm.len() > 8 || l.cool.len() > 8 || l.warm.len() + l.cool.len() == 0 {
            self.err(
                "scene.bokeh.colors",
                p,
                format!(
                    "{} warm and {} cool colours given, expected 0 to 8 of each and at least one",
                    l.warm.len(),
                    l.cool.len()
                ),
                "List 1 to 8 palette colours in `warm` and/or `cool`.",
            );
        }
        if !(0.0..=1.0).contains(&l.warm_ratio) {
            self.err(
                "scene.bokeh.warm_ratio",
                format!("{p}/warm_ratio"),
                format!("warm_ratio {} is outside 0..1", l.warm_ratio),
                "Set `warm_ratio` between 0 (all cool) and 1 (all warm).",
            );
        }
        if !Self::range_ok(l.brightness, 0.0, 2.0) {
            self.err(
                "scene.bokeh.brightness",
                format!("{p}/brightness"),
                format!(
                    "brightness {:?} is not `[min, max]` within 0..2",
                    l.brightness
                ),
                "Set `brightness` to `[min, max]` between 0 and 2, e.g. `[0.5, 1]`.",
            );
        }
        if !(l.softness > 0.0 && l.softness <= 1.0) {
            self.err(
                "scene.bokeh.softness",
                format!("{p}/softness"),
                format!("softness {} is outside (0, 1]", l.softness),
                "Set `softness` above 0 and at most 1; the default is 0.45.",
            );
        }
        if let Some(t) = &l.twinkle
            && !((0.0..=1.0).contains(&t.amp) && Self::range_ok(t.hz_range, 0.0, 60.0))
        {
            self.err(
                "scene.bokeh.twinkle",
                format!("{p}/twinkle"),
                format!(
                    "twinkle amp {} or hz_range {:?} is out of range",
                    t.amp, t.hz_range
                ),
                "Set `amp` between 0 and 1 and `hz_range` to `[min, max]` Hz with 0 <= min <= max.",
            );
        }
        if let Some(d) = &l.drift
            && !((0.0..=32.0).contains(&d.amp_px) && d.period_s > 0.0 && d.period_s.is_finite())
        {
            self.err(
                "scene.bokeh.drift",
                format!("{p}/drift"),
                format!(
                    "drift amp {} px or period {} s is out of range",
                    d.amp_px, d.period_s
                ),
                "Set `amp_px` between 0 and 32 and `period_s` above 0.",
            );
        }
    }

    fn glass(&mut self, p: &str, l: &Glass) {
        if !(l.x0.is_finite() && l.y0.is_finite() && l.x0 < l.x1 && l.y0 < l.y1) {
            self.err(
                "scene.glass.pane",
                p,
                format!("pane x {}..{}, y {}..{} is empty", l.x0, l.x1, l.y0, l.y1),
                "Set `x0 < x1` and `y0 < y1` (y grows downwards).",
            );
        }
        let b = &l.beads;
        if !(0.0..=1.0).contains(&b.density) {
            self.err(
                "scene.glass.density",
                format!("{p}/beads/density"),
                format!("density {} is outside 0..1", b.density),
                "Set `density` between 0 and 1.",
            );
        }
        if !Self::range_ok(b.radius_px, 1.0, 32.0) {
            self.err(
                "scene.glass.bead_radius",
                format!("{p}/beads/radius_px"),
                format!(
                    "bead radius {:?} is not `[min, max]` within 1..32",
                    b.radius_px
                ),
                "Set `radius_px` to `[min, max]` pixels with 1 <= min <= max, e.g. `[1.5, 4.5]`.",
            );
        } else if l.x0 < l.x1 && l.y0 < l.y1 {
            let cell = (2.0 * b.radius_px[1]).ceil().max(2.0);
            let cells = ((l.x1 - l.x0) / cell).ceil() * ((l.y1 - l.y0) / cell).ceil();
            if cells > f64::from(MAX_GLASS_CELLS) {
                self.err(
                    "scene.glass.beads_count",
                    format!("{p}/beads/radius_px"),
                    format!(
                        "the bead grid needs {cells} cells of {cell} px, above {MAX_GLASS_CELLS}"
                    ),
                    "Use a larger maximum bead radius or a smaller pane.",
                );
            }
        }
        if !(b.grow_s > 0.0 && b.grow_s.is_finite()) {
            self.err(
                "scene.glass.grow",
                format!("{p}/beads/grow_s"),
                format!("grow_s {} is not above 0", b.grow_s),
                "Set `grow_s` to a positive number of seconds, e.g. 3.",
            );
        }
        let duration = self.scene.canvas.duration_s;
        let cycle = glass_cycle(l, duration, self.scene.canvas.looped);
        if !(l.cycle_s.is_none_or(|c| c > 0.0 && c.is_finite())) {
            self.err(
                "scene.glass.cycle",
                format!("{p}/cycle_s"),
                format!("cycle_s {:?} is not above 0", l.cycle_s),
                "Set `cycle_s` to a positive number of seconds, or remove it to use `duration_s`.",
            );
        } else if cycle <= GLASS_FADE_S {
            self.err(
                "scene.glass.cycle",
                format!("{p}/cycle_s"),
                format!("the cycle of {cycle} s is not longer than the {GLASS_FADE_S} s bead fade"),
                "Use a cycle of several seconds.",
            );
        }
        if !(l.refill_s >= 0.0 && l.refill_s.is_finite()) {
            self.err(
                "scene.glass.refill",
                format!("{p}/refill_s"),
                format!("refill_s {} is negative", l.refill_s),
                "Set `refill_s` to 0 or more seconds.",
            );
        }
        if !(0.5..=3.0).contains(&l.gain) {
            self.err(
                "scene.glass.gain",
                format!("{p}/gain"),
                format!("gain {} is outside 0.5..3", l.gain),
                "Set `gain` between 0.5 and 3; the default is 1.3.",
            );
        }
        if !(1.0..=6.0).contains(&l.refract) {
            self.err(
                "scene.glass.refract",
                format!("{p}/refract"),
                format!("refract {} is outside 1..6", l.refract),
                "Set `refract` between 1 and 6; the default is 2.5.",
            );
        }
        for (name, v) in [
            ("tint_amount", l.tint_amount),
            ("darken", l.darken),
            ("rim", l.rim),
        ] {
            if !(0.0..=1.0).contains(&v) {
                self.err(
                    "scene.glass.mix",
                    format!("{p}/{name}"),
                    format!("{name} {v} is outside 0..1"),
                    format!("Set `{name}` between 0 and 1."),
                );
            }
        }
        if let Some(m) = &l.mist {
            for (name, v) in [("amount", m.amount), ("density", m.density)] {
                if !(0.0..=1.0).contains(&v) {
                    self.err(
                        "scene.glass.mist",
                        format!("{p}/mist/{name}"),
                        format!("mist {name} {v} is outside 0..1"),
                        format!("Set `{name}` between 0 and 1."),
                    );
                }
            }
        }
        let Some(d) = &l.drops else { return };
        for (name, v, lo, hi) in [
            ("trail_width", d.trail_width, 0.2, 1.5),
            ("streak", d.streak, 0.0, 1.0),
            ("residue", d.residue, 0.0, 30.0),
        ] {
            if !(lo..=hi).contains(&v) {
                self.err(
                    "scene.glass.trail",
                    format!("{p}/drops/{name}"),
                    format!("{name} {v} is outside {lo}..{hi}"),
                    format!("Set `{name}` between {lo} and {hi}."),
                );
            }
        }
        if d.count > MAX_GLASS_DROPS {
            self.err(
                "scene.glass.drops_count",
                format!("{p}/drops/count"),
                format!("{} drops is above {MAX_GLASS_DROPS}", d.count),
                format!("Set `count` between 0 and {MAX_GLASS_DROPS}."),
            );
        }
        if !Self::range_ok(d.radius_px, 2.0, 32.0) {
            self.err(
                "scene.glass.drop_radius",
                format!("{p}/drops/radius_px"),
                format!(
                    "drop radius {:?} is not `[min, max]` within 2..32",
                    d.radius_px
                ),
                "Set `radius_px` to `[min, max]` pixels with 2 <= min <= max, e.g. `[4, 6]`.",
            );
        }
        if !(d.speed_px_s.iter().all(|v| v.is_finite() && *v > 0.0)
            && d.speed_px_s[0] <= d.speed_px_s[1])
        {
            self.err(
                "scene.glass.drop_speed",
                format!("{p}/drops/speed_px_s"),
                format!("speed {:?} is not `[min, max]` above 0", d.speed_px_s),
                "Set `speed_px_s` to `[min, max]` pixels per second with 0 < min <= max, e.g. `[40, 80]`.",
            );
        }
        for (name, v, hi) in [("stutter", d.stutter, 0.9), ("wobble_px", d.wobble_px, 8.0)] {
            if !(0.0..=hi).contains(&v) {
                self.err(
                    "scene.glass.drop_motion",
                    format!("{p}/drops/{name}"),
                    format!("{name} {v} is outside 0..{hi}"),
                    format!("Set `{name}` between 0 and {hi}."),
                );
            }
        }
        if !(d.hang_s >= 0.0 && d.hang_s.is_finite()) {
            self.err(
                "scene.glass.drop_motion",
                format!("{p}/drops/hang_s"),
                format!("hang_s {} is negative", d.hang_s),
                "Set `hang_s` to 0 or more seconds.",
            );
        }
        // The slowest drop must leave the pane before its cycle ends, or it would vanish mid-pane.
        if Self::range_ok(d.radius_px, 2.0, 32.0)
            && d.speed_px_s[0] > 0.0
            && d.hang_s >= 0.0
            && l.y0 < l.y1
        {
            let run = (l.y1 - l.y0 + 2.0 * GLASS_DROP_ASPECT * d.radius_px[1]) / d.speed_px_s[0];
            if run + d.hang_s > cycle {
                self.err(
                    "scene.glass.drops_slow",
                    format!("{p}/drops/speed_px_s"),
                    format!(
                        "the slowest drop needs {:.1} s to cross the pane and hang, more than the {cycle} s cycle",
                        run + d.hang_s
                    ),
                    "Raise the minimum speed, shorten the pane or `hang_s`, or lengthen `cycle_s`.",
                );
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
            let at = |f: &str| format!("/overlays/{i}/{f}");
            // (text, y, size, size range, start, end, opacity, colours)
            let (text, y_px, size_px, sizes, start_s, end_s, opacity, colors) = match o {
                Overlay::Text(t) => (
                    &t.text,
                    t.y_px,
                    t.size_px,
                    24..=120,
                    t.start_s,
                    t.end_s,
                    ("opacity", t.opacity),
                    vec![("color", &t.color)],
                ),
                Overlay::Hook(h) => {
                    let mut c = vec![("color", &h.color), ("outline", &h.outline)];
                    if let Some(b) = &h.backing {
                        c.push(("backing", b));
                    }
                    (
                        &h.text,
                        h.y_px,
                        h.size_px,
                        48..=160,
                        h.start_s,
                        h.end_s,
                        ("backing_opacity", h.backing_opacity),
                        c,
                    )
                }
            };
            if text.trim().is_empty() {
                self.err(
                    "scene.overlay.text_empty",
                    at("text"),
                    "overlay text is empty",
                    "Write the text to show, or remove the overlay.",
                );
            }
            if !sizes.contains(&size_px) {
                let (lo, hi) = (sizes.start(), sizes.end());
                self.err(
                    "scene.overlay.size_px",
                    at("size_px"),
                    format!("size_px {size_px} is outside {lo}..{hi}"),
                    format!("Set `size_px` between {lo} and {hi}."),
                );
            }
            if !(0.0..=1920.0).contains(&y_px) {
                self.err(
                    "scene.overlay.y_px",
                    at("y_px"),
                    format!("y_px {y_px} is outside 0..1920"),
                    "Set `y_px` (the text centre, in 1080x1920 output pixels) between 0 and 1920.",
                );
            }
            if !(start_s >= 0.0 && start_s < end_s && end_s <= duration) {
                self.err(
                    "scene.overlay.time",
                    at("end_s"),
                    format!(
                        "times {start_s}..{end_s} s do not satisfy 0 <= start_s < end_s <= {duration}"
                    ),
                    format!("Set `start_s` and `end_s` so that 0 <= start_s < end_s <= {duration} (the scene duration)."),
                );
            }
            let (field, value) = opacity;
            if !(0.0..=1.0).contains(&value) {
                self.err(
                    "scene.overlay.opacity",
                    at(field),
                    format!("{field} {value} is outside 0..1"),
                    format!("Set `{field}` between 0 and 1."),
                );
            }
            for (field, color) in colors {
                if parse_hex(color).is_none() {
                    self.err(
                        "scene.overlay.color",
                        at(field),
                        format!("`{color}` is not a valid colour"),
                        "Write the colour as `#rrggbb` with six hex digits; it need not be in the palette.",
                    );
                }
            }
            let hits = crate::safe_zones::covered_by(o);
            if !hits.is_empty() {
                let list = hits
                    .iter()
                    .map(|(z, c)| format!("{} ({})", z.name, c.what))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.warn(
                    "scene.overlay.safe_zone",
                    at("y_px"),
                    format!("the text may be covered by the app UI on {list}"),
                    "Keep text inside x 120-780, y 288-1248 (free on TikTok, Instagram Reels, YouTube Shorts and Facebook Reels): move `y_px`, shorten the text or lower `size_px`. `zapframe draft` shows the zones as guides.",
                );
            }
        }
    }

    fn audio(&mut self) {
        let Some(a) = &self.scene.audio else {
            return;
        };
        let duration = self.scene.canvas.duration_s;
        let mut gains: Vec<(String, f64, f64)> = Vec::new();
        let mut ids = HashSet::new();
        let mut id = |v: &mut Self, path: String, id: &str| {
            if !ids.insert(id.to_string()) {
                v.err(
                    "scene.audio.duplicate_id",
                    path,
                    format!("sound id `{id}` is used more than once"),
                    "Give every ambience, cue and voice clip a unique `id`.",
                );
            }
        };
        if let Some(m) = &a.music {
            self.music_key("/audio/music", Some(&m.root), m.tempo_bpm);
            gains.push(("/audio/music/gain_db".into(), m.gain_db, 0.0));
            self.music_sections(m, duration, &mut gains);
        }
        for (i, b) in a.ambience.iter().enumerate() {
            let at = |f: &str| format!("/audio/ambience/{i}/{f}");
            id(self, at("id"), &b.id);
            self.want(at("want"), &b.want);
            let end = b.end_s.unwrap_or(duration);
            if !(b.start_s >= 0.0 && b.start_s < end && end <= duration) {
                self.err(
                    "scene.audio.time",
                    at("end_s"),
                    format!(
                        "times {}..{end} s do not satisfy 0 <= start_s < end_s <= {duration}",
                        b.start_s
                    ),
                    format!("Set `start_s` and `end_s` so that 0 <= start_s < end_s <= {duration} (the scene duration)."),
                );
            }
            gains.push((at("gain_db"), b.gain_db, 0.0));
        }
        for (i, c) in a.cues.iter().enumerate() {
            let at = |f: &str| format!("/audio/cues/{i}/{f}");
            id(self, at("id"), &c.id);
            self.want(at("want"), &c.want);
            self.start(at("at_s"), c.at_s, duration);
            if !(0.05..=10.0).contains(&c.dur_s) {
                self.err(
                    "scene.audio.cue.dur",
                    at("dur_s"),
                    format!("dur_s {} is outside 0.05..10", c.dur_s),
                    "Set `dur_s` between 0.05 and 10 seconds.",
                );
            }
            gains.push((at("gain_db"), c.gain_db, 0.0));
        }
        gains.push(("/audio/auto/gain_db".into(), a.auto.gain_db, 0.0));
        for (i, v) in a.voice.iter().enumerate() {
            let at = |f: &str| format!("/audio/voice/{i}/{f}");
            id(self, at("id"), &v.id);
            if v.file.trim().is_empty() {
                self.err(
                    "scene.audio.voice.file",
                    at("file"),
                    "voice clip file is empty",
                    "Set `file` to the user's recording, relative to the scene file's folder.",
                );
            }
            self.start(at("at_s"), v.at_s, duration);
            gains.push((at("gain_db"), v.gain_db, 12.0));
        }
        for (path, db, max) in gains {
            if !(db >= -40.0 && db <= max) {
                self.err(
                    "scene.audio.gain",
                    path,
                    format!("gain_db {db} is outside -40..{max}"),
                    format!("Set `gain_db` between -40 and {max}; the mix is normalized to -15 LUFS, so gains only set the balance."),
                );
            }
        }
    }

    /// The key and tempo of the music, or of one of its sections, at `base`.
    fn music_key(&mut self, base: &str, root: Option<&str>, tempo_bpm: Option<f64>) {
        if let Some(root) = root
            && crate::audio::root_semitone(root).is_none()
        {
            self.err(
                "scene.audio.music.root",
                format!("{base}/root"),
                format!("`{root}` is not a note name"),
                "Use one of C, C#, D, Eb, E, F, F#, G, Ab, A, Bb, B.",
            );
        }
        if let Some(bpm) = tempo_bpm
            && !(40.0..=200.0).contains(&bpm)
        {
            self.err(
                "scene.audio.music.tempo",
                format!("{base}/tempo_bpm"),
                format!("tempo_bpm {bpm} is outside 40..200"),
                "Set `tempo_bpm` between 40 and 200, or leave it out for the style's default.",
            );
        }
    }

    /// `music.crossfade_s` and `music.sections`: starts inside the clip and increasing.
    fn music_sections(
        &mut self,
        m: &crate::audio::Music,
        duration: f64,
        gains: &mut Vec<(String, f64, f64)>,
    ) {
        if let Some(x) = m.crossfade_s
            && !(0.1..=4.0).contains(&x)
        {
            self.err(
                "scene.audio.music.crossfade",
                "/audio/music/crossfade_s",
                format!("crossfade_s {x} is outside 0.1..4"),
                "Set `crossfade_s` between 0.1 and 4 seconds, or leave it out for 1 s.",
            );
        }
        let mut prev = 0.0_f64;
        for (i, s) in m.sections.iter().enumerate() {
            let base = format!("/audio/music/sections/{i}");
            if !(s.start_s > prev && s.start_s < duration) {
                self.err(
                    "scene.audio.music.section.start",
                    format!("{base}/start_s"),
                    format!(
                        "start_s {} must be after {prev} and before the clip end ({duration})",
                        s.start_s
                    ),
                    format!("Give sections increasing `start_s` values between 0 and {duration} (exclusive); the music fields above play from 0 until the first section."),
                );
            }
            prev = prev.max(s.start_s);
            self.music_key(&base, s.root.as_deref(), s.tempo_bpm);
            if let Some(g) = s.gain_db {
                gains.push((format!("{base}/gain_db"), g, 0.0));
            }
        }
    }

    fn want(&mut self, path: String, want: &str) {
        if want.trim().is_empty() {
            self.err(
                "scene.audio.want_empty",
                path,
                "the sound description is empty",
                "Describe the sound in words, e.g. \"rain on a tin roof\".",
            );
        }
    }

    fn start(&mut self, path: String, at_s: f64, duration: f64) {
        if !(at_s >= 0.0 && at_s < duration) {
            self.err(
                "scene.audio.time",
                path,
                format!("at_s {at_s} is outside 0..{duration}"),
                format!("Set `at_s` between 0 and {duration} (the scene duration)."),
            );
        }
    }
}
