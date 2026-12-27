//! Thumbnail rendering: shortlist frames from the index, keep the sharpest,
//! crop toward the face and draw the words with libass.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use detent_core::MediaIndex;
use detent_core::thumbnail::{
    FrameCandidate, ThumbnailSpec, ThumbnailTextPosition, face_at, plan_layout, rank_frames,
    thumbnail_ass,
};
use serde::Serialize;

use crate::Tools;
use crate::error::{RenderError, Result, io_err};

/// Width of the grey frames used to measure sharpness.
const PROBE_W: u32 = 320;

/// One rendered thumbnail.
#[derive(Debug, Clone, Serialize)]
pub struct Thumbnail {
    /// Image on disk.
    pub path: String,
    /// Source time of the frame (ms).
    pub t_ms: u64,
    /// Final score in `[0, 1]` (telemetry x sharpness).
    pub score: f64,
    /// Relative sharpness among the shortlisted frames (`1` = sharpest).
    pub sharpness: f64,
    /// Whether the frame was framed on a detected face.
    pub face: bool,
    /// Where the text went.
    pub text_position: ThumbnailTextPosition,
    /// Why this frame was chosen.
    pub reasons: Vec<String>,
}

/// A frame that was considered but not rendered (pass its `t_ms` as `at_ms`).
#[derive(Debug, Clone, Serialize)]
pub struct Alternative {
    /// Source time (ms).
    pub t_ms: u64,
    /// Final score.
    pub score: f64,
    /// Why it ranked.
    pub reasons: Vec<String>,
}

/// Result of [`make_thumbnails`].
#[derive(Debug, Clone, Serialize)]
pub struct ThumbnailReport {
    /// Rendered thumbnails, best first.
    pub thumbnails: Vec<Thumbnail>,
    /// Other good frames.
    pub alternatives: Vec<Alternative>,
}

fn tool_err(tools: &Tools) -> impl FnOnce(std::io::Error) -> RenderError + '_ {
    move |source| RenderError::ToolNotFound {
        tool: "ffmpeg",
        path: tools.ffmpeg.display().to_string(),
        source,
    }
}

fn absolute(p: &Path) -> Result<PathBuf> {
    if p.is_absolute() {
        return Ok(p.to_path_buf());
    }
    Ok(std::env::current_dir().map_err(io_err(p))?.join(p))
}

/// Path of variant `k` (0-based): `out.jpg`, `out-2.jpg`, ...
pub fn variant_path(output: &Path, k: usize) -> PathBuf {
    if k == 0 {
        return output.to_path_buf();
    }
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "thumbnail".into());
    let name = match output.extension() {
        Some(e) => format!("{stem}-{}.{}", k + 1, e.to_string_lossy()),
        None => format!("{stem}-{}", k + 1),
    };
    output.with_file_name(name)
}

/// Variance of the 4-neighbour Laplacian of a grey frame: high for crisp
/// edges, low for motion blur, defocus and transition dissolves.
pub fn laplacian_variance(gray: &[u8], w: usize, h: usize) -> f64 {
    if w < 3 || h < 3 || gray.len() < w * h {
        return 0.0;
    }
    let (mut sum, mut sum2, mut n) = (0.0_f64, 0.0_f64, 0.0_f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let c = f64::from(gray[y * w + x]);
            let l = f64::from(gray[y * w + x - 1])
                + f64::from(gray[y * w + x + 1])
                + f64::from(gray[(y - 1) * w + x])
                + f64::from(gray[(y + 1) * w + x])
                - 4.0 * c;
            sum += l;
            sum2 += l * l;
            n += 1.0;
        }
    }
    let mean = sum / n;
    sum2 / n - mean * mean
}

/// Decodes one grey frame at `t_ms` and returns its sharpness, or `None`
/// when there is no frame there (the video stream ends before the file
/// does, as when the audio runs longer). FFmpeg exits cleanly and writes
/// nothing in that case.
fn sharpness_at(
    tools: &Tools,
    src: &Path,
    t_ms: u64,
    src_w: u32,
    src_h: u32,
) -> Result<Option<f64>> {
    let h = ((f64::from(PROBE_W) * f64::from(src_h) / f64::from(src_w.max(1)) / 2.0).round()
        as u32
        * 2)
    .max(2);
    let out = Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-nostdin", "-ss"])
        .arg(format!("{:.3}", t_ms as f64 / 1e3))
        .arg("-i")
        .arg(src)
        .args(["-frames:v", "1", "-an", "-vf"])
        .arg(format!("scale={PROBE_W}:{h}:flags=area,format=gray"))
        .args(["-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(tool_err(tools))?;
    if !out.status.success() {
        return Err(RenderError::ToolFailed {
            tool: "ffmpeg",
            status: out.status.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    let (w, h) = (PROBE_W as usize, h as usize);
    if out.stdout.len() < w * h {
        return Ok(None);
    }
    Ok(Some(laplacian_variance(&out.stdout, w, h)))
}

/// Picks frames and renders `spec.variant_count()` thumbnails. The first is
/// written to `output`, the others to `name-2.jpg`, `name-3.jpg`, ...
pub fn make_thumbnails(
    tools: &Tools,
    index: &MediaIndex,
    spec: &ThumbnailSpec,
    output: &Path,
) -> Result<ThumbnailReport> {
    let video = index.source.video.as_ref().ok_or_else(|| {
        RenderError::InvalidTimeline(vec!["the indexed file has no video stream".into()])
    })?;
    let (src_w, src_h) = (video.width, video.height);
    let src = absolute(Path::new(&index.source.path))?;
    let output = absolute(output)?;
    let want = spec.variant_count();

    // Shortlist from telemetry, then rescore by measured sharpness.
    let shortlist: Vec<FrameCandidate> = match spec.at_ms {
        Some(t) => {
            let t = t.min(index.source.duration_ms.saturating_sub(1));
            vec![FrameCandidate {
                t_ms: t,
                score: 1.0,
                face: face_at(index, t),
                reasons: vec!["the requested frame".into()],
            }]
        }
        None => {
            let mut c = rank_frames(index, spec.within_ms, (want * 3).max(6));
            if c.is_empty() {
                let (a, b) = spec.within_ms.unwrap_or((0, index.source.duration_ms));
                let t = a + b.saturating_sub(a) / 2;
                c.push(FrameCandidate {
                    t_ms: t,
                    score: 0.5,
                    face: face_at(index, t),
                    reasons: vec!["middle of the range (too short to rank)".into()],
                });
            }
            c
        }
    };
    let probed: Vec<Option<f64>> = shortlist
        .iter()
        .map(|c| sharpness_at(tools, &src, c.t_ms, src_w, src_h))
        .collect::<Result<_>>()?;
    // A candidate with no frame would "render" to no file at all.
    let (shortlist, sharp): (Vec<FrameCandidate>, Vec<f64>) = shortlist
        .into_iter()
        .zip(probed)
        .filter_map(|(c, s)| s.map(|s| (c, s)))
        .unzip();
    if shortlist.is_empty() {
        let at = match spec.at_ms {
            Some(t) => format!("at {:.3} s", t as f64 / 1e3),
            None => "at any shortlisted time".into(),
        };
        return Err(RenderError::InvalidTimeline(vec![format!(
            "{} has no video frame {at}; its picture ends before the file does \
             (a longer audio track), so pick an earlier time",
            src.display()
        )]));
    }
    let max_sharp = sharp.iter().copied().fold(0.0_f64, f64::max).max(1e-9);
    let mut ranked: Vec<(FrameCandidate, f64, f64)> = shortlist
        .into_iter()
        .zip(sharp)
        .map(|(c, s)| {
            let rel = s / max_sharp;
            let score = if spec.at_ms.is_some() {
                1.0
            } else {
                c.score * (0.55 + 0.45 * rel)
            };
            (c, score, rel)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.t_ms.cmp(&b.0.t_ms)));

    let work = tempfile::Builder::new()
        .prefix("detent-thumb-")
        .tempdir()
        .map_err(io_err(Path::new("tempdir")))?;
    let mut thumbnails = Vec::new();
    for (k, (c, score, rel)) in ranked.iter().take(want).enumerate() {
        let layout = plan_layout(spec, f64::from(src_w), f64::from(src_h), c.face);
        let path = variant_path(&output, k);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let (x, y, w, h) = layout.crop;
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let (cw, ch) = (even(w).min(src_w), even(h).min(src_h));
        let cx = (x.round() as u32).min(src_w - cw);
        let cy = (y.round() as u32).min(src_h - ch);
        let mut vf = format!(
            "crop={cw}:{ch}:{cx}:{cy},scale={}:{}:flags=lanczos,setsar=1,\
eq=contrast=1.10:saturation=1.25:brightness=0.015,unsharp=5:5:0.7:5:5:0.0,vignette=angle=PI/5",
            layout.size.0, layout.size.1
        );
        if let Some(ass) = thumbnail_ass(spec, &layout) {
            let file = format!("thumb{k}.ass");
            let p = work.path().join(&file);
            std::fs::write(&p, ass).map_err(io_err(&p))?;
            vf.push_str(&format!(",ass=filename={file}"));
        }
        let quality: &[&str] = match path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .as_deref()
        {
            Some("png") => &[],
            Some("webp") => &["-quality", "92"],
            _ => &["-q:v", "2"],
        };
        let out = Command::new(&tools.ffmpeg)
            .current_dir(work.path())
            .args(["-v", "error", "-nostdin", "-y", "-ss"])
            .arg(format!("{:.3}", c.t_ms as f64 / 1e3))
            .arg("-i")
            .arg(&src)
            .args(["-frames:v", "1", "-an", "-vf"])
            .arg(vf)
            .args(quality)
            .args(["-update", "1"])
            .arg(&path)
            .stdin(Stdio::null())
            .output()
            .map_err(tool_err(tools))?;
        if !out.status.success() {
            return Err(RenderError::ToolFailed {
                tool: "ffmpeg",
                status: out.status.to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            });
        }
        let mut reasons = c.reasons.clone();
        if *rel >= 0.999 && ranked.len() > 1 {
            reasons.push("sharpest of the shortlisted frames".into());
        }
        thumbnails.push(Thumbnail {
            path: path.display().to_string(),
            t_ms: c.t_ms,
            score: (score * 1_000.0).round() / 1_000.0,
            sharpness: (rel * 1_000.0).round() / 1_000.0,
            face: c.face.is_some(),
            text_position: layout.text_position,
            reasons,
        });
    }
    let alternatives = ranked
        .iter()
        .skip(want)
        .map(|(c, s, _)| Alternative {
            t_ms: c.t_ms,
            score: (s * 1_000.0).round() / 1_000.0,
            reasons: c.reasons.clone(),
        })
        .collect();
    Ok(ThumbnailReport {
        thumbnails,
        alternatives,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_paths() {
        let p = Path::new("/o/thumb.jpg");
        assert_eq!(variant_path(p, 0), Path::new("/o/thumb.jpg"));
        assert_eq!(variant_path(p, 2), Path::new("/o/thumb-3.jpg"));
        assert_eq!(variant_path(Path::new("/o/t"), 1), Path::new("/o/t-2"));
    }

    #[test]
    fn laplacian_prefers_edges_over_blur() {
        let (w, h) = (32, 32);
        let sharp: Vec<u8> = (0..w * h)
            .map(|i| {
                if (i % w / 4 + i / w / 4) % 2 == 0 {
                    0
                } else {
                    255
                }
            })
            .collect();
        let flat = vec![128_u8; w * h];
        let ramp: Vec<u8> = (0..w * h).map(|i| (i % w * 8) as u8).collect();
        let s = laplacian_variance(&sharp, w, h);
        assert!(s > laplacian_variance(&ramp, w, h));
        assert_eq!(laplacian_variance(&flat, w, h), 0.0);
        assert_eq!(laplacian_variance(&[], 0, 0), 0.0);
    }
}
