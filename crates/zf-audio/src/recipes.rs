//! earshot recipes zapframe ships for sounds earshot 1.0.0's catalogue lacks (it mapped a child's
//! laugh to an adult's, a sip to pouring, paper to the wrong thing and a family's murmur to a busy
//! restaurant). A recipe layers recorded parts of the catalogue (`earshot recipe --example`), and
//! `earshot make --recipe` renders it without the listening models. A cue or ambience whose `want`
//! matches a recipe's words (see [`for_want`]) is made from that recipe; everything else goes to
//! earshot's own words as before.

/// One shipped recipe.
#[derive(Debug, PartialEq, Eq)]
pub struct Recipe {
    /// File stem and earshot's `name` (the design id becomes `recipe/<name>`).
    pub name: &'static str,
    /// The recipe JSON.
    pub json: &'static str,
    /// The words that select it, for docs and reports.
    pub words: &'static str,
}

pub const RECIPES: [Recipe; 4] = [
    Recipe {
        name: "child_laughter",
        json: include_str!("../recipes/child_laughter.json"),
        words: "a child word (child, kid, toddler, baby, girl, boy, little) and a laugh word (laugh, giggle, chuckle)",
    },
    Recipe {
        name: "sip",
        json: include_str!("../recipes/sip.json"),
        words: "sip, sips, sipping, sipped, slurp, slurps, slurping",
    },
    Recipe {
        name: "paper_rustle",
        json: include_str!("../recipes/paper_rustle.json"),
        words: "paper, papers, newspaper, documents, envelope (unless it is torn, ripped, crumpled, a ball or a card: earshot has those)",
    },
    Recipe {
        name: "family_murmur",
        json: include_str!("../recipes/family_murmur.json"),
        words: "murmur, chatter, conversation, voices, or talking with people, family, friends, guests or a group (unless it is a restaurant, cafe, bar, cheering or booing: earshot has those)",
    },
];

/// The lower-case words of `want` (letters only).
fn words(want: &str) -> Vec<String> {
    want.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The shipped recipe for `want`, if its words select one (first match in [`RECIPES`] order):
///
/// - `child_laughter`: a child word and a laugh word;
/// - `sip`: a sip or slurp word;
/// - `paper_rustle`: a paper word, and none of tear/rip/crumple/ball/card;
/// - `family_murmur`: murmur, chatter, conversation or voices, or talking with a people word, and
///   none of restaurant/cafe/bar/pub/cheer/boo/applause.
pub fn for_want(want: &str) -> Option<&'static Recipe> {
    let w = words(want);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    let starts = |list: &[&str]| w.iter().any(|x| list.iter().any(|p| x.starts_with(p)));
    let child = has(&[
        "child", "children", "kid", "kids", "toddler", "toddlers", "baby", "babies", "girl",
        "girls", "boy", "boys", "little", "infant",
    ]);
    let laugh = starts(&["laugh", "giggl", "chuckl"]);
    let name = if child && laugh {
        "child_laughter"
    } else if has(&[
        "sip", "sips", "sipping", "sipped", "slurp", "slurps", "slurping", "slurped",
    ]) {
        "sip"
    } else if has(&["paper", "papers", "newspaper", "documents", "envelope"])
        && !starts(&["tear", "torn", "rip", "crumpl", "ball", "card"])
    {
        "paper_rustle"
    } else if (starts(&["murmur", "chatter", "conversation"])
        || has(&["voices"])
        || (has(&["talking", "talk", "chatting"])
            && has(&[
                "people",
                "family",
                "friends",
                "guests",
                "group",
                "relatives",
                "adults",
            ])))
        && !starts(&[
            "restaurant",
            "cafe",
            "bar",
            "pub",
            "cheer",
            "boo",
            "applause",
            "stadium",
        ])
    {
        "family_murmur"
    } else {
        return None;
    };
    RECIPES.iter().find(|r| r.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(want: &str) -> Option<&'static str> {
        for_want(want).map(|r| r.name)
    }

    #[test]
    fn wants_that_earshot_lacks_pick_a_recipe() {
        for (want, name) in [
            ("a child laughing", "child_laughter"),
            ("kids giggling", "child_laughter"),
            ("a little girl's laugh", "child_laughter"),
            ("someone sipping hot tea", "sip"),
            ("a sip of coffee", "sip"),
            ("slurping soup", "sip"),
            ("paper rustling", "paper_rustle"),
            ("handling papers on a desk", "paper_rustle"),
            ("opening an envelope", "paper_rustle"),
            ("a family murmuring at dinner", "family_murmur"),
            ("murmur of a small crowd", "family_murmur"),
            ("friends talking quietly in a living room", "family_murmur"),
            ("soft voices in the next room", "family_murmur"),
        ] {
            assert_eq!(picked(want), Some(name), "{want}");
        }
    }

    #[test]
    fn wants_earshot_has_or_unrelated_words_pick_none() {
        for want in [
            "a person laughing",
            "a crowd laughing",
            "gossip in the hallway",
            "a sheet of paper torn in two",
            "crumpling paper into a ball",
            "a playing card dealt",
            "a busy restaurant with murmuring voices",
            "a crowd cheering",
            "a parrot talking",
            "a heavy wooden door thud",
            "",
        ] {
            assert_eq!(picked(want), None, "{want}");
        }
    }

    #[test]
    fn every_recipe_is_valid_json_named_after_its_file() {
        for r in &RECIPES {
            let v: serde_json::Value = serde_json::from_str(r.json).expect(r.name);
            assert_eq!(v["name"], r.name);
            assert!(v["layers"].as_array().is_some_and(|l| !l.is_empty()));
            assert!(v["says"].as_str().is_some_and(|s| !s.is_empty()));
        }
    }

    /// earshot itself accepts every recipe (`earshot recipe --check`), when it is installed.
    #[test]
    fn earshot_accepts_every_recipe() {
        let Some(bin) = zf_doctor::find_earshot() else {
            eprintln!("skipping: no earshot");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        for r in &RECIPES {
            let p = dir.path().join(format!("{}.json", r.name));
            std::fs::write(&p, r.json).unwrap();
            let o = std::process::Command::new(&bin)
                .args(["recipe", "--check"])
                .arg(&p)
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "{}: {}",
                r.name,
                String::from_utf8_lossy(&o.stderr)
            );
        }
    }
}
