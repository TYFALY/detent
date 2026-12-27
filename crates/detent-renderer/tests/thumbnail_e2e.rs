//! `make_thumbnails` on a real file whose audio runs a second past the
//! picture. Skipped when FFmpeg is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use detent_core::MediaIndex;
use detent_core::thumbnail::ThumbnailSpec;
use detent_indexer::ffmpeg::FfmpegTools;
use detent_renderer::Tools;
use detent_renderer::thumbnail::make_thumbnails;

/// 2 s of picture at 30 fps and 3 s of tone, so the container is 3 s long.
fn fixture(dir: &Path) -> Option<(PathBuf, MediaIndex)> {
    let tools = FfmpegTools::from_env();
    if !tools.available() {
        eprintln!("skipping: ffmpeg/ffprobe not found");
        return None;
    }
    let out = dir.join("overhang.mp4");
    let ok = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi"])
        .args(["-i", "testsrc2=s=320x240:r=30:d=2"])
        .args(["-f", "lavfi", "-i", "sine=f=220:r=48000:d=3"])
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&out)
        .status()
        .ok()?
        .success();
    if !ok {
        return None;
    }
    let mut index = detent_core::testkit::synthetic_index(3_000, 7);
    index.source.path = out.display().to_string();
    let v = index.source.video.as_mut().unwrap();
    (v.width, v.height) = (320, 240);
    Some((out, index))
}

fn spec(at_ms: Option<u64>, variants: u32) -> ThumbnailSpec {
    ThumbnailSpec {
        at_ms,
        variants: Some(variants),
        ..ThumbnailSpec::default()
    }
}

#[test]
fn a_requested_frame_inside_the_picture_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let Some((_, index)) = fixture(dir.path()) else {
        return;
    };
    let out = dir.path().join("thumb.jpg");
    let r = make_thumbnails(&Tools::default(), &index, &spec(Some(1_000), 1), &out).unwrap();
    assert_eq!(r.thumbnails.len(), 1);
    assert_eq!(r.thumbnails[0].t_ms, 1_000);
    let bytes = std::fs::read(&r.thumbnails[0].path).unwrap();
    assert_eq!(&bytes[..2], [0xFF, 0xD8], "not a JPEG");
}

#[test]
fn a_requested_frame_past_the_picture_is_an_error_not_a_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let Some((src, index)) = fixture(dir.path()) else {
        return;
    };
    let out = dir.path().join("late.jpg");
    let e = make_thumbnails(&Tools::default(), &index, &spec(Some(2_600), 1), &out)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no video frame at 2.600 s"), "{e}");
    assert!(e.contains(&src.display().to_string()), "{e}");
    assert!(!out.exists());
}

#[test]
fn every_reported_thumbnail_exists() {
    let dir = tempfile::tempdir().unwrap();
    let Some((_, index)) = fixture(dir.path()) else {
        return;
    };
    let out = dir.path().join("pick.jpg");
    let r = make_thumbnails(&Tools::default(), &index, &spec(None, 3), &out).unwrap();
    assert!(!r.thumbnails.is_empty());
    for t in &r.thumbnails {
        assert!(Path::new(&t.path).is_file(), "{t:?} was not written");
    }
}
