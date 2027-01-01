# Install

## Prebuilt binaries

> No release is published yet, so the two install scripts below have nothing to download. Until the first one, install [from source](#from-source).

Prebuilt binaries for Linux (x64, ARM64), macOS (Apple Silicon and Intel) and Windows (x64, ARM64) come with speech recognition built in. On Linux and macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/TYFALY/detent/main/install.sh | sh
```

On Windows (PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/TYFALY/detent/main/install.ps1 | iex"
```

The scripts check the release's SHA-256 before installing. detent also needs FFmpeg: when it is missing, the scripts offer to install it with your package manager (Homebrew, apt, dnf, pacman, zypper, apk or winget); `DETENT_INSTALL_FFMPEG=1` says yes without asking and `0` skips the question. Each tagged release also carries a Homebrew formula (`detent.rb`) and winget manifests (`TYFALY.detent*.yaml`), both of which pull in FFmpeg, ready to publish to a tap and to `winget-pkgs`. Then check the machine:

```bash
detent doctor
```

```text
[ok  ] ffmpeg: version 6
[ok  ] H.264 encoders: libx264
[ok  ] ffprobe: found
[ok  ] captions: libass (ass filter) available
[ok  ] speech: built in; the model (~150 MB) downloads to ~/.cache/detent/models on the first index
[ok  ] face detector: built in
```

The first `detent index` (or `index_media`) without a transcript downloads whisper.cpp's `ggml-base.en.bin` (or the multilingual `ggml-base.bin` when `language` isn't English) into the cache folder and reuses it after that. `DETENT_WHISPER_MODEL` picks another model, `DETENT_MODEL_DIR` moves the cache, and `DETENT_AUTO_MODEL=0` turns the download off.

For better words, pick a bigger model: `detent index talk.mp4 --model-size large-turbo` (or `model_size` on `index_media`, or `DETENT_WHISPER_SIZE` for every run). The sizes are `tiny` (~75 MB), `base` (~150 MB, the default), `small` (~470 MB), `medium` (~1.5 GB) and `large-turbo` (whisper large-v3-turbo, quantised to ~550 MB: close to large-v3 accuracy at a fraction of the cost). Each downloads once.

The Apple Silicon release runs speech on the GPU through Metal. On Linux x64 and Windows x64 with an NVIDIA card, the installers pick the CUDA build when the driver and the CUDA 12 runtime (cudart and cuBLAS, from the CUDA toolkit) are installed, check that it starts, and otherwise install the standard build; `DETENT_GPU=cuda` or `cpu` overrides the choice. On Windows on ARM, the installer falls back to the x64 build (run under emulation) if a release has no ARM64 build. From source, build with `--features whisper-metal`, `whisper-cuda` (NVIDIA, needs the CUDA toolkit) or `whisper-vulkan` instead of `whisper`; `DETENT_WHISPER_GPU=0` forces the CPU.

## From source

Requires Rust ≥ 1.91 and FFmpeg/ffprobe on `PATH` (or set `DETENT_FFMPEG` / `DETENT_FFPROBE`). For built-in speech recognition, add `--features whisper` (needs CMake, a C++ compiler and libclang):

```bash
cargo install --path crates/detent-cli --features whisper
```

## Without ML models

Everything below is pure Rust plus FFmpeg. Subject framing uses the built-in face detector (the 1.2 MB UltraFace model is compiled into the binary and run by [tract](https://github.com/sonos/tract), so there is nothing to download), and word timings come from a transcript you import.

```bash
cargo install --path crates/detent-cli
```

```bash
detent index talk.mp4 --transcript talk.words.json
```

```bash
detent solve talk.mp4.detent/index.json examples/edl.json
```

```bash
detent render talk.mp4.detent/timeline.json -o short.mp4 --preview
```

`detent index` writes `index.json` and `grid.jpg` into `talk.mp4.detent/`. The transcript can be detent's own `[{word,start_ms,end_ms,confidence}]` JSON or the WhisperX / faster-whisper `segments[].words[]` layout. Words WhisperX could not align (it leaves `start` and `end` off numerals such as "2014") are placed in the gap between their neighbours with confidence 0 instead of failing the import. A transcript is optional, but strongly recommended, because the solver protects words. The index records the source as an absolute path. In a hand-edited timeline, relative source, insert, music and logo paths are resolved against the directory you run `detent render` from.

## With local ML models (no C++ toolchain needed)

1. **Speech.** Release binaries and `--features whisper` builds transcribe on their own (see [Prebuilt binaries](#prebuilt-binaries)). Otherwise download a prebuilt `whisper-cli` from the [whisper.cpp releases](https://github.com/ggml-org/whisper.cpp/releases); with `whisper-cli` on `PATH` the model is downloaded for you, or set `DETENT_WHISPER_MODEL` to a ggml model you already have.
2. **Faces (optional).** Faces are detected out of the box. To run the same model through ONNX Runtime instead (for example with a GPU provider), build with `--features onnx` and download [ONNX Runtime](https://github.com/microsoft/onnxruntime/releases) 1.24+ and `version-RFB-320.onnx`.
3. Point detent at them:

```bash
export DETENT_WHISPER_CLI=/path/to/whisper-cli DETENT_WHISPER_MODEL=/path/to/ggml-base.en.bin
```

```bash
export ORT_DYLIB_PATH=/path/to/libonnxruntime.so DETENT_FACE_MODEL=/path/to/version-RFB-320.onnx
```

```bash
detent index talk.mp4
```

The same variables configure the MCP server. With CMake, a C++ compiler and libclang, `--features whisper` links whisper.cpp natively instead of using the subprocess. This works on Linux, macOS, Windows MSVC and Windows MinGW; the MinGW fixes live in [`vendor/`](../vendor/README.md).

`detent solve` prints every cut it resolved, every automatic adjustment, and every request it could not honour. Here is real output from the edit described in [Real-footage results](ARCHITECTURE.md#real-footage-results):

```text
solved 5 clip(s) → 1080x1920@60.000 (45.18s), 7 adjustment(s)
  clip 0: requested 60-15240 ms → video 50-15183 ms (frames 3-911), at 0 ms
  clip 1: requested 16603-22376 ms → video 16550-22383 ms (frames 993-1343), at 15133 ms
  clip 2: requested 47538-56707 ms → video 47533-56717 ms (frames 2852-3403), at 20967 ms
  clip 3: requested 78378-86663 ms → video 78383-86667 ms (frames 4703-5200), at 30150 ms
  clip 4: requested 99012-105784 ms → video 99017-105767 ms (frames 5941-6346), at 38433 ms
  [warn] jl_downgraded: AutoJCut after clip 0 downgraded to Hard: speech is continuous on both sides of the splice (no speech-free 150-200 ms window); a micro-crossfade is still applied
```

`detent schema edl` prints the JSON Schema the model is held to.

## Upscaling (optional)

detent turns final renders into 4K, and runs `detent upscale`, with [Video2X](https://github.com/k4yt3x/video2x), a separate AGPL-3.0 program that detent neither bundles nor downloads. Install it from its [releases](https://github.com/k4yt3x/video2x/releases): an installer for Windows, an AppImage or package for Linux. There is no macOS build. It needs a GPU with Vulkan.

detent looks for `video2x` on `PATH`, then in the folders the Windows installer uses. Anywhere else, or for the AppImage, set `DETENT_VIDEO2X` to the program:

```bash
export DETENT_VIDEO2X=/path/to/Video2X-x86_64.AppImage
```

`detent doctor` prints the version it found. Tested with Video2X 6.4.0 on Windows.

## Feature flags (`detent-indexer`)

| Feature | Default | Effect |
|---|---|---|
| `dsp` | yes | Pure-Rust audio analysis |
| `ffmpeg-cli` | yes | Streaming decoders over an `ffmpeg` child process |
| `whisper` | no | Native `whisper-rs` (whisper.cpp) ASR, streamed in ≤ 28 s windows cut at the quietest point. Without it, `--whisper-model` runs a prebuilt `whisper-cli` subprocess instead |
| `faces` | yes | Built-in face detection: the UltraFace RFB-320 model (MIT, 1.2 MB) is embedded and run by the pure-Rust `tract` engine at ~25 ms per frame. Frames are letterboxed (no distortion), deduplicated with NMS, and one primary face is followed with hysteresis so the camera does not hop between people. A new face must be seen in two scans in a row before the camera moves to it, a missed face holds the framing for 1.5 s, and with nobody in shot the motion-saliency tracker takes over. Set `DETENT_SUBJECTS=saliency` to use the heuristic alone |
| `onnx` | no | The same UltraFace pipeline through `ort`, with ONNX Runtime loaded at run time (`ORT_DYLIB_PATH`). Set `DETENT_FACE_MODEL=version-RFB-320.onnx` to use it |
| `whisper-metal` / `whisper-cuda` / `whisper-vulkan` | no | `whisper` with whisper.cpp's GPU backend (Apple Metal, NVIDIA CUDA or Vulkan). The same features exist on `detent-cli` and `detent-mcp`. `DETENT_WHISPER_GPU=0` falls back to the CPU at run time |

## YouTube research (optional)

`detent research` and the five research tools use [yt-dlp](https://github.com/yt-dlp/yt-dlp/wiki/Installation), which is free: `winget install yt-dlp.yt-dlp` on Windows, `brew install yt-dlp` on macOS. Set `DETENT_YT_DLP` if it is not on your PATH. No API key or account is needed.
