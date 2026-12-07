//! Virtual camera: turns a semantic [`MotionPreset`] into per-frame crop
//! windows, then compresses them into a minimal piecewise-linear path.
//!
//! Pipeline per clip:
//! 1. Build *target* trajectories for centre (`cx`, `cy`, normalised) and
//!    zoom (`z >= 1`) from subject boxes and vocal excitement peaks.
//! 2. Clamp centre targets to the region where a `z = 1` window fits. Since
//!    a spring from rest stays inside the hull of its targets (see
//!    [`crate::spring`]) and `z >= 1` only widens the feasible region, the
//!    solved window is inside the frame by construction.
//! 3. Integrate each channel with an exact critically damped spring.
//! 4. Compress with Ramer–Douglas–Peucker (L∞ error ≤ `tolerance_px`), so the
//!    renderer emits a handful of linear segments instead of one keyframe per
//!    frame.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::edl::{Intensity, MotionPreset};
use crate::index::MediaIndex;
use crate::spring::CriticalSpring;
use crate::time::{FrameRate, US_PER_MS};

/// A crop window in source pixels at a segment-local output time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CropKeyframe {
    /// Segment-local time in microseconds.
    pub t_us: i64,
    /// Left edge (source px, sub-pixel).
    pub x: f64,
    /// Top edge (source px).
    pub y: f64,
    /// Width (source px).
    pub w: f64,
    /// Height (source px).
    pub h: f64,
}

/// Solved camera path for one segment. Values between keyframes are linearly
/// interpolated; after the last keyframe the last value is held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraPath {
    /// Preset that produced the path.
    pub preset: MotionPreset,
    /// Compressed keyframes (at least one).
    pub keyframes: Vec<CropKeyframe>,
    /// Number of per-frame samples before compression.
    pub solved_frames: u32,
    /// Number of punch-in events triggered (SpringPunchIn only).
    pub punch_ins: u32,
    /// The detected subject in this segment is a picture-in-picture inset
    /// (e.g. a facecam over screen content), so it was not tracked.
    #[serde(default)]
    pub subject_inset: bool,
    /// `SpeakerFollow`: speakers shown (first framing plus each cut to
    /// another speaker); 0 when there was no multi-person data.
    #[serde(default)]
    pub speaker_shots: u32,
}

/// A talking face must be seen in this many consecutive scans before the
/// camera cuts to it (a cough or a nod is not a turn).
pub const SPEAKER_CONFIRM_SCANS: usize = 2;
/// Each speaker stays on screen at least this long (ms): faster cutting
/// reads as nervous.
pub const SPEAKER_MIN_SHOT_MS: u64 = 1_500;
/// Two face centres closer than this (fraction of the frame) are the same
/// person between scans.
const SAME_FACE: f64 = 0.08;

/// Who to show, as `(from_ms, centre)` shots in time order, for
/// `[start_ms, end_ms)`. Up to 3 s before `start_ms` is read to know who is
/// already talking when the clip begins. Empty when no scan in range saw two
/// or more faces.
pub fn speaker_shots(
    scans: &[crate::index::FaceScan],
    start_ms: u64,
    end_ms: u64,
) -> Vec<(u64, (f64, f64))> {
    let lo = scans.partition_point(|s| s.t_ms + 3_000 < start_ms);
    let hi = scans.partition_point(|s| s.t_ms < end_ms);
    let window = &scans[lo..hi];
    if !window.iter().any(|s| s.t_ms >= start_ms) {
        return Vec::new();
    }
    let dist = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let biggest = |faces: &mut dyn Iterator<Item = &crate::index::ScanFace>| {
        faces
            .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
            .map(crate::index::ScanFace::center)
    };
    // Every switch, in time order, the first one being the initial framing.
    let mut events: Vec<(u64, (f64, f64))> = Vec::new();
    // (centre, first talking scan time, consecutive scans)
    let mut candidate: Option<((f64, f64), u64, usize)> = None;
    for s in window {
        let Some(&(since, cur)) = events.last() else {
            // First framing: whoever talks, else the biggest face.
            let pick = biggest(&mut s.faces.iter().filter(|f| f.talking))
                .or_else(|| biggest(&mut s.faces.iter()));
            if let Some(c) = pick {
                events.push((s.t_ms, c));
            }
            continue;
        };
        if s.faces
            .iter()
            .any(|f| f.talking && dist(f.center(), cur) < SAME_FACE)
        {
            // The person on screen is still talking.
            candidate = None;
            continue;
        }
        // Silence or a pause keeps the current speaker.
        let Some(c) = biggest(&mut s.faces.iter().filter(|f| f.talking)) else {
            continue;
        };
        candidate = match candidate {
            Some((p, first, n)) if dist(p, c) < SAME_FACE => Some((c, first, n + 1)),
            _ => Some((c, s.t_ms, 1)),
        };
        if let Some((c, first, n)) = candidate
            && n >= SPEAKER_CONFIRM_SCANS
        {
            // Cut where the new speaker started, but never sooner than the
            // minimum shot length after the previous cut.
            let at = first.max(since + SPEAKER_MIN_SHOT_MS);
            if at <= s.t_ms {
                events.push((at, c));
                candidate = None;
            }
        }
    }
    // The clip opens on whoever held the floor at `start_ms`.
    let open = events.partition_point(|e| e.0 <= start_ms);
    let first = open.saturating_sub(1);
    let mut out: Vec<(u64, (f64, f64))> = Vec::new();
    for (k, &(t, c)) in events.iter().enumerate().skip(first) {
        let t = if k == first { start_ms } else { t };
        if out.last().is_none_or(|l| dist(l.1, c) >= SAME_FACE) {
            out.push((t, c));
        }
    }
    out
}

impl CameraPath {
    /// True when the path is a single static window.
    pub fn is_static(&self) -> bool {
        self.keyframes.len() <= 1
    }

    /// Largest zoom factor reached, relative to `base_w`.
    pub fn max_zoom(&self, base_w: f64) -> f64 {
        self.keyframes
            .iter()
            .map(|k| base_w / k.w.max(1e-9))
            .fold(1.0, f64::max)
    }

    /// Window at segment-local time `t_us` (linear interpolation).
    pub fn sample(&self, t_us: i64) -> Option<CropKeyframe> {
        let ks = &self.keyframes;
        let first = *ks.first()?;
        if t_us <= first.t_us {
            return Some(first);
        }
        let i = ks.partition_point(|k| k.t_us <= t_us);
        let a = ks[i - 1];
        let Some(&b) = ks.get(i) else {
            return Some(a);
        };
        let k = (t_us - a.t_us) as f64 / (b.t_us - a.t_us).max(1) as f64;
        let lerp = |p: f64, q: f64| p + (q - p) * k;
        Some(CropKeyframe {
            t_us,
            x: lerp(a.x, b.x),
            y: lerp(a.y, b.y),
            w: lerp(a.w, b.w),
            h: lerp(a.h, b.h),
        })
    }
}

/// Tunables derived from a preset and intensity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraParams {
    /// Spring settle time for centre tracking (s). `None` = static centre.
    pub track_settle_s: Option<f64>,
    /// Spring settle time for zoom (s).
    pub zoom_settle_s: f64,
    /// Baseline zoom.
    pub base_zoom: f64,
    /// Zoom while punched in.
    pub punch_zoom: f64,
    /// How long a punch-in is held after the triggering peak (ms).
    pub punch_hold_ms: u64,
    /// Zoom reached at the end of the clip for `SlowCreep`.
    pub creep_zoom: f64,
}

impl CameraParams {
    /// Parameters for a preset / intensity pair.
    pub fn for_preset(preset: MotionPreset, intensity: Intensity) -> Self {
        let k = match intensity {
            Intensity::Subtle => 0.5,
            Intensity::Medium => 1.0,
            Intensity::Strong => 1.6,
        };
        let base = Self {
            track_settle_s: None,
            zoom_settle_s: 0.6,
            base_zoom: 1.0,
            punch_zoom: 1.0,
            punch_hold_ms: 0,
            creep_zoom: 1.0,
        };
        match preset {
            MotionPreset::None => base,
            MotionPreset::SmoothTrackSubject => Self {
                track_settle_s: Some(1.6 / k),
                base_zoom: 1.0 + 0.04 * k,
                ..base
            },
            MotionPreset::SpringPunchIn => Self {
                track_settle_s: Some(1.2),
                zoom_settle_s: 0.28,
                punch_zoom: 1.0
                    + match intensity {
                        Intensity::Subtle => 0.06,
                        Intensity::Medium => 0.10,
                        Intensity::Strong => 0.15,
                    },
                punch_hold_ms: 1_100,
                ..base
            },
            MotionPreset::SlowCreep => Self {
                track_settle_s: Some(2.5),
                zoom_settle_s: 1.0,
                creep_zoom: 1.0 + 0.08 * k,
                ..base
            },
            // Without speaker data it behaves like SmoothTrackSubject.
            MotionPreset::SpeakerFollow => Self {
                track_settle_s: Some(1.6 / k),
                base_zoom: 1.0 + 0.04 * k,
                ..base
            },
        }
    }
}

/// Geometry of the output window relative to the source frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    /// Source width (px).
    pub src_w: f64,
    /// Source height (px).
    pub src_h: f64,
    /// Output aspect ratio (w / h).
    pub aspect: f64,
}

impl Framing {
    /// Largest window with the output aspect that fits the source (`z = 1`).
    pub fn base_window(&self) -> (f64, f64) {
        if self.src_w / self.src_h > self.aspect {
            (self.src_h * self.aspect, self.src_h)
        } else {
            (self.src_w, self.src_w / self.aspect)
        }
    }

    /// Window for normalised centre `(cx, cy)` and zoom `z`, clamped in-frame.
    pub fn window(&self, cx: f64, cy: f64, z: f64) -> (f64, f64, f64, f64) {
        let (bw, bh) = self.base_window();
        let z = z.max(1.0);
        let (w, h) = (bw / z, bh / z);
        let x = (cx * self.src_w - w / 2.0).clamp(0.0, (self.src_w - w).max(0.0));
        let y = (cy * self.src_h - h / 2.0).clamp(0.0, (self.src_h - h).max(0.0));
        (x, y, w, h)
    }

    /// Clamps a normalised centre so that a `z = 1` window fits.
    pub fn clamp_center(&self, cx: f64, cy: f64) -> (f64, f64) {
        let (bw, bh) = self.base_window();
        let hx = bw / 2.0 / self.src_w;
        let hy = bh / 2.0 / self.src_h;
        (cx.clamp(hx, 1.0 - hx), cy.clamp(hy, 1.0 - hy))
    }
}

/// Inputs for solving one segment.
#[derive(Debug, Clone, Copy)]
pub struct SegmentCamera<'a> {
    /// Media telemetry (subjects, peaks).
    pub index: &'a MediaIndex,
    /// Frame geometry.
    pub framing: Framing,
    /// Preset.
    pub preset: MotionPreset,
    /// Intensity.
    pub intensity: Intensity,
    /// Source time of the segment's first frame (µs).
    pub source_start_us: i64,
    /// Number of output frames in the segment.
    pub frames: u32,
    /// Frame rate.
    pub fps: FrameRate,
    /// Max L∞ error of the compressed path (px).
    pub tolerance_px: f64,
}

/// Solves and compresses the camera path for one segment.
pub fn solve_segment(seg: &SegmentCamera<'_>) -> CameraPath {
    let n = seg.frames.max(1) as usize;
    let p = CameraParams::for_preset(seg.preset, seg.intensity);
    let dt = 1.0 / seg.fps.as_f64();
    let fr = seg.framing;
    let t_ms =
        |k: usize| (seg.source_start_us + seg.fps.frame_to_us(k as i64)) as f64 / US_PER_MS as f64;

    // A tiny "subject" is a facecam inset: tracking it would frame the corner
    // of the screen and discard the content, so hold the centre instead.
    let (seg_start_ms, seg_end_ms) = (t_ms(0), t_ms(n));
    let in_segment: Vec<&crate::index::SubjectBox> = seg
        .index
        .visual
        .subjects
        .iter()
        .filter(|b| (b.t_ms as f64) >= seg_start_ms && (b.t_ms as f64) < seg_end_ms)
        .collect();
    let subject_inset = crate::index::looks_like_inset(&in_segment)
        && !seg
            .index
            .multi_person(seg_start_ms.max(0.0) as u64, seg_end_ms.max(0.0) as u64 + 1);

    // Centre targets.
    let center_at = |k: usize| {
        let (cx, cy) = if subject_inset {
            (0.5, 0.5)
        } else {
            seg.index.subject_center_at(t_ms(k)).unwrap_or((0.5, 0.5))
        };
        fr.clamp_center(cx, cy)
    };
    // SpeakerFollow with two or more faces: a step function of who talks.
    let shots = if seg.preset == MotionPreset::SpeakerFollow && !subject_inset {
        speaker_shots(
            &seg.index.visual.speakers,
            seg_start_ms.max(0.0) as u64,
            seg_end_ms.max(0.0) as u64,
        )
    } else {
        Vec::new()
    };
    let (cx_t, cy_t): (Vec<f64>, Vec<f64>) = if !shots.is_empty() {
        (0..n)
            .map(|k| {
                let t = t_ms(k);
                let i = shots.partition_point(|s| s.0 as f64 <= t).max(1) - 1;
                let (cx, cy) = shots[i].1;
                fr.clamp_center(cx, cy)
            })
            .unzip()
    } else {
        match p.track_settle_s {
            Some(_) => (0..n).map(center_at).unzip(),
            None => {
                let c = center_at(0);
                (vec![c.0; n], vec![c.1; n])
            }
        }
    };

    // Zoom targets.
    let mut punch_ins = 0_u32;
    let z_t: Vec<f64> = match seg.preset {
        MotionPreset::SpringPunchIn => {
            let start_ms = seg.source_start_us as f64 / US_PER_MS as f64;
            let end_ms = t_ms(n);
            // Trigger slightly before the peak so the move lands on the emphasis.
            let lead_ms = 80.0;
            // Only the file's strongest emphasis earns a punch-in: fast,
            // animated speech produces a "peak" every half second.
            let threshold = peak_threshold(&seg.index.audio.peaks, PUNCH_PEAK_PERCENTILE);
            let mut windows: Vec<(f64, f64)> = Vec::new();
            for pk in seg
                .index
                .audio
                .peaks
                .iter()
                .filter(|pk| pk.score >= threshold)
            {
                let t = pk.t_ms as f64 - lead_ms;
                if t < start_ms || t >= end_ms {
                    continue;
                }
                let until = t + p.punch_hold_ms as f64;
                match windows.last_mut() {
                    // Continuing emphasis extends the hold, up to a cap.
                    Some(last) if t <= last.1 => {
                        last.1 = until.min(last.0 + PUNCH_MAX_MS);
                    }
                    // Too soon after the last punch-in: skip, avoid a "breathing" camera.
                    Some(last) if t < last.1 + PUNCH_COOLDOWN_MS => {}
                    _ => windows.push((t, until)),
                }
            }
            // The punch-in was asked for: when no file-level top peak falls in
            // this clip, land it on the clip's own strongest emphasis instead
            // of silently doing nothing.
            if windows.is_empty()
                && let Some(pk) = seg
                    .index
                    .audio
                    .peaks
                    .iter()
                    .filter(|pk| {
                        let t = pk.t_ms as f64 - lead_ms;
                        t >= start_ms && t < end_ms
                    })
                    .max_by(|a, b| a.score.total_cmp(&b.score))
            {
                let t = pk.t_ms as f64 - lead_ms;
                windows.push((t, t + p.punch_hold_ms as f64));
            }
            punch_ins = windows.len() as u32;
            (0..n)
                .map(|k| {
                    let t = t_ms(k);
                    if windows.iter().any(|&(a, b)| t >= a && t < b) {
                        p.punch_zoom
                    } else {
                        p.base_zoom
                    }
                })
                .collect()
        }
        MotionPreset::SlowCreep => (0..n)
            .map(|k| {
                let u = k as f64 / (n.max(2) - 1) as f64;
                p.base_zoom + (p.creep_zoom - p.base_zoom) * u
            })
            .collect(),
        MotionPreset::None | MotionPreset::SmoothTrackSubject | MotionPreset::SpeakerFollow => {
            vec![p.base_zoom; n]
        }
    };

    let track = CriticalSpring::with_settle_time(p.track_settle_s.unwrap_or(1.0));
    let zoom = CriticalSpring::with_settle_time(p.zoom_settle_s);
    // Speaker changes are cuts, not pans: the targets are used as they are.
    let (cx, cy) = if shots.is_empty() {
        (track.simulate(&cx_t, dt), track.simulate(&cy_t, dt))
    } else {
        (cx_t.clone(), cy_t.clone())
    };
    let z = zoom.simulate(&z_t, dt);

    let frames: Vec<CropKeyframe> = (0..n)
        .map(|k| {
            let (x, y, w, h) = fr.window(cx[k], cy[k], z[k]);
            CropKeyframe {
                t_us: seg.fps.frame_to_us(k as i64),
                x,
                y,
                w,
                h,
            }
        })
        .collect();

    CameraPath {
        preset: seg.preset,
        keyframes: compress(&frames, seg.tolerance_px),
        solved_frames: n as u32,
        punch_ins,
        subject_inset,
        speaker_shots: shots.len() as u32,
    }
}

/// Peaks must reach this percentile of the file's peak scores to punch in.
pub const PUNCH_PEAK_PERCENTILE: f64 = 0.85;
/// Minimum gap between the end of one punch-in and the start of the next (ms).
pub const PUNCH_COOLDOWN_MS: f64 = 1_500.0;
/// Longest a single punch-in may be held (ms).
pub const PUNCH_MAX_MS: f64 = 3_000.0;

fn peak_threshold(peaks: &[crate::index::ExcitementPeak], q: f64) -> f32 {
    if peaks.len() < 8 {
        // Too few peaks for statistics: all of them count.
        return f32::NEG_INFINITY;
    }
    let mut s: Vec<f32> = peaks.iter().map(|p| p.score).collect();
    s.sort_by(f32::total_cmp);
    s[((s.len() - 1) as f64 * q).round() as usize]
}

/// Ramer–Douglas–Peucker over time-parameterised keyframes using the L∞
/// distance across `x, y, w, h`. Iterative (explicit stack), O(n log n) typical.
/// A constant path collapses to a single keyframe.
pub fn compress(frames: &[CropKeyframe], tolerance_px: f64) -> Vec<CropKeyframe> {
    let n = frames.len();
    if n <= 2 {
        return dedupe_constant(frames.to_vec());
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0_usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (fa, fb) = (frames[a], frames[b]);
        let span = (fb.t_us - fa.t_us).max(1) as f64;
        let mut worst = (0.0_f64, 0_usize);
        for (i, f) in frames.iter().enumerate().take(b).skip(a + 1) {
            let k = (f.t_us - fa.t_us) as f64 / span;
            let err = [
                (f.x, fa.x, fb.x),
                (f.y, fa.y, fb.y),
                (f.w, fa.w, fb.w),
                (f.h, fa.h, fb.h),
            ]
            .iter()
            .map(|&(v, p, q)| (v - (p + (q - p) * k)).abs())
            .fold(0.0, f64::max);
            if err > worst.0 {
                worst = (err, i);
            }
        }
        if worst.0 > tolerance_px {
            keep[worst.1] = true;
            stack.push((a, worst.1));
            stack.push((worst.1, b));
        }
    }
    let kept = frames
        .iter()
        .zip(&keep)
        .filter_map(|(f, &k)| k.then_some(*f))
        .collect();
    dedupe_constant(kept)
}

/// Drops trailing keyframes identical to their predecessor (holds are implicit).
/// Uses a numerical epsilon, not the RDP tolerance, so the error bound holds.
fn dedupe_constant(mut ks: Vec<CropKeyframe>) -> Vec<CropKeyframe> {
    const TOL: f64 = 1e-9;
    let tol = TOL;
    let same = |a: &CropKeyframe, b: &CropKeyframe| {
        (a.x - b.x).abs() <= tol
            && (a.y - b.y).abs() <= tol
            && (a.w - b.w).abs() <= tol
            && (a.h - b.h).abs() <= tol
    };
    while ks.len() >= 2 && same(&ks[ks.len() - 1], &ks[ks.len() - 2]) {
        ks.pop();
    }
    ks
}

/// Row heights (even pixels, top to bottom) of a `SplitStack` picture
/// `out_h` high with `rows` people; the last row takes the remainder.
pub fn split_rows(out_h: u32, rows: usize) -> Vec<u32> {
    let rows = rows.max(1);
    let base = (out_h / rows as u32) / 2 * 2;
    let mut v = vec![base; rows];
    if let Some(last) = v.last_mut() {
        *last = out_h - base * (rows as u32 - 1);
    }
    v
}

/// `SplitStack`: one static head-and-shoulders crop per person, left to
/// right, for the clip `[start_ms, end_ms)` of an `out_w`×`out_h` output.
/// Three crops when most scans with several faces show three people
/// clearly apart, else two (the leftmost and rightmost face); `None` when
/// fewer than three scans see two people.
pub fn split_crops(
    index: &MediaIndex,
    src_w: f64,
    src_h: f64,
    start_ms: u64,
    end_ms: u64,
    out_w: u32,
    out_h: u32,
) -> Option<Vec<CropKeyframe>> {
    let by_x = |a: &crate::index::ScanFace, b: &crate::index::ScanFace| {
        a.center().0.total_cmp(&b.center().0)
    };
    let mut pairs: Vec<[crate::index::ScanFace; 2]> = Vec::new();
    let mut trios: Vec<[crate::index::ScanFace; 3]> = Vec::new();
    let mut multi = 0_usize;
    for s in index
        .visual
        .speakers
        .iter()
        .filter(|s| s.t_ms >= start_ms && s.t_ms < end_ms && s.faces.len() >= 2)
    {
        multi += 1;
        let mut faces = s.faces.clone();
        faces.sort_by(by_x);
        let (l, r) = (faces[0], faces[faces.len() - 1]);
        let (lx, rx) = (l.center().0, r.center().0);
        if rx - lx >= 0.15 {
            pairs.push([l, r]);
        }
        // The inner face nearest the middle of the outer two.
        let mid = (lx + rx) / 2.0;
        if let Some(m) = faces[1..faces.len() - 1].iter().min_by(|a, b| {
            (a.center().0 - mid)
                .abs()
                .total_cmp(&(b.center().0 - mid).abs())
        }) && m.center().0 - lx >= 0.12
            && rx - m.center().0 >= 0.12
        {
            trios.push([l, *m, r]);
        }
    }
    let people: Vec<Vec<crate::index::ScanFace>> = if trios.len() >= 3 && trios.len() * 2 >= multi {
        (0..3)
            .map(|k| trios.iter().map(|t| t[k]).collect())
            .collect()
    } else if pairs.len() >= 3 {
        (0..2)
            .map(|k| pairs.iter().map(|t| t[k]).collect())
            .collect()
    } else {
        return None;
    };
    let row_h = split_rows(out_h, people.len())[0].max(2);
    let aspect = f64::from(out_w) / f64::from(row_h);
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let crop = |faces: &[crate::index::ScanFace]| {
        let cx = median(faces.iter().map(|f| f.center().0).collect()) * src_w;
        let cy = median(faces.iter().map(|f| f.center().1).collect()) * src_h;
        let fh = median(faces.iter().map(|f| f64::from(f.h)).collect()) * src_h;
        // Head and shoulders: the face is about a third of the window.
        let mut h = (fh * 3.2).clamp(src_h * 0.3, src_h);
        let mut w = h * aspect;
        if w > src_w {
            w = src_w;
            h = w / aspect;
        }
        CropKeyframe {
            t_us: 0,
            x: (cx - w / 2.0).clamp(0.0, src_w - w),
            y: (cy - 0.42 * h).clamp(0.0, src_h - h),
            w,
            h,
        }
    };
    Some(people.iter().map(|p| crop(p)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{
        AudioTelemetry, ExcitementPeak, INDEX_VERSION, SourceInfo, SubjectBox, SubjectSource,
        VideoStreamInfo, VisualTelemetry,
    };
    use proptest::prelude::*;

    fn index_with(subjects: Vec<SubjectBox>, peaks: Vec<ExcitementPeak>) -> MediaIndex {
        MediaIndex {
            version: INDEX_VERSION,
            source: SourceInfo {
                path: "x.mp4".into(),
                duration_ms: 60_000,
                video: Some(VideoStreamInfo {
                    width: 1920,
                    height: 1080,
                    fps: FrameRate::new(30, 1).unwrap(),
                    codec: "h264".into(),
                }),
                audio: None,
            },
            transcript: vec![],
            audio: AudioTelemetry {
                peaks,
                ..AudioTelemetry::default()
            },
            visual: VisualTelemetry {
                subjects,
                ..VisualTelemetry::default()
            },
        }
    }

    fn subject(t_ms: u64, cx: f32) -> SubjectBox {
        SubjectBox {
            t_ms,
            x: cx - 0.1,
            y: 0.3,
            w: 0.2,
            h: 0.3,
            confidence: 0.9,
            source: SubjectSource::Saliency,
        }
    }

    const FRAMING: Framing = Framing {
        src_w: 1920.0,
        src_h: 1080.0,
        aspect: 9.0 / 16.0,
    };

    fn seg<'a>(idx: &'a MediaIndex, preset: MotionPreset, frames: u32) -> SegmentCamera<'a> {
        SegmentCamera {
            index: idx,
            framing: FRAMING,
            preset,
            intensity: Intensity::Medium,
            source_start_us: 0,
            frames,
            fps: FrameRate::new(30, 1).unwrap(),
            tolerance_px: 0.25,
        }
    }

    #[test]
    fn base_window_is_full_height_for_vertical() {
        let (w, h) = FRAMING.base_window();
        assert!((w - 607.5).abs() < 1e-9 && (h - 1080.0).abs() < 1e-9);
    }

    #[test]
    fn static_preset_collapses_to_one_keyframe() {
        let idx = index_with(vec![], vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::None, 300));
        assert_eq!(path.keyframes.len(), 1);
        let k = path.keyframes[0];
        assert!((k.x - (960.0 - 303.75)).abs() < 1e-9);
    }

    #[test]
    fn tracking_follows_subject_smoothly() {
        let idx = index_with(vec![subject(0, 0.3), subject(2_000, 0.7)], vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::SmoothTrackSubject, 180));
        assert!(path.keyframes.len() > 2);
        let start = path.sample(0).unwrap();
        let end = path.sample(5_999_999).unwrap();
        assert!(end.x > start.x + 200.0, "{start:?} -> {end:?}");
        // Compressed path still has bounded error vs. a dense re-solve.
        assert!(path.keyframes.len() < 90);
    }

    #[test]
    fn small_faces_moving_around_a_wide_shot_are_tracked() {
        // Regression (real event interview): three people in a wide shot,
        // faces 6-8% of the frame wide. They are not a facecam.
        let face = |t_ms, x| SubjectBox {
            t_ms,
            x,
            y: 0.28,
            w: 0.065,
            h: 0.18,
            confidence: 0.99,
            source: SubjectSource::Face,
        };
        let boxes: Vec<SubjectBox> = (0..30)
            .map(|k| face(k * 200, if k < 15 { 0.25 } else { 0.8 }))
            .collect();
        let idx = index_with(boxes, vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::SmoothTrackSubject, 180));
        assert!(!path.subject_inset);
        let refs: Vec<&SubjectBox> = idx.visual.subjects.iter().collect();
        assert!(!crate::index::looks_like_inset(&refs));
    }

    #[test]
    fn facecam_inset_is_not_tracked() {
        // Regression (real reaction video): UltraFace found the 5%-wide
        // facecam in the top-left corner; tracking it framed the corner and
        // cropped away the content being discussed.
        let inset = |t_ms| SubjectBox {
            t_ms,
            x: 0.02,
            y: 0.03,
            w: 0.055,
            h: 0.1,
            confidence: 0.9,
            source: SubjectSource::Onnx,
        };
        let idx = index_with((0..30).map(|k| inset(k * 200)).collect(), vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::SmoothTrackSubject, 180));
        assert!(path.subject_inset);
        assert_eq!(path.keyframes.len(), 1, "camera holds still");
        let k = path.keyframes[0];
        assert!((k.x + k.w / 2.0 - 960.0).abs() < 1e-6, "centred: {k:?}");
    }

    #[test]
    fn punch_ins_need_strong_peaks_and_cooldown() {
        // Regression (real commentary): 1.6 peaks/s made SpringPunchIn zoom
        // almost continuously. Only top-15% peaks fire, with a cooldown.
        let mut peaks: Vec<ExcitementPeak> = (0..40)
            .map(|k| ExcitementPeak {
                t_ms: 100 + k * 150,
                score: 1.6,
            })
            .collect();
        for (t, s) in [(1_000, 4.0), (1_600, 4.0), (2_900, 4.0), (5_000, 4.0)] {
            peaks.push(ExcitementPeak { t_ms: t, score: s });
        }
        peaks.sort_by_key(|p| p.t_ms);
        let idx = index_with(vec![], peaks);
        let path = solve_segment(&seg(&idx, MotionPreset::SpringPunchIn, 210));
        // 1000 opens a window (to 2020, extended by 1600 to 2620); 2900 is
        // inside the 1.5 s cooldown; 5000 opens the second window.
        assert_eq!(path.punch_ins, 2, "{path:?}");
    }

    /// Two people, left (0.25) and right (0.75); `talk(t)` says who talks.
    fn podcast(
        scans_to_ms: u64,
        talk: impl Fn(u64) -> (bool, bool),
    ) -> Vec<crate::index::FaceScan> {
        (0..scans_to_ms / 200)
            .map(|k| {
                let t = k * 200;
                let (l, r) = talk(t);
                let face = |cx: f32, talking| crate::index::ScanFace {
                    x: cx - 0.06,
                    y: 0.3,
                    w: 0.12,
                    h: 0.22,
                    talking,
                };
                crate::index::FaceScan {
                    t_ms: t,
                    faces: vec![face(0.25, l), face(0.75, r)],
                }
            })
            .collect()
    }

    #[test]
    fn split_crops_frame_both_people() {
        let idx = crate::testkit::synthetic_index(20_000, 3);
        let rows = split_crops(&idx, 1920.0, 1080.0, 0, 20_000, 1080, 1920).unwrap();
        let [top, bottom] = rows[..] else {
            panic!("expected two rows, got {}", rows.len());
        };
        // Left person on top, right person below, both inside the frame.
        assert!(top.x + top.w / 2.0 < bottom.x + bottom.w / 2.0);
        for c in [top, bottom] {
            assert!((c.w / c.h - 1080.0 / 960.0).abs() < 1e-9);
            assert!(c.x >= 0.0 && c.x + c.w <= 1920.0 + 1e-9);
            assert!(c.y >= 0.0 && c.y + c.h <= 1080.0 + 1e-9);
        }
        // No multi-person scans: no split.
        let mut one = idx.clone();
        one.visual.speakers.clear();
        assert!(split_crops(&one, 1920.0, 1080.0, 0, 20_000, 1080, 1920).is_none());
    }

    #[test]
    fn split_crops_take_three_rows_for_three_people() {
        let face = |cx: f32| crate::index::ScanFace {
            x: cx - 0.05,
            y: 0.3,
            w: 0.1,
            h: 0.18,
            talking: false,
        };
        let mut idx = crate::testkit::synthetic_index(20_000, 3);
        for s in &mut idx.visual.speakers {
            s.faces = vec![face(0.8), face(0.2), face(0.5)];
        }
        let rows = split_crops(&idx, 1920.0, 1080.0, 0, 20_000, 1080, 1920).unwrap();
        assert_eq!(rows.len(), 3);
        let centers: Vec<f64> = rows.iter().map(|c| c.x + c.w / 2.0).collect();
        assert!(
            centers[0] < centers[1] && centers[1] < centers[2],
            "{centers:?}"
        );
        let row_h = split_rows(1920, 3)[0];
        for c in &rows {
            assert!((c.w / c.h - 1080.0 / f64::from(row_h)).abs() < 1e-9);
            assert!(c.x >= 0.0 && c.x + c.w <= 1920.0 + 1e-9);
        }
        // A third face in only a few scans (someone walking past): two rows.
        for (k, s) in idx.visual.speakers.iter_mut().enumerate() {
            if k % 4 != 0 {
                s.faces = vec![face(0.2), face(0.8)];
            }
        }
        assert_eq!(
            split_crops(&idx, 1920.0, 1080.0, 0, 20_000, 1080, 1920)
                .unwrap()
                .len(),
            2
        );
        // Three faces bunched together are not three rows.
        for s in &mut idx.visual.speakers {
            s.faces = vec![face(0.2), face(0.27), face(0.8)];
        }
        assert_eq!(
            split_crops(&idx, 1920.0, 1080.0, 0, 20_000, 1080, 1920)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn split_rows_fill_the_frame_with_even_heights() {
        assert_eq!(split_rows(1920, 2), vec![960, 960]);
        assert_eq!(split_rows(1920, 3), vec![640, 640, 640]);
        assert_eq!(split_rows(1350, 3), vec![450, 450, 450]);
        assert_eq!(split_rows(1080, 3), vec![360, 360, 360]);
        assert_eq!(split_rows(1000, 3), vec![332, 332, 336]);
    }

    #[test]
    fn speaker_shots_cut_to_whoever_talks() {
        // Left talks until 5 s (mouth moves on alternate scans, as real
        // mouths do), then right.
        let scans = podcast(12_000, |t| {
            let on = (t / 200) % 3 != 2;
            if t < 5_000 { (on, false) } else { (false, on) }
        });
        let shots = speaker_shots(&scans, 1_000, 11_000);
        assert_eq!(shots.len(), 2, "{shots:?}");
        assert_eq!(shots[0].0, 1_000);
        assert!((shots[0].1.0 - 0.25).abs() < 1e-6);
        assert!((shots[1].1.0 - 0.75).abs() < 1e-6);
        // The cut lands where the right speaker started, not when confirmed.
        assert!(shots[1].0.abs_diff(5_000) <= 200, "{shots:?}");
        // A clip that starts later opens on the right speaker.
        let late = speaker_shots(&scans, 7_000, 11_000);
        assert_eq!(late.len(), 1);
        assert!((late[0].1.0 - 0.75).abs() < 1e-6);
    }

    #[test]
    fn speaker_shots_ignore_blips_and_hold_each_shot() {
        // Right speaker talks; left says one-scan "mm-hm"s every 2 s.
        let scans = podcast(10_000, |t| ((t % 2_000) == 1_000, t % 2_000 != 1_000));
        let shots = speaker_shots(&scans, 0, 10_000);
        assert_eq!(
            shots.len(),
            1,
            "a single-scan blip is not a turn: {shots:?}"
        );
        // Rapid alternation every 400 ms: cuts are at least 1.5 s apart.
        let scans = podcast(10_000, |t| {
            let left = (t / 400) % 2 == 0;
            (left, !left)
        });
        let shots = speaker_shots(&scans, 0, 10_000);
        for w in shots.windows(2) {
            assert!(w[1].0 - w[0].0 >= SPEAKER_MIN_SHOT_MS, "{shots:?}");
        }
        // Nobody in range with two faces: nothing to follow.
        assert!(speaker_shots(&[], 0, 10_000).is_empty());
        assert!(speaker_shots(&podcast(2_000, |_| (true, false)), 5_000, 9_000).is_empty());
    }

    #[test]
    fn speaker_follow_camera_cuts_between_faces() {
        let mut idx = index_with(vec![subject(0, 0.5)], vec![]);
        idx.visual.speakers = podcast(12_000, |t| {
            let on = (t / 200) % 3 != 2;
            if t < 5_000 { (on, false) } else { (false, on) }
        });
        // 10 s at 30 fps from t = 0.
        let path = solve_segment(&seg(&idx, MotionPreset::SpeakerFollow, 300));
        assert_eq!(path.speaker_shots, 2, "{path:?}");
        let first = path.sample(0).unwrap();
        let last = path.sample(9_900_000).unwrap();
        let cx = |k: CropKeyframe| (k.x + k.w / 2.0) / 1920.0;
        assert!(cx(first) < 0.4, "opens on the left speaker: {first:?}");
        assert!(cx(last) > 0.6, "ends on the right speaker: {last:?}");
        // A cut, not a pan: one frame after the switch it is already there.
        let at = (5_000.0_f64 / 1000.0 * 30.0).ceil() as i64 + 2;
        let after = path.sample(at * 1_000_000 / 30).unwrap();
        assert!(cx(after) > 0.6, "{after:?}");
        // Without multi-person data it tracks the subject like
        // SmoothTrackSubject.
        idx.visual.speakers.clear();
        let path = solve_segment(&seg(&idx, MotionPreset::SpeakerFollow, 300));
        assert_eq!(path.speaker_shots, 0);
    }

    #[test]
    fn a_two_person_wide_shot_is_not_a_facecam_inset() {
        // Regression (two-person podcast through the real detector): faces
        // ~6.7% wide, still, left of centre looked like a facecam inset, so
        // tracking and SpeakerFollow were switched off and the digest
        // suggested FitBlur.
        let left = |t_ms| SubjectBox {
            t_ms,
            x: 0.19,
            y: 0.22,
            w: 0.067,
            h: 0.16,
            confidence: 0.95,
            source: SubjectSource::Face,
        };
        let mut idx = index_with((0..50).map(|k| left(k * 200)).collect(), vec![]);
        let solo = solve_segment(&seg(&idx, MotionPreset::SpeakerFollow, 300));
        assert!(
            solo.subject_inset,
            "one small still face near the edge is an inset"
        );
        assert_eq!(
            idx.framing_hint(),
            Some(crate::index::FramingHint::PipFacecam)
        );
        idx.visual.speakers = podcast(10_000, |t| (t < 5_000, t >= 5_000));
        let pod = solve_segment(&seg(&idx, MotionPreset::SpeakerFollow, 300));
        assert!(!pod.subject_inset);
        assert_eq!(pod.speaker_shots, 2);
        assert_eq!(
            idx.framing_hint(),
            Some(crate::index::FramingHint::FullFrameSubject)
        );
    }

    #[test]
    fn requested_punch_in_falls_back_to_the_clips_strongest_peak() {
        // Regression: a clip whose peaks were all below the file's top 15%
        // got SpringPunchIn with zero punch-ins, silently ignoring the edit.
        let mut peaks: Vec<ExcitementPeak> = (0..20)
            .map(|k| ExcitementPeak {
                t_ms: 20_000 + k * 500,
                score: 5.0,
            })
            .collect();
        peaks.push(ExcitementPeak {
            t_ms: 1_200,
            score: 1.0,
        });
        peaks.push(ExcitementPeak {
            t_ms: 2_500,
            score: 1.5,
        });
        peaks.sort_by_key(|p| p.t_ms);
        let idx = index_with(vec![], peaks);
        let path = solve_segment(&seg(&idx, MotionPreset::SpringPunchIn, 150));
        assert_eq!(path.punch_ins, 1, "{path:?}");
        // No peak at all in range: still nothing to land on.
        let idx = index_with(vec![], vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::SpringPunchIn, 150));
        assert_eq!(path.punch_ins, 0);
    }

    #[test]
    fn punch_in_triggers_on_peaks_and_returns() {
        let peaks = vec![ExcitementPeak {
            t_ms: 1_000,
            score: 3.0,
        }];
        let idx = index_with(vec![], peaks);
        let path = solve_segment(&seg(&idx, MotionPreset::SpringPunchIn, 120));
        assert_eq!(path.punch_ins, 1);
        let (bw, _) = FRAMING.base_window();
        let peak_zoom = path.max_zoom(bw);
        assert!(peak_zoom > 1.09 && peak_zoom <= 1.12 + 1e-9, "{peak_zoom}");
        let before = path.sample(800_000).unwrap();
        assert!((bw / before.w - 1.0).abs() < 1e-3);
        let after = path.sample(3_900_000).unwrap();
        assert!(bw / after.w < 1.01, "zoom eases back out");
    }

    #[test]
    fn creep_zooms_monotonically() {
        let idx = index_with(vec![], vec![]);
        let path = solve_segment(&seg(&idx, MotionPreset::SlowCreep, 150));
        let ws: Vec<f64> = (0..150)
            .map(|k| path.sample(k * 33_333).unwrap().w)
            .collect();
        for w in ws.windows(2) {
            assert!(w[1] <= w[0] + 0.25 + 1e-9);
        }
        assert!(ws[149] < ws[0] - 20.0);
    }

    proptest! {
        /// Crop windows stay inside the source and keep the output aspect for
        /// arbitrary subject trajectories, peaks and presets.
        #[test]
        fn windows_are_bounded_and_aspect_correct(
            xs in prop::collection::vec(-0.5f32..1.5, 1..12),
            peak_ms in prop::collection::vec(0u64..6_000, 0..8),
            preset_ix in 0usize..5,
            talk_flip_ms in 300u64..4_000,
            src_w in 320u32..4000,
            src_h in 240u32..4000,
            aspect_ix in 0usize..3,
        ) {
            let preset = [MotionPreset::None, MotionPreset::SpringPunchIn,
                MotionPreset::SmoothTrackSubject, MotionPreset::SlowCreep,
                MotionPreset::SpeakerFollow][preset_ix];
            let aspect = [9.0 / 16.0, 1.0, 16.0 / 9.0][aspect_ix];
            let subjects = xs.iter().enumerate()
                .map(|(i, &x)| subject(i as u64 * 500, x)).collect();
            let peaks = peak_ms.iter().map(|&t| ExcitementPeak { t_ms: t, score: 2.0 }).collect();
            let mut idx = index_with(subjects, peaks);
            // Two people near the edges of the frame, taking turns.
            idx.visual.speakers = podcast(8_000, |t| {
                let left = (t / talk_flip_ms) % 2 == 0;
                (left, !left)
            });
            let framing = Framing { src_w: f64::from(src_w), src_h: f64::from(src_h), aspect };
            let s = SegmentCamera { framing, ..seg(&idx, preset, 180) };
            let path = solve_segment(&s);
            prop_assert!(!path.keyframes.is_empty());
            for w in path.keyframes.windows(2) {
                prop_assert!(w[1].t_us > w[0].t_us);
            }
            for k in 0..180 {
                let c = path.sample(k * 33_333).unwrap();
                let eps = 1e-6 * framing.src_w.max(framing.src_h);
                prop_assert!(c.x >= -eps && c.y >= -eps);
                prop_assert!(c.x + c.w <= framing.src_w + eps);
                prop_assert!(c.y + c.h <= framing.src_h + eps);
                prop_assert!(c.w > 0.0 && c.h > 0.0);
                prop_assert!((c.w / c.h - aspect).abs() < 1e-6 * aspect.max(1.0) * 10.0);
            }
        }

        /// RDP never exceeds its tolerance on the original samples.
        #[test]
        fn compression_error_is_bounded(
            ys in prop::collection::vec(0.0f64..500.0, 2..200),
            tol in 0.05f64..5.0,
        ) {
            let frames: Vec<CropKeyframe> = ys.iter().enumerate().map(|(i, &y)| CropKeyframe {
                t_us: i as i64 * 33_333, x: y * 0.5, y, w: 100.0, h: 100.0,
            }).collect();
            let path = CameraPath {
                preset: MotionPreset::None,
                keyframes: compress(&frames, tol),
                solved_frames: frames.len() as u32,
                punch_ins: 0,
                subject_inset: false,
                speaker_shots: 0,
            };
            for f in &frames {
                let s = path.sample(f.t_us).unwrap();
                prop_assert!((s.x - f.x).abs() <= tol + 1e-9);
                prop_assert!((s.y - f.y).abs() <= tol + 1e-9);
            }
        }
    }
}
