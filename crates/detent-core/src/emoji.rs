//! Emoji stickers for captions: a keyword dictionary and the placement
//! rules. The pictures themselves (Twemoji, CC-BY 4.0) live in the renderer.
//!
//! Rules, tuned to read as emphasis rather than noise:
//! * at most one emoji per caption block, preferring a highlighted or
//!   colour-coded word;
//! * at least 1.5 s between two stickers, and the same emoji not again
//!   within 6 s;
//! * a sticker shows from its word until the block leaves (0.7-2.0 s).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::captions::CaptionBlock;

/// `(emoji, Twemoji file stem, keywords)`.
pub const TABLE: &[(&str, &str, &[&str])] = &[
    (
        "🔥",
        "1f525",
        &[
            "fire", "hot", "lit", "viral", "blazing", "burning", "flames",
        ],
    ),
    (
        "💰",
        "1f4b0",
        &[
            "money",
            "cash",
            "dollar",
            "dollars",
            "rich",
            "wealth",
            "paid",
            "salary",
            "profit",
            "revenue",
            "income",
            "millionaire",
        ],
    ),
    (
        "💸",
        "1f4b8",
        &[
            "spent",
            "spend",
            "expensive",
            "cost",
            "costs",
            "broke",
            "debt",
        ],
    ),
    (
        "📈",
        "1f4c8",
        &[
            "growth",
            "grow",
            "grew",
            "increase",
            "increased",
            "gains",
            "skyrocket",
            "doubled",
            "tripled",
            "boom",
        ],
    ),
    (
        "📉",
        "1f4c9",
        &[
            "drop", "dropped", "decline", "crash", "crashed", "loss", "losses", "plummet",
        ],
    ),
    (
        "🤯",
        "1f92f",
        &[
            "insane",
            "crazy",
            "mindblowing",
            "wild",
            "unbelievable",
            "mind-blowing",
        ],
    ),
    (
        "😂",
        "1f602",
        &[
            "funny",
            "hilarious",
            "laugh",
            "laughing",
            "lol",
            "joke",
            "jokes",
            "lmao",
        ],
    ),
    (
        "😱",
        "1f631",
        &[
            "shocked",
            "shocking",
            "scary",
            "terrifying",
            "omg",
            "horror",
        ],
    ),
    (
        "😢",
        "1f622",
        &["sad", "cry", "crying", "tears", "heartbroken"],
    ),
    ("😡", "1f621", &["angry", "furious", "mad", "rage", "hate"]),
    ("😎", "1f60e", &["cool", "smooth", "chill", "swag"]),
    (
        "😴",
        "1f634",
        &["sleep", "sleeping", "tired", "exhausted", "asleep"],
    ),
    ("🤫", "1f92b", &["secret", "secrets", "hidden"]),
    ("🤔", "1f914", &["curious"]),
    (
        "💡",
        "1f4a1",
        &[
            "idea", "ideas", "tip", "tips", "trick", "hack", "hacks", "solution",
        ],
    ),
    (
        "🧠",
        "1f9e0",
        &["brain", "smart", "genius", "intelligent", "psychology"],
    ),
    ("❤️", "2764", &["love", "loved", "heart", "lovely"]),
    ("💔", "1f494", &["breakup", "heartbreak", "divorce"]),
    (
        "🏆",
        "1f3c6",
        &["win", "winner", "won", "champion", "trophy", "victory"],
    ),
    ("🎯", "1f3af", &["goals", "target", "aim"]),
    (
        "⚡",
        "26a1",
        &[
            "fast", "faster", "quick", "quickly", "speed", "instant", "energy",
        ],
    ),
    ("⏰", "23f0", &["clock", "hours", "minutes", "deadline"]),
    (
        "🚀",
        "1f680",
        &["launch", "rocket", "startup", "scale", "explode", "takeoff"],
    ),
    (
        "💪",
        "1f4aa",
        &["strong", "strength", "gym", "workout", "muscle", "fitness"],
    ),
    ("🏋️", "1f3cb", &["lift", "lifting", "weights"]),
    (
        "🍔",
        "1f354",
        &[
            "food", "eat", "eating", "hungry", "burger", "lunch", "dinner",
        ],
    ),
    ("☕", "2615", &["coffee", "morning", "caffeine"]),
    ("🍕", "1f355", &["pizza"]),
    ("🎵", "1f3b5", &["music", "song", "songs", "beat", "melody"]),
    ("🎮", "1f3ae", &["game", "games", "gaming", "gamer"]),
    ("📱", "1f4f1", &["phone", "iphone", "app", "apps", "mobile"]),
    (
        "💻",
        "1f4bb",
        &[
            "computer",
            "laptop",
            "code",
            "coding",
            "software",
            "programming",
        ],
    ),
    ("🤖", "1f916", &["robot", "ai", "automation"]),
    (
        "📚",
        "1f4da",
        &["book", "books", "reading", "learn", "learning", "study"],
    ),
    (
        "🎓",
        "1f393",
        &["school", "college", "university", "degree", "graduate"],
    ),
    ("💼", "1f4bc", &["job", "business", "career", "office"]),
    ("🏠", "1f3e0", &["house", "rent", "apartment"]),
    ("🚗", "1f697", &["car", "drive", "driving", "cars"]),
    (
        "✈️",
        "2708",
        &["travel", "flight", "plane", "trip", "vacation"],
    ),
    (
        "🌍",
        "1f30d",
        &["world", "global", "earth", "planet", "country"],
    ),
    ("☀️", "2600", &["sun", "summer", "sunny"]),
    ("🥶", "1f976", &["cold", "winter", "freezing", "ice"]),
    ("💧", "1f4a7", &["water", "hydrate"]),
    ("🐶", "1f436", &["dog", "dogs", "puppy"]),
    ("🐱", "1f431", &["cat", "cats", "kitten"]),
    (
        "🎉",
        "1f389",
        &[
            "party",
            "celebrate",
            "celebration",
            "congrats",
            "congratulations",
            "birthday",
        ],
    ),
    (
        "🎁",
        "1f381",
        &["gift", "gifts", "present", "giveaway", "bonus"],
    ),
    (
        "⚠️",
        "26a0",
        &["warning", "careful", "danger", "dangerous", "risk", "risky"],
    ),
    (
        "❌",
        "274c",
        &["wrong", "mistake", "mistakes", "fail", "failed", "failure"],
    ),
    (
        "✅",
        "2705",
        &["correct", "done", "success", "successful", "approved"],
    ),
    ("🔑", "1f511", &["key", "keys", "unlock"]),
    (
        "🔒",
        "1f512",
        &["lock", "locked", "private", "security", "password"],
    ),
    ("👀", "1f440", &["watch", "watching", "eyes"]),
    ("👑", "1f451", &["king", "queen", "royal"]),
    (
        "💎",
        "1f48e",
        &["diamond", "diamonds", "premium", "luxury", "rare"],
    ),
    (
        "⭐",
        "2b50",
        &["star", "stars", "famous", "celebrity", "rating"],
    ),
    (
        "🎥",
        "1f3a5",
        &[
            "video", "videos", "camera", "film", "filming", "movie", "youtube",
        ],
    ),
    (
        "📸",
        "1f4f8",
        &["photo", "photos", "picture", "pictures", "selfie"],
    ),
    ("🗣️", "1f5e3", &["speech", "podcast"]),
    ("🙏", "1f64f", &["thanks", "thank", "grateful", "pray"]),
    ("👏", "1f44f", &["applause", "clap", "respect"]),
    (
        "🤝",
        "1f91d",
        &["deal", "partner", "partnership", "agree", "agreement"],
    ),
    ("💯", "1f4af", &["hundred", "percent", "perfect"]),
    (
        "🧪",
        "1f9ea",
        &["test", "testing", "tested", "experiment", "science"],
    ),
    (
        "🩺",
        "1fa7a",
        &["doctor", "health", "healthy", "medical", "hospital"],
    ),
    (
        "💊",
        "1f48a",
        &["pill", "pills", "medicine", "drug", "drugs"],
    ),
    ("⚽", "26bd", &["football", "soccer"]),
    ("🏀", "1f3c0", &["basketball", "nba"]),
    ("🎤", "1f3a4", &["sing", "singing", "singer", "mic"]),
    (
        "🛒",
        "1f6d2",
        &["shop", "shopping", "buy", "bought", "store"],
    ),
    ("📦", "1f4e6", &["package", "delivery", "shipping"]),
    ("💀", "1f480", &["dead", "died", "dying", "skull"]),
    ("👻", "1f47b", &["ghost", "ghosted"]),
    ("🌱", "1f331", &["plant", "plants", "garden", "nature"]),
    ("🔋", "1f50b", &["battery", "charge", "charging"]),
    ("🧩", "1f9e9", &["puzzle"]),
    ("🗺️", "1f5fa", &["map", "roadmap"]),
    ("🚫", "1f6ab", &["ban", "banned", "forbidden"]),
    ("🧊", "1f9ca", &["frozen"]),
    ("🍿", "1f37f", &["drama", "movies"]),
];

/// Shortest gap between two stickers (µs).
const MIN_GAP_US: i64 = 1_500_000;
/// The same emoji is not repeated within this window (µs).
const REPEAT_US: i64 = 6_000_000;
const MIN_SHOW_US: i64 = 700_000;
const MAX_SHOW_US: i64 = 2_000_000;

/// One emoji sticker on the output timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedEmoji {
    /// The emoji.
    pub emoji: String,
    /// Picture file stem (Twemoji code points, e.g. `1f525`).
    pub file: String,
    /// The caption word it illustrates.
    pub word: String,
    /// Output start (µs).
    pub start_us: i64,
    /// Output end (µs, exclusive).
    pub end_us: i64,
}

/// A word → emoji override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmojiWord {
    /// The word as spoken (case-insensitive, punctuation ignored).
    #[schemars(length(min = 1, max = 40))]
    pub word: String,
    /// One emoji from the built-in set (see `detent schema emoji`), or an
    /// empty string to never put an emoji on this word.
    pub emoji: String,
}

fn norm(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .to_lowercase()
}

/// The table entry for `emoji` (variation selectors ignored).
pub fn entry(emoji: &str) -> Option<(&'static str, &'static str)> {
    let strip = |s: &str| s.replace('\u{fe0f}', "");
    let e = strip(emoji.trim());
    TABLE
        .iter()
        .find(|(t, _, _)| strip(t) == e)
        .map(|&(t, f, _)| (t, f))
}

/// Every supported emoji.
pub fn all() -> impl Iterator<Item = &'static str> {
    TABLE.iter().map(|(e, _, _)| *e)
}

/// The emoji for a spoken word, trying simple English endings
/// (`dollars` → `dollar`, `laughing` → `laugh`, `crashed` → `crash`).
pub fn for_word(word: &str) -> Option<(&'static str, &'static str)> {
    let w = norm(word);
    let w = w.trim_end_matches("'s");
    if w.chars().count() < 3 {
        return None;
    }
    let mut cands = vec![w.to_owned()];
    for (suf, rep) in [
        ("ies", "y"),
        ("es", ""),
        ("s", ""),
        ("ing", ""),
        ("ing", "e"),
        ("ed", ""),
        ("ed", "e"),
        ("d", ""),
    ] {
        if let Some(stem) = w.strip_suffix(suf)
            && stem.len() >= 3
        {
            cands.push(format!("{stem}{rep}"));
        }
    }
    cands.iter().find_map(|c| {
        TABLE
            .iter()
            .find(|(_, _, kws)| kws.contains(&c.as_str()))
            .map(|&(e, f, _)| (e, f))
    })
}

/// Picks the stickers for `blocks`. `emphasis` words (highlights and
/// colour-coded words) win within a block; `overrides` replace or silence
/// the dictionary for their words.
pub fn pick(
    blocks: &[CaptionBlock],
    emphasis: &[String],
    overrides: &[EmojiWord],
) -> Vec<ResolvedEmoji> {
    let emph: Vec<String> = emphasis.iter().map(|w| norm(w)).collect();
    let lookup = |text: &str| -> Option<(&'static str, &'static str)> {
        let n = norm(text);
        if let Some(o) = overrides.iter().find(|o| norm(&o.word) == n) {
            return entry(&o.emoji);
        }
        for_word(text)
    };
    let mut out: Vec<ResolvedEmoji> = Vec::new();
    for b in blocks {
        let mut best: Option<(bool, usize, &'static str, &'static str)> = None;
        for (i, w) in b.words.iter().enumerate() {
            let Some((e, f)) = lookup(&w.text) else {
                continue;
            };
            let strong = emph.contains(&norm(&w.text));
            if best.is_none_or(|(s, ..)| strong && !s) {
                best = Some((strong, i, e, f));
            }
        }
        let Some((_, i, e, f)) = best else {
            continue;
        };
        let w = &b.words[i];
        let start = w.start_us;
        if out
            .last()
            .is_some_and(|p| start < p.end_us.max(p.start_us + MIN_GAP_US))
        {
            continue;
        }
        if out
            .iter()
            .rev()
            .take_while(|p| start - p.start_us < REPEAT_US)
            .any(|p| p.emoji == e)
        {
            continue;
        }
        let end = b.end_us.clamp(start + MIN_SHOW_US, start + MAX_SHOW_US);
        out.push(ResolvedEmoji {
            emoji: e.to_owned(),
            file: f.to_owned(),
            word: w.text.clone(),
            start_us: start,
            end_us: end,
        });
    }
    // Never overlap: a sticker leaves before the next arrives.
    for k in 1..out.len() {
        let next = out[k].start_us;
        if out[k - 1].end_us > next {
            out[k - 1].end_us = next;
        }
    }
    out.retain(|e| e.end_us > e.start_us);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captions::TimedWord;

    fn block(words: &[(&str, i64)], end: i64) -> CaptionBlock {
        CaptionBlock {
            start_us: words[0].1,
            end_us: end,
            words: words
                .iter()
                .map(|&(t, s)| TimedWord {
                    text: t.into(),
                    start_us: s,
                    end_us: s + 200_000,
                })
                .collect(),
            line_break: None,
        }
    }

    #[test]
    fn keywords_match_with_simple_endings() {
        assert_eq!(for_word("money").map(|e| e.0), Some("💰"));
        assert_eq!(for_word("Dollars,").map(|e| e.0), Some("💰"));
        assert_eq!(for_word("laughing").map(|e| e.0), Some("😂"));
        assert_eq!(for_word("crashed").map(|e| e.0), Some("📉"));
        assert_eq!(for_word("the"), None);
        assert_eq!(for_word("is"), None);
    }

    #[test]
    fn table_is_consistent() {
        let mut seen = std::collections::HashSet::new();
        for (e, f, kws) in TABLE {
            assert!(!kws.is_empty(), "{e}");
            assert!(f.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "{f}");
            for k in *kws {
                assert!(seen.insert(*k), "keyword {k} used twice");
                assert_eq!(norm(k), *k, "keyword {k} not normalised");
            }
        }
        assert_eq!(entry("❤").map(|e| e.0), Some("❤️"));
        assert!(entry("🦄").is_none());
    }

    #[test]
    fn one_per_block_spaced_and_not_repeated() {
        let blocks = vec![
            block(
                &[
                    ("I", 0),
                    ("made", 300_000),
                    ("money", 600_000),
                    ("fast", 900_000),
                ],
                1_200_000,
            ),
            // Too close to the first sticker.
            block(&[("so", 1_300_000), ("fast", 1_500_000)], 1_800_000),
            // Same emoji within 6 s: skipped.
            block(&[("more", 3_000_000), ("cash", 3_200_000)], 3_600_000),
            // Emphasis wins inside a block.
            block(&[("funny", 5_000_000), ("insane", 5_300_000)], 5_900_000),
        ];
        let got = pick(&blocks, &["insane".into()], &[]);
        let e: Vec<&str> = got.iter().map(|e| e.emoji.as_str()).collect();
        assert_eq!(e, ["💰", "🤯"]);
        assert_eq!(got[0].start_us, 600_000);
        // Shown at least 0.7 s even though the block ends sooner.
        assert_eq!(got[0].end_us, 1_300_000);
        assert!(got.windows(2).all(|w| w[0].end_us <= w[1].start_us));
    }

    #[test]
    fn overrides_replace_and_silence() {
        let blocks = vec![
            block(&[("bitcoin", 0), ("money", 300_000)], 1_000_000),
            block(&[("pure", 3_000_000), ("fire", 3_200_000)], 4_000_000),
        ];
        let o = vec![
            EmojiWord {
                word: "Bitcoin".into(),
                emoji: "🚀".into(),
            },
            EmojiWord {
                word: "fire".into(),
                emoji: String::new(),
            },
        ];
        let got = pick(&blocks, &[], &o);
        let e: Vec<&str> = got.iter().map(|e| e.emoji.as_str()).collect();
        assert_eq!(e, ["🚀"]);
    }
}
