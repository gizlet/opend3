//! Static chunk re-batching and QEM half-edge decimation for packed `Appearance` meshes.
//!
//! Uses `game-kit-pack::meshopt::decimate_qem_skinned` so both skeletal skinning data and
//! secondary `uv1` lightmap coordinates remap cleanly via surviving vertex indices without
//! collapsing across bone-group or `autoLM` UV-island seams.

use std::collections::{BTreeMap, HashMap};

use game_kit_pack::meshopt::{
    decimate_qem_skinned, pack_bone_group_signature, MeshVertex, QemConfig,
};
use game_kit_pack::Aabb;
use opend3_formats::appearance::{AlphaMode, Appearance};
use opend3_formats::casc::CascArchive;

use crate::anim::{extract_skeleton, PackedBone};
use crate::floor::FiveLayerRecipe;

const MAX_U16_VERTS: usize = 65_535;

#[derive(Clone, Copy, Debug)]
pub struct PackedVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PackedSkin {
    pub bone_idx: [u8; 3],
    pub weight: [u8; 3],
}

#[derive(Clone, Debug)]
pub struct PackedSubMesh {
    pub alpha_mode: AlphaMode,
    pub clamp_diffuse: bool,
    /// `0` = always visible; otherwise `(part << 2) | tier` (`part` 1..=4 = Chest/Legs/Gloves/Boots,
    /// `tier` 0..=3 = NKD/LIT/MED/HVY) for true 3D hero paperdoll armor swapping.
    pub armor_tag: u8,
    pub diffuse_key: Option<String>,
    pub lightmap_key: Option<String>,
    pub bounds: Aabb,
    pub vertices: Vec<PackedVertex>,
    /// Empty for static meshes; `skin.len() == vertices.len()` for skinned meshes (used in M2).
    pub skin: Vec<PackedSkin>,
    pub indices: Vec<u16>,
}

#[derive(Clone, Debug)]
pub struct PackedAppearance {
    pub sno_id: i32,
    pub bounds: Aabb,
    pub submeshes: Vec<PackedSubMesh>,
    pub bones: Vec<PackedBone>,
    pub right_weapon_bone: i16,
    pub left_weapon_bone: i16,
}

#[derive(Clone, Copy, Debug)]
pub struct MeshOptParams {
    pub is_scene: bool,
    /// When true (single-tile interiors), merge across the whole tile to minimize draw calls.
    pub single_tile: bool,
    /// When true (playable hero rigs), preserve all 4 sculpted 3D armor tiers (`NKD/LIT/MED/HVY`).
    pub keep_armor_tiers: bool,
    pub chunk_size: f32,
    pub qem_ratio: f32,
    pub qem_max_err: f64,
    pub floor_bake_size: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MeshOptStats {
    pub batches_before: usize,
    pub batches_after: usize,
    pub tris_before: usize,
    pub tris_after: usize,
}

#[derive(Clone, Debug)]
pub enum TextureSource {
    Diffuse { sno_id: i32, needs_alpha: bool },
    Lightmap { sno_id: i32 },
    BakedFloor { recipe: FiveLayerRecipe, size: u32 },
}

/// Deduplicated texture registry populated while optimizing appearances.
#[derive(Default)]
pub struct TextureQueue {
    pub items: BTreeMap<String, TextureSource>,
}

impl TextureQueue {
    pub fn add_diffuse(&mut self, sno_id: i32, needs_alpha: bool) -> String {
        let key = format!("tex/{sno_id}");
        match self.items.get_mut(&key) {
            Some(TextureSource::Diffuse {
                needs_alpha: existing,
                ..
            }) => {
                *existing |= needs_alpha;
            }
            None => {
                self.items.insert(
                    key.clone(),
                    TextureSource::Diffuse {
                        sno_id,
                        needs_alpha,
                    },
                );
            }
            _ => {}
        }
        key
    }

    pub fn add_lightmap(&mut self, sno_id: i32) -> String {
        let key = format!("lm/{sno_id}");
        self.items
            .entry(key.clone())
            .or_insert(TextureSource::Lightmap { sno_id });
        key
    }

    pub fn add_baked_floor(&mut self, recipe: FiveLayerRecipe, size: u32) -> String {
        let key = recipe.cache_key(size);
        self.items
            .entry(key.clone())
            .or_insert(TextureSource::BakedFloor { recipe, size });
        key
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BucketKey {
    bx: i32,
    by: i32,
    alpha_mode: AlphaMode,
    clamp_diffuse: bool,
    armor_tag: u8,
    is_floor: bool,
    diffuse_key: Option<String>,
    lightmap_key: Option<String>,
}

struct BucketData {
    verts: Vec<MeshVertex>,
    uv1: Vec<[f32; 2]>,
    skin: Vec<PackedSkin>,
    has_skin: bool,
    indices: Vec<u32>,
}

impl BucketData {
    fn new(has_skin: bool) -> Self {
        Self {
            verts: Vec::new(),
            uv1: Vec::new(),
            skin: Vec::new(),
            has_skin,
            indices: Vec::new(),
        }
    }
}

pub fn optimize_appearance(
    arc: &CascArchive,
    app: &Appearance,
    params: MeshOptParams,
    tex_queue: &mut TextureQueue,
    stats: &mut MeshOptStats,
) -> PackedAppearance {
    let include_all = !app.subobjects.iter().any(Appearance::is_default_visible);
    // Single-tile interiors (Cain's House, Inn, Cathedral) stay minimal in draw calls when
    // merged per tile; multi-tile exteriors keep `chunk_size` (e.g. 120u) for frustum culling.
    let eff_chunk = if params.is_scene && params.single_tile {
        params.chunk_size.max(240.0) * 4.0
    } else {
        params.chunk_size.max(16.0)
    };

    let mut buckets: HashMap<BucketKey, BucketData> = HashMap::new();

    for sub in &app.subobjects {
        if sub.indices.len() < 3 || sub.vertices.is_empty() {
            continue;
        }
        let armor_tag = if params.keep_armor_tiers {
            let Some(tag) = Appearance::hero_paperdoll_tag(sub) else {
                continue;
            };
            tag
        } else {
            if !include_all && !Appearance::is_default_visible(sub) {
                continue;
            }
            0
        };
        stats.batches_before += 1;
        stats.tris_before += sub.indices.len() / 3;

        let sm = app.material_for_look(&sub.mat_name, 0);
        let shader_name = sm.and_then(|m| arc.sno_name(m.shader_map_sno));
        let alpha_mode = sm
            .map(|m| m.classify_alpha(shader_name))
            .unwrap_or(AlphaMode::Opaque);
        let needs_alpha = alpha_mode != AlphaMode::Opaque;

        let (diffuse_key, clamp_diffuse, is_floor) =
            if let Some(recipe) = sm.and_then(|m| FiveLayerRecipe::from_material(m, shader_name)) {
                (
                    Some(tex_queue.add_baked_floor(recipe, params.floor_bake_size)),
                    true,
                    true,
                )
            } else {
                let dk = sm
                    .and_then(|m| m.diffuse_sno)
                    .map(|sid| tex_queue.add_diffuse(sid, needs_alpha));
                (dk, false, false)
            };
        if params.is_scene && diffuse_key.is_none() {
            continue;
        }

        let lightmap_key = sm
            .and_then(|m| m.lightmap_sno)
            .map(|sid| tex_queue.add_lightmap(sid));

        let sub_has_skin = !params.is_scene && sub.influences.len() == sub.vertices.len();

        // Remap map per (bx, by) within this subobject so shared vertices stay welded inside a bucket.
        let mut local_remaps: HashMap<(i32, i32), HashMap<u16, u32>> = HashMap::new();
        let nv = sub.vertices.len();

        for tri in sub.indices.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
            if (i0 as usize) >= nv || (i1 as usize) >= nv || (i2 as usize) >= nv {
                continue;
            }
            if i0 == i1 || i1 == i2 || i2 == i0 {
                continue;
            }
            let (bx, by) = if params.is_scene {
                let p0 = sub.vertices[i0 as usize].pos;
                let p1 = sub.vertices[i1 as usize].pos;
                let p2 = sub.vertices[i2 as usize].pos;
                let cx = (p0[0] + p1[0] + p2[0]) * (1.0 / 3.0);
                let cy = (p0[1] + p1[1] + p2[1]) * (1.0 / 3.0);
                (
                    (cx / eff_chunk).floor() as i32,
                    (cy / eff_chunk).floor() as i32,
                )
            } else {
                (0, 0)
            };

            let key = BucketKey {
                bx,
                by,
                alpha_mode,
                clamp_diffuse,
                armor_tag,
                is_floor,
                diffuse_key: diffuse_key.clone(),
                lightmap_key: lightmap_key.clone(),
            };
            let bucket = buckets
                .entry(key)
                .or_insert_with(|| BucketData::new(sub_has_skin));
            let remap = local_remaps.entry((bx, by)).or_default();

            for &orig_i in &[i0, i1, i2] {
                let dst_i = *remap.entry(orig_i).or_insert_with(|| {
                    let fv = sub.vertices[orig_i as usize];
                    let idx = bucket.verts.len() as u32;
                    bucket.verts.push(MeshVertex {
                        pos: fv.pos,
                        normal: fv.normal,
                        uv: fv.uv0,
                        color: [255, 255, 255, 255],
                    });
                    bucket.uv1.push(fv.uv1);
                    if bucket.has_skin {
                        let sk = if sub_has_skin {
                            let inf = sub.influences[orig_i as usize];
                            PackedSkin {
                                bone_idx: inf.bone_idx,
                                weight: [
                                    (inf.weight[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (inf.weight[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                                    (inf.weight[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                                ],
                            }
                        } else {
                            PackedSkin::default()
                        };
                        bucket.skin.push(sk);
                    }
                    idx
                });
                bucket.indices.push(dst_i);
            }
        }
    }

    let mut submeshes = Vec::with_capacity(buckets.len());
    let mut app_bounds = Aabb::EMPTY;

    // Sort bucket keys for deterministic output and minimal pipeline/texture switches.
    let mut sorted: Vec<(BucketKey, BucketData)> = buckets.into_iter().collect();
    sorted.sort_by(|(a, _), (b, _)| {
        a.alpha_mode
            .cmp(&b.alpha_mode)
            .then_with(|| a.armor_tag.cmp(&b.armor_tag))
            .then_with(|| a.bx.cmp(&b.bx))
            .then_with(|| a.by.cmp(&b.by))
            .then_with(|| a.diffuse_key.cmp(&b.diffuse_key))
            .then_with(|| a.lightmap_key.cmp(&b.lightmap_key))
    });

    for (key, mut b) in sorted {
        if b.indices.len() < 3 || b.verts.is_empty() {
            continue;
        }
        let orig_tris = b.indices.len() / 3;

        // Keep 5-layer terrain floors at full resolution so height stays locked to the NavMesh.
        if params.qem_ratio < 0.999 && !key.is_floor && orig_tris >= 24 {
            let mut aabb = Aabb::EMPTY;
            for v in &b.verts {
                aabb.expand(v.pos);
            }
            let origin = aabb.center();
            let cfg = QemConfig {
                target_ratio: params.qem_ratio.clamp(0.1, 1.0),
                max_err_dist: params.qem_max_err,
                origin,
                max_edge_len: if params.is_scene { 12.0 } else { 1.5 },
                pos_quant_scale: 100.0,
                edge_len_penalty: 0.001,
                min_normal_dot: 0.45,
                min_tri_area2: 1e-6,
                boundary_weight_mul: 24.0,
                min_tris: 24,
            };
            let groups = build_collapse_groups(&b.verts, &b.skin, b.has_skin);
            let (_new_aabb, old_ids) =
                decimate_qem_skinned(&mut b.verts, &mut b.indices, cfg, &groups);
            let new_uv1: Vec<[f32; 2]> = old_ids.iter().map(|&oi| b.uv1[oi as usize]).collect();
            b.uv1 = new_uv1;
            if b.has_skin {
                let new_skin: Vec<PackedSkin> =
                    old_ids.iter().map(|&oi| b.skin[oi as usize]).collect();
                b.skin = new_skin;
            }
        }

        if b.indices.len() < 3 || b.verts.is_empty() {
            continue;
        }

        // Split into <= 65,535-vertex submeshes so indices remain compact u16 on GLES 3.0.
        for chunk in split_u16_chunks(&b) {
            if chunk.indices.len() < 3 {
                continue;
            }
            app_bounds.merge(chunk.bounds);
            stats.batches_after += 1;
            stats.tris_after += chunk.indices.len() / 3;
            submeshes.push(PackedSubMesh {
                alpha_mode: key.alpha_mode,
                clamp_diffuse: key.clamp_diffuse,
                armor_tag: key.armor_tag,
                diffuse_key: key.diffuse_key.clone(),
                lightmap_key: key.lightmap_key.clone(),
                bounds: chunk.bounds,
                vertices: chunk.vertices,
                skin: chunk.skin,
                indices: chunk.indices,
            });
        }
    }

    if !app_bounds.is_valid() {
        app_bounds.expand([-1.0, -1.0, -1.0]);
        app_bounds.expand([1.0, 1.0, 1.0]);
    }

    let (bones, right_weapon_bone, left_weapon_bone) =
        if !params.is_scene && submeshes.iter().any(|s| !s.skin.is_empty()) {
            extract_skeleton(app)
        } else {
            (Vec::new(), -1, -1)
        };

    PackedAppearance {
        sno_id: app.sno_id,
        bounds: app_bounds,
        submeshes,
        bones,
        right_weapon_bone,
        left_weapon_bone,
    }
}

/// Tag vertices that must not collapse across each other:
/// - Skinned meshes: bone-group signatures from `game-kit-pack::meshopt`.
/// - Static meshes: `decimate_qem_skinned` already pairs coincident seam vertices (`mult == 2`)
///   and preserves open boundaries, so keeping group `0` lets seams simplify cleanly along edges
///   while still returning `old_vertex_indices` to remap `uv1` lightmap coordinates.
fn build_collapse_groups(verts: &[MeshVertex], skin: &[PackedSkin], has_skin: bool) -> Vec<u64> {
    if has_skin {
        return skin
            .iter()
            .map(|s| {
                pack_bone_group_signature(
                    [
                        s.bone_idx[0] as u16,
                        s.bone_idx[1] as u16,
                        s.bone_idx[2] as u16,
                        0,
                    ],
                    [
                        s.weight[0] as f32 / 255.0,
                        s.weight[1] as f32 / 255.0,
                        s.weight[2] as f32 / 255.0,
                        0.0,
                    ],
                )
            })
            .collect();
    }
    vec![0u64; verts.len()]
}

struct U16Chunk {
    bounds: Aabb,
    vertices: Vec<PackedVertex>,
    skin: Vec<PackedSkin>,
    indices: Vec<u16>,
}

fn split_u16_chunks(b: &BucketData) -> Vec<U16Chunk> {
    if b.verts.len() <= MAX_U16_VERTS {
        let mut bounds = Aabb::EMPTY;
        let vertices: Vec<PackedVertex> = b
            .verts
            .iter()
            .zip(&b.uv1)
            .map(|(v, &u1)| {
                bounds.expand(v.pos);
                PackedVertex {
                    pos: v.pos,
                    normal: v.normal,
                    uv0: v.uv,
                    uv1: u1,
                }
            })
            .collect();
        let indices: Vec<u16> = b.indices.iter().map(|&i| i as u16).collect();
        return vec![U16Chunk {
            bounds,
            vertices,
            skin: if b.has_skin {
                b.skin.clone()
            } else {
                Vec::new()
            },
            indices,
        }];
    }

    let mut out = Vec::new();
    let mut cur_verts = Vec::new();
    let mut cur_skin = Vec::new();
    let mut cur_idx = Vec::new();
    let mut cur_bounds = Aabb::EMPTY;
    let mut remap: HashMap<u32, u16> = HashMap::new();

    for tri in b.indices.as_chunks::<3>().0 {
        let missing = tri.iter().filter(|i| !remap.contains_key(i)).count();
        if cur_verts.len() + missing > MAX_U16_VERTS {
            out.push(U16Chunk {
                bounds: cur_bounds,
                vertices: std::mem::take(&mut cur_verts),
                skin: std::mem::take(&mut cur_skin),
                indices: std::mem::take(&mut cur_idx),
            });
            cur_bounds = Aabb::EMPTY;
            remap.clear();
        }
        for &src_i in tri {
            let dst = *remap.entry(src_i).or_insert_with(|| {
                let v = b.verts[src_i as usize];
                let u1 = b.uv1[src_i as usize];
                cur_bounds.expand(v.pos);
                let id = cur_verts.len() as u16;
                cur_verts.push(PackedVertex {
                    pos: v.pos,
                    normal: v.normal,
                    uv0: v.uv,
                    uv1: u1,
                });
                if b.has_skin {
                    cur_skin.push(b.skin[src_i as usize]);
                }
                id
            });
            cur_idx.push(dst);
        }
    }
    if !cur_idx.is_empty() {
        out.push(U16Chunk {
            bounds: cur_bounds,
            vertices: cur_verts,
            skin: cur_skin,
            indices: cur_idx,
        });
    }
    out
}
