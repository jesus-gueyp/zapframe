//! ffmpeg export: encode profiles, metadata scrub and output verification (PLAN section 5, D8).
//!
//! Raw RGBA frames are piped to ffmpeg's stdin (no PNG round-trip); an optional RGBA PNG
//! sequence is composited on top. `verify` re-reads the finished MP4 and checks codec, tags,
//! frame count, `moov` placement and that no tool or AI provenance string survived the scrub.

mod boxes;
mod encode;
mod verify;

pub use boxes::{BoxInfo, walk_boxes};
pub use encode::{
    EncodeReport, EncodeSpec, Encoder, OverlaySeq, Profile, build_args, find_ffmpeg, install_hint,
};
pub use verify::{
    Check, Expect, LOUDNESS_LUFS, TRUE_PEAK_MAX_DBTP, VerifyReport, find_ffprobe, measure_loudness,
    output_frame_count, run_checks, verify,
};

/// Output frame width of the pixel layer, in pixels.
pub const FRAME_W: usize = 1080;
/// Output frame height of the pixel layer, in pixels.
pub const FRAME_H: usize = 1920;
/// Bytes in one raw RGBA frame.
pub const FRAME_BYTES: usize = FRAME_W * FRAME_H * 4;
