//! `detent doctor`: checks everything detent needs on this machine and says
//! how to fix what is missing.

use std::process::{Command, Stdio};

use anyhow::{Result, bail};
use detent_mcp::models;
use detent_renderer::{FfmpegInfo, Tools, upscale};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    Warn,
    Fail,
}

struct Report {
    failed: usize,
    warned: usize,
}

impl Report {
    fn line(&mut self, s: Status, what: &str, detail: &str) {
        let mark = match s {
            Status::Ok => "ok  ",
            Status::Warn => {
                self.warned += 1;
                "warn"
            }
            Status::Fail => {
                self.failed += 1;
                "FAIL"
            }
        };
        println!("[{mark}] {what}: {detail}");
    }

    fn fix(&self, how: &str) {
        for l in how.lines() {
            println!("       {l}");
        }
    }
}

fn ffmpeg_install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "install it with: brew install ffmpeg"
    } else if cfg!(windows) {
        "install it with: winget install Gyan.FFmpeg   (then open a new terminal)"
    } else {
        "install it with your package manager, e.g. sudo apt install ffmpeg"
    }
}

fn ffmpeg_filters(tools: &Tools) -> Option<String> {
    let out = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-filters"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn has_filter(list: &str, name: &str) -> bool {
    list.lines()
        .any(|l| l.split_whitespace().nth(1) == Some(name))
}

/// Runs every check; fails when something required is missing.
pub fn run() -> Result<()> {
    let mut r = Report {
        failed: 0,
        warned: 0,
    };
    println!("detent {}\n", env!("CARGO_PKG_VERSION"));

    // FFmpeg: required for everything.
    let tools = Tools::default();
    match FfmpegInfo::probe(tools.clone()) {
        Ok(info) => {
            let v = info
                .major_version
                .map_or("git snapshot".to_owned(), |v| v.to_string());
            r.line(Status::Ok, "ffmpeg", &format!("version {v}"));
            if info.major_version.is_some_and(|v| v < 5) {
                r.line(
                    Status::Warn,
                    "ffmpeg version",
                    "older than 5: some filters may be missing",
                );
                r.fix(ffmpeg_install_hint());
            }
            let encoders: Vec<_> = info
                .working_encoders()
                .iter()
                .map(|e| e.ffmpeg_name())
                .collect();
            if encoders.is_empty() {
                r.line(Status::Fail, "H.264 encoder", "none works");
                r.fix(
                    "use an FFmpeg build with libx264 (the brew, winget and distro builds have it)",
                );
            } else {
                r.line(Status::Ok, "H.264 encoders", &encoders.join(", "));
            }
        }
        Err(e) => {
            r.line(
                Status::Fail,
                "ffmpeg",
                &format!("not found or not runnable ({e})"),
            );
            r.fix(ffmpeg_install_hint());
        }
    }
    let probe_ok = Command::new(&tools.ffprobe)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if probe_ok {
        r.line(Status::Ok, "ffprobe", "found");
    } else {
        r.line(Status::Fail, "ffprobe", "not found (it ships with FFmpeg)");
        r.fix(ffmpeg_install_hint());
    }
    if let Some(filters) = ffmpeg_filters(&tools) {
        if has_filter(&filters, "ass") {
            r.line(Status::Ok, "captions", "libass (ass filter) available");
        } else {
            r.line(
                Status::Fail,
                "captions",
                "this FFmpeg has no libass: captions, headlines and thumbnail text cannot be drawn",
            );
            r.fix(
                "use an FFmpeg built with --enable-libass (the brew, winget and distro builds are)",
            );
        }
    }

    // Speech recognition.
    let env_model = std::env::var_os("DETENT_WHISPER_MODEL");
    let backend = models::asr_backend_available(None);
    let backend_name = if cfg!(feature = "whisper") {
        "built in"
    } else {
        "whisper-cli"
    };
    match (&env_model, backend) {
        (Some(m), true) => {
            if models::looks_like_ggml(std::path::Path::new(m)) {
                r.line(
                    Status::Ok,
                    "speech",
                    &format!("{backend_name}, model {}", m.to_string_lossy()),
                );
            } else {
                r.line(
                    Status::Fail,
                    "speech",
                    &format!(
                        "DETENT_WHISPER_MODEL={} is not a whisper.cpp GGML model",
                        m.to_string_lossy()
                    ),
                );
                r.fix("point it at a ggml-*.bin file, or unset it to use the automatic download");
            }
        }
        (None, true) => {
            let store = models::ModelStore::from_env();
            let name = models::ModelSize::from_env().file_name(Some("en"));
            let cached = models::looks_like_ggml(&store.dir.join(name));
            if cached {
                r.line(
                    Status::Ok,
                    "speech",
                    &format!("{backend_name}, model {}", store.dir.join(name).display()),
                );
            } else if models::auto_download_enabled() {
                r.line(
                    Status::Ok,
                    "speech",
                    &format!(
                        "{backend_name}; the model {name} downloads to {} on the first index",
                        store.dir.display()
                    ),
                );
            } else {
                r.line(
                    Status::Warn,
                    "speech",
                    "DETENT_AUTO_MODEL=0 and no model set: indexing sees pauses, not words",
                );
                r.fix("set DETENT_WHISPER_MODEL, or pass --transcript words.json to detent index");
            }
            if models::find_on_path("curl").is_none() && !cached {
                r.line(
                    Status::Warn,
                    "curl",
                    "not found: the model cannot be downloaded",
                );
            }
        }
        (_, false) => {
            r.line(
                Status::Warn,
                "speech",
                "no whisper backend: indexing sees pauses, not words",
            );
            r.fix(
                "use a release build of detent (speech is built in), or build with \
                 --features whisper,\nor install whisper.cpp's whisper-cli, or pass --transcript words.json",
            );
        }
    }

    // Faces.
    match detent_mcp::make_detector() {
        Ok(_) => r.line(Status::Ok, "face detector", "built in"),
        Err(e) => r.line(Status::Warn, "face detector", &format!("unavailable ({e})")),
    }

    // Upscaling: optional.
    match upscale::find_video2x() {
        None => println!(
            "[    ] upscaling: optional, Video2X not installed (https://github.com/k4yt3x/video2x)"
        ),
        Some(p) => match upscale::video2x_version(&p) {
            Some(v) => r.line(Status::Ok, "upscaling", &format!("Video2X {v}")),
            None => {
                r.line(
                    Status::Warn,
                    "upscaling",
                    &format!("{} does not run", p.display()),
                );
                r.fix("reinstall Video2X, or point DETENT_VIDEO2X at it");
            }
        },
    }

    println!();
    if r.failed > 0 {
        bail!(
            "{} check(s) failed, {} warning(s): fix the FAIL lines above",
            r.failed,
            r.warned
        );
    }
    if r.warned > 0 {
        println!("ready, with {} warning(s)", r.warned);
    } else {
        println!("ready: everything detent needs is here");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_list_parsing() {
        let list = " T.. ass               V->V       Render ASS subtitles.\n \
                    ... assdraw?          V->V       x\n T.C drawtext          V->V       Draw text.";
        assert!(has_filter(list, "ass"));
        assert!(has_filter(list, "drawtext"));
        assert!(!has_filter(list, "subtitles"));
    }
}
