# detent vs. hosted clipping tools

An honest comparison with OpusClip, Submagic, Vizard, Descript and CapCut, as of December 2026. Their feature lists change often and most public comparisons are written by one of the vendors, so treat the "them" column as approximate.

## Where detent is already ahead

| | detent | Hosted tools |
|---|---|---|
| Who picks the clip | Your AI assistant reads the transcript and the ranked `find_moments`, and picks by meaning. It can follow a brief ("the part where he admits he was wrong") | A fixed "virality score" (hook, flow, value, trend). Reviewers call it inconsistent and discard a large share of clips |
| Cut precision | Frame-exact, snapped into breath valleys, never inside a word, scene-flash guard, automatic J/L cuts, 15-25 ms equal-power crossfades. Verified by invariants on every solve | Cuts on transcript timestamps; jump cuts and clipped first syllables are common |
| Privacy and cost | Runs locally. No upload, no per-minute credits, no watermark | Upload required; minutes and features gated by plan |
| Scriptable | CLI and MCP server; strict JSON schema with JSON-pointer errors | Web UI, partial APIs |
| Campaign compliance | `check_campaign` checks captions, hashtags, banned words, music and footage source | None |
| Lag and freeze removal | Detects stream stalls three ways and cuts them out | None |
| Thumbnails | `make_thumbnail`: picks the sharpest expressive frame with a big face, crops toward it and draws bold text beside it, with variants for A/B tests | Mostly separate tools; clippers export a cover frame at best |
| Self-review | `inspect_video` lets the assistant look at its own render, and `review_render` checks it for black frames, silent gaps, A/V drift and texts over the captions, so it is fixed before it says it's done | Not applicable |
| Batch output | `make_shorts` makes several finished shorts in one call, each with its framing chosen from the footage, a cover and a contact sheet; one bad short doesn't stop the batch | Batch clipping is their core feature; detent now matches it locally |
| Brand kits | `detent brand` / `brand_kit`: a saved look applied with `--brand` / `brand`; checked when saved | Brand kits behind paid plans |
| Emoji captions | 80 Twemoji stickers drawn into the frame (same on every machine), chosen from the words the assistant emphasises, with optional pop or ding | Auto emoji (Submagic), usually from a fixed keyword list |

## Where they are still better, and what to do about it

Ordered by how much each gap costs a new user.

1. **Setup.** They open in a browser. detent installs with one command, offers to install FFmpeg with the system package manager, downloads its speech model on first use, and `detent doctor` says what is missing. Each release now builds a Homebrew formula and winget manifests, both depending on FFmpeg, and the release workflow signs and notarizes the macOS binary and signs the Windows one when signing certificates are added as repository secrets.
   *Still open:* signing needs an Apple Developer ID and a Windows code-signing certificate (until then the binaries are unsigned and macOS and Windows may warn on first run); the formula needs a tap repository (`TYFALY/homebrew-detent`) to be `brew install`-able, and the generated winget manifests (which pull in `Gyan.FFmpeg`) must be submitted to `microsoft/winget-pkgs` before `winget install TYFALY.detent` works.
2. **Transcription quality.** `model_size` / `--model-size` picks `tiny` to `large-turbo` (whisper large-v3-turbo) and downloads it on demand. The macOS release transcribes on the GPU (Metal), and `whisper-cuda` and `whisper-vulkan` builds exist for NVIDIA and other GPUs.
   Linux x64 and Windows x64 also get NVIDIA (CUDA) builds, which the installers choose only when the CUDA 12 runtime is present and the binary starts.
   *Still open:* the GPU builds have not been tested on GPU hardware; the CUDA, Intel Mac and Windows ARM64 builds are new in the release workflow and are allowed to fail without blocking a release, so check the first tagged release for them.
3. **AI visuals.** `fetch_broll` / `detent broll` downloads stock videos or photos from Pexels or Pixabay (free API key) for `inserts`, and `make_shorts` takes `broll: [{query, at_ms}]` per short, so your assistant picks the word to illustrate and the search, and the cutaway is downloaded and placed in the same call.
   *Still open:* generated images (hosted tools call image models); that needs an image-generation service and its key.
4. **Captions.** Emoji stickers with four animations (`Pop`, `Bounce`, `Wiggle`, `Float`), per-word pop and ding, custom fonts and highlight colours are in. Submagic's sticker library (animated GIFs and illustrations beyond emoji) is not.
5. **Translation and dubbing** (Descript, CapCut). `caption_lines` takes translated lines at source times, so your assistant can caption a clip in another language. Dubbed voices are out of scope for a local engine.
6. **Voice cleanup** (Descript Studio Sound). `VoiceClean` removes steady noise with `afftdn` set from the file's measured noise floor; `VoiceStudio` adds RNNoise (a small neural denoiser, the one OBS uses) and an expander that lowers room echo between words. Measured on a test clip with pink noise, room echo and keyboard clicks, the gap between speech and the noise floor went from 29.8 dB (untouched) to 35.1 dB (`VoiceClean`) and 38.3 dB (`VoiceStudio`); on steady hiss alone, 33.8 dB to 36.2 dB and 52.4 dB. RNNoise also colours the voice a little, so it is the choice for bad audio, not for clean audio.
   *Still open:* Studio Sound rebuilds the voice with a generative model (removing echo inside words, not just between them, and evening out the mic sound); a local model of that quality would be a large download.
7. **Layouts.** `SpeakerFollow` cuts between faces and `SplitStack` stacks two or three people from a wide shot. Four or more people, and people filmed by separate cameras in separate files, are not stacked.
8. **Publishing and scheduling.** Out of scope; leave it to the platforms or to automation tools.

## Added in the latest round

- Narrated shorts: `detent narrate` / `make_narrated_short` edits a voiceover over trailers, gameplay or images, the format faceless channels cut by hand. Shots start on words and stay inside one camera shot of the source; pauses over 120 ms are shortened; a clean voiceover gets only a low cut and light compression, noise removal runs only on a noisy one; zooms, recorded effects and shakes are planned from a seed so they vary like a hand edit; the music bed is set to a measured gap under the voice; the last frame loops into the first; `check_edit` flags metronomic cuts, strict zoom alternation and effects on every cut. Tested by remaking a published 25 s Short from its plan: same shots, captions and loop, bed at 14.0 dB, -14.0 LUFS, QA clean, in 74 s.

## Added in the round before that

- Release builds for Intel Macs, Windows on ARM and NVIDIA GPUs (CUDA, Linux and Windows x64). The new targets may fail without blocking a release. The installers pick the CUDA build only when the CUDA 12 runtime is present and the binary starts.
- `VoiceStudio`: RNNoise neural denoise plus an expander for room echo between words. `VoiceClean` now sets its denoiser from the noise floor measured while indexing (on a noisy test clip: speech-to-noise gap 27.9 dB before, 35.1 dB after).
- `SplitStack` with three people, and captions moved onto the divider for two people. Before this, they covered the bottom face.
- Animated emoji: `emoji_motion` `Pop`, `Bounce`, `Wiggle`, `Float`.
- `make_shorts` B-roll: `broll: [{query | path, at_ms}]` per short, downloaded and cut in during the same call.

## Added two rounds before

- Speech model sizes on demand, up to large-v3-turbo; GPU (Metal, CUDA, Vulkan) whisper builds, with Metal in the macOS release.
- `VoiceClean` audio mix.
- Emoji captions: 80 Twemoji SVGs embedded and rasterised with `resvg` at render time, `emoji_words` overrides, `emoji_sfx` and `keyword_sfx` with a new `Ding` sound; caption `font` and `highlight_color`.
- `caption_lines`: your own (for example translated) caption track, mapped through cuts and speed changes.
- `SplitStack` layout for two-person podcasts.
- `fetch_broll` / `detent broll` (Pexels, Pixabay).
- Brand kits: `brand_kit` / `detent brand`, `brand` on `solve_and_validate_edl` and `make_shorts`.
- Install: FFmpeg offered by both installers; Homebrew formula, winget manifests and optional code signing in the release workflow.

## Added three rounds before

- One-step install: `install.sh` / `install.ps1` download a release archive and verify its SHA-256; `.github/workflows/release.yml` builds Linux x64/ARM64, macOS ARM64 and Windows x64 with whisper built in on every `v*` tag.
- Automatic speech model: the first index without a transcript downloads `ggml-base.en.bin` (or `ggml-base.bin`), checks the file's GGML header and size, and caches it.
- `detent doctor`: checks FFmpeg, libass, encoders, speech recognition and the face detector, and prints the fix for each problem.
- `SpeakerFollow`: crops on whoever is talking in a multi-person shot, using per-face mouth movement recorded while indexing.
- `make_shorts` / `detent shorts`: a batch of finished shorts with one house style and footage-aware framing.
- Fix: a two-person wide shot (small faces) was classified as a facecam inset, so the crop stopped following anyone.

- `make_thumbnail` / `detent thumbnail`: frame ranking (face size, vocal reaction, exposure, distance from cuts and freezes), Laplacian sharpness, face-aware crop, text on the empty side, accent highlights, `Stroke` or `Boxed` text, 16:9, 9:16 and 1:1, up to 4 variants, plus `alternatives` to re-run with `at_ms`.
- `inspect_video`: the assistant sees its rendered output.
- `tighten.remove_fillers`: cuts um/uh/er/hmm without clipping real words, including fillers that open a clip.
- Fixes: texts and inserts now follow their moment when dead air is cut before them (they used to drift late by the length of the removed pauses); a second edit of the same file no longer overwrites the first edit's timeline over MCP; a requested `SpringPunchIn` lands on the clip's strongest emphasis instead of doing nothing when no file-level top peak falls inside the clip.

## Sources

- [OpusClip](https://www.opus.pro/home), [BIGVU: OpusClip tested 2026](https://bigvu.tv/blog/opus-clip-tested-2026-where-ai-wins-40-percent-discard/), [Castmagic review](https://www.castmagic.io/software-reviews/opus-clip)
- [Ngram: Submagic vs Vizard](https://www.ngram.com/blog/submagic-vs-vizard), [BlitzCut: Submagic vs BlitzCut](https://blitzcutai.com/blog/submagic-vs-blitzcut), [Submagic: Descript alternative](https://submagic.co/alternatives/descript)
