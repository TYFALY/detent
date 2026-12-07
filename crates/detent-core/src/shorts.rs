//! Batch short-form planning: turns chosen moments into finished Semantic
//! EDLs with one house style, so "make me five shorts" is one call.
//!
//! The model still decides what each short is (its range, headline and
//! thumbnail words); this module fills in the craft defaults that every
//! short of a batch should share, and picks the framing from the footage:
//!
//! * two or more people talking in one shot → `Crop` + `SpeakerFollow`;
//! * one person in frame → `Crop` + `SpringPunchIn`;
//! * a small facecam over a screen or game → `FitBlur`, no camera move;
//! * no faces at all (screen recording, b-roll) → `FitBlur`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::edl::{
    AspectPreset, AudioMix, CaptionStyle, InsertPlacement, MotionPreset, OutputLayout, SemanticEdl,
};
use crate::error::{CoreError, Result, ValidationIssue};
use crate::index::{FramingHint, MediaIndex, SubjectSource};

/// One short to make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShortRequest {
    /// Source start (ms); the solver snaps it into the nearest breath.
    pub start_ms: u64,
    /// Source end (ms).
    pub end_ms: u64,
    /// 3-6 word hook banner for the first 3 seconds.
    #[serde(default)]
    pub headline: Option<String>,
    /// Words to colour in the captions and headline.
    #[serde(default)]
    pub highlight_words: Vec<String>,
    /// 2-5 words for the cover thumbnail (omit for a clean frame).
    #[serde(default)]
    pub thumbnail_text: Option<String>,
    /// How strong the opening line is (0-1, default 0.7).
    #[serde(default)]
    pub hook_score: Option<f32>,
    /// Why this moment (kept in the EDL for the record).
    #[serde(default)]
    pub note: Option<String>,
    /// B-roll to cut to while the voice keeps playing.
    #[serde(default)]
    pub broll: Vec<ShortBroll>,
}

/// A B-roll moment inside a short: a file you have (`path`) or stock
/// footage to search for (`query`, downloaded from Pexels or Pixabay; needs
/// `PEXELS_API_KEY` or `PIXABAY_API_KEY`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShortBroll {
    /// Image or video file to show.
    #[serde(default)]
    #[schemars(length(min = 1))]
    pub path: Option<String>,
    /// Or: what the stock footage should show, e.g. "city traffic at night".
    #[serde(default)]
    #[schemars(length(min = 2, max = 100))]
    pub query: Option<String>,
    /// Source time (ms) it appears at, inside the short's range: on the
    /// word it illustrates.
    pub at_ms: u64,
    /// Time on screen (ms, default 2500).
    #[serde(default)]
    #[schemars(range(min = 800, max = 8000))]
    pub duration_ms: Option<u32>,
    /// Where (default `Fullscreen`: a cutaway; `Upper`, `Center` or `Lower`
    /// show it as a card over the speaker).
    #[serde(default)]
    pub placement: Option<InsertPlacement>,
}

/// The look shared by every short of a batch. Every field is optional.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShortStyle {
    /// Caption style (default `WordPunch`).
    #[serde(default = "default_captions")]
    pub captions: CaptionStyle,
    /// Camera move; default chosen from the footage (see the module docs).
    #[serde(default)]
    pub camera: Option<MotionPreset>,
    /// Layout; default chosen from the footage.
    #[serde(default)]
    pub layout: Option<OutputLayout>,
    /// Output shape (default `Vertical9x16`).
    #[serde(default)]
    pub aspect: AspectPreset,
    /// Cut pauses longer than this (ms, default 200).
    #[serde(default = "default_silence")]
    pub max_silence_ms: u32,
    /// Cut um/uh/er (default true).
    #[serde(default = "default_true")]
    pub remove_fillers: bool,
    /// Audio finish (default `VoiceForward`; `VoiceClean` for steady
    /// noise, `VoiceStudio` for noisy or echoey rooms).
    #[serde(default = "default_mix")]
    pub audio_mix: AudioMix,
    /// Emoji stickers on key words, with a pop (default false).
    #[serde(default)]
    pub emoji: bool,
    /// Progress bar along the bottom (default false).
    #[serde(default)]
    pub progress_bar: bool,
    /// Make a 9:16 cover thumbnail for each short (default true).
    #[serde(default = "default_true")]
    pub thumbnails: bool,
}

fn default_captions() -> CaptionStyle {
    CaptionStyle::WordPunch
}
fn default_mix() -> AudioMix {
    AudioMix::VoiceForward
}
fn default_silence() -> u32 {
    200
}
fn default_true() -> bool {
    true
}

impl Default for ShortStyle {
    fn default() -> Self {
        Self {
            captions: default_captions(),
            camera: None,
            layout: None,
            aspect: AspectPreset::default(),
            max_silence_ms: default_silence(),
            remove_fillers: true,
            audio_mix: default_mix(),
            emoji: false,
            progress_bar: false,
            thumbnails: true,
        }
    }
}

/// The framing chosen for one short, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AutoFraming {
    /// Layout.
    pub layout: OutputLayout,
    /// Camera move.
    pub camera: MotionPreset,
    /// Plain reason.
    pub why: &'static str,
}

/// Picks layout and camera for `[start_ms, end_ms)` of `index`.
pub fn auto_framing(index: &MediaIndex, start_ms: u64, end_ms: u64) -> AutoFraming {
    if index.multi_person(start_ms, end_ms) {
        return AutoFraming {
            layout: OutputLayout::Crop,
            camera: MotionPreset::SpeakerFollow,
            why: "two or more people in shot: the crop cuts to whoever talks",
        };
    }
    let faces = index
        .visual
        .subjects
        .iter()
        .filter(|b| b.t_ms >= start_ms && b.t_ms < end_ms)
        .filter(|b| b.source != SubjectSource::Saliency)
        .count();
    if faces == 0 {
        return AutoFraming {
            layout: OutputLayout::FitBlur,
            camera: MotionPreset::None,
            why: "no face in this range (screen, gameplay or b-roll): full frame over a blurred fill",
        };
    }
    if index.framing_hint() == Some(FramingHint::PipFacecam) {
        return AutoFraming {
            layout: OutputLayout::FitBlur,
            camera: MotionPreset::None,
            why: "a small facecam over content: show the whole frame",
        };
    }
    AutoFraming {
        layout: OutputLayout::Crop,
        camera: MotionPreset::SpringPunchIn,
        why: "one person in frame: crop on the face with punch-ins on emphasis",
    }
}

/// Builds the EDL for one short. Captions are only added when the range has
/// transcript words.
pub fn short_edl(
    index: &MediaIndex,
    req: &ShortRequest,
    style: &ShortStyle,
) -> Result<(SemanticEdl, AutoFraming)> {
    let mut framing = auto_framing(index, req.start_ms, req.end_ms);
    if let Some(l) = style.layout {
        framing.layout = l;
    }
    if let Some(c) = style.camera {
        framing.camera = c;
    }
    let has_words = index
        .transcript
        .iter()
        .any(|w| w.start_ms < req.end_ms && w.end_ms > req.start_ms);
    let mut v = serde_json::json!({
        "clips": [{
            "start_ms": req.start_ms,
            "end_ms": req.end_ms,
            "hook_score": req.hook_score.unwrap_or(0.7).clamp(0.0, 1.0),
            "editorial_note": req.note.clone().unwrap_or_else(|| "make_shorts".into()),
        }],
        "tighten": {
            "max_silence_ms": style.max_silence_ms.clamp(150, 2000),
            "remove_fillers": style.remove_fillers,
        },
        "highlight_words": req.highlight_words,
        "output": {
            "aspect": style.aspect,
            "layout": framing.layout,
            "opening_pop": true,
            "grade": "MobilePop",
            "audio_mix": style.audio_mix,
            "progress_bar": style.progress_bar,
        },
    });
    if framing.camera != MotionPreset::None {
        v["motion_cues"] = serde_json::json!([{ "clip": 0, "preset": framing.camera }]);
    }
    if has_words {
        v["captions"] = serde_json::json!({ "style": style.captions, "emoji": style.emoji });
        if style.emoji {
            v["sound"] = serde_json::json!({ "emoji_sfx": "Pop" });
        }
    }
    if let Some(h) = req.headline.as_deref().filter(|h| !h.trim().is_empty()) {
        v["headline"] = serde_json::json!(h);
        v["headline_duration_ms"] = serde_json::json!(3000);
    }
    let mut issues = Vec::new();
    let mut inserts = Vec::new();
    for (k, b) in req.broll.iter().enumerate() {
        let at = format!("/broll/{k}");
        let path = match (&b.path, &b.query) {
            (Some(p), None) => p,
            (Some(_), Some(_)) => {
                issues.push(ValidationIssue::new(
                    at.as_str(),
                    "give `path` or `query`, not both".to_owned(),
                ));
                continue;
            }
            (None, Some(q)) => {
                issues.push(ValidationIssue::new(
                    at.as_str(),
                    format!("stock footage for {q:?} was not downloaded; pass `path`"),
                ));
                continue;
            }
            (None, None) => {
                issues.push(ValidationIssue::new(
                    at.as_str(),
                    "needs `path` (a file) or `query` (stock footage to find)".to_owned(),
                ));
                continue;
            }
        };
        if !(req.start_ms..req.end_ms).contains(&b.at_ms) {
            issues.push(ValidationIssue::new(
                format!("{at}/at_ms"),
                format!(
                    "{} ms is outside this short ({}-{} ms)",
                    b.at_ms, req.start_ms, req.end_ms
                ),
            ));
            continue;
        }
        let room = req.end_ms - b.at_ms;
        let duration = u64::from(b.duration_ms.unwrap_or(2_500).clamp(800, 8_000)).min(room);
        inserts.push(serde_json::json!({
            "path": path,
            "clip": 0,
            "offset_ms": b.at_ms - req.start_ms,
            "duration_ms": duration.max(400),
            "placement": b.placement.unwrap_or(InsertPlacement::Fullscreen),
        }));
    }
    if !issues.is_empty() {
        return Err(CoreError::Validation(issues));
    }
    if !inserts.is_empty() {
        v["inserts"] = serde_json::Value::Array(inserts);
    }
    let edl = SemanticEdl::from_json(&v.to_string())?;
    Ok((edl, framing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EdlSolver;
    use crate::testkit::synthetic_index;

    fn req(a: u64, b: u64) -> ShortRequest {
        ShortRequest {
            start_ms: a,
            end_ms: b,
            headline: Some("the trick nobody tells you".into()),
            highlight_words: vec!["trick".into()],
            thumbnail_text: None,
            hook_score: None,
            note: None,
            broll: Vec::new(),
        }
    }

    #[test]
    fn broll_becomes_cutaways_at_its_moment() {
        let idx = synthetic_index(60_000, 4);
        let mut r = req(5_000, 25_000);
        r.broll = vec![
            ShortBroll {
                path: Some("city.mp4".into()),
                query: None,
                at_ms: 9_000,
                duration_ms: None,
                placement: None,
            },
            ShortBroll {
                path: Some("chart.png".into()),
                query: None,
                at_ms: 24_000,
                duration_ms: Some(6_000),
                placement: Some(InsertPlacement::Upper),
            },
        ];
        let (edl, _) = short_edl(&idx, &r, &ShortStyle::default()).unwrap();
        let i = &edl.inserts;
        assert_eq!(i.len(), 2);
        assert_eq!(
            (i[0].clip, i[0].offset_ms, i[0].duration_ms),
            (0, 4_000, 2_500)
        );
        assert_eq!(i[0].placement, InsertPlacement::Fullscreen);
        // Cut short at the end of the short.
        assert_eq!((i[1].offset_ms, i[1].duration_ms), (19_000, 1_000));
        assert_eq!(i[1].placement, InsertPlacement::Upper);

        // Every mistake is reported, with its place.
        r.broll = vec![
            ShortBroll {
                path: None,
                query: Some("city".into()),
                at_ms: 9_000,
                duration_ms: None,
                placement: None,
            },
            ShortBroll {
                path: Some("a.png".into()),
                query: Some("x".into()),
                at_ms: 9_000,
                duration_ms: None,
                placement: None,
            },
            ShortBroll {
                path: None,
                query: None,
                at_ms: 9_000,
                duration_ms: None,
                placement: None,
            },
            ShortBroll {
                path: Some("a.png".into()),
                query: None,
                at_ms: 40_000,
                duration_ms: None,
                placement: None,
            },
        ];
        let Err(CoreError::Validation(issues)) = short_edl(&idx, &r, &ShortStyle::default()) else {
            panic!("expected validation issues");
        };
        let paths: Vec<&str> = issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            paths,
            ["/broll/0", "/broll/1", "/broll/2", "/broll/3/at_ms"],
            "{issues:?}"
        );
    }

    #[test]
    fn short_edls_solve_with_the_house_style() {
        let idx = synthetic_index(60_000, 4);
        let (edl, framing) = short_edl(&idx, &req(5_000, 25_000), &ShortStyle::default()).unwrap();
        // The synthetic index has two people taking turns.
        assert_eq!(framing.camera, MotionPreset::SpeakerFollow);
        assert_eq!(edl.output.layout, OutputLayout::Crop);
        assert_eq!(
            edl.captions.as_ref().unwrap().style,
            CaptionStyle::WordPunch
        );
        assert!(edl.tighten.unwrap().remove_fillers);
        assert_eq!(edl.headline_duration_ms, Some(3000));
        let r = EdlSolver::default().solve(&edl, &idx).unwrap();
        assert!(r.timeline.duration_us > 0);
    }

    #[test]
    fn framing_follows_the_footage_and_style_overrides_it() {
        let mut idx = synthetic_index(30_000, 5);
        idx.visual.speakers.clear();
        // Saliency-only subjects: no faces.
        let f = auto_framing(&idx, 0, 30_000);
        assert_eq!(
            (f.layout, f.camera),
            (OutputLayout::FitBlur, MotionPreset::None)
        );
        for b in &mut idx.visual.subjects {
            b.source = SubjectSource::Face;
            b.w = 0.25;
        }
        let f = auto_framing(&idx, 0, 30_000);
        assert_eq!(
            (f.layout, f.camera),
            (OutputLayout::Crop, MotionPreset::SpringPunchIn)
        );
        let style = ShortStyle {
            camera: Some(MotionPreset::SlowCreep),
            layout: Some(OutputLayout::FitBlurTall),
            ..ShortStyle::default()
        };
        let (edl, _) = short_edl(&idx, &req(1_000, 9_000), &style).unwrap();
        assert_eq!(edl.output.layout, OutputLayout::FitBlurTall);
        assert_eq!(edl.motion_for(0).0, MotionPreset::SlowCreep);
        // No transcript in range: no captions.
        idx.transcript.clear();
        let (edl, _) = short_edl(&idx, &req(1_000, 9_000), &style).unwrap();
        assert!(edl.captions.is_none());
    }

    #[test]
    fn style_and_requests_are_strict() {
        assert!(serde_json::from_str::<ShortStyle>(r#"{"zoom":2}"#).is_err());
        let s: ShortStyle = serde_json::from_str("{}").unwrap();
        assert_eq!(s, ShortStyle::default());
        assert!(
            serde_json::from_str::<ShortRequest>(r#"{"start_ms":0,"end_ms":1,"x":1}"#).is_err()
        );
    }
}
