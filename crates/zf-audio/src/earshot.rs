//! earshot bridge: `earshot make "<want>" --dur D --seed S -o x.wav --json`, cached by a hash of the
//! request so a redraft reuses every sound it already made.

use crate::Stereo;
use std::path::{Path, PathBuf};
use std::process::Command;
use zf_core::Issue;

/// The earshot release zapframe pins (`zapframe doctor` installs it); part of the cache key.
pub const EARSHOT_PIN: &str = "1.0.0";

/// One sound to make.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub want: String,
    pub dur_s: f64,
    pub seed: u32,
    /// JSON pointer of the scene field that asked for it (`/audio/cues/0/want`), for issues; not
    /// part of the cache key.
    pub path: String,
}

/// A made (or cached) sound.
#[derive(Debug, Clone)]
pub struct Made {
    pub sound: Stereo,
    /// Where the sound starts, in seconds from the file start.
    pub onset_s: f64,
    /// Where it peaks, in seconds from the file start.
    pub peak_s: f64,
    /// earshot's design id, e.g. `splash/small`.
    pub design: String,
    /// Whether it came from the cache.
    pub cached: bool,
}

/// FNV-1a 64: a stable hash (the same on every platform and run).
fn fnv64(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The cache file stem of a request.
pub fn cache_key(r: &Request) -> String {
    format!(
        "{:016x}",
        fnv64(&format!(
            "earshot {EARSHOT_PIN}\n{}\n{:.3}\n{}",
            r.want, r.dur_s, r.seed
        ))
    )
}

fn failed(r: &Request, msg: String) -> Issue {
    Issue::new(
        "audio.earshot_failed",
        r.path.clone(),
        format!(
            "earshot could not make \"{}\" ({:.2} s, seed {}): {msg}",
            r.want, r.dur_s, r.seed
        ),
        "A procedural sound was used instead. Reword the description (see Audio in `zapframe docs`), or run `zapframe doctor` to check earshot.",
    )
}

/// Peak (dBFS) under which a made sound counts as silent.
pub const SILENT_DBFS: f64 = -60.0;

/// Why a decoded sound is unusable, if it is: empty or silent.
fn unusable(s: &Stereo) -> Option<String> {
    if s.is_empty() {
        return Some("the file it wrote has no samples".into());
    }
    let peak = 20.0 * f64::from(s.peak()).max(1e-12).log10();
    (peak < SILENT_DBFS).then(|| format!("the file it wrote is silent (peak {peak:.0} dBFS)"))
}

/// A made sound from earshot's JSON result (`meta`) and its decoded file.
fn made(meta: &str, sound: Stereo, cached: bool) -> Result<Made, String> {
    let v: serde_json::Value =
        serde_json::from_str(meta).map_err(|e| format!("its JSON result cannot be read: {e}"))?;
    let take = &v["takes"][0];
    Ok(Made {
        sound,
        onset_s: take["onset_s"].as_f64().unwrap_or(0.0),
        peak_s: take["peak_s"].as_f64().unwrap_or(0.0),
        design: v["sound"].as_str().unwrap_or("").to_string(),
        cached,
    })
}

/// Make a sound with earshot, or take it from `cache_dir`. A run that exits 0 but leaves no file,
/// a file that does not decode or a silent one is a failure, and nothing is cached; a cached
/// sound that is no longer usable is made again.
pub fn make(bin: &Path, cache_dir: &Path, r: &Request) -> Result<Made, Issue> {
    let key = cache_key(r);
    let wav = cache_dir.join(format!("{key}.wav"));
    let meta = cache_dir.join(format!("{key}.json"));
    if wav.is_file()
        && meta.is_file()
        && let Ok(text) = std::fs::read_to_string(&meta)
        && let Ok(sound) = crate::io::decode(&wav)
        && unusable(&sound).is_none()
        && let Ok(m) = made(&text, sound, true)
    {
        return Ok(m);
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| failed(r, e.to_string()))?;
    // Write under a temporary name, then rename: a crash never leaves a half file in the cache.
    let tmp = cache_dir.join(format!("{key}.partial.wav"));
    let out = Command::new(bin)
        .args(["make", &r.want, "--dur", &format!("{:.3}", r.dur_s)])
        .args(["--seed", &r.seed.to_string(), "--json", "-o"])
        .arg(&tmp)
        .output()
        .map_err(|e| failed(r, e.to_string()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map_or(String::new(), |l| format!(" ({})", l.trim()));
    let fail = |msg: String| {
        let _ = std::fs::remove_file(&tmp);
        failed(r, msg)
    };
    if !out.status.success() {
        return Err(fail(format!("exit {}{last}", out.status)));
    }
    if !tmp.is_file() {
        return Err(fail(format!("earshot exited 0 but wrote no file{last}")));
    }
    let sound = crate::io::decode(&tmp).map_err(|e| {
        fail(format!(
            "the file it wrote cannot be decoded: {}",
            e.message
        ))
    })?;
    if let Some(why) = unusable(&sound) {
        return Err(fail(why));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let m = made(&text, sound, false).map_err(&fail)?;
    std::fs::write(&meta, &text).map_err(|e| fail(e.to_string()))?;
    std::fs::rename(&tmp, &wav).map_err(|e| fail(e.to_string()))?;
    Ok(m)
}

/// Make several sounds at once, one thread each (earshot runs single-threaded per call).
pub fn make_all(bin: &Path, cache_dir: &Path, reqs: &[Request]) -> Vec<Result<Made, Issue>> {
    std::thread::scope(|s| {
        let handles: Vec<_> = reqs
            .iter()
            .map(|r| s.spawn(move || make(bin, cache_dir, r)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("earshot thread does not panic"))
            .collect()
    })
}

/// The shared sound cache: `<zapframe data dir>/cache/earshot`.
pub fn default_cache_dir() -> PathBuf {
    zf_doctor::data_dir().join("cache/earshot")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(want: &str) -> Request {
        Request {
            want: want.into(),
            dur_s: 0.8,
            seed: 3,
            path: "/audio/cues/0/want".into(),
        }
    }

    #[test]
    fn cache_key_is_stable_and_depends_on_every_field() {
        let a = req("a water drop");
        assert_eq!(cache_key(&a), cache_key(&a.clone()));
        assert_eq!(cache_key(&a).len(), 16);
        let mut b = a.clone();
        b.seed = 4;
        let mut c = a.clone();
        c.dur_s = 0.9;
        let mut d = a.clone();
        d.want.push('s');
        for o in [b, c, d] {
            assert_ne!(cache_key(&a), cache_key(&o));
        }
        let mut e = a.clone();
        e.path = "/audio/ambience/3/want".into();
        assert_eq!(
            cache_key(&a),
            cache_key(&e),
            "the path is not part of the key"
        );
    }

    #[test]
    fn makes_once_then_reads_the_cache() {
        let Some(bin) = zf_doctor::find_earshot() else {
            eprintln!("skipping: no earshot");
            return;
        };
        if zf_export::find_ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let r = req("a single water drop plop");
        let first = make(&bin, dir.path(), &r).unwrap();
        assert!(!first.cached && !first.sound.is_empty() && !first.design.is_empty());
        let again = make(&bin, dir.path(), &r).unwrap();
        assert!(again.cached);
        assert_eq!(again.sound, first.sound);
        let n = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(n, 2, "only the wav and its json stay in the cache");
    }

    #[test]
    fn a_missing_binary_fails_with_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let e = make(Path::new("/nonexistent/earshot"), dir.path(), &req("x")).unwrap_err();
        assert_eq!(e.code, "audio.earshot_failed");
        assert_eq!(e.path, "/audio/cues/0/want");
        assert!(
            e.message.contains("\"x\" (0.80 s, seed 3)"),
            "{}",
            e.message
        );
    }
}
