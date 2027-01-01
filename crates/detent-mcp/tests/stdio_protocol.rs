//! Drives the real `detent-mcp` binary over stdio JSON-RPC, the same way
//! Claude Code does. The media round-trip is skipped without FFmpeg.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Client {
    fn start() -> Self {
        Self::start_with(&[])
    }

    fn start_with(env: &[(&str, &Path)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_detent-mcp"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            // Never fetch a speech model from a test.
            .env("DETENT_AUTO_MODEL", "0")
            .env("DETENT_FINISH", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut c = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let init = c.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "detent-test", "version": "0"}
            }),
        );
        assert!(
            init["result"]["capabilities"]["tools"].is_object(),
            "{init}"
        );
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("solve_and_validate_edl")
        );
        c.notify("notifications/initialized");
        c
    }

    fn send(&mut self, msg: &Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": method}));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "server closed stdout"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        r["result"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(result: &Value) -> Value {
    let t = result["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(t).unwrap()
}

#[test]
fn lists_tools_with_strict_schemas() {
    let mut c = Client::start();
    let r = c.request("tools/list", json!({}));
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names.len(),
        19,
        "index_media, find_moments, inspect_keyframes, solve_and_validate_edl, render_timeline, check_campaign, make_thumbnail, inspect_video, review_render, make_shorts, make_narrated_short, fetch_broll, brand_kit, upscale_video, keyword_research, channel_research, video_research, niche_research, audience_research: {names:?}"
    );
    let narrate = tools
        .iter()
        .find(|t| t["name"] == "make_narrated_short")
        .unwrap();
    let schema = narrate["inputSchema"].to_string();
    assert!(
        schema.contains("from_word")
            && schema.contains("under_voice_db")
            && schema.contains("Wide")
    );
    let solve = tools
        .iter()
        .find(|t| t["name"] == "solve_and_validate_edl")
        .unwrap();
    let schema = solve["inputSchema"].to_string();
    assert!(schema.contains("SmoothTrackSubject") && schema.contains("hook_score"));
    assert!(schema.contains("extra_index_paths") && schema.contains("TextOverlay"));
}

#[test]
fn rejects_hallucinated_fields_at_the_boundary() {
    let mut c = Client::start();
    let r = c.request(
        "tools/call",
        json!({"name": "solve_and_validate_edl", "arguments": {
            "index_path": "nope.json",
            "edl": {"clips": [{"start_ms": 0, "end_ms": 1000, "hook_score": 0.5,
                     "editorial_note": "x", "ffmpeg_filter": "zoompan=z=2"}]}
        }}),
    );
    // Either a JSON-RPC error or an isError result: never a success.
    let failed = r.get("error").is_some() || r["result"]["isError"] == json!(true);
    assert!(failed, "{r}");
    assert!(r.to_string().contains("ffmpeg_filter"), "{r}");
}

#[test]
fn brand_kits_save_list_and_refuse_bad_ones() {
    let d = tempfile::tempdir().unwrap();
    let mut c = Client::start_with(&[("DETENT_BRAND_DIR", d.path())]);
    let kit = json!({"description": "Acme", "captions": {"style": "WordBounce", "emoji": true},
                     "output": {"audio_mix": "VoiceClean"}});
    let r = c.call("brand_kit", json!({"name": "acme", "kit": kit}));
    assert_ne!(r["isError"], json!(true), "{r}");
    assert!(d.path().join("acme.json").is_file());
    let r = c.call("brand_kit", json!({}));
    assert!(r.to_string().contains("acme"), "{r}");
    let r = c.call("brand_kit", json!({"name": "acme"}));
    assert!(r.to_string().contains("VoiceClean"), "{r}");
    // A typo in a kit is refused before it is saved.
    let r = c.request(
        "tools/call",
        json!({"name": "brand_kit", "arguments": {"name": "bad", "kit": {"captions": {"style": "Huge"}}}}),
    );
    let failed = r.get("error").is_some() || r["result"]["isError"] == json!(true);
    assert!(failed, "{r}");
    assert!(!d.path().join("bad.json").exists());
}

fn fixture(dir: &Path) -> Option<std::path::PathBuf> {
    let ok = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=480x270:r=25:d=6")
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc='if(between(t,2.0,2.6),0.0004*random(0),0.3*sin(2*PI*200*t))':s=48000:d=6")
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(dir.join("clip.mp4"))
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| dir.join("clip.mp4"))
}

#[test]
fn index_solve_render_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let Some(media) = fixture(dir.path()) else {
        eprintln!("skipping: ffmpeg not found");
        return;
    };
    let mut c = Client::start();

    let r = c.call("index_media", json!({"path": media.display().to_string()}));
    assert_ne!(r["isError"], json!(true), "{r}");
    let idx = text(&r);
    assert_eq!(idx["digest"]["duration_ms"].as_u64().unwrap() / 100, 60);
    assert_eq!(
        r["content"][1]["type"], "image",
        "contact sheet is attached"
    );
    let index_path = idx["index_path"].as_str().unwrap().to_owned();

    let m = c.call(
        "find_moments",
        json!({"index_path": index_path, "min_ms": 3000, "max_ms": 6000, "count": 3}),
    );
    assert_ne!(m["isError"], json!(true), "{m}");
    let moments = text(&m);
    let first = &moments["moments"][0];
    assert_eq!(first["rank"], 1, "{moments}");
    let len = first["end_ms"].as_u64().unwrap() - first["start_ms"].as_u64().unwrap();
    assert!((3000..=6000).contains(&len), "{moments}");

    // Out-of-range clip → structured issues the model can act on.
    let bad = c.call(
        "solve_and_validate_edl",
        json!({"index_path": index_path, "edl": {"clips": [
            {"start_ms": 5000, "end_ms": 9000, "hook_score": 0.9, "editorial_note": "too long"}]}}),
    );
    assert_eq!(bad["isError"], json!(true));
    assert!(
        text(&bad)["issues"][0]["path"]
            .as_str()
            .unwrap()
            .starts_with("/clips/0")
    );

    let ok = c.call(
        "solve_and_validate_edl",
        json!({"index_path": index_path, "edl": {
            "clips": [
                {"start_ms": 2700, "end_ms": 5500, "hook_score": 0.9, "editorial_note": "hook"},
                {"start_ms": 300, "end_ms": 2100, "hook_score": 0.4, "editorial_note": "setup"}
            ],
            "motion_cues": [{"clip": 0, "preset": "SlowCreep"}],
            "output": {"aspect": "Square1x1", "height": 360}
        }}),
    );
    assert_ne!(ok["isError"], json!(true), "{ok}");
    let solved = text(&ok);
    assert_eq!(solved["report"]["cuts"].as_array().unwrap().len(), 2);
    let timeline = solved["timeline_path"].as_str().unwrap().to_owned();

    // A second edit of the same file gets its own timeline: solving it must
    // not overwrite the first one before it is rendered.
    let other = c.call(
        "solve_and_validate_edl",
        json!({"index_path": index_path, "edl": {
            "clips": [{"start_ms": 300, "end_ms": 2100, "hook_score": 0.4, "editorial_note": "alt"}]
        }}),
    );
    let other_path = text(&other)["timeline_path"].as_str().unwrap().to_owned();
    assert_ne!(other_path, timeline);
    assert!(Path::new(&timeline).exists() && Path::new(&other_path).exists());
    let named = c.call(
        "solve_and_validate_edl",
        json!({"index_path": index_path, "timeline_name": "short-2", "edl": {
            "clips": [{"start_ms": 300, "end_ms": 2100, "hook_score": 0.4, "editorial_note": "alt"}]
        }}),
    );
    assert!(
        text(&named)["timeline_path"]
            .as_str()
            .unwrap()
            .ends_with("short-2.json")
    );
    let escape = c.call(
        "solve_and_validate_edl",
        json!({"index_path": index_path, "timeline_name": "../evil.json", "edl": {
            "clips": [{"start_ms": 300, "end_ms": 2100, "hook_score": 0.4, "editorial_note": "alt"}]
        }}),
    );
    assert_eq!(escape["isError"], json!(true), "{escape}");

    let out = dir.path().join("out.mp4");
    let r = c.call(
        "render_timeline",
        json!({"resolved_timeline_path": timeline, "output_path": out.display().to_string(),
               "quality": "draft", "encoder": "libx264"}),
    );
    assert_ne!(r["isError"], json!(true), "{r}");
    let m = text(&r);
    assert_eq!(m["encoder"], "libx264");
    assert!(m["frames"].as_u64().unwrap() > 100);
    assert!(out.exists());

    let insp = c.call(
        "inspect_keyframes",
        json!({"index_path": index_path, "start_ms": 1000, "end_ms": 3000, "columns": 2, "rows": 2}),
    );
    assert_ne!(insp["isError"], json!(true), "{insp}");
    assert_eq!(insp["content"][1]["mimeType"], "image/jpeg");

    // The model can look at its own render.
    let seen = c.call("inspect_video", json!({"path": out.display().to_string()}));
    assert_ne!(seen["isError"], json!(true), "{seen}");
    let v = text(&seen);
    assert_eq!(
        (v["width"].as_u64(), v["height"].as_u64()),
        (Some(360), Some(360))
    );
    assert_eq!(seen["content"][1]["type"], "image");

    // ...and have it checked: lengths match the timeline it came from.
    let qa = c.call(
        "review_render",
        json!({"path": out.display().to_string(), "timeline_path": timeline}),
    );
    assert_ne!(qa["isError"], json!(true), "{qa}");
    let q = text(&qa);
    assert!(q["video_ms"].as_u64().unwrap() > 0, "{q}");
    assert_eq!(q["video_ms"], q["timeline_ms"], "{q}");
    assert!(
        q["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["kind"] != "length_mismatch" && i["kind"] != "av_drift"),
        "{q}"
    );

    // Thumbnails: two variants, returned as images.
    let thumb = dir.path().join("cover.png");
    let t = c.call(
        "make_thumbnail",
        json!({"index_path": index_path, "output_path": thumb.display().to_string(),
               "spec": {"text": "it finally works", "highlight_words": ["works"],
                        "aspect": "Vertical9x16", "variants": 2}}),
    );
    assert_ne!(t["isError"], json!(true), "{t}");
    let rep = text(&t);
    assert_eq!(rep["thumbnails"].as_array().unwrap().len(), 2, "{rep}");
    assert!(thumb.exists() && dir.path().join("cover-2.png").exists());
    assert_eq!(t["content"][1]["mimeType"], "image/png");
    let dims = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&thumb)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&dims.stdout).trim(), "1080,1920");
    // A batch: one planned short with a headline, one that cannot work.
    let out_dir = dir.path().join("batch");
    let b = c.call(
        "make_shorts",
        json!({"index_path": index_path, "output_dir": out_dir.display().to_string(),
               "quality": "draft",
               "shorts": [
                   {"start_ms": 300, "end_ms": 5500, "headline": "watch this", "thumbnail_text": "wow"},
                   {"start_ms": 5000, "end_ms": 9000}
               ],
               "style": {"aspect": "Square1x1"}}),
    );
    assert_ne!(b["isError"], json!(true), "{b}");
    let rep = text(&b);
    let shorts = rep["shorts"].as_array().unwrap();
    assert_eq!(shorts.len(), 2, "{rep}");
    assert!(shorts[0]["error"].is_null(), "{rep}");
    assert!(out_dir.join("short-1.mp4").exists() && out_dir.join("short-1.jpg").exists());
    assert_eq!(shorts[0]["edl"]["headline"], "watch this");
    assert!(
        shorts[1]["error"].as_str().unwrap().contains("clips"),
        "{rep}"
    );
    assert_eq!(
        b["content"][1]["type"], "image",
        "contact sheet of the render"
    );

    let bad = c.call(
        "make_thumbnail",
        json!({"index_path": index_path, "spec": {"text": "x", "font_size": 99}}),
    );
    let failed = bad.get("error").is_some() || bad["isError"] == json!(true);
    assert!(failed, "unknown spec fields are rejected: {bad}");
}
