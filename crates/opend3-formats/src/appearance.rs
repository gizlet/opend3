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
}

#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    pub parent: i32,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    AlphaTest,
    AlphaBlend,
    Additive,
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
}

impl SubMaterial {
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
            for i in 0..n_bones {
                let p = i * BONE_STRIDE;
                bones.push(Bone {
                    name: read_fixed_str(bones_bytes, p, 64)?,
                    parent: read_i32(bones_bytes, p + 64)?,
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
                    let mut diffuse_sno = None;
                    let mut lightmap_sno = None;
                    let mut env_sno = None;
                    let mut specular_sno = None;
                    for ti in 0..nt {
                        let tp = ti * MAT_TEX_STRIDE;
                        let stage = read_i32(tex_bytes, tp)?;
                        let tsid = read_i32(tex_bytes, tp + 8)?;
                        if tsid > 0 {
                            textures.push((stage, tsid));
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
            || l.contains("wrath_")
            || l.contains("collision")
            || l.contains("shadowproxy")
            || l.contains("onebatch_geoshape")
            || l.contains("skeleton_geoshape")
            || l.contains("skeletonshape_")
            || ml.contains("invis")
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
}
