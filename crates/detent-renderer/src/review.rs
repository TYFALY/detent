//! Quality review of a finished render.
//!
//! [`review`] decodes the file once with FFmpeg's `blackdetect` and
//! `silencedetect`, probes the stream lengths with ffprobe and, when the
//! solved timeline is given, checks that the file is as long as the timeline
//! and that no on-screen text sits on top of the captions or the headline.
//! The parsers and checks are pure functions so they are unit-tested without
//! FFmpeg.

use std::path::Path;
use std::process::{Command, Stdio};

use detent_core::ResolvedTimeline;
use detent_core::edl::{CaptionPosition, TextPosition};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::encoder::Tools;
use crate::error::{RenderError, Result};

/// Shortest black stretch reported (s). Shorter dips are fades or flashes.
pub const BLACK_MIN_S: f64 = 0.5;
/// Pixel luma under which a pixel counts as black (`blackdetect` `pix_th`).
const BLACK_PIX_TH: f64 = 0.10;
/// Level under which audio counts as silent (dBFS).
pub const SILENCE_DB: i32 = -50;
/// Shortest silent stretch reported (s): longer than any pause `tighten` keeps.
pub const SILENCE_MIN_S: f64 = 1.5;
/// Smallest A/V length difference reported (s): one AAC packet at 48 kHz is
/// 21.3 ms, so at 60 fps half a frame would flag a correct file.
const DRIFT_MIN_S: f64 = 0.025;
/// Shortest time two texts in the same band must share to be reported (µs).
const OVERLAP_MIN_US: i64 = 100_000;

/// What a [`ReviewIssue`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    /// The picture is black for at least [`BLACK_MIN_S`].
    BlackFrames,
    /// The sound is below [`SILENCE_DB`] for at least [`SILENCE_MIN_S`].
    Silence,
    /// The audio track is longer or shorter than the video track by more
    /// than half a frame (at least 25 ms).
    AvDrift,
    /// The file has no audio track.
    NoAudio,
    /// The video track is not as long as the solved timeline.
    LengthMismatch,
    /// Two on-screen texts (captions, headline, `texts`) share a band of the
    /// frame at the same time, so one is drawn over the other.
    TextOverlap,
}

/// One problem found in a render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewIssue {
    /// Kind of problem.
    pub kind: IssueKind,
    /// Where it starts in the render (ms), when it has a place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    /// Where it ends (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    /// What is wrong, in words.
    pub detail: String,
}

/// Result of [`review`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReviewReport {
    /// The file reviewed.
    pub path: String,
    /// Video track length (ms).
    pub video_ms: Option<u64>,
    /// Audio track length (ms).
    pub audio_ms: Option<u64>,
    /// Solved timeline length (ms), when a timeline was given.
    pub timeline_ms: Option<u64>,
    /// Problems: those about the whole file first, then the rest in time order.
    pub issues: Vec<ReviewIssue>,
    /// `true` when `issues` is empty.
    pub ok: bool,
}

/// Parses `blackdetect` lines into `(start_s, end_s)` stretches.
pub fn parse_blackdetect(stderr: &str) -> Vec<(f64, f64)> {
    stderr
        .lines()
        .filter(|l| l.contains("blackdetect"))
        .filter_map(|l| Some((field(l, "black_start:")?, field(l, "black_end:")?)))
        .collect()
}

/// Parses `silencedetect` lines into `(start_s, end_s)` stretches. A silence
/// still open at the end of the file ends at `total_s`.
pub fn parse_silencedetect(stderr: &str, total_s: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut open = None;
    for l in stderr.lines().filter(|l| l.contains("silencedetect")) {
        if let Some(s) = field(l, "silence_start:") {
            open = Some(s);
        } else if let Some(e) = field(l, "silence_end:") {
            out.push((open.take().unwrap_or(0.0).max(0.0), e));
        }
    }
    if let Some(s) = open
        && total_s > s
    {
        out.push((s.max(0.0), total_s));
    }
    out
}

/// The number after `key` on a log line.
fn field(line: &str, key: &str) -> Option<f64> {
    let rest = line.split_once(key)?.1.trim_start();
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|')
        .unwrap_or(rest.len());
    rest[..end].parse().ok().filter(|v: &f64| v.is_finite())
}

fn s_to_ms(s: f64) -> u64 {
    (s.max(0.0) * 1_000.0).round() as u64
}

fn us_to_ms(us: i64) -> u64 {
    detent_core::time::us_to_ms(us)
}

/// Frame band a text is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Band {
    Upper,
    Center,
    Lower,
}

impl Band {
    fn name(self) -> &'static str {
        match self {
            Self::Upper => "upper",
            Self::Center => "center",
            Self::Lower => "lower",
        }
    }
}

/// Texts of the timeline that share a band of the frame at the same time.
/// Captions, the headline (top band) and each `texts` entry are compared;
/// chapter labels and emoji are placed around the captions by design and
/// are left out.
pub fn text_overlaps(t: &ResolvedTimeline) -> Vec<ReviewIssue> {
    let mut items: Vec<(String, Band, i64, i64)> = Vec::new();
    if let Some(c) = &t.captions {
        let band = match c.position {
            CaptionPosition::Upper => Band::Upper,
            CaptionPosition::Center => Band::Center,
            CaptionPosition::Lower => Band::Lower,
        };
        items.extend(
            c.blocks
                .iter()
                .filter(|b| b.end_us > b.start_us)
                .map(|b| ("captions".to_owned(), band, b.start_us, b.end_us)),
        );
        if let Some(h) = c.headline.as_deref().filter(|h| !h.trim().is_empty()) {
            let full = t.duration_us.max(c.blocks.last().map_or(0, |b| b.end_us));
            let end = c.headline_end_us.map_or(full, |e| e.clamp(1, full));
            items.push((format!("headline \"{}\"", h.trim()), Band::Upper, 0, end));
        }
    }
    for x in t
        .texts
        .iter()
        .filter(|x| x.end_us > x.start_us && !x.text.trim().is_empty())
    {
        let band = match x.position {
            TextPosition::Upper => Band::Upper,
            TextPosition::Center => Band::Center,
            TextPosition::Lower => Band::Lower,
        };
        let label = format!("text \"{}\"", x.text.trim().replace('\n', " "));
        items.push((label, band, x.start_us, x.end_us));
    }
    let overlap = |a: &(String, Band, i64, i64), b: &(String, Band, i64, i64)| {
        let (start, end) = (a.2.max(b.2), a.3.min(b.3));
        (a.1 == b.1 && end - start >= OVERLAP_MIN_US).then_some((start, end))
    };
    let issue = |a: &str, b: &str, band: Band, start: i64, end: i64| ReviewIssue {
        kind: IssueKind::TextOverlap,
        start_ms: Some(us_to_ms(start)),
        end_ms: Some(us_to_ms(end)),
        detail: format!(
            "{a} and {b} are both in the {} band; move one (`position`) or change its timing",
            band.name()
        ),
    };
    // Caption blocks follow each other by construction, so they are never
    // compared with each other, and a text over several blocks is one issue
    // from its first covered block to its last, not one per block.
    let (captions, others): (Vec<_>, Vec<_>) = items.iter().partition(|x| x.0 == "captions");
    let mut issues = Vec::new();
    for (i, a) in others.iter().enumerate() {
        let mut span: Option<(i64, i64)> = None;
        for (s, e) in captions.iter().filter_map(|c| overlap(c, a)) {
            span = Some(span.map_or((s, e), |(s0, e0)| (s0.min(s), e0.max(e))));
        }
        if let Some((s, e)) = span {
            issues.push(issue("captions", &a.0, a.1, s, e));
        }
        for b in &others[i + 1..] {
            if let Some((s, e)) = overlap(a, b) {
                issues.push(issue(&a.0, &b.0, b.1, s, e));
            }
        }
    }
    issues
}

/// Facts about a render that [`assess`] judges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderFacts {
    /// Video track length (s).
    pub video_s: Option<f64>,
    /// Audio track length (s); `None` when there is no audio track.
    pub audio_s: Option<f64>,
    /// Frame rate of the video track.
    pub fps: Option<f64>,
    /// Black stretches (s).
    pub black: Vec<(f64, f64)>,
    /// Silent stretches (s).
    pub silence: Vec<(f64, f64)>,
}

/// Turns measured facts (and the timeline, when known) into a report.
pub fn assess(path: &str, f: &RenderFacts, timeline: Option<&ResolvedTimeline>) -> ReviewReport {
    let mut issues = Vec::new();
    for &(a, b) in &f.black {
        issues.push(ReviewIssue {
            kind: IssueKind::BlackFrames,
            start_ms: Some(s_to_ms(a)),
            end_ms: Some(s_to_ms(b)),
            detail: format!("black picture for {:.2} s", b - a),
        });
    }
    for &(a, b) in &f.silence {
        issues.push(ReviewIssue {
            kind: IssueKind::Silence,
            start_ms: Some(s_to_ms(a)),
            end_ms: Some(s_to_ms(b)),
            detail: format!(
                "no sound above {SILENCE_DB} dB for {:.2} s (cut it with `tighten`, or add music)",
                b - a
            ),
        });
    }
    let fps = f
        .fps
        .filter(|r| *r > 0.0)
        .or_else(|| timeline.map(|t| t.output.fps.as_f64()))
        .unwrap_or(30.0);
    let frame_s = 1.0 / fps;
    let drift_tol = (frame_s / 2.0).max(DRIFT_MIN_S);
    match (f.video_s, f.audio_s) {
        (Some(v), Some(a)) if (a - v).abs() > drift_tol => issues.push(ReviewIssue {
            kind: IssueKind::AvDrift,
            start_ms: None,
            end_ms: None,
            detail: format!(
                "audio track is {:+.0} ms {} than the video ({:.3} s vs {:.3} s); more than {:.0} ms",
                (a - v) * 1_000.0,
                if a > v { "longer" } else { "shorter" },
                a,
                v,
                drift_tol * 1_000.0
            ),
        }),
        (Some(_), None) => issues.push(ReviewIssue {
            kind: IssueKind::NoAudio,
            start_ms: None,
            end_ms: None,
            detail: "the file has no audio track".into(),
        }),
        _ => {}
    }
    if let Some(t) = timeline {
        let want = t.duration_us as f64 / 1e6;
        if let Some(v) = f.video_s
            && (v - want).abs() > frame_s
        {
            issues.push(ReviewIssue {
                kind: IssueKind::LengthMismatch,
                start_ms: None,
                end_ms: None,
                detail: format!(
                    "video is {v:.3} s but the timeline is {want:.3} s; is this the render of that timeline?"
                ),
            });
        }
        issues.extend(text_overlaps(t));
    }
    // Whole-file issues first, then the rest in time order.
    issues.sort_by_key(|i| (i.start_ms.is_some(), i.start_ms));
    ReviewReport {
        path: path.to_owned(),
        video_ms: f.video_s.map(s_to_ms),
        audio_ms: f.audio_s.map(s_to_ms),
        timeline_ms: timeline.map(|t| us_to_ms(t.duration_us)),
        ok: issues.is_empty(),
        issues,
    }
}

/// Reviews a finished render: black stretches, silent stretches, audio vs
/// video length and, with the solved `timeline`, the length of the file and
/// texts drawn over each other.
pub fn review(
    tools: &Tools,
    path: &Path,
    timeline: Option<&ResolvedTimeline>,
) -> Result<ReviewReport> {
    let mut facts = probe_streams(tools, path)?;
    let Some(video_s) = facts.video_s else {
        return Err(RenderError::ToolFailed {
            tool: "ffprobe",
            status: "no video".into(),
            stderr: format!("{} has no video track", path.display()),
        });
    };
    let mut cmd = Command::new(&tools.ffmpeg);
    cmd.args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-vf"])
        .arg(format!("blackdetect=d={BLACK_MIN_S}:pix_th={BLACK_PIX_TH}"));
    if facts.audio_s.is_some() {
        cmd.args(["-map", "0:a:0", "-af"]).arg(format!(
            "silencedetect=noise={SILENCE_DB}dB:d={SILENCE_MIN_S}"
        ));
    }
    cmd.args(["-f", "null", "-"]);
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffmpeg",
            path: tools.ffmpeg.display().to_string(),
            source,
        })?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(RenderError::ToolFailed {
            tool: "ffmpeg",
            status: out.status.to_string(),
            stderr: tail(&stderr),
        });
    }
    facts.black = parse_blackdetect(&stderr);
    facts.silence = parse_silencedetect(&stderr, facts.audio_s.unwrap_or(video_s));
    Ok(assess(&path.display().to_string(), &facts, timeline))
}

fn tail(s: &str) -> String {
    let start = s.len().saturating_sub(4_000);
    let start = (start..=s.len())
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(s.len());
    s[start..].trim().to_owned()
}

/// Lengths of the first video and audio tracks, and the frame rate.
fn probe_streams(tools: &Tools, path: &Path) -> Result<RenderFacts> {
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-show_entries"])
        .args(["stream=codec_type,duration,avg_frame_rate:format=duration"])
        .args(["-of", "json"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffprobe",
            path: tools.ffprobe.display().to_string(),
            source,
        })?;
    if !out.status.success() {
        return Err(RenderError::ToolFailed {
            tool: "ffprobe",
            status: out.status.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| RenderError::ToolFailed {
            tool: "ffprobe",
            status: "unreadable output".into(),
            stderr: e.to_string(),
        })?;
    Ok(stream_facts(&v))
}

/// Reads [`RenderFacts`] lengths from ffprobe's JSON. A track without its
/// own duration (Matroska) takes the container's.
fn stream_facts(v: &serde_json::Value) -> RenderFacts {
    let num = |x: &serde_json::Value| x.as_str().and_then(|s| s.parse::<f64>().ok());
    let container = num(&v["format"]["duration"]);
    let streams = v["streams"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let first = |kind: &str| streams.iter().find(|s| s["codec_type"] == kind);
    let rate = |s: &serde_json::Value| {
        let (n, d) = s["avg_frame_rate"].as_str()?.split_once('/')?;
        let (n, d) = (n.parse::<f64>().ok()?, d.parse::<f64>().ok()?);
        (n > 0.0 && d > 0.0).then_some(n / d)
    };
    let video = first("video");
    RenderFacts {
        video_s: video.and_then(|s| num(&s["duration"]).or(container)),
        audio_s: first("audio").and_then(|s| num(&s["duration"]).or(container)),
        fps: video.and_then(rate),
        ..RenderFacts::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK_LOG: &str = "\
[Parsed_blackdetect_0 @ 0x55d0c] black_start:0 black_end:0.6 black_duration:0.6
frame=  300 fps=0.0 q=-0.0 size=N/A
[Parsed_blackdetect_0 @ 0x55d0c] black_start:4.2 black_end:5.733 black_duration:1.533
";

    const SILENCE_LOG: &str = "\
[silencedetect @ 0x6000] silence_start: 1.5
[silencedetect @ 0x6000] silence_end: 3.25 | silence_duration: 1.75
[silencedetect @ 0x6000] silence_start: 8.1
";

    #[test]
    fn parses_black_stretches() {
        assert_eq!(parse_blackdetect(BLACK_LOG), vec![(0.0, 0.6), (4.2, 5.733)]);
        assert!(parse_blackdetect("frame= 10 black_start:3").is_empty());
    }

    #[test]
    fn parses_silence_and_closes_a_trailing_one_at_the_end() {
        assert_eq!(
            parse_silencedetect(SILENCE_LOG, 10.0),
            vec![(1.5, 3.25), (8.1, 10.0)]
        );
        // A negative start (the filter's look-back at 0) is clamped.
        let log = "[silencedetect @ 0x1] silence_start: -0.0213\n\
                   [silencedetect @ 0x1] silence_end: 2 | silence_duration: 2.02\n";
        assert_eq!(parse_silencedetect(log, 5.0), vec![(0.0, 2.0)]);
    }

    #[test]
    fn stream_facts_fall_back_to_the_container_length() {
        let v = serde_json::json!({
            "streams": [
                {"codec_type": "video", "avg_frame_rate": "30000/1001"},
                {"codec_type": "audio", "duration": "4.990"}
            ],
            "format": {"duration": "5.005"}
        });
        let f = stream_facts(&v);
        assert_eq!(f.video_s, Some(5.005));
        assert_eq!(f.audio_s, Some(4.99));
        assert!((f.fps.unwrap() - 29.97).abs() < 0.01);
        assert_eq!(stream_facts(&serde_json::json!({})), RenderFacts::default());
    }

    #[test]
    fn a_clean_render_has_no_issues() {
        let f = RenderFacts {
            video_s: Some(10.0),
            audio_s: Some(10.008),
            fps: Some(30.0),
            ..RenderFacts::default()
        };
        let r = assess("out.mp4", &f, None);
        assert!(r.ok, "{r:?}");
        assert_eq!((r.video_ms, r.audio_ms), (Some(10_000), Some(10_008)));
    }

    #[test]
    fn a_frame_of_audio_overhang_is_drift() {
        // The pre-restamp loudnorm bug: audio one 30 fps frame longer.
        let f = RenderFacts {
            video_s: Some(10.0),
            audio_s: Some(10.034),
            fps: Some(30.0),
            ..RenderFacts::default()
        };
        let r = assess("out.mp4", &f, None);
        assert_eq!(r.issues.len(), 1);
        assert_eq!(r.issues[0].kind, IssueKind::AvDrift);
        assert!(r.issues[0].detail.contains("+34 ms longer"), "{r:?}");
        // At 60 fps one AAC packet (21 ms) is more than half a frame but fine.
        let f = RenderFacts {
            audio_s: Some(10.021),
            fps: Some(60.0),
            ..f
        };
        assert!(assess("out.mp4", &f, None).ok);
    }

    #[test]
    fn black_silence_and_missing_audio_are_reported_in_time_order() {
        let f = RenderFacts {
            video_s: Some(10.0),
            audio_s: None,
            fps: Some(25.0),
            black: vec![(4.2, 5.733), (0.0, 0.6)],
            silence: vec![(1.5, 3.25)],
        };
        let r = assess("out.mp4", &f, None);
        let kinds: Vec<_> = r.issues.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [
                IssueKind::NoAudio,
                IssueKind::BlackFrames,
                IssueKind::Silence,
                IssueKind::BlackFrames
            ]
        );
        assert_eq!(r.issues[3].start_ms, Some(4_200));
        assert_eq!(r.issues[3].end_ms, Some(5_733));
        assert!(!r.ok);
    }

    fn timeline() -> ResolvedTimeline {
        use detent_core::edl::CaptionStyle;
        use detent_core::solver::{EdlSolver, SolverConfig};
        use detent_core::testkit::{synthetic_edl, synthetic_index};
        let index = synthetic_index(60_000, 7);
        let edl = synthetic_edl(&index, 3, 7);
        let mut t = EdlSolver::new(SolverConfig::default())
            .solve(&edl, &index)
            .unwrap()
            .timeline;
        let c = t.captions.as_mut().unwrap();
        c.style = CaptionStyle::BoldPop;
        c.position = CaptionPosition::Lower;
        c.headline = None;
        t.texts.clear();
        t
    }

    #[test]
    fn texts_in_the_caption_band_or_under_the_headline_are_overlaps() {
        use detent_core::edl::TextStyle;
        use detent_core::timeline::ResolvedText;
        let mut t = timeline();
        let blocks = &t.captions.as_ref().unwrap().blocks;
        assert!(!blocks.is_empty(), "the fixture needs captions");
        let (b0, b1) = (blocks[0].start_us, blocks[0].end_us);
        assert!(text_overlaps(&t).is_empty());

        let text = |position, start_us, end_us| ResolvedText {
            text: "BIG\nNEWS".into(),
            start_us,
            end_us,
            position,
            style: TextStyle::Bold,
        };
        // Lower text during a caption block: overlap. Center text: fine.
        t.texts.push(text(TextPosition::Lower, b0, b1));
        t.texts.push(text(TextPosition::Center, b0, b1));
        let o = text_overlaps(&t);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(o[0].start_ms, Some(us_to_ms(b0)));
        assert!(o[0].detail.contains("text \"BIG NEWS\""), "{o:?}");
        assert!(o[0].detail.contains("lower band"), "{o:?}");

        // An Upper text under a 3 s headline, and another starting after it.
        t.texts.clear();
        let c = t.captions.as_mut().unwrap();
        c.headline = Some("Hook".into());
        c.headline_end_us = Some(3_000_000);
        t.texts
            .push(text(TextPosition::Upper, 2_000_000, 4_000_000));
        t.texts
            .push(text(TextPosition::Upper, 3_000_000, 5_000_000));
        let o = text_overlaps(&t);
        // The first overlaps the headline for 1 s and the second text for 1 s;
        // the second starts as the headline leaves.
        assert_eq!(o.len(), 2, "{o:?}");
        assert!(o[0].detail.contains("headline \"Hook\""), "{o:?}");
        assert_eq!((o[0].start_ms, o[0].end_ms), (Some(2_000), Some(3_000)));
        assert_eq!((o[1].start_ms, o[1].end_ms), (Some(3_000), Some(4_000)));
    }

    #[test]
    fn a_text_over_several_caption_blocks_is_one_overlap() {
        use detent_core::edl::TextStyle;
        use detent_core::timeline::ResolvedText;
        let mut t = timeline();
        let blocks = &t.captions.as_ref().unwrap().blocks;
        assert!(blocks.len() >= 3, "the fixture needs three caption blocks");
        let (start, end) = (blocks[0].start_us, blocks[2].end_us);
        t.texts.push(ResolvedText {
            text: "WAIT".into(),
            start_us: start,
            end_us: end,
            position: TextPosition::Lower,
            style: TextStyle::Bold,
        });
        let o = text_overlaps(&t);
        assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!(
            (o[0].start_ms, o[0].end_ms),
            (Some(us_to_ms(start)), Some(us_to_ms(end)))
        );
        assert!(
            o[0].detail.starts_with("captions and text \"WAIT\""),
            "{o:?}"
        );
    }

    #[test]
    fn length_mismatch_against_the_timeline() {
        let t = timeline();
        let want = t.duration_us as f64 / 1e6;
        let f = RenderFacts {
            video_s: Some(want + 0.5),
            audio_s: Some(want + 0.5),
            fps: Some(30.0),
            ..RenderFacts::default()
        };
        let r = assess("x.mp4", &f, Some(&t));
        assert_eq!(r.issues.len(), 1, "{r:?}");
        assert_eq!(r.issues[0].kind, IssueKind::LengthMismatch);
        let f = RenderFacts {
            video_s: Some(want),
            audio_s: Some(want),
            ..f
        };
        assert!(assess("x.mp4", &f, Some(&t)).ok);
    }
}
