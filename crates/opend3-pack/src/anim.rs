//! Skeleton extraction and pre-baked, bone-index-remapped animation clips for O(1) runtime skinning.

use std::collections::HashMap;

use opend3_formats::anim::{Anim, RotKey, ScaleKey, TransKey};
use opend3_formats::appearance::Appearance;

/// Canonical animation slot indices shared across `opend3-pack`, `opend3-sim`, and `opend3-app`.
pub const ANIM_SLOT_COUNT: usize = 8;
pub const ANIM_IDLE: usize = 0;
pub const ANIM_RUN: usize = 1;
pub const ANIM_ATTACK1: usize = 2;
pub const ANIM_ATTACK2: usize = 3;
pub const ANIM_WHIRLWIND: usize = 4;
pub const ANIM_DASH: usize = 5;
pub const ANIM_HIT: usize = 6;
pub const ANIM_DEATH: usize = 7;

#[derive(Clone, Copy, Debug)]
pub struct PackedBone {
    pub parent: i16,
    pub inv_bind_q: [f32; 4],
    pub inv_bind_p: [f32; 3],
    pub inv_bind_s: f32,
    pub local_q: [f32; 4],
    pub local_p: [f32; 3],
    pub local_s: f32,
}

/// Pre-baked per-bone animation track indexed directly by `PackedAppearance::bones`.
/// Each channel has length `0` (use bind pose), `1` (constant across clip), or `frame_count`.
#[derive(Clone, Debug)]
pub struct PackedBoneTrack {
    pub bone_idx: u16,
    pub trans: Vec<[f32; 3]>,
    pub rot: Vec<[i16; 4]>,
    pub scale: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct PackedAnimClip {
    pub app_sno: i32,
    pub anim_sno: i32,
    pub frame_count: u16,
    pub fps: f32,
    pub hit_frac: f32,
    pub tracks: Vec<PackedBoneTrack>,
}

impl PackedAnimClip {
    #[inline]
    pub fn duration(&self) -> f32 {
        (self.frame_count.saturating_sub(1).max(1) as f32) / self.fps.max(1.0)
    }
}

/// Extract `PackedBone` hierarchy plus `(right_weapon_bone, left_weapon_bone)` (`-1` if absent).
pub fn extract_skeleton(app: &Appearance) -> (Vec<PackedBone>, i16, i16) {
    let mut bones = Vec::with_capacity(app.bones.len());
    let mut right_wpn = -1i16;
    let mut left_wpn = -1i16;
    for (i, b) in app.bones.iter().enumerate() {
        let lower = b.name.to_ascii_lowercase();
        if right_wpn < 0 && lower == "right_weapon" {
            right_wpn = i as i16;
        } else if left_wpn < 0 && lower == "left_weapon" {
            left_wpn = i as i16;
        }
        bones.push(PackedBone {
            parent: b.parent.clamp(-1, i16::MAX as i32) as i16,
            inv_bind_q: b.inv_bind.q,
            inv_bind_p: b.inv_bind.p,
            inv_bind_s: b.inv_bind.s,
            local_q: b.local_bind.q,
            local_p: b.local_bind.p,
            local_s: b.local_bind.s,
        });
    }
    (bones, right_wpn, left_wpn)
}

/// Bake `anim.permutations[0]` onto `app`'s skeleton bone indices (matching by bone name).
pub fn bake_anim_clip(app: &Appearance, anim: &Anim) -> Option<PackedAnimClip> {
    let perm = anim.permutations.first()?;
    if perm.frame_count == 0 || app.bones.is_empty() {
        return None;
    }
    let nf = perm.frame_count.min(u16::MAX as u32) as usize;

    let mut name_to_idx: HashMap<String, u16> = HashMap::with_capacity(app.bones.len());
    for (i, b) in app.bones.iter().enumerate() {
        if i <= u16::MAX as usize {
            name_to_idx
                .entry(b.name.to_ascii_lowercase())
                .or_insert(i as u16);
        }
    }

    let mut tracks = Vec::new();
    for tr in &perm.tracks {
        let Some(&bone_idx) = name_to_idx.get(&tr.name.to_ascii_lowercase()) else {
            continue;
        };
        let trans = bake_trans(&tr.trans, nf);
        let rot = bake_rot(&tr.rot, nf);
        let scale = bake_scale(&tr.scale, nf);
        if trans.is_empty() && rot.is_empty() && scale.is_empty() {
            continue;
        }
        tracks.push(PackedBoneTrack {
            bone_idx,
            trans,
            rot,
            scale,
        });
    }
    if tracks.is_empty() {
        return None;
    }
    tracks.sort_by_key(|t| t.bone_idx);

    Some(PackedAnimClip {
        app_sno: app.sno_id,
        anim_sno: anim.sno_id,
        frame_count: nf as u16,
        fps: perm.fps,
        hit_frac: perm.hit_frac,
        tracks,
    })
}

fn bake_trans(keys: &[TransKey], nf: usize) -> Vec<[f32; 3]> {
    if keys.is_empty() {
        return Vec::new();
    }
    if keys.len() == 1 {
        return vec![keys[0].value];
    }
    let mut out = Vec::with_capacity(nf);
    let mut ki = 0usize;
    for f in 0..nf as u32 {
        while ki + 1 < keys.len() && keys[ki + 1].frame <= f {
            ki += 1;
        }
        let v = if ki + 1 >= keys.len() || keys[ki].frame >= f {
            keys[ki].value
        } else {
            let a = keys[ki];
            let b = keys[ki + 1];
            let span = (b.frame - a.frame).max(1) as f32;
            let t = (f - a.frame) as f32 / span;
            [
                a.value[0] + (b.value[0] - a.value[0]) * t,
                a.value[1] + (b.value[1] - a.value[1]) * t,
                a.value[2] + (b.value[2] - a.value[2]) * t,
            ]
        };
        out.push(v);
    }
    let first = out[0];
    if out.iter().all(|v| {
        (v[0] - first[0]).abs() < 1e-4
            && (v[1] - first[1]).abs() < 1e-4
            && (v[2] - first[2]).abs() < 1e-4
    }) {
        out.truncate(1);
    }
    out
}

fn bake_rot(keys: &[RotKey], nf: usize) -> Vec<[i16; 4]> {
    if keys.is_empty() {
        return Vec::new();
    }
    if keys.len() == 1 {
        return vec![keys[0].value];
    }
    let to_f = |k: [i16; 4]| {
        [
            k[0] as f32 / 32767.0,
            k[1] as f32 / 32767.0,
            k[2] as f32 / 32767.0,
            k[3] as f32 / 32767.0,
        ]
    };
    let to_i = |q: [f32; 4]| {
        [
            (q[0].clamp(-1.0, 1.0) * 32767.0).round() as i16,
            (q[1].clamp(-1.0, 1.0) * 32767.0).round() as i16,
            (q[2].clamp(-1.0, 1.0) * 32767.0).round() as i16,
            (q[3].clamp(-1.0, 1.0) * 32767.0).round() as i16,
        ]
    };
    let mut out = Vec::with_capacity(nf);
    let mut ki = 0usize;
    for f in 0..nf as u32 {
        while ki + 1 < keys.len() && keys[ki + 1].frame <= f {
            ki += 1;
        }
        let v = if ki + 1 >= keys.len() || keys[ki].frame >= f {
            keys[ki].value
        } else {
            let a = keys[ki];
            let b = keys[ki + 1];
            let span = (b.frame - a.frame).max(1) as f32;
            let t = (f - a.frame) as f32 / span;
            let qa = to_f(a.value);
            let mut qb = to_f(b.value);
            let dot = qa[0] * qb[0] + qa[1] * qb[1] + qa[2] * qb[2] + qa[3] * qb[3];
            if dot < 0.0 {
                qb = [-qb[0], -qb[1], -qb[2], -qb[3]];
            }
            let r = [
                qa[0] + (qb[0] - qa[0]) * t,
                qa[1] + (qb[1] - qa[1]) * t,
                qa[2] + (qb[2] - qa[2]) * t,
                qa[3] + (qb[3] - qa[3]) * t,
            ];
            let l = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3])
                .sqrt()
                .max(1e-6);
            to_i([r[0] / l, r[1] / l, r[2] / l, r[3] / l])
        };
        out.push(v);
    }
    let first = out[0];
    if out.iter().all(|v| {
        (v[0] as i32 - first[0] as i32).abs() <= 1
            && (v[1] as i32 - first[1] as i32).abs() <= 1
            && (v[2] as i32 - first[2] as i32).abs() <= 1
            && (v[3] as i32 - first[3] as i32).abs() <= 1
    }) {
        out.truncate(1);
    }
    out
}

fn bake_scale(keys: &[ScaleKey], nf: usize) -> Vec<f32> {
    if keys.is_empty() {
        return Vec::new();
    }
    if keys.len() == 1 {
        return vec![keys[0].value];
    }
    let mut out = Vec::with_capacity(nf);
    let mut ki = 0usize;
    for f in 0..nf as u32 {
        while ki + 1 < keys.len() && keys[ki + 1].frame <= f {
            ki += 1;
        }
        let v = if ki + 1 >= keys.len() || keys[ki].frame >= f {
            keys[ki].value
        } else {
            let a = keys[ki];
            let b = keys[ki + 1];
            let span = (b.frame - a.frame).max(1) as f32;
            let t = (f - a.frame) as f32 / span;
            a.value + (b.value - a.value) * t
        };
        out.push(v);
    }
    let first = out[0];
    if out.iter().all(|&v| (v - first).abs() < 1e-4) {
        out.truncate(1);
    }
    out
}
