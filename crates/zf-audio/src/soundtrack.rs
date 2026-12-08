//! Build a scene's soundtrack: music, ambience beds, cues, auto event sounds and voice clips,
//! mixed at their `gain_db`, fitted to the clip (tails folded back in a loop) and normalized.

use crate::earshot::{self, Heard, Request};
use crate::events::{AutoKind, events};
use crate::levels::{Levels, Raw, levels, measure};
use crate::loudness::{Loudness, TARGET_LUFS, measure as loudness_of, normalize};
use crate::procedural::{self, BedKind};
use crate::recipes;
use crate::{Rng, Stereo, db_to_gain, samples};
use serde::Serialize;
use std::path::PathBuf;
use zf_core::{Issue, Outcome, Reported};
use zf_scene::Scene;

/// Where to find inputs and tools.
#[derive(Debug, Clone)]
pub struct Options {
    /// Folder voice clip paths are relative to (the scene file's folder).
    pub scene_dir: PathBuf,
    /// earshot's sound cache.
    pub cache_dir: PathBuf,
    /// The earshot binary, or `None` for procedural sounds only.
    pub earshot: Option<PathBuf>,
    /// Whether earshot can listen (its listening extra is installed): every made sound is then
    /// checked against its words with `earshot match`.
    pub listen: bool,
}

/// One part of the mix, for the report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    /// The sound's id (`music`, an ambience/cue/voice id, or `auto:<layer>`).
    pub id: String,
    /// `music`, `ambience`, `cue`, `auto` or `voice`.
    pub kind: &'static str,
    /// `procedural` (music and spark crackles, always), `procedural (fallback)` (a described
    /// sound earshot did not make: not installed or failed; each also has an `audio.fallback`
    /// warning), `earshot`, `earshot_cache` or `file`.
    pub source: &'static str,
    /// earshot design id, voice preset, music style or event count.
    pub detail: String,
    /// Where it starts, how loud it is and where it is silent in the delivered mix.
    pub levels: Levels,
    /// What earshot heard in it, when listening is installed (earshot's sounds only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listen: Option<Heard>,
}

/// What `build` made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Soundtrack {
    pub parts: Vec<Part>,
    /// Loudness of the normalized mix.
    pub loudness: Loudness,
    /// Music tempo after loop snapping, when there is music.
    pub tempo_bpm: Option<f64>,
    /// Wall time of the build in seconds.
    pub seconds: f64,
}

/// A bed of `len` samples from `src`, tiled with 0.25 s crossfades when it is short. `wrap` makes
/// its end flow into its start (a full-clip bed in a looping scene); otherwise it fades in and
/// out over 0.3 s.
fn fit_bed(src: &Stereo, len: usize, wrap: bool) -> Stereo {
    if src.is_empty() || len == 0 {
        return Stereo::silence(len);
    }
    let xf = samples(0.25).min(src.len() / 2).max(1);
    let need = len + if wrap { xf } else { 0 };
    let mut out = Stereo::silence(need);
    let mut at = 0usize;
    while at < need {
        let first = at == 0;
        for i in 0..src.len().min(need - at) {
            // Fade each tile in over the crossfade (not the first) and out at its end.
            let fin = if first || i >= xf {
                1.0
            } else {
                i as f32 / xf as f32
            };
            let fout = if i + xf >= src.len() {
                (src.len() - i) as f32 / xf as f32
            } else {
                1.0
            };
            out.l[at + i] += src.l[i] * fin * fout;
            out.r[at + i] += src.r[i] * fin * fout;
        }
        at += src.len() - xf;
    }
    if wrap {
        for i in 0..xf {
            let a = i as f32 / xf as f32;
            out.l[i] = out.l[i] * a + out.l[len + i] * (1.0 - a);
            out.r[i] = out.r[i] * a + out.r[len + i] * (1.0 - a);
        }
        out.l.truncate(len);
        out.r.truncate(len);
    } else {
        let f = samples(0.3).min(len / 2).max(1);
        for i in 0..f {
            let g = i as f32 / f as f32;
            for ch in [&mut out.l, &mut out.r] {
                ch[i] *= g;
                ch[len - 1 - i] *= g;
            }
        }
    }
    out
}

/// The music's style, and what each section changes to and when: `ambient; 3s: chiptune C major`.
fn music_detail(m: &zf_scene::Music) -> String {
    let name = |s: zf_scene::MusicStyle| format!("{s:?}").to_lowercase();
    let mut d = name(m.style);
    for (i, s) in m.sections.iter().enumerate() {
        let e = m.section_music(i);
        d.push_str(&format!(
            "; {}s: {} {} {}",
            s.start_s,
            name(e.style),
            e.root,
            format!("{:?}", e.mode).to_lowercase()
        ));
    }
    d
}

/// The `source` of a described sound earshot did not make.
pub const FALLBACK: &str = "procedural (fallback)";

/// The warning of a part that fell back to a procedural sound.
fn fallback(kind: &str, id: &str, path: &str, installed: bool) -> Issue {
    let (why, hint) = if installed {
        (
            "earshot failed on it (see its audio.earshot_failed warning)",
            "Reword `want` (see Audio in `zapframe docs`) and build again; the procedural sound only follows a few words of it.",
        )
    } else {
        (
            "earshot is not installed",
            "Run `zapframe doctor` and follow the earshot hint for designed sounds.",
        )
    };
    Issue::new(
        "audio.fallback",
        path,
        format!("{kind} `{id}` is a procedural stand-in, not earshot's sound: {why}"),
        hint,
    )
}

/// A bed for the window `start_s..end_s` of a clip of `duration_s`: tiled from `src` with the
/// 0.3 s edge fades of [`fit_bed`], plus a linear ramp over `fade_s` at a bound inside the clip,
/// so the sound dissolves with its layer.
fn window_bed(src: &Stereo, start_s: f64, end_s: f64, fade_s: f64, duration_s: f64) -> Stereo {
    let n = samples(end_s - start_s);
    let mut bed = fit_bed(src, n, false);
    let f = samples(fade_s).min(n / 2);
    for i in 0..f {
        let g = i as f32 / f as f32;
        for ch in [&mut bed.l, &mut bed.r] {
            if start_s > 0.0 {
                ch[i] *= g;
            }
            if end_s < duration_s {
                ch[n - 1 - i] *= g;
            }
        }
    }
    bed
}

/// What a requested sound is for, so its result goes to the right place.
enum Use {
    Ambience(usize),
    Cue(usize),
    Plop,
    FireBed,
    RainBed,
}

/// Build the soundtrack of a scene that has an `audio` block.
pub fn build(scene: &Scene, opts: &Options) -> Outcome<(Stereo, Soundtrack)> {
    let t0 = std::time::Instant::now();
    let audio = scene.audio.as_ref().ok_or_else(|| {
        vec![Issue::new(
            "audio.none",
            "/audio",
            "the scene has no `audio` block",
            "Add an `audio` block (music, ambience, cues or voice) to the scene.",
        )]
    })?;
    let c = &scene.canvas;
    let (len, looped) = (samples(c.duration_s), c.looped);
    let mut warnings = Vec::new();
    let mut parts = Vec::new();
    let mut mix = Stereo::silence(len);
    let auto = if audio.auto.enabled {
        events(scene)
    } else {
        Vec::new()
    };

    // 1. Ask earshot for every described sound at once.
    let mut reqs = Vec::new();
    let mut uses = Vec::new();
    for (i, b) in audio.ambience.iter().enumerate() {
        let span = b.end_s.unwrap_or(c.duration_s) - b.start_s;
        reqs.push(Request {
            want: b.want.clone(),
            dur_s: span.min(120.0),
            seed: scene.seed,
            path: format!("/audio/ambience/{i}/want"),
            recipe: recipes::for_want(&b.want),
        });
        uses.push(Use::Ambience(i));
    }
    for (i, q) in audio.cues.iter().enumerate() {
        reqs.push(Request {
            want: q.want.clone(),
            dur_s: q.dur_s,
            seed: scene.seed,
            path: format!("/audio/cues/{i}/want"),
            recipe: recipes::for_want(&q.want),
        });
        uses.push(Use::Cue(i));
    }
    let beds = |k: AutoKind| auto.iter().any(|e| e.kind == k);
    for (k, want, dur, u) in [
        (
            AutoKind::DropPlop,
            "a single water drop plop",
            0.6,
            Use::Plop,
        ),
        (
            AutoKind::FireBed,
            "crackling campfire",
            c.duration_s,
            Use::FireBed,
        ),
        (AutoKind::RainBed, "steady rain", c.duration_s, Use::RainBed),
    ] {
        if beds(k) {
            reqs.push(Request {
                want: want.to_string(),
                dur_s: dur.min(120.0),
                seed: scene.seed,
                path: "/audio/auto".into(),
                recipe: None,
            });
            uses.push(u);
        }
    }
    let made: Vec<Option<earshot::Made>> = match &opts.earshot {
        Some(bin) if !reqs.is_empty() => earshot::make_all(bin, &opts.cache_dir, &reqs)
            .into_iter()
            .map(|r| r.map_err(|e| warnings.push(e)).ok())
            .collect(),
        _ => {
            if !reqs.is_empty() {
                warnings.push(Issue::new(
                    "audio.earshot_missing",
                    "/audio",
                    "earshot is not installed, so ambience, cues and event sounds are procedural",
                    "Run `zapframe doctor` and follow the earshot hint for designed sounds.",
                ));
            }
            reqs.iter().map(|_| None).collect()
        }
    };
    for (r, m) in reqs.iter().zip(&made) {
        if let Some(m) = m
            && !m.unknown.is_empty()
            && r.recipe.is_none()
        {
            warnings.push(Issue::new(
                "audio.earshot_guess",
                r.path.clone(),
                format!(
                    "earshot did not understand {} in \"{}\", so it made its nearest design, {}",
                    m.unknown
                        .iter()
                        .map(|w| format!("\"{w}\""))
                        .collect::<Vec<_>>()
                        .join(", "),
                    r.want,
                    m.design
                ),
                "Name the sound with words earshot knows (`earshot sounds --search <word>`) or a shipped recipe's words; see Audio in `zapframe docs`.",
            ));
        }
    }
    // 1b. Listen to each made sound against its words, when earshot can.
    let heard: Vec<Option<Heard>> = match &opts.earshot {
        Some(bin) if opts.listen => reqs
            .iter()
            .zip(&made)
            .map(|(r, m)| {
                let m = m.as_ref()?;
                match earshot::listen(bin, &opts.cache_dir, r, m) {
                    Ok(h) => {
                        if h.poor() {
                            warnings.push(mismatch(r, m, &h));
                        }
                        Some(h)
                    }
                    Err(e) => {
                        warnings.push(e);
                        None
                    }
                }
            })
            .collect(),
        _ => reqs.iter().map(|_| None).collect(),
    };
    let installed = opts.earshot.is_some();
    // The source of a described sound; a fallback also gets its own warning.
    let mut source = |m: &Option<earshot::Made>, kind: &str, id: &str, path: &str| match m {
        Some(m) if m.cached => "earshot_cache",
        Some(_) => "earshot",
        None => {
            warnings.push(fallback(kind, id, path, installed));
            FALLBACK
        }
    };
    let design = |m: &Option<earshot::Made>, fallback: &str| {
        m.as_ref()
            .map_or_else(|| fallback.to_string(), |m| m.design.clone())
    };
    // One track per part (same order): where it was placed, for its levels.
    let mut tracks: Vec<Track> = Vec::new();
    let track = |raw: Raw, path: String, continuous: bool| Track {
        raw,
        path,
        continuous,
    };

    // 2. Music.
    let mut tempo_bpm = None;
    if let Some(m) = &audio.music {
        let music = crate::music::render(m, scene.seed, c.duration_s, looped);
        let g = db_to_gain(m.gain_db);
        mix.mix_in(&music, 0, g);
        tempo_bpm = Some(crate::music::tempo(m, c.duration_s, looped));
        parts.push(part("music", "music", "procedural", music_detail(m), None));
        tracks.push(track(
            measure(&music, 0, g, len),
            "/audio/music".into(),
            true,
        ));
    }

    // 3. Described sounds.
    let mut plop: Option<Stereo> = None;
    let mut drops: Option<usize> = None;
    for ((u, m), h) in uses.iter().zip(&made).zip(&heard) {
        match *u {
            Use::Ambience(i) => {
                let b = &audio.ambience[i];
                let end = b.end_s.unwrap_or(c.duration_s);
                let (at, n) = (samples(b.start_s), samples(end - b.start_s));
                let full = looped && b.start_s == 0.0 && end >= c.duration_s;
                let src = m.as_ref().map_or_else(
                    || procedural::bed(BedKind::from_words(&b.want), n, scene.seed, full),
                    |m| m.sound.clone(),
                );
                let bed = fit_bed(&src, n, full);
                let g = db_to_gain(b.gain_db);
                mix.mix_in(&bed, at, g);
                let kind = format!("{:?}", BedKind::from_words(&b.want)).to_lowercase();
                parts.push(part(
                    &b.id,
                    "ambience",
                    source(m, "ambience", &b.id, &format!("/audio/ambience/{i}/want")),
                    design(m, &kind),
                    h.clone(),
                ));
                tracks.push(track(
                    measure(&bed, at, g, len),
                    format!("/audio/ambience/{i}"),
                    true,
                ));
            }
            Use::Cue(i) => {
                let q = &audio.cues[i];
                let (snd, onset) = m.as_ref().map_or_else(
                    || (procedural::hit(&q.want, q.dur_s, scene.seed), 0.0),
                    |m| (m.sound.clone(), m.onset_s),
                );
                let at = samples((q.at_s - onset).max(0.0));
                let g = db_to_gain(q.gain_db);
                mix.mix_in(&snd, at, g);
                parts.push(part(
                    &q.id,
                    "cue",
                    source(m, "cue", &q.id, &format!("/audio/cues/{i}/want")),
                    design(m, "hit"),
                    h.clone(),
                ));
                tracks.push(track(
                    measure(&snd, at, g, len),
                    format!("/audio/cues/{i}"),
                    false,
                ));
            }
            Use::Plop => {
                plop = m.as_ref().map(|m| {
                    // Line the peak up with the impact: drop what comes before it.
                    let mut s = m.sound.clone();
                    let cut = samples(m.peak_s).min(s.len());
                    s.l.drain(..cut);
                    s.r.drain(..cut);
                    s
                });
                parts.push(part(
                    "auto:drops",
                    "auto",
                    source(m, "auto", "auto:drops", "/audio/auto"),
                    design(m, "plop"),
                    h.clone(),
                ));
                // Measured as the drops land (step 4).
                drops = Some(tracks.len());
                tracks.push(track(Raw::default(), "/audio/auto".into(), false));
            }
            Use::FireBed | Use::RainBed => {
                let (kind, words) = if matches!(u, Use::FireBed) {
                    (AutoKind::FireBed, "fire")
                } else {
                    (AutoKind::RainBed, "rain")
                };
                let src = m.as_ref().map_or_else(
                    || procedural::bed(BedKind::from_words(words), len, scene.seed, looped),
                    |m| m.sound.clone(),
                );
                let full_bed = fit_bed(&src, len, looped);
                for e in auto.iter().filter(|e| e.kind == kind) {
                    // A bed over its layer's window: the whole clip as before, or the window
                    // alone with short fades at its edges (longer when the layer dissolves).
                    let (at, bed) = if e.at_s <= 0.0 && e.end_s >= c.duration_s {
                        (0, full_bed.clone())
                    } else {
                        (
                            samples(e.at_s),
                            window_bed(&src, e.at_s, e.end_s, e.fade_s, c.duration_s),
                        )
                    };
                    let panned = Stereo {
                        l: bed
                            .l
                            .iter()
                            .map(|v| v * (1.0 - e.pan.max(0.0) * 0.5))
                            .collect(),
                        r: bed
                            .r
                            .iter()
                            .map(|v| v * (1.0 + e.pan.min(0.0) * 0.5))
                            .collect(),
                    };
                    let g = db_to_gain(audio.auto.gain_db) * e.gain * 0.7;
                    mix.mix_in(&panned, at, g);
                    let id = format!("auto:{}", e.layer);
                    parts.push(part(
                        &id,
                        "auto",
                        source(m, "auto", &id, "/audio/auto"),
                        design(m, words),
                        h.clone(),
                    ));
                    tracks.push(track(
                        measure(&panned, at, g, len),
                        "/audio/auto".into(),
                        true,
                    ));
                }
            }
        }
    }

    // 4. One-shot event sounds.
    let auto_gain = db_to_gain(audio.auto.gain_db);
    let mut pops = 0usize;
    let mut sparks = Raw::default();
    let mut rng = Rng::new(scene.seed, 0x5EA7);
    for e in &auto {
        let mono = match e.kind {
            AutoKind::DropPlop => match &plop {
                Some(p) => {
                    let p = procedural::repitch(p, e.pitch);
                    let mono: Vec<f32> = p.l.iter().zip(&p.r).map(|(a, b)| 0.5 * (a + b)).collect();
                    mono
                }
                None => procedural::plop(&mut rng),
            },
            AutoKind::SparkPop => {
                pops += 1;
                procedural::crackle(&mut rng)
            }
            AutoKind::FireBed | AutoKind::RainBed => continue,
        };
        let s = procedural::pan(&mono, e.pan);
        let (at, g) = (samples(e.at_s), auto_gain * e.gain);
        mix.mix_in(&s, at, g);
        let raw = measure(&s, at, g, len);
        match (e.kind, drops) {
            (AutoKind::DropPlop, Some(k)) => tracks[k].raw.merge(&raw),
            _ => sparks.merge(&raw),
        }
    }
    if pops > 0 {
        parts.push(part(
            "auto:sparks",
            "auto",
            "procedural",
            format!("{pops} crackles"),
            None,
        ));
        tracks.push(track(sparks, "/audio/auto".into(), false));
    }

    // 5. Voice clips.
    for (i, v) in audio.voice.iter().enumerate() {
        let path = opts.scene_dir.join(&v.file);
        if !path.is_file() {
            return Err(vec![Issue::new(
                "audio.voice_missing",
                format!("/audio/voice/{i}/file"),
                format!("voice clip {} does not exist", path.display()),
                "Record the line, save it next to the scene (or fix `file`, which is relative to the scene file's folder).",
            )]);
        }
        let dry = crate::io::decode_mono(&path).map_err(|e| vec![e])?;
        let wet = crate::voice::apply(v.preset, &dry);
        let (at, g) = (samples(v.at_s), db_to_gain(v.gain_db));
        mix.mix_in(&wet, at, g);
        parts.push(part(
            &v.id,
            "voice",
            "file",
            v.preset.name().to_string(),
            None,
        ));
        tracks.push(track(
            measure(&wet, at, g, len),
            format!("/audio/voice/{i}"),
            false,
        ));
    }

    mix.fit(len, looped);
    let before = loudness_of(&mix).integrated_lufs;
    normalize(&mut mix).map_err(|e| vec![e])?;
    let loudness = crate::loudness::aac_safe(&mut mix).map_err(|e| vec![e])?;
    warnings.extend(crate::loudness::short_of_target(&loudness));
    debug_assert_eq!(mix.len(), len);
    // 6. Every part's levels in the delivered mix, and the parts QA should look at.
    let norm_db = if before.is_finite() {
        TARGET_LUFS - before
    } else {
        0.0
    };
    debug_assert_eq!(parts.len(), tracks.len());
    for (p, t) in parts.iter_mut().zip(&tracks) {
        p.levels = levels(&t.raw, norm_db);
        warnings.extend(level_issues(p, t));
    }
    Ok(Reported {
        data: (
            mix,
            Soundtrack {
                parts,
                loudness,
                tempo_bpm,
                seconds: t0.elapsed().as_secs_f64(),
            },
        ),
        warnings,
    })
}

/// Where a part was placed in the mix.
struct Track {
    raw: Raw,
    /// JSON pointer of the part in the scene.
    path: String,
    /// A bed or music, which should not fall silent.
    continuous: bool,
}

fn part(
    id: &str,
    kind: &'static str,
    source: &'static str,
    detail: String,
    listen: Option<Heard>,
) -> Part {
    Part {
        id: id.to_string(),
        kind,
        source,
        detail,
        levels: levels(&Raw::default(), 0.0),
        listen,
    }
}

/// A delivered peak under this (dBFS) is a silent part.
pub const EMPTY_DBFS: f64 = -60.0;
/// A delivered peak under this (dBFS), 20 dB under the mix's loudness, is probably inaudible
/// under the rest.
pub const QUIET_DBFS: f64 = TARGET_LUFS - 20.0;
/// A peak over this (dBFS) before the limiter is squashed by it.
pub const LOUD_DBFS: f64 = 3.0;
/// A bed or the music silent this long (s) has dropped out.
pub const DROPOUT_S: f64 = 0.5;

/// The warnings a part's levels call for: empty, out of level, or a bed that drops out.
fn level_issues(p: &Part, t: &Track) -> Vec<Issue> {
    let lv = &p.levels;
    let name = format!("{} `{}`", p.kind, p.id);
    let mut out = Vec::new();
    if lv.peak_dbfs.is_nan() || lv.peak_dbfs < EMPTY_DBFS {
        out.push(Issue::new(
            "audio.part.empty",
            t.path.clone(),
            format!(
                "{name} is silent in the mix (peak {:.0} dBFS)",
                lv.peak_dbfs
            ),
            "Check its sound (`want`, file, time span) and `gain_db`; a silent part adds nothing.",
        ));
        return out;
    }
    if lv.peak_dbfs < QUIET_DBFS {
        out.push(Issue::new(
            "audio.part.level",
            t.path.clone(),
            format!(
                "{name} peaks at {:.0} dBFS in the mix: probably inaudible",
                lv.peak_dbfs
            ),
            "Raise its `gain_db` (or lower the other parts); the mix is normalized as a whole, so gains only set the balance.",
        ));
    } else if lv.peak_dbfs > LOUD_DBFS {
        out.push(Issue::new(
            "audio.part.level",
            t.path.clone(),
            format!(
                "{name} peaks at +{:.1} dBFS before the limiter, which squashes it",
                lv.peak_dbfs
            ),
            "Lower its `gain_db` (or raise the other parts) so the true-peak limiter does not flatten it.",
        ));
    }
    if t.continuous
        && let Some([a, b]) = lv.silences.iter().find(|[a, b]| b - a >= DROPOUT_S)
    {
        out.push(Issue::new(
            "audio.part.dropout",
            t.path.clone(),
            format!("{name} drops out from {a} s to {b} s"),
            "A bed or the music should run unbroken: listen to it, reword `want` or check the sound (its `levels.silences` lists every gap).",
        ));
    }
    out
}

/// The warning of a made sound earshot hears as a poor match for its words.
fn mismatch(r: &Request, m: &earshot::Made, h: &Heard) -> Issue {
    let like = h
        .heard_as
        .as_ref()
        .map_or_else(String::new, |t| format!("; it sounds most like \"{t}\""));
    Issue::new(
        "audio.listen.mismatch",
        r.path.clone(),
        format!(
            "earshot hears its {} as a poor match for \"{}\" (z {:.1}, {}){like}",
            m.design, r.want, h.z, h.verdict
        ),
        "Listen to it; if it is wrong, reword `want` as one physical sound (thing, action, material) or use a shipped recipe's words (see Audio in `zapframe docs`), then build again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_bed_tiles_short_sounds_and_wraps_loops() {
        let src = Stereo::from_mono(&vec![0.5; samples(1.0)]);
        let n = samples(2.5);
        let open = fit_bed(&src, n, false);
        assert_eq!(open.len(), n);
        assert_eq!(open.l[0], 0.0, "fades in");
        assert!((open.l[n / 2] - 0.5).abs() < 0.05, "tiles without dips");
        let wrapped = fit_bed(&src, n, true);
        assert_eq!(wrapped.len(), n);
        assert!(wrapped.l[0] > 0.4, "no fade at a loop seam");
    }
}
