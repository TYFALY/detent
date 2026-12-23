//! Narrated shorts: a voiceover on top, B-roll from trailers or gameplay
//! under it, cut on the words.
//!
//! This is the edit faceless channels make by hand in a timeline: every
//! shot starts on a word, shots never run across a camera change in the
//! source, slow zooms keep still footage moving, recorded hits and
//! whooshes sit on the cuts that matter (and not on every cut), the screen
//! shakes on the big lines, captions pop one word at a time, the music bed
//! sits a measured 12-16 dB under the voice and the last frame loops back
//! into the first.
//!
//! The model decides *what* each line shows ([`NarrShot`]: which source,
//! which second, where to look) and which words land hard. This module
//! decides everything else, deterministically from a seed, and records it
//! in a [`Narration`] the renderer executes. [`check_edit`] flags patterns
//! that make an edit look machine-made (metronomic cuts, strict zoom
//! alternation, a sound on every cut, identical shakes).
//!
//! Pure: the caller measures the sources ([`SourceFacts`]) and the
//! voiceover; nothing here touches the file system.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::edl::AccentColor;
use crate::error::{CoreError, Result, ValidationIssue};

/// Output canvas.
pub const OUT_W: u32 = 1080;
/// Output canvas.
pub const OUT_H: u32 = 1920;
/// Top of the square picture band (the rest is a blurred copy).
pub const BAND_Y: u32 = 420;
/// Caption centre over a normal shot.
pub const CAPTION_Y: u32 = 1130;
/// Caption centre under a wide (letterboxed) shot.
pub const CAPTION_Y_WIDE: u32 = 1440;

/// A narrated short to make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NarratePlan {
    /// The voiceover (wav, mp3, m4a...). Its length sets the short's length.
    #[schemars(length(min = 1))]
    pub voiceover: String,
    /// Word timings of the voiceover. Leave empty to transcribe it; give
    /// them to fix words the speech model gets wrong (names, numbers).
    #[serde(default)]
    pub words: Vec<NarrWord>,
    /// Footage by short key, e.g. `{"T": "trailer.mp4"}`. Images (png, jpg,
    /// webp) are shown with a slow zoom.
    pub sources: BTreeMap<String, String>,
    /// One entry per shot, in order. The first starts on word 0.
    #[schemars(length(min = 1))]
    pub shots: Vec<NarrShot>,
    /// Words (indexes) that land hard: an impact sound and a screen shake
    /// on the cut there. The opening frame always gets one, so word 0 and
    /// repeats add nothing. Leave empty and the strongest shot starts are
    /// picked (coloured words, at most one every 3 s).
    #[serde(default)]
    pub hits: Vec<usize>,
    /// Words that get a swoosh (lighter than a hit, e.g. a turn in the
    /// story: "but", "so").
    #[serde(default)]
    pub swooshes: Vec<usize>,
    /// Words that get a 4-frame colour flash on top of their hit.
    #[serde(default)]
    pub flashes: Vec<usize>,
    /// Caption colours by word (case and punctuation ignored).
    #[serde(default)]
    pub word_colors: BTreeMap<String, AccentColor>,
    /// Music under the voice, taken from one of the sources.
    #[serde(default)]
    pub bed: Option<NarrBed>,
    /// Folder of recorded sound effects: `boom*`/`hit*` for hits,
    /// `swoosh*`/`k<n>` for swooshes, `whoosh*`/`w<n>` for plain cuts.
    /// Without it the short has no effects (nothing is synthesised).
    #[serde(default)]
    pub sfx_dir: Option<String>,
    /// Freeze back onto frame 0 after the last word so the short loops
    /// (default true). Make the last line a complete sentence.
    #[serde(default = "yes")]
    pub loop_to_start: bool,
    /// Pauses in the voiceover longer than this are shortened to it (ms,
    /// default 120; 0 keeps the recording as it is).
    #[serde(default)]
    #[schemars(range(max = 2000))]
    pub max_pause_ms: Option<u32>,
    /// Filling bar along the bottom edge (default true).
    #[serde(default = "yes")]
    pub progress_bar: bool,
    /// Seed for every random choice (zoom direction, effect variants, gain
    /// jitter); the same seed gives the same edit.
    #[serde(default)]
    pub seed: u64,
}

fn yes() -> bool {
    true
}

/// One spoken word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NarrWord {
    /// The word as it should be captioned.
    pub word: String,
    /// Start (ms) in the voiceover file.
    pub start_ms: u64,
    /// End (ms).
    pub end_ms: u64,
}

/// How a shot is framed in the 9:16 picture band.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Framing {
    /// A square crop around `focus` (the default): fills the band.
    #[default]
    Tight,
    /// The whole 16:9 frame, captions moved below it: for logos, title
    /// cards and wide establishing shots.
    Wide,
}

/// One shot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NarrShot {
    /// Word (index) the shot starts on. Must increase from shot to shot.
    pub from_word: usize,
    /// Key in `sources`.
    #[schemars(length(min = 1))]
    pub source: String,
    /// Second in the source to show. The shot plays around it without
    /// crossing a camera change; a source shot shorter than the line is
    /// slowed down (to 0.4x at most) instead.
    #[schemars(range(min = 0.0))]
    pub at_s: f64,
    /// Where to look, as a share of the frame (`[0.5, 0.5]` is the centre,
    /// `[0.3, 0.4]` left of centre and a little high; read it off the
    /// contact sheet). Default: centre of the picture without letterbox bars.
    #[serde(default)]
    pub focus: Option<[f64; 2]>,
    /// Square crop (default) or the whole frame.
    #[serde(default)]
    pub framing: Framing,
    /// Crop size as a share of the picture height (0.5-1, default 0.78):
    /// smaller is closer.
    #[serde(default)]
    #[schemars(range(min = 0.5, max = 1.0))]
    pub tightness: Option<f64>,
}

/// Music bed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NarrBed {
    /// Key in `sources` (its sound track is used).
    pub source: String,
    /// Where in the source the music starts (s).
    #[serde(default)]
    pub start_s: f64,
    /// Keep only the side channel (L-R), which drops voices and effects
    /// mixed in the centre of a trailer (default true).
    #[serde(default = "yes")]
    pub remove_center: bool,
    /// How far under the voice the bed sits (dB, 8-24, default 14).
    #[serde(default)]
    #[schemars(range(min = 8.0, max = 24.0))]
    pub under_voice_db: Option<f32>,
}

/// What the renderer measured about one source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceFacts {
    /// Picture size (0 for audio-only sources).
    pub width: u32,
    /// Picture size.
    pub height: u32,
    /// Length (s).
    pub duration_s: f64,
    /// Camera changes (s), ascending.
    pub scene_cuts: Vec<f64>,
    /// Still image (shown with a zoom, no window to pick).
    pub still: bool,
}

/// The picture area at one shot's time, without letterbox bars
/// (`[x, y, w, h]` in source pixels), when measured.
pub type ActiveArea = Option<[u32; 4]>;

/// A resolved shot the renderer cuts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RShot {
    /// Output start (s).
    pub start_s: f64,
    /// Length in frames.
    pub frames: u32,
    /// Source key (`None` for the loop freeze).
    pub source: Option<String>,
    /// Source seek (s).
    pub seek_s: f64,
    /// Playback speed (0.4-1).
    pub speed: f64,
    /// Crop `[x, y, w, h]` in source pixels.
    pub crop: [u32; 4],
    /// Height of the picture in the 1080-wide output band.
    pub band_h: u32,
    /// Zoom at the first and last frame.
    pub zoom: (f64, f64),
    /// Zoom ease: 0 linear, 1 ease-out cubic, 2 ease-in-out sine.
    pub ease: u8,
    /// Whole-frame shot (captions sit below it).
    pub wide: bool,
}

/// Which family of recorded effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SfxFamily {
    /// Impact on a hit.
    Hit,
    /// Swoosh on a turn.
    Swoosh,
    /// Light whoosh on a plain cut.
    Whoosh,
}

/// One placed effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SfxCue {
    /// Where the effect's peak lands (s).
    pub at_s: f64,
    /// Family.
    pub family: SfxFamily,
    /// Variant within the family (index into the files found).
    pub variant: usize,
    /// Level relative to the voice (dB).
    pub gain_db: f32,
}

/// One screen shake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shake {
    /// Start (s).
    pub at_s: f64,
    /// Horizontal amplitude (px).
    pub amp_x: f64,
    /// Vertical amplitude (px).
    pub amp_y: f64,
    /// Length (s).
    pub dur_s: f64,
}

/// Everything decided about a narrated short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Narration {
    /// Frames per second.
    pub fps: u32,
    /// Length (s): the voiceover plus a 0.25 s tail.
    pub end_s: f64,
    /// Shots in order; the last one is the loop freeze when looping.
    pub shots: Vec<RShot>,
    /// Cut times (s), excluding 0.
    pub cuts: Vec<f64>,
    /// Effects.
    pub sfx: Vec<SfxCue>,
    /// Screen shakes.
    pub shakes: Vec<Shake>,
    /// Flash starts (s).
    pub flashes: Vec<f64>,
    /// Caption document (`.ass`, 1080x1920).
    pub captions_ass: String,
    /// Notes for the model (slowed shots, guessed hits...).
    pub notes: Vec<String>,
}

/// How many variants of each effect family were found on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SfxCounts {
    /// `boom*`/`hit*` files.
    pub hits: usize,
    /// `swoosh*`/`k<n>` files.
    pub swooshes: usize,
    /// `whoosh*`/`w<n>` files.
    pub whooshes: usize,
}

/// Small seeded PRNG (SplitMix64) so the edit is reproducible without a
/// dependency.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// From a seed.
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `[0, 1)`.
    pub fn f(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Uniform in `[a, b)`.
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }
    /// Uniform index below `n` (0 when `n` is 0).
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

/// Caption form of a word: upper case, without the punctuation that ends
/// a clause, and without characters ASS treats as markup.
pub fn caption_key(word: &str) -> String {
    word.trim()
        .trim_matches(|c: char| ".,?:!;\"".contains(c))
        .chars()
        .filter(|c| !"{}\\".contains(*c))
        .collect::<String>()
        .to_uppercase()
}

/// Checks the plan against the voiceover's words.
pub fn validate(plan: &NarratePlan, words: &[NarrWord]) -> Vec<ValidationIssue> {
    let mut v = Vec::new();
    if words.is_empty() {
        v.push(ValidationIssue::new(
            "/words",
            "the voiceover has no words: record speech or give `words`",
        ));
        return v;
    }
    let n = words.len();
    for (i, w) in words.iter().enumerate() {
        if w.end_ms < w.start_ms {
            v.push(ValidationIssue::new(
                format!("/words/{i}/end_ms"),
                "end_ms is before start_ms",
            ));
        }
        if i > 0 && w.start_ms < words[i - 1].start_ms {
            v.push(ValidationIssue::new(
                format!("/words/{i}/start_ms"),
                "words must be in time order",
            ));
        }
    }
    if plan.shots.is_empty() {
        v.push(ValidationIssue::new(
            "/shots",
            "give at least one shot (the first starts on word 0)",
        ));
    }
    if plan.shots.first().is_some_and(|s| s.from_word != 0) {
        v.push(ValidationIssue::new(
            "/shots/0/from_word",
            "the first shot must start on word 0",
        ));
    }
    for (i, s) in plan.shots.iter().enumerate() {
        let p = format!("/shots/{i}");
        if s.from_word >= n {
            v.push(ValidationIssue::new(
                format!("{p}/from_word"),
                format!(
                    "word {} does not exist (the voiceover has {n} words, 0-{})",
                    s.from_word,
                    n - 1
                ),
            ));
        }
        if i > 0 && s.from_word <= plan.shots[i - 1].from_word {
            v.push(ValidationIssue::new(
                format!("{p}/from_word"),
                "each shot must start on a later word than the one before",
            ));
        }
        if !plan.sources.contains_key(&s.source) {
            v.push(ValidationIssue::new(
                format!("{p}/source"),
                format!(
                    "unknown source `{}`; keys are: {}",
                    s.source,
                    plan.sources.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        if !s.at_s.is_finite() || s.at_s < 0.0 {
            v.push(ValidationIssue::new(
                format!("{p}/at_s"),
                "at_s must be 0 or more",
            ));
        }
        if let Some([x, y]) = s.focus
            && !((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
        {
            v.push(ValidationIssue::new(
                format!("{p}/focus"),
                "focus is a share of the frame: both values 0-1",
            ));
        }
        if let Some(t) = s.tightness
            && !(0.5..=1.0).contains(&t)
        {
            v.push(ValidationIssue::new(
                format!("{p}/tightness"),
                "tightness is 0.5-1",
            ));
        }
    }
    for (name, list) in [
        ("hits", &plan.hits),
        ("swooshes", &plan.swooshes),
        ("flashes", &plan.flashes),
    ] {
        for (i, &w) in list.iter().enumerate() {
            if w >= n {
                v.push(ValidationIssue::new(
                    format!("/{name}/{i}"),
                    format!("word {w} does not exist (0-{})", n - 1),
                ));
            }
        }
    }
    if let Some(b) = &plan.bed {
        if !plan.sources.contains_key(&b.source) {
            v.push(ValidationIssue::new(
                "/bed/source",
                format!("unknown source `{}`", b.source),
            ));
        }
        if let Some(d) = b.under_voice_db
            && !(8.0..=24.0).contains(&d)
        {
            v.push(ValidationIssue::new(
                "/bed/under_voice_db",
                "under_voice_db is 8-24",
            ));
        }
    }
    v
}

fn ws(words: &[NarrWord], i: usize) -> f64 {
    words.get(i).map_or(0.0, |w| w.start_ms as f64 / 1000.0)
}

/// Source window for a shot of `dur` seconds around `t` that stays inside
/// one source shot. Returns `(seek, speed, note)`.
pub fn pick_window(f: &SourceFacts, t: f64, dur: f64) -> (f64, f64, Option<String>) {
    const PAD: f64 = 0.04;
    let total = if f.duration_s > 0.0 {
        f.duration_s
    } else {
        t + dur + 1.0
    };
    let t = t.clamp(0.0, (total - 0.05).max(0.0));
    let c0 = f
        .scene_cuts
        .iter()
        .copied()
        .filter(|&c| c <= t)
        .fold(0.0, f64::max)
        + PAD;
    let c1 = f
        .scene_cuts
        .iter()
        .copied()
        .filter(|&c| c > t)
        .fold(total, f64::min)
        - PAD;
    let room = c1 - c0;
    if room >= dur {
        return ((t - dur / 2.0).max(c0).min(c1 - dur).max(0.0), 1.0, None);
    }
    if room > 0.0 && room / dur >= 0.40 {
        let sp = room / dur;
        return (
            c0,
            sp,
            Some(format!(
                "slowed to {sp:.2}x: the source shot at {t:.1}s is only {room:.2}s long"
            )),
        );
    }
    // Start on the picture that was asked for (the source shot holding
    // `t`), so the crossing comes later in the line, not before it.
    let seek = (c0 - PAD).max(0.0).min((total - dur).max(0.0));
    let crossed = f
        .scene_cuts
        .iter()
        .filter(|&&c| c > seek && c < seek + dur)
        .count();
    let note = if crossed >= 3 {
        format!(
            "plays through {crossed} fast source cuts (a montage at {t:.1}s): fine for an action beat; for one clean picture pick another second"
        )
    } else {
        format!(
            "crosses {crossed} camera change(s) at {t:.1}s (no clean {dur:.2}s window there); pick another second or start the shot on a later word"
        )
    };
    (seek, 1.0, Some(note))
}

/// Square (or whole-frame) crop for a shot.
pub fn crop_for(f: &SourceFacts, active: ActiveArea, shot: &NarrShot) -> ([u32; 4], u32, bool) {
    let (sw, sh) = (f.width.max(2), f.height.max(2));
    let [ax, ay, aw, ah] = active.unwrap_or([0, 0, sw, sh]);
    let (aw, ah) = (aw.clamp(2, sw), ah.clamp(2, sh));
    let wide = shot.framing == Framing::Wide;
    let (cw, ch) = if wide {
        (aw, ah)
    } else {
        let side = (ah.min(aw) as f64 * shot.tightness.unwrap_or(0.78)).round() as u32;
        let side = side.max(16) & !1;
        (side, side)
    };
    let [fx, fy] = shot.focus.map_or(
        [f64::from(ax + aw / 2), f64::from(ay + ah / 2)],
        |[x, y]| {
            [
                x.clamp(0.0, 1.0) * f64::from(sw),
                y.clamp(0.0, 1.0) * f64::from(sh),
            ]
        },
    );
    let x0 = (fx - cw as f64 / 2.0)
        .clamp(ax as f64, (ax + aw - cw) as f64)
        .max(0.0) as u32;
    let y0 = (fy - ch as f64 / 2.0)
        .clamp(ay as f64, (ay + ah - ch) as f64)
        .max(0.0) as u32;
    let band_h = ((OUT_W as f64 * ch as f64 / cw as f64).round() as u32 & !1).clamp(2, OUT_W);
    ([x0 & !1, y0 & !1, cw & !1, ch & !1], band_h, wide)
}

/// One zoom move per shot: push-ins more common than pull-outs, never more
/// than 3 the same way in a row, 4-14% (smaller on long holds).
pub fn zoom_plan(durs: &[f64], rng: &mut Rng) -> Vec<((f64, f64), u8)> {
    let mut out = Vec::with_capacity(durs.len());
    let (mut prev, mut run) = (0i8, 0u32);
    for &d in durs {
        let mut dir: i8 = if rng.below(3) < 2 { 1 } else { -1 };
        if dir == prev {
            run += 1;
            if run >= 3 {
                dir = -dir;
                run = 0;
            }
        } else {
            run = 0;
        }
        let mag = rng.range(0.04, 0.14) * if d > 1.2 { 0.6 } else { 1.0 };
        let base = if dir > 0 { 1.0 } else { 1.0 + mag };
        let r4 = |x: f64| (x * 1e4).round() / 1e4;
        out.push((
            (r4(base), r4(base + f64::from(dir) * mag)),
            rng.below(3) as u8,
        ));
        prev = dir;
    }
    out
}

/// Which plain cuts get a whoosh: about `keep` of them, never 3 in a row,
/// no variant twice running, ±1.5 dB jitter. Cuts within 0.3 s of a
/// bigger effect are skipped.
pub fn whoosh_plan(
    cuts: &[f64],
    taken: &[f64],
    variants: usize,
    keep: f64,
    rng: &mut Rng,
) -> Vec<(f64, usize, f32)> {
    let mut out = Vec::new();
    if variants == 0 {
        return out;
    }
    let (mut last, mut streak) = (usize::MAX, 0);
    for &c in cuts {
        if taken.iter().any(|t| (c - t).abs() < 0.3) {
            continue;
        }
        if rng.f() >= keep || streak >= 2 {
            streak = 0;
            continue;
        }
        let mut v = rng.below(variants);
        if v == last && variants > 1 {
            v = (v + 1 + rng.below(variants - 1)) % variants;
        }
        out.push((c, v, (rng.range(-1.5, 1.5) * 10.0).round() as f32 / 10.0));
        last = v;
        streak += 1;
    }
    out
}

/// Hits picked when the plan gives none: shot starts whose first three
/// words hold a coloured word, at most one every 3 s.
pub fn auto_hits(plan: &NarratePlan, words: &[NarrWord]) -> Vec<usize> {
    let coloured: Vec<String> = plan.word_colors.keys().map(|k| caption_key(k)).collect();
    let mut out: Vec<usize> = Vec::new();
    for s in plan.shots.iter().skip(1) {
        let a = s.from_word;
        let strong =
            (a..(a + 3).min(words.len())).any(|i| coloured.contains(&caption_key(&words[i].word)));
        let t = ws(words, a);
        if strong && out.last().is_none_or(|&p| t - ws(words, p) >= 3.0) {
            out.push(a);
        }
    }
    out
}

/// Plans the whole short.
///
/// `facts` holds every source key; `active` one entry per plan shot.
/// `vo_s` is the voiceover length after pauses were shortened.
pub fn resolve(
    plan: &NarratePlan,
    words: &[NarrWord],
    vo_s: f64,
    facts: &BTreeMap<String, SourceFacts>,
    active: &[ActiveArea],
    sfx: SfxCounts,
) -> Result<Narration> {
    let issues = validate(plan, words);
    if !issues.is_empty() {
        return Err(CoreError::Validation(issues));
    }
    const FPS: u32 = 30;
    let fr = |t: f64| (t * f64::from(FPS)).round() as i64;
    let mut rng = Rng::new(plan.seed);
    let last_end = words.last().map_or(vo_s, |w| w.end_ms as f64 / 1000.0);
    let end_s = (vo_s.max(last_end) * 100.0).round() / 100.0 + 0.25;
    let mut notes = Vec::new();

    // Shot boundaries on word starts.
    let mut bounds: Vec<f64> = plan
        .shots
        .iter()
        .enumerate()
        .map(|(i, s)| if i == 0 { 0.0 } else { ws(words, s.from_word) })
        .collect();
    let picture_end = if plan.loop_to_start {
        last_end.min(end_s - 0.1)
    } else {
        end_s
    };
    bounds.push(picture_end);
    let mut shots = Vec::new();
    let mut durs = Vec::new();
    for (i, s) in plan.shots.iter().enumerate() {
        let (a, b) = (bounds[i], bounds[i + 1]);
        let frames = fr(b) - fr(a);
        if frames < 3 {
            return Err(CoreError::Validation(vec![ValidationIssue::new(
                format!("/shots/{i}/from_word"),
                format!(
                    "shot {i} is {:.0} ms long; give it at least 100 ms (start it on another word) or merge it",
                    (b - a) * 1000.0
                ),
            )]));
        }
        durs.push(frames as f64 / f64::from(FPS));
        let f = facts.get(&s.source).cloned().unwrap_or_default();
        let dur = frames as f64 / f64::from(FPS);
        let (seek, speed) = if f.still {
            (0.0, 1.0)
        } else {
            let (seek, speed, note) = pick_window(&f, s.at_s, dur);
            if let Some(n) = note {
                notes.push(format!("shot {i} ({} {:.1}s): {n}", s.source, s.at_s));
            }
            (seek, speed)
        };
        let (crop, band_h, wide) = crop_for(&f, active.get(i).copied().flatten(), s);
        shots.push(RShot {
            start_s: a,
            frames: frames as u32,
            source: Some(s.source.clone()),
            seek_s: (seek * 1000.0).round() / 1000.0,
            speed,
            crop,
            band_h,
            zoom: (1.0, 1.0),
            ease: 0,
            wide,
        });
    }
    if plan.loop_to_start {
        let frames = fr(end_s) - fr(picture_end);
        if frames >= 1 {
            durs.push(frames as f64 / f64::from(FPS));
            shots.push(RShot {
                start_s: picture_end,
                frames: frames as u32,
                source: None,
                seek_s: 0.0,
                speed: 1.0,
                crop: [0, 0, 0, 0],
                band_h: OUT_W,
                zoom: (1.0, 1.0),
                ease: 0,
                wide: false,
            });
        }
    }
    let zooms = zoom_plan(&durs, &mut rng);
    for (sh, (z, e)) in shots.iter_mut().zip(zooms) {
        sh.zoom = if sh.wide { (1.0, 1.04) } else { z };
        sh.ease = e;
    }
    // Frame 0 opens on a push-in from 1.0; the freeze zooms back to 1.0 so
    // its last frame is frame 0.
    if let Some(first) = shots.first_mut() {
        first.zoom = (1.0, if first.wide { 1.04 } else { 1.07 });
    }
    if plan.loop_to_start
        && let Some(last) = shots.last_mut()
        && last.source.is_none()
    {
        last.zoom = (1.0 + rng.range(0.05, 0.09), 1.0);
        last.ease = 1;
    }
    let cuts: Vec<f64> = shots.iter().skip(1).map(|s| s.start_s).collect();

    // Hits, swooshes, flashes.
    let hit_words = if plan.hits.is_empty() {
        let h = auto_hits(plan, words);
        if !h.is_empty() {
            notes.push(format!(
                "no hits given: picked words {h:?} (shot starts on coloured words)"
            ));
        }
        h
    } else {
        plan.hits.clone()
    };
    // Frame 0 always opens on a hit; word 0 and repeated words would
    // stack a second boom and shake on one already there.
    let mut hit_t: Vec<f64> = vec![0.0];
    let mut seen = vec![false; words.len()];
    for &w in &hit_words {
        if w != 0 && !std::mem::replace(&mut seen[w], true) {
            hit_t.push(ws(words, w));
        }
    }
    let swoosh_t: Vec<f64> = plan.swooshes.iter().map(|&w| ws(words, w)).collect();
    let flashes: Vec<f64> = plan.flashes.iter().map(|&w| ws(words, w)).collect();
    let mut cues = Vec::new();
    if sfx.hits > 0 {
        for (k, &t) in hit_t.iter().enumerate() {
            let g = if k == 0 {
                -8.5
            } else {
                -7.0 - rng.range(0.0, 1.2) as f32
            };
            cues.push(SfxCue {
                at_s: t,
                family: SfxFamily::Hit,
                variant: rng.below(sfx.hits),
                gain_db: (g * 10.0).round() / 10.0,
            });
        }
    }
    if sfx.swooshes > 0 {
        let mut last = usize::MAX;
        for &t in &swoosh_t {
            let mut v = rng.below(sfx.swooshes);
            if v == last && sfx.swooshes > 1 {
                v = (v + 1) % sfx.swooshes;
            }
            last = v;
            cues.push(SfxCue {
                at_s: t,
                family: SfxFamily::Swoosh,
                variant: v,
                gain_db: -9.0 + (rng.range(-1.0, 1.0) * 10.0).round() as f32 / 10.0,
            });
        }
    }
    let taken: Vec<f64> = hit_t.iter().chain(&swoosh_t).copied().collect();
    for (t, v, g) in whoosh_plan(&cuts, &taken, sfx.whooshes, 0.55, &mut rng) {
        cues.push(SfxCue {
            at_s: t,
            family: SfxFamily::Whoosh,
            variant: v,
            gain_db: -12.0 + g,
        });
    }
    cues.sort_by(|a, b| a.at_s.total_cmp(&b.at_s));
    if sfx.hits + sfx.swooshes + sfx.whooshes == 0 {
        notes.push("no sound effects: give `sfx_dir` with recorded boom*/k*/w* files".into());
    }
    let shakes = hit_t
        .iter()
        .map(|&t| {
            let w = rng.range(0.55, 1.0);
            Shake {
                at_s: t,
                amp_x: (10.0 + 14.0 * w).round(),
                amp_y: (14.0 + 18.0 * w).round(),
                dur_s: ((0.22 + 0.18 * w) * 100.0).round() / 100.0,
            }
        })
        .collect();

    let captions_ass = captions(plan, words, end_s, &shots);
    Ok(Narration {
        fps: FPS,
        end_s,
        shots,
        cuts,
        sfx: cues,
        shakes,
        flashes,
        captions_ass,
        notes,
    })
}

fn ass_ts(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        cs / 6000 % 60,
        cs / 100 % 60,
        cs % 100
    )
}

/// One caption event per word, popping in (two pop shapes so it never
/// looks stamped), coloured words from the plan, under wide shots when the
/// picture is letterboxed.
pub fn captions(plan: &NarratePlan, words: &[NarrWord], end_s: f64, shots: &[RShot]) -> String {
    const POP: &str =
        r"\fscx45\fscy45\blur4\t(0,80,\fscx118\fscy118\blur0)\t(80,150,\fscx100\fscy100)";
    const POP2: &str = r"\fscx70\fscy70\t(0,110,\fscx106\fscy106)\t(110,190,\fscx100\fscy100)";
    let colours: BTreeMap<String, &str> = plan
        .word_colors
        .iter()
        .map(|(k, c)| (caption_key(k), c.ass()))
        .collect();
    let wide: Vec<(f64, f64)> = shots
        .iter()
        .filter(|s| s.wide)
        .map(|s| (s.start_s, s.start_s + f64::from(s.frames) / 30.0))
        .collect();
    let mut ev = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let t = caption_key(&w.word);
        if t.is_empty() {
            continue;
        }
        let (s, e) = (w.start_ms as f64 / 1000.0, w.end_ms as f64 / 1000.0);
        let mut end = words
            .get(i + 1)
            .map_or(end_s, |n| n.start_ms as f64 / 1000.0)
            .min(end_s);
        if end - e > 0.30 {
            end = e + 0.2;
        }
        let pop = if i == 0 {
            r"\fs150"
        } else if i % 5 == 0 {
            POP2
        } else {
            POP
        };
        let n = t.chars().count();
        let size = if n >= 10 {
            r"\fs100"
        } else if n >= 8 {
            r"\fs112"
        } else {
            ""
        };
        let col = colours
            .get(&t)
            .map(|c| format!(r"\c{c}"))
            .unwrap_or_default();
        let y = if wide.iter().any(|&(a, b)| a - 0.02 <= s && s < b) {
            CAPTION_Y_WIDE
        } else {
            CAPTION_Y
        };
        let start = if i == 0 { 0.0 } else { s };
        ev.push(format!(
            "Dialogue: 2,{},{},W,,0,0,0,,{{\\pos(540,{y}){size}{pop}{col}}}{t}",
            ass_ts(start),
            ass_ts(end)
        ));
    }
    format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 1920\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: W,Arial Black,132,&H00FFFFFF,&H00FFFFFF,&H00000000,&H64000000,0,0,0,0,100,100,1,0,1,11,5,5,40,40,0,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Comment: 0,0:00:00.00,0:00:00.00,W,,0,0,0,,first-line guard\n{}\n",
        ev.join("\n")
    )
}

/// Severity of an edit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    /// Looks machine-made; fix before delivering.
    Fail,
    /// Worth a look.
    Warn,
    /// Passed.
    Ok,
}

/// One finding of [`check_edit`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditFinding {
    /// Severity.
    pub severity: Severity,
    /// Check name.
    pub check: String,
    /// What was measured.
    pub detail: String,
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len().max(1) as f64
}

/// Flags the patterns that make an edit look machine-made.
pub fn check_edit(n: &Narration) -> Vec<EditFinding> {
    let mut out = Vec::new();
    let mut push = |severity, check: &str, detail: String| {
        out.push(EditFinding {
            severity,
            check: check.into(),
            detail,
        });
    };
    let durs: Vec<f64> = n
        .shots
        .iter()
        .map(|s| f64::from(s.frames) / f64::from(n.fps))
        .collect();
    if durs.len() >= 6 {
        let m = mean(&durs);
        let sd = (durs.iter().map(|d| (d - m).powi(2)).sum::<f64>() / durs.len() as f64).sqrt();
        let cv = sd / m.max(1e-9);
        let detail = format!("{} shots, mean {m:.2}s, CV {cv:.2}", durs.len());
        let sev = if cv < 0.10 {
            Severity::Fail
        } else if cv < 0.18 {
            Severity::Warn
        } else {
            Severity::Ok
        };
        push(sev, "cut rhythm", detail);
        let longest = durs.iter().copied().fold(0.0, f64::max);
        if longest > 4.0 {
            push(
                Severity::Warn,
                "long hold",
                format!("one shot holds {longest:.1}s; split it on a word"),
            );
        }
    }
    let z: Vec<i8> = n
        .shots
        .iter()
        .map(|s| {
            if s.zoom.1 > s.zoom.0 + 1e-4 {
                1
            } else if s.zoom.1 < s.zoom.0 - 1e-4 {
                -1
            } else {
                0
            }
        })
        .collect();
    if z.len() >= 6 {
        let alt = z.windows(2).filter(|p| p[0] != 0 && p[1] == -p[0]).count() as f64
            / (z.len() - 1) as f64;
        push(
            if alt > 0.9 {
                Severity::Fail
            } else {
                Severity::Ok
            },
            "zoom pattern",
            format!("{:.0}% strict in/out alternation", alt * 100.0),
        );
    }
    if !n.sfx.is_empty() && !n.cuts.is_empty() {
        let cov = n
            .cuts
            .iter()
            .filter(|c| n.sfx.iter().any(|s| (s.at_s - **c).abs() < 0.12))
            .count() as f64
            / n.cuts.len() as f64;
        push(
            if cov > 0.85 {
                Severity::Warn
            } else {
                Severity::Ok
            },
            "SFX coverage",
            format!("{:.0}% of cuts carry a sound", cov * 100.0),
        );
        let span = (n.sfx.last().map_or(0.0, |s| s.at_s) - n.sfx[0].at_s).max(1.0);
        let dens = n.sfx.len() as f64 / span;
        if dens > 1.3 {
            push(
                Severity::Warn,
                "SFX density",
                format!("{dens:.2} effects per second (keep under 1.2)"),
            );
        }
    }
    if n.shakes.len() >= 3
        && n.shakes
            .windows(2)
            .all(|p| p[0].amp_x == p[1].amp_x && p[0].dur_s == p[1].dur_s)
    {
        push(
            Severity::Warn,
            "shake clone",
            "every shake has the same size".into(),
        );
    }
    if n.end_s > 34.0 {
        push(
            Severity::Warn,
            "length",
            format!(
                "{:.1}s: narrated Shorts that hold viewers are 28-31 s",
                n.end_s
            ),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(n: usize, step_ms: u64) -> Vec<NarrWord> {
        (0..n)
            .map(|i| NarrWord {
                word: format!("w{i}"),
                start_ms: i as u64 * step_ms + 100,
                end_ms: i as u64 * step_ms + step_ms - 40,
            })
            .collect()
    }

    fn plan(shot_words: &[usize]) -> NarratePlan {
        NarratePlan {
            voiceover: "vo.wav".into(),
            words: vec![],
            sources: BTreeMap::from([("T".into(), "t.mp4".into())]),
            shots: shot_words
                .iter()
                .map(|&w| NarrShot {
                    from_word: w,
                    source: "T".into(),
                    at_s: 10.0 + w as f64,
                    focus: None,
                    framing: Framing::Tight,
                    tightness: None,
                })
                .collect(),
            hits: vec![],
            swooshes: vec![],
            flashes: vec![],
            word_colors: BTreeMap::new(),
            bed: None,
            sfx_dir: None,
            loop_to_start: true,
            max_pause_ms: None,
            progress_bar: true,
            seed: 1,
        }
    }

    fn facts() -> BTreeMap<String, SourceFacts> {
        BTreeMap::from([(
            "T".into(),
            SourceFacts {
                width: 1920,
                height: 1080,
                duration_s: 120.0,
                scene_cuts: (1..60).map(|k| k as f64 * 2.0).collect(),
                still: false,
            },
        )])
    }

    #[test]
    fn shots_start_on_words_and_frames_add_up() {
        let w = words(40, 300);
        let p = plan(&[0, 3, 7, 12, 15, 21, 26, 30, 36]);
        let n = resolve(
            &p,
            &w,
            12.2,
            &facts(),
            &[],
            SfxCounts {
                hits: 1,
                swooshes: 2,
                whooshes: 9,
            },
        )
        .unwrap();
        assert_eq!(n.shots[1].start_s, 1.0); // word 3 starts at 3*0.3+0.1
        let total: u32 = n.shots.iter().map(|s| s.frames).sum();
        assert_eq!(i64::from(total), (n.end_s * 30.0).round() as i64);
        assert!(n.shots.last().unwrap().source.is_none());
        assert_eq!(n.shots.last().unwrap().zoom.1, 1.0);
        assert_eq!(n.shots[0].zoom.0, 1.0);
    }

    #[test]
    fn windows_never_cross_a_camera_change() {
        let f = &facts()["T"];
        let (seek, sp, _) = pick_window(f, 11.0, 1.5);
        assert_eq!(sp, 1.0);
        assert!(seek >= 10.04 && seek + 1.5 <= 11.96 + 1e-9);
        let (seek, sp, note) = pick_window(f, 11.0, 3.0);
        assert!((seek - 10.04).abs() < 1e-9 && sp < 1.0 && note.is_some());
    }

    #[test]
    fn crop_stays_inside_letterbox() {
        let f = &facts()["T"];
        let s = NarrShot {
            from_word: 0,
            source: "T".into(),
            at_s: 0.0,
            focus: Some([0.05, 0.09]),
            framing: Framing::Tight,
            tightness: None,
        };
        let (c, h, wide) = crop_for(f, Some([0, 140, 1920, 800]), &s);
        assert!(!wide && h == 1080);
        assert!(c[1] >= 140 && c[1] + c[3] <= 940 && c[0] == 0);
    }

    #[test]
    fn bad_plans_point_at_the_field() {
        let w = words(5, 300);
        let mut p = plan(&[1, 9]);
        p.shots[1].source = "Q".into();
        p.hits = vec![7];
        let v = validate(&p, &w);
        let paths: Vec<&str> = v.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"/shots/0/from_word"));
        assert!(paths.contains(&"/shots/1/from_word"));
        assert!(paths.contains(&"/shots/1/source"));
        assert!(paths.contains(&"/hits/0"));
    }

    #[test]
    fn edit_reads_as_hand_made() {
        let w = words(60, 330);
        let p = plan(&[0, 2, 5, 9, 11, 16, 19, 24, 28, 31, 37, 40, 46, 50, 55]);
        let n = resolve(
            &p,
            &w,
            20.0,
            &facts(),
            &[],
            SfxCounts {
                hits: 1,
                swooshes: 2,
                whooshes: 9,
            },
        )
        .unwrap();
        let f = check_edit(&n);
        assert!(f.iter().all(|x| x.severity != Severity::Fail), "{f:?}");
        let cov = f.iter().find(|x| x.check == "SFX coverage").unwrap();
        assert_eq!(cov.severity, Severity::Ok);
    }

    #[test]
    fn captions_colour_and_guard_first_line() {
        let w = vec![
            NarrWord {
                word: "Persona".into(),
                start_ms: 0,
                end_ms: 400,
            },
            NarrWord {
                word: "Reload,".into(),
                start_ms: 420,
                end_ms: 900,
            },
        ];
        let mut p = plan(&[0]);
        p.word_colors.insert("reload".into(), AccentColor::Red);
        let doc = captions(&p, &w, 1.2, &[]);
        assert!(doc.contains("Comment: 0,0:00:00.00"));
        assert!(doc.contains(r"\c&H3030FF&}RELOAD"));
        assert!(doc.contains(r"\fs150"));
    }

    #[test]
    fn a_plan_without_shots_is_rejected_up_front() {
        let w = words(5, 300);
        let p = plan(&[]);
        let v = validate(&p, &w);
        assert!(v.iter().any(|i| i.path == "/shots"), "{v:?}");
        let c = SfxCounts::default();
        assert!(matches!(
            resolve(&p, &w, 2.0, &facts(), &[], c),
            Err(CoreError::Validation(_))
        ));
    }

    #[test]
    fn word_zero_and_repeated_hits_do_not_stack_on_one_beat() {
        let w = words(40, 300);
        let mut p = plan(&[0, 3, 7, 12, 15, 21, 26, 30, 36]);
        p.hits = vec![0, 12, 12, 26];
        let c = SfxCounts {
            hits: 2,
            swooshes: 0,
            whooshes: 0,
        };
        let n = resolve(&p, &w, 12.2, &facts(), &[], c).unwrap();
        let mut at: Vec<f64> = n.shakes.iter().map(|k| k.at_s).collect();
        at.sort_by(f64::total_cmp);
        assert_eq!(at, vec![0.0, ws(&w, 12), ws(&w, 26)]);
        let hits = n.sfx.iter().filter(|c| c.family == SfxFamily::Hit).count();
        assert_eq!(hits, 3);
    }

    #[test]
    fn same_seed_same_edit() {
        let w = words(40, 300);
        let p = plan(&[0, 3, 7, 12, 15, 21, 26, 30, 36]);
        let c = SfxCounts {
            hits: 1,
            swooshes: 2,
            whooshes: 9,
        };
        let a = resolve(&p, &w, 12.2, &facts(), &[], c).unwrap();
        let b = resolve(&p, &w, 12.2, &facts(), &[], c).unwrap();
        assert_eq!(a, b);
    }
}
