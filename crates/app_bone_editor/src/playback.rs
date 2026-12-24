use std::path::Path;

use anyhow::Context;
use havok::animation::clip::{AnimationClip, AnimationKeyframe, extract_clip};
use havok::api::havok_hkx_to_xml;
use mesh_workspace::skeleton::pose::{SkeletonXml, compute_world_transforms};
use nif_core::bone_edit::quat_util::mat_to_quat;
use nif_core::bone_edit::skeleton::SkeletonManager;

use crate::pose_session::{PoseSession, WorldFrame};

fn slerp(q1: [f64; 4], q2: [f64; 4], t: f64) -> [f64; 4] {
    let mut q2 = q2;
    let mut dot: f64 = q1.iter().zip(&q2).map(|(a, b)| a * b).sum();
    if dot < 0.0 {
        q2 = q2.map(|c| -c);
        dot = -dot;
    }
    dot = dot.min(1.0);
    let result: [f64; 4] = if dot > 0.9995 {
        [0, 1, 2, 3].map(|i| q1[i] + t * (q2[i] - q1[i]))
    } else {
        let theta = dot.acos();
        let sin_theta = theta.sin();
        let s1 = ((1.0 - t) * theta).sin() / sin_theta;
        let s2 = (t * theta).sin() / sin_theta;
        [0, 1, 2, 3].map(|i| s1 * q1[i] + s2 * q2[i])
    };
    let norm = result.iter().map(|c| c * c).sum::<f64>().sqrt();
    if norm > 0.0 {
        result.map(|c| c / norm)
    } else {
        q1
    }
}

fn sample_channel<const N: usize>(
    keys: &[AnimationKeyframe<[f32; N]>],
    t: f64,
    interp: impl Fn([f64; N], [f64; N], f64) -> [f64; N],
) -> Option<[f64; N]> {
    let value = |k: &AnimationKeyframe<[f32; N]>| k.value.map(f64::from);
    let idx = keys.partition_point(|k| f64::from(k.time) <= t);
    match (keys.len(), idx) {
        (0, _) => None,
        (1, _) | (_, 0) => Some(value(&keys[0])),
        (n, i) if i >= n => Some(value(&keys[n - 1])),
        (_, i) => {
            let (k0, k1) = (&keys[i - 1], &keys[i]);
            let span = f64::from(k1.time) - f64::from(k0.time);
            if span <= 0.0 {
                return Some(value(k0));
            }
            let frac = (t - f64::from(k0.time)) / span;
            Some(interp(value(k0), value(k1), frac))
        }
    }
}

fn skeleton_xml(skeleton: &SkeletonManager) -> SkeletonXml {
    SkeletonXml {
        bone_names: skeleton.bone_names.clone(),
        parent_indices: skeleton
            .parent_indices
            .iter()
            .map(|&p| i64::from(p))
            .collect(),
        ref_translations: skeleton.ref_translations.clone(),
        ref_rotations: skeleton.ref_rotations.clone(),
    }
}

/// f32 clip fields are read through JSON, i.e. as their shortest decimal, not widened.
fn json_f64(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

/// One world pose per frame: `num_frames = max(2, round(duration * fps) + 1)`.
pub fn sample_clip_to_world_frames(
    clip: &AnimationClip,
    skeleton: &SkeletonManager,
    fps: f64,
) -> Vec<WorldFrame> {
    let duration = json_f64(clip.duration);
    if duration <= 0.0 {
        return Vec::new();
    }
    let skel = skeleton_xml(skeleton);
    let channels: std::collections::HashMap<&str, _> = clip
        .channels
        .iter()
        .map(|c| (c.bone_name.as_str(), c))
        .collect();
    let num_frames = 2.max((duration * fps).round_ties_even() as usize + 1);
    (0..num_frames)
        .map(|frame_idx| {
            let t = duration.min(frame_idx as f64 / fps);
            let (rotations, translations) = skel
                .bone_names
                .iter()
                .map(|name| match channels.get(name.as_str()) {
                    Some(ch) => (
                        sample_channel(&ch.rotations, t, slerp),
                        sample_channel(&ch.translations, t, |a, b, f| {
                            [0, 1, 2].map(|i| a[i] + f * (b[i] - a[i]))
                        }),
                    ),
                    None => (None, None),
                })
                .unzip();
            let pose = compute_world_transforms(&skel, &(rotations, translations))
                .map_err(|err| log::warn!("Clip sampling aborted: {err}"))
                .ok()?;
            Some(
                pose.bones
                    .into_iter()
                    .map(|(name, pos, rot)| {
                        let rows = [0, 1, 2].map(|r| rot.row(r).to_array());
                        (name, (mat_to_quat(&rows), pos.to_array()))
                    })
                    .collect(),
            )
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// `native_fps`, else the first keyframe spacing, else `default`.
pub fn infer_clip_fps(clip: &AnimationClip, default: f64) -> f64 {
    if clip.native_fps > 0.0 {
        return json_f64(clip.native_fps);
    }
    for ch in &clip.channels {
        let times = [
            ch.rotations
                .iter()
                .map(|k| k.time)
                .take(2)
                .collect::<Vec<_>>(),
            ch.translations.iter().map(|k| k.time).take(2).collect(),
            ch.scales.iter().map(|k| k.time).take(2).collect(),
        ];
        for t in times {
            if let [t0, t1] = t[..] {
                let dt = f64::from(t1) - f64::from(t0);
                if dt > 1e-6 {
                    return 1.0 / dt;
                }
            }
        }
    }
    default
}

/// Extracts the HKX clip and pre-samples it; `track_N` channels are named from the skeleton.
pub fn load_playback_frames(
    hkx_path: &Path,
    skeleton: &SkeletonManager,
) -> anyhow::Result<Option<(Vec<WorldFrame>, f64)>> {
    let xml = havok_hkx_to_xml(&std::fs::read(hkx_path)?)
        .with_context(|| format!("unpack {}", hkx_path.display()))?;
    let mut clip = extract_clip(&xml, None)?;
    for ch in &mut clip.channels {
        if let Some(name) = ch
            .bone_name
            .strip_prefix("track_")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|i| skeleton.bone_names.get(i))
        {
            ch.bone_name = name.clone();
        }
    }
    if clip.channels.is_empty() {
        return Ok(None);
    }
    let fps = infer_clip_fps(&clip, 30.0);
    let frames = sample_clip_to_world_frames(&clip, skeleton, fps);
    Ok((!frames.is_empty()).then_some((frames, fps)))
}

/// Transport state over pre-sampled frames; call [`PlaybackController::sync`] after each transport call so
/// the session reads the current frame and blocks edits while playing.
pub struct PlaybackController {
    pub frames: Vec<WorldFrame>,
    pub frame_rate: f64,
    pub current_frame: usize,
    time_accumulator: f64,
    playing: bool,
    looping: bool,
}

impl Default for PlaybackController {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            frame_rate: 30.0,
            current_frame: 0,
            time_accumulator: 0.0,
            playing: false,
            looping: false,
        }
    }
}

impl PlaybackController {
    pub fn set_frames(&mut self, frames: Vec<WorldFrame>, fps: f64) {
        self.stop();
        self.frames = frames;
        self.frame_rate = fps.max(1.0);
    }

    pub fn clear(&mut self) {
        self.stop();
        self.frames.clear();
    }

    pub fn has_frames(&self) -> bool {
        !self.frames.is_empty()
    }

    pub fn play(&mut self, looping: bool) {
        if self.frames.is_empty() {
            return;
        }
        self.playing = true;
        self.looping = looping;
        self.current_frame = 0;
        self.time_accumulator = 0.0;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.looping = false;
        self.current_frame = 0;
        self.time_accumulator = 0.0;
    }

    pub fn is_active(&self) -> bool {
        self.playing
    }

    pub fn is_looping(&self) -> bool {
        self.playing && self.looping
    }

    pub fn current_pose(&self) -> Option<&WorldFrame> {
        if !self.playing {
            return None;
        }
        self.frames
            .get(self.current_frame.min(self.frames.len().checked_sub(1)?))
    }

    pub fn progress(&self) -> f64 {
        if self.frames.is_empty() {
            return 0.0;
        }
        self.current_frame as f64 / (self.frames.len() - 1).max(1) as f64
    }

    /// One-shot playback stops at the end; loop playback wraps.
    pub fn update(&mut self, dt: f64) {
        if !self.playing || self.frames.is_empty() {
            return;
        }
        self.time_accumulator += dt.max(0.0);
        let frame_dur = 1.0 / self.frame_rate;
        while self.time_accumulator >= frame_dur {
            self.time_accumulator -= frame_dur;
            self.current_frame += 1;
            if self.current_frame >= self.frames.len() {
                if self.looping {
                    self.current_frame %= self.frames.len();
                } else {
                    self.stop();
                    return;
                }
            }
        }
    }

    pub fn sync(&self, session: &mut PoseSession) {
        session.playback_pose = self.current_pose().cloned();
        session.playback_active = self.playing;
    }
}
