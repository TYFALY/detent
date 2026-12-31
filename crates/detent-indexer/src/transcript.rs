//! Speech-to-text adapters.
//!
//! [`Transcriber`] is a streaming interface: PCM is pushed as it is decoded
//! and recognisers process bounded windows, so a two-hour file never sits in
//! memory. [`PauseChunker`] splits the stream at the quietest point near a
//! window boundary so words are not cut in half between windows.

use std::path::Path;

use detent_core::index::WordToken;
use serde::Deserialize;

use crate::error::{IndexError, Result};

/// Streaming speech recogniser over 16 kHz mono audio.
pub trait Transcriber: Send {
    /// Pushes the next block of samples.
    fn push(&mut self, samples: &[f32]) -> Result<()>;
    /// Flushes and returns all words sorted by start time.
    fn finish(&mut self) -> Result<Vec<WordToken>>;
    /// Whether word times should be re-timed against acoustic pauses
    /// (true for raw whisper output, false for force-aligned imports).
    fn needs_alignment(&self) -> bool {
        false
    }
}

/// Produces no words (indexing without ASR).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTranscript;

impl Transcriber for NoTranscript {
    fn push(&mut self, _samples: &[f32]) -> Result<()> {
        Ok(())
    }
    fn finish(&mut self) -> Result<Vec<WordToken>> {
        Ok(Vec::new())
    }
}

/// Returns a fixed word list (tests, or words imported from another tool).
#[derive(Debug, Clone, Default)]
pub struct StaticTranscript(pub Vec<WordToken>);

impl Transcriber for StaticTranscript {
    fn push(&mut self, _samples: &[f32]) -> Result<()> {
        Ok(())
    }
    fn finish(&mut self) -> Result<Vec<WordToken>> {
        Ok(std::mem::take(&mut self.0))
    }
}

/// A WhisperX / faster-whisper word. WhisperX leaves `start`, `end` and
/// `score` out for words its alignment model has no characters for
/// (numerals such as "2014" or "$5" with the English model).
#[derive(Deserialize)]
struct XWord {
    word: String,
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default, alias = "probability")]
    score: Option<f32>,
}

#[derive(Deserialize)]
struct XSegment {
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default)]
    words: Vec<XWord>,
}

#[derive(Deserialize)]
struct SegmentsFile {
    segments: Vec<XSegment>,
}

/// Loads word timings produced elsewhere. Accepts detent's own
/// `[{word,start_ms,end_ms,confidence}]` or the WhisperX / faster-whisper
/// `{"segments":[{"words":[{word,start,end,score|probability}]}]}` layout.
pub fn load_transcript_json(path: &Path) -> Result<Vec<WordToken>> {
    let text = std::fs::read_to_string(path).map_err(|source| IndexError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_transcript_json(&text)
}

/// Parses a transcript document (see [`load_transcript_json`]).
///
/// A WhisperX word without times is placed in the gap between its timed
/// neighbours (or its segment's edges), shared evenly with any other untimed
/// words there, with confidence 0; it is dropped when that gap is empty.
pub fn parse_transcript_json(text: &str) -> Result<Vec<WordToken>> {
    let json_err = |source| IndexError::Json {
        what: "transcript".into(),
        source,
    };
    // Pick the layout from the top-level shape, so a malformed file reports
    // the field that is wrong instead of "did not match any variant".
    let mut words = if text.trim_start().starts_with('[') {
        serde_json::from_str::<Vec<WordToken>>(text).map_err(json_err)?
    } else {
        serde_json::from_str::<SegmentsFile>(text)
            .map_err(json_err)?
            .segments
            .into_iter()
            .flat_map(segment_words)
            .collect()
    };
    words.retain(|w| !w.word.is_empty() && w.end_ms >= w.start_ms);
    words.sort_by_key(|w| w.start_ms);
    Ok(words)
}

/// Seconds to whole milliseconds; `None` for negative or non-finite times.
fn secs_to_ms(s: f64) -> Option<u64> {
    (s.is_finite() && s >= 0.0).then(|| (s * 1_000.0).round() as u64)
}

/// The words of one WhisperX segment, with untimed words interpolated.
fn segment_words(seg: XSegment) -> Vec<WordToken> {
    let timed = |w: &XWord| match (w.start.and_then(secs_to_ms), w.end.and_then(secs_to_ms)) {
        (Some(s), Some(e)) if e >= s => Some((s, e)),
        _ => None,
    };
    let spans: Vec<Option<(u64, u64)>> = seg.words.iter().map(timed).collect();
    let seg_start = seg.start.and_then(secs_to_ms);
    let seg_end = seg.end.and_then(secs_to_ms);
    let mut out = Vec::with_capacity(seg.words.len());
    let mut i = 0;
    while i < seg.words.len() {
        if let Some((start_ms, end_ms)) = spans[i] {
            let w = &seg.words[i];
            out.push(WordToken {
                word: w.word.trim().to_owned(),
                start_ms,
                end_ms,
                confidence: w.score.unwrap_or(1.0).clamp(0.0, 1.0),
            });
            i += 1;
            continue;
        }
        // A run of untimed words [i, j) between two timed neighbours.
        let j = (i..seg.words.len())
            .find(|&k| spans[k].is_some())
            .unwrap_or(seg.words.len());
        let lo = if i == 0 {
            seg_start
        } else {
            spans[i - 1].map(|(_, e)| e)
        };
        let hi = spans.get(j).copied().flatten().map(|(s, _)| s).or(seg_end);
        if let (Some(lo), Some(hi)) = (lo, hi)
            && hi > lo
        {
            let n = (j - i) as u64;
            let step = (hi - lo) / n;
            if step > 0 {
                for (k, w) in seg.words[i..j].iter().enumerate() {
                    let start_ms = lo + step * k as u64;
                    out.push(WordToken {
                        word: w.word.trim().to_owned(),
                        start_ms,
                        end_ms: start_ms + step,
                        confidence: w.score.unwrap_or(0.0).clamp(0.0, 1.0),
                    });
                }
            }
        }
        i = j;
    }
    out
}

/// Shortest 16 kHz input handed to whisper.cpp. Below 1 s it returns no
/// segments at all ("input is too short … consider padding the input audio
/// with silence"); 1.1 s leaves a margin over its 10 ms mel-frame rounding.
pub const WHISPER_MIN_SAMPLES: usize = 17_600;

/// Silent samples to append so `len` samples of 16 kHz audio reach
/// [`WHISPER_MIN_SAMPLES`]. Short speech (a clip under a second, or the last
/// window of a long one) is padded and transcribed instead of dropped; empty
/// audio stays empty.
pub fn whisper_padding(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        WHISPER_MIN_SAMPLES.saturating_sub(len)
    }
}

/// Splits a sample stream into windows of at most `max_len` samples, cutting
/// at the quietest 10 ms hop in the last `search` samples of each window.
#[derive(Debug, Clone)]
pub struct PauseChunker {
    buf: Vec<f32>,
    offset: u64,
    max_len: usize,
    search: usize,
    hop: usize,
}

impl PauseChunker {
    /// `sample_rate` Hz, windows up to `max_s` seconds, cut search over the
    /// final `search_s` seconds.
    pub fn new(sample_rate: u32, max_s: f32, search_s: f32) -> Self {
        let sr = sample_rate as f32;
        let max_len = (max_s * sr) as usize;
        Self {
            buf: Vec::with_capacity(max_len),
            offset: 0,
            max_len: max_len.max(1),
            search: ((search_s * sr) as usize).clamp(1, max_len.max(1)),
            hop: ((sr / 100.0) as usize).max(1),
        }
    }

    /// Pushes samples; returns completed `(offset_samples, window)` chunks.
    pub fn push(&mut self, mut samples: &[f32]) -> Vec<(u64, Vec<f32>)> {
        let mut out = Vec::new();
        while !samples.is_empty() {
            let take = (self.max_len - self.buf.len()).min(samples.len());
            self.buf.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.buf.len() >= self.max_len {
                let cut = self.quietest_cut();
                let rest = self.buf.split_off(cut);
                let chunk = std::mem::replace(&mut self.buf, rest);
                out.push((self.offset, chunk));
                self.offset += cut as u64;
            }
        }
        out
    }

    /// Returns the remaining partial window, if any.
    pub fn flush(&mut self) -> Option<(u64, Vec<f32>)> {
        if self.buf.is_empty() {
            return None;
        }
        let chunk = std::mem::take(&mut self.buf);
        let off = self.offset;
        self.offset += chunk.len() as u64;
        Some((off, chunk))
    }

    fn quietest_cut(&self) -> usize {
        let n = self.buf.len();
        let start = n - self.search.min(n);
        let mut best = (f32::INFINITY, n);
        let mut i = start;
        while i + self.hop <= n {
            let e: f32 = self.buf[i..i + self.hop].iter().map(|x| x * x).sum();
            if e < best.0 {
                best = (e, i + self.hop / 2);
            }
            i += self.hop;
        }
        best.1.clamp(1, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_padded_to_what_whisper_accepts() {
        assert_eq!(whisper_padding(0), 0, "no audio is not padded into some");
        assert_eq!(whisper_padding(8_000), WHISPER_MIN_SAMPLES - 8_000);
        assert_eq!(whisper_padding(1) + 1, WHISPER_MIN_SAMPLES);
        assert_eq!(whisper_padding(WHISPER_MIN_SAMPLES), 0);
        assert_eq!(whisper_padding(28 * 16_000), 0);
        // More than whisper.cpp's 1 s floor (100 mel frames of 10 ms).
        const { assert!(WHISPER_MIN_SAMPLES > 16_000) };
    }

    #[test]
    fn parses_native_and_whisperx_layouts() {
        let native = r#"[{"word":"b","start_ms":500,"end_ms":700,"confidence":0.9},
                         {"word":"a","start_ms":100,"end_ms":300,"confidence":0.8}]"#;
        let w = parse_transcript_json(native).unwrap();
        assert_eq!(w[0].word, "a");
        let wx = r#"{"segments":[{"words":[{"word":" hi","start":0.12,"end":0.4,"score":0.97},
                    {"word":"there","start":0.45,"end":0.8,"probability":0.5}]}]}"#;
        let w = parse_transcript_json(wx).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(
            (w[0].word.as_str(), w[0].start_ms, w[1].confidence),
            ("hi", 120, 0.5)
        );
        assert!(parse_transcript_json("{\"nope\":1}").is_err());
    }

    #[test]
    fn whisperx_words_without_times_fill_the_gap_between_neighbours() {
        // WhisperX leaves numerals unaligned: no start, end or score.
        let wx = r#"{"segments":[{"start":0.0,"end":3.0,"words":[
            {"word":"in","start":0.10,"end":0.30,"score":0.9},
            {"word":"2014","score":null},
            {"word":"we","start":1.10,"end":1.30,"score":0.8},
            {"word":"made"},{"word":"$5"},
            {"word":"twice","start":2.00,"end":2.40,"score":0.7}]}]}"#;
        let w = parse_transcript_json(wx).unwrap();
        let got: Vec<(&str, u64, u64)> = w
            .iter()
            .map(|w| (w.word.as_str(), w.start_ms, w.end_ms))
            .collect();
        assert_eq!(
            got,
            [
                ("in", 100, 300),
                ("2014", 300, 1_100),
                ("we", 1_100, 1_300),
                ("made", 1_300, 1_650),
                ("$5", 1_650, 2_000),
                ("twice", 2_000, 2_400),
            ]
        );
        assert_eq!((w[1].confidence, w[0].confidence), (0.0, 0.9));
    }

    #[test]
    fn untimed_words_at_segment_edges_use_the_segment_times_or_are_dropped() {
        let wx = r#"{"segments":[
            {"start":5.0,"end":6.0,"words":[{"word":"10"},{"word":"times","start":5.5,"end":6.0}]},
            {"words":[{"word":"ok","start":7.0,"end":7.2},{"word":"42"}]},
            {"start":8.0,"end":9.0,"words":[{"word":"a","start":8.0,"end":8.5},{"word":"7"},
                                             {"word":"b","start":8.5,"end":9.0}]}]}"#;
        let w = parse_transcript_json(wx).unwrap();
        let got: Vec<(&str, u64, u64)> = w
            .iter()
            .map(|w| (w.word.as_str(), w.start_ms, w.end_ms))
            .collect();
        // "42" has no segment end to bound it; "7" sits in a zero-length gap.
        assert_eq!(
            got,
            [
                ("10", 5_000, 5_500),
                ("times", 5_500, 6_000),
                ("ok", 7_000, 7_200),
                ("a", 8_000, 8_500),
                ("b", 8_500, 9_000),
            ]
        );
    }

    #[test]
    fn malformed_transcripts_name_the_bad_field() {
        let src = match parse_transcript_json(r#"[{"word":"a","start_ms":1}]"#) {
            Err(IndexError::Json { source, .. }) => source.to_string(),
            other => panic!("{other:?}"),
        };
        assert!(src.contains("end_ms"), "{src}");
        let src = match parse_transcript_json(r#"{"segments":[{"words":[{"start":1.0}]}]}"#) {
            Err(IndexError::Json { source, .. }) => source.to_string(),
            other => panic!("{other:?}"),
        };
        assert!(src.contains("word"), "{src}");
    }

    #[test]
    fn chunker_cuts_in_silence_and_preserves_every_sample() {
        let sr = 1_000;
        // 1 s of tone with a silent gap at 0.8-0.85 s, repeated.
        let sig: Vec<f32> = (0..5_000)
            .map(|i| {
                let t = i % 1_000;
                if (800..850).contains(&t) {
                    0.0
                } else {
                    ((i as f32) * 0.3).sin()
                }
            })
            .collect();
        let mut c = PauseChunker::new(sr, 1.0, 0.4);
        let mut chunks = Vec::new();
        for block in sig.chunks(333) {
            chunks.extend(c.push(block));
        }
        chunks.extend(c.flush());
        let total: usize = chunks.iter().map(|(_, c)| c.len()).sum();
        assert_eq!(total, sig.len());
        let mut expected_off = 0;
        for (off, chunk) in &chunks {
            assert_eq!(*off, expected_off);
            expected_off += chunk.len() as u64;
            assert!(chunk.len() <= 1_000);
        }
        // First cut lands inside the first silent gap.
        assert!(
            (800..=850).contains(&chunks[0].1.len()),
            "{}",
            chunks[0].1.len()
        );
    }
}
