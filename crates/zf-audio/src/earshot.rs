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
        "",
        format!("earshot could not make \"{}\": {msg}", r.want),
        "A procedural sound was used instead. Reword the description, or run `zapframe doctor` to check earshot.",
    )
}

/// Make a sound with earshot, or take it from `cache_dir`.
pub fn make(bin: &Path, cache_dir: &Path, r: &Request) -> Result<Made, Issue> {
    let key = cache_key(r);
    let wav = cache_dir.join(format!("{key}.wav"));
    let meta = cache_dir.join(format!("{key}.json"));
    let read = |cached: bool| -> Result<Made, Issue> {
        let text = std::fs::read_to_string(&meta).map_err(|e| failed(r, e.to_string()))?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| failed(r, e.to_string()))?;
        let take = &v["takes"][0];
        Ok(Made {
            sound: crate::io::decode(&wav)?,
            onset_s: take["onset_s"].as_f64().unwrap_or(0.0),
            peak_s: take["peak_s"].as_f64().unwrap_or(0.0),
            design: v["sound"].as_str().unwrap_or("").to_string(),
            cached,
        })
    };
    if wav.is_file()
        && meta.is_file()
        && let Ok(m) = read(true)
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
    if !out.status.success() || !tmp.is_file() {
        let _ = std::fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        return Err(failed(r, format!("exit {}: {last}", out.status)));
    }
    std::fs::write(&meta, &out.stdout).map_err(|e| failed(r, e.to_string()))?;
    std::fs::rename(&tmp, &wav).map_err(|e| failed(r, e.to_string()))?;
    read(false)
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
    }
}
