//! `review` on real files: a synthetic file with known defects is caught,
//! and nothing is reported on a clean one. Skipped when FFmpeg is not
//! installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use detent_indexer::ffmpeg::FfmpegTools;
use detent_renderer::Tools;
use detent_renderer::review::{IssueKind, review};

/// 6 s at 30 fps: black for the first second, then a test pattern. The tone
/// stops from 2.5 s to 4.5 s, and the audio runs 0.2 s past the picture when
/// `defects` is set; otherwise the picture and the tone are continuous.
fn fixture(dir: &Path, defects: bool) -> Option<PathBuf> {
    let tools = FfmpegTools::from_env();
    if !tools.available() {
        eprintln!("skipping: ffmpeg/ffprobe not found");
        return None;
    }
    let out = dir.join(if defects { "bad.mp4" } else { "good.mp4" });
    let (video, audio) = if defects {
        (
            "color=c=black:s=320x240:r=30:d=1[a];testsrc2=s=320x240:r=30:d=5[b];[a][b]concat=n=2:v=1:a=0",
            "aevalsrc='if(between(t,2.5,4.5),0,0.3*sin(2*PI*220*t))':s=48000:d=6.2",
        )
    } else {
        (
            "testsrc2=s=320x240:r=30:d=6",
            "aevalsrc='0.3*sin(2*PI*220*t)':s=48000:d=6",
        )
    };
    let ok = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", video])
        .args(["-f", "lavfi", "-i", audio])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .args(["-c:a", "aac"])
        .arg(&out)
        .status()
        .ok()?
        .success();
    ok.then_some(out)
}

#[test]
fn finds_black_silence_and_drift() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = fixture(dir.path(), true) else {
        return;
    };
    let r = review(&Tools::default(), &src, None).unwrap();
    assert!(!r.ok);
    let find = |k| r.issues.iter().find(|i| i.kind == k);
    let drift = find(IssueKind::AvDrift).unwrap_or_else(|| panic!("no drift: {r:?}"));
    assert!(drift.detail.contains("longer"), "{drift:?}");
    let black = find(IssueKind::BlackFrames).unwrap_or_else(|| panic!("no black: {r:?}"));
    assert_eq!(black.start_ms, Some(0));
    assert!(black.end_ms.unwrap().abs_diff(1_000) <= 40, "{black:?}");
    let quiet = find(IssueKind::Silence).unwrap_or_else(|| panic!("no silence: {r:?}"));
    assert!(quiet.start_ms.unwrap().abs_diff(2_500) <= 60, "{quiet:?}");
    assert!(quiet.end_ms.unwrap().abs_diff(4_500) <= 60, "{quiet:?}");
    assert_eq!(r.issues.len(), 3, "{r:?}");
}

#[test]
fn a_clean_file_has_no_issues() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = fixture(dir.path(), false) else {
        return;
    };
    let r = review(&Tools::default(), &src, None).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(r.video_ms, Some(6_000));
}

#[test]
fn a_missing_file_is_an_error() {
    if !FfmpegTools::from_env().available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    assert!(review(&Tools::default(), &dir.path().join("none.mp4"), None).is_err());
}
