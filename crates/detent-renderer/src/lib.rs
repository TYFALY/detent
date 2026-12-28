//! # detent-renderer
//!
//! Deterministic execution of a [`detent_core::ResolvedTimeline`]:
//!
//! * [`graph`] compiles segments, camera paths, micro-crossfades and captions
//!   into an FFmpeg filtergraph (pure function, unit-tested).
//! * [`encoder`] discovers working hardware encoders (`h264_nvenc`,
//!   `h264_videotoolbox`, `h264_vaapi`) with a real test encode and falls
//!   back to `libx264`.
//! * [`exec`] runs FFmpeg, streams progress and reports throughput, with a
//!   keyframe-aligned stream-copy preview path.
//! * [`narrate`] renders voiceover-driven shorts cut on the words.
//! * [`review`] checks a finished render for black stretches, silent gaps,
//!   A/V drift, a wrong length and texts drawn over each other.
//! * [`finish`] is the last step of a final render: 4K, then compression
//!   without visible loss.
//! * [`upscale`] enlarges a finished render 2-4x with Video2X, run as a
//!   separate program.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![warn(missing_docs)]

pub mod emoji;
pub mod encoder;
pub mod error;
pub mod exec;
pub mod expr;
pub mod finish;
pub mod graph;
pub mod narrate;
pub mod review;
pub mod thumbnail;
pub mod upscale;

pub use encoder::{Encoder, EncoderChoice, FfmpegInfo, Quality, Tools};
pub use error::{RenderError, Result};
pub use exec::{
    Progress, RenderMetrics, RenderMode, RenderOptions, Renderer, capped_video_kbps, copy_eligible,
    has_burned_text,
};
