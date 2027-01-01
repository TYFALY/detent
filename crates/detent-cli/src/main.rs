//! `detent` — index, find moments, solve, render, serve MCP, benchmark.

mod bench;
mod doctor;
mod research;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use detent_core::solver::Level;
use detent_core::{EdlSolver, MediaIndex, ResolvedTimeline, SemanticEdl};
use detent_indexer::ffmpeg::FfmpegTools;
use detent_renderer::finish::{Finished, finish};
use detent_renderer::upscale::{self, UpscaleModel, UpscaleOptions};
use detent_renderer::{
    Encoder, EncoderChoice, FfmpegInfo, Quality, RenderMode, RenderOptions, Renderer, Tools,
};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "detent",
    version,
    about = "Local-first media indexing, deterministic Semantic EDL solving and rendering",
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Index media → `<file>.detent/index.json` + `grid.jpg` per file. A
    /// folder indexes every video inside it (a campaign's footage folder).
    Index {
        /// Media files and/or folders.
        #[arg(required = true)]
        input: Vec<PathBuf>,
        /// Output directory (default: `<input>.detent/`; single file only).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Word-level transcript JSON (detent or WhisperX layout).
        #[arg(long, conflicts_with = "whisper_model")]
        transcript: Option<PathBuf>,
        /// whisper.cpp ggml model, e.g. `ggml-base.en.bin` (default: `DETENT_WHISPER_MODEL`).
        /// Runs through `whisper-cli` unless built with `--features whisper`.
        #[arg(long)]
        whisper_model: Option<PathBuf>,
        /// `whisper-cli` executable (default: `DETENT_WHISPER_CLI` or PATH).
        #[arg(long)]
        whisper_cli: Option<PathBuf>,
        /// Language for whisper (e.g. `en`); auto-detect when omitted.
        #[arg(long)]
        language: Option<String>,
        /// Speech model to download and use when no `--whisper-model` is given:
        /// tiny, base (default), small, medium or large-turbo.
        #[arg(long)]
        model_size: Option<detent_mcp::models::ModelSize>,
        /// Print the LLM digest as JSON instead of a summary.
        #[arg(long)]
        digest: bool,
    },
    /// Validate + solve a Semantic EDL → resolved timeline JSON.
    Solve {
        /// `index.json` from `detent index` (clip `source` 0).
        index: PathBuf,
        /// Semantic EDL JSON.
        edl: PathBuf,
        /// More `index.json` files for a multi-video edit: clip `source` 1 is
        /// the first `--source`, 2 the second, and so on.
        #[arg(short, long = "source")]
        sources: Vec<PathBuf>,
        /// Output timeline path (default: `timeline.json` next to the index).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Also write the full solve report here.
        #[arg(long)]
        report: Option<PathBuf>,
        /// Brand kit (saved name or JSON file) filling in the look the EDL
        /// leaves at its defaults.
        #[arg(long)]
        brand: Option<String>,
    },
    /// Render a resolved timeline, or several into one folder.
    Render {
        /// `timeline.json` from `detent solve`; several render one after the
        /// other into `--out-dir`.
        #[arg(required = true)]
        timeline: Vec<PathBuf>,
        /// Output `.mp4` (one timeline).
        #[arg(short, long, conflicts_with = "out_dir")]
        out: Option<PathBuf>,
        /// Output folder: each timeline renders to `<timeline name>.mp4`
        /// (`-2`, `-3`, ... added when two names are the same).
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Quality preset.
        #[arg(long, value_enum, default_value_t = QualityArg::Standard)]
        quality: QualityArg,
        /// Encoder (default: best working hardware encoder).
        #[arg(long, value_enum, default_value_t = EncoderArg::Auto)]
        encoder: EncoderArg,
        /// Fast preview (stream copy when no reframing/captions).
        #[arg(long)]
        preview: bool,
        /// Keep the file under this many MB (1 MB = 1,000,000 bytes), e.g.
        /// 9.5 for Instagram's web upload limit.
        #[arg(long)]
        max_size_mb: Option<f64>,
        /// Stop after the render. Otherwise the finished video becomes 4K (when
        /// Video2X is installed) and is compressed without visible loss, and
        /// the render is kept as `<name>-detent-render.mp4`.
        #[arg(long)]
        no_finish: bool,
    },
    /// Rank the best short-form moments of an indexed file.
    Moments {
        /// `index.json` written by `detent index`.
        index: PathBuf,
        /// How many moments.
        #[arg(short = 'n', long, default_value_t = 10)]
        count: usize,
        /// Shortest moment in seconds.
        #[arg(long, default_value_t = 15.0)]
        min: f64,
        /// Longest moment in seconds.
        #[arg(long, default_value_t = 60.0)]
        max: f64,
        /// Preferred length in seconds.
        #[arg(long)]
        target: Option<f64>,
        /// Rank moments that say this word or phrase first (repeatable).
        #[arg(short = 'k', long = "keyword")]
        keywords: Vec<String>,
        /// Write the full report (with text) as JSON here.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print the report as JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Make a click-worthy thumbnail: picks the sharpest expressive frame
    /// with a big face, crops toward it and draws bold text beside it.
    Thumbnail {
        /// `index.json` written by `detent index`.
        index: PathBuf,
        /// Output image (`.jpg`, `.png` or `.webp`); variants add `-2`, `-3`...
        #[arg(short, long)]
        out: PathBuf,
        /// The words on the thumbnail (2-5 words work best).
        #[arg(short, long)]
        text: Option<String>,
        /// Draw this word in the accent colour (repeatable).
        #[arg(long = "highlight")]
        highlight_words: Vec<String>,
        /// Shape.
        #[arg(long, value_enum, default_value_t = ThumbAspectArg::Landscape)]
        aspect: ThumbAspectArg,
        /// Use the frame at this second instead of choosing one.
        #[arg(long)]
        at: Option<f64>,
        /// Only choose frames from this second on.
        #[arg(long, requires = "to")]
        from: Option<f64>,
        /// Only choose frames before this second.
        #[arg(long, requires = "from")]
        to: Option<f64>,
        /// Black text on an accent-coloured box instead of white with a stroke.
        #[arg(long)]
        boxed: bool,
        /// Keep the full frame instead of zooming toward the face.
        #[arg(long)]
        no_zoom: bool,
        /// Make this many variants from different moments (1-4), for A/B tests.
        #[arg(short = 'n', long, default_value_t = 1)]
        variants: u32,
        /// Or: a full `ThumbnailSpec` JSON file (`detent schema thumbnail`).
        #[arg(long, conflicts_with_all = ["text", "highlight_words", "at", "from", "boxed", "no_zoom"])]
        spec: Option<PathBuf>,
    },
    /// Make a narrated short: a voiceover over B-roll, cut on the words,
    /// with effects, shakes, captions, a measured music bed and a loop.
    Narrate {
        /// Plan JSON (`detent schema narrate`); relative paths in it are
        /// read from the plan's folder.
        plan: PathBuf,
        /// Output `.mp4` (default: next to the plan, named after it).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Rebuild only the sound and remux it onto the existing output.
        #[arg(long)]
        audio_only: bool,
        /// Stop after the render. Otherwise the finished video becomes 4K (when
        /// Video2X is installed) and is compressed without visible loss, and
        /// the render is kept as `<name>-detent-render.mp4`.
        #[arg(long)]
        no_finish: bool,
    },
    /// Make several finished shorts in one go: house style, framing chosen
    /// from the footage, a cover thumbnail and a contact sheet each.
    Shorts {
        /// `index.json` written by `detent index`.
        index: PathBuf,
        /// Output folder (default `shorts/` next to the index).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// How many, from the best moments (ignored with `--plan`).
        #[arg(short = 'n', long, default_value_t = 3)]
        count: usize,
        /// Shortest moment in seconds.
        #[arg(long, default_value_t = 15.0)]
        min: f64,
        /// Longest moment in seconds.
        #[arg(long, default_value_t = 60.0)]
        max: f64,
        /// JSON plan: `{"shorts": [{"start_ms", "end_ms", "headline", ...}], "style": {...}}`
        /// (`detent schema shorts`).
        #[arg(long)]
        plan: Option<PathBuf>,
        /// Quality preset.
        #[arg(long, value_enum, default_value_t = QualityArg::Standard)]
        quality: QualityArg,
        /// Brand kit (saved name or JSON file); its look replaces the house
        /// style.
        #[arg(long)]
        brand: Option<String>,
        /// Stop after the render. Otherwise the finished video becomes 4K (when
        /// Video2X is installed) and is compressed without visible loss, and
        /// the render is kept as `<name>-detent-render.mp4`.
        #[arg(long)]
        no_finish: bool,
    },
    /// Save, show or list brand kits (`detent schema brand` for the format).
    Brand {
        #[command(subcommand)]
        action: BrandCmd,
    },
    /// Download stock B-roll (Pexels or Pixabay) for `inserts`. Needs
    /// PEXELS_API_KEY or PIXABAY_API_KEY.
    Broll {
        /// What to show, e.g. "city traffic at night".
        query: String,
        /// How many (1-6).
        #[arg(short = 'n', long, default_value_t = 3)]
        count: usize,
        /// Picture shape.
        #[arg(long, value_enum, default_value_t = OrientationArg::Portrait)]
        orientation: OrientationArg,
        /// Photos instead of videos.
        #[arg(long)]
        photo: bool,
        /// Use Pixabay even when a Pexels key is set.
        #[arg(long)]
        pixabay: bool,
        /// Download folder.
        #[arg(short, long, default_value = "broll")]
        out: PathBuf,
    },
    /// Free YouTube research: search phrases, competitor channels and video
    /// tags. Needs yt-dlp; no API key or account.
    Research {
        #[command(subcommand)]
        what: research::ResearchCmd,
    },
    /// Check a clip against a campaign's rules before posting.
    Check {
        /// Campaign rules JSON (`detent schema campaign` prints the format).
        rules: PathBuf,
        /// Solved `timeline.json`.
        #[arg(long)]
        timeline: Option<PathBuf>,
        /// Rendered video.
        #[arg(long)]
        video: Option<PathBuf>,
        /// The exact caption that will be posted.
        #[arg(long, conflicts_with = "caption_file")]
        caption: Option<String>,
        /// Read the caption from a text file.
        #[arg(long)]
        caption_file: Option<PathBuf>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check a finished render for black frames, silent gaps, audio/video
    /// drift and, with its timeline, the length and texts drawn over each
    /// other. Exits with status 2 when it finds a problem.
    Review {
        /// Rendered video.
        video: PathBuf,
        /// The `timeline.json` it was rendered from.
        #[arg(long)]
        timeline: Option<PathBuf>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Upscale a finished video 2-4x with Video2X (a separate free program):
    /// 1080x1920 becomes 2160x3840. The frames, timing and audio stay the same.
    Upscale {
        /// Finished video.
        video: PathBuf,
        /// Output `.mp4` or `.mov` (default: `<name>-2x.mp4` beside it).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// How many times larger: 2, 3 or 4.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(2..=4))]
        scale: u32,
        /// What the picture is.
        #[arg(long, value_enum, default_value_t = UpscaleModelArg::Animation)]
        model: UpscaleModelArg,
        /// Quality of the final encode.
        #[arg(long, value_enum, default_value_t = QualityArg::High)]
        quality: QualityArg,
        /// Encoder (default: best working hardware encoder).
        #[arg(long, value_enum, default_value_t = EncoderArg::Auto)]
        encoder: EncoderArg,
        /// Vulkan device number, from `video2x -l` (default: the first).
        #[arg(long)]
        gpu: Option<u32>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Serve the MCP tools over stdio (for Claude Code / Claude Desktop).
    Mcp,
    /// Print a JSON Schema.
    Schema {
        /// Which document.
        #[arg(value_enum, default_value_t = SchemaArg::Edl)]
        which: SchemaArg,
    },
    /// Check FFmpeg, captions, encoders, speech recognition and the face
    /// detector, and say how to fix anything missing.
    Doctor,
    /// List FFmpeg encoders that actually work on this machine.
    Encoders,
    /// Run the reproducible benchmark suite and print a Markdown table.
    Bench {
        /// Also index + render this real file.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Seconds of synthetic audio for the DSP benchmark.
        #[arg(long, default_value_t = 600.0)]
        seconds: f32,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum QualityArg {
    Draft,
    Standard,
    High,
}

#[derive(Clone, Copy, ValueEnum)]
enum EncoderArg {
    Auto,
    Nvenc,
    Videotoolbox,
    Vaapi,
    X264,
}

#[derive(Clone, Copy, ValueEnum)]
enum UpscaleModelArg {
    /// Games, anime, screen recordings, burned-in captions.
    Animation,
    /// Camera footage; many times slower.
    Footage,
    /// Several times faster than `animation`, less detail.
    Fast,
}

#[derive(Clone, Copy, ValueEnum)]
enum ThumbAspectArg {
    /// 1280x720 (YouTube).
    Landscape,
    /// 1080x1920 (Shorts / TikTok / Reels cover).
    Vertical,
    /// 1080x1080.
    Square,
}

#[derive(Subcommand)]
enum BrandCmd {
    /// Save a kit JSON file under a name.
    Save {
        /// 1-40 letters, digits, - or _.
        name: String,
        /// Kit JSON file.
        file: PathBuf,
    },
    /// Print a saved kit.
    Show {
        /// Kit name.
        name: String,
    },
    /// List saved kits.
    List,
}

#[derive(Clone, Copy, ValueEnum)]
enum OrientationArg {
    Portrait,
    Landscape,
    Square,
}

#[derive(Clone, Copy, ValueEnum)]
enum SchemaArg {
    Edl,
    Index,
    Timeline,
    Campaign,
    Thumbnail,
    Shorts,
    /// Narrated short plan (`detent narrate`).
    Narrate,
    /// The built-in emoji and the words that trigger them.
    Emoji,
    /// Brand kit.
    Brand,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();
    match cli.cmd {
        Cmd::Index {
            input,
            out,
            transcript,
            whisper_model,
            whisper_cli,
            language,
            model_size,
            digest,
        } => {
            let files = expand_inputs(&input)?;
            if files.len() > 1 && (out.is_some() || transcript.is_some()) {
                bail!("--out and --transcript need a single input file");
            }
            for f in &files {
                index(
                    f,
                    out.clone(),
                    detent_mcp::AsrChoice {
                        transcript_json: transcript.clone(),
                        whisper_model: whisper_model.clone(),
                        whisper_cli: whisper_cli.clone(),
                        language: language.clone(),
                        model_size,
                    },
                    digest,
                )?;
            }
            Ok(())
        }
        Cmd::Solve {
            index,
            edl,
            sources,
            out,
            report,
            brand,
        } => solve(&index, &sources, &edl, out, report, brand.as_deref()),
        Cmd::Render {
            timeline,
            out,
            quality,
            encoder,
            preview,
            max_size_mb,
            out_dir,
            no_finish,
        } => {
            let jobs = render_jobs(&timeline, out, out_dir.as_deref())?;
            // Previews and drafts are not final, and a size limit already fixes the file.
            let finished = !(no_finish
                || preview
                || max_size_mb.is_some()
                || matches!(quality, QualityArg::Draft));
            render_all(&jobs, quality, encoder, preview, max_size_mb, finished)
        }
        Cmd::Moments {
            index,
            count,
            min,
            max,
            target,
            keywords,
            out,
            json,
        } => {
            let secs = |s: f64| (s.max(0.0) * 1000.0).round() as u64;
            let q = detent_core::moments::MomentQuery {
                count: Some(count),
                min_ms: Some(secs(min)),
                max_ms: Some(secs(max)),
                target_ms: target.map(secs),
                keywords,
                ..Default::default()
            };
            moments(&index, &q, out.as_deref(), json)
        }
        Cmd::Check {
            rules,
            timeline,
            video,
            caption,
            caption_file,
            json,
        } => {
            let caption = match caption_file {
                Some(p) => Some(detent_mcp::read_text_file(&p)?.trim().to_owned()),
                None => caption,
            };
            check(
                &rules,
                timeline.as_deref(),
                video.as_deref(),
                caption.as_deref(),
                json,
            )
        }
        Cmd::Review {
            video,
            timeline,
            json,
        } => review(&video, timeline.as_deref(), json),
        Cmd::Upscale {
            video,
            out,
            scale,
            model,
            quality,
            encoder,
            gpu,
            json,
        } => {
            let opts = UpscaleOptions {
                scale,
                model: match model {
                    UpscaleModelArg::Animation => UpscaleModel::Animation,
                    UpscaleModelArg::Footage => UpscaleModel::Footage,
                    UpscaleModelArg::Fast => UpscaleModel::Fast,
                },
                quality: quality_of(quality),
                encoder: encoder_choice(encoder),
                gpu,
                max_side: None,
            };
            upscale_video(&video, out, &opts, json)
        }
        Cmd::Thumbnail {
            index,
            out,
            text,
            highlight_words,
            aspect,
            at,
            from,
            to,
            boxed,
            no_zoom,
            variants,
            spec,
        } => {
            use detent_core::thumbnail::{ThumbnailAspect, ThumbnailSpec, ThumbnailTextStyle};
            let ms = |s: f64| (s.max(0.0) * 1000.0).round() as u64;
            let spec = match spec {
                Some(p) => serde_json::from_str::<ThumbnailSpec>(&detent_mcp::read_text_file(&p)?)
                    .with_context(|| format!("reading {}", p.display()))?,
                None => ThumbnailSpec {
                    text,
                    highlight_words,
                    aspect: match aspect {
                        ThumbAspectArg::Landscape => ThumbnailAspect::Landscape16x9,
                        ThumbAspectArg::Vertical => ThumbnailAspect::Vertical9x16,
                        ThumbAspectArg::Square => ThumbnailAspect::Square1x1,
                    },
                    at_ms: at.map(ms),
                    within_ms: from.zip(to).map(|(a, b)| (ms(a), ms(b))),
                    text_style: if boxed {
                        ThumbnailTextStyle::Boxed
                    } else {
                        ThumbnailTextStyle::Stroke
                    },
                    face_zoom: !no_zoom,
                    variants: Some(variants),
                    ..ThumbnailSpec::default()
                },
            };
            thumbnail(&index, &spec, &out)
        }
        Cmd::Narrate {
            plan,
            out,
            audio_only,
            no_finish,
        } => {
            let text = std::fs::read_to_string(&plan)
                .with_context(|| format!("reading {}", plan.display()))?;
            let parsed: detent_core::narrate::NarratePlan = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", plan.display()))?;
            let dir = plan
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            let out = out.unwrap_or_else(|| plan.with_extension("mp4"));
            let params = detent_mcp::NarrateParams {
                plan: parsed,
                plan_dir: Some(dir.display().to_string()),
                output_path: out.display().to_string(),
                audio_only,
                model_size: None,
                finish: !no_finish,
            };
            if !no_finish && !audio_only {
                say_finishing();
            }
            let r = detent_mcp::make_narrated_short_blocking(
                &FfmpegTools::from_env(),
                &Tools::default(),
                &params,
            )?;
            let rep = &r.report;
            eprintln!(
                "{} | {:.2}s | {} shots | {} effects | {} | bed {} under the voice | {:.2}s of pauses cut",
                rep.output,
                rep.duration_s,
                rep.shots,
                rep.sfx,
                rep.loudness_lufs
                    .map_or("loudness ?".into(), |l| format!("{l:.1} LUFS")),
                rep.bed_under_voice_db
                    .map_or("(no bed)".into(), |d| format!("{d:.1} dB")),
                rep.pauses_removed_s
            );
            for f in &rep.findings {
                eprintln!("  {:?}  {}: {}", f.severity, f.check, f.detail);
            }
            for n in &rep.notes {
                eprintln!("  note: {n}");
            }
            if let Some(f) = &r.finish {
                print_finished(f);
            }
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(())
        }
        Cmd::Shorts {
            index,
            out,
            count,
            min,
            max,
            plan,
            quality,
            brand,
            no_finish,
        } => {
            let ms = |s: f64| (s.max(0.0) * 1000.0).round() as u64;
            let plan: ShortsPlan = match plan {
                Some(p) => serde_json::from_str(&detent_mcp::read_text_file(&p)?)
                    .with_context(|| format!("reading {}", p.display()))?,
                None => ShortsPlan::default(),
            };
            let params = detent_mcp::ShortsParams {
                index_path: index.display().to_string(),
                shorts: plan.shorts,
                count: Some(count),
                min_ms: Some(ms(min)),
                max_ms: Some(ms(max)),
                style: plan.style,
                output_dir: out.map(|o| o.display().to_string()),
                quality: quality_of(quality),
                brand,
                finish: !no_finish,
            };
            if !no_finish && !matches!(quality, QualityArg::Draft) {
                say_finishing();
            }
            let tools = Tools::default();
            let renderer = Renderer::new(tools.clone())?;
            let report = detent_mcp::make_shorts_blocking(
                &FfmpegTools::default(),
                &tools,
                &renderer,
                &params,
                &mut |s| match (&s.video_path, &s.error) {
                    (Some(v), _) => eprintln!(
                        "short {}: {} ({:.1}s, {})",
                        s.number,
                        v,
                        s.duration_ms.unwrap_or(0) as f64 / 1e3,
                        s.framing.map_or("", |f| f.why)
                    ),
                    (None, Some(e)) => eprintln!("short {} failed: {e}", s.number),
                    _ => {}
                },
            )?;
            for n in &report.notes {
                eprintln!("  note: {n}");
            }
            for s in &report.shorts {
                for w in &s.warnings {
                    eprintln!("  short {} [warn] {w}", s.number);
                }
                if let Some(f) = &s.finish {
                    eprint!("  short {}", s.number);
                    print_finished(f);
                }
            }
            if report.shorts.iter().any(|s| s.error.is_some()) {
                bail!("some shorts failed");
            }
            Ok(())
        }
        Cmd::Mcp => tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?
            .block_on(detent_mcp::serve_stdio(
                detent_mcp::ServerSettings::default(),
            )),
        Cmd::Schema { which } => {
            let s = match which {
                SchemaArg::Edl => SemanticEdl::json_schema(),
                SchemaArg::Shorts => schemars::schema_for!(ShortsPlan),
                SchemaArg::Narrate => schemars::schema_for!(detent_core::narrate::NarratePlan),
                SchemaArg::Brand => schemars::schema_for!(detent_core::brand::BrandKit),
                SchemaArg::Emoji => {
                    let m: serde_json::Map<String, serde_json::Value> = detent_core::emoji::TABLE
                        .iter()
                        .map(|(e, _, k)| ((*e).to_owned(), serde_json::json!(k)))
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&m)?);
                    return Ok(());
                }
                SchemaArg::Thumbnail => {
                    schemars::schema_for!(detent_core::thumbnail::ThumbnailSpec)
                }
                SchemaArg::Index => schemars::schema_for!(MediaIndex),
                SchemaArg::Timeline => schemars::schema_for!(ResolvedTimeline),
                SchemaArg::Campaign => {
                    schemars::schema_for!(detent_core::campaign::CampaignRules)
                }
            };
            println!("{}", serde_json::to_string_pretty(&s)?);
            Ok(())
        }
        Cmd::Doctor => doctor::run(),
        Cmd::Brand { action } => {
            use detent_mcp::brands;
            match action {
                BrandCmd::Save { name, file } => {
                    let kit = detent_core::brand::BrandKit::from_json(&detent_mcp::read_text_file(
                        &file,
                    )?)
                    .with_context(|| format!("reading {}", file.display()))?;
                    let p = brands::save(&name, &kit)?;
                    println!("saved {name} → {}", p.display());
                }
                BrandCmd::Show { name } => {
                    println!("{}", serde_json::to_string_pretty(&brands::load(&name)?)?);
                }
                BrandCmd::List => {
                    let l = brands::list();
                    if l.is_empty() {
                        println!("no brand kits in {}", brands::brand_dir().display());
                    }
                    for k in l {
                        println!("{}  {}", k.name, k.description.unwrap_or_default());
                    }
                }
            }
            Ok(())
        }
        Cmd::Broll {
            query,
            count,
            orientation,
            photo,
            pixabay,
            out,
        } => {
            use detent_mcp::broll;
            let q = broll::BrollQuery {
                query,
                count,
                orientation: match orientation {
                    OrientationArg::Portrait => broll::Orientation::Portrait,
                    OrientationArg::Landscape => broll::Orientation::Landscape,
                    OrientationArg::Square => broll::Orientation::Square,
                },
                kind: if photo {
                    broll::MediaKind::Photo
                } else {
                    broll::MediaKind::Video
                },
                provider: pixabay.then_some(broll::Provider::Pixabay),
            };
            for i in broll::fetch(&q, &out)? {
                let dur = i
                    .duration_s
                    .map_or_else(String::new, |d| format!(" {d:.0}s"));
                println!(
                    "{}  {}x{}{dur}  {}",
                    i.path, i.width, i.height, i.description
                );
                println!("    {} — {}", i.credit, i.page_url);
            }
            Ok(())
        }
        Cmd::Research { what } => research::run(what),
        Cmd::Encoders => {
            let info = detent_renderer::FfmpegInfo::probe(Tools::default())?;
            println!(
                "ffmpeg major version: {}",
                info.major_version
                    .map_or("git snapshot".to_owned(), |v| v.to_string())
            );
            for e in info.working_encoders() {
                println!("  ✓ {}", e.ffmpeg_name());
            }
            Ok(())
        }
        Cmd::Bench { input, seconds } => bench::run(input.as_deref(), seconds),
    }
}

fn index(
    input: &Path,
    out: Option<PathBuf>,
    asr: detent_mcp::AsrChoice,
    digest: bool,
) -> Result<()> {
    let out_dir = out.unwrap_or_else(|| detent_mcp::default_out_dir(input));
    let mut t = detent_mcp::make_transcriber(asr)?;
    let r = detent_mcp::index_media_blocking(&FfmpegTools::from_env(), input, &out_dir, t.as_mut())
        .with_context(|| format!("indexing {}", input.display()))?;
    if digest {
        println!("{}", serde_json::to_string_pretty(&r.digest)?);
        return Ok(());
    }
    let d = &r.digest;
    eprintln!(
        "indexed {:.1}s of media in {:.0} ms ({:.1}x realtime)",
        r.stats.media_ms as f64 / 1e3,
        r.stats.wall_ms,
        r.stats.realtime_factor
    );
    eprintln!(
        "  video {} | {} phrases | {} cut windows | {} shots | {} excitement peaks",
        d.video.as_deref().unwrap_or("none"),
        d.phrases.len(),
        d.cut_windows.len(),
        d.shots_ms.len(),
        d.excitement_ms.len()
    );
    println!("{}", r.index_path);
    if let Some(c) = &r.contact_sheet_path {
        eprintln!("  contact sheet: {c}");
    }
    Ok(())
}

/// Video extensions picked up when a folder is indexed.
const VIDEO_EXTENSIONS: [&str; 6] = ["mp4", "mov", "mkv", "webm", "m4v", "avi"];

/// Files as given, with every folder replaced by the videos inside it
/// (sorted by name).
fn expand_inputs(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let mut v: Vec<PathBuf> = std::fs::read_dir(p)
                .with_context(|| format!("reading {}", p.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| {
                    f.is_file()
                        && f.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                        })
                })
                .collect();
            v.sort();
            if v.is_empty() {
                bail!("no video files in {}", p.display());
            }
            files.extend(v);
        } else {
            files.push(p.clone());
        }
    }
    Ok(files)
}

fn read_index_file(p: &Path) -> Result<MediaIndex> {
    let text = std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
    MediaIndex::from_json(&text).with_context(|| format!("reading {}", p.display()))
}

fn quality_of(q: QualityArg) -> Quality {
    match q {
        QualityArg::Draft => Quality::Draft,
        QualityArg::Standard => Quality::Standard,
        QualityArg::High => Quality::High,
    }
}

/// `detent shorts --plan` file.
#[derive(Debug, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ShortsPlan {
    /// The shorts to make; empty uses the best moments.
    #[serde(default)]
    shorts: Vec<detent_core::shorts::ShortRequest>,
    /// Look shared by every short.
    #[serde(default)]
    style: detent_core::shorts::ShortStyle,
}

fn thumbnail(index: &Path, spec: &detent_core::thumbnail::ThumbnailSpec, out: &Path) -> Result<()> {
    let idx = read_index_file(index)?;
    let report = detent_renderer::thumbnail::make_thumbnails(&Tools::default(), &idx, spec, out)?;
    for t in &report.thumbnails {
        println!(
            "{}  frame {:.2}s  score {:.2}  {}",
            t.path,
            t.t_ms as f64 / 1e3,
            t.score,
            t.reasons.join("; ")
        );
    }
    if !report.alternatives.is_empty() {
        let alts: Vec<String> = report
            .alternatives
            .iter()
            .map(|a| format!("{:.2}s ({:.2})", a.t_ms as f64 / 1e3, a.score))
            .collect();
        println!("  other good frames (use --at): {}", alts.join(", "));
    }
    Ok(())
}

fn moments(
    index: &Path,
    q: &detent_core::moments::MomentQuery,
    out: Option<&Path>,
    json: bool,
) -> Result<()> {
    let idx = read_index_file(index)?;
    let r = detent_core::moments::find_moments(&idx, q);
    if let Some(p) = out {
        std::fs::write(p, serde_json::to_vec_pretty(&r)?)
            .with_context(|| format!("writing {}", p.display()))?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    let mmss = |ms: u64| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60);
    println!(
        "{} moment(s) from {} scored windows",
        r.moments.len(),
        r.candidates_scored
    );
    for m in &r.moments {
        let line: String = m.opening_line.chars().take(70).collect();
        println!(
            "{:>2}. {}-{} ({:>4.1}s) score {:.2} hook {:.2}  \"{}\"",
            m.rank,
            mmss(m.start_ms),
            mmss(m.end_ms),
            (m.end_ms - m.start_ms) as f64 / 1000.0,
            m.score,
            m.hook_score,
            line
        );
        println!(
            "      {}  [{}-{} ms]",
            m.why.join("; "),
            m.start_ms,
            m.end_ms
        );
    }
    for n in &r.notes {
        println!("  note: {n}");
    }
    Ok(())
}

fn solve(
    index: &Path,
    sources: &[PathBuf],
    edl: &Path,
    out: Option<PathBuf>,
    report: Option<PathBuf>,
    brand: Option<&str>,
) -> Result<()> {
    let mut idx = vec![read_index_file(index)?];
    for s in sources {
        idx.push(read_index_file(s)?);
    }
    let mut edl = SemanticEdl::from_json(&detent_mcp::read_text_file(edl)?)
        .with_context(|| format!("reading {}", edl.display()))?;
    if let Some(b) = brand {
        detent_mcp::brands::load(b)?.apply(&mut edl);
    }
    let res = match EdlSolver::default().solve_sources(&edl, &idx) {
        Ok(r) => r,
        Err(detent_core::CoreError::Validation(issues)) => {
            for i in &issues {
                eprintln!("  ✗ {i}");
            }
            bail!("EDL rejected with {} issue(s)", issues.len());
        }
        Err(e) => return Err(e.into()),
    };
    let out = out.unwrap_or_else(|| index.with_file_name("timeline.json"));
    std::fs::write(&out, serde_json::to_vec_pretty(&res.timeline)?)
        .with_context(|| format!("writing {}", out.display()))?;
    if let Some(p) = report {
        std::fs::write(&p, serde_json::to_vec_pretty(&res.report)?)
            .with_context(|| format!("writing {}", p.display()))?;
    }
    let r = &res.report;
    eprintln!(
        "solved {} clip(s) → {} ({:.2}s), {} adjustment(s)",
        r.cuts.len(),
        r.output,
        r.output_duration_ms as f64 / 1e3,
        r.adjustments.len()
    );
    for c in &r.cuts {
        eprintln!(
            "  clip {}{}: requested {}-{} ms → video {}-{} ms (frames {}-{}), at {} ms",
            c.clip,
            if idx.len() > 1 {
                format!(" [source {}]", c.source)
            } else {
                String::new()
            },
            c.requested_ms.0,
            c.requested_ms.1,
            c.video_ms.0,
            c.video_ms.1,
            c.frames.0,
            c.frames.1,
            c.output_at_ms
        );
    }
    for d in &r.diagnostics {
        let tag = if d.level == Level::Warning {
            "warn"
        } else {
            "info"
        };
        eprintln!("  [{tag}] {}: {}", d.code, d.message);
    }
    println!("{}", out.display());
    Ok(())
}

/// Pairs each timeline with its output file: `-o` for a single timeline, or
/// `<out_dir>/<timeline stem>.mp4`, with `-2`, `-3`, ... appended to repeated
/// stems (several `timeline.json` from different folders) so no render
/// overwrites another.
fn render_jobs(
    timelines: &[PathBuf],
    out: Option<PathBuf>,
    out_dir: Option<&Path>,
) -> Result<Vec<(PathBuf, PathBuf)>> {
    match (out, out_dir) {
        (Some(out), None) => {
            if timelines.len() != 1 {
                bail!(
                    "-o names one output file, but {} timelines were given; use --out-dir for several",
                    timelines.len()
                );
            }
            Ok(vec![(timelines[0].clone(), out)])
        }
        (None, Some(dir)) => {
            let mut used = std::collections::HashSet::new();
            let mut jobs = Vec::with_capacity(timelines.len());
            for t in timelines {
                let stem = t
                    .file_stem()
                    .map_or_else(|| "render".into(), |s| s.to_string_lossy().into_owned());
                let mut name = format!("{stem}.mp4");
                let mut n = 2;
                while !used.insert(name.to_lowercase()) {
                    name = format!("{stem}-{n}.mp4");
                    n += 1;
                }
                jobs.push((t.clone(), dir.join(name)));
            }
            Ok(jobs)
        }
        (None, None) => {
            bail!("say where to write the render: -o out.mp4, or --out-dir for several")
        }
        (Some(_), Some(_)) => bail!("pass either -o or --out-dir, not both"),
    }
}

/// Renders every job in turn. A timeline that fails to load or render is
/// reported and the rest still render; the command fails at the end if any
/// did.
fn render_all(
    jobs: &[(PathBuf, PathBuf)],
    quality: QualityArg,
    encoder: EncoderArg,
    preview: bool,
    max_size_mb: Option<f64>,
    finished: bool,
) -> Result<()> {
    if let Some((_, out)) = jobs.first()
        && let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty())
    {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    if let [(timeline, out)] = jobs {
        render(timeline, out, quality, encoder, preview, max_size_mb)?;
        return if finished { finish_video(out) } else { Ok(()) };
    }
    let mut failed = Vec::new();
    for (k, (timeline, out)) in jobs.iter().enumerate() {
        eprintln!(
            "[{}/{}] {} → {}",
            k + 1,
            jobs.len(),
            timeline.display(),
            out.display()
        );
        let mut done = render(timeline, out, quality, encoder, preview, max_size_mb);
        if done.is_ok() && finished {
            done = finish_video(out);
        }
        if let Err(e) = done {
            eprintln!("  ✗ {e:#}");
            failed.push(timeline.display().to_string());
        }
    }
    if !failed.is_empty() {
        bail!(
            "{} of {} timelines did not render: {}",
            failed.len(),
            jobs.len(),
            failed.join(", ")
        );
    }
    eprintln!("rendered {} timelines", jobs.len());
    Ok(())
}

fn render(
    timeline: &Path,
    out: &Path,
    quality: QualityArg,
    encoder: EncoderArg,
    preview: bool,
    max_size_mb: Option<f64>,
) -> Result<()> {
    let t = detent_mcp::read_timeline_file(timeline)?;
    let renderer = Renderer::new(Tools::default())?;
    let opts = RenderOptions {
        quality: quality_of(quality),
        encoder: encoder_choice(encoder),
        mode: if preview {
            RenderMode::Preview
        } else {
            RenderMode::Full
        },
        batch_segments: None,
        max_bytes: max_size_mb.map(detent_mcp::mb_to_bytes),
    };
    let mut stderr = std::io::stderr();
    let m = renderer.render(&t, out, &opts, &mut |p| {
        let _ = write!(
            stderr,
            "\r  rendering {:>5.1}%  frame {}",
            p.fraction * 100.0,
            p.frames
        );
        let _ = stderr.flush();
    })?;
    eprintln!();
    eprintln!(
        "{} via {} → {} ({:.1} MB) in {} ms: {:.0} fps, {:.1}x realtime",
        m.mode,
        m.encoder.as_deref().unwrap_or("stream copy"),
        m.output_path,
        m.output_bytes as f64 / 1e6,
        m.wall_ms,
        m.encode_fps,
        m.realtime_factor
    );
    if let Some(k) = m.video_kbps {
        eprintln!("  size-capped encode at {k} kbit/s video");
    }
    Ok(())
}

fn encoder_choice(e: EncoderArg) -> EncoderChoice {
    match e {
        EncoderArg::Auto => EncoderChoice::Auto,
        EncoderArg::Nvenc => EncoderChoice::Force(Encoder::H264Nvenc),
        EncoderArg::Videotoolbox => EncoderChoice::Force(Encoder::H264Videotoolbox),
        EncoderArg::Vaapi => EncoderChoice::Force(Encoder::H264Vaapi),
        EncoderArg::X264 => EncoderChoice::Force(Encoder::Libx264),
    }
}

/// 4K, then compression without visible loss, in place.
fn finish_video(video: &Path) -> Result<()> {
    let info = FfmpegInfo::probe(Tools::default())?;
    let mut stderr = std::io::stderr();
    let mut shown = false;
    let f = finish(&info, video, &mut |stage, f| {
        shown = true;
        let _ = write!(stderr, "\r  {:<9} {:>5.1}%", stage.as_str(), f * 100.0);
        let _ = stderr.flush();
    });
    if shown {
        eprintln!();
    }
    print_finished(&f);
    Ok(())
}

/// Says why the end is slow when there is no progress line to show.
fn say_finishing() {
    eprintln!(
        "the finished video is then made 4K and compressed, which takes minutes (--no-finish skips it)"
    );
}

fn print_finished(f: &Finished) {
    let score = |s: Option<f64>| s.map_or(String::new(), |s| format!(", quality {s:.1}/100"));
    if let Some(r) = &f.upscaled {
        eprintln!(
            "  final: {}x{}, {:.1} MB{} ({:.0} s)",
            r.to[0],
            r.to[1],
            r.output_bytes as f64 / 1e6,
            score(r.quality_score),
            r.wall_ms as f64 / 1e3
        );
    }
    if let Some(c) = &f.compressed {
        eprintln!(
            "  final: {:.1} MB instead of {:.1} MB{}",
            c.to_bytes as f64 / 1e6,
            c.from_bytes as f64 / 1e6,
            score(c.quality_score)
        );
    }
    if let Some(o) = &f.original_path {
        eprintln!("  the render is kept as {o}");
    }
    for n in &f.notes {
        eprintln!("  {n}");
    }
}

fn upscale_video(
    video: &Path,
    out: Option<PathBuf>,
    opts: &UpscaleOptions,
    json: bool,
) -> Result<()> {
    let out = out.unwrap_or_else(|| upscale::default_output(video, opts.scale));
    let info = FfmpegInfo::probe(Tools::default())?;
    let mut stderr = std::io::stderr();
    let r = upscale::upscale(&info, video, &out, opts, &mut |stage, f| {
        let _ = write!(stderr, "\r  {:<9} {:>5.1}%", stage.as_str(), f * 100.0);
        let _ = stderr.flush();
    });
    eprintln!();
    let r = r?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    eprintln!(
        "{}x{} → {}x{} | {} frames | {} ({:.1} MB{}) in {:.0} s ({:.1} fps upscaling)",
        r.from[0],
        r.from[1],
        r.to[0],
        r.to[1],
        r.frames,
        r.output_path,
        r.output_bytes as f64 / 1e6,
        r.quality_score
            .map_or(String::new(), |s| format!(", quality {s:.1}/100")),
        r.wall_ms as f64 / 1e3,
        r.upscale_fps
    );
    for n in &r.notes {
        eprintln!("  note: {n}");
    }
    Ok(())
}

fn review(video: &Path, timeline: Option<&Path>, json: bool) -> Result<()> {
    let timeline = timeline.map(detent_mcp::read_timeline_file).transpose()?;
    let r = detent_renderer::review::review(&Tools::default(), video, timeline.as_ref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        let ms = |v: Option<u64>| v.map_or("-".to_owned(), |v| format!("{:.3} s", v as f64 / 1e3));
        eprintln!(
            "{}: video {}, audio {}",
            r.path,
            ms(r.video_ms),
            ms(r.audio_ms)
        );
        for i in &r.issues {
            let at = match (i.start_ms, i.end_ms) {
                (Some(a), Some(b)) => format!("{:.2}-{:.2} s: ", a as f64 / 1e3, b as f64 / 1e3),
                _ => String::new(),
            };
            eprintln!("  ✗ {at}{}", i.detail);
        }
        eprintln!(
            "{}",
            if r.ok {
                "no problems found"
            } else {
                "fix the problems above and render again"
            }
        );
    }
    if !r.ok {
        std::process::exit(2);
    }
    Ok(())
}

fn check(
    rules: &Path,
    timeline: Option<&Path>,
    video: Option<&Path>,
    caption: Option<&str>,
    json: bool,
) -> Result<()> {
    use detent_core::campaign::Status;
    let r = detent_mcp::check_campaign_blocking(
        &FfmpegTools::from_env(),
        rules,
        timeline,
        video,
        caption,
    )?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        eprintln!("campaign: {}", r.campaign);
        for c in &r.checks {
            let tag = match c.status {
                Status::Pass => "  ✓",
                Status::Fail => "  ✗",
                Status::Skipped => "  -",
            };
            eprintln!("{tag} {}: {}", c.rule, c.detail);
        }
        for m in &r.reminders {
            eprintln!("  ! {m}");
        }
        eprintln!(
            "{}",
            if r.ok {
                "ready to post (do the reminders above by hand)"
            } else {
                "NOT ready: fix the ✗ rules first"
            }
        );
    }
    if !r.ok {
        std::process::exit(2);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn index_read_errors_name_the_file() {
        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join("missing.json");
        let e = format!("{:#}", read_index_file(&missing).unwrap_err());
        assert!(e.contains(&missing.display().to_string()), "{e}");
        let bad = d.path().join("bad.json");
        std::fs::write(&bad, "{").unwrap();
        let e = format!("{:#}", read_index_file(&bad).unwrap_err());
        assert!(e.contains(&bad.display().to_string()), "{e}");
    }

    #[test]
    fn solve_errors_name_the_edl_and_output_files() {
        let d = tempfile::tempdir().unwrap();
        let index = d.path().join("index.json");
        let idx = detent_core::testkit::synthetic_index(10_000, 3);
        std::fs::write(&index, serde_json::to_vec(&idx).unwrap()).unwrap();
        let missing = d.path().join("missing-edl.json");
        let e = format!(
            "{:#}",
            solve(&index, &[], &missing, None, None, None).unwrap_err()
        );
        assert!(e.contains(&missing.display().to_string()), "{e}");
        let bad = d.path().join("bad-edl.json");
        std::fs::write(&bad, "{").unwrap();
        let e = format!(
            "{:#}",
            solve(&index, &[], &bad, None, None, None).unwrap_err()
        );
        assert!(e.contains(&bad.display().to_string()), "{e}");
        let edl = d.path().join("edl.json");
        std::fs::write(
            &edl,
            r#"{"clips":[{"start_ms":1000,"end_ms":4000,"hook_score":0.5,"editorial_note":"x"}]}"#,
        )
        .unwrap();
        let out = d.path().join("no-such-dir").join("timeline.json");
        let e = format!(
            "{:#}",
            solve(&index, &[], &edl, Some(out.clone()), None, None).unwrap_err()
        );
        assert!(e.contains(&out.display().to_string()), "{e}");
    }

    #[test]
    fn one_timeline_renders_to_the_named_file() {
        let jobs = render_jobs(&paths(&["a/t.json"]), Some("x.mp4".into()), None).unwrap();
        assert_eq!(jobs, vec![("a/t.json".into(), "x.mp4".into())]);
    }

    #[test]
    fn out_dir_names_renders_after_timelines_without_collisions() {
        let jobs = render_jobs(
            &paths(&[
                "a.mp4.detent/timeline.json",
                "b.mp4.detent/timeline.json",
                "hook.json",
                "c/Timeline.json",
            ]),
            None,
            Some(Path::new("renders")),
        )
        .unwrap();
        let outs: Vec<_> = jobs.iter().map(|j| j.1.clone()).collect();
        assert_eq!(
            outs,
            paths(&[
                "renders/timeline.mp4",
                "renders/timeline-2.mp4",
                "renders/hook.mp4",
                "renders/Timeline-3.mp4",
            ])
        );
    }

    #[test]
    fn several_timelines_need_an_out_dir() {
        let e = render_jobs(&paths(&["a.json", "b.json"]), Some("x.mp4".into()), None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("--out-dir"), "{e}");
        assert!(render_jobs(&paths(&["a.json"]), None, None).is_err());
    }
}
