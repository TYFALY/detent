# detent vs. hosted clipping tools

An honest comparison with OpusClip, Submagic, Vizard, Descript and CapCut, as of December 2026. Their feature lists change often and most public comparisons are written by one of the vendors, so treat the "them" column as approximate.

## Where detent is already ahead

| | detent | Hosted tools |
|---|---|---|
| Who picks the clip | Claude reads the transcript and the ranked `find_moments`, and picks by meaning. It can follow a brief ("the part where he admits he was wrong") | A fixed "virality score" (hook, flow, value, trend). Reviewers call it inconsistent and discard a large share of clips |
| Cut precision | Frame-exact, snapped into breath valleys, never inside a word, scene-flash guard, automatic J/L cuts, 15-25 ms equal-power crossfades. Verified by invariants on every solve | Cuts on transcript timestamps; jump cuts and clipped first syllables are common |
| Privacy and cost | Runs locally. No upload, no per-minute credits, no watermark | Upload required; minutes and features gated by plan |
| Scriptable | CLI and MCP server; strict JSON schema with JSON-pointer errors | Web UI, partial APIs |
| Campaign compliance | `check_campaign` checks captions, hashtags, banned words, music and footage source | None |
| Lag and freeze removal | Detects stream stalls three ways and cuts them out | None |
| Thumbnails | `make_thumbnail`: picks the sharpest expressive frame with a big face, crops toward it and draws bold text beside it, with variants for A/B tests | Mostly separate tools; clippers export a cover frame at best |
| Self-review | `inspect_video` lets Claude look at its own render and fix it before saying it's done | Not applicable |

## Where they are still better, and what to do about it

Ordered by how much each gap costs a new user.

1. **Setup.** They open in a browser. detent needs Rust, FFmpeg and a whisper model.
   *Fix:* publish prebuilt release binaries (the CI already builds Linux, macOS and Windows), a Homebrew formula and a one-line installer. Download `ggml-base.en.bin` on first run when no transcript or model is given.
2. **Transcription is automatic.** detent without a transcript only sees pauses.
   *Fix:* bundle whisper (the `whisper` feature already links it natively) and download the model on first use, so `index_media` always gets words.
3. **Stock B-roll and AI visuals.** OpusClip and Submagic fill B-roll spots from stock libraries. detent's `inserts` need files the user supplies.
   *Fix:* an optional `fetch_broll(query)` tool backed by Pexels or Pixabay (needs an API key), returning local files for `inserts`.
4. **Active-speaker switching for podcasts.** Hosted tools cut the 9:16 crop between speakers.
   *Fix:* detent already tracks per-face mouth movement (`lips_still_ms`). Expose a `SpeakerFollow` motion preset that targets the face whose mouth is moving, with the existing spring and hysteresis.
5. **Caption extras.** Auto emoji, animated stickers and per-word sound effects (Submagic).
   *Fix:* an `emoji` caption option mapping keywords to emoji (rendered with an emoji font through libass), plus SFX on `word_colors` words.
6. **Translation and dubbing** (Descript, CapCut). Out of scope for a local engine, but captions in a second language are reachable: let Claude translate the caption blocks and pass them back as a caption track.
7. **Voice cleanup** (Descript Studio Sound). `VoiceForward` is compression and loudness only.
   *Fix:* add FFmpeg's `arnndn` (RNNoise) denoise as `audio_mix: VoiceClean`.
8. **Brand kits and templates.** Save a named set of caption style, colours, logo and output settings, and apply it to any EDL.
9. **Publishing and scheduling.** Out of scope; leave it to the platforms or to automation tools.

## Added in this round

- `make_thumbnail` / `detent thumbnail`: frame ranking (face size, vocal reaction, exposure, distance from cuts and freezes), Laplacian sharpness, face-aware crop, text on the empty side, accent highlights, `Stroke` or `Boxed` text, 16:9, 9:16 and 1:1, up to 4 variants, plus `alternatives` to re-run with `at_ms`.
- `inspect_video`: Claude sees its rendered output.
- `tighten.remove_fillers`: cuts um/uh/er/hmm without clipping real words, including fillers that open a clip.
- Fixes: texts and inserts now follow their moment when dead air is cut before them (they used to drift late by the length of the removed pauses); a second edit of the same file no longer overwrites the first edit's timeline over MCP; a requested `SpringPunchIn` lands on the clip's strongest emphasis instead of doing nothing when no file-level top peak falls inside the clip.

## Sources

- [OpusClip](https://www.opus.pro/home), [BIGVU: OpusClip tested 2026](https://bigvu.tv/blog/opus-clip-tested-2026-where-ai-wins-40-percent-discard/), [Castmagic review](https://www.castmagic.io/software-reviews/opus-clip)
- [Ngram: Submagic vs Vizard](https://www.ngram.com/blog/submagic-vs-vizard), [BlitzCut: Submagic vs BlitzCut](https://blitzcutai.com/blog/submagic-vs-blitzcut), [Submagic: Descript alternative](https://submagic.co/alternatives/descript)
