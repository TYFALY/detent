//! Live public data `yt-dlp` does not give: YouTube's Shorts search results
//! and Google Trends' interest in YouTube searches. Both are unofficial.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::{DAY_S, Video, is_id, round1};
use crate::broll;

const AGENT: &str = "User-Agent: Mozilla/5.0";

/// Reads "1.2 thousand views", "54,321 views", "1 view" or "No views".
fn parse_views(s: &str) -> Option<u64> {
    let s = s.trim().to_lowercase();
    let n = s.strip_suffix("views").or(s.strip_suffix("view"))?.trim();
    if n == "no" {
        return Some(0);
    }
    let (n, unit) = match n.split_once(' ') {
        Some((n, "thousand")) => (n, 1e3),
        Some((n, "million")) => (n, 1e6),
        Some((n, "billion")) => (n, 1e9),
        Some(_) => return None,
        None => (n, 1.0),
    };
    let n: f64 = n.replace(',', "").parse().ok()?;
    Some((n * unit).round() as u64)
}

/// Reads "2 weeks ago" as days.
fn parse_age(s: &str) -> Option<f64> {
    let mut p = s.trim().strip_suffix("ago")?.split_whitespace();
    let n: f64 = p.next()?.parse().ok()?;
    let days = match p.next()?.trim_end_matches('s') {
        "second" => 1.0 / DAY_S,
        "minute" => 1.0 / 1440.0,
        "hour" => 1.0 / 24.0,
        "day" => 1.0,
        "week" => 7.0,
        "month" => 30.0,
        "year" => 365.0,
        _ => return None,
    };
    Some(n * days)
}

/// Reads one Shorts tile. Its label is "TITLE, VIEWS, AGE - play Short".
fn parse_tile(v: &Value) -> Option<Video> {
    let id = v
        .pointer("/onTap/innertubeCommand/reelWatchEndpoint/videoId")?
        .as_str()
        .filter(|s| is_id(s, 11))?;
    let label = v["accessibilityText"].as_str()?;
    let label = label.rsplit_once(" - ").map_or(label, |(l, _)| l);
    let mut parts = label.rsplitn(3, ", ");
    let age = parse_age(parts.next()?);
    let views = parse_views(parts.next()?);
    let title = parts.next()?.to_owned();
    Some(Video {
        title,
        url: format!("https://www.youtube.com/watch?v={id}"),
        views,
        age_days: age.map(round1),
        views_per_day: views.zip(age).map(|(n, d)| round1(n as f64 / d.max(1.0))),
        ..Video::default()
    })
}

fn tiles(v: &Value, out: &mut Vec<Video>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                if k == "shortsLockupViewModel" {
                    if let Some(s) = parse_tile(v)
                        && !out.iter().any(|x| x.url == s.url)
                    {
                        out.push(s);
                    }
                } else {
                    tiles(v, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| tiles(v, out)),
        _ => {}
    }
}

/// Shorts ranking for `phrase`, in YouTube's order, with rounded views and
/// ages. `this_month` keeps uploads from the last month.
pub(super) fn shorts(phrase: &str, country: &str, this_month: bool) -> anyhow::Result<Vec<Video>> {
    // YouTube's own "Shorts" and "Shorts, this month" search filters. The
    // language stays English because views and ages are read from text.
    let filter = if this_month {
        "EgQIBBAJ"
    } else {
        "EgIQCQ%3D%3D"
    };
    let body = json!({
        "context": {"client": {"clientName": "WEB", "clientVersion": "2.20261201.00.00",
            "hl": "en", "gl": country.to_uppercase()}},
        "query": phrase,
        "params": filter,
    });
    let text = broll::curl_with(
        "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
        &[
            AGENT.to_owned(),
            "Content-Type: application/json".to_owned(),
        ],
        None,
        &[("data-raw", &body.to_string())],
    )?;
    let mut out = Vec::new();
    tiles(&serde_json::from_str(&text)?, &mut out);
    Ok(out)
}

/// A search people also make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelatedSearch {
    /// The phrase.
    pub query: String,
    /// Growth over the period ("+140%", "Breakout"); empty for a popular
    /// search that is not rising.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub growth: String,
}

/// Google Trends' view of one phrase over the last 90 days.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Interest {
    /// Average 0-100 interest. 100 is the busiest day of the busiest phrase
    /// in the same request, so it only compares phrases asked together.
    pub average: f64,
    /// Last 28 days against the 28 before, in percent. Missing when interest
    /// is too low to tell.
    pub change_pct: Option<f64>,
    /// Related YouTube searches, rising ones first.
    pub related: Vec<RelatedSearch>,
}

/// Trends responses start with a line that is not JSON.
fn trends_json(s: &str) -> anyhow::Result<Value> {
    let start = s
        .find('{')
        .ok_or_else(|| anyhow::anyhow!("unexpected Google Trends response"))?;
    Ok(serde_json::from_str(&s[start..])?)
}

fn read_timeline(v: &Value, count: usize) -> Vec<Interest> {
    let days: Vec<&Value> = v["default"]["timelineData"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["isPartial"] != true)
        .collect();
    (0..count)
        .map(|i| {
            let n: Vec<f64> = days
                .iter()
                .map(|d| d["value"][i].as_f64().unwrap_or(0.0))
                .collect();
            let mean = |s: &[f64]| s.iter().sum::<f64>() / s.len().max(1) as f64;
            let change_pct = (n.len() >= 56)
                .then(|| {
                    let (before, last) = n[n.len() - 56..].split_at(28);
                    (mean(before), mean(last))
                })
                .filter(|(b, _)| *b >= 5.0)
                .map(|(b, l)| ((l / b - 1.0) * 100.0).round());
            Interest {
                average: round1(mean(&n)),
                change_pct,
                related: Vec::new(),
            }
        })
        .collect()
}

fn read_related(v: &Value) -> Vec<RelatedSearch> {
    let list = |i: usize, rising: bool| {
        v["default"]["rankedList"][i]["rankedKeyword"]
            .as_array()
            .into_iter()
            .flatten()
            .take(10)
            .filter_map(move |q| {
                Some(RelatedSearch {
                    query: q["query"].as_str()?.to_owned(),
                    growth: if rising {
                        q["formattedValue"].as_str().unwrap_or_default().to_owned()
                    } else {
                        String::new()
                    },
                })
            })
    };
    let mut out: Vec<RelatedSearch> = list(1, true).collect();
    for r in list(0, false) {
        if !out.iter().any(|o| o.query == r.query) {
            out.push(r);
        }
    }
    out
}

/// Deletes the anonymous visitor cookie when a lookup ends.
struct Jar(PathBuf);

impl Drop for Jar {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn get(url: &str, option: &str, jar: &Path) -> anyhow::Result<String> {
    broll::curl_with(
        url,
        &[AGENT.to_owned()],
        None,
        &[(option, &jar.to_string_lossy())],
    )
}

/// Interest in up to five phrases on YouTube, in the same order. `country`
/// is worldwide when missing. Trends answers only visitors with a cookie, so
/// a fresh anonymous one is fetched and thrown away.
pub(super) fn interest(phrases: &[String], country: Option<&str>) -> anyhow::Result<Vec<Interest>> {
    let geo = country.unwrap_or_default().to_uppercase();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let jar =
        Jar(std::env::temp_dir().join(format!("detent-trends-{}-{nanos}.txt", std::process::id())));
    get(
        "https://trends.google.com/trends/?geo=US",
        "cookie-jar",
        &jar.0,
    )?;
    let items: Vec<Value> = phrases
        .iter()
        .map(|p| json!({"keyword": p, "geo": geo, "time": "today 3-m"}))
        .collect();
    let req = json!({"comparisonItem": items, "category": 0, "property": "youtube"});
    let base = "https://trends.google.com/trends/api";
    let q = |v: &Value| broll::encode(&v.to_string());
    let page = trends_json(&get(
        &format!("{base}/explore?hl=en-US&tz=0&req={}", q(&req)),
        "cookie",
        &jar.0,
    )?)?;
    let mut out = Vec::new();
    let mut related = Vec::new();
    for w in page["widgets"].as_array().into_iter().flatten() {
        let id = w["id"].as_str().unwrap_or_default();
        let kind = match id {
            "TIMESERIES" => "multiline",
            _ if id.starts_with("RELATED_QUERIES") => "relatedsearches",
            _ => continue,
        };
        let body = get(
            &format!(
                "{base}/widgetdata/{kind}?hl=en-US&tz=0&token={}&req={}",
                broll::encode(w["token"].as_str().unwrap_or_default()),
                q(&w["request"])
            ),
            "cookie",
            &jar.0,
        );
        if kind == "multiline" {
            out = read_timeline(&trends_json(&body?)?, phrases.len());
        } else {
            // Related searches are a bonus: the numbers stand without them.
            let list = body.and_then(|b| trends_json(&b)).map(|v| read_related(&v));
            related.push(list.unwrap_or_default());
        }
    }
    if out.is_empty() {
        anyhow::bail!("Google Trends returned no data");
    }
    for (o, r) in out.iter_mut().zip(related) {
        o.related = r;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_become_numbers() {
        for (s, n) in [
            ("1.2 thousand views", Some(1200)),
            ("1 million views", Some(1_000_000)),
            ("54,321 views", Some(54_321)),
            ("1 view", Some(1)),
            ("No views", Some(0)),
            ("many views", None),
            ("3 lakh views", None),
        ] {
            assert_eq!(parse_views(s), n, "{s}");
        }
        assert_eq!(parse_age("2 weeks ago"), Some(14.0));
        assert_eq!(parse_age("1 year ago"), Some(365.0));
        assert_eq!(parse_age("12 hours ago"), Some(0.5));
        assert_eq!(parse_age("soon"), None);
    }

    #[test]
    fn tiles_are_found_once_and_keep_commas_in_titles() {
        let tile = |id: &str| {
            json!({"shortsLockupViewModel": {
                "accessibilityText": "Red, blue, 3,000 cats - live, 20 thousand views, 4 days ago - play Short",
                "onTap": {"innertubeCommand": {"reelWatchEndpoint": {"videoId": id}}}}})
        };
        let mut out = Vec::new();
        tiles(
            &json!({"a": [tile("abcDEF_-123"), {"b": tile("abcDEF_-123")}, tile("bad")]}),
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "Red, blue, 3,000 cats - live");
        assert_eq!(
            (out[0].views, out[0].views_per_day),
            (Some(20_000), Some(5000.0))
        );
    }

    #[test]
    fn trends_are_read() {
        let day = |a: u32, b: u32| json!({"value": [a, b]});
        let mut days = vec![day(20, 1); 40];
        days.extend(vec![day(30, 2); 28]);
        days.push(json!({"value": [0, 0], "isPartial": true}));
        let v = trends_json(&format!(
            ")]}}',\n{}",
            json!({"default": {"timelineData": days}})
        ))
        .unwrap();
        let t = read_timeline(&v, 2);
        assert_eq!(t[0].change_pct, Some(50.0));
        // Too little interest to call a direction.
        assert_eq!(t[1].change_pct, None);
        assert_eq!(t[0].average, 24.1);
        let r = read_related(&json!({"default": {"rankedList": [
            {"rankedKeyword": [{"query": "a", "formattedValue": "100"}, {"query": "b"}]},
            {"rankedKeyword": [{"query": "b", "formattedValue": "+50%"}]}]}}));
        let got: Vec<_> = r
            .iter()
            .map(|r| (r.query.as_str(), r.growth.as_str()))
            .collect();
        assert_eq!(got, [("b", "+50%"), ("a", "")]);
        assert!(trends_json("nope").is_err());
    }
}
