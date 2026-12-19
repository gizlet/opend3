//! Parser for SNO `Appearance` records (version 260).
//!
//! Positions are stored in D3's native Z-up right-handed coordinate space.
//! `FatVertex` is 44 bytes; `UV0` uses `(raw - 32768) / 512.0` and `UV1` (auto-lightmap)
//! uses `(raw - 32768) / 8192.0`.

use crate::{
    read_f32, read_fixed_str, read_i32, read_sno_header, read_u16, read_u32, FormatError, Result,
    SerData,
};

pub const EXPECTED_APPEARANCE_VERSION: u32 = 260;
const BONE_STRIDE: usize = 312;
const SUBOBJECT_STRIDE: usize = 400;
const FAT_VERTEX_STRIDE: usize = 44;
const VERT_INFLUENCE_STRIDE: usize = 24;
const MATERIAL_STRIDE: usize = 144;
const SUBMATERIAL_STRIDE: usize = 248;
const MAT_TEX_STRIDE: usize = 160;
const LOOK_STRIDE: usize = 64;

/// Texture slot stages observed in `MaterialTexture` entries.
pub mod tex_stage {
    pub const DIFFUSE: i32 = 1;
    pub const LIGHTMAP: i32 = 2;
    pub const ENV_MAP: i32 = 4;
    pub const SPECULAR: i32 = 5;
    /// 5-layer terrain splat channels driven by `WORLD_MASK` (RGBA -> stages 11, 13, 15, 17).
    pub const SPLAT_R: i32 = 11;
    pub const SPLAT_G: i32 = 13;
    pub const SPLAT_B: i32 = 15;
    pub const SPLAT_A: i32 = 17;
    pub const WORLD_MASK: i32 = 19;
}

/// Texture binding inside a `SubMaterial` (`MaterialTexture`, stride 160 bytes),
/// including the diagonal `(scale_u, scale_v)` entries of its embedded 4x4 UV matrix.
#[derive(Clone, Copy, Debug)]
pub struct MatTexSlot {
    pub stage: i32,
    pub sno_id: i32,
    pub uv_scale: [f32; 2],
}

/// Position-rotation-scale transform (`PRSTransform`, 32 bytes): quaternion `xyzw`, translation, uniform scale.
#[derive(Clone, Copy, Debug)]
pub struct PrsTransform {
    pub q: [f32; 4],
    pub p: [f32; 3],
    pub s: f32,
}

impl Default for PrsTransform {
    fn default() -> Self {
        Self {
            q: [0.0, 0.0, 0.0, 1.0],
            p: [0.0, 0.0, 0.0],
            s: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    pub parent: i32,
    pub world_bind: PrsTransform,
    pub inv_bind: PrsTransform,
    pub local_bind: PrsTransform,
}

#[derive(Clone, Copy, Debug)]
pub struct FatVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u8; 4],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VertInfluence {
    pub bone_idx: [u8; 3],
    pub weight: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct SubObject {
    pub flags: u32,
    pub mat_name: String,
    pub obj_name: String,
    pub vertices: Vec<FatVertex>,
    pub influences: Vec<VertInfluence>,
    pub indices: Vec<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum AlphaMode {
    Opaque = 0,
    AlphaTest = 1,
    AlphaBlend = 2,
    Additive = 3,
}

impl AlphaMode {
    #[inline]
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Opaque),
            1 => Some(Self::AlphaTest),
            2 => Some(Self::AlphaBlend),
            3 => Some(Self::Additive),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SubMaterial {
    pub flags: u32,
    pub shader_map_sno: i32,
    pub diffuse_sno: Option<i32>,
    pub lightmap_sno: Option<i32>,
    pub env_sno: Option<i32>,
    pub specular_sno: Option<i32>,
    pub textures: Vec<(i32, i32)>,
    pub tex_slots: Vec<MatTexSlot>,
}

impl SubMaterial {
    /// Return the first texture slot matching `stage`, including its UV scale.
    pub fn slot(&self, stage: i32) -> Option<MatTexSlot> {
        self.tex_slots.iter().copied().find(|s| s.stage == stage)
    }

    pub fn classify_alpha(&self, shader_map_name: Option<&str>) -> AlphaMode {
        let Some(name) = shader_map_name else {
            return AlphaMode::Opaque;
        };
        let l = name.to_ascii_lowercase();
        if l.contains("additive") || l.contains("add_") || l.contains("add2x") || l.contains("glow")
        {
            AlphaMode::Additive
        } else if l.contains("alphatest") || l.contains("foliage") {
            AlphaMode::AlphaTest
        } else if l.contains("transparent")
            || l.contains("blend")
            || l.contains("alpha")
            || l.contains("water")
            || l.contains("glass")
            || l.contains("puddle")
            || l.contains("decal")
        {
            AlphaMode::AlphaBlend
        } else {
            AlphaMode::Opaque
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppearanceMaterial {
    pub name: String,
    /// Indexed by `look_index` (`0..looks.len()`).
    pub submaterials: Vec<SubMaterial>,
}

#[derive(Clone, Debug)]
pub struct Appearance {
    pub version: u32,
    pub sno_id: i32,
    pub flags: u32,
    pub bones: Vec<Bone>,
    pub subobjects: Vec<SubObject>,
    pub looks: Vec<String>,
    pub materials: Vec<AppearanceMaterial>,
}

impl Appearance {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x1E0 {
            return Err(FormatError::Invalid("Appearance SNO too short".into()));
        }
        let flags = read_u32(buf, 0x20)?;
        let n_bones = read_u32(buf, 0x24)? as usize;
        let ser_bones = SerData::read(buf, 0x28)?;
        let n_sub = read_u32(buf, 0xA8)? as usize;
        let ser_sub = SerData::read(buf, 0xAC)?;
        let n_looks = read_u32(buf, 0x1B0)? as usize;
        let n_mats = read_u32(buf, 0x1B4)? as usize;
        let ser_mats = SerData::read(buf, 0x1B8)?;
        let ser_looks = SerData::read(buf, 0x1C8)?;

        let bones_bytes = ser_bones.slice(buf)?;
        let mut bones = Vec::with_capacity(n_bones);
        if n_bones > 0 && bones_bytes.len() >= n_bones * BONE_STRIDE {
            let read_prs = |off: usize| -> Result<PrsTransform> {
                let s = read_f32(bones_bytes, off + 28)?;
                Ok(PrsTransform {
                    q: [
                        read_f32(bones_bytes, off)?,
                        read_f32(bones_bytes, off + 4)?,
                        read_f32(bones_bytes, off + 8)?,
                        read_f32(bones_bytes, off + 12)?,
                    ],
                    p: [
                        read_f32(bones_bytes, off + 16)?,
                        read_f32(bones_bytes, off + 20)?,
                        read_f32(bones_bytes, off + 24)?,
                    ],
                    s: if s.is_finite() && s.abs() > 1e-6 {
                        s
                    } else {
                        1.0
                    },
                })
            };
            for i in 0..n_bones {
                let p = i * BONE_STRIDE;
                bones.push(Bone {
                    name: read_fixed_str(bones_bytes, p, 64)?,
                    parent: read_i32(bones_bytes, p + 64)?,
                    world_bind: read_prs(p + 0x6C)?,
                    inv_bind: read_prs(p + 0x8C)?,
                    local_bind: read_prs(p + 0xAC)?,
                });
            }
        }

        let looks_bytes = ser_looks.slice(buf)?;
        let mut looks = Vec::with_capacity(n_looks);
        if n_looks > 0 && looks_bytes.len() >= n_looks * LOOK_STRIDE {
            for i in 0..n_looks {
                looks.push(read_fixed_str(looks_bytes, i * LOOK_STRIDE, LOOK_STRIDE)?);
            }
        }

        let mats_bytes = ser_mats.slice(buf)?;
        let mut materials = Vec::with_capacity(n_mats);
        if n_mats > 0 && mats_bytes.len() >= n_mats * MATERIAL_STRIDE {
            for i in 0..n_mats {
                let mp = i * MATERIAL_STRIDE;
                let name = read_fixed_str(mats_bytes, mp, 128)?;
                let ser_sm = SerData::read(mats_bytes, mp + 128)?;
                let sm_bytes = ser_sm.slice(buf)?;
                let sm_count = sm_bytes.len() / SUBMATERIAL_STRIDE;
                let mut submaterials = Vec::with_capacity(sm_count);
                for li in 0..sm_count {
                    let sp = li * SUBMATERIAL_STRIDE;
                    let sm_flags = read_u32(sm_bytes, sp)?;
                    let shader_map_sno = read_i32(sm_bytes, sp + 0x18)?;
                    let ser_tex = SerData::read(sm_bytes, sp + 0x64)?;
                    let tex_bytes = ser_tex.slice(buf).unwrap_or(&[]);
                    let nt = tex_bytes.len() / MAT_TEX_STRIDE;
                    let mut textures = Vec::with_capacity(nt);
                    let mut tex_slots = Vec::with_capacity(nt);
                    let mut diffuse_sno = None;
                    let mut lightmap_sno = None;
                    let mut env_sno = None;
                    let mut specular_sno = None;
                    for ti in 0..nt {
                        let tp = ti * MAT_TEX_STRIDE;
                        let stage = read_i32(tex_bytes, tp)?;
                        let tsid = read_i32(tex_bytes, tp + 8)?;
                        let raw_su = read_f32(tex_bytes, tp + 0x10)?;
                        let raw_sv = read_f32(tex_bytes, tp + 0x24)?;
                        let su = if raw_su.is_finite() && raw_su.abs() > 1e-6 {
                            raw_su
                        } else {
                            1.0
                        };
                        let sv = if raw_sv.is_finite() && raw_sv.abs() > 1e-6 {
                            raw_sv
                        } else {
                            1.0
                        };
                        if tsid > 0 {
                            textures.push((stage, tsid));
                            tex_slots.push(MatTexSlot {
                                stage,
                                sno_id: tsid,
                                uv_scale: [su, sv],
                            });
                            match stage {
                                tex_stage::DIFFUSE if diffuse_sno.is_none() => {
                                    diffuse_sno = Some(tsid)
                                }
                                tex_stage::LIGHTMAP if lightmap_sno.is_none() => {
                                    lightmap_sno = Some(tsid)
                                }
                                tex_stage::ENV_MAP if env_sno.is_none() => env_sno = Some(tsid),
                                tex_stage::SPECULAR if specular_sno.is_none() => {
                                    specular_sno = Some(tsid)
                                }
                                _ => {}
                            }
                        }
                    }
                    submaterials.push(SubMaterial {
                        flags: sm_flags,
                        shader_map_sno,
                        diffuse_sno,
                        lightmap_sno,
                        env_sno,
                        specular_sno,
                        textures,
                        tex_slots,
                    });
                }
                materials.push(AppearanceMaterial { name, submaterials });
            }
        }

        let sub_bytes = ser_sub.slice(buf)?;
        let mut subobjects = Vec::with_capacity(n_sub);
        if n_sub > 0 && sub_bytes.len() >= n_sub * SUBOBJECT_STRIDE {
            for i in 0..n_sub {
                let p = i * SUBOBJECT_STRIDE;
                let sflags = read_u32(sub_bytes, p)?;
                let nv = read_u32(sub_bytes, p + 4)? as usize;
                let ser_verts = SerData::read(sub_bytes, p + 8)?;
                let ser_inf = SerData::read(sub_bytes, p + 0x18)?;
                let ni = read_u32(sub_bytes, p + 0x28)? as usize;
                let ser_idx = SerData::read(sub_bytes, p + 0x2C)?;
                let mat_name = read_fixed_str(sub_bytes, p + 0x5C, 128)?;
                let obj_name = read_fixed_str(sub_bytes, p + 0xDC, 128)?;

                let vbytes = ser_verts.slice(buf)?;
                let actual_nv = nv.min(vbytes.len() / FAT_VERTEX_STRIDE);
                let mut vertices = Vec::with_capacity(actual_nv);
                for vi in 0..actual_nv {
                    let vp = vi * FAT_VERTEX_STRIDE;
                    let pos = [
                        read_f32(vbytes, vp)?,
                        read_f32(vbytes, vp + 4)?,
                        read_f32(vbytes, vp + 8)?,
                    ];
                    let nx = (vbytes[vp + 12] as f32 - 127.0) / 127.0;
                    let ny = (vbytes[vp + 13] as f32 - 127.0) / 127.0;
                    let nz = (vbytes[vp + 14] as f32 - 127.0) / 127.0;
                    let nlen = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
                    let color = [
                        vbytes[vp + 16],
                        vbytes[vp + 17],
                        vbytes[vp + 18],
                        vbytes[vp + 19],
                    ];
                    let u0 = (read_u16(vbytes, vp + 24)? as f32 - 32768.0) / 512.0;
                    let v0 = (read_u16(vbytes, vp + 26)? as f32 - 32768.0) / 512.0;
                    let u1 = (read_u16(vbytes, vp + 28)? as f32 - 32768.0) / 8192.0;
                    let v1 = (read_u16(vbytes, vp + 30)? as f32 - 32768.0) / 8192.0;
                    vertices.push(FatVertex {
                        pos,
                        normal: [nx / nlen, ny / nlen, nz / nlen],
                        color,
                        uv0: [u0, v0],
                        uv1: [u1, v1],
                    });
                }

                let mut influences = Vec::new();
                if ser_inf.size > 0 {
                    if let Ok(ibytes) = ser_inf.slice(buf) {
                        let actual_ni = actual_nv.min(ibytes.len() / VERT_INFLUENCE_STRIDE);
                        influences.reserve(actual_ni);
                        for vi in 0..actual_ni {
                            let ip = vi * VERT_INFLUENCE_STRIDE;
                            let mut inf = VertInfluence::default();
                            for k in 0..3 {
                                inf.bone_idx[k] = read_u32(ibytes, ip + k * 8)?.min(255) as u8;
                                inf.weight[k] = read_f32(ibytes, ip + k * 8 + 4)?;
                            }
                            influences.push(inf);
                        }
                    }
                }

                let idx_bytes = ser_idx.slice(buf)?;
                let actual_idx = ni.min(idx_bytes.len() / 2);
                let mut indices = Vec::with_capacity(actual_idx);
                for ii in 0..actual_idx {
                    indices.push(read_u16(idx_bytes, ii * 2)?);
                }

                subobjects.push(SubObject {
                    flags: sflags,
                    mat_name,
                    obj_name,
                    vertices,
                    influences,
                    indices,
                });
            }
        }

        Ok(Self {
            version,
            sno_id,
            flags,
            bones,
            subobjects,
            looks,
            materials,
        })
    }

    pub fn material_for_look(&self, mat_name: &str, look_idx: usize) -> Option<&SubMaterial> {
        let mat = self
            .materials
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(mat_name))?;
        mat.submaterials
            .get(look_idx)
            .or_else(|| mat.submaterials.first())
    }

    pub fn total_vertices(&self) -> usize {
        self.subobjects.iter().map(|s| s.vertices.len()).sum()
    }

    pub fn total_triangles(&self) -> usize {
        self.subobjects.iter().map(|s| s.indices.len() / 3).sum()
    }

    /// Filter out death-gib / gore / alternate armor / cloth-only subobjects for a clean default character/prop preview.
    pub fn is_default_visible(sub: &SubObject) -> bool {
        if sub.indices.len() < 3 || sub.vertices.is_empty() {
            return false;
        }
        let l = sub.obj_name.to_ascii_lowercase();
        let ml = sub.mat_name.to_ascii_lowercase();
        if l.contains("decap")
            || l.contains("dismember")
            || l.contains("splitshape")
            || l.contains("wrath_")
            || l.contains("collision")
            || l.contains("shadowproxy")
            || l.contains("onebatch_geoshape")
            || l.contains("skeleton_geoshape")
            || l.contains("skeletonshape_")
            || l.contains("skeleton_mat")
            || l.contains("naked_geoshape")
            || l.contains("fx_emitter")
            || l.contains("glow_emitter")
            || l.contains("occlud")
            || l.contains("nodraw")
            || l.contains("blocker")
            || l.contains("fogplane")
            || ml.contains("invis")
            || ml.contains("nodraw")
            || ml.contains("collision")
        {
            return false;
        }
        // For multi-tier player rigs (NKD/LIT/MED/HVY), keep HVY or NKD (skip duplicate tiers)
        if l.starts_with("n_bts_")
            || l.starts_with("n_glv_")
            || l.starts_with("n_leg_")
            || l.starts_with("n_trs_")
        {
            return l.contains("_nkd");
        }
        if l.starts_with("hair_hlm") || l.starts_with("hair_nkd") {
            return false;
        }
        true
    }

    /// Classify a hero subobject for multi-tier 3D paperdoll armor swapping.
    /// Returns `None` if the subobject should be excluded (gibs/skeleton/effect shells/duplicate variants),
    /// `Some(0)` if always visible (hair/face/base), or `Some((part << 2) | tier)` where:
    /// - `part`: `1` = Chest (`n_trs_`), `2` = Legs (`n_leg_`), `3` = Gloves (`n_glv_`), `4` = Boots (`n_bts_`)
    /// - `tier`: `0` = NKD, `1` = LIT, `2` = MED, `3` = HVY
    pub fn hero_paperdoll_tag(sub: &SubObject) -> Option<u8> {
        if sub.indices.len() < 3 || sub.vertices.is_empty() {
            return None;
        }
        let l = sub.obj_name.to_ascii_lowercase();
        let ml = sub.mat_name.to_ascii_lowercase();
        if l == "hc"
            || l.contains("decap")
            || l.contains("dismember")
            || l.contains("splitshape")
            || l.contains("wrath_")
            || l.contains("collision")
            || l.contains("shadowproxy")
            || l.contains("onebatch")
            || ml.contains("onebatch")
            || l.contains("skeleton")
            || ml.contains("skeleton")
            || l.contains("naked_geoshape")
            || l.contains("fx_emitter")
            || l.contains("glow_emitter")
            || l.contains("occlud")
            || l.contains("nodraw")
            || l.contains("blocker")
            || l.contains("fogplane")
            || l.contains("archon")
            || l.contains("stonearmour")
            || l.contains("mirror_geo")
            || l.contains("epiphany_")
            || l.contains("ironskin_")
            || l.contains("vengeance_")
            || l.contains("bonearmor")
            || l.contains("muscle_mesh")
            || l.contains("organs_mesh")
            || l.contains("dead_geo")
            || ml.contains("invis")
            || ml.contains("nodraw")
            || ml.contains("collision")
        {
            return None;
        }
        if l.starts_with("hair_hlm") {
            return None;
        }
        let part = if l.starts_with("n_trs_") {
            // Skip class-cloak duplicates (`n_trs_cls_*`) and Monk B/C torso variants (`_bshape`, `_cshape`)
            if l.starts_with("n_trs_cls_")
                || l.contains("_bshape")
                || l.contains("_b_cloth")
                || l.contains("_cshape")
                || l.contains("_c_cloth")
            {
                return None;
            }
            1u8
        } else if l.starts_with("n_leg_") {
            2u8
        } else if l.starts_with("n_glv_") {
            3u8
        } else if l.starts_with("n_bts_") {
            4u8
        } else {
            return Some(0);
        };
        let tier = if l.contains("_nkd") {
            0u8
        } else if l.contains("_lit") {
            1u8
        } else if l.contains("_med") {
            2u8
        } else if l.contains("_hvy") {
            3u8
        } else {
            return None;
        };
        Some((part << 2) | tier)
    }
}
