//! Deterministic reach strategy per network (PLAN §3 step 9) and the labelling section (§5).
//! No numbers are invented: timing advice points at the user's own analytics.

use crate::hook::HookSignals;
use crate::networks::{CHECKED, Network};

/// Everything the strategy text depends on.
pub struct StrategyInput<'a> {
    pub network: &'a Network,
    /// Answer to the `ending` question (`loop`, `reveal`, `title_card`, `fade_out`).
    pub ending: Option<&'a str>,
    /// Answer to the `call_to_action` question (`share`, `follow`, `comment`, `visit`, `none`).
    pub call_to_action: Option<&'a str>,
    pub duration_s: f64,
    pub cover_s: f64,
    pub signals: &'a HookSignals,
}

/// The `strategy.md` of one network.
pub fn render(i: &StrategyInput<'_>) -> String {
    let n = i.network;
    let zone = zf_scene::safe_zones::SAFE_ZONES
        .iter()
        .find(|z| z.id == n.id)
        .map_or(n.name, |z| z.name);
    let mut s = String::new();
    s.push_str(&format!("# {} reach strategy\n\n", n.name));
    s.push_str(&format!(
        "Clip length {:.1} s. Rules checked {CHECKED}.\n\n",
        i.duration_s
    ));

    s.push_str("## Retention and completion\n\n");
    s.push_str(&format!(
        "{} favours videos people watch to the end. The first second decides it: the measured hook score is {:.1}/10. A short clip is easier to finish than a long one, so keep every second earning its place.\n\n",
        n.name, i.signals.measured_score
    ));

    s.push_str("## Rewatch and loop\n\n");
    match i.ending {
        Some("loop") => s.push_str("The ending is a seamless loop: the last frame flows into the first, so many viewers rewatch without noticing. Do not add an end card or outro that breaks it.\n\n"),
        Some("reveal") => s.push_str("The ending is a reveal. Rewatches come from people who want to see the setup again; a caption that hints at the payoff without spoiling it invites them.\n\n"),
        Some("title_card") => s.push_str("The ending is a title card. It reads as a clear stop, so rewatches are less likely; make the card worth a second look.\n\n"),
        Some("fade_out") => s.push_str("The ending is a fade out. It finishes calmly, so rewatches depend on the mood; do not count on them.\n\n"),
        _ => s.push_str("Rewatches count as extra watch time. If the ending can flow back into the opening, say so in the caption (\"watch it twice\").\n\n"),
    }

    s.push_str("## Shares and saves\n\n");
    match i.call_to_action {
        Some("share") => s.push_str("The call to action is to share it. Name who to send it to (\"send it to someone who...\"), because sends to friends widen reach the most.\n\n"),
        Some("follow") => s.push_str("The call to action is to follow. Say what following brings (\"more like this every week\"), and keep it to one short line.\n\n"),
        Some("comment") => s.push_str("The call to action is to comment. End the caption with one concrete question that can be answered in a few words, and reply to the first comments yourself.\n\n"),
        Some("visit") => s.push_str("The call to action is to visit a link. Captions do not make links clickable: put the link in your profile and say \"link in bio\".\n\n"),
        Some("none") => s.push_str("There is no call to action; the clip speaks for itself. A single line that invites a save or a share still costs nothing.\n\n"),
        _ => s.push_str("Pick one action for the viewer: share, save, follow or comment. One clear ask works better than several.\n\n"),
    }

    s.push_str("## Posting window\n\n");
    s.push_str(&format!(
        "zapframe does not know when your audience is online. Use your own {} analytics (audience activity) to pick a day and hour, post at the same time for a few weeks, then compare.\n\n",
        n.name
    ));

    s.push_str("## Cover frame\n\n");
    s.push_str(&format!(
        "The pack's `cover.png` is the frame at {:.2} s. {} Pick a frame where the main subject is clear and any text sits inside the {zone} safe zone.\n\n",
        i.cover_s, n.cover_note
    ));

    s.push_str("## Captions and on-screen text\n\n");
    s.push_str(&format!(
        "Open the caption with the same idea as the on-screen hook; most people read the first line only. Keep on-screen text inside the {zone} safe zone so the app's buttons and caption do not cover it. Measured hook score: {:.1}/10. Many viewers watch without sound, so the text must carry the message. Limits are in `package.json` and the caption files already respect them.\n\n",
        i.signals.measured_score
    ));
    if let Some(t) = &i.signals.text
        && t.covered_by.iter().any(|id| id == n.id)
    {
        s.push_str(&format!(
            "**Fix before posting:** the {} text \"{}\" (from {:.2} s) sits where {}'s interface covers it. Move it into the {zone} safe zone (`zapframe docs overlays`) and render again.\n\n",
            t.kind, t.text, t.start_s, n.name
        ));
    }

    s.push_str("## Trending audio\n\n");
    s.push_str(&format!(
        "The video carries its own original audio. Adding a trending sound in the {} app replaces it or mixes it with yours, which changes the piece you approved. Licensed music also differs per account type (personal, creator, business), so check what your account may use before adding any.\n\n",
        n.name
    ));

    s.push_str("## Disclosure (AI label)\n\n");
    s.push_str(&format!(
        "{} rule, as of {CHECKED}: {}\n\nUnder these rules, stylized pixel art and a real recorded voice are not realistic synthetic media. Whether to label stays your call; check the network's current rule before posting.\n\n",
        n.name, n.ai_label
    ));
    s.push_str("Sources:\n");
    for src in n.sources {
        s.push_str(&format!("- {src}\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::HookText;

    fn render_for(id: &str, covered_by: &[&str]) -> String {
        let signals = HookSignals {
            text: Some(HookText {
                id: "message".into(),
                text: "Take a break.".into(),
                kind: "text".into(),
                start_s: 0.5,
                size_px: 48,
                covered_by: covered_by.iter().map(|s| s.to_string()).collect(),
            }),
            ..HookSignals::default()
        };
        render(&StrategyInput {
            network: crate::networks::find(id).unwrap(),
            ending: None,
            call_to_action: None,
            duration_s: 10.0,
            cover_s: 1.0,
            signals: &signals,
        })
    }

    #[test]
    fn says_to_move_hook_text_the_network_covers() {
        let md = render_for("tiktok", &["tiktok", "youtube_shorts"]);
        assert!(md.contains("**Fix before posting:**"), "{md}");
        assert!(md.contains("\"Take a break.\""));
        let md = render_for("instagram_reels", &["tiktok"]);
        assert!(!md.contains("Fix before posting"), "{md}");
    }
}
