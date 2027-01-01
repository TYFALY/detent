//! What works across several channels, and how fast videos grow between runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ChannelQuery, ChannelReport, Video, VideoKind, channels, median, round1};

/// Uploads younger than this are still finding their audience.
const SETTLED_DAYS: f64 = 2.0;

/// `niche_research` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NicheQuery {
    /// 1-12 channels in the niche: "@handle", a "UC..." id or a channel link.
    #[schemars(length(min = 1, max = 12))]
    pub channels: Vec<String>,
    /// `Shorts` (default), `Long` or `Any`.
    #[serde(default)]
    pub kind: VideoKind,
    /// Newest uploads to read per channel (3-30, default 15).
    #[serde(default)]
    #[schemars(range(min = 3, max = 30))]
    pub count: Option<usize>,
    /// Remember today's views and report what each video gained since the
    /// last tracked run.
    #[serde(default)]
    pub track: bool,
}

/// How a group of videos did against their own channels.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pattern {
    /// A title word or pair, a title style or a length range.
    pub what: String,
    /// Videos in the group.
    pub videos: usize,
    /// Median `outlier` of the group: 1 is a normal video.
    pub median_outlier: f64,
}

/// One channel of the niche.
#[derive(Debug, Clone, Serialize)]
pub struct ChannelSummary {
    /// Name.
    pub channel: String,
    /// "@handle".
    pub handle: String,
    /// Subscribers.
    pub subscribers: Option<u64>,
    /// Median views of settled uploads.
    pub median_views: Option<u64>,
    /// Uploads a week, from the uploads read.
    pub uploads_per_week: Option<f64>,
}

/// What was found across the channels.
#[derive(Debug, Clone, Serialize)]
pub struct NicheReport {
    /// The channels, highest median views first.
    pub channels: Vec<ChannelSummary>,
    /// Settled videos the patterns are based on.
    pub videos_compared: usize,
    /// The best videos against their own channel's median.
    pub outliers: Vec<Video>,
    /// Videos gaining most views an hour since the last tracked run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub growing_now: Vec<Video>,
    /// Title words, best first. Only words used by at least three videos and,
    /// with several channels, by at least two of them.
    pub words: Vec<Pattern>,
    /// Title styles.
    pub styles: Vec<Pattern>,
    /// Lengths.
    pub lengths: Vec<Pattern>,
    /// Anything missing or uncertain.
    pub notes: Vec<String>,
}

/// Views gained between two tracked runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gain {
    /// Views gained.
    pub views: u64,
    /// Hours between the runs.
    pub hours: f64,
    /// Views an hour.
    pub per_hour: f64,
}

const COMMON: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "can", "did", "do", "does", "for",
    "from", "has", "have", "he", "her", "his", "how", "i", "if", "in", "is", "it", "its", "me",
    "my", "of", "on", "or", "s", "she", "so", "t", "that", "the", "their", "they", "this", "to",
    "was", "we", "what", "when", "who", "why", "will", "with", "you", "your",
];

/// Single words, pairs and threes of a title, without hashtags.
fn terms(title: &str) -> BTreeSet<String> {
    let text: String = title
        .split_whitespace()
        .filter(|w| !w.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace(['\'', '’'], "");
    let w: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let common = |w: &str| COMMON.contains(&w);
    let plain = w
        .iter()
        .filter(|w| !common(w) && w.chars().count() > 1)
        .map(|w| (*w).to_owned());
    let pairs = w
        .windows(2)
        .filter(|p| !p.iter().any(|w| common(w)) || *p == ["what", "if"])
        .map(|p| p.join(" "));
    let threes = w
        .windows(3)
        .filter(|p| !p.iter().any(|w| common(w)))
        .map(|p| p.join(" "));
    plain.chain(pairs).chain(threes).collect()
}

fn styles(title: &str) -> Vec<&'static str> {
    let words = || {
        title
            .split_whitespace()
            .filter(|w| !w.starts_with('#'))
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
    };
    let shouts = |w: &str| {
        w.chars().filter(|c| c.is_alphabetic()).count() >= 4 && !w.chars().any(char::is_lowercase)
    };
    let mut out = Vec::new();
    if title.contains('?') {
        out.push("question");
    }
    if words().any(shouts) {
        out.push("a WORD in capitals");
    }
    if title.contains('#') {
        out.push("hashtags in the title");
    }
    out.push(if title.chars().count() <= 45 {
        "45 characters or less"
    } else {
        "over 45 characters"
    });
    out
}

fn length(d: f64) -> &'static str {
    match d {
        d if d <= 15.0 => "up to 15 s",
        d if d <= 30.0 => "16-30 s",
        d if d <= 45.0 => "31-45 s",
        d if d <= 60.0 => "46-60 s",
        d if d <= 180.0 => "1-3 min",
        d if d <= 600.0 => "3-10 min",
        _ => "over 10 min",
    }
}

/// Groups `(label, channel, outlier)` rows and keeps groups big enough.
fn patterns(rows: Vec<(String, usize, f64)>, need_channels: usize) -> Vec<Pattern> {
    let mut groups: BTreeMap<String, (BTreeSet<usize>, Vec<f64>)> = BTreeMap::new();
    for (label, channel, outlier) in rows {
        let g = groups.entry(label).or_default();
        g.0.insert(channel);
        g.1.push(outlier);
    }
    let mut out: Vec<Pattern> = groups
        .into_iter()
        .filter(|(_, (c, o))| o.len() >= 3 && c.len() >= need_channels)
        .filter_map(|(what, (_, o))| {
            Some(Pattern {
                what,
                videos: o.len(),
                median_outlier: (median(o)? * 100.0).round() / 100.0,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.median_outlier
            .total_cmp(&a.median_outlier)
            .then(b.videos.cmp(&a.videos))
    });
    out
}

/// Drops pieces of a longer phrase used just as often: "4 revival" says
/// nothing beside "persona 4 revival".
fn drop_pieces(p: Vec<Pattern>) -> Vec<Pattern> {
    let piece = |a: &Pattern| {
        p.iter().any(|b| {
            b.what.len() > a.what.len()
                && b.videos == a.videos
                && format!(" {} ", b.what).contains(&format!(" {} ", a.what))
        })
    };
    p.iter().filter(|a| !piece(a)).cloned().collect()
}

fn uploads_per_week(videos: &[Video]) -> Option<f64> {
    let ages: Vec<f64> = videos.iter().filter_map(|v| v.age_days).collect();
    let newest = ages.iter().copied().min_by(f64::total_cmp)?;
    let oldest = ages.iter().copied().max_by(f64::total_cmp)?;
    (ages.len() >= 3 && oldest - newest >= 1.0)
        .then(|| round1((ages.len() - 1) as f64 / (oldest - newest) * 7.0))
}

fn combine(reports: Vec<ChannelReport>) -> NicheReport {
    let need = reports.len().min(2);
    let mut notes = Vec::new();
    let (mut words, mut looks, mut lengths) = (Vec::new(), Vec::new(), Vec::new());
    let mut summaries = Vec::new();
    let mut all = Vec::new();
    let mut compared = 0;
    for (c, r) in reports.into_iter().enumerate() {
        notes.extend(r.notes.iter().map(|n| format!("{}: {n}", r.channel)));
        summaries.push(ChannelSummary {
            handle: r
                .videos
                .first()
                .map(|v| v.handle.clone())
                .unwrap_or_default(),
            uploads_per_week: uploads_per_week(&r.videos),
            channel: r.channel,
            subscribers: r.subscribers,
            median_views: r.median_views,
        });
        for v in &r.videos {
            let (Some(o), Some(age)) = (v.outlier, v.age_days) else {
                continue;
            };
            if age < SETTLED_DAYS {
                continue;
            }
            compared += 1;
            words.extend(terms(&v.title).into_iter().map(|t| (t, c, o)));
            looks.extend(styles(&v.title).into_iter().map(|s| (s.to_owned(), c, o)));
            lengths.extend(v.duration_s.map(|d| (length(d).to_owned(), c, o)));
        }
        all.extend(r.videos);
    }
    if compared < 30 {
        notes.push(format!(
            "patterns come from only {compared} videos: treat them as hints"
        ));
    }
    summaries.sort_by_key(|c| std::cmp::Reverse(c.median_views));
    let mut growing: Vec<Video> = all
        .iter()
        .filter(|v| v.gained.as_ref().is_some_and(|g| g.views > 0))
        .cloned()
        .collect();
    let speed = |v: &Video| v.gained.as_ref().map_or(0.0, |g| g.per_hour);
    growing.sort_by(|a, b| speed(b).total_cmp(&speed(a)));
    growing.truncate(15);
    all.retain(|v| v.outlier.is_some_and(|o| o >= 1.5));
    all.sort_by(|a, b| {
        b.outlier
            .unwrap_or(0.0)
            .total_cmp(&a.outlier.unwrap_or(0.0))
    });
    all.truncate(25);
    let mut words = drop_pieces(patterns(words, need));
    words.truncate(30);
    NicheReport {
        channels: summaries,
        videos_compared: compared,
        outliers: all,
        growing_now: growing,
        words,
        styles: patterns(looks, 1),
        lengths: patterns(lengths, 1),
        notes,
    }
}

/// Studies several channels together. A channel that cannot be read becomes
/// a note unless none can.
pub fn niche(q: &NicheQuery) -> anyhow::Result<NicheReport> {
    if q.channels.is_empty() || q.channels.len() > 12 {
        anyhow::bail!("give 1 to 12 channels");
    }
    for c in &q.channels {
        super::channel_url(c)?;
    }
    let mut reports = Vec::new();
    let mut failed = Vec::new();
    for c in &q.channels {
        let one = ChannelQuery {
            channels: vec![c.clone()],
            kind: q.kind,
            count: Some(q.count.unwrap_or(15)),
            track: q.track,
        };
        match channels(&one) {
            Ok(r) => reports.extend(r),
            Err(e) => failed.push(e.to_string()),
        }
    }
    if reports.is_empty() {
        anyhow::bail!("{}", failed.join("; "));
    }
    let mut r = combine(reports);
    r.notes.extend(failed);
    Ok(r)
}

/// One remembered view count.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Snapshot {
    url: String,
    at: f64,
    views: u64,
}

/// `DETENT_RESEARCH_DIR`, else `.detent` in the home folder.
fn history_file() -> anyhow::Result<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = var("DETENT_RESEARCH_DIR")
        .or_else(|| {
            var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| h.join(".detent"))
        })
        .ok_or_else(|| anyhow::anyhow!("no home folder: set DETENT_RESEARCH_DIR"))?;
    Ok(dir.join("views.jsonl"))
}

/// Fills `gained` from the last snapshot at least an hour old, then adds
/// today's views to the file.
fn track_in(path: &Path, videos: &mut [Video], now: f64) -> anyhow::Result<()> {
    let old = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut last: HashMap<String, Snapshot> = HashMap::new();
    for s in old
        .lines()
        .filter_map(|l| serde_json::from_str::<Snapshot>(l).ok())
        .filter(|s| now - s.at >= 3600.0)
    {
        if last.get(&s.url).is_none_or(|o| o.at <= s.at) {
            last.insert(s.url.clone(), s);
        }
    }
    let mut add = String::new();
    for v in videos {
        let Some(views) = v.views else { continue };
        v.gained = last.get(&v.url).map(|s| {
            let hours = (now - s.at) / 3600.0;
            let n = views.saturating_sub(s.views);
            Gain {
                views: n,
                hours: round1(hours),
                per_hour: round1(n as f64 / hours),
            }
        });
        add.push_str(&serde_json::to_string(&Snapshot {
            url: v.url.clone(),
            at: now,
            views,
        })?);
        add.push('\n');
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(add.as_bytes())?;
    Ok(())
}

/// Tracks `videos`, returning a note for the user when there is one.
pub(super) fn track(videos: &mut [Video]) -> Option<String> {
    let r = history_file().and_then(|p| track_in(&p, videos, super::now_s()));
    match r {
        Err(e) => Some(format!("views could not be tracked: {e}")),
        Ok(()) if videos.iter().all(|v| v.gained.is_none()) => Some(
            "views saved; run this again in an hour or more to see what each video gained".into(),
        ),
        Ok(()) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(title: &str, outlier: f64, age: f64) -> Video {
        Video {
            title: title.into(),
            url: title.into(),
            views: Some(100),
            outlier: Some(outlier),
            age_days: Some(age),
            duration_s: Some(20.0),
            ..Video::default()
        }
    }

    fn report(name: &str, videos: Vec<Video>) -> ChannelReport {
        ChannelReport {
            channel: name.into(),
            subscribers: None,
            videos_read: videos.len(),
            median_views: Some(1),
            videos,
            tags: vec![],
            notes: vec![],
        }
    }

    #[test]
    fn titles_split_into_useful_terms() {
        let t = terms("What If The Red Cat's Hat Won? #cats");
        for w in ["what if", "red", "red cats", "cats hat", "won"] {
            assert!(t.contains(w), "{w}: {t:?}");
        }
        for w in ["the", "what", "the red", "cats"] {
            assert_eq!(t.contains(w), w == "cats", "{w}: {t:?}");
        }
        assert_eq!(
            styles("Why is it BAD? #x"),
            ["question", "hashtags in the title", "45 characters or less"]
        );
        assert!(styles("This is INSANE").contains(&"a WORD in capitals"));
    }

    #[test]
    fn words_need_several_videos_and_channels() {
        let r = combine(vec![
            report(
                "a",
                vec![
                    video("dragon one", 4.0, 9.0),
                    video("dragon two", 2.0, 9.0),
                    video("solo x1", 1.0, 9.0),
                    video("solo x2", 1.0, 9.0),
                    video("solo x3", 1.0, 9.0),
                    video("dragon new", 99.0, 0.5),
                ],
            ),
            report("b", vec![video("dragon three", 3.0, 16.0)]),
        ]);
        assert_eq!(
            r.words,
            [Pattern {
                what: "dragon".into(),
                videos: 3,
                median_outlier: 3.0
            }]
        );
        assert_eq!(r.videos_compared, 6);
        assert_eq!(r.outliers[1].title, "dragon one");
        assert_eq!(r.lengths[0].what, "16-30 s");
        assert!(r.notes.iter().any(|n| n.contains("only 6 videos")));
    }

    #[test]
    fn pieces_of_a_longer_phrase_are_dropped() {
        let p = |what: &str, videos| Pattern {
            what: what.into(),
            videos,
            median_outlier: 1.0,
        };
        let kept = drop_pieces(vec![
            p("red cat", 4),
            p("big red cat", 4),
            p("cat", 9),
            p("at", 4),
        ]);
        let names: Vec<_> = kept.iter().map(|p| p.what.as_str()).collect();
        assert_eq!(names, ["big red cat", "cat", "at"]);
    }

    #[test]
    fn upload_rate_uses_the_span_between_uploads() {
        let v: Vec<Video> = [1.0, 8.0, 15.0].map(|a| video("x", 1.0, a)).to_vec();
        assert_eq!(uploads_per_week(&v), Some(1.0));
        assert_eq!(uploads_per_week(&v[..2]), None);
    }

    #[test]
    fn tracking_measures_growth_between_runs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new").join("views.jsonl");
        let mut v = vec![video("a", 1.0, 1.0)];
        track_in(&file, &mut v, 0.0).unwrap();
        assert_eq!(v[0].gained, None);
        v[0].views = Some(150);
        // Too soon to compare, but still saved.
        track_in(&file, &mut v, 600.0).unwrap();
        assert_eq!(v[0].gained, None);
        v[0].views = Some(300);
        track_in(&file, &mut v, 7200.0).unwrap();
        // Compared with the newest snapshot that is an hour old (150 views).
        let g = v[0].gained.clone().unwrap();
        assert_eq!((g.views, g.hours), (150, 1.8));
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 3);
    }
}
