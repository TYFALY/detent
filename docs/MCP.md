# MCP server and edit format

## Connect it

`detent mcp` is a standard stdio MCP server, so any MCP client can run it. In Claude Code:

```bash
claude mcp add detent -- detent mcp
```

In Claude Desktop (`claude_desktop_config.json`), and in most other clients, add:

```json
{
  "mcpServers": {
    "detent": { "command": "detent", "args": ["mcp"] }
  }
}
```

## Tools

| Tool | Input | Returns |
|---|---|---|
| `index_media` | `path`, optional `transcript_json`, `whisper_model`, `model_size`, `language`, `out_dir` | `index_path`, a bounded **digest** (sentence-level phrases with ms timings, natural cut windows, emphasis peaks, shot changes, a 240-point loudness curve, and a `framing_hint` such as `PipFacecam`), and the contact sheet as an image |
| `find_moments` | `index_path`, optional `count`, `min_ms`, `max_ms`, `target_ms`, `keywords`, `within_ms`, `exclude_ms` | the best non-overlapping moments: start/end ms, score, suggested `hook_score`, opening line, text, signal percentiles, reasons and caveats |
| `inspect_keyframes` | `index_path`, `start_ms`, `end_ms`, grid size | a timestamped JPEG grid for that range |
| `solve_and_validate_edl` | `index_path`, optional `extra_index_paths` (clip `source` 1, 2, …), `edl` (`SemanticEdl`), optional `timeline_name`, `brand` | `timeline_path` (one file per distinct edit, so several shorts from one file never overwrite each other), frame-exact cut list, adjustments, diagnostics; or **all** validation issues as JSON pointers |
| `render_timeline` | `resolved_timeline_path`, `output_path`, `quality`, `mode`, `encoder`, optional `max_size_mb`, `finish` | encoder used, frames, fps, realtime factor, capped bitrate, and the [4K and compression step](GUIDE.md#the-final-video-is-4k-and-compressed) (`finish`, on by default) |
| `check_campaign` | `rules_path`, optional `timeline_path`, `video_path`, `caption` | pass / fail / skipped per rule, plus the manual reminders |
| `make_thumbnail` | `index_path`, optional `output_path`, `spec` (`text`, `highlight_words`, `accent`, `aspect`, `at_ms`, `within_ms`, `text_position`, `text_style`, `face_zoom`, `variants`) | the thumbnails as images, the chosen frame times with reasons, and `alternatives` to pass as `at_ms` |
| `inspect_video` | `path`, optional `start_ms`, `end_ms`, grid size | a timestamped contact sheet of any video (your render) plus its duration, size and frame rate |
| `review_render` | `path`, optional `timeline_path` | `ok`, the video, audio and timeline lengths, and each issue (`black_frames`, `silence`, `av_drift`, `no_audio`, `length_mismatch`, `text_overlap`) with its time range and what to change |
| `upscale_video` | `path`, optional `output_path`, `scale` (2-4), `model` (`animation`, `footage`, `fast`), `quality` | the larger file, both sizes, frame count, time taken and notes. Needs [Video2X](INSTALL.md#upscaling-optional) |
| `make_shorts` | `index_path`, optional `shorts` (`start_ms`, `end_ms`, `headline`, `highlight_words`, `thumbnail_text`, `hook_score`, `broll`), or `count`/`min_ms`/`max_ms` to use the top moments, `style`, `brand`, `output_dir`, `quality`, `finish` | per short: the video (4K by default), its EDL and timeline, the framing chosen and why, the cover and a contact sheet to check; failures are listed per short |
| `make_narrated_short` | `plan` (`voiceover`, `sources`, `shots`, and optional `words`, `hits`, `swooshes`, `word_colors`, `bed`, `sfx_dir`), `output_path`, optional `plan_dir`, `audio_only`, `model_size`, `finish` | the short (4K by default), its loudness and bed level, edit checks for machine-made patterns, an automatic QA and a contact sheet |
| `fetch_broll` | `query`, optional `count`, `orientation`, `kind` (`Video` or `Photo`), `provider`, `output_dir`, `index_path` | the downloaded files with size, length, description, author and source page, ready for `inserts` |
| `keyword_research` | `keywords` (1-5 phrases), optional `expand`, `kind` (`Shorts`, `Long`, `Any`), `channel`, `country`, `language` | per phrase: suggestions, ranking and new videos, Google Trends interest with rising searches, small-channel wins, your position, tag ideas, and demand, competition and opportunity scores. Needs [yt-dlp](INSTALL.md#youtube-research-optional) |
| `niche_research` | `channels` (1-12), optional `kind`, `count` (3-30), `track` | the biggest outliers across all channels, the title words, title styles and lengths that beat normal views, and with `track` what grows fastest |
| `channel_research` | `channels` (1-5 handles, ids or links), optional `kind`, `count` (3-30), `track` | per channel: subscribers, median views, and its newest uploads ranked by how far they beat that median, with engagement and tags |
| `audience_research` | `videos` (1-10 links or ids) | viewers' requests, questions and most liked comments, without names |
| `video_research` | `videos` (1-10 links or ids) | views, views per day, likes, comments, engagement, subscribers and the exact tags |
| `brand_kit` | `name` and `kit` to save, `name` to show, nothing to list | the saved path, the kit, or every saved kit with its description |

The digest is sized by `DigestLimits`, so a two-hour file costs the model about as many tokens as its transcript.

## The Semantic EDL

`deny_unknown_fields` is set on every struct, so a hallucinated `"zoompan": "..."` or `"x": 120` fails at the boundary. Validation collects every issue in one pass and reports each with a JSON pointer, so the model can fix them all in a single round-trip.

```json
{
  "clips": [
    { "start_ms": 312400, "end_ms": 319900, "hook_score": 0.92,
      "editorial_note": "Counter-intuitive claim; strongest opening line." }
  ],
  "motion_cues":       [ { "clip": 0, "preset": "SpringPunchIn", "intensity": "Strong" } ],
  "audio_transitions": [ { "after_clip": 0, "kind": "AutoJCut", "offset_ms": 220 } ],
  "video_transitions": [ { "after_clip": 0, "kind": "Flash" } ],
  "tighten":           { "max_silence_ms": 200 },
  "captions":          { "style": "BoldPop", "position": "Lower",
                         "grouping": { "min_words": 2, "max_words": 4, "max_chars": 24, "pause_break_ms": 300 } },
  "headline":          "The mistake ruining your audio",
  "headline_duration_ms": 3000,
  "highlight_words":   ["mistake"],
  "word_colors":       [ { "word": "audio", "color": "Red" } ],
  "chapters":          [ { "clip": 0, "text": "1. The mistake" } ],
  "sound":             { "cut_sfx": "Whoosh", "pop_sfx": "Pop", "sfx_db": -12,
                         "music": { "path": "bed.mp3", "volume_db": -20, "duck": true } },
  "inserts":           [ { "path": "waveform.png", "clip": 0, "offset_ms": 1500,
                           "duration_ms": 2500, "placement": "Upper" } ],
  "output":            { "aspect": "Vertical9x16", "height": 1920, "layout": "Crop",
                         "opening_pop": true, "grade": "MobilePop", "audio_mix": "VoiceForward" }
}
```

Motion presets are `None`, `SpringPunchIn`, `SmoothTrackSubject`, `SlowCreep` and `SpeakerFollow` (cuts between faces as the speaker changes; use it with `Crop` on podcasts and interviews). Audio transitions are `Hard`, `AutoJCut` and `AutoLCut` (offset 150–300 ms); video transitions are `Cut` (default) and `Flash`. Caption styles are `BoldPop`, `Minimal`, `Karaoke`, `WordBounce` and `WordPunch`; `word_colors` takes `Red`, `Yellow`, `Green`, `Blue`, `Orange` or `Pink` and overrides the green of `highlight_words`. Inserts are PNG, JPEG or WebP images or MP4, MOV, WebM or MKV clips (played muted from their start, looping if short), placed as cards `Upper` (default), `Center` or `Lower` (scaled to fit 80% of the width and 32% of the height) or as a `Fullscreen` cutaway. `sound.cut_sfx` is `None`, `Whoosh` or `Click`; `pop_sfx`, `emoji_sfx` (under each emoji) and `keyword_sfx` (on `word_colors` words, at least 1.5 s apart) are `None`, `Pop` or `Ding`; the effects are generated by FFmpeg, so no sample files are needed. Music must be a track you have the rights to. The headline and chapters render with or without `captions`. `output.layout` is `Crop` (camera crops a 9:16 window; for talking heads), `FitBlur` (the full 16:9 frame over a blurred fill; for screen, gameplay and reaction footage, where cropping would discard the content) `FitBlurTall` (a taller 4:5 window over the blur, for action near the centre) or `SplitStack` (the people in a wide shot, each cropped to a row and stacked left to right from the top: two rows, or three when most of the clip shows three people clearly apart; a clip where two faces are not found is shown as a normal `Crop`, with a note in the solve report). With two rows, `Lower` captions move to the divider in the middle (`Center`); with three, the lower third already sits on the lower divider. `output.audio_mix` is `Source` (default), `VoiceForward`, `VoiceClean` or `VoiceStudio`. `VoiceStudio` needs FFmpeg's `arnndn` filter (FFmpeg 5 or later); with an older FFmpeg the render uses `VoiceClean` and says so in its `notes`.

`captions` also takes `emoji` (stickers on recognised words) and `emoji_motion` (`Pop` scales in with a little overshoot, `Bounce` then hops a few times, `Wiggle` rocks side to side, `Float` drifts upward), `font` (any installed font family, such as `"Montserrat ExtraBold"`) and `highlight_color` (the colour of `highlight_words`). `emoji_words` sets `[{ "word": "acme", "emoji": "🚀" }]` from the built-in set, or `""` to keep a word plain. `caption_lines` replaces the transcript captions with `[{ "start_ms": 1200, "end_ms": 3400, "text": "Esto lo cambió todo" }]` at source times, for translations or exact wording; it needs `captions` for the style.

Clips take an optional `source` (which indexed file; default 0) and `speed` (0.25–4, default 1; audio is time-stretched with `atempo`, pitch kept). `texts` entries show a line from `offset_ms` into `clip` for `duration_ms`, or until the end of `end_clip` (default: the same clip), at `Upper` (default), `Center` or `Lower`, styled `Bold` (white, heavy stroke, pops in), `Boxed` (black on white) or `Yellow`; a newline breaks the line. `drop_freezes` (default `true`) cuts frozen-picture stretches out of clips; with `false` the solver only warns. `output.exposure` is `None`, `Lift` (gamma 1.25 everywhere) or `Auto` (gamma up to 1.45 on clips whose mean luma is under 0.36). `output.progress_bar` adds a yellow bar along the bottom; `logo` takes an image `path`, a `placement` (`TopCenter`, `TopLeft`, `TopRight`, `BottomCenter`) and `width_pct` (10–60, default 28). The output raster and frame rate come from source 0; segments from other frame rates or speeds are retimed onto that clock with the frame count rounded on the cumulative output clock, so the total never drifts by more than half a frame.

`tighten` runs before the solver. It splits each clip at pauses longer than `max_silence_ms`, keeps 60 ms of room tone on each side, never cuts a pause that overlaps a transcript word and never leaves a piece shorter than 300 ms. With `remove_fillers: true` it also cuts transcript words that are hesitation sounds (`um`, `uh`, `er`, `erm`, `hmm`, …), from 30 ms after the previous word to 30 ms before the next; a filler at a clip's edge trims the clip instead. `like` and `you know` are left alone because they often carry meaning. Text and insert offsets name a moment of the clip as written, so they move with it into the right piece. Those internal edges are pinned exactly, because snapping them into the pause valley would put the silence back. Motion cues are copied onto every piece, and transitions stay on the splice between the clips you wrote.
