//! Brand kits: a saved look (caption style, font and colours, logo, sound,
//! grade, audio, pacing) applied to any edit, so every video of a channel
//! looks the same without repeating the settings in each EDL.
//!
//! A kit fills in what the edit leaves at its default: an EDL that sets a
//! value itself keeps it. Lists (`word_colors`, `emoji_words`) are merged,
//! with the edit's entry winning for the same word.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::edl::{
    AspectPreset, AudioMix, CaptionSpec, ColorGrade, Exposure, Logo, OutputLayout, SemanticEdl,
    SoundSpec, TightenSpec, WordColor,
};
use crate::emoji::EmojiWord;
use crate::error::{CoreError, Result, ValidationIssue};

/// Output settings of a kit; each one applies only where the edit keeps the
/// default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrandOutput {
    /// Shape.
    #[serde(default)]
    pub aspect: Option<AspectPreset>,
    /// Output height (px).
    #[serde(default)]
    #[schemars(range(min = 144, max = 4320))]
    pub height: Option<u32>,
    /// Layout.
    #[serde(default)]
    pub layout: Option<OutputLayout>,
    /// Colour finish.
    #[serde(default)]
    pub grade: Option<ColorGrade>,
    /// Audio finish.
    #[serde(default)]
    pub audio_mix: Option<AudioMix>,
    /// Opening scale-in.
    #[serde(default)]
    pub opening_pop: Option<bool>,
    /// Brightness correction.
    #[serde(default)]
    pub exposure: Option<Exposure>,
    /// Progress bar.
    #[serde(default)]
    pub progress_bar: Option<bool>,
}

/// A saved look. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrandKit {
    /// What the kit is for (shown when listing kits).
    #[serde(default)]
    pub description: Option<String>,
    /// Caption look: style, position, emoji, font, highlight colour. Turns
    /// captions on for edits that do not ask for them.
    #[serde(default)]
    pub captions: Option<CaptionSpec>,
    /// Brand words in fixed colours (product and channel names).
    #[serde(default)]
    pub word_colors: Vec<WordColor>,
    /// Brand words with a fixed emoji.
    #[serde(default)]
    pub emoji_words: Vec<EmojiWord>,
    /// Logo or watermark.
    #[serde(default)]
    pub logo: Option<Logo>,
    /// Sound design (cut whooshes, pops, music bed).
    #[serde(default)]
    pub sound: Option<SoundSpec>,
    /// Dead-air removal.
    #[serde(default)]
    pub tighten: Option<TightenSpec>,
    /// Hook banner length (ms).
    #[serde(default)]
    #[schemars(range(min = 1000, max = 60000))]
    pub headline_duration_ms: Option<u32>,
    /// Output settings.
    #[serde(default)]
    pub output: BrandOutput,
}

impl BrandKit {
    /// Parses and checks a kit: unknown fields are rejected, and the kit
    /// applied to a one-clip edit must validate.
    pub fn from_json(text: &str) -> Result<Self> {
        let kit: Self = serde_json::from_str(text).map_err(|e| {
            CoreError::Validation(vec![ValidationIssue::new("", format!("brand kit: {e}"))])
        })?;
        let mut probe: SemanticEdl = serde_json::from_value(serde_json::json!({
            "clips": [{ "start_ms": 0, "end_ms": 1000, "hook_score": 0.5, "editorial_note": "" }],
            "headline": "x",
        }))
        .map_err(|e| CoreError::Validation(vec![ValidationIssue::new("", e.to_string())]))?;
        kit.apply(&mut probe);
        let index = crate::testkit::synthetic_index(2_000, 1);
        probe.validate(&index).map_err(|e| match e {
            CoreError::Validation(v) => CoreError::Validation(
                v.into_iter()
                    .map(|mut i| {
                        i.message = format!("brand kit: {}", i.message);
                        i
                    })
                    .collect(),
            ),
            other => other,
        })?;
        Ok(kit)
    }

    /// Fills in what `edl` leaves at its default.
    pub fn apply(&self, edl: &mut SemanticEdl) {
        if let Some(k) = &self.captions {
            match &mut edl.captions {
                None => edl.captions = Some(k.clone()),
                Some(c) => {
                    let d = CaptionSpec::default();
                    if c.style == d.style {
                        c.style = k.style;
                    }
                    if c.position == d.position {
                        c.position = k.position;
                    }
                    if c.grouping == d.grouping {
                        c.grouping = k.grouping;
                    }
                    c.emoji |= k.emoji;
                    if c.emoji_motion == d.emoji_motion {
                        c.emoji_motion = k.emoji_motion;
                    }
                    if c.font.is_none() {
                        c.font.clone_from(&k.font);
                    }
                    if c.highlight_color.is_none() {
                        c.highlight_color = k.highlight_color;
                    }
                }
            }
        }
        let norm = |w: &str| w.trim().to_lowercase();
        for w in &self.word_colors {
            if !edl
                .word_colors
                .iter()
                .any(|e| norm(&e.word) == norm(&w.word))
            {
                edl.word_colors.push(w.clone());
            }
        }
        for w in &self.emoji_words {
            if !edl
                .emoji_words
                .iter()
                .any(|e| norm(&e.word) == norm(&w.word))
            {
                edl.emoji_words.push(w.clone());
            }
        }
        if edl.logo.is_none() {
            edl.logo.clone_from(&self.logo);
        }
        if edl.sound.is_none() {
            edl.sound.clone_from(&self.sound);
        }
        if edl.tighten.is_none() {
            edl.tighten = self.tighten;
        }
        if edl.headline_duration_ms.is_none() && edl.headline.is_some() {
            edl.headline_duration_ms = self.headline_duration_ms;
        }
        let d = crate::edl::OutputSpec::default();
        let (o, k) = (&mut edl.output, &self.output);
        macro_rules! fill {
            ($f:ident) => {
                if let Some(v) = k.$f {
                    if o.$f == d.$f {
                        o.$f = v;
                    }
                }
            };
        }
        fill!(aspect);
        fill!(height);
        fill!(layout);
        fill!(grade);
        fill!(audio_mix);
        fill!(opening_pop);
        fill!(exposure);
        fill!(progress_bar);
    }
}

impl BrandKit {
    /// Like [`apply`](Self::apply), but the kit's settings replace the
    /// edit's: for generated edits (`make_shorts`), where the house style is
    /// a default and the brand should win.
    pub fn apply_over(&self, edl: &mut SemanticEdl) {
        if let (Some(k), Some(c)) = (&self.captions, &mut edl.captions) {
            c.style = k.style;
            c.position = k.position;
            c.grouping = k.grouping;
            c.emoji |= k.emoji;
            c.emoji_motion = k.emoji_motion;
            if k.font.is_some() {
                c.font.clone_from(&k.font);
            }
            if k.highlight_color.is_some() {
                c.highlight_color = k.highlight_color;
            }
        }
        if self.logo.is_some() {
            edl.logo.clone_from(&self.logo);
        }
        if self.sound.is_some() {
            edl.sound.clone_from(&self.sound);
        }
        if self.tighten.is_some() {
            edl.tighten = self.tighten;
        }
        if self.headline_duration_ms.is_some() && edl.headline.is_some() {
            edl.headline_duration_ms = self.headline_duration_ms;
        }
        let (o, k) = (&mut edl.output, &self.output);
        macro_rules! set {
            ($f:ident) => {
                if let Some(v) = k.$f {
                    o.$f = v;
                }
            };
        }
        set!(grade);
        set!(audio_mix);
        set!(opening_pop);
        set!(exposure);
        set!(progress_bar);
        // Shape and layout come from the footage and the request.
        self.apply(edl);
    }
}

/// A kit name: 1-40 letters, digits, `-` or `_`.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edl::{AccentColor, CaptionStyle};

    const KIT: &str = r#"{
        "description": "Acme Shorts",
        "captions": { "style": "WordBounce", "emoji": true, "emoji_motion": "Bounce", "font": "Montserrat ExtraBold", "highlight_color": "Orange" },
        "word_colors": [{ "word": "Acme", "color": "Blue" }],
        "logo": { "path": "acme.png", "placement": "TopRight" },
        "sound": { "cut_sfx": "Click" },
        "tighten": { "max_silence_ms": 250 },
        "output": { "grade": "MobilePop", "audio_mix": "VoiceClean", "progress_bar": true }
    }"#;

    fn edl(extra: serde_json::Value) -> SemanticEdl {
        let mut v = serde_json::json!({ "clips": [{ "start_ms": 0, "end_ms": 5000, "hook_score": 0.5, "editorial_note": "" }] });
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn kit_fills_defaults_and_the_edit_wins() {
        let kit = BrandKit::from_json(KIT).unwrap();
        let mut e = edl(serde_json::json!({
            "captions": { "style": "Minimal" },
            "word_colors": [{ "word": "acme", "color": "Red" }],
            "output": { "grade": "None", "progress_bar": false, "aspect": "Square1x1" }
        }));
        kit.apply(&mut e);
        let c = e.captions.as_ref().unwrap();
        // Set by the edit: kept.
        assert_eq!(c.style, CaptionStyle::Minimal);
        assert_eq!(e.output.aspect, AspectPreset::Square1x1);
        assert_eq!(e.word_colors.len(), 1);
        assert_eq!(e.word_colors[0].color, AccentColor::Red);
        // Left at the default: the kit's.
        assert!(c.emoji);
        assert_eq!(c.emoji_motion, crate::edl::EmojiMotion::Bounce);
        assert_eq!(c.font.as_deref(), Some("Montserrat ExtraBold"));
        assert_eq!(c.highlight_color, Some(AccentColor::Orange));
        assert_eq!(e.output.grade, ColorGrade::MobilePop);
        assert_eq!(e.output.audio_mix, AudioMix::VoiceClean);
        assert!(e.output.progress_bar);
        assert_eq!(e.logo.as_ref().unwrap().path, "acme.png");
        assert_eq!(e.tighten.unwrap().max_silence_ms, 250);
    }

    #[test]
    fn kit_turns_captions_on() {
        let kit = BrandKit::from_json(KIT).unwrap();
        let mut e = edl(serde_json::json!({}));
        kit.apply(&mut e);
        assert_eq!(e.captions.unwrap().style, CaptionStyle::WordBounce);
    }

    #[test]
    fn bad_kits_are_refused() {
        assert!(BrandKit::from_json(r#"{"clips": []}"#).is_err());
        assert!(BrandKit::from_json(r#"{"captions": {"style": "Huge"}}"#).is_err());
        let e = BrandKit::from_json(r#"{"captions": {"font": "a,b"}}"#)
            .unwrap_err()
            .to_string();
        assert!(e.contains("brand kit"), "{e}");
        assert!(BrandKit::from_json(r#"{"emoji_words": [{"word": "x", "emoji": "🦄"}]}"#).is_err());
        assert!(BrandKit::from_json("{}").is_ok());
        assert!(valid_name("acme-shorts_2"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
    }
}
