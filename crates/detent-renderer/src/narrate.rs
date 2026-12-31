//! Executes a [`detent_core::narrate`] plan: measures the footage, shortens
//! the pauses in the voiceover, cuts every shot, mixes voice, music bed and
//! recorded effects, and burns shakes, flashes, the progress bar and the
//! captions into a 1080x1920 file.
//!
//! The audio is mixed in-process (decoded to `f32` by FFmpeg) so the bed
//! level under the voice is *measured*, not assumed, and reported.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use detent_core::narrate::{
    self, ActiveArea, BAND_Y, EditFinding, NarrWord, NarratePlan, Narration, OUT_H, OUT_W,
    SfxCounts, SfxFamily, SourceFacts,
};
use serde::Serialize;

use crate::encoder::{FfmpegInfo, Tools};
use crate::error::{RenderError, Result, io_err};

const SR: usize = 48_000;
/// Voice level the mix is built at before loudness normalisation (dBFS).
const VL: f64 = -16.0;

/// What [`render`] produced.
#[derive(Debug, Clone, Serialize)]
pub struct NarrateReport {
    /// The finished short.
    pub output: String,
    /// Length (s).
    pub duration_s: f64,
    /// Integrated loudness of the final mix (LUFS).
    pub loudness_lufs: Option<f64>,
    /// Measured: how far the music sits under the voice while speaking (dB).
    pub bed_under_voice_db: Option<f64>,
    /// Pauses removed from the voiceover (s).
    pub pauses_removed_s: f64,
    /// Number of shots, including the loop freeze.
    pub shots: usize,
    /// Effects placed.
    pub sfx: usize,
    /// Edit checks (machine-made patterns).
    pub findings: Vec<EditFinding>,
    /// Notes (slowed shots, guessed hits, missing effects).
    pub notes: Vec<String>,
    /// Work folder with the caption file, the edit manifest and the parts.
    pub work_dir: String,
}

/// Options for [`render`].
#[derive(Debug, Clone, Default)]
pub struct NarrateOptions {
    /// Rebuild only the sound and remux it onto an existing output.
    pub audio_only: bool,
}

fn narr_err(msg: impl Into<String>) -> RenderError {
    RenderError::Narrate(msg.into())
}

fn run_ffmpeg(tools: &Tools, cwd: &Path, args: &[String]) -> Result<()> {
    let mut last = String::new();
    // Some FFmpeg builds crash now and then on Windows; a retry gets through.
    for _ in 0..3 {
        let out = Command::new(&tools.ffmpeg)
            .args(["-v", "error", "-y"])
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
            .map_err(|source| RenderError::ToolNotFound {
                tool: "ffmpeg",
                path: tools.ffmpeg.display().to_string(),
                source,
            })?;
        if out.status.success() {
            return Ok(());
        }
        last = String::from_utf8_lossy(&out.stderr)
            .chars()
            .rev()
            .take(1500)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
    }
    Err(RenderError::ToolFailed {
        tool: "ffmpeg",
        status: "3 attempts".into(),
        stderr: last,
    })
}

fn ffmpeg_stderr(tools: &Tools, args: &[String]) -> Result<String> {
    let out = Command::new(&tools.ffmpeg)
        .arg("-hide_banner")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffmpeg",
            path: tools.ffmpeg.display().to_string(),
            source,
        })?;
    Ok(String::from_utf8_lossy(&out.stderr).into_owned())
}

fn s(x: impl ToString) -> String {
    x.to_string()
}

/// Width, height, duration and whether the file is a still image.
fn probe(tools: &Tools, path: &Path) -> Result<(u32, u32, f64, bool)> {
    let out = Command::new(&tools.ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffprobe",
            path: tools.ffprobe.display().to_string(),
            source,
        })?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| narr_err(format!("ffprobe {}: {e}", path.display())))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|st| st["codec_type"] == "video");
    let (w, h) = video.map_or((0, 0), |st| {
        (
            st["width"].as_u64().unwrap_or(0) as u32,
            st["height"].as_u64().unwrap_or(0) as u32,
        )
    });
    let dur = v["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let still = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp");
    Ok((w, h, dur, still))
}

/// Camera changes in a video (FFmpeg scene score over 0.30 at 320 px).
pub fn scene_cuts(tools: &Tools, path: &Path) -> Result<Vec<f64>> {
    let err = ffmpeg_stderr(
        tools,
        &[
            s("-i"),
            path.display().to_string(),
            s("-vf"),
            s("scale=320:-2,select='gt(scene,0.30)',showinfo"),
            s("-an"),
            s("-f"),
            s("null"),
            s("-"),
        ],
    )?;
    let mut cuts: Vec<f64> = err
        .split("pts_time:")
        .skip(1)
        .filter_map(|t| t.split_whitespace().next().and_then(|x| x.parse().ok()))
        .collect();
    cuts.sort_by(f64::total_cmp);
    Ok(cuts)
}

/// Picture area without letterbox bars around `t` (`cropdetect`).
pub fn active_area(tools: &Tools, path: &Path, t: f64) -> Result<ActiveArea> {
    let err = ffmpeg_stderr(
        tools,
        &[
            s("-ss"),
            format!("{:.3}", (t - 0.3).max(0.0)),
            s("-i"),
            path.display().to_string(),
            s("-t"),
            s("0.6"),
            s("-vf"),
            s("cropdetect=limit=24:round=2:reset=0"),
            s("-an"),
            s("-f"),
            s("null"),
            s("-"),
        ],
    )?;
    let Some(last) = err.rsplit("crop=").next().filter(|_| err.contains("crop=")) else {
        return Ok(None);
    };
    let n: Vec<u32> = last
        .split_whitespace()
        .next()
        .unwrap_or("")
        .split(':')
        .filter_map(|x| x.parse().ok())
        .collect();
    Ok(match n[..] {
        [w, h, x, y] if w > 16 && h > 16 => Some([x, y, w, h]),
        _ => None,
    })
}

/// Recorded effects in `dir`, sorted by name, by family.
pub fn sfx_library(dir: &Path) -> Result<BTreeMap<&'static str, Vec<PathBuf>>> {
    let mut lib: BTreeMap<&'static str, Vec<PathBuf>> = BTreeMap::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(io_err(dir))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "wav" | "mp3" | "ogg" | "flac" | "m4a"
                )
            })
        })
        .collect();
    files.sort();
    for p in files {
        let name = p
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let numbered = |c: char| {
            name.starts_with(c) && name[1..].chars().all(|d| d.is_ascii_digit()) && name.len() > 1
        };
        let fam = if ["boom", "hit", "impact"]
            .iter()
            .any(|k| name.starts_with(k))
        {
            "hit"
        } else if name.starts_with("swoosh") || numbered('k') {
            "swoosh"
        } else if ["whoosh", "swing"].iter().any(|k| name.starts_with(k)) || numbered('w') {
            "whoosh"
        } else {
            continue;
        };
        lib.entry(fam).or_default().push(p);
    }
    Ok(lib)
}

type Stereo = Vec<[f64; 2]>;

fn decode(tools: &Tools, path: &Path, ss: f64, dur: Option<f64>) -> Result<Stereo> {
    let mut args = vec![
        s("-v"),
        s("error"),
        s("-ss"),
        format!("{ss:.3}"),
        s("-i"),
        path.display().to_string(),
    ];
    if let Some(d) = dur {
        args.extend([s("-t"), format!("{d:.3}")]);
    }
    args.extend([
        s("-vn"),
        s("-ac"),
        s("2"),
        s("-ar"),
        SR.to_string(),
        s("-f"),
        s("f32le"),
        s("-"),
    ]);
    let out = Command::new(&tools.ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffmpeg",
            path: tools.ffmpeg.display().to_string(),
            source,
        })?;
    Ok(out
        .stdout
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| {
            let l = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let r = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            [f64::from(l), f64::from(r)]
        })
        .collect())
}

fn write_f32(path: &Path, x: &[[f64; 2]]) -> Result<()> {
    let mut b = Vec::with_capacity(x.len() * 8);
    for [l, r] in x {
        b.extend_from_slice(&(*l as f32).to_le_bytes());
        b.extend_from_slice(&(*r as f32).to_le_bytes());
    }
    std::fs::write(path, b).map_err(io_err(path))
}

fn raw_in(path: &Path) -> Vec<String> {
    vec![
        s("-f"),
        s("f32le"),
        s("-ar"),
        SR.to_string(),
        s("-ac"),
        s("2"),
        s("-i"),
        path.display().to_string(),
    ]
}

/// Centred moving average with a window of `sec` seconds.
fn movavg(x: &[f64], sec: f64) -> Vec<f64> {
    let n = ((sec * SR as f64) as usize).max(1);
    let mut c = Vec::with_capacity(x.len() + 1);
    c.push(0.0);
    for v in x {
        let l = c.last().copied().unwrap_or(0.0);
        c.push(l + v);
    }
    (0..x.len())
        .map(|i| {
            let a = i.saturating_sub(n / 2);
            let b = (i + n / 2 + 1).min(x.len());
            (c[b] - c[a]) / (b - a).max(1) as f64
        })
        .collect()
}

fn env(x: &[[f64; 2]], sec: f64) -> Vec<f64> {
    let p: Vec<f64> = x.iter().map(|[l, r]| (l * l + r * r) / 2.0).collect();
    movavg(&p, sec).into_iter().map(f64::sqrt).collect()
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-9).log10()
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Whether a voiceover needs no noise removal: its quietest moments sit at
/// least 30 dB under its loud speech. Only the quietest 1% counts, because a
/// tightly trimmed take has hardly any pauses left to hear the room in, and
/// digital silence is skipped, because padding says nothing about the room.
fn is_clean(vo: &Stereo) -> bool {
    let mut lv: Vec<f64> = vo
        .chunks(SR / 50)
        .map(|c| (c.iter().map(|x| x[0] * x[0]).sum::<f64>() / c.len() as f64).sqrt())
        .filter(|l| *l > 1e-5)
        .collect();
    if lv.is_empty() {
        return false;
    }
    lv.sort_by(f64::total_cmp);
    let at = |q: f64| db(lv[((lv.len() - 1) as f64 * q) as usize].max(1e-6));
    at(0.95) - at(0.01) >= 30.0
}

/// How far the bed sits under the voice (dB), over the loudest 40% of
/// speech, 0.4 s windows.
fn bed_gap(vo: &[[f64; 2]], bed: &[[f64; 2]], speaking: &[bool]) -> f64 {
    let ve = env(vo, 0.40);
    let be = env(bed, 0.40);
    let mut pairs: Vec<(f64, f64)> = ve
        .iter()
        .zip(&be)
        .zip(speaking)
        .filter(|p| *p.1)
        .map(|((v, b), _)| (*v, *b))
        .collect();
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    pairs.truncate((pairs.len() * 2 / 5).max(1));
    median(pairs.iter().map(|(v, b)| db(*v) - db(*b)).collect())
}

fn place(buf: &mut [[f64; 2]], clip: &[[f64; 2]], at_s: f64, gain_db: f64) {
    let g = 10f64.powf(gain_db / 20.0);
    let a = (at_s * SR as f64).round() as i64;
    for (k, smp) in clip.iter().enumerate() {
        let i = a + k as i64;
        if i < 0 {
            continue;
        }
        let Some(o) = buf.get_mut(i as usize) else {
            break;
        };
        o[0] += smp[0] * g;
        o[1] += smp[1] * g;
    }
}

/// Shortens pauses longer than `max_s` (keeping `max_s` of each) and cuts
/// leading silence. Returns the new audio and a time map
/// `(original_s, new_s)` sampled every 10 ms.
fn tighten(x: &[[f64; 2]], max_s: f64) -> (Stereo, Vec<(f64, f64)>) {
    let e = env(x, 0.02);
    let quiet: Vec<bool> = e.iter().map(|v| *v < 10f64.powf(-38.0 / 20.0)).collect();
    let maxg = (max_s * SR as f64) as usize;
    let lead = (0.02 * SR as f64) as usize;
    let mut keep = vec![true; x.len()];
    let mut i = 0;
    while i < x.len() {
        if quiet[i] {
            let mut j = i;
            while j < x.len() && quiet[j] {
                j += 1;
            }
            if i == 0 {
                keep[..j.saturating_sub(lead)]
                    .iter_mut()
                    .for_each(|k| *k = false);
            } else if j - i > maxg && j < x.len() {
                keep[i + maxg / 2..j - maxg / 2]
                    .iter_mut()
                    .for_each(|k| *k = false);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    let mut y: Stereo = Vec::with_capacity(x.len());
    let mut joins = Vec::new();
    for (k, smp) in x.iter().enumerate() {
        if keep[k] {
            if k > 0 && !keep[k - 1] && !y.is_empty() {
                joins.push(y.len());
            }
            y.push(*smp);
        }
    }
    // 5 ms dips around each join so the splice does not click.
    let f = (0.005 * SR as f64) as usize;
    for p in joins {
        let (a, b) = (p.saturating_sub(f), (p + f).min(y.len()));
        for (k, smp) in y[a..b].iter_mut().enumerate() {
            let t = -1.0 + 2.0 * k as f64 / (b - a).max(1) as f64;
            let g = t.abs().sqrt();
            smp[0] *= g;
            smp[1] *= g;
        }
    }
    let step = SR / 100;
    let mut map = Vec::new();
    let mut kept = 0usize;
    for (k, &kp) in keep.iter().enumerate() {
        if k % step == 0 {
            map.push((k as f64 / SR as f64, kept as f64 / SR as f64));
        }
        if kp {
            kept += 1;
        }
    }
    map.push((x.len() as f64 / SR as f64, kept as f64 / SR as f64));
    (y, map)
}

fn remap(map: &[(f64, f64)], t: f64) -> f64 {
    let i = map.partition_point(|p| p.0 <= t);
    match (i.checked_sub(1).and_then(|k| map.get(k)), map.get(i)) {
        (Some(a), Some(b)) if b.0 > a.0 => a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0),
        (Some(a), _) => a.1,
        (None, Some(b)) => b.1,
        _ => t,
    }
}

fn zoom_expr(z: (f64, f64), ease: u8, n: u32) -> String {
    let p = format!("(on/{n})");
    let curve = match ease {
        1 => format!("(1-pow(1-{p},3))"),
        2 => format!("(0.5-0.5*cos(PI*{p}))"),
        _ => p,
    };
    format!("{:.4}+({:.4})*{curve}", z.0, z.1 - z.0)
}

const ENC: [&str; 12] = [
    "-an", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "fast", "-crf", "15", "-r", "30",
    "-g",
];
const GRADE: &str = "eq=saturation=1.08:contrast=1.04";
const BGF: &str = "scale=-2:1920,crop=1080:1920,gblur=sigma=38,eq=brightness=-0.16:saturation=1.25";

fn enc_args(frames: u32) -> Vec<String> {
    let mut v: Vec<String> = ENC.iter().map(s).collect();
    v.push(s("30"));
    v.extend([s("-frames:v"), frames.to_string()]);
    v
}

/// Renders a narrated short. `words` are the voiceover's words in the
/// original recording; paths in the plan are relative to `base`.
pub fn render(
    tools: &Tools,
    plan: &NarratePlan,
    words: &[NarrWord],
    base: &Path,
    out: &Path,
    opts: &NarrateOptions,
) -> Result<NarrateReport> {
    let abs = |p: &str| -> PathBuf {
        let p = PathBuf::from(p);
        if p.is_absolute() { p } else { base.join(p) }
    };
    let out_abs = if out.is_absolute() {
        out.to_path_buf()
    } else {
        std::env::current_dir().map_err(io_err(out))?.join(out)
    };
    let work = out_abs.with_extension("work");
    std::fs::create_dir_all(work.join("seg")).map_err(io_err(&work))?;

    let pre = narrate::validate(plan, words);
    if !pre.is_empty() {
        return Err(narr_err(
            pre.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        ));
    }

    // Voiceover: shorten pauses, remap the words.
    let vo_path = abs(&plan.voiceover);
    let vo_raw = decode(tools, &vo_path, 0.0, None)?;
    if vo_raw.is_empty() {
        return Err(narr_err(format!(
            "could not read audio from {}",
            vo_path.display()
        )));
    }
    let max_pause = f64::from(plan.max_pause_ms.unwrap_or(120)) / 1000.0;
    let (vo_t, map) = if max_pause > 0.0 {
        tighten(&vo_raw, max_pause)
    } else {
        (vo_raw.clone(), vec![(0.0, 0.0), (1e9, 1e9)])
    };
    let removed = (vo_raw.len() - vo_t.len()) as f64 / SR as f64;
    let words: Vec<NarrWord> = words
        .iter()
        .map(|w| NarrWord {
            word: w.word.clone(),
            start_ms: (remap(&map, w.start_ms as f64 / 1000.0) * 1000.0).round() as u64,
            end_ms: (remap(&map, w.end_ms as f64 / 1000.0) * 1000.0).round() as u64,
        })
        .collect();
    let vo_s = vo_t.len() as f64 / SR as f64;
    write_f32(&work.join("vo_t.f32"), &vo_t)?;

    // Footage facts.
    let mut facts = BTreeMap::new();
    for (k, p) in &plan.sources {
        let p = abs(p);
        if !p.is_file() {
            return Err(narr_err(format!("source `{k}` not found: {}", p.display())));
        }
        let (w, h, d, still) = probe(tools, &p)?;
        let cuts = if still || w == 0 {
            Vec::new()
        } else {
            scene_cuts(tools, &p)?
        };
        facts.insert(
            k.clone(),
            SourceFacts {
                width: w,
                height: h,
                duration_s: d,
                scene_cuts: cuts,
                still,
            },
        );
    }
    let mut active = Vec::new();
    for sh in &plan.shots {
        let still = facts.get(&sh.source).is_some_and(|f| f.still);
        active.push(if still {
            None
        } else {
            active_area(tools, &abs(&plan.sources[&sh.source]), sh.at_s)?
        });
    }
    let lib = match &plan.sfx_dir {
        Some(d) => sfx_library(&abs(d))?,
        None => BTreeMap::new(),
    };
    let count = |k| lib.get(k).map_or(0, Vec::len);
    let counts = SfxCounts {
        hits: count("hit"),
        swooshes: count("swoosh"),
        whooshes: count("whoosh"),
    };
    let n = narrate::resolve(plan, &words, vo_s, &facts, &active, counts)
        .map_err(|e| narr_err(e.to_string()))?;
    std::fs::write(work.join("caps.ass"), &n.captions_ass).map_err(io_err(&work))?;
    let manifest = serde_json::to_string_pretty(&n).map_err(|e| narr_err(e.to_string()))?;
    std::fs::write(work.join("edit.json"), manifest).map_err(io_err(&work))?;
    let words_json = serde_json::to_string(&words).map_err(|e| narr_err(e.to_string()))?;
    std::fs::write(work.join("words.json"), words_json).map_err(io_err(&work))?;

    if !opts.audio_only {
        render_picture(tools, plan, &n, &work, &abs)?;
    }
    let (lufs, under) = render_audio(tools, plan, &n, &work, &abs, &lib)?;
    compose(tools, plan, &n, &work, &out_abs, opts.audio_only)?;

    Ok(NarrateReport {
        output: out_abs.display().to_string(),
        duration_s: n.end_s,
        loudness_lufs: lufs,
        bed_under_voice_db: under,
        pauses_removed_s: (removed * 100.0).round() / 100.0,
        shots: n.shots.len(),
        sfx: n.sfx.len(),
        findings: narrate::check_edit(&n),
        notes: n.notes.clone(),
        work_dir: work.display().to_string(),
    })
}

fn render_picture(
    tools: &Tools,
    plan: &NarratePlan,
    n: &Narration,
    work: &Path,
    abs: &dyn Fn(&str) -> PathBuf,
) -> Result<()> {
    let mut list = String::new();
    for (i, sh) in n.shots.iter().enumerate() {
        let name = format!("seg/s{i:02}.mp4");
        let z = zoom_expr(sh.zoom, sh.ease, sh.frames);
        let mut args: Vec<String> = Vec::new();
        let fc = match &sh.source {
            None => {
                args.extend([s("-i"), s("seg/s00.mp4")]);
                format!(
                    "[0:v]trim=end_frame=1,setpts=PTS-STARTPTS,fps=30,tpad=stop_mode=clone:stop={},\
zoompan=z='{z}':x='iw/2-iw/zoom/2':y='ih/2-ih/zoom/2':d=1:s={OUT_W}x{OUT_H}:fps=30,setsar=1",
                    sh.frames + 2
                )
            }
            Some(k) => {
                let path = abs(&plan.sources[k]);
                let dur = f64::from(sh.frames) / f64::from(n.fps);
                let still = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp" | "bmp"
                    )
                });
                if still {
                    args.extend([
                        s("-loop"),
                        s("1"),
                        s("-framerate"),
                        s("30"),
                        s("-i"),
                        path.display().to_string(),
                    ]);
                } else {
                    args.extend([
                        s("-ss"),
                        format!("{:.3}", sh.seek_s),
                        s("-t"),
                        format!("{:.3}", dur * sh.speed + 0.1),
                        s("-i"),
                        path.display().to_string(),
                    ]);
                }
                let [x, y, w, h] = sh.crop;
                let oy = BAND_Y + (OUT_W - sh.band_h) / 2;
                format!(
                    "[0:v]setpts=(PTS-STARTPTS)/{:.4},fps=30,crop={w}:{h}:{x}:{y},scale={OUT_W}:{bh}:flags=lanczos,\
zoompan=z='{z}':x='iw/2-iw/zoom/2':y='ih/2-ih/zoom/2':d=1:s={OUT_W}x{bh}:fps=30,setsar=1,{GRADE},unsharp=5:5:0.3,\
split[a][b];[b]{BGF}[bg];[bg][a]overlay=0:{oy},tpad=stop_mode=clone:stop=60",
                    sh.speed,
                    bh = sh.band_h
                )
            }
        };
        args.extend([s("-filter_complex"), fc]);
        args.extend(enc_args(sh.frames));
        args.push(name.clone());
        run_ffmpeg(tools, work, &args)?;
        list.push_str(&format!("file '{name}'\n"));
    }
    std::fs::write(work.join("list.txt"), list).map_err(io_err(work))?;
    run_ffmpeg(
        tools,
        work,
        &[
            s("-f"),
            s("concat"),
            s("-safe"),
            s("0"),
            s("-i"),
            s("list.txt"),
            s("-c"),
            s("copy"),
            s("pic.mp4"),
        ],
    )
}

fn render_audio(
    tools: &Tools,
    plan: &NarratePlan,
    n: &Narration,
    work: &Path,
    abs: &dyn Fn(&str) -> PathBuf,
    lib: &BTreeMap<&'static str, Vec<PathBuf>>,
) -> Result<(Option<f64>, Option<f64>)> {
    let total = (n.end_s * SR as f64).round() as usize;
    // Voice chain: detent's VoiceStudio (RNNoise + echo expander) when this
    // FFmpeg has arnndn, else VoiceClean's FFT denoiser. arnndn fills a last
    // block shorter than 480 samples with full-scale garbage (a pop at the
    // end of the voice), so the input is padded to whole blocks first.
    // A recording that is already clean skips all of that: denoising, gating
    // and heavy compression only take detail away and make it sound robotic.
    let clean = is_clean(&decode(tools, &abs(&plan.voiceover), 0.0, None)?);
    let studio =
        !clean && FfmpegInfo::probe(tools.clone()).is_ok_and(|i| i.supports_voice_studio());
    let chain = if clean {
        ""
    } else if studio {
        let (name, bytes) = crate::graph::VOICE_MODEL;
        std::fs::write(work.join(name), bytes).map_err(io_err(work))?;
        "highpass=f=80,aformat=sample_fmts=fltp,asetnsamples=n=480:p=1,arnndn=m=voice.rnnn:mix=0.9,agate=threshold=0.02:ratio=2:range=0.25:attack=5:release=250:knee=4,"
    } else {
        "highpass=f=80,afftdn=nr=20:nf=-45,"
    };
    let fx = if clean {
        s(
            "highpass=f=70,acompressor=threshold=0.18:ratio=2:attack=12:release=160:knee=6,alimiter=limit=0.95:attack=3:release=60:level=disabled",
        )
    } else {
        format!(
            "{chain}deesser=i=0.4:f=0.5,equalizer=f=3000:t=q:w=1.2:g=2,acompressor=threshold=0.1:ratio=3:attack=5:release=150:makeup=1.5,alimiter=limit=0.9:attack=3:release=40:level=disabled"
        )
    };
    let mut a = raw_in(&work.join("vo_t.f32"));
    a.extend([s("-af"), fx, s("-ar"), SR.to_string(), s("vo_proc.wav")]);
    run_ffmpeg(tools, work, &a)?;
    let mut vo = vec![[0.0; 2]; total];
    place(
        &mut vo,
        &decode(tools, &work.join("vo_proc.wav"), 0.0, None)?,
        0.0,
        0.0,
    );

    // Ride the voice level (a gentle leveller, ±6/9 dB, half that on a clean
    // recording), then set it to VL.
    let (down, up) = if clean { (-3.0, 4.5) } else { (-6.0, 9.0) };
    let venv = env(&vo, 0.20);
    let vmax = venv.iter().copied().fold(0.0, f64::max);
    let speaking: Vec<bool> = venv
        .iter()
        .map(|v| *v > vmax * 10f64.powf(-38.0 / 20.0))
        .collect();
    let target = median(
        venv.iter()
            .zip(&speaking)
            .filter(|p| *p.1)
            .map(|p| *p.0)
            .collect(),
    );
    let g: Vec<f64> = venv
        .iter()
        .zip(&speaking)
        .map(|(v, sp)| {
            if *sp {
                (db(target) - db(*v)).clamp(down, up)
            } else {
                0.0
            }
        })
        .collect();
    let g = movavg(&movavg(&g, 0.12), 0.12);
    for (smp, gd) in vo.iter_mut().zip(&g) {
        let k = 10f64.powf(gd / 20.0);
        smp[0] *= k;
        smp[1] *= k;
    }
    let venv = env(&vo, 0.20);
    let level = median(
        venv.iter()
            .zip(&speaking)
            .filter(|p| *p.1)
            .map(|p| *p.0)
            .collect(),
    );
    let k = 10f64.powf((VL - db(level)) / 20.0);
    vo.iter_mut().for_each(|x| {
        x[0] *= k;
        x[1] *= k;
    });

    // Music bed.
    let mut bed = vec![[0.0; 2]; total];
    let mut under = None;
    if let Some(b) = &plan.bed {
        let src = decode(
            tools,
            &abs(&plan.sources[&b.source]),
            b.start_s,
            Some(n.end_s + 0.3),
        )?;
        place(&mut bed, &src, 0.0, 0.0);
        if b.remove_center {
            for x in &mut bed {
                let side = (x[0] - x[1]) / 2.0;
                *x = [side, side];
            }
        }
        let benv = env(&bed, 0.40);
        let bmed = db(median(benv.clone()));
        let bg: Vec<f64> = benv
            .iter()
            .map(|v| (bmed - db(*v)).clamp(-10.0, 4.0))
            .collect();
        let bg = movavg(&bg, 0.30);
        for (x, gd) in bed.iter_mut().zip(&bg) {
            let k = 10f64.powf(gd / 20.0);
            x[0] *= k;
            x[1] *= k;
        }
        let gap = f64::from(b.under_voice_db.unwrap_or(14.0));
        let lvl = db(median(env(&bed, 0.40)));
        let k = 10f64.powf((VL - gap - lvl) / 20.0);
        let talk = movavg(
            &speaking
                .iter()
                .map(|s| f64::from(u8::from(*s)))
                .collect::<Vec<_>>(),
            0.35,
        );
        for (x, t) in bed.iter_mut().zip(&talk) {
            let d = k * 10f64.powf(-3.0 * (t * 1.6).clamp(0.0, 1.0) / 20.0);
            x[0] *= d;
            x[1] *= d;
        }
        let f = (0.04 * SR as f64) as usize;
        let len = bed.len();
        for i in 0..f.min(len) {
            let r = i as f64 / f as f64;
            bed[i][0] *= r;
            bed[i][1] *= r;
            bed[len - 1 - i][0] *= r;
            bed[len - 1 - i][1] *= r;
        }
        // Measure the gap the listener hears (loudest 40% of speech, after
        // ducking) and correct the bed onto the target.
        let m = bed_gap(&vo, &bed, &speaking);
        let fix = 10f64.powf((m - gap) / 20.0);
        bed.iter_mut().for_each(|x| {
            x[0] *= fix;
            x[1] *= fix;
        });
        under = Some((bed_gap(&vo, &bed, &speaking) * 10.0).round() / 10.0);
    }

    // Recorded effects, each normalised to its own peak and placed so the
    // peak lands on the cut.
    let mut fxb = vec![[0.0; 2]; total];
    let mut cache: BTreeMap<PathBuf, (Stereo, f64)> = BTreeMap::new();
    for cue in &n.sfx {
        let fam = match cue.family {
            SfxFamily::Hit => "hit",
            SfxFamily::Swoosh => "swoosh",
            SfxFamily::Whoosh => "whoosh",
        };
        let Some(p) = lib.get(fam).and_then(|v| v.get(cue.variant)) else {
            continue;
        };
        if !cache.contains_key(p) {
            let mut c = decode(tools, p, 0.0, None)?;
            let e = env(&c, 0.10);
            let (pk_i, pk) = e
                .iter()
                .enumerate()
                .fold((0, 0.0), |a, (i, v)| if *v > a.1 { (i, *v) } else { a });
            if pk > 0.0 {
                c.iter_mut().for_each(|x| {
                    x[0] /= pk;
                    x[1] /= pk;
                });
            }
            cache.insert(p.clone(), (c, pk_i as f64 / SR as f64));
        }
        if let Some((c, peak)) = cache.get(p) {
            place(&mut fxb, c, cue.at_s - peak, VL + f64::from(cue.gain_db));
        }
    }

    let mix: Stereo = (0..total)
        .map(|i| {
            [
                vo[i][0] + bed[i][0] + fxb[i][0],
                vo[i][1] + bed[i][1] + fxb[i][1],
            ]
        })
        .collect();
    write_f32(&work.join("mix.f32"), &mix)?;
    let mut m = raw_in(&work.join("mix.f32"));
    m.extend([
        s("-af"),
        s("loudnorm=I=-14:TP=-1.5:LRA=11:print_format=json"),
        s("-f"),
        s("null"),
        s("-"),
    ]);
    let meas = ffmpeg_stderr(tools, &m)?;
    let j: serde_json::Value = meas
        .rfind('{')
        .zip(meas.rfind('}'))
        .and_then(|(a, b)| serde_json::from_str(&meas[a..=b]).ok())
        .ok_or_else(|| narr_err("loudnorm did not report a measurement"))?;
    let get = |k: &str| j[k].as_str().unwrap_or("0").to_owned();
    let ln = format!(
        "loudnorm=I=-14:TP=-1.5:LRA=11:linear=true:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:print_format=json",
        get("input_i"),
        get("input_tp"),
        get("input_lra"),
        get("input_thresh"),
        get("target_offset")
    );
    let mut fin = raw_in(&work.join("mix.f32"));
    fin.extend([
        s("-af"),
        format!("{ln},alimiter=limit=0.84:level=disabled,aresample=48000"),
        s("-ar"),
        s("48000"),
        s("mix.wav"),
    ]);
    let mut args = vec![s("-hide_banner")];
    args.extend(fin);
    let out = Command::new(&tools.ffmpeg)
        .args(["-y"])
        .args(&args)
        .current_dir(work)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| RenderError::ToolNotFound {
            tool: "ffmpeg",
            path: tools.ffmpeg.display().to_string(),
            source,
        })?;
    if !out.status.success() {
        return Err(RenderError::ToolFailed {
            tool: "ffmpeg",
            status: out.status.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let lufs = err
        .rfind('{')
        .zip(err.rfind('}'))
        .and_then(|(a, b)| serde_json::from_str::<serde_json::Value>(&err[a..=b]).ok())
        .and_then(|v| v["output_i"].as_str().and_then(|x| x.parse().ok()));
    Ok((lufs, under))
}

fn compose(
    tools: &Tools,
    plan: &NarratePlan,
    n: &Narration,
    work: &Path,
    out: &Path,
    audio_only: bool,
) -> Result<()> {
    let end = format!("{:.3}", n.end_s);
    if audio_only {
        let tmp = work.join("remux.mp4");
        run_ffmpeg(
            tools,
            work,
            &[
                s("-i"),
                out.display().to_string(),
                s("-i"),
                s("mix.wav"),
                s("-map"),
                s("0:v"),
                s("-map"),
                s("1:a"),
                s("-c:v"),
                s("copy"),
                s("-c:a"),
                s("aac"),
                s("-b:a"),
                s("192k"),
                s("-t"),
                end,
                s("-movflags"),
                s("+faststart"),
                tmp.display().to_string(),
            ],
        )?;
        return std::fs::rename(&tmp, out).map_err(io_err(out));
    }
    let term = |axis: &str, amp: fn(&narrate::Shake) -> f64, w: f64| -> String {
        if n.shakes.is_empty() {
            return "0".into();
        }
        n.shakes
            .iter()
            .map(|k| {
                let (a, d) = (k.at_s, k.dur_s);
                format!(
                    r"if(between(t\,{a:.3}\,{:.3})\,{:.1}*{axis}({w}*t)*({:.3}-t)/{d:.3}\,0)",
                    a + d,
                    amp(k),
                    a + d
                )
            })
            .collect::<Vec<_>>()
            .join("+")
    };
    let sx = term("sin", |k| k.amp_x, 95.0);
    let sy = term("cos", |k| k.amp_y, 80.0);
    let mut chain = format!(
        "[0:v]tpad=stop_mode=clone:stop_duration=0.3,crop=1048:1864:x='16+{sx}':y='28+{sy}',scale={OUT_W}:{OUT_H},setsar=1"
    );
    let mut pre = String::new();
    if plan.progress_bar {
        pre = format!("color=c=0xFFE600:s={OUT_W}x12:r=30:d={end}[bar];");
        chain.push_str(&format!(
            "[v2];[v2][bar]overlay=x='-W+W*t/{end}':y=H-12:shortest=1"
        ));
    }
    if !n.flashes.is_empty() {
        let en = n
            .flashes
            .iter()
            .map(|t| format!("between(t,{t:.3},{:.3})", t + 0.12))
            .collect::<Vec<_>>()
            .join("+");
        chain.push_str(&format!(",drawbox=c=0xFF1020@0.55:t=fill:enable='{en}'"));
    }
    chain.push_str(",subtitles=caps.ass");
    if cfg!(windows) {
        chain.push_str(r":fontsdir='C\:/Windows/Fonts'");
    }
    chain.push_str("[v]");
    run_ffmpeg(
        tools,
        work,
        &[
            s("-i"),
            s("pic.mp4"),
            s("-i"),
            s("mix.wav"),
            s("-filter_complex"),
            format!("{pre}{chain}"),
            s("-map"),
            s("[v]"),
            s("-map"),
            s("1:a"),
            s("-t"),
            end,
            s("-c:v"),
            s("libx264"),
            s("-preset"),
            s("medium"),
            s("-b:v"),
            s("7000k"),
            s("-maxrate"),
            s("9000k"),
            s("-bufsize"),
            s("14000k"),
            s("-pix_fmt"),
            s("yuv420p"),
            s("-r"),
            s("30"),
            s("-c:a"),
            s("aac"),
            s("-b:a"),
            s("192k"),
            s("-movflags"),
            s("+faststart"),
            out.display().to_string(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tighten_shortens_long_pauses_only() {
        let tone = |n: usize| {
            (0..n)
                .map(|i| {
                    let v = (i as f64 * 0.05).sin() * 0.3;
                    [v, v]
                })
                .collect::<Stereo>()
        };
        let mut x = vec![[0.0; 2]; SR / 2]; // 0.5 s lead silence
        x.extend(tone(SR));
        x.extend(vec![[0.0; 2]; SR / 2]); // 0.5 s pause
        x.extend(tone(SR));
        x.extend(vec![[0.0; 2]; SR / 20]); // 50 ms gap kept
        x.extend(tone(SR / 2));
        let (y, map) = tighten(&x, 0.12);
        let removed = (x.len() - y.len()) as f64 / SR as f64;
        assert!((removed - (0.48 + 0.38)).abs() < 0.05, "{removed}");
        assert!(remap(&map, 0.6) < 0.2);
        assert!((remap(&map, 2.6) - (2.6 - removed)).abs() < 0.06);
    }

    #[test]
    fn moving_average_is_centred_and_keeps_its_level_at_the_edges() {
        // 10 ms window = 480 samples; a constant stays exact to the ends.
        assert!(
            movavg(&[0.3; 2_000], 0.01)
                .iter()
                .all(|v| (v - 0.3).abs() < 1e-12)
        );
        // A step is half-way exactly at the step: the window is centred.
        let mut step = vec![0.0; 1_000];
        step.extend(vec![1.0; 1_000]);
        let m = movavg(&step, 0.01);
        assert!((m[1_000] - 241.0 / 481.0).abs() < 1e-12, "{}", m[1_000]);
        assert_eq!(m[700], 0.0);
        assert_eq!(m[1_300], 1.0);
        // A window shorter than one sample is the signal itself.
        assert_eq!(movavg(&[1.0, 2.0, 3.0], 0.0), vec![1.0, 2.0, 3.0]);
        assert!(movavg(&[], 0.4).is_empty());
    }

    #[test]
    fn median_of_nothing_is_zero() {
        assert_eq!(median(Vec::new()), 0.0);
        assert_eq!(median(vec![5.0, -1.0, 3.0]), 3.0);
        assert_eq!(median(vec![4.0, 1.0, 3.0, 2.0]), 3.0);
    }

    #[test]
    fn place_mixes_with_gain_and_clips_to_the_buffer() {
        let mut buf = vec![[1.0, 1.0]; SR];
        let clip = vec![[0.25, -0.5]; SR / 10];
        // +6.0206 dB doubles; the clip starts 0.5 s in.
        place(&mut buf, &clip, 0.5, 20.0 * 2f64.log10());
        assert_eq!(buf[SR / 2 - 1], [1.0, 1.0]);
        assert!((buf[SR / 2][0] - 1.5).abs() < 1e-12 && (buf[SR / 2][1]).abs() < 1e-12);
        assert_eq!(buf[SR / 2 + SR / 10], [1.0, 1.0]);
        // Starting before 0 drops the head; running past the end drops the tail.
        let mut buf = vec![[0.0; 2]; 100];
        let ramp: Stereo = (0..200).map(|i| [f64::from(i), 0.0]).collect();
        place(&mut buf, &ramp, -50.0 / SR as f64, 0.0);
        assert_eq!(buf[0][0], 50.0);
        assert_eq!(buf[99][0], 149.0);
    }

    #[test]
    fn bed_gap_measures_only_while_speaking() {
        let n = SR * 2;
        let vo = vec![[0.5; 2]; n];
        // The bed is 20 dB under the voice while speaking (first second)
        // and as loud as the voice in the pause, which must not count.
        let mut bed = vec![[0.05; 2]; n / 2];
        bed.extend(vec![[0.5; 2]; n / 2]);
        let mut speaking = vec![true; n / 2];
        speaking.extend(vec![false; n / 2]);
        let g = bed_gap(&vo, &bed, &speaking);
        assert!((g - 20.0).abs() < 0.01, "{g}");
        // No speech at all: nothing to measure.
        assert_eq!(bed_gap(&vo, &bed, &vec![false; n]), 0.0);
    }

    #[test]
    fn remap_interpolates_and_holds_past_the_ends() {
        let map = [(0.0, 0.0), (1.0, 0.5), (2.0, 1.5)];
        assert_eq!(remap(&map, 0.5), 0.25);
        assert_eq!(remap(&map, 1.5), 1.0);
        assert_eq!(remap(&map, 1.0), 0.5);
        assert_eq!(remap(&map, -1.0), 0.0);
        assert_eq!(remap(&map, 9.0), 1.5);
        assert_eq!(remap(&[], 3.0), 3.0);
    }

    #[test]
    fn zoom_expression_eases() {
        assert_eq!(zoom_expr((1.0, 1.07), 0, 30), "1.0000+(0.0700)*(on/30)");
        assert!(zoom_expr((1.1, 1.0), 1, 30).contains("pow(1-(on/30),3)"));
    }

    #[test]
    fn sfx_files_sort_into_families() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "boom.wav",
            "k0.wav",
            "k1.wav",
            "w0.wav",
            "w12.wav",
            "whoosh_fast.wav",
            "music.wav",
            "kick.wav",
        ] {
            std::fs::write(d.path().join(f), b"").unwrap();
        }
        let lib = sfx_library(d.path()).unwrap();
        assert_eq!(lib["hit"].len(), 1);
        assert_eq!(lib["swoosh"].len(), 2);
        assert_eq!(lib["whoosh"].len(), 3);
    }

    #[test]
    fn only_a_noisy_voiceover_is_denoised() {
        let take = |noise: f64, pause: usize| -> Stereo {
            (0..SR * 4)
                .map(|i| {
                    let talking = i % SR >= pause;
                    let hiss = if i % 2 == 0 { noise } else { -noise };
                    let v = f64::from(u8::from(talking)) * 0.3 * (i as f64 * 0.03).sin() + hiss;
                    [v, v]
                })
                .collect()
        };
        assert!(is_clean(&take(0.0005, SR / 2)));
        assert!(!is_clean(&take(0.01, SR / 2)));
        // Trimmed tight: only 4% of the take is a pause.
        assert!(is_clean(&take(0.0005, SR / 25)));
        assert!(!is_clean(&take(0.01, SR / 25)));
        assert!(!is_clean(&Vec::new()));
    }
}
