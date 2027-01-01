# detent

[![CI](https://github.com/TYFALY/detent/actions/workflows/ci.yml/badge.svg)](https://github.com/TYFALY/detent/actions/workflows/ci.yml)

detent cuts long recordings into vertical shorts. You say roughly which parts to keep, or let an AI assistant pick them over MCP. detent works out the exact cut points so that none of them lands in the middle of a word, then does the cropping, captions and sound. It's written in Rust and runs on your own computer with FFmpeg.

![Left: a 31-second recording and its waveform, with the kept parts in white. Right: the finished vertical short](docs/assets/demo-cut.webp)

On the left is a 31-second recording, with the parts that were kept in white. On the right is the 9.9-second short detent made from it, using [this edit file](examples/black-hole.json).

It also works from a voiceover. You list which clip starts on which word, and it does the rest ([the plan for this one](examples/narrate.json)):

![Left: five clips and a voiceover, with a line where each shot starts. Right: the narrated vertical short](docs/assets/demo-narrate.webp)

<sub>The space scenes are shaders and the voice is text-to-speech, so there is nothing copyrighted in the demos.</sub>

## What it does

| | |
|---|---|
| Finding clips | Ranks the best moments of a long recording by hook, vocal energy and payoff, and gives its reasons |
| Cutting | Lands cuts in pauses, removes dead air and "um", overlaps sound across cuts, and avoids flash frames |
| Framing | Follows the face, switches to whoever is talking, stacks two or three people, or blurs the sides for gameplay |
| Captions | Five styles, colored keywords, animated emoji, your own font, or lines you translated |
| Sound | Cleans noise and room echo, levels the voice to -14 LUFS, and ducks music under it |
| Output | Makes covers and thumbnails, applies your brand kit, fits an upload size, and makes several shorts in one run |
| 4K, compressed output | Final videos are turned into 4K with [Video2X](https://github.com/k4yt3x/video2x) (installed separately), then compressed without visible loss |
| Checking | Looks for black frames, silent gaps, audio drift and covered captions before you post |

![The five caption styles: BoldPop, Karaoke, WordBounce, WordPunch and Minimal](docs/assets/captions.webp)

Every feature and its options: [docs/GUIDE.md](docs/GUIDE.md).

## Quick start

You need [Rust 1.91+](https://rustup.rs) and [FFmpeg](https://ffmpeg.org/download.html).

```bash
cargo install --locked --git https://github.com/TYFALY/detent detent-cli --features whisper
```

`--features whisper` builds in speech recognition and needs CMake, a C++ compiler and libclang. Leave it out if you already have [transcripts with word times](docs/INSTALL.md#without-ml-models). Then check your machine:

```bash
detent doctor
```

### With your AI assistant

detent is a standard [MCP](https://modelcontextprotocol.io) server, so any MCP client can run `detent mcp`. [Connect yours](docs/MCP.md#connect-it), then ask:

> Find the best 45 seconds in podcast.mp4 and make it a vertical short.

### From the command line

```bash
detent index podcast.mp4
detent moments podcast.mp4.detent/index.json
detent shorts podcast.mp4.detent/index.json --count 3
```

This indexes the recording, lists its best moments, and makes three finished shorts.

## How cuts are placed

The times in an edit file only need to be roughly right. Here the edit asked for a cut inside "If" and another inside "the" (red). detent moved both into the pauses next to them (green):

![Waveform with the requested cuts inside two words and the placed cuts in the pauses beside them](docs/assets/cut-points.svg)

Every change like this is reported. The same input always gives the same edit, and an edit that breaks a rule is rejected before anything is rendered. The math is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Speed

| | |
|---|---|
| Index a 10-minute 1080p video | 11.3 s (53x realtime) |
| Solve a 4-clip edit | 89 µs |
| Render 60 s of 1080x1920 on an RTX 5060 Ti | 7.9x realtime |
| The same render on the CPU | 5.2x realtime |

How these were measured: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

detent only goes online to download the speech model once, and when you ask it for stock B-roll. Your footage is never uploaded.

## Documentation

| | |
|---|---|
| [Install](docs/INSTALL.md) | From source, speech models, GPU builds, feature flags |
| [Guide](docs/GUIDE.md) | Every feature, with commands |
| [MCP and edit format](docs/MCP.md) | The 19 tools and the JSON your assistant writes |
| [Architecture](docs/ARCHITECTURE.md) | How the solver works, edge cases, limitations |
| [Benchmarks and tests](docs/BENCHMARKS.md) | Numbers, and how to reproduce them |
| [Comparison](docs/COMPARISON.md) | Against OpusClip, Submagic, Vizard, Descript and CapCut, including where they are better |

## Contributing

If a cut comes out wrong, please open an issue with the edit file and the index. See [CONTRIBUTING.md](CONTRIBUTING.md) for the setup, and [SECURITY.md](SECURITY.md) to report a vulnerability privately. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

MIT. The emoji are [Twemoji](https://github.com/jdecked/twemoji) by Twitter, Inc. and contributors, used under [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/) ([details](crates/detent-renderer/assets/emoji/README.md)). The `VoiceStudio` noise model is `beguiling-drafter` from [GregorR/rnnoise-models](https://github.com/GregorR/rnnoise-models), which its author states is not subject to copyright ([details](crates/detent-renderer/assets/rnnoise/README.md)).
