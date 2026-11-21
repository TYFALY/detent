//! Ranking candidate short-form moments in a long recording.
//!
//! [`find_moments`] scores every window that starts and ends on a clean
//! sentence or pause boundary and returns the best non-overlapping ones, so a
//! model can judge twenty candidates instead of reading a two-hour transcript.
//! It is deterministic and uses only telemetry already in the [`MediaIndex`].
//!
//! Each raw signal is converted to its percentile among all candidate windows
//! of the same file, so the weights mean the same thing on a quiet podcast and
//! on a screaming gameplay stream.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::index::MediaIndex;

/// What to look for. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MomentQuery {
    /// Number of moments to return (default 10, at most 50).
    #[serde(default)]
    pub count: Option<usize>,
    /// Shortest moment in milliseconds (default 15000, at least 3000).
    #[serde(default)]
    pub min_ms: Option<u64>,
    /// Longest moment in milliseconds (default 60000, at most 180000).
    #[serde(default)]
    pub max_ms: Option<u64>,
    /// Preferred length in milliseconds (default: 40% of the way from min to max).
    #[serde(default)]
    pub target_ms: Option<u64>,
    /// Only moments that mention at least one of these words or phrases
    /// (case-insensitive) are ranked first; matches raise the score.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Only search inside this `[start_ms, end_ms)` range.
    #[serde(default)]
    pub within_ms: Option<(u64, u64)>,
    /// Ranges already used (for example by an earlier call): moments that
    /// overlap them are skipped.
    #[serde(default)]
    pub exclude_ms: Vec<(u64, u64)>,
}

/// Per-signal percentiles (0 = weakest window in this file, 1 = strongest).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MomentSignals {
    /// Vocal energy: spectral flux and loudness over the whole window.
    pub energy: f32,
    /// Density and strength of excitement peaks.
    pub peaks: f32,
    /// How strong the first seconds are (delivery and wording).
    pub hook: f32,
    /// A climax in the last 40% of the window that ends on a full sentence.
    pub payoff: f32,
    /// How much of the window is speech rather than dead air.
    pub speech: f32,
    /// Loud sound with no words over it: laughs, shouts, screams.
    pub reaction: f32,
    /// Picture variety (shot changes).
    pub visual: f32,
}

/// One ranked candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Moment {
    /// 1 = best.
    pub rank: usize,
    /// Start in milliseconds (a sentence or pause boundary).
    pub start_ms: u64,
    /// End in milliseconds (a sentence or pause boundary).
    pub end_ms: u64,
    /// Overall score in `[0, 1]`.
    pub score: f32,
    /// Suggested `hook_score` for the EDL clip.
    pub hook_score: f32,
    /// The first sentence of the window.
    pub opening_line: String,
    /// What is said (long windows are shortened in the middle with `…`).
    pub text: String,
    /// Signal percentiles behind the score.
    pub signals: MomentSignals,
    /// Plain reasons for the rank and caveats to check.
    pub why: Vec<String>,
}

/// Result of [`find_moments`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MomentsReport {
    /// Best moments first, never overlapping each other.
    pub moments: Vec<Moment>,
    /// How many windows were scored.
    pub candidates_scored: usize,
    /// False when the index has no transcript (boundaries come from pauses
    /// and the wording signals are neutral).
    pub has_transcript: bool,
    /// Anything that limited the search.
    pub notes: Vec<String>,
}

const WEIGHTS: [f32; 7] = [0.22, 0.17, 0.22, 0.12, 0.14, 0.08, 0.05];
const HOOK_WINDOW_MS: u64 = 3_000;
const MIN_BOUNDARY_GAP_MS: u64 = 250;
const PIECE_MS: u64 = 5_000;
const TEXT_HEAD_WORDS: usize = 110;
const TEXT_TAIL_WORDS: usize = 25;

const HOOK_WORDS: &[&str] = &[
    "never",
    "always",
    "secret",
    "worst",
    "best",
    "why",
    "how",
    "nobody",
    "everyone",
    "everybody",
    "stop",
    "mistake",
    "wrong",
    "insane",
    "crazy",
    "actually",
    "truth",
    "literally",
    "biggest",
    "only",
    "can't",
    "won't",
    "don't",
    "impossible",
    "unbelievable",
    "craziest",
    "rule",
    "hate",
    "money",
    "free",
    "broke",
    "ever",
    "wait",
    "imagine",
    "listen",
    "honestly",
    "problem",
    "shocking",
    "lied",
    "fake",
];
const WEAK_OPENERS: &[&str] = &[
    "so", "um", "uh", "and", "but", "yeah", "like", "okay", "ok", "anyway", "well", "also",
    "because", "or", "then", "mm", "hmm", "right",
];
const CONTEXT_OPENERS: &[&str] = &[
    "that", "it", "he", "she", "they", "which", "those", "him", "them",
];
/// "…, okay?" is a tag, not a question that hooks.
const QUESTION_TAGS: &[&str] = &["okay", "ok", "right", "yeah", "huh", "no", "eh"];

/// A sentence- or pause-delimited span of the source.
#[derive(Debug, Clone, Copy)]
struct Unit {
    start_ms: u64,
    end_ms: u64,
    /// Transcript words `[w0, w1)`.
    w0: usize,
    w1: usize,
}

struct Raw {
    start_ms: u64,
    end_ms: u64,
    w0: usize,
    w1: usize,
    sig: [f32; 7],
    hook_flags: HookFlags,
    keyword_hits: usize,
    lag_ms: u64,
}

#[derive(Clone, Copy, Default)]
struct HookFlags {
    question: bool,
    hook_word: bool,
    number: bool,
    weak_opener: bool,
    context_opener: bool,
}

/// Ranks the best non-overlapping moments of `index` for `query`.
pub fn find_moments(index: &MediaIndex, query: &MomentQuery) -> MomentsReport {
    let mut notes = Vec::new();
    let count = query.count.unwrap_or(10).clamp(1, 50);
    let min_ms = query.min_ms.unwrap_or(15_000).clamp(3_000, 180_000);
    let max_ms = query.max_ms.unwrap_or(60_000).clamp(min_ms, 180_000);
    let target_ms = query
        .target_ms
        .unwrap_or(min_ms + (max_ms - min_ms) * 2 / 5)
        .clamp(min_ms, max_ms);
    let duration = index.source.duration_ms;
    let (lo, hi) = query
        .within_ms
        .map_or((0, duration), |(a, b)| (a.min(duration), b.min(duration)));
    let has_transcript = !index.transcript.is_empty();
    if !has_transcript {
        notes.push(
            "no transcript: boundaries come from pauses and the wording signals are neutral; \
             attach one for much better picks"
                .into(),
        );
    }
    if hi.saturating_sub(lo) < min_ms {
        notes.push(format!(
            "the search range is shorter than min_ms ({min_ms} ms): nothing to rank"
        ));
        return MomentsReport {
            moments: Vec::new(),
            candidates_scored: 0,
            has_transcript,
            notes,
        };
    }

    let units: Vec<Unit> = if has_transcript {
        transcript_units(index)
    } else {
        pause_units(index)
    }
    .into_iter()
    .filter(|u| u.start_ms >= lo && u.end_ms <= hi)
    .collect();

    let feats = Features::new(index);
    let keywords: Vec<String> = query
        .keywords
        .iter()
        .map(|k| normalize_phrase(k))
        .filter(|k| !k.is_empty())
        .collect();
    let norm_words: Vec<String> = index.transcript.iter().map(|w| norm(&w.word)).collect();

    let mut raws = Vec::new();
    for (i, a) in units.iter().enumerate() {
        for b in &units[i..] {
            let len = b.end_ms.saturating_sub(a.start_ms);
            if len < min_ms {
                continue;
            }
            if len > max_ms {
                break;
            }
            if overlaps_any(a.start_ms, b.end_ms, &query.exclude_ms) {
                continue;
            }
            raws.push(feats.score(index, &norm_words, &keywords, a, b));
        }
    }
    let candidates_scored = raws.len();
    if raws.is_empty() {
        notes.push(format!(
            "no window between {min_ms} and {max_ms} ms starts and ends on a clean boundary; \
             try a wider min_ms..max_ms"
        ));
        return MomentsReport {
            moments: Vec::new(),
            candidates_scored,
            has_transcript,
            notes,
        };
    }

    // Percentile-normalise each signal across all candidates.
    let mut pct = vec![[0.0_f32; 7]; raws.len()];
    for s in 0..7 {
        let vals: Vec<f32> = raws.iter().map(|r| r.sig[s]).collect();
        for (row, p) in pct.iter_mut().zip(percentiles(&vals)) {
            row[s] = p;
        }
    }
    let any_keyword_hit = raws.iter().any(|r| r.keyword_hits > 0);
    if !keywords.is_empty() && !any_keyword_hit {
        notes.push("none of the keywords is said in the searched range".into());
    }
    let mut scored: Vec<(f32, usize)> = raws
        .iter()
        .zip(&pct)
        .enumerate()
        .map(|(k, (r, p))| {
            let base: f32 = p.iter().zip(WEIGHTS).map(|(v, w)| v * w).sum();
            let len = (r.end_ms - r.start_ms) as f32;
            let spread = ((max_ms - min_ms) as f32 / 2.0).max(5_000.0);
            let dev = (len - target_ms as f32) / spread;
            let length_factor = 0.85 + 0.15 * (-dev * dev).exp();
            let lag_factor = 1.0 - (r.lag_ms as f32 / len).min(0.5);
            let mut s = base * length_factor * lag_factor;
            if !keywords.is_empty() && any_keyword_hit {
                s = if r.keyword_hits == 0 {
                    s * 0.5
                } else {
                    (s + 0.08 * r.keyword_hits.min(3) as f32).min(1.0)
                };
            }
            (s, k)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(raws[a.1].start_ms.cmp(&raws[b.1].start_ms))
            .then(raws[a.1].end_ms.cmp(&raws[b.1].end_ms))
    });

    let mut chosen: Vec<(f32, usize)> = Vec::new();
    for &(s, k) in &scored {
        if chosen.len() == count {
            break;
        }
        let r = &raws[k];
        if chosen
            .iter()
            .any(|&(_, c)| r.start_ms < raws[c].end_ms && raws[c].start_ms < r.end_ms)
        {
            continue;
        }
        chosen.push((s, k));
    }
    if chosen.len() < count {
        notes.push(format!(
            "only {} non-overlapping moment(s) fit the range and length limits",
            chosen.len()
        ));
    }

    let moments = chosen
        .into_iter()
        .enumerate()
        .map(|(rank, (score, k))| {
            let r = &raws[k];
            let p = pct[k];
            Moment {
                rank: rank + 1,
                start_ms: r.start_ms,
                end_ms: r.end_ms,
                score: round2(score),
                hook_score: round2(0.35 + 0.6 * p[2]),
                opening_line: opening_line(index, r),
                text: window_text(index, r.w0, r.w1),
                signals: MomentSignals {
                    energy: round2(p[0]),
                    peaks: round2(p[1]),
                    hook: round2(p[2]),
                    payoff: round2(p[3]),
                    speech: round2(p[4]),
                    reaction: round2(p[5]),
                    visual: round2(p[6]),
                },
                why: reasons(r, &p, has_transcript, &keywords),
            }
        })
        .collect();
    MomentsReport {
        moments,
        candidates_scored,
        has_transcript,
        notes,
    }
}

fn overlaps_any(s: u64, e: u64, ranges: &[(u64, u64)]) -> bool {
    ranges.iter().any(|&(x, y)| s < y && x < e)
}

/// Sentences and pause-delimited phrases. Only boundaries with a real gap or a
/// sentence end are kept, so a window never starts or ends mid-thought.
fn transcript_units(index: &MediaIndex) -> Vec<Unit> {
    let words = &index.transcript;
    let mut units = Vec::new();
    let mut start = 0_usize;
    for i in 0..words.len() {
        let last = i + 1 == words.len();
        let gap = if last {
            u64::MAX
        } else {
            words[i + 1].start_ms.saturating_sub(words[i].end_ms)
        };
        if last || gap >= MIN_BOUNDARY_GAP_MS || ends_sentence(&words[i].word) {
            units.push(Unit {
                start_ms: words[start].start_ms,
                end_ms: words[i].end_ms,
                w0: start,
                w1: i + 1,
            });
            start = i + 1;
        }
    }
    units
}

/// Speech runs between pauses (no transcript).
fn pause_units(index: &MediaIndex) -> Vec<Unit> {
    let duration = index.source.duration_ms;
    let mut edges = vec![0_u64];
    for p in &index.audio.pauses {
        if p.end_ms - p.start_ms >= MIN_BOUNDARY_GAP_MS {
            edges.push(p.start_ms);
            edges.push(p.end_ms);
        }
    }
    edges.push(duration);
    // Continuous sound (music, gameplay) has no pauses to cut on: split long
    // runs into ~5 s pieces so there is still something to rank; the solver
    // snaps the final cut points anyway.
    let mut units = Vec::new();
    for &[s, e] in edges.as_chunks::<2>().0.iter().filter(|c| c[1] > c[0]) {
        let pieces = ((e - s) / PIECE_MS).max(1);
        let step = (e - s) / pieces;
        for k in 0..pieces {
            units.push(Unit {
                start_ms: s + k * step,
                end_ms: if k + 1 == pieces {
                    e
                } else {
                    s + (k + 1) * step
                },
                w0: 0,
                w1: 0,
            });
        }
    }
    units
}

fn ends_sentence(w: &str) -> bool {
    w.trim()
        .trim_end_matches(['"', '\'', ')'])
        .ends_with(['.', '?', '!'])
}

fn norm(w: &str) -> String {
    w.trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
        .to_lowercase()
        .replace('\u{2019}', "'")
}

fn normalize_phrase(p: &str) -> String {
    p.split_whitespace().map(norm).collect::<Vec<_>>().join(" ")
}

/// Per-hop prefix sums over the audio telemetry.
struct Features {
    hop: u64,
    /// Excitement curve prefix sum (active hops only).
    curve: Vec<f64>,
    /// Active (non-floor) hop count prefix sum.
    active: Vec<u32>,
    /// Loud hops with no word over them.
    reaction: Vec<u32>,
    /// Hops inside pauses (used without a transcript).
    quiet: Vec<u32>,
    /// Word duration prefix sum (ms).
    word_ms: Vec<u64>,
}

impl Features {
    fn new(index: &MediaIndex) -> Self {
        let a = &index.audio;
        let hop = u64::from(a.hop_ms.max(1));
        let n = a.rms_dbfs.len().min(a.flux.len());
        let gate = a.noise_floor_dbfs + 6.0;
        let act: Vec<bool> = (0..n).map(|i| a.rms_dbfs[i] > gate).collect();
        let (fm, fs) = mean_std((0..n).filter(|&i| act[i]).map(|i| a.flux[i]));
        let (rm, rs) = mean_std((0..n).filter(|&i| act[i]).map(|i| a.rms_dbfs[i]));
        let mut curve = vec![0.0_f64; n + 1];
        let mut active = vec![0_u32; n + 1];
        for i in 0..n {
            let v = if act[i] {
                let fz = (a.flux[i] - fm) / fs.max(1e-6);
                let rz = (a.rms_dbfs[i] - rm) / rs.max(1e-6);
                f64::from((fz + 0.5 * rz).clamp(-3.0, 5.0))
            } else {
                0.0
            };
            curve[i + 1] = curve[i] + v;
            active[i + 1] = active[i] + u32::from(act[i]);
        }

        let mut covered = vec![false; n];
        for w in &index.transcript {
            let s = (w.start_ms.saturating_sub(60) / hop) as usize;
            let e = ((w.end_ms + 60) / hop) as usize;
            for c in covered.iter_mut().take(e.min(n)).skip(s) {
                *c = true;
            }
        }
        let loud = a.speech_level_dbfs + 4.0;
        let use_reaction = !index.transcript.is_empty();
        let mut reaction = vec![0_u32; n + 1];
        for i in 0..n {
            let r = use_reaction && !covered[i] && a.rms_dbfs[i] > loud;
            reaction[i + 1] = reaction[i] + u32::from(r);
        }

        let mut in_pause = vec![false; n];
        for p in &a.pauses {
            let s = (p.start_ms / hop) as usize;
            let e = (p.end_ms / hop) as usize;
            for c in in_pause.iter_mut().take(e.min(n)).skip(s) {
                *c = true;
            }
        }
        let mut quiet = vec![0_u32; n + 1];
        for i in 0..n {
            quiet[i + 1] = quiet[i] + u32::from(in_pause[i]);
        }

        let mut word_ms = vec![0_u64; index.transcript.len() + 1];
        for (i, w) in index.transcript.iter().enumerate() {
            word_ms[i + 1] = word_ms[i] + w.end_ms.saturating_sub(w.start_ms);
        }
        Self {
            hop,
            curve,
            active,
            reaction,
            quiet,
            word_ms,
        }
    }

    fn hops(&self, s_ms: u64, e_ms: u64) -> (usize, usize) {
        let n = self.curve.len() - 1;
        let s = ((s_ms / self.hop) as usize).min(n);
        let e = ((e_ms / self.hop) as usize).clamp(s, n);
        (s, e)
    }

    fn mean_curve(&self, s_ms: u64, e_ms: u64) -> f32 {
        let (s, e) = self.hops(s_ms, e_ms);
        let act = self.active[e] - self.active[s];
        if act == 0 {
            return -3.0;
        }
        // Silent hops count as the floor, so dead air lowers energy.
        let total = (e - s).max(1) as f64;
        let sum = self.curve[e] - self.curve[s] - 1.0 * (total - f64::from(act));
        (sum / total) as f32
    }

    fn score(
        &self,
        index: &MediaIndex,
        norm_words: &[String],
        keywords: &[String],
        a: &Unit,
        b: &Unit,
    ) -> Raw {
        let (s, e) = (a.start_ms, b.end_ms);
        let len = (e - s).max(1);
        let len_s = len as f32 / 1000.0;
        let (w0, w1) = (a.w0, b.w1);
        let has_words = w1 > w0;

        let energy = self.mean_curve(s, e);

        let peaks = &index.audio.peaks;
        let p0 = peaks.partition_point(|p| p.t_ms < s);
        let p1 = peaks.partition_point(|p| p.t_ms < e);
        let in_win = &peaks[p0..p1];
        let peak_sum: f32 = in_win.iter().map(|p| p.score.max(0.0)).sum();
        let peak_density = peak_sum / len_s;

        // Hook: delivery in the first seconds plus wording of the first sentence.
        let hook_end = (s + HOOK_WINDOW_MS).min(e);
        let mut hook = self.mean_curve(s, hook_end);
        let mut flags = HookFlags::default();
        if has_words {
            let mut j = w0;
            while j < w1 && index.transcript[j].start_ms < s + 4_000 {
                let w = &norm_words[j];
                if j == w0 {
                    flags.weak_opener = WEAK_OPENERS.contains(&w.as_str());
                    flags.context_opener = CONTEXT_OPENERS.contains(&w.as_str());
                }
                flags.hook_word |= HOOK_WORDS.contains(&w.as_str());
                flags.number |= w.chars().any(|c| c.is_ascii_digit());
                let raw = index.transcript[j].word.trim();
                if raw.ends_with('?') && !QUESTION_TAGS.contains(&w.as_str()) {
                    flags.question = true;
                }
                if ends_sentence(raw) {
                    break;
                }
                j += 1;
            }
            hook += 0.6 * f32::from(u8::from(flags.question))
                + 0.4 * f32::from(u8::from(flags.hook_word))
                + 0.25 * f32::from(u8::from(flags.number))
                - 0.6 * f32::from(u8::from(flags.weak_opener))
                - 0.35 * f32::from(u8::from(flags.context_opener));
        }

        // Payoff: the strongest peak in the last 40% against the window's mean.
        let tail = s + len * 3 / 5;
        let tail_max = in_win
            .iter()
            .filter(|p| p.t_ms >= tail)
            .map(|p| p.score)
            .fold(0.0_f32, f32::max);
        let mean_peak = if in_win.is_empty() {
            0.0
        } else {
            peak_sum / in_win.len() as f32
        };
        let mut payoff = tail_max - 0.5 * mean_peak;
        if has_words && ends_sentence(&index.transcript[w1 - 1].word) {
            payoff += 0.5;
        }

        let speech = if has_words {
            (self.word_ms[w1] - self.word_ms[w0]) as f32 / len as f32
        } else {
            let (hs, he) = self.hops(s, e);
            1.0 - (self.quiet[he] - self.quiet[hs]) as f32 / (he - hs).max(1) as f32
        };

        let (hs, he) = self.hops(s, e);
        let reaction =
            (self.reaction[he] - self.reaction[hs]) as f32 * self.hop as f32 / len as f32;

        let shots = &index.visual.shots;
        let shot_count =
            shots.partition_point(|x| x.t_ms < e) - shots.partition_point(|x| x.t_ms < s);
        let visual = (shot_count as f32 / len_s * 10.0).min(3.0);

        let keyword_hits = if keywords.is_empty() || !has_words {
            0
        } else {
            let text = norm_words[w0..w1].join(" ");
            let padded = format!(" {text} ");
            keywords
                .iter()
                .filter(|k| padded.contains(&format!(" {k} ")))
                .count()
        };

        let lag_ms = index
            .visual
            .freezes
            .iter()
            .filter(|f| !f.still)
            .map(|f| f.end_ms.min(e).saturating_sub(f.start_ms.max(s)))
            .sum();

        Raw {
            start_ms: s,
            end_ms: e,
            w0,
            w1,
            sig: [energy, peak_density, hook, payoff, speech, reaction, visual],
            hook_flags: flags,
            keyword_hits,
            lag_ms,
        }
    }
}

fn mean_std(it: impl Iterator<Item = f32>) -> (f32, f32) {
    let (mut n, mut sum, mut sq) = (0_u64, 0.0_f64, 0.0_f64);
    for x in it {
        n += 1;
        sum += f64::from(x);
        sq += f64::from(x) * f64::from(x);
    }
    if n == 0 {
        return (0.0, 1.0);
    }
    let mean = sum / n as f64;
    let var = (sq / n as f64 - mean * mean).max(0.0);
    (mean as f32, var.sqrt() as f32)
}

/// Mid-rank percentiles in `[0, 1]`; ties share a rank, so a constant signal
/// gives every window 0.5.
fn percentiles(vals: &[f32]) -> Vec<f32> {
    let n = vals.len();
    if n == 1 {
        return vec![0.5];
    }
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&a, &b| vals[a].total_cmp(&vals[b]));
    let mut out = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && vals[idx[j + 1]] == vals[idx[i]] {
            j += 1;
        }
        let mid = (i + j) as f32 / 2.0 / (n - 1) as f32;
        for &k in &idx[i..=j] {
            out[k] = mid;
        }
        i = j + 1;
    }
    out
}

fn opening_line(index: &MediaIndex, r: &Raw) -> String {
    let mut out = Vec::new();
    for w in &index.transcript[r.w0..r.w1] {
        out.push(w.word.trim());
        if ends_sentence(&w.word) || out.len() >= 30 {
            break;
        }
    }
    out.join(" ")
}

fn window_text(index: &MediaIndex, w0: usize, w1: usize) -> String {
    let words: Vec<&str> = index.transcript[w0..w1]
        .iter()
        .map(|w| w.word.trim())
        .collect();
    if words.len() <= TEXT_HEAD_WORDS + TEXT_TAIL_WORDS {
        return words.join(" ");
    }
    format!(
        "{} … {}",
        words[..TEXT_HEAD_WORDS].join(" "),
        words[words.len() - TEXT_TAIL_WORDS..].join(" ")
    )
}

fn reasons(r: &Raw, p: &[f32; 7], has_transcript: bool, keywords: &[String]) -> Vec<String> {
    let mut why = Vec::new();
    let top = |v: f32| format!("top {}%", ((1.0 - v) * 100.0).round().max(1.0));
    if p[0] >= 0.8 {
        why.push(format!("animated, loud delivery ({})", top(p[0])));
    }
    if p[1] >= 0.8 {
        why.push(format!("many emphasis peaks ({})", top(p[1])));
    }
    if r.hook_flags.question {
        why.push("opens with a question".into());
    }
    if r.hook_flags.hook_word || r.hook_flags.number {
        why.push("hook wording in the first line".into());
    }
    if p[2] >= 0.8 && !r.hook_flags.question {
        why.push(format!("strong first 3 seconds ({})", top(p[2])));
    }
    if p[3] >= 0.75 {
        why.push("builds to a peak near the end".into());
    }
    if has_transcript && p[5] >= 0.85 && r.sig[5] > 0.02 {
        why.push("loud reactions with no words (laughs, shouts)".into());
    }
    if p[4] >= 0.8 {
        why.push("dense speech, little dead air".into());
    }
    if !keywords.is_empty() && r.keyword_hits > 0 {
        why.push(format!("mentions {} of the keywords", r.keyword_hits));
    }
    if why.is_empty() {
        why.push("solid all-round; no single standout signal".into());
    }
    if r.hook_flags.weak_opener {
        why.push(
            "check: opens on a filler or conjunction; consider starting one sentence later".into(),
        );
    }
    if r.hook_flags.context_opener {
        why.push(
            "check: first word refers back (\"that\", \"it\"…); it may need earlier context".into(),
        );
    }
    if p[4] <= 0.2 {
        why.push("check: a lot of dead air; use `tighten`".into());
    }
    if r.lag_ms > 0 {
        why.push(format!(
            "{} ms of stream lag will be cut by the solver",
            r.lag_ms
        ));
    }
    why
}

fn round2(x: f32) -> f32 {
    (x * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{ExcitementPeak, WordToken};
    use crate::testkit::synthetic_index;

    fn word(w: &str, s: u64, e: u64) -> WordToken {
        WordToken {
            word: w.into(),
            start_ms: s,
            end_ms: e,
            confidence: 0.9,
        }
    }

    #[test]
    fn moments_are_disjoint_ranked_and_within_limits() {
        let idx = synthetic_index(600_000, 7);
        let q = MomentQuery {
            count: Some(8),
            min_ms: Some(15_000),
            max_ms: Some(45_000),
            ..MomentQuery::default()
        };
        let r = find_moments(&idx, &q);
        assert!(r.has_transcript);
        assert_eq!(r.moments.len(), 8);
        assert!(r.candidates_scored > 100);
        for (i, m) in r.moments.iter().enumerate() {
            assert_eq!(m.rank, i + 1);
            let len = m.end_ms - m.start_ms;
            assert!((15_000..=45_000).contains(&len), "{len}");
            assert!((0.0..=1.0).contains(&m.score));
            if i > 0 {
                assert!(r.moments[i - 1].score >= m.score);
            }
            for o in &r.moments[..i] {
                assert!(m.end_ms <= o.start_ms || o.end_ms <= m.start_ms);
            }
            assert!(!m.text.is_empty() && !m.why.is_empty());
        }
    }

    #[test]
    fn boundaries_fall_on_word_edges() {
        let idx = synthetic_index(300_000, 3);
        let r = find_moments(&idx, &MomentQuery::default());
        for m in &r.moments {
            assert!(idx.transcript.iter().any(|w| w.start_ms == m.start_ms));
            assert!(idx.transcript.iter().any(|w| w.end_ms == m.end_ms));
        }
    }

    #[test]
    fn is_deterministic() {
        let idx = synthetic_index(400_000, 11);
        let q = MomentQuery::default();
        assert_eq!(find_moments(&idx, &q), find_moments(&idx, &q));
    }

    #[test]
    fn excitement_pulls_the_top_moment() {
        let mut idx = synthetic_index(600_000, 5);
        // Flatten peaks, then add a burst of strong ones around 400 s.
        for p in &mut idx.audio.peaks {
            p.score = 1.6;
        }
        idx.audio.peaks.extend((0..20).map(|k| ExcitementPeak {
            t_ms: 400_000 + k * 1_000,
            score: 6.0,
        }));
        idx.audio.peaks.sort_by_key(|p| p.t_ms);
        for i in 40_000..42_000 {
            idx.audio.flux[i] = 0.2;
            idx.audio.rms_dbfs[i] = -14.0;
        }
        let r = find_moments(&idx, &MomentQuery::default());
        let top = &r.moments[0];
        assert!(top.start_ms < 420_000 && top.end_ms > 400_000, "{top:?}");
    }

    #[test]
    fn keywords_rank_matching_windows_first() {
        let mut idx = synthetic_index(300_000, 9);
        let i = idx
            .transcript
            .iter()
            .position(|w| w.start_ms > 200_000)
            .unwrap();
        idx.transcript[i].word = "Bitcoin".into();
        let q = MomentQuery {
            keywords: vec!["bitcoin".into()],
            ..MomentQuery::default()
        };
        let r = find_moments(&idx, &q);
        let t = idx.transcript[i].start_ms;
        assert!(r.moments[0].start_ms <= t && t < r.moments[0].end_ms);
        assert!(r.moments[0].why.iter().any(|w| w.contains("keywords")));
    }

    #[test]
    fn exclude_and_within_are_respected() {
        let idx = synthetic_index(600_000, 2);
        let q = MomentQuery {
            within_ms: Some((100_000, 400_000)),
            exclude_ms: vec![(150_000, 250_000)],
            ..MomentQuery::default()
        };
        let r = find_moments(&idx, &q);
        assert!(!r.moments.is_empty());
        for m in &r.moments {
            assert!(m.start_ms >= 100_000 && m.end_ms <= 400_000);
            assert!(m.end_ms <= 150_000 || m.start_ms >= 250_000);
        }
    }

    #[test]
    fn hook_wording_is_detected() {
        let mut idx = synthetic_index(120_000, 1);
        idx.transcript = vec![
            word("Why", 1_000, 1_200),
            word("does", 1_250, 1_400),
            word("nobody", 1_450, 1_800),
            word("know", 1_850, 2_000),
            word("this?", 2_050, 2_400),
        ];
        let mut t = 3_000;
        for k in 0..60 {
            let w = if k % 8 == 7 { "done." } else { "words" };
            idx.transcript.push(word(w, t, t + 300));
            t += 400 + if k % 8 == 7 { 400 } else { 0 };
        }
        let r = find_moments(&idx, &MomentQuery::default());
        let first = r.moments.iter().find(|m| m.start_ms == 1_000).unwrap();
        assert!(first.why.iter().any(|w| w.contains("question")));
        assert!(first.opening_line.starts_with("Why does nobody"));
    }

    #[test]
    fn works_without_transcript_or_audio() {
        let mut idx = synthetic_index(200_000, 4);
        idx.transcript.clear();
        let r = find_moments(&idx, &MomentQuery::default());
        assert!(!r.has_transcript);
        assert!(!r.moments.is_empty());
        assert!(r.notes.iter().any(|n| n.contains("no transcript")));

        idx.audio.rms_dbfs.clear();
        idx.audio.flux.clear();
        idx.audio.pauses.clear();
        idx.audio.peaks.clear();
        let r = find_moments(&idx, &MomentQuery::default());
        assert!(
            !r.moments.is_empty(),
            "continuous files are split into pieces"
        );
    }

    #[test]
    fn short_range_returns_note() {
        let idx = synthetic_index(10_000, 4);
        let r = find_moments(&idx, &MomentQuery::default());
        assert!(r.moments.is_empty());
        assert!(!r.notes.is_empty());
    }

    #[test]
    fn percentiles_handle_ties() {
        assert_eq!(percentiles(&[1.0, 1.0, 1.0]), vec![0.5, 0.5, 0.5]);
        assert_eq!(percentiles(&[3.0, 1.0, 2.0]), vec![1.0, 0.0, 0.5]);
    }
}
