//! `detent research`: prints what `detent_mcp::research` finds.

use clap::Subcommand;

/// What to research.
#[derive(Debug, Subcommand)]
pub enum ResearchCmd {
    /// Compare search phrases: suggestions, ranking videos, tags and scores.
    Keyword {
        /// 1-5 phrases, each in quotes.
        #[arg(required = true)]
        keywords: Vec<String>,
        /// Also look up "phrase a" ... "phrase z".
        #[arg(long)]
        expand: bool,
        /// Ranking videos to study.
        #[arg(long, value_enum, default_value_t = KindArg::Shorts)]
        kind: KindArg,
        /// Your channel, to see where it ranks.
        #[arg(long)]
        channel: Option<String>,
        /// Two-letter country (default: US suggestions, worldwide interest).
        #[arg(long)]
        country: Option<String>,
        /// Two-letter language for suggestions.
        #[arg(long, default_value = "en")]
        language: String,
        /// Print everything as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Rank a channel's newest uploads against its median views.
    Channel {
        /// 1-5 channels: @handle, UC... id or link.
        #[arg(required = true)]
        channels: Vec<String>,
        /// Uploads to read.
        #[arg(long, value_enum, default_value_t = KindArg::Shorts)]
        kind: KindArg,
        /// Newest uploads per channel (3-30).
        #[arg(short = 'n', long, default_value_t = 12)]
        count: usize,
        /// Save today's views and show what grew since the last tracked run.
        #[arg(long)]
        track: bool,
        /// Print everything as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Find what works across several channels: outliers, title words, lengths.
    Niche {
        /// 1-12 channels: @handle, UC... id or link.
        #[arg(required = true)]
        channels: Vec<String>,
        /// Uploads to read.
        #[arg(long, value_enum, default_value_t = KindArg::Shorts)]
        kind: KindArg,
        /// Newest uploads per channel (3-30).
        #[arg(short = 'n', long, default_value_t = 15)]
        count: usize,
        /// Save today's views and show what grew since the last tracked run.
        #[arg(long)]
        track: bool,
        /// Print everything as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List what viewers request and ask in the comments.
    Audience {
        /// 1-10 links or ids.
        #[arg(required = true)]
        videos: Vec<String>,
        /// Print everything as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a video's public numbers and tags.
    Video {
        /// 1-10 links or ids.
        #[arg(required = true)]
        videos: Vec<String>,
        /// Print everything as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Length of the videos to look at.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum KindArg {
    Shorts,
    Long,
    Any,
}

impl From<KindArg> for detent_mcp::research::VideoKind {
    fn from(k: KindArg) -> Self {
        match k {
            KindArg::Shorts => Self::Shorts,
            KindArg::Long => Self::Long,
            KindArg::Any => Self::Any,
        }
    }
}

/// `detent research`.
pub fn run(what: ResearchCmd) -> anyhow::Result<()> {
    use detent_mcp::research::{self, TagCount, Video};
    let n = |v: Option<u64>| v.map_or_else(|| "?".to_owned(), |v| v.to_string());
    let row = |v: &Video| {
        let day = v
            .views_per_day
            .map_or_else(|| "?".to_owned(), |d| format!("{d:.0}"));
        let out = v
            .outlier
            .map_or_else(String::new, |o| format!("{o:>6.1}x "));
        let who = match v.subscribers {
            Some(s) => format!("{}, {s} subscribers", v.channel),
            None if v.channel.is_empty() => "channel not read".to_owned(),
            None => v.channel.clone(),
        };
        println!(
            "  {out}{:>9} views {day:>7}/day  {}  ({})",
            n(v.views),
            v.title,
            who
        );
        if let Some(g) = &v.gained {
            println!(
                "      +{} views in {} h ({} an hour)",
                g.views, g.hours, g.per_hour
            );
        }
        println!("      {}", v.url);
    };
    let tags = |t: &[TagCount]| {
        if !t.is_empty() {
            let s: Vec<String> = t
                .iter()
                .map(|t| format!("{} ({})", t.tag, t.used_by))
                .collect();
            println!("  tags: {}", s.join(", "));
        }
    };
    let notes = |x: &[String]| x.iter().for_each(|m| println!("  note: {m}"));
    match what {
        ResearchCmd::Keyword {
            keywords,
            expand,
            kind,
            channel,
            country,
            language,
            json,
        } => {
            let r = research::keywords(&research::KeywordQuery {
                keywords,
                expand,
                kind: kind.into(),
                channel,
                country,
                language: Some(language),
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
                return Ok(());
            }
            for k in &r {
                println!(
                    "{}: opportunity {} (demand {}, competition {}){}",
                    k.keyword,
                    k.opportunity,
                    k.demand,
                    k.competition,
                    if k.is_suggested {
                        ", suggested by YouTube"
                    } else {
                        ""
                    }
                );
                println!(
                    "  {} ranking videos, median {} views, {} with the phrase in the title, {} under 90 days old",
                    k.results,
                    n(k.median_views),
                    k.exact_titles,
                    k.recent
                );
                if let Some(i) = k.search_interest {
                    println!("  search interest {i} of 100 among these phrases (Google Trends)");
                }
                if let Some(c) = k.interest_change_pct {
                    println!("  interest {c:+}% in the last 28 days");
                }
                println!(
                    "  {} small channels got more views than they have subscribers",
                    k.small_channel_wins
                );
                if let Some(p) = k.your_position {
                    println!("  your channel is at position {p}");
                }
                k.top_videos.iter().for_each(row);
                if !k.fresh_videos.is_empty() {
                    println!("  this month:");
                    k.fresh_videos.iter().for_each(row);
                }
                if !k.related_searches.is_empty() {
                    let s: Vec<String> = k
                        .related_searches
                        .iter()
                        .map(|r| {
                            if r.growth.is_empty() {
                                r.query.clone()
                            } else {
                                format!("{} ({})", r.query, r.growth)
                            }
                        })
                        .collect();
                    println!("  also searched: {}", s.join(", "));
                }
                println!("  people search: {}", k.suggestions.join(", "));
                tags(&k.tags);
                println!("  tag ideas: {}", k.tag_ideas.join(", "));
                notes(&k.notes);
                println!();
            }
            println!("Scores compare phrases with each other. They are not search volume.");
        }
        ResearchCmd::Channel {
            channels,
            kind,
            count,
            track,
            json,
        } => {
            let r = research::channels(&research::ChannelQuery {
                channels,
                kind: kind.into(),
                count: Some(count),
                track,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
                return Ok(());
            }
            for c in &r {
                println!(
                    "{}: {} subscribers, median {} views over {} uploads",
                    c.channel,
                    n(c.subscribers),
                    n(c.median_views),
                    c.videos_read
                );
                c.videos.iter().for_each(row);
                tags(&c.tags);
                notes(&c.notes);
                println!();
            }
        }
        ResearchCmd::Niche {
            channels,
            kind,
            count,
            track,
            json,
        } => {
            let r = research::niche(&research::NicheQuery {
                channels,
                kind: kind.into(),
                count: Some(count),
                track,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
                return Ok(());
            }
            println!("Channels");
            for c in &r.channels {
                let pace = c
                    .uploads_per_week
                    .map_or_else(|| "?".to_owned(), |u| format!("{u}"));
                println!(
                    "  {} ({}): {} subscribers, median {} views, {pace} uploads a week",
                    c.channel,
                    c.handle,
                    n(c.subscribers),
                    n(c.median_views)
                );
            }
            println!("\nBest against their own channel's median");
            r.outliers.iter().for_each(row);
            if !r.growing_now.is_empty() {
                println!("\nGrowing fastest since the last tracked run");
                r.growing_now.iter().for_each(row);
            }
            for (name, list) in [
                ("Title words", &r.words),
                ("Title styles", &r.styles),
                ("Lengths", &r.lengths),
            ] {
                println!("\n{name} (1.0x is a normal video)");
                for p in list {
                    println!(
                        "  {:>5.2}x  {} ({} videos)",
                        p.median_outlier, p.what, p.videos
                    );
                }
            }
            notes(&r.notes);
        }
        ResearchCmd::Audience { videos, json } => {
            let r = research::audience(&research::AudienceQuery { videos })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
                return Ok(());
            }
            println!("{} comments read", r.comments_read);
            for (name, list) in [
                ("Requests", &r.requests),
                ("Questions", &r.questions),
                ("Most liked", &r.top_comments),
            ] {
                println!("\n{name}");
                for c in list {
                    println!("  {:>5} likes  {}", c.likes, c.text);
                }
            }
            notes(&r.notes);
        }
        ResearchCmd::Video { videos, json } => {
            let r = research::videos(&research::VideoQuery { videos })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
                return Ok(());
            }
            for v in &r {
                row(v);
                println!(
                    "      {} likes, {} comments, {} subscribers",
                    n(v.likes),
                    n(v.comments),
                    n(v.subscribers)
                );
                println!("      tags: {}", v.tags.join(", "));
            }
        }
    }
    Ok(())
}
