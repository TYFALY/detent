//! Upscales a finished render with [Video2X](https://github.com/k4yt3x/video2x).
//!
//! Video2X is a separate AGPL-3.0 program that detent starts as a child
//! process; nothing of it is bundled or linked. Two things about it shape
//! this module (both measured on 6.4.0 for Windows):
//!
//! * it can lose the last frames of a clip, so the picture is handed over with
//!   spare copies of the last frame, which are trimmed off afterwards;
//! * it can crash while exiting after a complete file has been written, so
//!   the file is what is checked, not the exit status.
//!
//! Only the picture goes through Video2X. The audio is copied from the
//! original file, and the result has exactly as many frames as the original.

use std::ffi::OsString;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::encoder::{Encoder, EncoderChoice, FfmpegInfo, Quality, Tools};
use crate::error::{RenderError, Result, io_err};
use crate::exec::{absolute, run_with_progress};
use crate::finish::encode_checked;

/// Copies of the last frame added before Video2X and removed after it.
const PAD_FRAMES: u64 = 8;
/// Longest output side detent will ask for.
const MAX_SIDE: u32 = 8192;
/// Sides of a 4K picture.
pub(crate) const SIDE_4K: u32 = 3840;
const SHORT_SIDE_4K: u32 = 2160;
/// Longest side hardware H.264 encoders take.
const MAX_HARDWARE_SIDE: u32 = 4096;
/// Audio codecs an MP4 or MOV holds without re-encoding.
const COPY_AUDIO: [&str; 6] = ["aac", "mp3", "ac3", "eac3", "alac", "opus"];

/// Which Video2X model enlarges the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpscaleModel {
    /// Real-ESRGAN `realesr-animevideov3`: games, anime, screen recordings and
    /// burned-in captions (default).
    #[default]
    Animation,
    /// Real-ESRGAN `realesrgan-plus`: camera footage. Many times slower.
    Footage,
    /// Anime4K shaders: several times faster than `animation`, with a
    /// smaller gain in detail.
    Fast,
}

impl UpscaleModel {
    /// Video2X arguments that enlarge a picture to `width`x`height`, `scale`
    /// times its size.
    fn args(self, scale: u32, width: u32, height: u32) -> Vec<String> {
        let list: &[&str] = match self {
            Self::Animation => &[
                "-p",
                "realesrgan",
                "--realesrgan-model",
                "realesr-animevideov3",
                "-s",
            ],
            // This model only exists for 4x; smaller scales are reduced
            // from it in the final encode.
            Self::Footage => &[
                "-p",
                "realesrgan",
                "--realesrgan-model",
                "realesrgan-plus",
                "-s",
                "4",
            ],
            Self::Fast => &[
                "-p",
                "libplacebo",
                "--libplacebo-shader",
                "anime4k-v4-a+a",
                "-w",
            ],
        };
        let mut a: Vec<String> = list.iter().map(|s| (*s).to_owned()).collect();
        match self {
            Self::Animation => a.push(scale.to_string()),
            Self::Footage => {}
            Self::Fast => a.extend([width.to_string(), "-h".into(), height.to_string()]),
        }
        a
    }
}

/// How to upscale.
#[derive(Debug, Clone)]
pub struct UpscaleOptions {
    /// 2, 3 or 4 times the width and height.
    pub scale: u32,
    /// Model.
    pub model: UpscaleModel,
    /// Quality of the final encode.
    pub quality: Quality,
    /// Encoder of the final encode. `Auto` is x264, whose files are less than
    /// half the size of a hardware encoder's at the same quality.
    pub encoder: EncoderChoice,
    /// Vulkan device number (`video2x -l`); the first one when `None`.
    pub gpu: Option<u32>,
    /// Longest side of the result; a larger one is reduced to it.
    pub max_side: Option<u32>,
}

impl Default for UpscaleOptions {
    fn default() -> Self {
        Self {
            scale: 2,
            model: UpscaleModel::default(),
            quality: Quality::High,
            encoder: EncoderChoice::Auto,
            gpu: None,
            max_side: None,
        }
    }
}

/// What an upscale is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpscaleStage {
    /// Reading the original.
    Preparing,
    /// Video2X is running.
    Upscaling,
    /// Writing the final file.
    Encoding,
    /// Comparing it with the picture it was made from.
    Checking,
}

impl UpscaleStage {
    /// Lower-case word for a progress line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Upscaling => "upscaling",
            Self::Encoding => "encoding",
            Self::Checking => "checking",
        }
    }
}

/// Result of [`upscale`].
#[derive(Debug, Clone, Serialize)]
pub struct UpscaleReport {
    /// The file written.
    pub output_path: String,
    /// Its size.
    pub output_bytes: u64,
    /// Original width and height.
    pub from: [u32; 2],
    /// New width and height.
    pub to: [u32; 2],
    /// Model used.
    pub model: UpscaleModel,
    /// Encoder of the final file.
    pub encoder: Encoder,
    /// VMAF of the final file against the uncompressed upscale (100 = the
    /// same); `None` with a hardware encoder or an FFmpeg without libvmaf.
    pub quality_score: Option<f64>,
    /// Frames, the same as in the original.
    pub frames: u64,
    /// Whether the file has audio.
    pub has_audio: bool,
    /// Total time.
    pub wall_ms: u64,
    /// Frames per second through Video2X.
    pub upscale_fps: f64,
    /// Anything that differs from a plain enlargement.
    pub notes: Vec<String>,
}

/// `name.mp4` → `name-2x.mp4`, in the same folder.
pub fn default_output(input: &Path, scale: u32) -> PathBuf {
    let stem = input
        .file_stem()
        .map_or_else(|| "video".into(), |s| s.to_string_lossy().into_owned());
    input.with_file_name(format!("{stem}-{scale}x.mp4"))
}

/// Smallest scale that makes a picture 4K (2160 on the short side or 3840 on
/// the long one), or `None` when it already is.
pub(crate) fn scale_to_4k(w: u32, h: u32) -> Option<u32> {
    let (short, long) = (w.min(h).max(1), w.max(h).max(1));
    if short >= SHORT_SIDE_4K || long >= SIDE_4K {
        return None;
    }
    let need = SHORT_SIDE_4K.div_ceil(short).min(SIDE_4K.div_ceil(long));
    Some(need.clamp(2, 4))
}

/// `w`x`h` reduced to `max` on the long side, with even sides.
fn fit(w: u32, h: u32, max: Option<u32>) -> (u32, u32) {
    let long = w.max(h);
    match max.filter(|m| long > *m) {
        None => (w, h),
        Some(m) => {
            let side = |x: u32| {
                let s = f64::from(x) * f64::from(m) / f64::from(long);
                ((s / 2.0).round() as u32).max(1) * 2
            };
            (side(w), side(h))
        }
    }
}

/// The Video2X program: `DETENT_VIDEO2X`, then `PATH`, then the folders its
/// Windows installer uses.
pub fn find_video2x() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DETENT_VIDEO2X").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .collect();
    if cfg!(windows) {
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs"));
        for base in program_files.into_iter().chain(local) {
            dirs.extend(["Video2X Qt6", "Video2X"].map(|d| base.join(d)));
        }
    }
    first_program(&dirs)
}

fn first_program(dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "video2x.exe"
    } else {
        "video2x"
    };
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// Version of a Video2X program, or `None` when it does not run.
pub fn video2x_version(program: &Path) -> Option<String> {
    let out = Command::new(program)
        .arg("-V")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

fn parse_version(out: &str) -> Option<String> {
    let v = out.split("Video2X version ").nth(1)?;
    v.split_whitespace().next().map(str::to_owned)
}

/// Upscales `input` into `output` (another `.mp4`, `.m4v` or `.mov`).
pub fn upscale(
    info: &FfmpegInfo,
    input: &Path,
    output: &Path,
    opts: &UpscaleOptions,
    on_progress: &mut dyn FnMut(UpscaleStage, f64),
) -> Result<UpscaleReport> {
    let started = Instant::now();
    if !(2..=4).contains(&opts.scale) {
        return Err(err(format!("scale must be 2, 3 or 4, not {}", opts.scale)));
    }
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| matches!(e.as_str(), "mp4" | "m4v" | "mov"))
        .ok_or_else(|| err(format!("{} must be an .mp4 or .mov", output.display())))?;
    let input = absolute(input)?;
    let output = absolute(output)?;
    let real_input = std::fs::canonicalize(&input).map_err(io_err(&input))?;
    if std::fs::canonicalize(&output).is_ok_and(|o| o == real_input) {
        return Err(err("the output would overwrite the video being upscaled"));
    }
    let program = find_video2x().ok_or(RenderError::Video2xNotFound)?;

    let source = probe(&info.tools, &input)?;
    if source.hdr {
        return Err(err(format!(
            "{} is HDR, and Video2X would flatten it; convert it to SDR first",
            input.display()
        )));
    }
    let mut notes = Vec::new();
    if source.variable_rate {
        notes.push(format!(
            "the original has a variable frame rate; the upscale is a constant {:.3} fps",
            source.fps()
        ));
    }

    // Beside the output: the intermediate files are large, and the finished
    // one can then be moved into place in one step.
    let dir = output.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(io_err(dir))?;
    let tmp = tempfile::Builder::new()
        .prefix(".detent-upscale-")
        .tempdir_in(dir)
        .map_err(io_err(dir))?;
    let (prepared, enlarged) = (tmp.path().join("in.mp4"), tmp.path().join("up.mp4"));
    let finished = tmp.path().join(format!("final.{ext}"));

    let mut cmd = ffmpeg(&info.tools);
    cmd.arg("-i")
        .arg(&input)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(prepare_filter(&source))
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "4"]);
    let us = (source.duration_s * 1e6) as i64;
    run_with_progress(cmd, &prepared, us, &mut |p| {
        on_progress(UpscaleStage::Preparing, p.fraction);
    })?;
    let ready = probe(&info.tools, &prepared)?;
    let frames = ready.frames.saturating_sub(PAD_FRAMES);
    if frames == 0 {
        return Err(err(format!("{} has no frames", input.display())));
    }
    let (w, h) = fit(
        ready.width * opts.scale,
        ready.height * opts.scale,
        opts.max_side,
    );
    if w.max(h) > MAX_SIDE {
        return Err(err(format!(
            "{}x{} at {}x is {w}x{h}, over the {MAX_SIDE}-pixel limit",
            ready.width, ready.height, opts.scale
        )));
    }

    // Plain relative names in its working directory: no path is ever
    // mistaken for an option or mangled by a code page.
    let mut args: Vec<OsString> = ["-i", "in.mp4", "-o", "up.mp4"].map(Into::into).into();
    args.extend(
        opts.model
            .args(opts.scale, w, h)
            .into_iter()
            .map(Into::into),
    );
    // An intermediate file, so fast and close to lossless.
    args.extend(["-c", "libx264", "-e", "crf=8", "-e", "preset=veryfast"].map(OsString::from));
    if let Some(gpu) = opts.gpu {
        args.extend(["-d".into(), gpu.to_string().into()]);
    }
    let upscaling = Instant::now();
    let run = run_video2x(&program, tmp.path(), &args, &mut |f| {
        on_progress(UpscaleStage::Upscaling, f);
    })?;
    let upscale_s = upscaling.elapsed().as_secs_f64();
    let written = probe(&info.tools, &enlarged).map_or(0, |p| p.frames);
    if written < frames {
        return Err(err(format!(
            "Video2X wrote {written} of {frames} frames ({}). {}",
            run.status, run.log
        )));
    }

    let x264 = EncoderChoice::Force(Encoder::Libx264);
    let encoder = match opts.encoder {
        EncoderChoice::Auto => match info.select(x264) {
            Err(_) if w.max(h) <= MAX_HARDWARE_SIDE => info.select(EncoderChoice::Auto),
            x264 => x264,
        },
        c => info.select(c),
    }?;
    let copy_audio = source
        .audio
        .iter()
        .all(|c| COPY_AUDIO.contains(&c.as_str()));
    if !copy_audio {
        notes.push(format!(
            "the {} audio was converted to AAC, which MP4 players expect",
            source.audio.join(" and ")
        ));
    }
    let line_up = finish_filter(&ready, frames, w, h, encoder);
    let command = |codec: &[String]| {
        let mut cmd = ffmpeg(&info.tools);
        cmd.args(encoder.global_args())
            .arg("-i")
            .arg(&enlarged)
            .arg("-i")
            .arg(&input)
            .args(["-map", "0:v:0", "-map", "1:a?", "-map_metadata", "1", "-vf"])
            .arg(&line_up)
            .arg("-r")
            .arg(format!("{}/{}", ready.rate.0, ready.rate.1))
            .args(codec)
            .args(color_args(&ready));
        if copy_audio {
            cmd.args(["-c:a", "copy"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "320k"]);
        }
        cmd.args(["-movflags", "+faststart"]);
        cmd
    };
    let quality_score = if encoder == Encoder::Libx264 {
        encode_checked(
            &info.tools,
            opts.quality,
            &command,
            &finished,
            (&enlarged, &line_up),
            &ready,
            on_progress,
        )?
    } else {
        let us = (frames as f64 / ready.fps() * 1e6) as i64;
        let cmd = command(&encoder.codec_args(opts.quality));
        run_with_progress(cmd, &finished, us, &mut |p| {
            on_progress(UpscaleStage::Encoding, p.fraction);
        })?;
        None
    };

    let done = probe(&info.tools, &finished)?;
    if done.frames != frames {
        return Err(RenderError::FrameCountMismatch {
            expected: frames,
            written: done.frames,
        });
    }
    if (done.width, done.height) != (w, h) || done.audio.len() != source.audio.len() {
        return Err(err(format!(
            "the result is {}x{} with {} audio track(s) instead of {w}x{h} with {}",
            done.width,
            done.height,
            done.audio.len(),
            source.audio.len()
        )));
    }
    std::fs::rename(&finished, &output).map_err(io_err(&output))?;
    Ok(UpscaleReport {
        output_bytes: std::fs::metadata(&output).map_or(0, |m| m.len()),
        output_path: output.display().to_string(),
        from: [ready.width, ready.height],
        to: [w, h],
        model: opts.model,
        encoder,
        quality_score,
        frames,
        has_audio: !done.audio.is_empty(),
        wall_ms: started.elapsed().as_millis() as u64,
        upscale_fps: ready.frames as f64 / upscale_s.max(1e-3),
        notes,
    })
}

fn err(m: impl Into<String>) -> RenderError {
    RenderError::Upscale(m.into())
}

pub(crate) fn ffmpeg(tools: &Tools) -> Command {
    let mut c = Command::new(&tools.ffmpeg);
    c.args(["-nostdin", "-hide_banner", "-v", "error", "-y"]);
    c
}

/// Constant frame rate from time zero, even sides, limited range, and the
/// spare frames at the end.
fn prepare_filter(p: &Probe) -> String {
    let range = if p.full_range {
        "scale=out_range=tv,"
    } else {
        ""
    };
    format!(
        "fps={}/{}:start_time=0,crop=trunc(iw/2)*2:trunc(ih/2)*2,{range}format=yuv420p,\
         tpad=stop_mode=clone:stop={PAD_FRAMES}",
        p.rate.0, p.rate.1
    )
}

/// Drops the spare frames, re-times the rest and fixes the size.
fn finish_filter(p: &Probe, frames: u64, w: u32, h: u32, encoder: Encoder) -> String {
    let (num, den) = p.rate;
    let sar = p.sar.as_deref().map_or("1", |s| s).replace(':', "/");
    format!(
        "trim=end_frame={frames},setpts=N*{den}/({num}*TB),scale={w}:{h}:flags=lanczos,\
         setsar={sar},{}",
        encoder.upload_filter()
    )
}

/// The original's colour tags, which Video2X does not keep complete.
pub(crate) fn color_args(p: &Probe) -> Vec<String> {
    [
        ("-colorspace", &p.matrix),
        ("-color_primaries", &p.primaries),
        ("-color_trc", &p.transfer),
        ("-color_range", &p.range),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.as_ref().map(|v| [k.to_owned(), v.clone()]))
    .flatten()
    .collect()
}

struct Video2xRun {
    status: String,
    log: String,
}

/// Runs Video2X in `dir`, reporting the fraction of frames done.
fn run_video2x(
    program: &Path,
    dir: &Path,
    args: &[OsString],
    on_progress: &mut dyn FnMut(f64),
) -> Result<Video2xRun> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            ErrorKind::NotFound => RenderError::Video2xNotFound,
            _ => err(format!("could not start {}: {e}", program.display())),
        })?;
    let stderr = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = e.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let mut log = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let (mut buf, mut line) = ([0_u8; 4096], Vec::new());
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            // The progress line is redrawn with carriage returns.
            for &b in &buf[..n] {
                if b != b'\r' && b != b'\n' {
                    line.push(b);
                    continue;
                }
                take_line(&mut line, &mut log, on_progress);
            }
        }
        take_line(&mut line, &mut log, on_progress);
    }
    let status = child.wait().map_err(io_err(program))?.to_string();
    if let Some(e) = stderr.and_then(|h| h.join().ok()) {
        log.extend(e.lines().map(str::to_owned));
    }
    let from = log.len().saturating_sub(12);
    Ok(Video2xRun {
        status,
        log: log[from..].join("\n"),
    })
}

fn take_line(line: &mut Vec<u8>, log: &mut Vec<String>, on_progress: &mut dyn FnMut(f64)) {
    let text = String::from_utf8_lossy(line).trim().to_owned();
    line.clear();
    if let Some(f) = parse_progress(&text) {
        on_progress(f);
    } else if !text.is_empty() {
        log.push(text);
    }
}

/// `frame=59/118 (50.00%); fps=…` → 0.5.
fn parse_progress(line: &str) -> Option<f64> {
    let (done, rest) = line.split_once("frame=")?.1.split_once('/')?;
    let total = rest.split_whitespace().next()?.parse::<f64>().ok()?;
    let done = done.parse::<f64>().ok()?;
    (total > 0.0).then(|| (done / total).clamp(0.0, 1.0))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Probe {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) frames: u64,
    rate: (u32, u32),
    variable_rate: bool,
    pub(crate) duration_s: f64,
    full_range: bool,
    pub(crate) hdr: bool,
    sar: Option<String>,
    matrix: Option<String>,
    primaries: Option<String>,
    transfer: Option<String>,
    range: Option<String>,
    pub(crate) audio: Vec<String>,
}

impl Probe {
    fn fps(&self) -> f64 {
        f64::from(self.rate.0) / f64::from(self.rate.1.max(1))
    }
}

pub(crate) fn probe(tools: &Tools, path: &Path) -> Result<Probe> {
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-count_packets", "-of", "json"])
        .args(["-show_streams", "-show_format"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffprobe",
            path: tools.ffprobe.display().to_string(),
            source,
        })?;
    if !out.status.success() {
        return Err(RenderError::ToolFailed {
            tool: "ffprobe",
            status: out.status.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    serde_json::from_slice(&out.stdout)
        .ok()
        .and_then(|v| read_probe(&v))
        .ok_or_else(|| err(format!("{} has no readable video track", path.display())))
}

fn read_probe(v: &serde_json::Value) -> Option<Probe> {
    let streams = v["streams"].as_array()?;
    let s = streams.iter().find(|s| s["codec_type"] == "video")?;
    let text = |k: &str| {
        s[k].as_str()
            .filter(|t| !matches!(*t, "unknown" | "reserved" | "N/A"))
            .map(str::to_owned)
    };
    let number = |x: &serde_json::Value| x.as_str().and_then(|t| t.parse::<f64>().ok());
    let rate = |k: &str| {
        let (n, d) = s[k].as_str()?.split_once('/')?;
        let (n, d) = (n.parse::<u32>().ok()?, d.parse::<u32>().ok()?);
        (n > 0 && d > 0).then_some((n, d))
    };
    let value = |(n, d): (u32, u32)| f64::from(n) / f64::from(d);
    // The nominal rate is exact ("30000/1001") where the average is rounded
    // by the file's length; they only differ for real on variable-rate files.
    let (nominal, average) = (rate("r_frame_rate"), rate("avg_frame_rate"));
    let variable_rate = nominal
        .zip(average)
        .is_some_and(|(n, a)| (value(n) / value(a) - 1.0).abs() > 0.005);
    let rate = if variable_rate {
        average
    } else {
        nominal.or(average)
    }?;
    let transfer = text("color_transfer");
    Some(Probe {
        width: u32::try_from(s["width"].as_u64()?).ok()?,
        height: u32::try_from(s["height"].as_u64()?).ok()?,
        frames: s["nb_read_packets"].as_str()?.parse().ok()?,
        rate,
        variable_rate,
        duration_s: number(&s["duration"])
            .or_else(|| number(&v["format"]["duration"]))
            .unwrap_or(0.0),
        full_range: s["color_range"] == "pc",
        hdr: matches!(transfer.as_deref(), Some("smpte2084" | "arib-std-b67")),
        sar: text("sample_aspect_ratio").filter(|r| !r.starts_with("0:") && r != "1:1"),
        matrix: text("color_space"),
        primaries: text("color_primaries"),
        transfer,
        range: text("color_range"),
        audio: streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .map(|s| s["codec_name"].as_str().unwrap_or("unknown").to_owned())
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn video(extra: serde_json::Value) -> Probe {
        let mut s = json!({
            "codec_type": "video", "width": 1080, "height": 1920, "nb_read_packets": "942",
            "r_frame_rate": "30/1", "avg_frame_rate": "30/1", "duration": "31.4"
        });
        for (k, v) in extra.as_object().unwrap() {
            s[k] = v.clone();
        }
        read_probe(&json!({ "streams": [s, { "codec_type": "audio", "codec_name": "aac" }] }))
            .unwrap()
    }

    #[test]
    fn each_model_asks_for_a_scale_video2x_has() {
        let join = |m: UpscaleModel, s| m.args(s, 2160, 3840).join(" ");
        assert!(join(UpscaleModel::Animation, 3).ends_with("realesr-animevideov3 -s 3"));
        // There is no 2x file for this model.
        assert!(join(UpscaleModel::Footage, 2).ends_with("realesrgan-plus -s 4"));
        assert!(join(UpscaleModel::Fast, 2).ends_with("anime4k-v4-a+a -w 2160 -h 3840"));
    }

    #[test]
    fn the_output_is_named_after_the_input() {
        let out = default_output(&Path::new("shorts").join("my clip.v2.mov"), 2);
        assert_eq!(out, Path::new("shorts").join("my clip.v2-2x.mp4"));
    }

    #[test]
    fn final_renders_become_4k_and_no_larger() {
        let to = |w: u32, h: u32| scale_to_4k(w, h).map(|s| (s, fit(w * s, h * s, Some(SIDE_4K))));
        assert_eq!(to(1080, 1920), Some((2, (2160, 3840))));
        assert_eq!(to(720, 1280), Some((3, (2160, 3840))));
        assert_eq!(to(1080, 1080), Some((2, (2160, 2160))));
        assert_eq!(to(1440, 2560), Some((2, (2160, 3840))));
        assert_eq!(to(360, 640), Some((4, (1440, 2560))));
        assert_eq!(to(2160, 3840), None);
        assert_eq!(to(4096, 1716), None);
    }

    #[test]
    fn progress_and_version_lines() {
        let line = "\u{1b}[Kframe=59/118 (50.00%); fps=3.58; elapsed=00:00:16";
        assert_eq!(parse_progress(line), Some(0.5));
        assert_eq!(parse_progress("frame=0/0 (0.00%)"), None);
        assert_eq!(parse_progress("[info] Processing file: in.mp4"), None);
        assert_eq!(
            parse_version("[2026-12-28] [info] Video2X version 6.4.0\n").as_deref(),
            Some("6.4.0")
        );
        assert_eq!(parse_version("something else"), None);
    }

    #[test]
    fn a_redrawn_progress_line_does_not_fill_the_log() {
        let (mut log, mut seen) = (Vec::new(), Vec::new());
        for l in [
            "frame=1/4 (25%)",
            "",
            "[critical] no device",
            "frame=4/4 (100%)",
        ] {
            take_line(&mut l.as_bytes().to_vec(), &mut log, &mut |f| seen.push(f));
        }
        assert_eq!(log, ["[critical] no device"]);
        assert_eq!(seen, [0.25, 1.0]);
    }

    #[test]
    fn probe_reads_rate_colour_and_audio() {
        let p = video(json!({ "color_space": "bt709", "color_transfer": "unknown",
                              "sample_aspect_ratio": "1:1" }));
        assert_eq!(
            (p.width, p.height, p.frames, p.rate),
            (1080, 1920, 942, (30, 1))
        );
        assert!(!p.variable_rate && !p.hdr && !p.full_range && p.sar.is_none());
        assert_eq!(p.audio, ["aac"]);
        assert_eq!(color_args(&p), ["-colorspace", "bt709"]);
        assert!(video(json!({ "color_transfer": "smpte2084" })).hdr);
        assert!(read_probe(&json!({ "streams": [{ "codec_type": "audio" }] })).is_none());
    }

    #[test]
    fn the_nominal_rate_is_used_unless_the_rate_varies() {
        let ntsc = json!({ "r_frame_rate": "30000/1001", "avg_frame_rate": "28260000/942943" });
        assert_eq!(video(ntsc).rate, (30000, 1001));
        let phone = video(json!({ "r_frame_rate": "90000/1", "avg_frame_rate": "2997/100" }));
        assert!(phone.variable_rate);
        assert_eq!(phone.rate, (2997, 100));
    }

    #[test]
    fn filters_add_and_remove_the_spare_frames() {
        let p = video(json!({ "sample_aspect_ratio": "4:3", "color_range": "pc" }));
        let f = prepare_filter(&p);
        assert!(f.starts_with("fps=30/1:start_time=0,"), "{f}");
        assert!(f.contains("out_range=tv") && f.ends_with("stop=8"), "{f}");
        let f = finish_filter(&p, 942, 2160, 3840, Encoder::Libx264);
        assert!(
            f.starts_with("trim=end_frame=942,setpts=N*1/(30*TB)"),
            "{f}"
        );
        assert!(
            f.contains("scale=2160:3840") && f.contains("setsar=4/3"),
            "{f}"
        );
    }

    #[test]
    fn a_program_is_found_in_the_first_folder_that_has_it() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        assert_eq!(first_program(&[a.clone(), b.clone()]), None);
        let name = if cfg!(windows) {
            "video2x.exe"
        } else {
            "video2x"
        };
        std::fs::write(b.join(name), "").unwrap();
        assert_eq!(first_program(&[a, b.clone()]), Some(b.join(name)));
    }
}
