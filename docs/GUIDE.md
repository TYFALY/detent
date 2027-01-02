# Guide

Every feature, and the commands that drive it. `detent schema edl` prints the full edit format; [MCP.md](MCP.md) explains it.

## Feature reference

| Short-form craft | How detent does it |
|---|---|
| Find the clips in a 2-hour VOD | `detent moments` / `find_moments` scores every sentence-bounded 15-60 s window (vocal energy, emphasis peaks, hook wording in the first 3 s, payoff at the end, dead air, wordless laughs and shouts, shot variety) and returns the best non-overlapping ones with their text and reasons in under a second, so the model judges 10 candidates instead of reading the whole transcript |
| Cut the preamble, open on the hook | The model scores every clip's `hook_score`; the solver warns when a stronger hook is buried |
| Kill dead air (> 0.2 s) | `tighten` splits clips at every silence or breath longer than the threshold and never touches a word |
| Cut "um" and "uh" | `tighten.remove_fillers` cuts hesitation sounds the transcript marks (um, uh, er, hmm), including one that opens a clip, without clipping the words around it; on-screen text and inserts stay on the moment you placed them |
| Seamless conversation cuts | Automatic J/L-cuts (150-300 ms): the audio cut moves when both sides have a pause, the picture cut moves when only one side does or when no face is on screen, plus 15-25 ms equal-power crossfades on every splice. They also work into and out of slow-mo clips and clips from files with no sound |
| No flash frames | Cuts within 150 ms of a camera change move onto it exactly |
| Podcasts with two or more people | `SpeakerFollow` crops onto whoever is talking and cuts to the other face when they take over (each face's mouth movement is tracked while indexing; a switch needs two confirming scans and every shot holds at least 1.5 s, so a cough or an "mm-hm" does not flip the camera). A two-person wide shot is never mistaken for a small facecam |
| Pattern interrupts | `SpringPunchIn` zooms (1.06-1.15x) land just before vocal emphasis peaks with a critically damped spring: no overshoot, no jitter |
| Open with motion | `opening_pop`: 100% → 108% smoothstep scale-in over the first 0.4 s |
| 3-second hook banner | `headline` plus `headline_duration_ms: 3000`; a white box pinned at the top |
| Captions that hold attention | 2-5 word blocks split by a line-breaking DP (never "THE HIGHEST IT / WAS"), `BoldPop`, `Karaoke`, or one word at a time with `WordBounce` (yellow) or `WordPunch` (white, slams in from 130%), keywords colour-coded with `word_colors`, inside platform safe zones. Your own `font` and `highlight_color` |
| Emoji captions | `captions.emoji: true` pops a colour emoji above the caption on words it recognises (80 built in, from "money" 💰 to "mistake" ❌; `detent schema emoji` lists them), at most one per block and never twice in 6 s, animated with `emoji_motion` (`Pop`, `Bounce`, `Wiggle` or `Float`). `emoji_words` pins your own. The emoji are Twemoji drawn into the video, so they look the same on every machine. `sound.emoji_sfx` and `keyword_sfx` add a pop or ding under them |
| Captions in another language | `caption_lines` replaces the automatic captions with your own lines at source times (your assistant translates the transcript and keeps the timings); they follow the cuts and speed changes like the words do |
| YouTube research | `detent research` compares search phrases (`keyword`), finds what works across competitors (`niche`, `channel`), reads what viewers ask for (`audience`) and a video's tags (`video`). Free, with no API key or account; see [YouTube research](#youtube-research) |
| Stock B-roll | `detent broll "city at night"` / `fetch_broll` downloads royalty-free videos or photos from Pexels or Pixabay (free API key), portrait first, at 1080p or the closest size, ready for `inserts` |
| Show the receipts (B-roll) | `inserts`: images or video clips pop over the A-roll as yellow-bordered cards (50% → 105% → 100% in 0.16 s), or cut to full-frame cutaways while the voice keeps playing |
| Sound design | `sound`: synthesised whoosh or click on every cut between clips and on cutaways (not on `tighten` jump cuts), a pop on every card, and your music track normalised, laid ~20 dB under the voice and ducked while someone talks |
| Signpost the steps | `chapters`: a persistent yellow label ("3. Make a Bootable USB") that switches at the clip you name |
| The right layout | `Crop` for talking heads with face tracking (a built-in face detector, no download); `FitBlur` / `FitBlurTall` for gameplay, screen shares and facecam streams; `SplitStack` puts two or three people from a wide podcast shot one above the other, with the captions moved onto the divider so no face is covered |
| Intentional transitions | Clean cuts by default; `Flash` (4 white frames) for kills, shocks and beat drops |
| Phone-ready finish | `grade: MobilePop` (+8% contrast, +5% saturation, light sharpen) and `audio_mix: VoiceForward` (rumble cut, 3:1 compression, -14 LUFS, -3 dBTP peaks), `VoiceClean` for steady noise (FFT denoise set from the noise floor measured while indexing, de-essing, a presence lift), or `VoiceStudio` for bad rooms (RNNoise neural denoise for keyboards, traffic and chatter, plus an expander that lowers echo between words) |
| Same look on every video | Brand kits: save your caption style, font, colours, emoji, logo, sound, grade and audio once (`detent brand save acme kit.json`), then `--brand acme` on `solve` and `shorts`, or `brand` over MCP |
| Cut across a whole footage folder | `detent index footage/` indexes every video; each clip names its `source`, so one edit mixes many files. Different resolutions and frame rates are converted, and files with no sound track play silence |
| Never show stream lag | The indexer finds stalls three ways: gaps in the frame timestamps (captures that store nothing while the stream stalls), repeated frames between moving ones, and runs of bit-identical frames inside live camera noise (captures that duplicate frames while stalling; a camera never produces two identical frames). The solver cuts them out of every clip. A stall inside a still picture is reported as `still_lag_ms` and left in, because nobody can see it. Files whose timestamp gaps cover more than half their length (screen recorders that store frames only on change) are judged by the picture alone |
| Text with no speech behind it | `texts`: "show this from here to here" lines for music trailers and silent product footage. `headline` and `chapters` no longer need a transcript either |
| Slow-mo replays | `speed` from 0.25x to 4x per clip, with pitch-kept audio: repeat the payoff at 0.5x right after it plays |
| Dark footage, progress bar, logo | `output.exposure: Auto` lifts only the dark clips (measured per second while indexing); `output.progress_bar` draws a filling bar; `logo` places a watermark |
| Upload limits | `--max-size-mb 9.5` (Instagram's web uploader rejects files over 10 MB): the bitrate is computed from the length and the encode is redone lower if the file still comes out too big |
| Narrated shorts (voiceover over B-roll) | `detent narrate plan.json` / `make_narrated_short`: give the voiceover, the footage and one shot per line (`from_word`, `source`, `at_s`, optional `focus`), and detent shortens the pauses, transcribes the words, keeps every shot inside one camera shot of the source (slowing a short one down rather than flashing through a cut), crops inside letterbox bars, varies zooms, recorded hits, swooshes and whooshes like a hand edit (never on every cut, no variant twice running, gains jittered), shakes on the lines that land, pops the captions one word at a time, puts a trailer's music a *measured* 14 dB under the voice and freezes the last frame back onto the first so the short loops. It reports loudness, the bed level, edit checks for machine-made patterns and an automatic QA |
| Five shorts in one call | `detent shorts` / `make_shorts` turns a list of moments (or the top-ranked ones) into finished shorts with one house style: dead air and fillers cut, captions, a 3-second headline, `MobilePop`, voice at -14 LUFS, and framing picked from the footage (`SpeakerFollow` for two people, a punch-in crop for one, the full frame over a blur for screens and facecams). Each short also gets a 9:16 cover and a contact sheet to review |
| Thumbnails that get clicked | `detent thumbnail` / `make_thumbnail` ranks frames by face size, vocal reaction and exposure, skips shot changes and frozen frames, keeps the sharpest (Laplacian variance), zooms toward the face, puts 2-5 huge words on the empty side with an accent-coloured keyword, and makes up to 4 variants for YouTube's A/B test. 16:9, 9:16 covers or 1:1 |
| The assistant checks its own work | `inspect_video` returns a timestamped contact sheet of the rendered file, so the model looks at framing, captions and text before calling the edit done |
| Automatic QA of a render | `detent review` / `review_render` decodes the finished file and reports black stretches, silent gaps, audio longer or shorter than the video, a missing audio track and, given the timeline, a wrong length and on-screen texts drawn over the captions or the headline |
| 4K final video | Every final render is upscaled to 4K with [Video2X](https://github.com/k4yt3x/video2x) (Real-ESRGAN or Anime4K), then compressed without visible loss. Every frame and the original audio are kept, and the result is checked. `detent upscale` / `upscale_video` does the same for any other video |
| Campaign rules | `detent check rules.json` tests the edit, the file and the caption against a paid campaign's rules (approved caption lines word for word, allowed hashtags and mentions, banned words on screen, no music, official footage only, 9:16, size) and prints the steps only a person can do |

## Find the best moments of a long file

```bash
detent moments talk.mp4.detent/index.json -n 10 --min 15 --max 60
```

Every window that starts and ends on a sentence or pause boundary is scored. Each signal is a percentile within that file, so a calm podcast and a screaming stream are ranked on the same scale. Real output on the 8.7-minute commentary video from [Real-footage results](ARCHITECTURE.md#real-footage-results) (3,168 windows scored in 0.7 s including loading the index):

```text
 3. 3:22-3:44 (22.6s) score 0.80 hook 0.80  "A CS2 player received a vachnett ban after hitting a scout shot."
      many emphasis peaks (top 1%); hook wording in the first line; builds to a peak near the end; dense speech, little dead air
 5. 0:56-1:26 (29.3s) score 0.74 hook 0.90  "Imagine, like, I swear, a ton of people were buying glove cases as inv"
      many emphasis peaks (top 3%); hook wording in the first line; strong first 3 seconds (top 8%); dense speech, little dead air
```

`-k "glove case"` ranks windows that say a word or phrase first (repeatable); `--json` or `-o moments.json` gives the full text. Over MCP, `find_moments` also takes `within_ms` and `exclude_ms` (the ranges already used), so asking for "10 more" never repeats a clip. Without a transcript the boundaries come from pauses, and the wording signals stay neutral.

## Many shorts at once

```bash
detent shorts talk.mp4.detent/index.json -n 5
```

Without a plan, `detent shorts` takes the top-ranked moments. With `--plan plan.json` you choose the ranges, headlines and cover words yourself (or your assistant does, through `make_shorts`), and `style` changes the look for the whole batch (`detent schema shorts`):

```json
{ "shorts": [
    { "start_ms": 14300, "end_ms": 22000, "headline": "I tested 100 videos", "highlight_words": ["insane"], "thumbnail_text": "views doubled", "hook_score": 0.9 },
    { "start_ms": 0, "end_ms": 13300, "headline": "the mistake everyone makes", "highlight_words": ["mistake"], "thumbnail_text": "stop doing this" }
  ],
  "style": { "progress_bar": true } }
```

A short can also cut to B-roll on the word it illustrates: `"broll": [{ "query": "rocket launch", "at_ms": 19000 }, { "path": "chart.png", "at_ms": 16000, "placement": "Upper" }]`. A `query` downloads matching stock video from Pexels or Pixabay into `broll/` next to the shorts (it needs a key, see [Stock B-roll](#stock-b-roll)); a `path` uses your file. Each one is a full-frame cutaway for 2.5 s by default (`duration_ms`, or `placement` `Upper`, `Center` or `Lower` for a card). A query that cannot be downloaded is left out with a warning, and the short is still made.

Each short gets `short-N.mp4`, its EDL `short-N.json`, a cover `short-N.jpg` and a contact sheet `short-N-sheet.jpg`. A short that fails validation is reported and the rest are still made. Real output on a two-person test video, where the framing was picked from the footage:

```text
short 1: docpod/short-1.mp4 (8.4s, two or more people in shot: the crop cuts to whoever talks)
```

## Narrated shorts

A voiceover over B-roll: the format faceless channels cut by hand. Write one entry per shot and say which word it starts on.

```json
{ "voiceover": "voice.wav",
  "sources": { "S": "saturn.mp4", "W": "warp.mp4" },
  "shots": [
    { "from_word": 0, "source": "S", "at_s": 1.5, "focus": [0.5, 0.5] },
    { "from_word": 9, "source": "W", "at_s": 2.0, "tightness": 0.95 }
  ],
  "hits": [4], "swooshes": [9],
  "word_colors": { "float": "Yellow" },
  "sfx_dir": "sfx" }
```

```bash
detent narrate plan.json -o short.mp4
```

Words are transcribed when the plan has none. `--audio-only` rebuilds the sound without rendering the picture again, and `detent schema narrate` prints every field. [`examples/narrate.json`](../examples/narrate.json) is the plan behind the second demo in the README.

## Thumbnails

```bash
detent thumbnail talk.mp4.detent/index.json -o thumb.jpg -t "I was wrong about AI" --highlight wrong -n 3
```

Real output on a 27-second test clip (a portrait over a synthetic voice):

```text
thumb.jpg  frame 12.00s  score 0.78  face in shot; on a strong vocal emphasis (reaction)
thumb-2.jpg  frame 5.00s  score 0.77  face in shot; on a strong vocal emphasis (reaction)
thumb-3.jpg  frame 2.00s  score 0.76  face in shot; on a strong vocal emphasis (reaction)
  other good frames (use --at): 10.75s (0.67), 6.50s (0.67), 3.00s (0.66), 1.00s (0.61), 18.00s (0.56), 24.50s (0.55)
```

`--aspect vertical` makes a 1080x1920 Shorts/TikTok cover, `--from`/`--to` keeps the frame inside the clip you posted, `--boxed` draws black text on a yellow box, `--at` uses an exact second, and `--spec spec.json` takes the full `ThumbnailSpec` (`detent schema thumbnail`). The frame is chosen from the index (face size, reactions, exposure, distance from cuts and freezes), then the sharpest of the shortlist wins.

## Brand kits

A kit is a JSON file with any of `captions` (style, position, `emoji`, `font`, `highlight_color`), `word_colors`, `emoji_words`, `logo`, `sound`, `tighten`, `headline_duration_ms` and `output` (aspect, height, layout, grade, audio_mix, opening_pop, exposure, progress_bar); `detent schema brand` prints the format.

```json
{ "description": "Acme Shorts",
  "captions": { "style": "WordBounce", "emoji": true, "font": "DejaVu Serif", "highlight_color": "Pink" },
  "word_colors": [{ "word": "Acme", "color": "Blue" }],
  "output": { "grade": "MobilePop", "audio_mix": "VoiceClean" } }
```

```bash
detent brand save acme kit.json
```

`detent solve ... --brand acme` fills in whatever the EDL leaves at its default, so an edit can still override the kit. `detent shorts ... --brand acme` lets the kit replace the house style. Over MCP, `brand_kit` saves, shows and lists kits, and `solve_and_validate_edl` and `make_shorts` take `brand`. Kits live in `~/.config/detent/brands` (`~/Library/Application Support` on macOS, `%APPDATA%` on Windows, or `DETENT_BRAND_DIR`), and a kit with a typo is refused when it is saved, not at render time.

## Stock B-roll

```bash
export PEXELS_API_KEY=...   # free at https://www.pexels.com/api/ (or PIXABAY_API_KEY)
detent broll "city traffic at night" -n 3
```

The files land in `broll/` and their paths go straight into `inserts`. `--photo` fetches photos, `--orientation landscape` wide shots. Over MCP, set the key in the server's `env`. Check each provider's licence for your use; neither requires credit, and both ask you not to resell the files as they are.

## A folder of footage (paid clipping campaigns)

Campaigns hand out a folder of official clips, not one long video. Index the folder once, then point clips at files with `source` (0 is the index you pass first, 1 the first `--source`, and so on); [`examples/multisource.json`](../examples/multisource.json) mixes three files with on-screen text and a slow-mo replay.

```bash
detent index footage/
```

```bash
detent solve "footage/a.mp4.detent/index.json" examples/multisource.json -s "footage/b.mp4.detent/index.json" -s "footage/c.mp4.detent/index.json" -o timeline.json
```

```bash
detent render timeline.json -o short.mp4 --max-size-mb 9.5
```

```bash
detent check examples/campaign.json --timeline timeline.json --video short.mp4 --caption "Acme just showed off the Widget @acme #ad"
```

To render several timelines in one go (a set of edits solved with `-o`), list them all and give a folder:

```bash
detent render hook.json recap.json */timeline.json --out-dir renders/
```

Each one renders to `renders/<timeline name>.mp4`, with `-2`, `-3`, ... added when two timelines share a name (`a/timeline.json` and `b/timeline.json` become `timeline.mp4` and `timeline-2.mp4`); the mapping is printed as each starts. A timeline that fails to load or render is reported and the rest still render; the command then exits non-zero and names the ones that failed. `--quality`, `--encoder`, `--preview` and `--max-size-mb` apply to every file.

`detent check` exits with status 2 when a rule fails, so it can gate an upload script. `detent schema campaign` prints the rules format; [`examples/campaign.json`](../examples/campaign.json) is a complete example.

## Review a render

```bash
detent review short.mp4 --timeline timeline.json
```

It decodes the file once and reports, with times: black picture for 0.5 s or more, no sound above -50 dB for 1.5 s or more, an audio track longer or shorter than the video by more than half a frame (and at least 25 ms, one AAC packet), and a file with no audio. With `--timeline` it also checks that the video is as long as the timeline (within a frame) and that no `texts` entry shares a band of the frame (upper, center, lower) with the captions, the headline (upper) or another text for more than 100 ms, since those are drawn on top of each other. `--json` prints the report; like `detent check`, it exits with status 2 when it finds a problem.

## The final video is 4K and compressed

`detent render`, `detent shorts` and `detent narrate` finish the video in two steps:

1. **4K**, when [Video2X](INSTALL.md#upscaling-optional) is installed.
2. **Compression without visible loss.** x264 writes the file at a slow, high-quality setting, and detent compares the result with the picture it was made from (VMAF, where 100 is identical). Below 97 it encodes again with more bits. This is not mathematically lossless, which would make the file larger, not smaller. The audio is copied as it is.

The finished file gets the name you asked for, and the render stays beside it as `<name>-detent-render.mp4`. The MCP tools `render_timeline`, `make_shorts` and `make_narrated_short` do the same.

This takes minutes, so previews, `--quality draft` and `--max-size-mb` renders are left as they are. Use `--no-finish` (`"finish": false` over MCP) while you are still changing an edit, or set `DETENT_FINISH=0` to turn it off everywhere. If a step cannot run, you keep the normal render and detent says why.

### Upscale any other video

```bash
detent upscale short.mp4
```

This writes `short-2x.mp4` beside the original, so 1080x1920 becomes 2160x3840. `--scale 3` or `4` goes further, up to 8192 pixels on the long side. It needs [Video2X](INSTALL.md#upscaling-optional), which is a separate program.

| `--model` | For | 1080x1920 to 2160x3840 on an RTX 5060 Ti |
|---|---|---|
| `animation` (default) | Games, anime, screen recordings, burned-in captions | about 4 frames per second |
| `fast` | The same, when time matters more than detail | about 15 frames per second |
| `footage` | Camera footage | well under 1 frame per second; try it on a few seconds first |

Only the picture goes through Video2X. detent copies the audio from the original without re-encoding it, keeps the colour tags, and adds a few spare frames at the end that it trims afterwards, because Video2X can lose the last ones. The result is only written when it has the same number of frames as the original. HDR video is refused, since Video2X would flatten it.

Upscaling sharpens edges; it cannot bring back detail that was never recorded, and it can smooth fine texture. Watch the result before you post it.

## YouTube research

Needs [yt-dlp](INSTALL.md#youtube-research-optional). Every command takes `--json`. Channels are an `@handle`, a `UC...` id or a channel link; videos are an id or a `youtube.com` / `youtu.be` link, with or without `https://`.

```sh
detent research keyword "minecraft redstone" "minecraft farm" --channel @you
detent research keyword "minecraft redstone" --expand   # also "minecraft redstone a" to "z"
detent research niche @one @two @three -n 30 --track
detent research channel @one -n 20
detent research audience https://www.youtube.com/watch?v=ID
detent research video https://www.youtube.com/watch?v=ID
```

**Keyword.** Compare two to five phrases at once. You get the videos that rank, this month's new ones, YouTube's suggestions, Google Trends interest, rising searches, the position of your channel and a list of tags that fits YouTube's 500 characters. The scores (0-100):

- **Demand:** the median views per day of the ranking videos, on a log scale. 10 a day is 21, 1,000 is 60, 100,000 is 100.
- **Search interest:** Google Trends' average for YouTube searches over 90 days. 100 is the most searched phrase of the same command, so it needs at least two phrases.
- **Competition:** 40% is the share of ranking videos with every word of the phrase in the title, 30% their median views on a log scale, 30% the share from channels with 100,000 subscribers or more.
- **Opportunity:** 50% demand, 20% search interest and 30% of what competition leaves. Without Google Trends it is 60% demand and 40% of what competition leaves.

**Niche.** Each video is measured against its own channel's median, so small and big channels count the same. A title word must be used by three videos and, with several channels, by two of them. The patterns show what went together with more views, not what caused them.

**Tracking.** `--track` saves today's views in `.detent/views.jsonl` in your home folder (`DETENT_RESEARCH_DIR` changes the folder) and shows what each video gained since the last tracked run at least an hour earlier.

What to keep in mind: YouTube does not publish search volume, so the scores only compare phrases with each other. Search results show rounded views and ages, and can differ for each viewer. A channel's `outlier` is a video's views divided by the median of its uploads that are at least two days old.

Only public data is read, a few requests at a time, without a sign-in or your browser's cookies. YouTube's Shorts search and Google Trends have no official free API; they can change or refuse requests at any time, and the result then says what is missing.
