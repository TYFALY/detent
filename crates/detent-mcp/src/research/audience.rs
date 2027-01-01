//! What viewers ask for in the comments. Names are never kept.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{parallel, run_yt_dlp, video_url};

/// `audience_research` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudienceQuery {
    /// 1-10 video links or ids.
    #[schemars(length(min = 1, max = 10))]
    pub videos: Vec<String>,
}

/// One comment, without its author.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Comment {
    /// Text, cut at 300 characters.
    pub text: String,
    /// Likes.
    pub likes: u64,
    /// The video it is under.
    pub video: String,
}

/// What viewers said, most liked first.
#[derive(Debug, Clone, Serialize)]
pub struct AudienceReport {
    /// Comments read (up to 100 top-level ones per video).
    pub comments_read: usize,
    /// Things viewers ask the creator to make.
    pub requests: Vec<Comment>,
    /// Questions.
    pub questions: Vec<Comment>,
    /// The most liked other comments.
    pub top_comments: Vec<Comment>,
    /// Anything missing or uncertain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

const REQUESTS: &[&str] = &[
    "can you do",
    "can you make",
    "could you",
    "do a video",
    "do one on",
    "do one about",
    "make a video",
    "make one",
    "next video",
    "part 2",
    "please do",
    "please make",
    "should do",
    "should make",
    "what about",
    "what if you",
    "you should",
];

fn parse(row: &Value) -> Vec<Comment> {
    let video = row["title"].as_str().unwrap_or_default();
    row["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["author_is_uploader"] != true)
        .filter_map(|c| {
            let text = c["text"].as_str()?;
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then(|| Comment {
                text: text.chars().take(300).collect(),
                likes: c["like_count"].as_u64().unwrap_or(0),
                video: video.to_owned(),
            })
        })
        .collect()
}

fn sort(mut all: Vec<Comment>) -> AudienceReport {
    all.sort_by_key(|c| std::cmp::Reverse(c.likes));
    let comments_read = all.len();
    let (mut requests, mut questions, mut top) = (Vec::new(), Vec::new(), Vec::new());
    for c in all {
        let t = c.text.to_lowercase();
        let (list, max) = if REQUESTS.iter().any(|r| t.contains(r)) {
            (&mut requests, 20)
        } else if t.contains('?') {
            (&mut questions, 25)
        } else {
            (&mut top, 15)
        };
        if list.len() < max {
            list.push(c);
        }
    }
    AudienceReport {
        comments_read,
        requests,
        questions,
        top_comments: top,
        notes: Vec::new(),
    }
}

/// Reads the top comments of each video.
pub fn audience(q: &AudienceQuery) -> anyhow::Result<AudienceReport> {
    if q.videos.is_empty() || q.videos.len() > 10 {
        anyhow::bail!("give 1 to 10 videos");
    }
    let urls = q
        .videos
        .iter()
        .map(|v| video_url(v))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let rows = parallel(&urls, |u| {
        run_yt_dlp(
            &[
                "--write-comments",
                "--extractor-args",
                "youtube:max_comments=100,100,0,0;comment_sort=top",
            ],
            std::slice::from_ref(u),
        )
    });
    let mut all = Vec::new();
    let mut notes = Vec::new();
    for (url, r) in urls.iter().zip(rows) {
        match r {
            Ok(r) => all.extend(r.iter().flat_map(parse)),
            Err(e) => notes.push(format!("{url}: {e}")),
        }
    }
    if notes.len() == urls.len() {
        anyhow::bail!("{}", notes.join("; "));
    }
    let mut r = sort(all);
    r.notes = notes;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_are_sorted_into_requests_and_questions_without_names() {
        let row = json!({"title": "T", "comments": [
            {"text": "nice", "like_count": 5, "author": "@someone"},
            {"text": "You should do\n the dog one", "like_count": 2},
            {"text": "why red?", "like_count": 9},
            {"text": "pinned question?", "like_count": 99, "author_is_uploader": true},
            {"text": " "},
        ]});
        let r = sort(parse(&row));
        assert_eq!(r.comments_read, 3);
        assert_eq!(r.requests[0].text, "You should do the dog one");
        assert_eq!(r.questions[0].text, "why red?");
        assert_eq!(r.top_comments[0].likes, 5);
        assert!(!serde_json::to_string(&r).unwrap().contains("someone"));
        let long = json!({"comments": [{"text": "é".repeat(400)}]});
        assert_eq!(parse(&long)[0].text.chars().count(), 300);
    }

    #[test]
    fn bad_links_are_refused() {
        for v in [vec![], vec!["https://evil.com/x".to_owned()]] {
            assert!(audience(&AudienceQuery { videos: v }).is_err());
        }
    }
}
