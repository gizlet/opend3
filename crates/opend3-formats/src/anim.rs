//! Parser for SNO `Anim` records (version 118).
//!
//! Clips are authored at 30 FPS with sparse per-bone tracks (`trans`: 16 bytes,
//! `rot`: 12 bytes with `i16` normalized quaternion `xyzw / 32767.0`, `scale`: 8 bytes).
//! Bone tracks must be matched to an `Appearance` skeleton by bone name (not index).

use crate::{
    read_f32, read_fixed_str, read_i32, read_sno_header, read_u16, read_u32, FormatError, Result,
    SerData,
};

pub const EXPECTED_ANIM_VERSION: u32 = 118;
pub const ANIM_DEFAULT_FPS: f32 = 30.0;
const PERM_STRIDE: usize = 408;
const CURVE_HDR_STRIDE: usize = 24;
const BONE_NAME_STRIDE: usize = 64;
const TRANS_KEY_STRIDE: usize = 16;
const ROT_KEY_STRIDE: usize = 12;
const SCALE_KEY_STRIDE: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct TransKey {
    pub frame: u32,
    pub value: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct RotKey {
    pub frame: u32,
    /// Normalized quaternion components `(x, y, z, w)` scaled by `32767.0`.
    pub value: [i16; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct ScaleKey {
    pub frame: u32,
    pub value: f32,
}

#[derive(Clone, Debug)]
pub struct AnimBoneTrack {
    pub name: String,
    pub trans: Vec<TransKey>,
    pub rot: Vec<RotKey>,
    pub scale: Vec<ScaleKey>,
}

#[derive(Clone, Debug)]
pub struct AnimPermutation {
    pub name: String,
    pub hit_frac: f32,
    pub frame_count: u32,
    pub fps: f32,
    pub tracks: Vec<AnimBoneTrack>,
}

#[derive(Clone, Debug)]
pub struct Anim {
    pub version: u32,
    pub sno_id: i32,
    pub appearance_sno: i32,
    pub permutations: Vec<AnimPermutation>,
}

impl Anim {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x38 {
            return Err(FormatError::Invalid("Anim SNO too short".into()));
        }
        let appearance_sno = read_i32(buf, 0x24)?;
        let ser_perms = SerData::read(buf, 0x28)?;
        let n_perms = read_u32(buf, 0x30)? as usize;
        let perm_bytes = ser_perms.slice(buf)?;
        let count = n_perms.min(perm_bytes.len() / PERM_STRIDE);

        let mut permutations = Vec::with_capacity(count);
        for pi in 0..count {
            let p = pi * PERM_STRIDE;
            let name = read_fixed_str(perm_bytes, p + 0x04, 68)?;
            let raw_hit = read_f32(perm_bytes, p + 0x48)?;
            let hit_frac = if raw_hit.is_finite() {
                raw_hit.clamp(0.05, 0.95)
            } else {
                0.45
            };
            let n_bones = read_u32(perm_bytes, p + 0x78)? as usize;
            let ser_names = SerData::read(perm_bytes, p + 0x7C)?;
            let frame_count = read_u32(perm_bytes, p + 0x90)?.max(1);
            let ser_t = SerData::read(perm_bytes, p + 0x94)?;
            let ser_r = SerData::read(perm_bytes, p + 0xA8)?;
            let ser_s = SerData::read(perm_bytes, p + 0xB8)?;

            let name_bytes = ser_names.slice(buf).unwrap_or(&[]);
            let t_bytes = ser_t.slice(buf).unwrap_or(&[]);
            let r_bytes = ser_r.slice(buf).unwrap_or(&[]);
            let s_bytes = ser_s.slice(buf).unwrap_or(&[]);

            let actual_bones = n_bones.min(name_bytes.len() / BONE_NAME_STRIDE);
            let mut tracks = Vec::with_capacity(actual_bones);
            for bi in 0..actual_bones {
                let bname = read_fixed_str(name_bytes, bi * BONE_NAME_STRIDE, BONE_NAME_STRIDE)?;
                let ch_off = bi * CURVE_HDR_STRIDE;

                let mut trans = Vec::new();
                if ch_off + 12 <= t_bytes.len() {
                    let nk = read_u32(t_bytes, ch_off)? as usize;
                    let sk = SerData::read(t_bytes, ch_off + 4)?;
                    if let Ok(kb) = sk.slice(buf) {
                        let ak = nk.min(kb.len() / TRANS_KEY_STRIDE);
                        trans.reserve(ak);
                        for ki in 0..ak {
                            let kp = ki * TRANS_KEY_STRIDE;
                            trans.push(TransKey {
                                frame: read_u32(kb, kp)?,
                                value: [
                                    read_f32(kb, kp + 4)?,
                                    read_f32(kb, kp + 8)?,
                                    read_f32(kb, kp + 12)?,
                                ],
                            });
                        }
                    }
                }

                let mut rot = Vec::new();
                if ch_off + 12 <= r_bytes.len() {
                    let nk = read_u32(r_bytes, ch_off)? as usize;
                    let sk = SerData::read(r_bytes, ch_off + 4)?;
                    if let Ok(kb) = sk.slice(buf) {
                        let ak = nk.min(kb.len() / ROT_KEY_STRIDE);
                        rot.reserve(ak);
                        for ki in 0..ak {
                            let kp = ki * ROT_KEY_STRIDE;
                            rot.push(RotKey {
                                frame: read_u32(kb, kp)?,
                                value: [
                                    read_u16(kb, kp + 4)? as i16,
                                    read_u16(kb, kp + 6)? as i16,
                                    read_u16(kb, kp + 8)? as i16,
                                    read_u16(kb, kp + 10)? as i16,
                                ],
                            });
                        }
                    }
                }

                let mut scale = Vec::new();
                if ch_off + 12 <= s_bytes.len() {
                    let nk = read_u32(s_bytes, ch_off)? as usize;
                    let sk = SerData::read(s_bytes, ch_off + 4)?;
                    if let Ok(kb) = sk.slice(buf) {
                        let ak = nk.min(kb.len() / SCALE_KEY_STRIDE);
                        scale.reserve(ak);
                        for ki in 0..ak {
                            let kp = ki * SCALE_KEY_STRIDE;
                            scale.push(ScaleKey {
                                frame: read_u32(kb, kp)?,
                                value: read_f32(kb, kp + 4)?,
                            });
                        }
                    }
                }

                tracks.push(AnimBoneTrack {
                    name: bname,
                    trans,
                    rot,
                    scale,
                });
            }

            permutations.push(AnimPermutation {
                name,
                hit_frac,
                frame_count,
                fps: ANIM_DEFAULT_FPS,
                tracks,
            });
        }

        Ok(Self {
            version,
            sno_id,
            appearance_sno,
            permutations,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_anim_single_bone() {
        let mut buf = vec![0u8; 0x300];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_ANIM_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&7500i32.to_le_bytes());
        buf[0x24..0x28].copy_from_slice(&12742i32.to_le_bytes());
        // ser_perms -> file 0x40 (rel 0x30), size 408
        buf[0x28..0x2c].copy_from_slice(&0x30u32.to_le_bytes());
        buf[0x2c..0x30].copy_from_slice(&(PERM_STRIDE as u32).to_le_bytes());
        buf[0x30..0x34].copy_from_slice(&1u32.to_le_bytes());

        let p = 0x40;
        buf[p + 4..p + 8].copy_from_slice(b"idle");
        buf[p + 0x48..p + 0x4c].copy_from_slice(&0.5f32.to_le_bytes());
        buf[p + 0x78..p + 0x7c].copy_from_slice(&1u32.to_le_bytes());
        // bone names at file 0x1E0 (rel 0x1D0)
        buf[p + 0x7c..p + 0x80].copy_from_slice(&0x1D0u32.to_le_bytes());
        buf[p + 0x80..p + 0x84].copy_from_slice(&64u32.to_le_bytes());
        buf[p + 0x90..p + 0x94].copy_from_slice(&10u32.to_le_bytes());
        // rot curve hdr at file 0x220 (rel 0x210), size 24
        buf[p + 0xA8..p + 0xAC].copy_from_slice(&0x210u32.to_le_bytes());
        buf[p + 0xAC..p + 0xB0].copy_from_slice(&24u32.to_le_bytes());

        buf[0x1E0..0x1E6].copy_from_slice(b"Pelvis");
        // 1 rot key at file 0x240 (rel 0x230), size 12
        buf[0x220..0x224].copy_from_slice(&1u32.to_le_bytes());
        buf[0x224..0x228].copy_from_slice(&0x230u32.to_le_bytes());
        buf[0x228..0x22C].copy_from_slice(&12u32.to_le_bytes());
        buf[0x240..0x244].copy_from_slice(&3u32.to_le_bytes());
        buf[0x24A..0x24C].copy_from_slice(&32767i16.to_le_bytes());

        let anim = Anim::parse(&buf).unwrap();
        assert_eq!(anim.appearance_sno, 12742);
        assert_eq!(anim.permutations.len(), 1);
        let perm = &anim.permutations[0];
        assert_eq!(perm.name, "idle");
        assert_eq!(perm.frame_count, 10);
        assert_eq!(perm.tracks[0].name, "Pelvis");
        assert_eq!(perm.tracks[0].rot[0].frame, 3);
        assert_eq!(perm.tracks[0].rot[0].value, [0, 0, 0, 32767]);
    }
}
