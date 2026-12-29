//! The last step of every final render: 4K, then a smaller file that looks
//! the same.
//!
//! Hardware encoders are fast but spend about twice the bits, so the file
//! people get is written by x264 at a slow setting, compared with the picture
//! it was made from (VMAF), and written again with more bits if it falls
//! short.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::encoder::{Encoder, FfmpegInfo, Quality, Tools};
use crate::error::{RenderError, Result, io_err};
use crate::exec::run_with_progress;
use crate::upscale::{
    self, Probe, SIDE_4K, UpscaleOptions, UpscaleReport, UpscaleStage, color_args, ffmpeg, probe,
    scale_to_4k,
};

/// Lowest VMAF (0-100, 4K model) a compressed file may have. Differences are
/// not visible in normal viewing from about 95.
const GOOD_SCORE: f64 = 97.0;
/// x264 quality used when the normal one scores too low.
const CAREFUL_CRF: &str = "12";
/// A new file must be at least this much smaller to replace the render.
const WORTH_IT: f64 = 0.9;

/// What [`finish`] did to a final render.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Finished {
    /// The upscale to 4K, which also compresses.
    pub upscaled: Option<UpscaleReport>,
    /// The compression, for a video that was not upscaled.
    pub compressed: Option<Compressed>,
    /// The file as rendered, when the video was replaced.
    pub original_path: Option<String>,
    /// Why a step was left out.
    pub notes: Vec<String>,
}

/// A file made smaller at the same size and length.
#[derive(Debug, Clone, Serialize)]
pub struct Compressed {
    /// Bytes before.
    pub from_bytes: u64,
    /// Bytes after.
    pub to_bytes: u64,
    /// VMAF against the render (100 = the same); `None` when this FFmpeg
    /// cannot measure it.
    pub quality_score: Option<f64>,
}

/// Turns a final render into 4K when Video2X is installed, and compresses it
/// without visible loss. The result takes the render's name; the render stays
/// beside it as `<name>-detent-render.mp4`.
///
/// Never fails: a step that cannot run leaves the video as it is, and `notes`
/// says why. `DETENT_FINISH=0` turns both steps off.
pub fn finish(
    info: &FfmpegInfo,
    video: &Path,
    on_progress: &mut dyn FnMut(UpscaleStage, f64),
) -> Finished {
    let mut done = Finished::default();
    if std::env::var("DETENT_FINISH").is_ok_and(|v| v == "0") {
        done.notes
            .push("not upscaled or compressed: DETENT_FINISH=0".into());
        return done;
    }
    match to_4k(info, video, on_progress) {
        Ok((report, original)) => {
            done.upscaled = Some(report);
            done.original_path = Some(original.display().to_string());
            return done;
        }
        Err(why) => done.notes.push(format!("not upscaled to 4K: {why}")),
    }
    match compress(info, video, on_progress) {
        Ok((report, original)) => {
            done.compressed = Some(report);
            done.original_path = Some(original.display().to_string());
        }
        Err(why) => done.notes.push(format!("not compressed: {why}")),
    }
    done
}

fn to_4k(
    info: &FfmpegInfo,
    video: &Path,
    on_progress: &mut dyn FnMut(UpscaleStage, f64),
) -> Result<(UpscaleReport, PathBuf)> {
    let p = probe(&info.tools, video)?;
    let scale = scale_to_4k(p.width, p.height)
        .ok_or_else(|| err(format!("already {}x{}", p.width, p.height)))?;
    let opts = UpscaleOptions {
        scale,
        max_side: Some(SIDE_4K),
        ..UpscaleOptions::default()
    };
    let larger = beside(video, "-detent-unfinished");
    let mut report = upscale::upscale(info, video, &larger, &opts, on_progress)?;
    let original = put_in_place(&larger, video)?;
    report.output_path = video.display().to_string();
    Ok((report, original))
}

fn compress(
    info: &FfmpegInfo,
    video: &Path,
    on_progress: &mut dyn FnMut(UpscaleStage, f64),
) -> Result<(Compressed, PathBuf)> {
    let p = probe(&info.tools, video)?;
    if p.hdr {
        return Err(err("HDR video is kept as it is"));
    }
    if !info.working_encoders().contains(&Encoder::Libx264) {
        return Err(err("this FFmpeg has no libx264"));
    }
    let smaller = beside(video, "-detent-unfinished");
    let made = (|| {
        let score = encode_checked(
            &info.tools,
            Quality::High,
            &|crf| {
                let mut cmd = ffmpeg(&info.tools);
                cmd.arg("-i")
                    .arg(video)
                    .args(["-map", "0:v:0", "-map", "0:a?", "-c:a", "copy"])
                    .args(["-fps_mode", "passthrough"])
                    .args(crf)
                    .args(color_args(&p))
                    .args(["-movflags", "+faststart"]);
                cmd
            },
            &smaller,
            (video, "null"),
            &p,
            on_progress,
        )?;
        let new = probe(&info.tools, &smaller)?;
        if new.frames != p.frames {
            return Err(RenderError::FrameCountMismatch {
                expected: p.frames,
                written: new.frames,
            });
        }
        if new.audio.len() != p.audio.len() {
            return Err(err("the audio was lost"));
        }
        if let Some(s) = score.filter(|s| *s < GOOD_SCORE) {
            return Err(err(format!("it would lose quality (score {s:.1})")));
        }
        let size = |f: &Path| std::fs::metadata(f).map(|m| m.len()).map_err(io_err(f));
        let report = Compressed {
            from_bytes: size(video)?,
            to_bytes: size(&smaller)?,
            quality_score: score,
        };
        if report.to_bytes as f64 > report.from_bytes as f64 * WORTH_IT {
            return Err(err("already compact"));
        }
        Ok(report)
    })();
    match made {
        Ok(report) => Ok((report, put_in_place(&smaller, video)?)),
        Err(e) => {
            let _ = std::fs::remove_file(&smaller);
            Err(e)
        }
    }
}

/// Runs the x264 encode `command` builds from its codec arguments, scores the
/// result against `reference` (a file and the filter that lines it up), and
/// encodes once more with more bits when a high-quality file scores too low.
pub(crate) fn encode_checked(
    tools: &Tools,
    quality: Quality,
    command: &dyn Fn(&[String]) -> Command,
    output: &Path,
    reference: (&Path, &str),
    p: &Probe,
    on_progress: &mut dyn FnMut(UpscaleStage, f64),
) -> Result<Option<f64>> {
    let us = (p.duration_s * 1e6) as i64;
    let mut args = Encoder::Libx264.codec_args(quality);
    let mut encode = |args: &[String]| -> Result<Option<f64>> {
        run_with_progress(command(args), output, us, &mut |p| {
            on_progress(UpscaleStage::Encoding, p.fraction);
        })?;
        on_progress(UpscaleStage::Checking, 0.0);
        let score = quality_score(tools, output, reference);
        on_progress(UpscaleStage::Checking, 1.0);
        Ok(score)
    };
    let score = encode(&args)?;
    if quality != Quality::High || score.is_none_or(|s| s >= GOOD_SCORE) {
        return Ok(score);
    }
    // FFmpeg takes the last value of a repeated option.
    args.extend(["-crf".into(), CAREFUL_CRF.into()]);
    encode(&args)
}

/// Mean VMAF of every fifth frame, or `None` when FFmpeg has no libvmaf.
fn quality_score(tools: &Tools, file: &Path, reference: (&Path, &str)) -> Option<f64> {
    let threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(1, 16));
    // Frames are paired by number, whatever the two files' time bases are.
    let line_up = "settb=1/30,setpts=N";
    let graph = format!(
        "[0:v]{line_up}[a];[1:v]{},{line_up}[b];\
         [a][b]libvmaf=model=version=vmaf_4k_v0.6.1neg:n_subsample=5:n_threads={threads}",
        reference.1
    );
    let out = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-hide_banner", "-nostats", "-v", "info", "-i"])
        .arg(file)
        .arg("-i")
        .arg(reference.0)
        .args(["-an", "-lavfi", &graph, "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let score = parse_score(&String::from_utf8_lossy(&out.stderr));
    if score.is_none() {
        tracing::debug!("no VMAF score from ffmpeg ({})", out.status);
    }
    score
}

/// The score in an FFmpeg log. `nan` or `inf` is no measurement: it would
/// pass every `< GOOD_SCORE` check, so it reads as no score at all.
fn parse_score(log: &str) -> Option<f64> {
    let rest = log.rsplit_once("VMAF score: ")?.1;
    let score: f64 = rest.split_whitespace().next()?.parse().ok()?;
    score.is_finite().then_some(score)
}

/// Moves `new` to `video`'s name, keeping the old file beside it.
fn put_in_place(new: &Path, video: &Path) -> Result<PathBuf> {
    // A name no footage has: a file already called this is from an earlier run.
    let original = beside(video, "-detent-render");
    if let Err(e) = std::fs::rename(video, &original) {
        let _ = std::fs::remove_file(new);
        return Err(io_err(video)(e));
    }
    if let Err(e) = std::fs::rename(new, video) {
        // Put the render back rather than leave its name empty.
        let _ = std::fs::rename(&original, video);
        let _ = std::fs::remove_file(new);
        return Err(io_err(video)(e));
    }
    Ok(original)
}

/// `name.mp4` → `name<suffix>.mp4`, in the same folder.
fn beside(video: &Path, suffix: &str) -> PathBuf {
    let mut name = video.file_stem().unwrap_or_default().to_os_string();
    name.push(suffix);
    if let Some(e) = video.extension() {
        name.push(".");
        name.push(e);
    }
    video.with_file_name(name)
}

fn err(m: impl Into<String>) -> RenderError {
    RenderError::Finish(m.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_scores() {
        assert_eq!(
            beside(&Path::new("out").join("a.b.mp4"), "-detent-render"),
            Path::new("out").join("a.b-detent-render.mp4")
        );
        let log = "frame=1\n[Parsed_libvmaf_4 @ 000] VMAF score: 98.912345\n";
        assert_eq!(parse_score(log), Some(98.912_345));
        assert_eq!(parse_score("No such filter: 'libvmaf'"), None);
    }

    #[test]
    fn a_score_that_is_not_a_number_is_no_score() {
        for bad in ["nan", "-nan", "inf", "NaN"] {
            let log = format!("[Parsed_libvmaf_4 @ 000] VMAF score: {bad}\n");
            assert_eq!(parse_score(&log), None, "{bad}");
        }
    }

    #[test]
    fn the_new_file_takes_the_name_and_the_render_moves_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("short.mp4");
        let new = dir.path().join("short-detent-unfinished.mp4");
        let kept = dir.path().join("short-detent-render.mp4");
        std::fs::write(&video, "render").unwrap();
        std::fs::write(&new, "finished").unwrap();
        // Left by an earlier run of the same render.
        std::fs::write(&kept, "older render").unwrap();
        assert_eq!(put_in_place(&new, &video).unwrap(), kept);
        assert_eq!(std::fs::read_to_string(&video).unwrap(), "finished");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "render");
        assert!(!new.exists());
    }

    #[test]
    fn a_failed_swap_leaves_the_render_under_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("short.mp4");
        std::fs::write(&video, "render").unwrap();
        let missing = dir.path().join("short-detent-unfinished.mp4");
        let e = put_in_place(&missing, &video).unwrap_err();
        assert!(e.to_string().contains("short.mp4"), "{e}");
        assert_eq!(std::fs::read_to_string(&video).unwrap(), "render");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
