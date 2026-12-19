//! 30 Hz staggered CPU linear-blend skinning (3 weights/vertex) over `BufferUsage::Dynamic` VBOs.
//!
//! Keeps GLES 3.0 / Mali-G31 shaders unchanged and avoids UBO bone-palette limits while
//! exposing per-frame weapon-attachment transforms (`right_weapon_local`).

use game_kit_gfx::{
    slice_as_bytes, BufferDesc, BufferId, BufferKind, BufferUsage, GfxDevice, TextureId,
};
use game_kit_pack::texpack::TexturePack;
use game_kit_pack::Aabb;
use opend3_formats::appearance::AlphaMode;
use opend3_pack::{PackedAnimClip, PackedAppearance, PackedBone, PackedSkin, PackedVertex};

use crate::math::{from_quat_pos_scale, Mat4};
use crate::{GpuAppearance, GpuSubMesh, MeshVertex, Renderer};

#[derive(Clone, Copy)]
struct Prs {
    q: [f32; 4], // xyzw
    p: [f32; 3],
    s: f32,
}

impl Default for Prs {
    fn default() -> Self {
        Self {
            q: [0.0, 0.0, 0.0, 1.0],
            p: [0.0; 3],
            s: 1.0,
        }
    }
}

/// Shared immutable bind-pose template for one animated `Appearance`.
pub struct SkinTemplate {
    pub sno_id: i32,
    pub bounds: Aabb,
    pub bones: Vec<PackedBone>,
    pub right_weapon_bone: i16,
    pub left_weapon_bone: i16,
    submeshes: Vec<SkinSubTemplate>,
}

struct SkinSubTemplate {
    bind_verts: Vec<PackedVertex>,
    skin: Vec<PackedSkin>,
    ibo: BufferId,
    index_count: u32,
    diffuse: TextureId,
    lightmap: Option<TextureId>,
    alpha_mode: AlphaMode,
    armor_tag: u8,
    bounds: Aabb,
}

impl SkinTemplate {
    pub fn from_packed(
        renderer: &mut Renderer,
        gpu: &mut GfxDevice,
        tex_pack: &TexturePack,
        app: &PackedAppearance,
    ) -> Result<Self, String> {
        let mut submeshes = Vec::with_capacity(app.submeshes.len());
        for sm in &app.submeshes {
            if sm.indices.len() < 3 || sm.vertices.is_empty() {
                continue;
            }
            let ibo = gpu.create_buffer(&BufferDesc {
                kind: BufferKind::Index,
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&sm.indices)),
                label: "skin_ibo",
            })?;
            let diffuse = sm
                .diffuse_key
                .as_deref()
                .and_then(|k| {
                    renderer.get_or_load_packed_texture(gpu, tex_pack, k, sm.clamp_diffuse)
                })
                .unwrap_or(renderer.white_tex());
            let lightmap = sm
                .lightmap_key
                .as_deref()
                .and_then(|k| renderer.get_or_load_packed_texture(gpu, tex_pack, k, true));
            submeshes.push(SkinSubTemplate {
                bind_verts: sm.vertices.clone(),
                skin: sm.skin.clone(),
                ibo,
                index_count: sm.indices.len() as u32,
                diffuse,
                lightmap,
                alpha_mode: sm.alpha_mode,
                armor_tag: sm.armor_tag,
                bounds: pad_bounds(sm.bounds),
            });
        }
        Ok(Self {
            sno_id: app.sno_id,
            bounds: pad_bounds(app.bounds),
            bones: app.bones.clone(),
            right_weapon_bone: app.right_weapon_bone,
            left_weapon_bone: app.left_weapon_bone,
            submeshes,
        })
    }

    pub fn collect_textures(&self, out: &mut std::collections::HashSet<TextureId>) {
        for sm in &self.submeshes {
            out.insert(sm.diffuse);
            if let Some(lm) = sm.lightmap {
                out.insert(lm);
            }
        }
    }

    pub fn destroy(self, gpu: &mut GfxDevice) {
        for sm in self.submeshes {
            gpu.destroy_buffer(sm.ibo);
        }
    }
}

/// Per-character skinned GPU instance owning `BufferUsage::Dynamic` vertex buffers.
/// Shared index buffers and textures are owned by [`SkinTemplate`] and [`Renderer`].
pub struct SkinInstance {
    pub appearance: GpuAppearance,
    pub right_weapon_local: Option<Mat4>,
    pub left_weapon_local: Option<Mat4>,
    /// Optional per-submesh vertex dye colors (`[r, g, b, 255]`) for paperdoll gear tinting.
    pub submesh_colors: Vec<[u8; 4]>,
    scratch: Vec<Vec<MeshVertex>>,
    local_pose: Vec<Prs>,
    prev_local_pose: Vec<Prs>,
    world_pose: Vec<Prs>,
    skin_mats: Vec<[[f32; 4]; 3]>,
    last_eval_sec: f64,
    last_clip_sno: i32,
    blend_t: f32,
    blend_dur: f32,
    last_norm_phase: f32,
    phase: u32,
}

impl SkinInstance {
    pub fn new(gpu: &mut GfxDevice, tmpl: &SkinTemplate, phase: u32) -> Result<Self, String> {
        let mut submeshes = Vec::with_capacity(tmpl.submeshes.len());
        let mut scratch = Vec::with_capacity(tmpl.submeshes.len());
        let mut total_vertices = 0usize;
        let mut total_triangles = 0usize;
        for sm in &tmpl.submeshes {
            let init: Vec<MeshVertex> = sm
                .bind_verts
                .iter()
                .map(|v| MeshVertex {
                    pos: v.pos,
                    normal: v.normal,
                    uv0: v.uv0,
                    uv1: v.uv1,
                    color: [255, 255, 255, 255],
                })
                .collect();
            let vbo = gpu.create_buffer(&BufferDesc {
                kind: BufferKind::Vertex,
                usage: BufferUsage::Dynamic,
                size: init.len() * std::mem::size_of::<MeshVertex>(),
                data: Some(slice_as_bytes(&init)),
                label: "skin_vbo",
            })?;
            total_vertices += init.len();
            total_triangles += (sm.index_count / 3) as usize;
            submeshes.push(GpuSubMesh {
                vbo,
                ibo: sm.ibo,
                index_count: sm.index_count,
                vertex_count: init.len() as u32,
                diffuse: sm.diffuse,
                lightmap: sm.lightmap,
                alpha_mode: sm.alpha_mode,
                armor_tag: sm.armor_tag,
                visible: sm.armor_tag == 0 || (sm.armor_tag & 3) == 1,
                bounds: sm.bounds,
                mat_name: String::new(),
                obj_name: String::new(),
            });
            scratch.push(init);
        }
        let nb = tmpl.bones.len();
        Ok(Self {
            appearance: GpuAppearance {
                sno_id: tmpl.sno_id,
                submeshes,
                bounds: tmpl.bounds,
                total_vertices,
                total_triangles,
            },
            right_weapon_local: None,
            left_weapon_local: None,
            submesh_colors: Vec::new(),
            scratch,
            local_pose: vec![Prs::default(); nb],
            prev_local_pose: vec![Prs::default(); nb],
            world_pose: vec![Prs::default(); nb],
            skin_mats: vec![[[0.0; 4]; 3]; nb],
            last_eval_sec: -10.0,
            last_clip_sno: -1,
            blend_t: 1.0,
            blend_dur: 0.12,
            last_norm_phase: 0.0,
            phase,
        })
    }

    /// Toggle 3D paperdoll armor tiers (`[chest, legs, gloves, boots]`, each `0=NKD..=3=HVY`).
    /// Returns `true` if any submesh visibility changed (so the caller can force an immediate skin update).
    pub fn set_armor_tiers(&mut self, tiers: [u8; 4]) -> bool {
        let mut changed = false;
        for sm in &mut self.appearance.submeshes {
            let want = if sm.armor_tag == 0 {
                true
            } else {
                let part = (sm.armor_tag >> 2) as usize;
                let tier = sm.armor_tag & 3;
                if (1..=4).contains(&part) {
                    tiers[part - 1].min(3) == tier
                } else {
                    true
                }
            };
            if sm.visible != want {
                sm.visible = want;
                changed = true;
            }
        }
        changed
    }

    /// Evaluate and upload skinned vertices at up to 30 Hz (staggered across `frame_idx`),
    /// with smooth cross-fade blending on clip transitions. Returns `true` when crossing a
    /// canonical animation event phase (`0.35` or `0.85`).
    #[allow(clippy::too_many_arguments)]
    pub fn update_staggered(
        &mut self,
        gpu: &mut GfxDevice,
        tmpl: &SkinTemplate,
        clip: &PackedAnimClip,
        clip_time: f32,
        looping: bool,
        now_sec: f64,
        frame_idx: u32,
        force: bool,
    ) -> bool {
        if tmpl.bones.is_empty() || clip.frame_count == 0 {
            return false;
        }
        let clip_changed = self.last_clip_sno != clip.anim_sno;
        let blending = self.blend_t < self.blend_dur;
        let stale = now_sec - self.last_eval_sec >= (1.0 / 30.0);
        let my_slot = ((frame_idx.wrapping_add(self.phase)) & 1) == 0;
        if !force && !clip_changed && !blending && (!stale || !my_slot) {
            return false;
        }
        let dt = ((now_sec - self.last_eval_sec) as f32).clamp(0.0, 0.1);
        if clip_changed && self.last_clip_sno != -1 && !force {
            self.prev_local_pose.copy_from_slice(&self.local_pose);
            self.blend_t = 0.0;
        } else if blending {
            self.blend_t = (self.blend_t + dt).min(self.blend_dur);
        }
        self.last_eval_sec = now_sec;
        self.last_clip_sno = clip.anim_sno;

        let nb = tmpl.bones.len();
        for i in 0..nb {
            let b = tmpl.bones[i];
            self.local_pose[i] = Prs {
                q: b.local_q,
                p: b.local_p,
                s: b.local_s,
            };
        }

        let max_f = clip.frame_count.saturating_sub(1) as f32;
        let f = if max_f <= 0.0 {
            0.0
        } else if looping {
            (clip_time * clip.fps).rem_euclid(max_f)
        } else {
            (clip_time * clip.fps).clamp(0.0, max_f)
        };
        let f0 = f.floor() as usize;
        let f1 = (f0 + 1).min(clip.frame_count as usize - 1);
        let t = f - f.floor();

        for tr in &clip.tracks {
            let bi = tr.bone_idx as usize;
            if bi >= nb {
                continue;
            }
            let lp = &mut self.local_pose[bi];
            if tr.trans.len() == 1 {
                lp.p = tr.trans[0];
            } else if f1 < tr.trans.len() {
                let a = tr.trans[f0];
                let b = tr.trans[f1];
                lp.p = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
            }
            if tr.rot.len() == 1 {
                lp.q = unpack_quat(tr.rot[0]);
            } else if f1 < tr.rot.len() {
                lp.q = nlerp_quat(unpack_quat(tr.rot[f0]), unpack_quat(tr.rot[f1]), t);
            }
            if tr.scale.len() == 1 {
                lp.s = tr.scale[0];
            } else if f1 < tr.scale.len() {
                lp.s = tr.scale[f0] + (tr.scale[f1] - tr.scale[f0]) * t;
            }
        }

        if self.blend_t < self.blend_dur && self.blend_dur > 1e-4 {
            let w = (self.blend_t / self.blend_dur).clamp(0.0, 1.0);
            for i in 0..nb {
                let a = self.prev_local_pose[i];
                let b = self.local_pose[i];
                self.local_pose[i] = Prs {
                    q: nlerp_quat(a.q, b.q, w),
                    p: [
                        a.p[0] + (b.p[0] - a.p[0]) * w,
                        a.p[1] + (b.p[1] - a.p[1]) * w,
                        a.p[2] + (b.p[2] - a.p[2]) * w,
                    ],
                    s: a.s + (b.s - a.s) * w,
                };
            }
        }

        let norm_phase = if max_f > 0.0 { f / max_f } else { 0.0 };
        let event_hit = !clip_changed
            && ((self.last_norm_phase < 0.35 && norm_phase >= 0.35)
                || (self.last_norm_phase < 0.85 && norm_phase >= 0.85));
        self.last_norm_phase = norm_phase;

        for i in 0..nb {
            let par = tmpl.bones[i].parent;
            let lp = self.local_pose[i];
            self.world_pose[i] = if par >= 0 && (par as usize) < i {
                prs_mul(self.world_pose[par as usize], lp)
            } else {
                lp
            };
        }

        if tmpl.right_weapon_bone >= 0 && (tmpl.right_weapon_bone as usize) < nb {
            let wp = self.world_pose[tmpl.right_weapon_bone as usize];
            self.right_weapon_local = Some(from_quat_pos_scale(wp.q, wp.p, wp.s));
        }
        if tmpl.left_weapon_bone >= 0 && (tmpl.left_weapon_bone as usize) < nb {
            let wp = self.world_pose[tmpl.left_weapon_bone as usize];
            self.left_weapon_local = Some(from_quat_pos_scale(wp.q, wp.p, wp.s));
        }

        for i in 0..nb {
            let b = tmpl.bones[i];
            let inv = Prs {
                q: b.inv_bind_q,
                p: b.inv_bind_p,
                s: b.inv_bind_s,
            };
            let delta = prs_mul(self.world_pose[i], inv);
            self.skin_mats[i] = prs_to_mat3x4(delta);
        }

        for (si, sm) in tmpl.submeshes.iter().enumerate() {
            if !self.appearance.submeshes[si].visible || sm.skin.len() != sm.bind_verts.len() {
                continue;
            }
            let out = &mut self.scratch[si];
            let sub_col = self
                .submesh_colors
                .get(si)
                .copied()
                .unwrap_or([255, 255, 255, 255]);
            for (vi, (bv, sk)) in sm.bind_verts.iter().zip(&sm.skin).enumerate() {
                out[vi].color = sub_col;
                let w0 = sk.weight[0] as f32;
                let w1 = sk.weight[1] as f32;
                let w2 = sk.weight[2] as f32;
                let wsum = w0 + w1 + w2;
                if wsum <= 0.0 {
                    out[vi].pos = bv.pos;
                    out[vi].normal = bv.normal;
                    continue;
                }
                let inv_w = 1.0 / wsum;
                let mut px = 0.0f32;
                let mut py = 0.0f32;
                let mut pz = 0.0f32;
                let mut nx = 0.0f32;
                let mut ny = 0.0f32;
                let mut nz = 0.0f32;
                for k in 0..3 {
                    let wk = sk.weight[k] as f32;
                    if wk <= 0.0 {
                        continue;
                    }
                    let bi = (sk.bone_idx[k] as usize).min(nb - 1);
                    let m = &self.skin_mats[bi];
                    let f = wk * inv_w;
                    px +=
                        (m[0][0] * bv.pos[0] + m[0][1] * bv.pos[1] + m[0][2] * bv.pos[2] + m[0][3])
                            * f;
                    py +=
                        (m[1][0] * bv.pos[0] + m[1][1] * bv.pos[1] + m[1][2] * bv.pos[2] + m[1][3])
                            * f;
                    pz +=
                        (m[2][0] * bv.pos[0] + m[2][1] * bv.pos[1] + m[2][2] * bv.pos[2] + m[2][3])
                            * f;
                    nx +=
                        (m[0][0] * bv.normal[0] + m[0][1] * bv.normal[1] + m[0][2] * bv.normal[2])
                            * f;
                    ny +=
                        (m[1][0] * bv.normal[0] + m[1][1] * bv.normal[1] + m[1][2] * bv.normal[2])
                            * f;
                    nz +=
                        (m[2][0] * bv.normal[0] + m[2][1] * bv.normal[1] + m[2][2] * bv.normal[2])
                            * f;
                }
                let nl = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
                out[vi].pos = [px, py, pz];
                out[vi].normal = [nx / nl, ny / nl, nz / nl];
            }
            gpu.update_buffer(self.appearance.submeshes[si].vbo, slice_as_bytes(out));
        }
        event_hit
    }

    pub fn destroy(self, gpu: &mut GfxDevice) {
        for sm in self.appearance.submeshes {
            gpu.destroy_buffer(sm.vbo);
        }
    }
}

fn pad_bounds(b: Aabb) -> Aabb {
    if !b.is_valid() {
        return Aabb {
            min: [-4.0, -4.0, -1.0],
            max: [4.0, 4.0, 9.0],
        };
    }
    Aabb {
        min: [b.min[0] - 3.5, b.min[1] - 3.5, b.min[2] - 2.0],
        max: [b.max[0] + 3.5, b.max[1] + 3.5, b.max[2] + 2.0],
    }
}

#[inline]
fn unpack_quat(q: [i16; 4]) -> [f32; 4] {
    [
        q[0] as f32 * (1.0 / 32767.0),
        q[1] as f32 * (1.0 / 32767.0),
        q[2] as f32 * (1.0 / 32767.0),
        q[3] as f32 * (1.0 / 32767.0),
    ]
}

#[inline]
fn nlerp_quat(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    if a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3] < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    let r = [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ];
    let l = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3])
        .sqrt()
        .max(1e-6);
    [r[0] / l, r[1] / l, r[2] / l, r[3] / l]
}

#[inline]
fn prs_mul(a: Prs, b: Prs) -> Prs {
    let [ax, ay, az, aw] = a.q;
    let [bx, by, bz, bw] = b.q;
    let q = [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ];
    let [vx, vy, vz] = b.p;
    let tx = 2.0 * (ay * vz - az * vy);
    let ty = 2.0 * (az * vx - ax * vz);
    let tz = 2.0 * (ax * vy - ay * vx);
    let rx = vx + aw * tx + ay * tz - az * ty;
    let ry = vy + aw * ty + az * tx - ax * tz;
    let rz = vz + aw * tz + ax * ty - ay * tx;
    Prs {
        q,
        p: [a.p[0] + rx * a.s, a.p[1] + ry * a.s, a.p[2] + rz * a.s],
        s: a.s * b.s,
    }
}

#[inline]
fn prs_to_mat3x4(t: Prs) -> [[f32; 4]; 3] {
    let [x, y, z, w] = t.q;
    let s = t.s;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    [
        [
            (1.0 - 2.0 * (yy + zz)) * s,
            (2.0 * (xy - wz)) * s,
            (2.0 * (xz + wy)) * s,
            t.p[0],
        ],
        [
            (2.0 * (xy + wz)) * s,
            (1.0 - 2.0 * (xx + zz)) * s,
            (2.0 * (yz - wx)) * s,
            t.p[1],
        ],
        [
            (2.0 * (xz - wy)) * s,
            (2.0 * (yz + wx)) * s,
            (1.0 - 2.0 * (xx + yy)) * s,
            t.p[2],
        ],
    ]
}
