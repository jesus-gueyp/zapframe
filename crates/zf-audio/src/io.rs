//! Audio files: decode anything ffmpeg reads to 48 kHz `f32`, and write 32-bit float WAV.

use crate::{SR, Stereo};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use zf_core::Issue;

fn decode_raw(path: &Path) -> Result<Vec<f32>, Issue> {
    let ffmpeg = zf_export::find_ffmpeg()?;
    let out = Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-f",
            "f32le",
            "-ac",
            "2",
            "-ar",
            &SR.to_string(),
            "-",
        ])
        .output()
        .map_err(|e| {
            Issue::new(
                "audio.decode",
                path.display().to_string(),
                format!("cannot run ffmpeg to read {}: {e}", path.display()),
                "Run `zapframe doctor` to check ffmpeg.",
            )
        })?;
    if !out.status.success() {
        return Err(Issue::new(
            "audio.decode",
            path.display().to_string(),
            format!(
                "ffmpeg cannot read {}: {}",
                path.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Pass a readable audio file (WAV, M4A, MP3, FLAC or OGG).",
        ));
    }
    Ok(out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

/// Decode a file to 48 kHz stereo.
pub fn decode(path: &Path) -> Result<Stereo, Issue> {
    let raw = decode_raw(path)?;
    let mut s = Stereo::silence(raw.len() / 2);
    for (i, f) in raw.as_chunks::<2>().0.iter().enumerate() {
        s.l[i] = f[0];
        s.r[i] = f[1];
    }
    Ok(s)
}

/// Decode a file to 48 kHz mono (channels averaged).
pub fn decode_mono(path: &Path) -> Result<Vec<f32>, Issue> {
    // ffmpeg's own downmix scales the sum, so average the channels here.
    let s = decode(path)?;
    Ok(s.l.iter().zip(&s.r).map(|(l, r)| 0.5 * (l + r)).collect())
}

/// Write a 48 kHz stereo 32-bit float WAV.
pub fn write_wav(path: &Path, s: &Stereo) -> std::io::Result<()> {
    let n = s.len() as u32;
    let data = n * 8;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&SR.to_le_bytes());
    b.extend_from_slice(&(SR * 8).to_le_bytes());
    b.extend_from_slice(&8u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for i in 0..s.len() {
        b.extend_from_slice(&s.l[i].to_le_bytes());
        b.extend_from_slice(&s.r[i].to_le_bytes());
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&b)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trips_through_ffmpeg() {
        if zf_export::find_ffmpeg().is_err() {
            eprintln!("skipping: no ffmpeg");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let s = Stereo {
            l: (0..4800).map(|i| (i as f32 / 4800.0) - 0.5).collect(),
            r: (0..4800).map(|i| 0.25 * (i as f32 / 300.0).sin()).collect(),
        };
        write_wav(&p, &s).unwrap();
        assert_eq!(decode(&p).unwrap(), s);
        let m = decode_mono(&p).unwrap();
        assert_eq!(m.len(), 4800);
        assert!((m[100] - (s.l[100] + s.r[100]) / 2.0).abs() < 1e-4);
        let e = decode(&dir.path().join("missing.wav")).unwrap_err();
        assert_eq!(e.code, "audio.decode");
    }
}
