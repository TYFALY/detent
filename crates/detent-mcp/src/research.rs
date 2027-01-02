//! YouTube research without an API key or account: what people search for,
//! who already ranks for it, which of a channel's videos beat its normal
//! views, and the tags a video uses.
//!
//! Suggestions, Shorts search and Google Trends are read with `curl`; the
//! rest is public page data read by `yt-dlp`, which must be installed
//! (`DETENT_YT_DLP` can name the program). No sign-in and no browser cookies
//! are used.
//!
//! YouTube does not publish search volumes. The scores here are simple,
//! documented formulas over public numbers (see [`demand_score`],
//! [`competition_score`] and [`opportunity_score`]), good for comparing ideas
//! with each other and not for predicting views.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::broll;

mod audience;
mod live;
mod niche;

pub use audience::{AudienceQuery, AudienceReport, Comment, audience};
pub use live::{Interest, RelatedSearch};
pub use niche::{ChannelSummary, Gain, NicheQuery, NicheReport, Pattern, niche};

/// yt-dlp processes running at once. Kept low on purpose.
const PARALLEL: usize = 4;
/// Longest video YouTube treats as a Short, in seconds.
const SHORT_MAX_S: f64 = 180.0;
const DAY_S: f64 = 86_400.0;

/// Which videos to look at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum VideoKind {
    /// Up to 3 minutes.
    #[default]
    Shorts,
    /// Over 3 minutes.
    Long,
    /// Both.
    Any,
}

impl VideoKind {
    fn accepts(self, duration_s: Option<f64>) -> bool {
        match (self, duration_s) {
            (Self::Any, _) => true,
            (_, None) => false,
            (Self::Shorts, Some(d)) => d <= SHORT_MAX_S,
            (Self::Long, Some(d)) => d > SHORT_MAX_S,
        }
    }
}

/// `keyword_research` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeywordQuery {
    /// 1-5 search phrases to compare, e.g. ["persona 5 royal akechi"].
    #[schemars(length(min = 1, max = 5))]
    pub keywords: Vec<String>,
    /// Also ask for suggestions after "keyword a" ... "keyword z" (about 26
    /// more small requests per keyword). Finds many more phrases.
    #[serde(default)]
    pub expand: bool,
    /// Which ranking videos to study (default `Shorts`).
    #[serde(default)]
    pub kind: VideoKind,
    /// Your channel ("@handle", id or link), to see where it ranks.
    #[serde(default)]
    pub channel: Option<String>,
    /// Two-letter country (default US; Google Trends is worldwide without it).
    #[serde(default)]
    pub country: Option<String>,
    /// Two-letter language for suggestions (default en).
    #[serde(default)]
    pub language: Option<String>,
}

/// `channel_research` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChannelQuery {
    /// 1-5 channels: "@handle", a "UC..." id or a channel link.
    #[schemars(length(min = 1, max = 5))]
    pub channels: Vec<String>,
    /// `Shorts` (default) or `Long` uploads; `Any` reads both tabs.
    #[serde(default)]
    pub kind: VideoKind,
    /// Newest uploads to read per channel and tab (3-30, default 12).
    #[serde(default)]
    #[schemars(range(min = 3, max = 30))]
    pub count: Option<usize>,
    /// Remember today's views and report what each video gained since the
    /// last tracked run.
    #[serde(default)]
    pub track: bool,
}

/// `video_research` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VideoQuery {
    /// 1-10 video links or ids.
    #[schemars(length(min = 1, max = 10))]
    pub videos: Vec<String>,
}

/// Public facts about one video.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Video {
    /// Title.
    pub title: String,
    /// Watch link.
    pub url: String,
    /// Channel name.
    pub channel: String,
    /// "@handle" of the channel (only when the video page was read).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub handle: String,
    /// Subscribers of the channel (only when the video page was read).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribers: Option<u64>,
    /// Views.
    pub views: Option<u64>,
    /// Likes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub likes: Option<u64>,
    /// Comments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<u64>,
    /// Seconds.
    pub duration_s: Option<f64>,
    /// Days since upload. Rough for search results ("3 months ago").
    pub age_days: Option<f64>,
    /// Views divided by age (at least one day).
    pub views_per_day: Option<f64>,
    /// Views divided by the channel's median (`channel_research` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outlier: Option<f64>,
    /// Likes and comments per 100 views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engagement_pct: Option<f64>,
    /// Views gained since the last tracked run (`track` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gained: Option<Gain>,
    /// Tags set by the uploader.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A tag and how many of the studied videos use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCount {
    /// Lowercase tag.
    pub tag: String,
    /// Videos using it.
    pub used_by: usize,
}

/// What was found for one phrase.
#[derive(Debug, Clone, Serialize)]
pub struct KeywordReport {
    /// The phrase.
    pub keyword: String,
    /// Phrases YouTube suggests, in its order.
    pub suggestions: Vec<String>,
    /// Whether YouTube suggests this exact phrase: real people type it.
    pub is_suggested: bool,
    /// Ranking videos studied.
    pub results: usize,
    /// Median views of those videos.
    pub median_views: Option<u64>,
    /// Median views per day of those videos.
    pub median_views_per_day: Option<f64>,
    /// How many have every word of the phrase in the title.
    pub exact_titles: usize,
    /// How many are under 90 days old.
    pub recent: usize,
    /// 0-100, see [`demand_score`].
    pub demand: u8,
    /// 0-100, see [`competition_score`].
    pub competition: u8,
    /// Google Trends' YouTube search interest over 90 days, where 100 is the
    /// most searched phrase of this request. Needs two phrases or more.
    pub search_interest: Option<f64>,
    /// Interest in the last 28 days against the 28 before, in percent.
    pub interest_change_pct: Option<f64>,
    /// What people also search, rising searches first.
    pub related_searches: Vec<RelatedSearch>,
    /// Ranking videos from channels under 50,000 subscribers with more views
    /// than subscribers: proof that a small channel can win here. Counted
    /// among the videos whose channel size was read.
    pub small_channel_wins: usize,
    /// 0-100, see [`opportunity_score`]. For comparing phrases only.
    pub opportunity: u8,
    /// Best position of the given `channel` among the ranking videos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub your_position: Option<usize>,
    /// Ranking videos, most views per day first.
    pub top_videos: Vec<Video>,
    /// Uploads from the last month for this phrase, most views per day first.
    pub fresh_videos: Vec<Video>,
    /// Tags used by the best of them.
    pub tags: Vec<TagCount>,
    /// Tags that fit the phrase, within YouTube's 500 characters. Remove any
    /// that do not describe your video.
    pub tag_ideas: Vec<String>,
    /// Anything missing or uncertain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// What was found for one channel.
#[derive(Debug, Clone, Serialize)]
pub struct ChannelReport {
    /// Channel name.
    pub channel: String,
    /// Subscribers.
    pub subscribers: Option<u64>,
    /// Uploads read.
    pub videos_read: usize,
    /// Median views of uploads at least two days old.
    pub median_views: Option<u64>,
    /// Uploads, best `outlier` first.
    pub videos: Vec<Video>,
    /// Tags used by more than one upload.
    pub tags: Vec<TagCount>,
    /// Anything missing or uncertain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.retain(|x| x.is_finite());
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// 0-100 from the median views per day of the ranking videos, on a log scale:
/// 10 a day is about 21, 1,000 about 60, 100,000 is 100.
pub fn demand_score(median_views_per_day: f64) -> u8 {
    (20.0 * (1.0 + median_views_per_day.max(0.0)).log10())
        .round()
        .clamp(0.0, 100.0) as u8
}

/// 0-100: 40% is the share of ranking videos whose title has every word of
/// the phrase, 30% how big those videos are (log of median views, 10 million
/// is full) and 30% the share from channels with 100,000 subscribers or more
/// (half when unknown).
pub fn competition_score(exact_share: f64, median_views: f64, big_share: Option<f64>) -> u8 {
    let size = ((1.0 + median_views.max(0.0)).log10() / 7.0).min(1.0);
    let big = big_share.unwrap_or(0.5).clamp(0.0, 1.0);
    (40.0 * exact_share.clamp(0.0, 1.0) + 30.0 * size + 30.0 * big).round() as u8
}

fn words(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

fn clean_phrase(s: &str) -> anyhow::Result<String> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        anyhow::bail!("keyword is empty");
    }
    if s.chars().count() > 100 || s.chars().any(char::is_control) {
        anyhow::bail!("keyword {s:?} is too long or has control characters");
    }
    Ok(s)
}

fn two_letters(s: Option<&str>, default: &str) -> anyhow::Result<String> {
    let s = s.unwrap_or(default);
    if s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()) {
        Ok(s.to_owned())
    } else {
        anyhow::bail!("{s:?} is not a two-letter code")
    }
}

/// Splits a link into host and path. The scheme is optional, as in a link
/// copied from a share sheet ("youtube.com/@name").
fn host_and_path(s: &str) -> Option<(&str, &str)> {
    let rest = s
        .strip_prefix("https://")
        .or(s.strip_prefix("http://"))
        .unwrap_or(s);
    rest.split_once('/')
}

/// The path of a youtube.com link, after the host.
fn youtube_path(s: &str) -> Option<&str> {
    let (host, path) = host_and_path(s)?;
    matches!(host, "youtube.com" | "www.youtube.com" | "m.youtube.com").then_some(path)
}

/// The path of a youtu.be short link, after the host.
fn short_link_path(s: &str) -> Option<&str> {
    let (host, path) = host_and_path(s)?;
    matches!(host, "youtu.be" | "www.youtu.be").then_some(path)
}

fn is_id(s: &str, len: usize) -> bool {
    s.len() == len
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Turns "@handle", a channel id or a channel link into its page URL.
fn channel_url(s: &str) -> anyhow::Result<String> {
    let s = s.trim();
    let bad = || anyhow::anyhow!("{s:?} is not a channel: use \"@handle\", a UC... id or its link");
    let path = match youtube_path(s) {
        Some(p) => p.split(['?', '#']).next().unwrap_or_default(),
        None => s,
    };
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or_default();
    let id = if first == "channel" {
        parts.next().unwrap_or_default()
    } else {
        first
    };
    if id.starts_with("UC") && is_id(id, 24) {
        return Ok(format!("https://www.youtube.com/channel/{id}"));
    }
    let handle = first.strip_prefix('@').ok_or_else(bad)?;
    let ok = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '%' | '·');
    if handle.is_empty() || handle.chars().count() > 90 || !handle.chars().all(ok) {
        return Err(bad());
    }
    Ok(format!("https://www.youtube.com/@{handle}"))
}

/// Turns a video id or link into its watch URL.
fn video_url(s: &str) -> anyhow::Result<String> {
    let s = s.trim();
    let id = if is_id(s, 11) {
        Some(s)
    } else if let Some(p) = short_link_path(s) {
        p.split(['?', '#', '/']).next()
    } else if let Some(p) = youtube_path(s) {
        if let Some(q) = p.strip_prefix("watch?") {
            q.split(['&', '#']).find_map(|kv| kv.strip_prefix("v="))
        } else {
            p.strip_prefix("shorts/")
                .or(p.strip_prefix("live/"))
                .and_then(|r| r.split(['?', '#', '/']).next())
        }
    } else {
        None
    };
    match id {
        Some(id) if is_id(id, 11) => Ok(format!("https://www.youtube.com/watch?v={id}")),
        _ => anyhow::bail!("{s:?} is not a YouTube video link or id"),
    }
}

/// Parses an autocomplete response: `["query", ["phrase", ...], ...]`.
fn parse_suggestions(body: &str) -> anyhow::Result<Vec<String>> {
    let v: Value = serde_json::from_str(body)?;
    Ok(v[1]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("unexpected autocomplete response"))?
        .iter()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect())
}

fn suggest(phrase: &str, country: &str, language: &str) -> anyhow::Result<Vec<String>> {
    let url = format!(
        "https://suggestqueries.google.com/complete/search?client=firefox&ds=yt&ie=utf-8&oe=utf-8&hl={language}&gl={country}&q={}",
        broll::encode(phrase)
    );
    parse_suggestions(&broll::curl(&url, &[], None)?)
}

/// Reads one yt-dlp entry (a search row or a full video page).
fn parse_video(v: &Value, now_s: f64) -> Option<Video> {
    let id = v["id"].as_str().filter(|s| is_id(s, 11))?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let views = v["view_count"].as_u64();
    let age_days = v["timestamp"]
        .as_f64()
        .map(|t| ((now_s - t) / DAY_S).max(0.0));
    Some(Video {
        title: s("title"),
        url: format!("https://www.youtube.com/watch?v={id}"),
        channel: s("channel"),
        subscribers: v["channel_follower_count"].as_u64(),
        views,
        likes: v["like_count"].as_u64(),
        comments: v["comment_count"].as_u64(),
        duration_s: v["duration"].as_f64(),
        age_days: age_days.map(round1),
        views_per_day: views
            .zip(age_days)
            .map(|(n, d)| round1(n as f64 / d.max(1.0))),
        outlier: None,
        handle: s("uploader_id"),
        engagement_pct: views
            .filter(|n| *n > 0)
            .zip(v["like_count"].as_u64())
            .map(|(n, l)| {
                let c = v["comment_count"].as_u64().unwrap_or(0);
                ((l + c) as f64 / n as f64 * 1000.0).round() / 10.0
            }),
        gained: None,
        tags: v["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().map(str::to_owned))
            .collect(),
    })
}

fn now_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn yt_dlp() -> anyhow::Result<PathBuf> {
    let name = std::env::var("DETENT_YT_DLP")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "yt-dlp".to_owned());
    crate::models::find_on_path(&name).ok_or_else(|| {
        anyhow::anyhow!(
            "YouTube research needs yt-dlp, which is free: https://github.com/yt-dlp/yt-dlp/wiki/Installation \
             (or set DETENT_YT_DLP to the program)"
        )
    })
}

/// Runs yt-dlp and returns its JSON lines. Rows that fail are skipped; it is
/// an error only when nothing came back. Targets go after `--`, so they can
/// never be read as options.
fn run_yt_dlp(options: &[&str], targets: &[String]) -> anyhow::Result<Vec<Value>> {
    let out = Command::new(yt_dlp()?)
        .args([
            "--ignore-config",
            "--no-warnings",
            "--ignore-errors",
            "--skip-download",
            "--encoding",
            "utf-8",
            "--socket-timeout",
            "20",
            "--retries",
            "2",
            "--dump-json",
        ])
        .args(options)
        .arg("--")
        .args(targets)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("could not run yt-dlp ({e})"))?;
    let rows: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if rows.is_empty() && !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("{}", err.lines().last().unwrap_or("yt-dlp failed").trim());
    }
    Ok(rows)
}

/// Runs `f` over `items` with at most [`PARALLEL`] at once, keeping order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(PARALLEL) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = chunk.iter().map(|i| s.spawn(|| f(i))).collect();
            out.extend(
                jobs.into_iter()
                    .map(|j| j.join().unwrap_or_else(|e| std::panic::resume_unwind(e))),
            );
        });
    }
    out
}

/// Reads full video pages (exact dates, likes, tags, subscribers).
fn details(urls: &[String]) -> anyhow::Result<Vec<Video>> {
    if urls.is_empty() {
        return Ok(Vec::new());
    }
    let size = urls.len().div_ceil(PARALLEL);
    let groups: Vec<&[String]> = urls.chunks(size).collect();
    let now = now_s();
    let mut out = Vec::new();
    let mut error = None;
    for r in parallel(&groups, |g| run_yt_dlp(&[], g)) {
        match r {
            Ok(rows) => out.extend(rows.iter().filter_map(|v| parse_video(v, now))),
            Err(e) => error = Some(e),
        }
    }
    match error {
        Some(e) if out.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// Counts tags over videos, most used first, each video once per tag.
fn count_tags(videos: &[Video], at_least: usize, max: usize) -> Vec<TagCount> {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for v in videos {
        let tags: HashSet<String> = v.tags.iter().map(|t| t.trim().to_lowercase()).collect();
        for t in tags.into_iter().filter(|t| !t.is_empty()) {
            *n.entry(t).or_default() += 1;
        }
    }
    let mut out: Vec<TagCount> = n
        .into_iter()
        .filter(|(_, c)| *c >= at_least)
        .map(|(tag, used_by)| TagCount { tag, used_by })
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.used_by));
    out.truncate(max);
    out
}

fn by_speed(a: &Video, b: &Video) -> std::cmp::Ordering {
    let k = |v: &Video| v.views_per_day.unwrap_or(-1.0);
    k(b).total_cmp(&k(a))
}

/// What one phrase's requests returned, before any scoring.
#[derive(Debug, Default)]
struct Found {
    keyword: String,
    suggestions: Vec<String>,
    /// In YouTube's order.
    ranking: Vec<Video>,
    fresh: Vec<Video>,
    interest: Option<Interest>,
    /// Interest against the strongest phrase of the request, 0-100.
    relative_interest: Option<f64>,
    notes: Vec<String>,
}

/// Works out the numbers of a [`KeywordReport`].
fn score(f: Found) -> KeywordReport {
    let Found {
        keyword,
        suggestions,
        ranking: mut videos,
        mut fresh,
        interest,
        relative_interest,
        mut notes,
    } = f;
    let want = words(&keyword);
    let exact_titles = videos
        .iter()
        .filter(|v| want.is_subset(&words(&v.title)))
        .count();
    let median_views = median(
        videos
            .iter()
            .filter_map(|v| v.views.map(|n| n as f64))
            .collect(),
    );
    let speed = median(videos.iter().filter_map(|v| v.views_per_day).collect());
    let results = videos.len();
    let known: Vec<u64> = videos.iter().filter_map(|v| v.subscribers).collect();
    let big = known.iter().filter(|s| **s >= 100_000).count();
    let demand = speed.map_or(0, demand_score);
    let competition = competition_score(
        exact_titles as f64 / results.max(1) as f64,
        median_views.unwrap_or(0.0),
        (!known.is_empty()).then_some(big as f64 / known.len() as f64),
    );
    if results < 5 {
        notes.push(format!(
            "only {results} ranking videos of this kind: treat the scores as a guess"
        ));
    }
    let small_channel_wins = videos
        .iter()
        .filter(|v| {
            v.subscribers
                .zip(v.views)
                .is_some_and(|(s, n)| s < 50_000 && n >= s.max(1000))
        })
        .count();
    let recent = videos
        .iter()
        .filter(|v| v.age_days.is_some_and(|d| d < 90.0))
        .count();
    let tags = count_tags(&videos, 1, 40);
    let tag_ideas = tag_ideas(&keyword, &suggestions, &tags);
    videos.sort_by(by_speed);
    videos.truncate(10);
    fresh.sort_by(by_speed);
    fresh.truncate(6);
    KeywordReport {
        is_suggested: suggestions
            .iter()
            .any(|s| s.to_lowercase() == keyword.to_lowercase()),
        suggestions,
        results,
        median_views: median_views.map(|m| m as u64),
        median_views_per_day: speed.map(round1),
        exact_titles,
        recent,
        demand,
        search_interest: relative_interest.map(round1),
        interest_change_pct: interest.as_ref().and_then(|i| i.change_pct),
        related_searches: interest.map(|i| i.related).unwrap_or_default(),
        competition,
        small_channel_wins,
        opportunity: if results == 0 {
            0
        } else {
            opportunity_score(demand, relative_interest, competition)
        },
        your_position: None,
        top_videos: videos,
        fresh_videos: fresh,
        tags,
        tag_ideas,
        notes,
        keyword,
    }
}

/// 0-100. With Google Trends: 50% demand, 20% search interest and 30% lack of
/// competition. Without: 60% demand and 40% lack of competition.
pub fn opportunity_score(demand: u8, interest: Option<f64>, competition: u8) -> u8 {
    let (d, free) = (f64::from(demand), 100.0 - f64::from(competition));
    match interest {
        Some(i) => 0.5 * d + 0.2 * i.clamp(0.0, 100.0) + 0.3 * free,
        None => 0.6 * d + 0.4 * free,
    }
    .round() as u8
}

/// Phrases to use as tags: the keyword, what people type that contains it,
/// then tags at least two ranking videos share. Kept within YouTube's 500
/// characters, where a tag with spaces also costs two quotes.
fn tag_ideas(keyword: &str, suggestions: &[String], tags: &[TagCount]) -> Vec<String> {
    let want = words(keyword);
    let keyword = keyword.to_lowercase();
    let typed = suggestions.iter().filter(|s| want.is_subset(&words(s)));
    let shared = tags
        .iter()
        .filter(|t| t.used_by >= 2 && !want.is_disjoint(&words(&t.tag)))
        .map(|t| &t.tag);
    let mut out: Vec<String> = Vec::new();
    let mut used = 0;
    for t in std::iter::once(&keyword).chain(typed).chain(shared) {
        let cost = t.chars().count() + if t.contains(' ') { 3 } else { 1 };
        if !out.contains(t) && used + cost <= 500 {
            used += cost;
            out.push(t.clone());
        }
    }
    out
}

/// Runs the requests for one phrase, except video pages and Trends.
fn find(keyword: String, q: &KeywordQuery, country: &str, language: &str) -> anyhow::Result<Found> {
    let mut f = Found {
        keyword,
        ..Found::default()
    };
    let k = &f.keyword;
    let mut asks = vec![k.clone()];
    if q.expand {
        asks.extend(('a'..='z').map(|c| format!("{k} {c}")));
    }
    let mut failed = 0;
    for r in parallel(&asks, |a| suggest(a, country, language)) {
        match r {
            Ok(s) => {
                for p in s {
                    if !f.suggestions.contains(&p) {
                        f.suggestions.push(p);
                    }
                }
            }
            Err(_) => failed += 1,
        }
    }
    if failed > 0 {
        f.notes.push(format!(
            "{failed} of {} autocomplete requests failed",
            asks.len()
        ));
    }
    if q.kind != VideoKind::Long {
        match live::shorts(k, country, false) {
            Ok(v) => f.ranking = v,
            Err(e) => f.notes.push(format!("Shorts search failed: {e}")),
        }
        // The same search limited to this month shows what works now.
        f.fresh = live::shorts(k, country, true).unwrap_or_default();
    }
    if q.kind != VideoKind::Shorts || f.ranking.is_empty() {
        if q.kind == VideoKind::Shorts {
            f.notes.push(
                "ranking comes from the normal search, where new Shorts can be missing".to_owned(),
            );
        }
        // Normal search mixes lengths, so read more rows than are kept.
        let rows = run_yt_dlp(
            &[
                "--flat-playlist",
                "--extractor-args",
                "youtubetab:approximate_date",
            ],
            &[format!("ytsearch40:{k}")],
        )?;
        let now = now_s();
        let more: Vec<Video> = rows
            .iter()
            .filter_map(|v| parse_video(v, now))
            .filter(|v| q.kind.accepts(v.duration_s))
            .filter(|v| !f.ranking.iter().any(|r| r.url == v.url))
            .take(25)
            .collect();
        f.fresh.extend(
            more.iter()
                .filter(|v| v.age_days.is_some_and(|d| d <= 31.0))
                .cloned(),
        );
        f.ranking.extend(more);
    }
    Ok(f)
}

/// The best `n` rows by `key`, as links.
fn best(videos: &[Video], n: usize, key: impl Fn(&Video) -> f64) -> Vec<String> {
    let mut v: Vec<&Video> = videos.iter().collect();
    v.sort_by(|a, b| key(b).total_cmp(&key(a)));
    v.into_iter().take(n).map(|v| v.url.clone()).collect()
}

/// Newest uploads listed on a channel's pages, as watch links.
fn uploads(channel: &str, kind: VideoKind, count: usize) -> anyhow::Result<Vec<String>> {
    let url = channel_url(channel)?;
    let tabs: &[&str] = match kind {
        VideoKind::Shorts => &["shorts"],
        VideoKind::Long => &["videos"],
        VideoKind::Any => &["shorts", "videos"],
    };
    let pages: Vec<String> = tabs.iter().map(|t| format!("{url}/{t}")).collect();
    let rows = run_yt_dlp(
        &["--flat-playlist", "--playlist-end", &count.to_string()],
        &pages,
    )
    .map_err(|e| anyhow::anyhow!("{channel}: {e}"))?;
    Ok(rows
        .iter()
        .filter_map(|v| video_url(v["id"].as_str()?).ok())
        .collect())
}

/// Studies each phrase; best `opportunity` first.
pub fn keywords(q: &KeywordQuery) -> anyhow::Result<Vec<KeywordReport>> {
    if q.keywords.is_empty() || q.keywords.len() > 5 {
        anyhow::bail!("give 1 to 5 keywords");
    }
    let country = two_letters(q.country.as_deref(), "US")?;
    let language = two_letters(q.language.as_deref(), "en")?;
    if let Some(c) = &q.channel {
        channel_url(c)?;
    }
    let mut phrases: Vec<String> = Vec::new();
    for k in &q.keywords {
        let k = clean_phrase(k)?;
        if !phrases.iter().any(|p| p.to_lowercase() == k.to_lowercase()) {
            phrases.push(k);
        }
    }
    let (found, interest, own) = std::thread::scope(|s| {
        let interest = s.spawn(|| live::interest(&phrases, q.country.as_deref()));
        let own = q
            .channel
            .as_ref()
            .map(|c| s.spawn(|| uploads(c, q.kind, 200)));
        let found: Vec<_> = phrases
            .iter()
            .map(|k| find(k.clone(), q, &country, &language))
            .collect();
        let fail = || anyhow::anyhow!("lookup crashed");
        (
            found,
            interest.join().unwrap_or_else(|_| Err(fail())),
            own.map(|j| j.join().unwrap_or_else(|_| Err(fail()))),
        )
    });
    let mut found = found.into_iter().collect::<anyhow::Result<Vec<Found>>>()?;
    match interest {
        Ok(i) => {
            let top = i.iter().map(|i| i.average).fold(0.0, f64::max);
            for (f, i) in found.iter_mut().zip(i) {
                if phrases.len() > 1 && top > 0.0 {
                    f.relative_interest = Some(i.average / top * 100.0);
                }
                f.interest = Some(i);
            }
        }
        Err(e) => {
            for f in &mut found {
                f.notes.push(format!(
                    "no Google Trends data, so the score leaves out search interest: {e}"
                ));
            }
        }
    }
    // Full pages add the channel, its size, exact numbers and tags.
    let mut links: Vec<String> = Vec::new();
    for f in &found {
        let speed = |v: &Video| v.views_per_day.unwrap_or(-1.0);
        for l in best(&f.ranking, 8, speed)
            .into_iter()
            .chain(best(&f.fresh, 4, speed))
        {
            if !links.contains(&l) {
                links.push(l);
            }
        }
    }
    match details(&links) {
        Ok(full) => {
            for v in found
                .iter_mut()
                .flat_map(|f| f.ranking.iter_mut().chain(f.fresh.iter_mut()))
            {
                if let Some(d) = full.iter().find(|d| d.url == v.url) {
                    *v = d.clone();
                }
            }
        }
        Err(e) => {
            for f in &mut found {
                f.notes.push(format!("video pages could not be read: {e}"));
            }
        }
    }
    let mut out = Vec::new();
    for mut f in found {
        let mut position = None;
        match &own {
            Some(Ok(own)) => {
                position = f
                    .ranking
                    .iter()
                    .position(|v| own.contains(&v.url))
                    .map(|i| i + 1);
            }
            Some(Err(e)) => f.notes.push(format!("your position is unknown: {e}")),
            None => {}
        }
        let mut r = score(f);
        r.your_position = position;
        out.push(r);
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.opportunity));
    Ok(out)
}

/// Works out the numbers of a [`ChannelReport`] from its uploads.
fn rank_channel(mut videos: Vec<Video>) -> ChannelReport {
    let mut notes = Vec::new();
    let views = |young: bool| -> Vec<f64> {
        videos
            .iter()
            .filter(|v| young || v.age_days.is_some_and(|d| d >= 2.0))
            .filter_map(|v| v.views.map(|n| n as f64))
            .collect()
    };
    let mut base = views(false);
    if base.len() < 3 {
        base = views(true);
        notes.push("few uploads are two days old, so the median includes newer ones".to_owned());
    }
    let m = median(base).filter(|m| *m > 0.0);
    for v in &mut videos {
        v.outlier = v
            .views
            .zip(m)
            .map(|(n, m)| (n as f64 / m * 100.0).round() / 100.0);
    }
    let k = |v: &Video| v.outlier.unwrap_or(-1.0);
    videos.sort_by(|a, b| k(b).total_cmp(&k(a)));
    ChannelReport {
        channel: videos
            .first()
            .map(|v| v.channel.clone())
            .unwrap_or_default(),
        subscribers: videos.iter().find_map(|v| v.subscribers),
        videos_read: videos.len(),
        median_views: m.map(|m| m as u64),
        tags: count_tags(&videos, 2, 30),
        videos,
        notes,
    }
}

/// Reads each channel's newest uploads and ranks them against its median.
pub fn channels(q: &ChannelQuery) -> anyhow::Result<Vec<ChannelReport>> {
    if q.channels.is_empty() || q.channels.len() > 5 {
        anyhow::bail!("give 1 to 5 channels");
    }
    let count = q.count.unwrap_or(12).clamp(3, 30);
    for c in &q.channels {
        channel_url(c)?;
    }
    let mut out = Vec::new();
    for name in &q.channels {
        let found = uploads(name, q.kind, count)?;
        if found.is_empty() {
            anyhow::bail!("{name}: no uploads of this kind");
        }
        let mut videos = details(&found).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        let missing = found.len().saturating_sub(videos.len());
        let tracked = if q.track {
            niche::track(&mut videos)
        } else {
            None
        };
        let mut r = rank_channel(videos);
        r.notes.extend(tracked);
        if missing > 0 {
            r.notes.push(format!(
                "{missing} uploads could not be read (private, members-only, age-restricted or live)"
            ));
        }
        out.push(r);
    }
    Ok(out)
}

/// Reads public facts and tags of specific videos.
pub fn videos(q: &VideoQuery) -> anyhow::Result<Vec<Video>> {
    if q.videos.is_empty() || q.videos.len() > 10 {
        anyhow::bail!("give 1 to 10 videos");
    }
    let urls = q
        .videos
        .iter()
        .map(|v| video_url(v))
        .collect::<anyhow::Result<Vec<_>>>()?;
    details(&urls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn video(title: &str, views: u64, age: f64, tags: &[&str]) -> Video {
        Video {
            title: title.into(),
            views: Some(views),
            age_days: Some(age),
            views_per_day: Some(views as f64 / age.max(1.0)),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            ..Video::default()
        }
    }

    #[test]
    fn channels_and_videos_only_resolve_to_youtube() {
        for (s, want) in [
            ("@Some.Name_1", "https://www.youtube.com/@Some.Name_1"),
            (
                "https://www.youtube.com/@abc/shorts?x=1",
                "https://www.youtube.com/@abc",
            ),
            (
                "UCabcdefghijklmnopqrstuv",
                "https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv",
            ),
            (
                "https://youtube.com/channel/UCabcdefghijklmnopqrstuv/videos",
                "https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv",
            ),
            // Copied without the scheme.
            ("www.youtube.com/@abc", "https://www.youtube.com/@abc"),
            ("youtube.com/@abc/videos", "https://www.youtube.com/@abc"),
        ] {
            assert_eq!(channel_url(s).unwrap(), want, "{s}");
        }
        for s in [
            "",
            "@",
            "name",
            "--exec=x",
            "@a b",
            "https://evil.com/@abc",
            "evil.com/@abc",
            "file:///etc/passwd",
        ] {
            assert!(channel_url(s).is_err(), "{s}");
        }
        let want = "https://www.youtube.com/watch?v=abcDEF_-123";
        for s in [
            "abcDEF_-123",
            "https://youtu.be/abcDEF_-123?t=4",
            "https://www.youtube.com/watch?list=x&v=abcDEF_-123",
            "https://youtube.com/shorts/abcDEF_-123",
            "youtu.be/abcDEF_-123",
            "https://www.youtu.be/abcDEF_-123",
            "youtube.com/watch?v=abcDEF_-123",
            "m.youtube.com/shorts/abcDEF_-123?feature=share",
        ] {
            assert_eq!(video_url(s).unwrap(), want, "{s}");
        }
        for s in [
            "",
            "short",
            "https://evil.com/watch?v=abcDEF_-123",
            "evil.com/watch?v=abcDEF_-123",
            "notyoutu.be/abcDEF_-123",
            "https://youtu.be/",
        ] {
            assert!(video_url(s).is_err(), "{s}");
        }
    }

    #[test]
    fn suggestions_and_rows_parse() {
        let s = parse_suggestions(r#"["a",["a b","a c"],[],{"x":1}]"#).unwrap();
        assert_eq!(s, ["a b", "a c"]);
        assert!(parse_suggestions("{}").is_err());
        let row = json!({"id": "abcDEF_-123", "title": "T", "channel": "C", "view_count": 500,
            "timestamp": 1000.0, "duration": 30, "tags": ["X"]});
        let v = parse_video(&row, 1000.0 + 10.0 * DAY_S).unwrap();
        assert_eq!(
            (v.age_days, v.views_per_day, v.likes),
            (Some(10.0), Some(50.0), None)
        );
        // Under a day old counts as one day; no date means no rate.
        let v = parse_video(&row, 1000.0 + 0.1 * DAY_S).unwrap();
        assert_eq!(v.views_per_day, Some(500.0));
        let v = parse_video(&json!({"id": "abcDEF_-123", "view_count": 5}), 0.0).unwrap();
        assert_eq!(v.views_per_day, None);
        assert!(parse_video(&json!({"id": "a channel row"}), 0.0).is_none());
    }

    #[test]
    fn scores_follow_demand_and_competition() {
        assert_eq!(demand_score(0.0), 0);
        assert_eq!(demand_score(10.0), 21);
        assert_eq!(demand_score(1e9), 100);
        assert_eq!(competition_score(0.0, 0.0, Some(0.0)), 0);
        assert_eq!(competition_score(1.0, 1e9, Some(1.0)), 100);
        assert_eq!(competition_score(0.0, 0.0, None), 15);
        assert_eq!(opportunity_score(50, None, 50), 50);
        assert_eq!(opportunity_score(50, Some(100.0), 50), 60);
        let mut small = video("catfood", 3000, 3000.0, &["Cat Toys", "other"]);
        small.subscribers = Some(500);
        let mut big = video("food for a CAT!", 100, 10.0, &["cat toys"]);
        big.subscribers = Some(1_000_000);
        let r = score(Found {
            keyword: "Cat Food".into(),
            suggestions: vec!["cat food".into(), "best cat food".into(), "dog".into()],
            ranking: vec![big, video("dogs", 9000, 30.0, &[]), small],
            ..Found::default()
        });
        assert_eq!(r.small_channel_wins, 1);
        assert_eq!(r.tag_ideas, ["cat food", "best cat food", "cat toys"]);
        assert!(r.is_suggested);
        assert_eq!((r.exact_titles, r.recent, r.results), (1, 2, 3));
        assert_eq!(
            (r.median_views, r.median_views_per_day),
            (Some(3000), Some(10.0))
        );
        assert_eq!(r.top_videos[0].title, "dogs");
        assert_eq!(r.notes.len(), 1);
        let none = score(Found::default());
        assert_eq!((none.opportunity, none.median_views), (0, None));
    }

    #[test]
    fn outliers_are_measured_against_settled_uploads() {
        let r = rank_channel(vec![
            video("new", 50, 0.5, &["A"]),
            video("normal", 100, 10.0, &["a", "b"]),
            video("hit", 1000, 20.0, &["a"]),
            video("low", 80, 30.0, &[]),
        ]);
        assert_eq!(r.median_views, Some(100));
        assert_eq!(
            (r.videos[0].title.as_str(), r.videos[0].outlier),
            ("hit", Some(10.0))
        );
        assert_eq!(
            r.tags,
            [TagCount {
                tag: "a".into(),
                used_by: 3
            }]
        );
        assert!(r.notes.is_empty());
        assert_eq!(rank_channel(vec![]).median_views, None);
    }

    #[test]
    fn bad_input_is_refused_before_any_request() {
        let q = |v| serde_json::from_value::<KeywordQuery>(v).unwrap();
        assert!(keywords(&q(json!({"keywords": []}))).is_err());
        assert!(keywords(&q(json!({"keywords": ["  "]}))).is_err());
        assert!(keywords(&q(json!({"keywords": ["a"], "country": "US&x=1"}))).is_err());
        assert!(
            keywords(&q(
                json!({"keywords": ["a"], "channel": "https://evil.com/"})
            ))
            .is_err()
        );
        assert!(
            serde_json::from_value::<KeywordQuery>(json!({"keywords": ["a"], "volume": 1}))
                .is_err()
        );
        assert!(VideoKind::Shorts.accepts(Some(180.0)) && !VideoKind::Shorts.accepts(None));
        assert!(VideoKind::Long.accepts(Some(181.0)) && VideoKind::Any.accepts(None));
    }

    #[test]
    fn parallel_keeps_order() {
        let n: Vec<u32> = (0..11).collect();
        assert_eq!(
            parallel(&n, |x| x * 2),
            n.iter().map(|x| x * 2).collect::<Vec<_>>()
        );
    }
}
