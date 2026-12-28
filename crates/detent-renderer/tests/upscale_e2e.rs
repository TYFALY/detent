//! `upscale` on a real file: same frames, timing, colours and audio, larger
//! picture. Skipped when FFmpeg or Video2X is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use detent_renderer::finish::finish;
use detent_renderer::upscale::{UpscaleOptions, find_video2x, upscale, video2x_version};
use detent_renderer::{Encoder, EncoderChoice, FfmpegInfo, Quality, Tools};

/// 2 s at 30 fps with a tone and colour tags. Six stripes spell each frame's
/// number in binary, so a lost, repeated or moved frame shows.
fn fixture(dir: &Path, tools: &Tools) -> PathBuf {
    let out = dir.join("a clip.mp4");
    let ok = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(
            "color=c=black:s=180x320:r=30:d=2,\
             geq=lum='if(bitand(N,pow(2,floor(X/30))),200,40)':cb=110:cr=140",
        )
        .args(["-f", "lavfi", "-i", "sine=f=330:r=48000:d=2"])
        .args(["-c:v", "libx264", "-crf", "8", "-pix_fmt", "yuv420p"])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
        .args(["-color_trc", "bt709", "-color_range", "tv", "-c:a", "aac"])
        .arg(&out)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    out
}

/// Frame number each picture spells, and its average Y, U and V.
fn read_frames(tools: &Tools, path: &Path) -> Vec<(u32, [f64; 3])> {
    let out = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-an", "-vf", "scale=6:2:flags=area,format=yuv444p"])
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    out.stdout
        .as_chunks::<{ 6 * 2 * 3 }>()
        .0
        .iter()
        .map(|f| {
            let number = (0..6).filter(|&b| f[b] > 120).map(|b| 1 << b).sum();
            let mean = |c: usize| f[c * 12..][..12].iter().map(|&v| f64::from(v)).sum::<f64>();
            (number, std::array::from_fn(|c| mean(c) / 12.0))
        })
        .collect()
}

fn stream(tools: &Tools, path: &Path, which: &str, keys: &str) -> String {
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", which, "-show_entries"])
        .arg(format!("stream={keys}"))
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn audio_md5(tools: &Tools, path: &Path) -> Vec<u8> {
    Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"])
        .output()
        .unwrap()
        .stdout
}

#[test]
fn keeps_every_frame_the_colours_and_the_audio() {
    let tools = Tools::default();
    let Ok(info) = FfmpegInfo::probe(tools.clone()) else {
        eprintln!("skipping: ffmpeg not found");
        return;
    };
    if find_video2x().and_then(|p| video2x_version(&p)).is_none() {
        eprintln!("skipping: video2x not found");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), &tools);
    let out = dir.path().join("big.mp4");
    let opts = UpscaleOptions {
        quality: Quality::Standard,
        encoder: EncoderChoice::Auto,
        ..Default::default()
    };
    let mut last = 0.0;
    let r = upscale(&info, &src, &out, &opts, &mut |_, f| last = f).unwrap();
    assert_eq!((r.from, r.to, r.frames), ([180, 320], [360, 640], 60));
    assert!(r.has_audio && r.notes.is_empty(), "{r:?}");
    assert!(last > 0.9, "{last}");

    let (a, b) = (read_frames(&tools, &src), read_frames(&tools, &out));
    let numbers = |v: &[(u32, [f64; 3])]| v.iter().map(|f| f.0).collect::<Vec<_>>();
    assert_eq!(numbers(&a), (0..60).collect::<Vec<_>>());
    assert_eq!(numbers(&b), numbers(&a));
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        for c in 0..3 {
            assert!((x.1[c] - y.1[c]).abs() < 5.0, "frame {i}: {x:?} vs {y:?}");
        }
    }
    let tags = "color_range,color_space,color_transfer,color_primaries";
    assert_eq!(
        stream(&tools, &out, "v:0", tags),
        stream(&tools, &src, "v:0", tags)
    );
    assert_eq!(audio_md5(&tools, &out), audio_md5(&tools, &src));
    // Nothing is left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn finish_puts_the_large_file_in_place_and_keeps_the_small_one() {
    let tools = Tools::default();
    let Ok(info) = FfmpegInfo::probe(tools.clone()) else {
        eprintln!("skipping: ffmpeg not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), &tools);
    let before = std::fs::read(&src).unwrap();
    let f = finish(&info, &src, &mut |_, _| {});
    if find_video2x().and_then(|p| video2x_version(&p)).is_none() {
        // Without Video2X the size stays and the reason is given.
        assert!(f.upscaled.is_none(), "{f:?}");
        assert!(f.notes[0].contains("not upscaled to 4K"), "{f:?}");
        assert_eq!(stream(&tools, &src, "v:0", "width,height"), "180,320");
        return;
    }
    assert!(f.notes.is_empty(), "{f:?}");
    // 180x320 is far below 4K, so it gets the largest scale.
    let r = f.upscaled.unwrap();
    assert_eq!((r.to, r.encoder), ([720, 1280], Encoder::Libx264));
    assert!(r.quality_score.is_none_or(|s| s > 97.0), "{r:?}");
    assert_eq!(stream(&tools, &src, "v:0", "width,height"), "720,1280");
    let small = dir.path().join("a clip-detent-render.mp4");
    assert_eq!(f.original_path.as_deref(), small.to_str());
    assert_eq!(std::fs::read(&small).unwrap(), before);
    assert_eq!(audio_md5(&tools, &src), audio_md5(&tools, &small));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn finish_compresses_a_4k_render_once() {
    let tools = Tools::default();
    let Ok(info) = FfmpegInfo::probe(tools.clone()) else {
        eprintln!("skipping: ffmpeg not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("big.mp4");
    let ok = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=2160x3840:r=10:d=1.5")
        .args(["-f", "lavfi", "-i", "sine=f=330:r=48000:d=1.5"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "6"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&video)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let audio = audio_md5(&tools, &video);
    let f = finish(&info, &video, &mut |_, _| {});
    let c = f.compressed.as_ref().unwrap_or_else(|| panic!("{f:?}"));
    assert!(c.to_bytes < c.from_bytes * 9 / 10, "{c:?}");
    assert_eq!(c.to_bytes, std::fs::metadata(&video).unwrap().len());
    assert!(c.quality_score.is_none_or(|s| s >= 97.0), "{c:?}");
    assert_eq!(audio_md5(&tools, &video), audio);
    assert_eq!(
        stream(&tools, &video, "v:0", "width,height,nb_frames"),
        "2160,3840,15"
    );
    // A second run finds nothing to gain and changes nothing.
    let bytes = std::fs::read(&video).unwrap();
    let again = finish(&info, &video, &mut |_, _| {});
    assert!(again.compressed.is_none(), "{again:?}");
    assert!(again.notes[1].contains("compact"), "{again:?}");
    assert_eq!(std::fs::read(&video).unwrap(), bytes);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn refuses_to_overwrite_the_original() {
    let tools = Tools::default();
    let Ok(info) = FfmpegInfo::probe(tools.clone()) else {
        eprintln!("skipping: ffmpeg not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let src = fixture(dir.path(), &tools);
    let before = std::fs::read(&src).unwrap();
    let same = dir.path().join(".").join("a clip.mp4");
    let e = upscale(
        &info,
        &src,
        &same,
        &UpscaleOptions::default(),
        &mut |_, _| {},
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("overwrite"), "{e}");
    let e = upscale(
        &info,
        &src,
        &dir.path().join("x.avi"),
        &UpscaleOptions::default(),
        &mut |_, _| {},
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains(".mp4"), "{e}");
    assert_eq!(std::fs::read(&src).unwrap(), before);
}
