//! Stock B-roll: search Pexels or Pixabay and download the results as local
//! files that `inserts` can use. Both services are free but need a free API
//! key: `PEXELS_API_KEY` (pexels.com/api) or `PIXABAY_API_KEY`
//! (pixabay.com/api/docs).
//!
//! Requests go through `curl` with the URL and key passed on stdin (`-K -`),
//! so the key never shows up in the process list.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stock library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Provider {
    /// pexels.com (`PEXELS_API_KEY`).
    Pexels,
    /// pixabay.com (`PIXABAY_API_KEY`).
    Pixabay,
}

impl Provider {
    fn key_var(self) -> &'static str {
        match self {
            Self::Pexels => "PEXELS_API_KEY",
            Self::Pixabay => "PIXABAY_API_KEY",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pexels => "pexels",
            Self::Pixabay => "pixabay",
        }
    }
}

/// Picture shape to search for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Orientation {
    /// Taller than wide (9:16 shorts).
    #[default]
    Portrait,
    /// Wider than tall.
    Landscape,
    /// About square.
    Square,
}

/// Videos or photos.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MediaKind {
    /// Short stock clips (MP4).
    #[default]
    Video,
    /// Stock photos (JPEG).
    Photo,
}

/// A B-roll search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrollQuery {
    /// What to show, in a few concrete English words ("city traffic at
    /// night", "hands typing on laptop"). Concrete nouns find better footage
    /// than ideas ("success", "growth").
    pub query: String,
    /// How many results to download (1-6, default 3).
    #[serde(default = "default_count")]
    #[schemars(range(min = 1, max = 6))]
    pub count: usize,
    /// Shape (default `Portrait`, for 9:16 shorts).
    #[serde(default)]
    pub orientation: Orientation,
    /// Videos (default) or photos.
    #[serde(default)]
    pub kind: MediaKind,
    /// Library; default the first one with an API key set (Pexels first).
    #[serde(default)]
    pub provider: Option<Provider>,
}

fn default_count() -> usize {
    3
}

/// One downloaded result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrollItem {
    /// Local file, ready for `inserts[].path`.
    pub path: String,
    /// Video or photo.
    pub kind: MediaKind,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// Seconds (videos).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
    /// What the library says it shows (Pexels alt text or Pixabay tags).
    pub description: String,
    /// Credit line (not required by either licence, but good practice).
    pub credit: String,
    /// The page on the library's site.
    pub page_url: String,
}

/// A search result before download.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Library id.
    pub id: String,
    /// File to download.
    pub url: String,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// Seconds (videos).
    pub duration_s: Option<f64>,
    /// Alt text or tags.
    pub description: String,
    /// Credit line.
    pub credit: String,
    /// Library page.
    pub page_url: String,
}

fn num(v: &Value) -> u32 {
    v.as_u64()
        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Picks the rendition to download: the smallest whose short side is at
/// least 1080 px (enough for a 1080x1920 card or cutaway, without pulling a
/// 4K file), else the largest available.
fn pick_rendition(files: &[(String, u32, u32)]) -> Option<(String, u32, u32)> {
    let short = |f: &(String, u32, u32)| f.1.min(f.2);
    files
        .iter()
        .filter(|f| short(f) >= 1080)
        .min_by_key(|f| u64::from(f.1) * u64::from(f.2))
        .or_else(|| files.iter().max_by_key(|f| u64::from(f.1) * u64::from(f.2)))
        .cloned()
}

/// Parses a Pexels `videos/search` or `v1/search` response.
pub fn parse_pexels(body: &str, kind: MediaKind) -> anyhow::Result<Vec<Candidate>> {
    let v: Value = serde_json::from_str(body)?;
    let mut out = Vec::new();
    match kind {
        MediaKind::Video => {
            for item in v["videos"].as_array().into_iter().flatten() {
                let files: Vec<(String, u32, u32)> = item["video_files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|f| f["file_type"].as_str() == Some("video/mp4"))
                    .filter_map(|f| {
                        let link = f["link"].as_str()?.to_owned();
                        Some((link, num(&f["width"]), num(&f["height"])))
                    })
                    .filter(|f| f.1 > 0 && f.2 > 0)
                    .collect();
                let Some((url, width, height)) = pick_rendition(&files) else {
                    continue;
                };
                out.push(Candidate {
                    id: text(&item["id"]),
                    url,
                    width,
                    height,
                    duration_s: item["duration"].as_f64(),
                    description: text(&item["url"])
                        .rsplit('/')
                        .find(|s| !s.is_empty())
                        .unwrap_or_default()
                        .rsplit_once('-')
                        .map_or_else(String::new, |(d, _)| d.replace('-', " ")),
                    credit: format!("Video by {} on Pexels", text(&item["user"]["name"])),
                    page_url: text(&item["url"]),
                });
            }
        }
        MediaKind::Photo => {
            for item in v["photos"].as_array().into_iter().flatten() {
                let (w, h) = (num(&item["width"]), num(&item["height"]));
                // `large2x` is 940 px wide at 2x DPR (1880 px); the original
                // can be 6000+ px.
                let url = text(&item["src"]["large2x"]);
                let url = if url.is_empty() {
                    text(&item["src"]["original"])
                } else {
                    url
                };
                if url.is_empty() || w == 0 || h == 0 {
                    continue;
                }
                let scale = (1880.0 / f64::from(w)).min(1.0);
                out.push(Candidate {
                    id: text(&item["id"]),
                    url,
                    width: (f64::from(w) * scale) as u32,
                    height: (f64::from(h) * scale) as u32,
                    duration_s: None,
                    description: text(&item["alt"]),
                    credit: format!("Photo by {} on Pexels", text(&item["photographer"])),
                    page_url: text(&item["url"]),
                });
            }
        }
    }
    Ok(out)
}

/// Parses a Pixabay `api/videos/` or `api/` response.
pub fn parse_pixabay(body: &str, kind: MediaKind) -> anyhow::Result<Vec<Candidate>> {
    let v: Value = serde_json::from_str(body)?;
    let mut out = Vec::new();
    for item in v["hits"].as_array().into_iter().flatten() {
        let (url, width, height, duration_s) = match kind {
            MediaKind::Video => {
                let files: Vec<(String, u32, u32)> = ["large", "medium", "small", "tiny"]
                    .iter()
                    .filter_map(|k| {
                        let f = &item["videos"][k];
                        let u = f["url"].as_str().filter(|u| !u.is_empty())?;
                        Some((u.to_owned(), num(&f["width"]), num(&f["height"])))
                    })
                    .filter(|f| f.1 > 0 && f.2 > 0)
                    .collect();
                let Some((u, w, h)) = pick_rendition(&files) else {
                    continue;
                };
                (u, w, h, item["duration"].as_f64())
            }
            MediaKind::Photo => {
                let u = text(&item["largeImageURL"]);
                let (w, h) = (num(&item["imageWidth"]), num(&item["imageHeight"]));
                if u.is_empty() || w == 0 || h == 0 {
                    continue;
                }
                // largeImageURL is scaled to 1280 px on the long side.
                let k = (1280.0 / f64::from(w.max(h))).min(1.0);
                (
                    u,
                    (f64::from(w) * k) as u32,
                    (f64::from(h) * k) as u32,
                    None,
                )
            }
        };
        let what = if kind == MediaKind::Video {
            "Video"
        } else {
            "Image"
        };
        out.push(Candidate {
            id: text(&item["id"]),
            url,
            width,
            height,
            duration_s,
            description: text(&item["tags"]),
            credit: format!("{what} by {} on Pixabay", text(&item["user"])),
            page_url: text(&item["pageURL"]),
        });
    }
    Ok(out)
}

/// Percent-encodes a query-string value.
pub(crate) fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_owned(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Search URL (Pixabay's includes the key, so it is only ever passed on
/// stdin).
fn search_url(p: Provider, q: &BrollQuery, key: &str) -> String {
    let query = encode(q.query.trim());
    // Both APIs return results in relevance order; ask for a few spare
    // results in case some have no usable file.
    let per_page = (q.count + 3).clamp(3, 15);
    match p {
        Provider::Pexels => {
            let o = match q.orientation {
                Orientation::Portrait => "portrait",
                Orientation::Landscape => "landscape",
                Orientation::Square => "square",
            };
            let path = match q.kind {
                MediaKind::Video => "videos/search",
                MediaKind::Photo => "v1/search",
            };
            format!(
                "https://api.pexels.com/{path}?query={query}&orientation={o}&per_page={per_page}"
            )
        }
        Provider::Pixabay => {
            let o = match q.orientation {
                Orientation::Portrait => "vertical",
                Orientation::Landscape => "horizontal",
                Orientation::Square => "all",
            };
            match q.kind {
                // The video API has no orientation filter; results are
                // filtered after the search instead.
                MediaKind::Video => format!(
                    "https://pixabay.com/api/videos/?key={}&q={query}&per_page={per_page}&safesearch=true",
                    encode(key)
                ),
                MediaKind::Photo => format!(
                    "https://pixabay.com/api/?key={}&q={query}&image_type=photo&orientation={o}&per_page={per_page}&safesearch=true",
                    encode(key)
                ),
            }
        }
    }
}

/// Escapes a value for a curl config file.
fn cfg_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// GETs `url` with curl, URL and headers on stdin. `out` writes the body to a
/// file instead of returning it.
pub(crate) fn curl(url: &str, headers: &[String], out: Option<&Path>) -> anyhow::Result<String> {
    curl_with(url, headers, out, &[])
}

/// [`curl`] with more curl options, as `(long name, value)`.
pub(crate) fn curl_with(
    url: &str,
    headers: &[String],
    out: Option<&Path>,
    options: &[(&str, &str)],
) -> anyhow::Result<String> {
    let mut cfg = format!(
        "url = {}\nfail\nsilent\nshow-error\nlocation\nretry = 2\nconnect-timeout = 20\n",
        cfg_quote(url)
    );
    for h in headers {
        cfg.push_str(&format!("header = {}\n", cfg_quote(h)));
    }
    if let Some(o) = out {
        cfg.push_str(&format!("output = {}\n", cfg_quote(&o.to_string_lossy())));
    }
    for (k, v) in options {
        cfg.push_str(&format!("{k} = {}\n", cfg_quote(v)));
    }
    let mut child = Command::new("curl")
        .args(["-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("could not run curl ({e})"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(cfg.as_bytes())?;
    }
    let o = child.wait_with_output()?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        anyhow::bail!("request failed ({}): {}", o.status, err.trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The library to use: the requested one, else the first with a key.
fn choose(q: &BrollQuery) -> anyhow::Result<(Provider, String)> {
    let key = |p: Provider| {
        std::env::var(p.key_var())
            .ok()
            .filter(|k| !k.trim().is_empty())
    };
    let order = match q.provider {
        Some(p) => vec![p],
        None => vec![Provider::Pexels, Provider::Pixabay],
    };
    order
        .into_iter()
        .find_map(|p| key(p).map(|k| (p, k)))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "stock B-roll needs a free API key: set PEXELS_API_KEY (https://www.pexels.com/api/) \
                 or PIXABAY_API_KEY (https://pixabay.com/api/docs/) in the environment of detent \
                 (for Claude Code: claude mcp add detent -e PEXELS_API_KEY=... -- detent mcp)"
            )
        })
}

fn fits(c: &Candidate, o: Orientation) -> bool {
    let r = f64::from(c.width) / f64::from(c.height.max(1));
    match o {
        Orientation::Portrait => r < 0.9,
        Orientation::Landscape => r > 1.1,
        Orientation::Square => (0.8..=1.25).contains(&r),
    }
}

/// Downloads the first `count` candidates (shape-matching ones first) into
/// `dir`, reusing files already there.
pub fn download(
    provider: &str,
    kind: MediaKind,
    orientation: Orientation,
    mut cands: Vec<Candidate>,
    count: usize,
    dir: &Path,
) -> anyhow::Result<Vec<BrollItem>> {
    std::fs::create_dir_all(dir)?;
    cands.sort_by_key(|c| !fits(c, orientation));
    let ext = match kind {
        MediaKind::Video => "mp4",
        MediaKind::Photo => "jpg",
    };
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for c in cands {
        if out.len() >= count {
            break;
        }
        let id: String =
            c.id.chars()
                .filter(char::is_ascii_alphanumeric)
                .take(24)
                .collect();
        let path = dir.join(format!("broll-{provider}-{id}.{ext}"));
        if !path.is_file() {
            let part = path.with_extension(format!("{ext}.part"));
            match curl(&c.url, &[], Some(&part)) {
                Ok(_) => std::fs::rename(&part, &path)?,
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    errors.push(e.to_string());
                    continue;
                }
            }
        }
        out.push(BrollItem {
            path: path.to_string_lossy().into_owned(),
            kind,
            width: c.width,
            height: c.height,
            duration_s: c.duration_s,
            description: c.description,
            credit: c.credit,
            page_url: c.page_url,
        });
    }
    if out.is_empty() {
        match errors.first() {
            Some(e) => anyhow::bail!("no result could be downloaded: {e}"),
            None => anyhow::bail!("no results; try fewer or more concrete words"),
        }
    }
    Ok(out)
}

/// Searches and downloads B-roll into `dir`.
pub fn fetch(q: &BrollQuery, dir: &Path) -> anyhow::Result<Vec<BrollItem>> {
    if q.query.trim().is_empty() {
        anyhow::bail!("query is empty");
    }
    let count = q.count.clamp(1, 6);
    let (p, key) = choose(q)?;
    let url = search_url(p, q, &key);
    let headers = match p {
        Provider::Pexels => vec![format!("Authorization: {key}")],
        Provider::Pixabay => Vec::new(),
    };
    let body = curl(&url, &headers, None).map_err(|e| {
        // Never echo the URL: Pixabay's carries the key.
        anyhow::anyhow!("{} search failed: {e}", p.name())
    })?;
    let cands = match p {
        Provider::Pexels => parse_pexels(&body, q.kind)?,
        Provider::Pixabay => parse_pixabay(&body, q.kind)?,
    };
    download(p.name(), q.kind, q.orientation, cands, count, dir)
}

/// Default folder for downloads: `broll/` next to the index, else the
/// current directory.
pub fn default_dir(index_path: Option<&str>) -> PathBuf {
    index_path
        .and_then(|p| Path::new(p).parent())
        .map_or_else(|| PathBuf::from("broll"), |d| d.join("broll"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEXELS_VIDEOS: &str = r#"{"page":1,"per_page":4,"videos":[
      {"id":101,"width":1080,"height":1920,"duration":14,
       "url":"https://www.pexels.com/video/city-traffic-at-night-101/",
       "user":{"id":7,"name":"Ana Lee","url":"https://www.pexels.com/@ana"},
       "video_files":[
         {"id":1,"quality":"hd","file_type":"video/mp4","width":2160,"height":3840,"link":"https://v/101-4k.mp4"},
         {"id":2,"quality":"hd","file_type":"video/mp4","width":1080,"height":1920,"link":"https://v/101-hd.mp4"},
         {"id":3,"quality":"sd","file_type":"video/mp4","width":540,"height":960,"link":"https://v/101-sd.mp4"},
         {"id":4,"quality":null,"file_type":"video/webm","width":1080,"height":1920,"link":"https://v/101.webm"}]},
      {"id":102,"width":1280,"height":720,"duration":8,
       "url":"https://www.pexels.com/video/road-102/","user":{"name":"Bo"},
       "video_files":[{"id":5,"file_type":"video/mp4","width":1280,"height":720,"link":"https://v/102.mp4"}]},
      {"id":103,"user":{"name":"C"},"video_files":[]}]}"#;

    const PIXABAY_PHOTOS: &str = r#"{"total":2,"hits":[
      {"id":55,"pageURL":"https://pixabay.com/photos/laptop-55/","tags":"laptop, typing, desk",
       "largeImageURL":"https://p/55_1280.jpg","imageWidth":4000,"imageHeight":6000,"user":"dee"},
      {"id":56,"largeImageURL":"","imageWidth":10,"imageHeight":10,"user":"x"}]}"#;

    const PIXABAY_VIDEOS: &str = r#"{"hits":[{"id":9,"pageURL":"https://pixabay.com/videos/9/","tags":"ocean",
      "duration":21,"user":"eve","videos":{
        "large":{"url":"","width":0,"height":0},
        "medium":{"url":"https://p/9-m.mp4","width":1920,"height":1080},
        "small":{"url":"https://p/9-s.mp4","width":1280,"height":720}}}]}"#;

    #[test]
    fn pexels_videos_pick_the_1080p_mp4() {
        let c = parse_pexels(PEXELS_VIDEOS, MediaKind::Video).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].url, "https://v/101-hd.mp4");
        assert_eq!((c[0].width, c[0].height), (1080, 1920));
        assert_eq!(c[0].duration_s, Some(14.0));
        assert_eq!(c[0].credit, "Video by Ana Lee on Pexels");
        assert_eq!(c[0].description, "city traffic at night");
        // Nothing at 1080: the largest there is.
        assert_eq!(c[1].url, "https://v/102.mp4");
    }

    #[test]
    fn pixabay_parsing() {
        let p = parse_pixabay(PIXABAY_PHOTOS, MediaKind::Photo).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].width, p[0].height), (853, 1280));
        assert_eq!(p[0].credit, "Image by dee on Pixabay");
        let v = parse_pixabay(PIXABAY_VIDEOS, MediaKind::Video).unwrap();
        assert_eq!(v[0].url, "https://p/9-m.mp4");
        assert_eq!(v[0].duration_s, Some(21.0));
        assert!(parse_pexels("not json", MediaKind::Video).is_err());
    }

    #[test]
    fn urls_encode_the_query_and_keep_keys_out_of_pexels_urls() {
        let q = BrollQuery {
            query: "hands typing & coffee".into(),
            count: 2,
            orientation: Orientation::Portrait,
            kind: MediaKind::Video,
            provider: None,
        };
        let u = search_url(Provider::Pexels, &q, "SECRET");
        assert_eq!(
            u,
            "https://api.pexels.com/videos/search?query=hands+typing+%26+coffee&orientation=portrait&per_page=5"
        );
        assert!(!u.contains("SECRET"));
        let u = search_url(Provider::Pixabay, &q, "k&y");
        assert!(u.contains("key=k%26y"), "{u}");
        assert_eq!(cfg_quote(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn downloads_prefer_the_right_shape_and_reuse_files() {
        if crate::models::find_on_path("curl").is_none() {
            return;
        }
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let file_url = |name: &str| {
            let p = src.path().join(name);
            std::fs::write(&p, name.as_bytes()).unwrap();
            let s = p.display().to_string().replace('\\', "/");
            format!("file://{}{s}", if s.starts_with('/') { "" } else { "/" })
        };
        let cand = |id: &str, w, h, url: String| Candidate {
            id: id.into(),
            url,
            width: w,
            height: h,
            duration_s: Some(5.0),
            description: String::new(),
            credit: "c".into(),
            page_url: String::new(),
        };
        let cands = vec![
            cand("wide", 1920, 1080, file_url("wide.mp4")),
            cand("gone", 1080, 1920, "file:///definitely/not/here.mp4".into()),
            cand("tall", 1080, 1920, file_url("tall.mp4")),
        ];
        let got = download(
            "pexels",
            MediaKind::Video,
            Orientation::Portrait,
            cands.clone(),
            2,
            dst.path(),
        )
        .unwrap();
        let names: Vec<String> = got
            .iter()
            .map(|i| {
                Path::new(&i.path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        // Portrait first; the missing file is skipped, not fatal.
        assert_eq!(names, ["broll-pexels-tall.mp4", "broll-pexels-wide.mp4"]);
        assert_eq!(std::fs::read(&got[0].path).unwrap(), b"tall.mp4");
        assert!(
            std::fs::read_dir(dst.path())
                .unwrap()
                .all(|e| { !e.unwrap().file_name().to_string_lossy().ends_with(".part") })
        );
        // Nothing downloadable: a clear error.
        let err = download(
            "pexels",
            MediaKind::Video,
            Orientation::Portrait,
            vec![cands[1].clone()],
            1,
            dst.path(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("no result could be downloaded"), "{err}");
    }

    #[test]
    fn query_schema_is_strict() {
        assert!(serde_json::from_str::<BrollQuery>(r#"{"query":"x","zoom":1}"#).is_err());
        let q: BrollQuery = serde_json::from_str(r#"{"query":"x"}"#).unwrap();
        assert_eq!(
            (q.count, q.kind, q.orientation),
            (3, MediaKind::Video, Orientation::Portrait)
        );
    }
}
