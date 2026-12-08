//! The dated table of the four networks: upload page, text and video limits, labelling rule and
//! sources. A limit with `verified: false` has no primary source; breaking it is a warning, not
//! an error. Rules change, so every value carries the date they were checked ([`CHECKED`]).

/// When the table was checked against the sources.
pub const CHECKED: &str = "2026-12-08";

/// One numeric limit and whether a primary source states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub value: u32,
    /// True when a primary source (the network's own docs) states the value.
    pub verified: bool,
}

const fn lim(value: u32, verified: bool) -> Limit {
    Limit { value, verified }
}

/// What one network asks of a short vertical video and its texts.
#[derive(Debug, Clone, Copy)]
pub struct Network {
    /// Stable id, the same as `zf_scene::safe_zones::SAFE_ZONES`.
    pub id: &'static str,
    pub name: &'static str,
    pub upload_url: &'static str,
    pub upload_url_verified: bool,
    pub upload_steps: &'static [&'static str],
    /// Characters in the caption (description plus hashtags); YouTube: the description.
    pub caption: Limit,
    /// Characters in the title, for networks that have one.
    pub title: Option<Limit>,
    /// Hashtags per post.
    pub hashtags: Option<Limit>,
    /// Longest short-format video, in seconds.
    pub max_duration_s: Limit,
    /// Frame rate range `(min, max)`.
    pub fps: (u32, u32),
    pub cover_note: &'static str,
    /// The network's AI-label (disclosure) rule.
    pub ai_label: &'static str,
    pub sources: &'static [&'static str],
}

const META_LABEL: &str =
    "Meta may require a label for photorealistic video or realistic audio made or altered with AI.";

pub static NETWORKS: [Network; 4] = [
    Network {
        id: "tiktok",
        name: "TikTok",
        upload_url: "https://www.tiktok.com/tiktokstudio/upload",
        upload_url_verified: false,
        upload_steps: &[
            "Open TikTok Studio and sign in.",
            "Select the video file.",
            "Paste the caption (hashtags included) and set the cover.",
            "Review the AI-generated content setting, then post.",
        ],
        caption: lim(2200, true),
        title: None,
        hashtags: None,
        max_duration_s: lim(600, false),
        fps: (23, 60),
        cover_note: "Pick a frame with the Cover slider.",
        ai_label: "Required for realistic AI-generated images, audio or video; not for cartoon or stylized content. TikTok may also label automatically.",
        sources: &[
            "https://developers.tiktok.com/doc/content-posting-api-media-transfer-guide",
            "https://support.tiktok.com/en/using-tiktok/creating-videos/ai-generated-content",
        ],
    },
    Network {
        id: "instagram_reels",
        name: "Instagram Reels",
        upload_url: "https://www.instagram.com/",
        upload_url_verified: true,
        upload_steps: &[
            "Open instagram.com and sign in.",
            "Create > Post > Select from computer.",
            "Choose the video, set the cover and paste the caption.",
            "Review the AI label, then share.",
        ],
        caption: lim(2200, false),
        title: None,
        hashtags: Some(lim(5, false)),
        max_duration_s: lim(180, false),
        fps: (24, 60),
        cover_note: "Pick a frame with the slider, or upload an image.",
        ai_label: META_LABEL,
        sources: &[
            "https://about.instagram.com/features/reels/",
            "https://www.meta.com/en-gb/help/artificial-intelligence/1783222608822690/",
        ],
    },
    Network {
        id: "youtube_shorts",
        name: "YouTube Shorts",
        upload_url: "https://studio.youtube.com/",
        upload_url_verified: true,
        upload_steps: &[
            "Open YouTube Studio and sign in.",
            "Create > Upload videos, then select the file.",
            "Paste the title and the description.",
            "Answer the altered or synthetic content question, then publish.",
        ],
        caption: lim(5000, false),
        title: Some(lim(100, false)),
        hashtags: Some(lim(60, true)),
        max_duration_s: lim(180, true),
        fps: (24, 60),
        cover_note: "Pick a frame in the thumbnail step.",
        ai_label: "Disclose realistic altered or synthetic content; unrealistic content is exempt. More than 60 hashtags makes YouTube ignore all of them; up to 3 show above the title.",
        sources: &[
            "https://support.google.com/youtube/answer/15424877",
            "https://support.google.com/youtube/answer/6390658",
            "https://support.google.com/youtube/answer/14328491",
        ],
    },
    Network {
        id: "facebook_reels",
        name: "Facebook Reels",
        upload_url: "https://www.facebook.com/reels/create",
        upload_url_verified: false,
        upload_steps: &[
            "Open the Reels creator and sign in.",
            "Select the video file.",
            "Set the cover and paste the caption.",
            "Review the AI label, then publish.",
        ],
        caption: lim(2200, false),
        title: None,
        hashtags: None,
        max_duration_s: lim(90, true),
        fps: (24, 60),
        cover_note: "Pick a frame or upload a cover image.",
        ai_label: META_LABEL,
        sources: &[
            "https://developers.facebook.com/docs/video-api/guides/reels-publishing",
            "https://www.meta.com/en-gb/help/artificial-intelligence/1783222608822690/",
        ],
    },
];

/// The network with this id.
pub fn find(id: &str) -> Option<&'static Network> {
    NETWORKS.iter().find(|n| n.id == id)
}

/// Every id, in table order.
pub fn ids() -> Vec<&'static str> {
    NETWORKS.iter().map(|n| n.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_safe_zones() {
        let zones: Vec<&str> = zf_scene::safe_zones::SAFE_ZONES
            .iter()
            .map(|z| z.id)
            .collect();
        assert_eq!(ids(), zones);
        assert!(find("tiktok").is_some() && find("nope").is_none());
    }
}
