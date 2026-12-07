//! Thumbnails: pick the frame a viewer would click on and plan the picture.
//!
//! The model writes a [`ThumbnailSpec`] (the words and the look, never pixel
//! coordinates). This module ranks candidate frames from the index telemetry
//! ([`rank_frames`]), lays out the crop and the text around the face
//! ([`plan_layout`]) and writes the text overlay as `.ass` ([`thumbnail_ass`]).
//! The renderer measures sharpness on the shortlisted frames and draws the
//! result with FFmpeg.
//!
//! What makes a thumbnail work on YouTube, Shorts and TikTok, and how each
//! rule is applied here:
//!
//! * **A big, readable face.** Faces from the face detector score by size
//!   (a close-up beats a wide shot) and confidence; the layout zooms toward
//!   the face so it fills about half the picture height.
//! * **An expressive moment.** Frames near the file's strongest vocal
//!   emphasis peaks (shouts, laughs, punchlines) score higher: that is where
//!   faces react.
//! * **No transition blur or lag.** Frames near shot changes or inside
//!   frozen stretches are penalised or skipped; the renderer then prefers the
//!   sharpest shortlisted frame (variance of the Laplacian).
//! * **Not too dark.** Dark seconds are penalised and the finish lifts
//!   contrast and saturation.
//! * **Three to five huge words.** Upper case, heavy font, thick stroke,
//!   placed on the side opposite the face, one or two words in an accent
//!   colour.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::edl::AccentColor;
use crate::index::{MediaIndex, SubjectSource};

/// Thumbnail shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub enum ThumbnailAspect {
    /// 1280x720, YouTube videos.
    #[default]
    Landscape16x9,
    /// 1080x1920, Shorts / TikTok / Reels covers.
    Vertical9x16,
    /// 1080x1080, feeds and podcast covers.
    Square1x1,
}

impl ThumbnailAspect {
    /// Output size in pixels.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Landscape16x9 => (1280, 720),
            Self::Vertical9x16 => (1080, 1920),
            Self::Square1x1 => (1080, 1080),
        }
    }
}

/// Where the text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub enum ThumbnailTextPosition {
    /// Opposite the face (landscape), or above it (vertical and square).
    #[default]
    Auto,
    /// Left half.
    Left,
    /// Right half.
    Right,
    /// Top band.
    Top,
    /// Bottom band.
    Bottom,
}

/// Text look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub enum ThumbnailTextStyle {
    /// White heavy letters with a thick black stroke and drop shadow.
    #[default]
    Stroke,
    /// Black letters on a solid accent-coloured box.
    Boxed,
}

/// What the model asks for. Every field is optional.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ThumbnailSpec {
    /// The words on the thumbnail: 2-5 short words work best ("I WAS WRONG",
    /// "$0 → $10K"). They are shown in upper case; `\n` forces a line break.
    /// Omit for a clean frame.
    #[serde(default)]
    pub text: Option<String>,
    /// Words of `text` drawn in the accent colour (case-insensitive).
    #[serde(default)]
    pub highlight_words: Vec<String>,
    /// Accent colour for `highlight_words` and the `Boxed` style (default `Yellow`).
    #[serde(default)]
    pub accent: Option<AccentColor>,
    /// Shape (default `Landscape16x9`).
    #[serde(default)]
    pub aspect: ThumbnailAspect,
    /// Use exactly this source time (ms) instead of choosing a frame.
    #[serde(default)]
    pub at_ms: Option<u64>,
    /// Only choose frames inside `[start_ms, end_ms)` (e.g. the clip a Short uses).
    #[serde(default)]
    pub within_ms: Option<(u64, u64)>,
    /// Text placement (default `Auto`).
    #[serde(default)]
    pub text_position: ThumbnailTextPosition,
    /// Text look (default `Stroke`).
    #[serde(default)]
    pub text_style: ThumbnailTextStyle,
    /// Zoom toward the face so it reads at phone size (default true).
    #[serde(default = "yes")]
    pub face_zoom: bool,
    /// How many alternatives to make from different moments, for A/B tests
    /// (1-4, default 1).
    #[serde(default)]
    #[schemars(range(min = 1, max = 4))]
    pub variants: Option<u32>,
}

fn yes() -> bool {
    true
}

impl Default for ThumbnailSpec {
    fn default() -> Self {
        Self {
            text: None,
            highlight_words: Vec::new(),
            accent: None,
            aspect: ThumbnailAspect::default(),
            at_ms: None,
            within_ms: None,
            text_position: ThumbnailTextPosition::default(),
            text_style: ThumbnailTextStyle::default(),
            face_zoom: true,
            variants: None,
        }
    }
}

impl ThumbnailSpec {
    /// Number of variants, clamped to 1-4.
    pub fn variant_count(&self) -> usize {
        self.variants.unwrap_or(1).clamp(1, 4) as usize
    }

    /// Accent colour (default yellow).
    pub fn accent(&self) -> AccentColor {
        self.accent.unwrap_or(AccentColor::Yellow)
    }
}

/// A face box in normalised source coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FaceBox {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl FaceBox {
    fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// A frame worth considering.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameCandidate {
    /// Source time (ms).
    pub t_ms: u64,
    /// Score in `[0, 1]` from the index telemetry alone.
    pub score: f64,
    /// The face in shot, when the face detector saw one.
    pub face: Option<FaceBox>,
    /// Why this frame ranks where it does.
    pub reasons: Vec<String>,
}

/// Faces narrower than this are too small to read on a thumbnail (crowds,
/// facecam insets); a medium talking-head shot in 16:9 is about 0.1 wide.
const MIN_FACE_W: f64 = 0.06;

/// The face detector's box nearest `t_ms` (within 300 ms), if any.
pub fn face_at(index: &MediaIndex, t_ms: u64) -> Option<FaceBox> {
    let s = &index.visual.subjects;
    let i = s.partition_point(|b| b.t_ms < t_ms);
    [i.checked_sub(1), Some(i)]
        .into_iter()
        .flatten()
        .filter_map(|k| s.get(k))
        .filter(|b| matches!(b.source, SubjectSource::Face | SubjectSource::Onnx))
        .filter(|b| b.t_ms.abs_diff(t_ms) <= 300)
        .min_by_key(|b| b.t_ms.abs_diff(t_ms))
        .map(|b| FaceBox {
            x: f64::from(b.x),
            y: f64::from(b.y),
            w: f64::from(b.w),
            h: f64::from(b.h),
        })
}

/// Ranks frames for a thumbnail: returns up to `n` candidates, best first,
/// at least `min_gap_ms` apart (so variants show different moments).
pub fn rank_frames(
    index: &MediaIndex,
    within_ms: Option<(u64, u64)>,
    n: usize,
) -> Vec<FrameCandidate> {
    let duration = index.source.duration_ms;
    let (lo, hi) = within_ms.map_or((0, duration), |(a, b)| (a.min(duration), b.min(duration)));
    if hi <= lo || n == 0 {
        return Vec::new();
    }
    // Skip the first and last moments of the range (fades, black frames).
    let margin = ((hi - lo) / 20).min(1_000);
    let (lo, hi) = (lo + margin, hi - margin);
    if hi <= lo {
        return Vec::new();
    }
    // Sample every 250 ms: fine enough to land on a peak, cheap for hours.
    let step = ((hi - lo) / 4_000).max(250);
    let peaks = &index.audio.peaks;
    let mut scores: Vec<f32> = peaks.iter().map(|p| p.score).collect();
    scores.sort_by(f32::total_cmp);
    let pct = |s: f32| -> f64 {
        if scores.is_empty() {
            return 0.0;
        }
        scores.partition_point(|&x| x <= s) as f64 / scores.len() as f64
    };
    let has_faces = index
        .visual
        .subjects
        .iter()
        .any(|b| matches!(b.source, SubjectSource::Face | SubjectSource::Onnx));

    let mut all = Vec::new();
    let mut t = lo;
    while t < hi {
        let mut reasons = Vec::new();
        // Frozen picture: never a thumbnail.
        if index
            .visual
            .freezes
            .iter()
            .any(|f| !f.still && f.start_ms <= t && t < f.end_ms)
        {
            t += step;
            continue;
        }
        // Face: size and confidence (a close-up reads at phone size).
        let face = face_at(index, t).filter(|f| f.w >= MIN_FACE_W);
        let face_score = face.map_or(0.0, |f| (f.h / 0.35).min(1.0));
        if let Some(f) = face {
            reasons.push(if f.h >= 0.3 {
                "close-up face".into()
            } else {
                "face in shot".into()
            });
        }
        // Expression: the strongest emphasis peak nearby (reactions).
        let energy = peaks
            .iter()
            .filter(|p| p.t_ms.abs_diff(t) <= 1_200)
            .map(|p| {
                let d = p.t_ms.abs_diff(t) as f64 / 500.0;
                pct(p.score) * (-d * d).exp()
            })
            .fold(0.0, f64::max);
        if energy > 0.7 {
            reasons.push("on a strong vocal emphasis (reaction)".into());
        }
        // Transition blur near shot changes.
        let near_cut = index.visual.shots.iter().any(|s| s.t_ms.abs_diff(t) < 400);
        // Exposure.
        let luma = index.visual.mean_luma(t, t + 1);
        let exposure = luma.map_or(1.0, |l| (f64::from(l) / 0.25).min(1.0));
        if luma.is_some_and(|l| l < 0.15) {
            reasons.push("dark".into());
        }
        let base = if has_faces {
            0.55 * face_score + 0.35 * energy + 0.10 * exposure
        } else {
            0.75 * energy + 0.25 * exposure
        };
        let mut score = base;
        if near_cut {
            score *= 0.4;
            reasons.push("next to a shot change (may be blurred)".into());
        }
        all.push(FrameCandidate {
            t_ms: t,
            score: score.clamp(0.0, 1.0),
            face,
            reasons,
        });
        t += step;
    }
    all.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.t_ms.cmp(&b.t_ms)));
    let min_gap = ((hi - lo) / (n as u64 * 3).max(1)).clamp(1_000, 10_000);
    let mut out: Vec<FrameCandidate> = Vec::new();
    for c in all {
        if out.len() >= n {
            break;
        }
        if out.iter().all(|o| o.t_ms.abs_diff(c.t_ms) >= min_gap) {
            out.push(c);
        }
    }
    out
}

/// Where the picture and the words go.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ThumbnailLayout {
    /// Crop window in source pixels (`x, y, w, h`), at the output aspect.
    pub crop: (f64, f64, f64, f64),
    /// Output size.
    pub size: (u32, u32),
    /// Resolved text position (never `Auto`).
    pub text_position: ThumbnailTextPosition,
}

/// Plans the crop around `face` and the text side for a `src_w x src_h` frame.
pub fn plan_layout(
    spec: &ThumbnailSpec,
    src_w: f64,
    src_h: f64,
    face: Option<FaceBox>,
) -> ThumbnailLayout {
    let (ow, oh) = spec.aspect.size();
    let aspect = f64::from(ow) / f64::from(oh);
    // Largest window at the output aspect that fits the source.
    let (bw, bh) = if src_w / src_h > aspect {
        (src_h * aspect, src_h)
    } else {
        (src_w, src_w / aspect)
    };
    let landscape = spec.aspect == ThumbnailAspect::Landscape16x9;
    let text_position = match spec.text_position {
        ThumbnailTextPosition::Auto => match (landscape, face) {
            // Text on the emptier side, away from the face.
            (true, Some(f)) if f.center().0 >= 0.5 => ThumbnailTextPosition::Left,
            (true, Some(_)) => ThumbnailTextPosition::Right,
            (true, None) => ThumbnailTextPosition::Bottom,
            (false, _) => ThumbnailTextPosition::Top,
        },
        p => p,
    };
    let has_text = spec.text.as_deref().is_some_and(|t| !t.trim().is_empty());
    let Some(f) = face else {
        return ThumbnailLayout {
            crop: ((src_w - bw) / 2.0, (src_h - bh) / 2.0, bw, bh),
            size: (ow, oh),
            text_position,
        };
    };
    // Zoom so the face fills about half the picture height (at most 1.8x).
    let face_h = f.h * src_h;
    let zoom = if spec.face_zoom {
        (0.5 * bh / face_h.max(1.0)).clamp(1.0, 1.8)
    } else {
        1.0
    };
    let (w, h) = (bw / zoom, bh / zoom);
    let (fx, fy) = (f.center().0 * src_w, f.center().1 * src_h);
    let place = |pos: ThumbnailTextPosition| {
        // Where the face sits inside the picture (fractions of w, h).
        let (ax, ay) = match (pos, has_text) {
            (_, false) => (0.5, 0.42),
            (ThumbnailTextPosition::Left, _) => (0.68, 0.45),
            (ThumbnailTextPosition::Right, _) => (0.32, 0.45),
            (ThumbnailTextPosition::Top, _) => (0.5, 0.6),
            (ThumbnailTextPosition::Bottom, _) => (0.5, 0.38),
            (ThumbnailTextPosition::Auto, _) => (0.5, 0.45),
        };
        let x = (fx - ax * w).clamp(0.0, (src_w - w).max(0.0));
        let y = (fy - ay * h).clamp(0.0, (src_h - h).max(0.0));
        (x, y)
    };
    let (mut x, mut y) = place(text_position);
    // A face near the top or bottom of the source cannot always be moved
    // clear of a text band (the crop stops at the frame edge). Text over the
    // eyes kills a thumbnail, so when the chosen band would cover the eyes
    // and the user left the position to us, use the other band.
    let band = 0.4;
    let eyes = |y: f64| (f.y * src_h + 0.4 * face_h - y) / h;
    if has_text && spec.text_position == ThumbnailTextPosition::Auto {
        let flip = match text_position {
            ThumbnailTextPosition::Top if eyes(y) < band => Some(ThumbnailTextPosition::Bottom),
            ThumbnailTextPosition::Bottom if eyes(y) > 1.0 - band => {
                Some(ThumbnailTextPosition::Top)
            }
            _ => None,
        };
        if let Some(p) = flip {
            let (x2, y2) = place(p);
            let clear = match p {
                ThumbnailTextPosition::Bottom => eyes(y2) <= 1.0 - band,
                _ => eyes(y2) >= band,
            };
            if clear {
                (x, y) = (x2, y2);
                return ThumbnailLayout {
                    crop: (x, y, w, h),
                    size: (ow, oh),
                    text_position: p,
                };
            }
        }
    }
    ThumbnailLayout {
        crop: (x, y, w, h),
        size: (ow, oh),
        text_position,
    }
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '{' => '(',
            '}' => ')',
            '\\' => '/',
            c => c,
        })
        .collect()
}

fn norm_word(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Splits `text` into balanced lines of at most `max` characters (explicit
/// newlines are kept).
pub fn wrap_text(text: &str, max: usize) -> Vec<String> {
    if text.contains('\n') {
        return text
            .split('\n')
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    crate::captions::balance_lines(&words, max.max(1))
}

/// The text overlay as a complete `.ass` document for the layout's size.
/// Returns `None` when there is no text.
pub fn thumbnail_ass(spec: &ThumbnailSpec, layout: &ThumbnailLayout) -> Option<String> {
    let text = spec.text.as_deref()?.trim();
    if text.is_empty() {
        return None;
    }
    let (w, h) = (f64::from(layout.size.0), f64::from(layout.size.1));
    let side = matches!(
        layout.text_position,
        ThumbnailTextPosition::Left | ThumbnailTextPosition::Right
    );
    // Text area: 52% of the width beside the face, or the full width.
    let margin = (w * 0.05).round();
    let area_w = if side {
        w * 0.52 - margin
    } else {
        w - 2.0 * margin
    };
    let area_h = if side { h * 0.8 } else { h * 0.32 };
    // Short lines beside the face read bigger: 2-3 stacked lines of huge
    // words is the classic layout.
    let max_chars = if side {
        8
    } else if h > w {
        // A 9:16 cover is seen as a narrow tile in the feed: few, huge words.
        9
    } else if h == w {
        11
    } else {
        14
    };
    let upper = text.to_uppercase();
    let lines = wrap_text(&upper, max_chars);
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f64;
    // Heavy capitals average about 0.7 em wide (Arial Black is wider, the
    // usual fallbacks narrower; libass wraps if a line still overflows);
    // lines are 1.05 em apart.
    let size = (area_w / (longest * 0.7))
        .min(area_h / (lines.len() as f64 * 1.05))
        .clamp(h * 0.06, h * 0.24)
        .round();
    let accent = spec.accent().ass();
    let highlights: Vec<String> = spec
        .highlight_words
        .iter()
        .flat_map(|h| h.split_whitespace().map(norm_word).collect::<Vec<_>>())
        .filter(|w| !w.is_empty())
        .collect();
    let boxed = spec.text_style == ThumbnailTextStyle::Boxed;
    let (primary, outline, back, border_style, outline_w, shadow) = if boxed {
        // BorderStyle 3: an opaque box in the outline colour.
        (
            "&H00101010".to_owned(),
            format!("&H00{}", &accent[2..8]),
            "&H00000000".to_owned(),
            3,
            size * 0.18,
            0.0,
        )
    } else {
        (
            "&H00FFFFFF".to_owned(),
            "&H00000000".to_owned(),
            "&H96000000".to_owned(),
            1,
            size * 0.11,
            size * 0.07,
        )
    };
    let (align, ml, mr, mv) = match layout.text_position {
        ThumbnailTextPosition::Left => (4, margin, w - margin - area_w, 0.0),
        ThumbnailTextPosition::Right => (6, w - margin - area_w, margin, 0.0),
        ThumbnailTextPosition::Bottom => (2, margin, margin, h * 0.06),
        ThumbnailTextPosition::Top | ThumbnailTextPosition::Auto => (8, margin, margin, h * 0.06),
    };
    let body: Vec<String> = lines
        .iter()
        .map(|line| {
            line.split(' ')
                .map(|word| {
                    let s = sanitize(word);
                    if !boxed && highlights.contains(&norm_word(word)) {
                        format!("{{\\1c{accent}}}{s}{{\\1c&HFFFFFF&}}")
                    } else {
                        s
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let mut out = String::new();
    out.push_str("[Script Info]\nScriptType: v4.00+\n");
    out.push_str(&format!(
        "PlayResX: {}\nPlayResY: {}\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n",
        layout.size.0, layout.size.1
    ));
    out.push_str("[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n");
    out.push_str(&format!(
        "Style: Thumb,Arial Black,{size:.0},{primary},{primary},{outline},{back},-1,0,0,0,100,100,0,0,{border_style},{outline_w:.1},{shadow:.1},{align},{ml:.0},{mr:.0},{mv:.0},1\n\n"
    ));
    out.push_str("[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    out.push_str(&format!(
        "Dialogue: 0,0:00:00.00,0:00:10.00,Thumb,,0,0,0,,{}\n",
        body.join("\\N")
    ));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{ExcitementPeak, SubjectBox};
    use crate::testkit::synthetic_index;

    fn face_box(t_ms: u64, x: f32, w: f32, h: f32) -> SubjectBox {
        SubjectBox {
            t_ms,
            x,
            y: 0.2,
            w,
            h,
            confidence: 0.9,
            source: SubjectSource::Face,
        }
    }

    #[test]
    fn prefers_a_close_up_on_a_reaction_and_spreads_variants() {
        let mut idx = synthetic_index(60_000, 1);
        idx.visual.shots.clear();
        // Small face everywhere, a close-up from 30 s to 34 s.
        idx.visual.subjects = (0..300)
            .map(|k| {
                let t = k * 200;
                if (30_000..34_000).contains(&t) {
                    face_box(t, 0.4, 0.3, 0.45)
                } else {
                    face_box(t, 0.45, 0.13, 0.15)
                }
            })
            .collect();
        idx.audio.peaks = (0..20)
            .map(|k| ExcitementPeak {
                t_ms: 1_000 + k * 3_000,
                score: 1.0,
            })
            .chain([ExcitementPeak {
                t_ms: 32_000,
                score: 9.0,
            }])
            .collect();
        idx.audio.peaks.sort_by_key(|p| p.t_ms);
        let c = rank_frames(&idx, None, 3);
        assert_eq!(c.len(), 3);
        assert!(c[0].t_ms.abs_diff(32_000) <= 500, "{:?}", c[0]);
        assert!(c[0].reasons.iter().any(|r| r.contains("close-up")));
        for (i, a) in c.iter().enumerate() {
            for b in &c[i + 1..] {
                assert!(a.t_ms.abs_diff(b.t_ms) >= 1_000);
            }
        }
        // `within_ms` is respected.
        let c = rank_frames(&idx, Some((5_000, 15_000)), 2);
        assert!(c.iter().all(|f| (5_000..15_000).contains(&f.t_ms)));
    }

    #[test]
    fn skips_frozen_frames_and_penalises_cuts() {
        let mut idx = synthetic_index(20_000, 2);
        idx.visual.subjects.clear();
        idx.audio.peaks = vec![
            ExcitementPeak {
                t_ms: 5_000,
                score: 5.0,
            },
            ExcitementPeak {
                t_ms: 12_000,
                score: 5.0,
            },
        ];
        idx.visual.shots.clear();
        idx.visual.freezes = vec![crate::index::FreezeInterval {
            start_ms: 4_000,
            end_ms: 6_000,
            still: false,
        }];
        let c = rank_frames(&idx, None, 1);
        assert!(c[0].t_ms.abs_diff(12_000) <= 500, "{c:?}");
    }

    #[test]
    fn layout_puts_text_opposite_the_face_and_stays_in_frame() {
        let spec = ThumbnailSpec {
            text: Some("I was wrong".into()),
            ..ThumbnailSpec::default()
        };
        let right_face = FaceBox {
            x: 0.6,
            y: 0.2,
            w: 0.15,
            h: 0.25,
        };
        let l = plan_layout(&spec, 1920.0, 1080.0, Some(right_face));
        assert_eq!(l.text_position, ThumbnailTextPosition::Left);
        let (x, y, w, h) = l.crop;
        assert!(x >= 0.0 && y >= 0.0 && x + w <= 1920.0 + 1e-6 && y + h <= 1080.0 + 1e-6);
        assert!((w / h - 16.0 / 9.0).abs() < 1e-9);
        assert!(w < 1920.0, "zoomed toward the face");
        // Face is in the right part of the crop.
        let fx = (0.6 + 0.075) * 1920.0;
        assert!((fx - x) / w > 0.55, "{l:?}");

        let left_face = FaceBox {
            x: 0.2,
            ..right_face
        };
        let l = plan_layout(&spec, 1920.0, 1080.0, Some(left_face));
        assert_eq!(l.text_position, ThumbnailTextPosition::Right);

        // Vertical from landscape: a 9:16 window inside the source.
        let v = ThumbnailSpec {
            aspect: ThumbnailAspect::Vertical9x16,
            ..spec.clone()
        };
        let l = plan_layout(&v, 1920.0, 1080.0, Some(right_face));
        let (x, _, w, h) = l.crop;
        assert!((w / h - 9.0 / 16.0).abs() < 1e-9 && x + w <= 1920.0 + 1e-6);
        assert_eq!(l.text_position, ThumbnailTextPosition::Top);

        // Regression: a face near the top of the source could not be moved
        // under a top text band, so the words covered the eyes. Auto
        // placement now moves the text to the bottom.
        let high_face = FaceBox {
            x: 0.45,
            y: 0.05,
            w: 0.12,
            h: 0.22,
        };
        let l = plan_layout(&v, 1920.0, 1080.0, Some(high_face));
        assert_eq!(l.text_position, ThumbnailTextPosition::Bottom, "{l:?}");
        let (_, y, _, h) = l.crop;
        let eyes = (0.05 * 1080.0 + 0.4 * 0.22 * 1080.0 - y) / h;
        assert!(eyes < 0.6, "eyes stay above the bottom band: {eyes}");
        // An explicit position is respected.
        let pinned = ThumbnailSpec {
            text_position: ThumbnailTextPosition::Top,
            ..v.clone()
        };
        let l = plan_layout(&pinned, 1920.0, 1080.0, Some(high_face));
        assert_eq!(l.text_position, ThumbnailTextPosition::Top);

        // No face: centred, text at the bottom.
        let l = plan_layout(&spec, 1920.0, 1080.0, None);
        assert_eq!(l.crop, (0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(l.text_position, ThumbnailTextPosition::Bottom);
    }

    #[test]
    fn ass_is_upper_case_highlighted_and_escaped() {
        let spec = ThumbnailSpec {
            text: Some("this {trick} saved me $10k".into()),
            highlight_words: vec!["SAVED".into()],
            ..ThumbnailSpec::default()
        };
        let l = plan_layout(&spec, 1920.0, 1080.0, None);
        let ass = thumbnail_ass(&spec, &l).unwrap();
        assert!(ass.contains("PlayResX: 1280"));
        assert!(ass.contains("{\\1c&H00E6FF&}SAVED{\\1c&HFFFFFF&}"), "{ass}");
        assert!(ass.contains("(TRICK)"), "override braces are neutralised");
        assert!(ass.contains("$10K"));
        let empty = ThumbnailSpec {
            text: Some("  ".into()),
            ..ThumbnailSpec::default()
        };
        assert!(thumbnail_ass(&empty, &l).is_none());

        // Regression: a 9:16 cover set "VIEWS DOUBLED" on one line at about
        // 5% of the height; it now stacks into big lines.
        let v = ThumbnailSpec {
            text: Some("views doubled".into()),
            aspect: ThumbnailAspect::Vertical9x16,
            ..ThumbnailSpec::default()
        };
        let l = plan_layout(&v, 1920.0, 1080.0, None);
        let ass = thumbnail_ass(&v, &l).unwrap();
        assert!(ass.contains("VIEWS\\NDOUBLED"), "{ass}");
        let size: f64 = ass
            .lines()
            .find(|l| l.starts_with("Style: Thumb"))
            .and_then(|l| l.split(',').nth(2))
            .and_then(|s| s.parse().ok())
            .unwrap();
        assert!(size >= 1920.0 * 0.09, "font size {size}");
    }

    #[test]
    fn wrap_is_balanced_and_keeps_explicit_breaks() {
        assert_eq!(
            wrap_text("I WAS WRONG ABOUT AI", 10),
            vec!["I WAS", "WRONG", "ABOUT AI"]
        );
        assert_eq!(wrap_text("A\nB C", 10), vec!["A", "B C"]);
        assert_eq!(wrap_text("WOW", 10), vec!["WOW"]);
        assert!(wrap_text("   ", 10).is_empty());
    }

    #[test]
    fn spec_is_strict() {
        let bad = r#"{"text":"hi","x":120}"#;
        assert!(serde_json::from_str::<ThumbnailSpec>(bad).is_err());
        let ok: ThumbnailSpec = serde_json::from_str(r#"{"text":"hi"}"#).unwrap();
        assert!(ok.face_zoom);
        assert_eq!(ok.variant_count(), 1);
    }
}
