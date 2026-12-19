//! Thin isometric renderer for `opend3` over `game-kit-gfx` (GL 3.3/GLES 3.0 + Vulkan 1.3)
//! using offline-compiled single-source WGSL shaders (`game-kit-shader`).

pub mod hud;
pub mod math;
pub mod particles;
#[rustfmt::skip]
mod shaders_gen;
pub mod skin;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use game_kit_gfx::{
    impl_gfx_pod, slice_as_bytes, Bindings, BlendState, BufferDesc, BufferId, BufferKind,
    BufferUsage, CullMode, DepthState, Filter, FrontFace, GfxDevice, IndexType, PassAction,
    PipelineDesc, PipelineId, Primitive, RenderTargetDesc, RenderTargetId, SamplerDesc, ShaderId,
    TextureDesc, TextureFormat, TextureId, TextureMip, VertexAttr, VertexBufferLayout,
    VertexFormat, VertexStep, Wrap,
};
use game_kit_pack::etc2::{decode_etc2_rgba, Etc2Format};
use game_kit_pack::texpack::TexturePack;
use game_kit_pack::Aabb;
use opend3_formats::appearance::{AlphaMode, Appearance};
use opend3_formats::casc::CascArchive;
use opend3_formats::texture::decode_texture_sno;
use opend3_pack::{PackedAppearance, FX_ATLAS_KEY, UI_ATLAS_KEY, UI_MENU_ATLAS_KEY};

use crate::hud::HudRenderer;
use crate::math::{mul_mat4, normalize3, transform_aabb, Frustum, Mat4, MAT4_IDENTITY};
use crate::particles::{ParticleOrient, ParticleQuad, MAX_PARTICLES_DESKTOP};

pub const MAX_POINT_LIGHTS: usize = 8;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub color: [u8; 4],
}
impl_gfx_pod!(MeshVertex);

#[derive(Clone, Copy)]
#[repr(C)]
pub struct FrameParams {
    pub view_proj: Mat4,
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub hemi_sky: [f32; 4],
    pub hemi_ground: [f32; 4],
    pub fog_color: [f32; 4],
    pub fog_params: [f32; 4],
    pub light_pos: [[f32; 4]; MAX_POINT_LIGHTS],
    pub light_color: [[f32; 4]; MAX_POINT_LIGHTS],
}
impl_gfx_pod!(FrameParams);

impl FrameParams {
    pub fn set_point_lights(&mut self, lights: &[([f32; 3], f32, [f32; 3])]) {
        let n = lights.len().min(MAX_POINT_LIGHTS);
        self.sun_dir[3] = n as f32;
        for i in 0..MAX_POINT_LIGHTS {
            if i < n {
                let (pos, radius, col) = lights[i];
                self.light_pos[i] = [pos[0], pos[1], pos[2], 1.0 / radius.max(0.5)];
                self.light_color[i] = [col[0], col[1], col[2], 0.0];
            } else {
                self.light_pos[i] = [0.0; 4];
                self.light_color[i] = [0.0; 4];
            }
        }
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct DrawParams {
    model: Mat4,
    tint: [f32; 4],
    flags: [f32; 4],
}
impl_gfx_pod!(DrawParams);

#[derive(Clone, Copy)]
#[repr(C)]
struct BlitParams {
    flags: [f32; 4],
}
impl_gfx_pod!(BlitParams);

#[derive(Clone, Debug)]
pub struct GpuSubMesh {
    pub vbo: BufferId,
    pub ibo: BufferId,
    pub index_count: u32,
    pub vertex_count: u32,
    pub diffuse: TextureId,
    pub lightmap: Option<TextureId>,
    pub alpha_mode: AlphaMode,
    pub armor_tag: u8,
    pub visible: bool,
    pub bounds: Aabb,
    pub mat_name: String,
    pub obj_name: String,
}

#[derive(Clone, Debug)]
pub struct GpuAppearance {
    pub sno_id: i32,
    pub submeshes: Vec<GpuSubMesh>,
    pub bounds: Aabb,
    pub total_vertices: usize,
    pub total_triangles: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct DrawCall<'a> {
    pub appearance: &'a GpuAppearance,
    pub model: Mat4,
    pub tint: [f32; 4],
    pub use_lightmap: bool,
    pub lm_gain: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct FxBeam {
    pub pos: [f32; 3],
    pub radius: f32,
    pub height: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct FxOrb {
    pub pos: [f32; 3],
    pub radius: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct CullSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub draws: usize,
    pub culled: usize,
    pub triangles: usize,
    pub textures_cached: usize,
    pub vram_tex_bytes: usize,
    /// Native compressed ETC2 byte size of loaded packed textures (actual VRAM on GLES 3.0 / ETC2 Vulkan).
    pub etc2_vram_bytes: usize,
    pub native_etc2: bool,
    pub particles: usize,
    pub point_lights: usize,
}

#[derive(Clone, Copy)]
struct CachedPackedTex {
    id: TextureId,
    vram_bytes: usize,
    etc2_bytes: usize,
}

pub struct Renderer {
    sh_mesh: ShaderId,
    sh_opaque: ShaderId,
    sh_static: ShaderId,
    sh_blit: ShaderId,
    pipe_static: PipelineId,
    pipe_opaque: PipelineId,
    pipe_alphatest: PipelineId,
    pipe_blend: PipelineId,
    pipe_additive: PipelineId,
    pipe_blit: PipelineId,
    white_tex: TextureId,
    shadow_tex: TextureId,
    ring_tex: TextureId,
    beam_tex: TextureId,
    glow_tex: TextureId,
    fx_atlas_tex: Option<TextureId>,
    shadow_vbo: BufferId,
    shadow_ibo: BufferId,
    decal_vbo: BufferId,
    decal_ibo: BufferId,
    beam_vbo: BufferId,
    beam_ibo: BufferId,
    particle_vbo: BufferId,
    particle_ibo: BufferId,
    particle_scratch: Vec<MeshVertex>,
    particle_count: usize,
    decals: Vec<([f32; 3], f32, [f32; 4])>,
    tex_cache: HashMap<(i32, u32), TextureId>,
    tex_failed: HashMap<(i32, u32), ()>,
    packed_tex_cache: HashMap<(String, bool), CachedPackedTex>,
    packed_tex_failed: HashMap<(String, bool), ()>,
    vram_tex_bytes: usize,
    etc2_vram_bytes: usize,
    offscreen: Option<(RenderTargetId, u32, u32)>,
    compose_rt: Option<(RenderTargetId, u32, u32)>,
    pub hud: HudRenderer,
}

impl Renderer {
    pub fn new(gpu: &mut GfxDevice) -> Result<Self, String> {
        let sh_mesh = gpu.create_shader(&shaders_gen::MESH)?;
        let sh_opaque = gpu.create_shader(&shaders_gen::MESH_OPAQUE)?;
        let sh_static = gpu.create_shader(&shaders_gen::MESH_STATIC)?;
        let sh_blit = gpu.create_shader(&shaders_gen::BLIT)?;

        let mesh_layout = [VertexBufferLayout {
            stride: std::mem::size_of::<MeshVertex>() as u32,
            step: VertexStep::PerVertex,
            attrs: &[
                VertexAttr {
                    location: 0,
                    offset: 0,
                    format: VertexFormat::Float3,
                },
                VertexAttr {
                    location: 1,
                    offset: 12,
                    format: VertexFormat::Float3,
                },
                VertexAttr {
                    location: 2,
                    offset: 24,
                    format: VertexFormat::Float2,
                },
                VertexAttr {
                    location: 3,
                    offset: 32,
                    format: VertexFormat::Float2,
                },
                VertexAttr {
                    location: 4,
                    offset: 40,
                    format: VertexFormat::UByte4Norm,
                },
            ],
        }];

        let pipe_static = gpu.create_pipeline(&PipelineDesc {
            shader: sh_static,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::Back,
            front_face: FrontFace::Ccw,
            depth: DepthState::LESS_WRITE,
            blend: None,
            has_depth_attachment: true,
            label: "opend3_static",
            ..Default::default()
        })?;
        let pipe_opaque = gpu.create_pipeline(&PipelineDesc {
            shader: sh_opaque,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::Back,
            front_face: FrontFace::Ccw,
            depth: DepthState::LESS_WRITE,
            blend: None,
            has_depth_attachment: true,
            label: "opend3_opaque",
            ..Default::default()
        })?;
        let pipe_alphatest = gpu.create_pipeline(&PipelineDesc {
            shader: sh_mesh,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::None,
            front_face: FrontFace::Ccw,
            depth: DepthState::LESS_WRITE,
            blend: None,
            has_depth_attachment: true,
            label: "opend3_alphatest",
            ..Default::default()
        })?;
        let pipe_blend = gpu.create_pipeline(&PipelineDesc {
            shader: sh_mesh,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::None,
            front_face: FrontFace::Ccw,
            depth: DepthState::LESS_READ,
            blend: Some(BlendState::ALPHA),
            has_depth_attachment: true,
            label: "opend3_blend",
            ..Default::default()
        })?;
        let pipe_additive = gpu.create_pipeline(&PipelineDesc {
            shader: sh_mesh,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::None,
            front_face: FrontFace::Ccw,
            depth: DepthState::LESS_READ,
            blend: Some(BlendState::ADDITIVE),
            has_depth_attachment: true,
            label: "opend3_additive",
            ..Default::default()
        })?;
        let pipe_blit = gpu.create_pipeline(&PipelineDesc {
            shader: sh_blit,
            vertex_buffers: &[],
            cull: CullMode::None,
            depth: DepthState::DISABLED,
            has_depth_attachment: true,
            label: "opend3_blit",
            ..Default::default()
        })?;

        let white_px = [255u8; 4];
        let white_tex = gpu.create_texture(&TextureDesc {
            width: 1,
            height: 1,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::nearest_clamp(),
            mips: &[TextureMip {
                width: 1,
                height: 1,
                data: &white_px,
            }],
            generate_mipmaps: false,
            label: "white_1x1",
        })?;

        // Procedural 32x32 soft radial blob shadow texture (zero shadow-map cost).
        const SD: usize = 32;
        let mut s_rgba = vec![0u8; SD * SD * 4];
        for y in 0..SD {
            for x in 0..SD {
                let u = (x as f32 + 0.5) / SD as f32 * 2.0 - 1.0;
                let v = (y as f32 + 0.5) / SD as f32 * 2.0 - 1.0;
                let r = (u * u + v * v).sqrt().min(1.0);
                let a = ((1.0 - r * r).powi(2) * 165.0) as u8;
                let i = (y * SD + x) * 4;
                s_rgba[i..i + 4].copy_from_slice(&[0, 0, 0, a]);
            }
        }
        let shadow_tex = gpu.create_texture(&TextureDesc {
            width: SD as u32,
            height: SD as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: SD as u32,
                height: SD as u32,
                data: &s_rgba,
            }],
            generate_mipmaps: false,
            label: "blob_shadow",
        })?;

        let mut r_rgba = vec![0u8; SD * SD * 4];
        for y in 0..SD {
            for x in 0..SD {
                let u = (x as f32 + 0.5) / SD as f32 * 2.0 - 1.0;
                let v = (y as f32 + 0.5) / SD as f32 * 2.0 - 1.0;
                let r = (u * u + v * v).sqrt().min(1.0);
                // Crisp glowing shockwave ring around r = 0.78 with faint inner aura
                let ring = (1.0 - ((r - 0.78).abs() / 0.22).min(1.0)).powi(2);
                let inner = (1.0 - r).powi(3) * 0.28;
                let v8 = ((ring + inner).min(1.0) * 255.0) as u8;
                let i = (y * SD + x) * 4;
                r_rgba[i..i + 4].copy_from_slice(&[v8, v8, v8, v8]);
            }
        }
        let ring_tex = gpu.create_texture(&TextureDesc {
            width: SD as u32,
            height: SD as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: SD as u32,
                height: SD as u32,
                data: &r_rgba,
            }],
            generate_mipmaps: false,
            label: "fx_ring",
        })?;

        let s_verts = [
            MeshVertex {
                pos: [-1.0, -1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv0: [0.0, 0.0],
                uv1: [0.0, 0.0],
                color: [255; 4],
            },
            MeshVertex {
                pos: [1.0, -1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv0: [1.0, 0.0],
                uv1: [0.0, 0.0],
                color: [255; 4],
            },
            MeshVertex {
                pos: [1.0, 1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv0: [1.0, 1.0],
                uv1: [0.0, 0.0],
                color: [255; 4],
            },
            MeshVertex {
                pos: [-1.0, 1.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv0: [0.0, 1.0],
                uv1: [0.0, 0.0],
                color: [255; 4],
            },
        ];
        let s_idx: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let shadow_vbo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Vertex,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&s_verts)),
            label: "shadow_vbo",
        })?;
        let shadow_ibo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Index,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&s_idx)),
            label: "shadow_ibo",
        })?;

        // Two ground decal quads sampling `fx/atlas` tiles 11 (BloodDecal: col=3, row=2)
        // and 12 (ScorchDecal: col=0, row=3) with 0.004 UV inset.
        let decal_quad = |tile: u8| -> [MeshVertex; 4] {
            let col = (tile % 4) as f32;
            let row = (tile / 4) as f32;
            let u0 = col * 0.25 + 0.004;
            let v0 = row * 0.25 + 0.004;
            let u1 = (col + 1.0) * 0.25 - 0.004;
            let v1 = (row + 1.0) * 0.25 - 0.004;
            [
                MeshVertex {
                    pos: [-1.0, -1.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv0: [u0, v0],
                    uv1: [0.0, 0.0],
                    color: [255; 4],
                },
                MeshVertex {
                    pos: [1.0, -1.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv0: [u1, v0],
                    uv1: [0.0, 0.0],
                    color: [255; 4],
                },
                MeshVertex {
                    pos: [1.0, 1.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv0: [u1, v1],
                    uv1: [0.0, 0.0],
                    color: [255; 4],
                },
                MeshVertex {
                    pos: [-1.0, 1.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv0: [u0, v1],
                    uv1: [0.0, 0.0],
                    color: [255; 4],
                },
            ]
        };
        let mut d_verts = Vec::with_capacity(8);
        d_verts.extend_from_slice(&decal_quad(11));
        d_verts.extend_from_slice(&decal_quad(12));
        let d_idx: [u16; 12] = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        let decal_vbo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Vertex,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&d_verts)),
            label: "decal_vbo",
        })?;
        let decal_ibo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Index,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&d_idx)),
            label: "decal_ibo",
        })?;

        // Procedural vertical light-beam texture (bright narrow core, fades upward).
        let mut b_rgba = vec![0u8; SD * SD * 4];
        let mut g_rgba = vec![0u8; SD * SD * 4];
        for y in 0..SD {
            let v = (y as f32 + 0.5) / SD as f32;
            let v_beam = (1.0 - v).powf(1.55) * (v * 10.0).min(1.0);
            let gy = v * 2.0 - 1.0;
            for x in 0..SD {
                let gx = (x as f32 + 0.5) / SD as f32 * 2.0 - 1.0;
                let horiz = (1.0 - gx.abs()).powf(2.6);
                let core = (1.0 - (gx.abs() * 3.0).min(1.0)).powi(2) * 0.65;
                let bv = ((horiz * 0.72 + core) * v_beam).min(1.0);
                let b8 = (bv * 255.0) as u8;
                let r = (gx * gx + gy * gy).sqrt().min(1.0);
                let gv = (1.0 - r).powf(2.1);
                let g8 = (gv * 255.0) as u8;
                let i = (y * SD + x) * 4;
                b_rgba[i..i + 4].copy_from_slice(&[b8, b8, b8, b8]);
                g_rgba[i..i + 4].copy_from_slice(&[g8, g8, g8, g8]);
            }
        }
        let beam_tex = gpu.create_texture(&TextureDesc {
            width: SD as u32,
            height: SD as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: SD as u32,
                height: SD as u32,
                data: &b_rgba,
            }],
            generate_mipmaps: false,
            label: "fx_beam",
        })?;
        let glow_tex = gpu.create_texture(&TextureDesc {
            width: SD as u32,
            height: SD as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: SD as u32,
                height: SD as u32,
                data: &g_rgba,
            }],
            generate_mipmaps: false,
            label: "fx_glow",
        })?;

        // Two crossed vertical quads (Z in 0..1) so beams/orbs stay visible from any orbit angle.
        let b_verts = [
            MeshVertex {
                pos: [-1.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                uv0: [0.0, 0.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [1.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                uv0: [1.0, 0.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [1.0, 0.0, 1.0],
                normal: [0.0, 1.0, 0.0],
                uv0: [1.0, 1.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [-1.0, 0.0, 1.0],
                normal: [0.0, 1.0, 0.0],
                uv0: [0.0, 1.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [0.0, -1.0, 0.0],
                normal: [1.0, 0.0, 0.0],
                uv0: [0.0, 0.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [0.0, 1.0, 0.0],
                normal: [1.0, 0.0, 0.0],
                uv0: [1.0, 0.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [0.0, 1.0, 1.0],
                normal: [1.0, 0.0, 0.0],
                uv0: [1.0, 1.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
            MeshVertex {
                pos: [0.0, -1.0, 1.0],
                normal: [1.0, 0.0, 0.0],
                uv0: [0.0, 1.0],
                uv1: [0.0; 2],
                color: [255; 4],
            },
        ];
        let b_idx: [u16; 12] = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        let beam_vbo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Vertex,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&b_verts)),
            label: "beam_vbo",
        })?;
        let beam_ibo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Index,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&b_idx)),
            label: "beam_ibo",
        })?;

        let max_p = MAX_PARTICLES_DESKTOP;
        let particle_scratch = vec![
            MeshVertex {
                pos: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                uv0: [0.0; 2],
                uv1: [0.0; 2],
                color: [255; 4],
            };
            max_p * 4
        ];
        let mut p_idx = Vec::with_capacity(max_p * 6);
        for i in 0..max_p {
            let b = (i * 4) as u16;
            p_idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        let particle_vbo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Vertex,
            usage: BufferUsage::Dynamic,
            size: particle_scratch.len() * std::mem::size_of::<MeshVertex>(),
            data: Some(slice_as_bytes(&particle_scratch)),
            label: "particle_vbo",
        })?;
        let particle_ibo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Index,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&p_idx)),
            label: "particle_ibo",
        })?;

        let hud = HudRenderer::new(gpu, true)?;

        Ok(Self {
            sh_mesh,
            sh_opaque,
            sh_static,
            sh_blit,
            pipe_static,
            pipe_opaque,
            pipe_alphatest,
            pipe_blend,
            pipe_additive,
            pipe_blit,
            white_tex,
            shadow_tex,
            ring_tex,
            beam_tex,
            glow_tex,
            fx_atlas_tex: None,
            shadow_vbo,
            shadow_ibo,
            decal_vbo,
            decal_ibo,
            beam_vbo,
            beam_ibo,
            particle_vbo,
            particle_ibo,
            particle_scratch,
            particle_count: 0,
            decals: Vec::with_capacity(36),
            tex_cache: HashMap::new(),
            tex_failed: HashMap::new(),
            packed_tex_cache: HashMap::new(),
            packed_tex_failed: HashMap::new(),
            vram_tex_bytes: 4 + SD * SD * 4,
            etc2_vram_bytes: 0,
            offscreen: None,
            compose_rt: None,
            hud,
        })
    }

    pub fn white_tex(&self) -> TextureId {
        self.white_tex
    }

    pub fn ensure_offscreen(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
    ) -> Result<RenderTargetId, String> {
        ensure_rt(&mut self.offscreen, gpu, width, height, "opend3_scene_rt")
    }

    pub fn ensure_compose_rt(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
    ) -> Result<RenderTargetId, String> {
        ensure_rt(
            &mut self.compose_rt,
            gpu,
            width,
            height,
            "opend3_compose_rt",
        )
    }

    pub fn get_or_load_texture(
        &mut self,
        gpu: &mut GfxDevice,
        arc: &CascArchive,
        sno_id: i32,
        max_dim: u32,
        clamp: bool,
    ) -> Option<TextureId> {
        let key = (sno_id, max_dim);
        if let Some(&id) = self.tex_cache.get(&key) {
            return Some(id);
        }
        if self.tex_failed.contains_key(&key) {
            return None;
        }
        let raw = match arc.read_sno(sno_id) {
            Ok(b) => b,
            Err(_) => {
                self.tex_failed.insert(key, ());
                return None;
            }
        };
        let dec = match decode_texture_sno(&raw, max_dim) {
            Ok(d) => d,
            Err(_) => {
                self.tex_failed.insert(key, ());
                return None;
            }
        };
        let wrap = if clamp {
            Wrap::ClampToEdge
        } else {
            Wrap::Repeat
        };
        let sampler = SamplerDesc {
            min_filter: Filter::Linear,
            mag_filter: Filter::Linear,
            // Bilinear mip selection doubles Mali-G31 ETC2 fillrate AND keeps 1024/2048px textures sharper.
            mip_filter: Some(Filter::Nearest),
            wrap_u: wrap,
            wrap_v: wrap,
        };
        let label = format!("tex_{sno_id}");
        let tid = gpu
            .create_texture(&TextureDesc {
                width: dec.width,
                height: dec.height,
                format: TextureFormat::Rgba8,
                sampler,
                mips: &[TextureMip {
                    width: dec.width,
                    height: dec.height,
                    data: &dec.rgba,
                }],
                generate_mipmaps: true,
                label: &label,
            })
            .ok()?;
        self.vram_tex_bytes += dec.estimated_gpu_bytes(false, true);
        self.tex_cache.insert(key, tid);
        Some(tid)
    }

    pub fn upload_appearance(
        &mut self,
        gpu: &mut GfxDevice,
        arc: &CascArchive,
        app: &Appearance,
        look_idx: usize,
        max_tex: u32,
        all_subobjs: bool,
    ) -> Result<GpuAppearance, String> {
        let mut submeshes = Vec::new();
        let mut bounds = Aabb::EMPTY;
        let mut total_vertices = 0usize;
        let mut total_triangles = 0usize;

        let include_all = all_subobjs || !app.subobjects.iter().any(Appearance::is_default_visible);

        for sub in &app.subobjects {
            if sub.indices.len() < 3 || sub.vertices.is_empty() {
                continue;
            }
            if !include_all && !Appearance::is_default_visible(sub) {
                continue;
            }
            let mut sb = Aabb::EMPTY;
            let verts: Vec<MeshVertex> = sub
                .vertices
                .iter()
                .map(|v| {
                    bounds.expand(v.pos);
                    sb.expand(v.pos);
                    MeshVertex {
                        pos: v.pos,
                        normal: v.normal,
                        uv0: v.uv0,
                        uv1: v.uv1,
                        color: [255, 255, 255, 255],
                    }
                })
                .collect();
            let vbo = gpu.create_buffer(&BufferDesc {
                kind: BufferKind::Vertex,
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&verts)),
                label: "app_vbo",
            })?;
            let ibo = gpu.create_buffer(&BufferDesc {
                kind: BufferKind::Index,
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&sub.indices)),
                label: "app_ibo",
            })?;

            let sm = app.material_for_look(&sub.mat_name, look_idx);
            let shader_name = sm.and_then(|m| arc.sno_name(m.shader_map_sno));
            let alpha_mode = sm
                .map(|m| m.classify_alpha(shader_name))
                .unwrap_or(AlphaMode::Opaque);
            let diffuse = sm
                .and_then(|m| m.diffuse_sno)
                .and_then(|tid| self.get_or_load_texture(gpu, arc, tid, max_tex, false))
                .unwrap_or(self.white_tex);
            let lm_max = if max_tex == 0 {
                0
            } else {
                max_tex.saturating_mul(2).min(1024)
            };
            let lightmap = sm
                .and_then(|m| m.lightmap_sno)
                .and_then(|tid| self.get_or_load_texture(gpu, arc, tid, lm_max, true));

            total_vertices += verts.len();
            total_triangles += sub.indices.len() / 3;
            submeshes.push(GpuSubMesh {
                vbo,
                ibo,
                index_count: sub.indices.len() as u32,
                vertex_count: verts.len() as u32,
                diffuse,
                lightmap,
                alpha_mode,
                armor_tag: 0,
                visible: true,
                bounds: sb,
                mat_name: sub.mat_name.clone(),
                obj_name: sub.obj_name.clone(),
            });
        }

        if !bounds.is_valid() {
            bounds.expand([-1.0, -1.0, -1.0]);
            bounds.expand([1.0, 1.0, 1.0]);
        }

        Ok(GpuAppearance {
            sno_id: app.sno_id,
            submeshes,
            bounds,
            total_vertices,
            total_triangles,
        })
    }

    /// Load a mip-chained ETC2 texture from `textures.od3tex`, uploading compressed blocks
    /// natively on GLES 3.0 / ETC2-capable Vulkan or decoding mip 0 to RGBA8 on desktop GL.
    pub fn get_or_load_packed_texture(
        &mut self,
        gpu: &mut GfxDevice,
        tex_pack: &TexturePack,
        key: &str,
        clamp: bool,
    ) -> Option<TextureId> {
        let cache_key = (key.to_string(), clamp);
        if let Some(entry) = self.packed_tex_cache.get(&cache_key) {
            return Some(entry.id);
        }
        if self.packed_tex_failed.contains_key(&cache_key) {
            return None;
        }
        let enc = match tex_pack.read_exact(key) {
            Ok(t) => t,
            Err(_) => {
                self.packed_tex_failed.insert(cache_key, ());
                return None;
            }
        };
        let wrap = if clamp {
            Wrap::ClampToEdge
        } else {
            Wrap::Repeat
        };
        let sampler = SamplerDesc {
            min_filter: Filter::Linear,
            mag_filter: Filter::Linear,
            // Bilinear mip selection doubles Mali-G31 ETC2 fillrate AND keeps 1024/2048px textures sharper.
            mip_filter: Some(Filter::Nearest),
            wrap_u: wrap,
            wrap_v: wrap,
        };
        let (tid, vram_bytes, etc2_bytes) = if gpu.caps().supports_etc2 {
            let format = match enc.format {
                Etc2Format::Rgb8 => TextureFormat::Etc2Rgb8,
                Etc2Format::Rgba8Eac => TextureFormat::Etc2Rgba8,
            };
            let mut mips = Vec::with_capacity(enc.mip_count as usize);
            for lvl in 0..enc.mip_count {
                if let Some((mw, mh, data)) = enc.mip_slice(lvl) {
                    mips.push(TextureMip {
                        width: mw,
                        height: mh,
                        data,
                    });
                }
            }
            if mips.is_empty() {
                self.packed_tex_failed.insert(cache_key, ());
                return None;
            }
            let id = gpu
                .create_texture(&TextureDesc {
                    width: enc.width,
                    height: enc.height,
                    format,
                    sampler,
                    mips: &mips,
                    generate_mipmaps: false,
                    label: key,
                })
                .ok()?;
            self.vram_tex_bytes += enc.data.len();
            self.etc2_vram_bytes += enc.data.len();
            (id, enc.data.len(), enc.data.len())
        } else {
            let (w0, h0, m0) = enc.mip_slice(0)?;
            let rgba = decode_etc2_rgba(m0, w0, h0, enc.format);
            let id = gpu
                .create_texture(&TextureDesc {
                    width: w0,
                    height: h0,
                    format: TextureFormat::Rgba8,
                    sampler,
                    mips: &[TextureMip {
                        width: w0,
                        height: h0,
                        data: &rgba,
                    }],
                    generate_mipmaps: true,
                    label: key,
                })
                .ok()?;
            let base = (w0 as usize) * (h0 as usize) * 4;
            let vram = base + base / 3;
            self.vram_tex_bytes += vram;
            self.etc2_vram_bytes += enc.data.len();
            (id, vram, enc.data.len())
        };
        self.packed_tex_cache.insert(
            cache_key,
            CachedPackedTex {
                id: tid,
                vram_bytes,
                etc2_bytes,
            },
        );
        Some(tid)
    }

    /// Upload a pre-batched, QEM-decimated `PackedAppearance` using `textures.od3tex`.
    pub fn upload_packed_appearance(
        &mut self,
        gpu: &mut GfxDevice,
        tex_pack: &TexturePack,
        app: &PackedAppearance,
    ) -> Result<GpuAppearance, String> {
        let mut submeshes = Vec::with_capacity(app.submeshes.len());
        let mut total_vertices = 0usize;
        let mut total_triangles = 0usize;

        for sm in &app.submeshes {
            if sm.indices.len() < 3 || sm.vertices.is_empty() {
                continue;
            }
            let verts: Vec<MeshVertex> = sm
                .vertices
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
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&verts)),
                label: "packed_vbo",
            })?;
            let ibo = gpu.create_buffer(&BufferDesc {
                kind: BufferKind::Index,
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&sm.indices)),
                label: "packed_ibo",
            })?;
            let diffuse = sm
                .diffuse_key
                .as_deref()
                .and_then(|k| self.get_or_load_packed_texture(gpu, tex_pack, k, sm.clamp_diffuse))
                .unwrap_or(self.white_tex);
            let lightmap = sm
                .lightmap_key
                .as_deref()
                .and_then(|k| self.get_or_load_packed_texture(gpu, tex_pack, k, true));

            total_vertices += verts.len();
            total_triangles += sm.indices.len() / 3;
            submeshes.push(GpuSubMesh {
                vbo,
                ibo,
                index_count: sm.indices.len() as u32,
                vertex_count: verts.len() as u32,
                diffuse,
                lightmap,
                alpha_mode: sm.alpha_mode,
                armor_tag: sm.armor_tag,
                visible: true,
                bounds: sm.bounds,
                mat_name: String::new(),
                obj_name: String::new(),
            });
        }

        Ok(GpuAppearance {
            sno_id: app.sno_id,
            submeshes,
            bounds: app.bounds,
            total_vertices,
            total_triangles,
        })
    }

    /// Set persistent ground decals (blood pools, scorch marks, frost/arcane splatters)
    /// rendered blended over terrain immediately after shadows.
    pub fn set_decals(&mut self, decals: Vec<([f32; 3], f32, [f32; 4])>) {
        self.decals = decals;
    }

    /// Upload a batch of billboard/vertical particle quads drawn in a single additive draw call
    /// during the next `render_to_offscreen_fx_ex` pass.
    pub fn upload_particles(
        &mut self,
        gpu: &mut GfxDevice,
        quads: &[ParticleQuad],
        cam_yaw_deg: f32,
        cam_pitch_deg: f32,
    ) {
        let n = quads.len().min(MAX_PARTICLES_DESKTOP);
        self.particle_count = n;
        if n == 0 {
            return;
        }
        let yr = cam_yaw_deg.to_radians();
        let pr = cam_pitch_deg.to_radians();
        let right = [-yr.sin(), yr.cos(), 0.0];
        let fwd = [-pr.cos() * yr.cos(), -pr.cos() * yr.sin(), -pr.sin()];
        let up = normalize3([
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ]);
        let has_fx_atlas = self.fx_atlas_tex.is_some();
        for (i, q) in quads.iter().take(n).enumerate() {
            let hw = q.width * 0.5;
            let hh = q.height * 0.5;
            let (ux, uy, uz, rx, ry, rz) = match q.orient {
                ParticleOrient::Vertical => {
                    (0.0, 0.0, hh, right[0] * hw, right[1] * hw, right[2] * hw)
                }
                ParticleOrient::Ground => (0.0, hh, 0.0, hw, 0.0, 0.0),
                ParticleOrient::Ribbon { yaw } => {
                    let (sy, cy) = yaw.sin_cos();
                    // Tangent along the slash arc (width) × radial/tilted blade sweep (height)
                    (cy * hh, sy * hh, hh * 0.22, -sy * hw, cy * hw, 0.0)
                }
                ParticleOrient::Billboard => (
                    up[0] * hh,
                    up[1] * hh,
                    up[2] * hh,
                    right[0] * hw,
                    right[1] * hw,
                    right[2] * hw,
                ),
            };
            let (u0, v0, u1, v1) = if has_fx_atlas {
                let tile = q.fx_tile & 15;
                let col = (tile % 4) as f32;
                let row = (tile / 4) as f32;
                (
                    col * 0.25 + 0.004,
                    row * 0.25 + 0.004,
                    (col + 1.0) * 0.25 - 0.004,
                    (row + 1.0) * 0.25 - 0.004,
                )
            } else {
                (0.0, 0.0, 1.0, 1.0)
            };
            let b = i * 4;
            let c = q.pos;
            let corners = [
                ([c[0] - rx - ux, c[1] - ry - uy, c[2] - rz - uz], [u0, v0]),
                ([c[0] + rx - ux, c[1] + ry - uy, c[2] + rz - uz], [u1, v0]),
                ([c[0] + rx + ux, c[1] + ry + uy, c[2] + rz + uz], [u1, v1]),
                ([c[0] - rx + ux, c[1] - ry + uy, c[2] - rz + uz], [u0, v1]),
            ];
            for (k, (pos, uv0)) in corners.into_iter().enumerate() {
                self.particle_scratch[b + k] = MeshVertex {
                    pos,
                    normal: [0.0, 0.0, 1.0],
                    uv0,
                    uv1: [0.0; 2],
                    color: q.color,
                };
            }
        }
        gpu.update_buffer(
            self.particle_vbo,
            slice_as_bytes(&self.particle_scratch[..n * 4]),
        );
    }

    pub fn destroy_appearance(&self, gpu: &mut GfxDevice, app: GpuAppearance) {
        for sm in app.submeshes {
            gpu.destroy_buffer(sm.vbo);
            gpu.destroy_buffer(sm.ibo);
        }
    }

    pub fn collect_appearance_textures(app: &GpuAppearance, out: &mut HashSet<TextureId>) {
        for sm in &app.submeshes {
            out.insert(sm.diffuse);
            if let Some(lm) = sm.lightmap {
                out.insert(lm);
            }
        }
    }

    /// Load the packed Console/Switch 2DUI sprite atlas (`ui/atlas`) from `textures.od3tex`
    /// and bind it into `self.hud` (protected from texture cache eviction).
    pub fn load_ui_atlas(&mut self, gpu: &mut GfxDevice, tex_pack: &TexturePack) -> bool {
        if let Some(tid) = self.get_or_load_packed_texture(gpu, tex_pack, UI_ATLAS_KEY, true) {
            self.hud.set_ui_atlas(Some(tid));
            true
        } else {
            false
        }
    }

    pub fn load_menu_atlas(&mut self, gpu: &mut GfxDevice, tex_pack: &TexturePack) -> bool {
        if let Some(tid) = self.get_or_load_packed_texture(gpu, tex_pack, UI_MENU_ATLAS_KEY, true) {
            self.hud.set_menu_atlas(Some(tid));
            true
        } else {
            false
        }
    }

    pub fn load_fx_atlas(&mut self, gpu: &mut GfxDevice, tex_pack: &TexturePack) -> bool {
        if let Some(tid) = self.get_or_load_packed_texture(gpu, tex_pack, FX_ATLAS_KEY, true) {
            self.fx_atlas_tex = Some(tid);
            true
        } else {
            false
        }
    }

    /// Evict every cached packed texture whose `TextureId` is not in `keep`, freeing GPU/unified RAM.
    /// Returns `(evicted_count, freed_vram_bytes)`.
    pub fn evict_unused_textures(
        &mut self,
        gpu: &mut GfxDevice,
        keep: &HashSet<TextureId>,
    ) -> (usize, usize) {
        let mut evicted = 0usize;
        let mut freed_vram = 0usize;
        let mut freed_etc2 = 0usize;
        let white = self.white_tex;
        let ui_atlas = self.hud.ui_atlas_id();
        let menu_atlas = self.hud.menu_atlas_id();
        let fx_atlas = self.fx_atlas_tex;
        self.packed_tex_cache.retain(|_, entry| {
            if entry.id == white
                || ui_atlas == Some(entry.id)
                || menu_atlas == Some(entry.id)
                || fx_atlas == Some(entry.id)
                || keep.contains(&entry.id)
            {
                true
            } else {
                gpu.destroy_texture(entry.id);
                evicted += 1;
                freed_vram += entry.vram_bytes;
                freed_etc2 += entry.etc2_bytes;
                false
            }
        });
        self.vram_tex_bytes = self.vram_tex_bytes.saturating_sub(freed_vram);
        self.etc2_vram_bytes = self.etc2_vram_bytes.saturating_sub(freed_etc2);
        (evicted, freed_vram)
    }

    /// Single-pass direct render (3D + inline ACES/gothic grade + queued HUD) into the swapchain
    /// (`target = None`) or a full-resolution target when `render_res == screen_res`, eliminating
    /// an entire offscreen FBO write/read/blit round-trip on Mali-G31's DDR3L bus.
    #[allow(clippy::too_many_arguments)]
    pub fn render_direct_with_hud(
        &mut self,
        gpu: &mut GfxDevice,
        target: Option<RenderTargetId>,
        screen_w: u32,
        screen_h: u32,
        clear_rgba: [f32; 4],
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
        shadows: &[([f32; 3], f32)],
        fx_rings: &[([f32; 3], f32, [f32; 4])],
        fx_beams: &[FxBeam],
        fx_orbs: &[FxOrb],
        cull: Option<CullSphere>,
        draw_hud: bool,
    ) -> FrameStats {
        let hud_mm = if draw_hud {
            Some(self.hud.upload(gpu))
        } else {
            None
        };
        let mut direct_frame = *frame;
        direct_frame.light_color[0][3] = 1.0 / screen_w.max(1) as f32;
        direct_frame.light_color[1][3] = 1.0 / screen_h.max(1) as f32;
        let mut stats = FrameStats {
            textures_cached: self.tex_cache.len() + self.packed_tex_cache.len(),
            vram_tex_bytes: self.vram_tex_bytes,
            etc2_vram_bytes: self.etc2_vram_bytes,
            native_etc2: gpu.caps().supports_etc2,
            particles: self.particle_count,
            point_lights: frame.sun_dir[3].round().clamp(0.0, MAX_POINT_LIGHTS as f32) as usize,
            ..Default::default()
        };
        let mut pass = gpu.begin_pass(target, PassAction::clear(clear_rgba));
        self.draw_scene_into_pass(
            &mut pass,
            &direct_frame,
            draws,
            shadows,
            fx_rings,
            fx_beams,
            fx_orbs,
            cull,
            &mut stats,
        );
        if let Some(mm_first) = hud_mm {
            self.hud.draw(&mut pass, screen_w, screen_h, mm_first);
        }
        pass.end();
        stats
    }

    /// Render 3D draw calls, blob shadows, additive ground VFX rings, vertical loot beams,
    /// and crossed additive glow orbs into the offscreen target.
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_offscreen_fx_ex(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
        clear_rgba: [f32; 4],
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
        shadows: &[([f32; 3], f32)],
        fx_rings: &[([f32; 3], f32, [f32; 4])],
        fx_beams: &[FxBeam],
        fx_orbs: &[FxOrb],
        cull: Option<CullSphere>,
    ) -> Result<(RenderTargetId, FrameStats), String> {
        let rt = self.ensure_offscreen(gpu, width, height)?;
        let mut stats = FrameStats {
            textures_cached: self.tex_cache.len() + self.packed_tex_cache.len(),
            vram_tex_bytes: self.vram_tex_bytes,
            etc2_vram_bytes: self.etc2_vram_bytes,
            native_etc2: gpu.caps().supports_etc2,
            particles: self.particle_count,
            point_lights: frame.sun_dir[3].round().clamp(0.0, MAX_POINT_LIGHTS as f32) as usize,
            ..Default::default()
        };
        let mut pass = gpu.begin_pass(Some(rt), PassAction::clear(clear_rgba));
        self.draw_scene_into_pass(
            &mut pass, frame, draws, shadows, fx_rings, fx_beams, fx_orbs, cull, &mut stats,
        );
        pass.end();
        Ok((rt, stats))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_scene_into_pass(
        &self,
        pass: &mut game_kit_gfx::Pass<'_>,
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
        shadows: &[([f32; 3], f32)],
        fx_rings: &[([f32; 3], f32, [f32; 4])],
        fx_beams: &[FxBeam],
        fx_orbs: &[FxOrb],
        cull: Option<CullSphere>,
        stats: &mut FrameStats,
    ) {
        let frustum = Frustum::from_view_proj_z01(&frame.view_proj);
        let mut frame_bound = false;
        let mut active_pipe: Option<PipelineId> = None;
        for transparent_pass in [false, true] {
            for dc in draws {
                // `lm_gain <= -1.5` marks planar projected silhouette shadows rendered in the shadow phase.
                if !dc.use_lightmap && dc.lm_gain <= -1.5 {
                    continue;
                }
                let (obj_min, obj_max) = transform_aabb(
                    &dc.model,
                    dc.appearance.bounds.min,
                    dc.appearance.bounds.max,
                );
                if !frustum.intersects_aabb(obj_min, obj_max)
                    || !cull_sphere_intersects_xy(cull, obj_min, obj_max)
                {
                    if !transparent_pass {
                        stats.culled += dc.appearance.submeshes.len();
                    }
                    continue;
                }
                for sm in &dc.appearance.submeshes {
                    if !sm.visible {
                        continue;
                    }
                    let is_trans =
                        matches!(sm.alpha_mode, AlphaMode::AlphaBlend | AlphaMode::Additive);
                    if is_trans != transparent_pass {
                        continue;
                    }
                    let (wmin, wmax) = transform_aabb(&dc.model, sm.bounds.min, sm.bounds.max);
                    if !frustum.intersects_aabb(wmin, wmax)
                        || !cull_sphere_intersects_xy(cull, wmin, wmax)
                    {
                        stats.culled += 1;
                        continue;
                    }
                    let (lm_tex, use_lm) = match (dc.use_lightmap, sm.lightmap) {
                        (true, Some(t)) => (t, 1.0),
                        _ => (self.white_tex, 0.0),
                    };
                    let (pipe, cutoff) = match sm.alpha_mode {
                        AlphaMode::Opaque if use_lm > 0.5 => (self.pipe_static, 0.0),
                        AlphaMode::Opaque => (self.pipe_opaque, 0.0),
                        AlphaMode::AlphaTest => (self.pipe_alphatest, 0.4),
                        AlphaMode::AlphaBlend => (self.pipe_blend, 0.01),
                        AlphaMode::Additive => (self.pipe_additive, 0.01),
                    };
                    if active_pipe != Some(pipe) {
                        pass.set_pipeline(pipe);
                        active_pipe = Some(pipe);
                        frame_bound = false;
                    }
                    if !frame_bound {
                        pass.set_uniform(0, frame);
                        frame_bound = true;
                    }
                    // Negative `lm_gain` signals per-vertex paperdoll dye multiplication (`flags.z = 1`).
                    let (vcolor_flag, eff_lm_gain) = if !dc.use_lightmap && dc.lm_gain < 0.0 {
                        (1.0, 1.0)
                    } else {
                        (0.0, dc.lm_gain)
                    };
                    pass.set_uniform(
                        1,
                        &DrawParams {
                            model: dc.model,
                            tint: dc.tint,
                            flags: [use_lm, cutoff, vcolor_flag, eff_lm_gain],
                        },
                    );
                    pass.set_bindings(&Bindings {
                        vertex_buffers: &[sm.vbo],
                        vertex_offsets: &[],
                        index_buffer: Some((sm.ibo, IndexType::U16, 0)),
                        textures: &[sm.diffuse, lm_tex],
                    });
                    pass.draw_indexed(0, sm.index_count, 1);
                    stats.draws += 1;
                    stats.triangles += (sm.index_count / 3) as usize;
                }
            }
            let has_proj_shadows = !transparent_pass
                && draws
                    .iter()
                    .any(|dc| !dc.use_lightmap && dc.lm_gain <= -1.5);
            if !transparent_pass
                && (!shadows.is_empty() || has_proj_shadows || !self.decals.is_empty())
            {
                if active_pipe != Some(self.pipe_blend) {
                    pass.set_pipeline(self.pipe_blend);
                    active_pipe = Some(self.pipe_blend);
                }
                pass.set_uniform(0, frame);
                frame_bound = true;
                if !shadows.is_empty() || !self.decals.is_empty() {
                    pass.set_bindings(&Bindings {
                        vertex_buffers: &[self.shadow_vbo],
                        vertex_offsets: &[],
                        index_buffer: Some((self.shadow_ibo, IndexType::U16, 0)),
                        textures: &[self.shadow_tex, self.white_tex],
                    });
                }
                let sdir = frame.sun_dir;
                let s_len = (sdir[0] * sdir[0] + sdir[1] * sdir[1]).sqrt().max(0.001);
                let sx_off = -sdir[0] / s_len;
                let sy_off = -sdir[1] / s_len;
                for &(pos, radius) in shadows {
                    let eff_r = radius * 1.28;
                    let ox = pos[0] + sx_off * radius * 0.36;
                    let oy = pos[1] + sy_off * radius * 0.36;
                    let smin = [ox - eff_r, oy - eff_r, pos[2] - 1.0];
                    let smax = [ox + eff_r, oy + eff_r, pos[2] + 1.0];
                    if !frustum.intersects_aabb(smin, smax)
                        || !cull_sphere_intersects_xy(cull, smin, smax)
                    {
                        continue;
                    }
                    // Directional elongated soft shadow offset away from the sun vector.
                    let model = [
                        [
                            radius * (1.0 + sx_off.abs() * 0.38),
                            sx_off * sy_off * radius * 0.25,
                            0.0,
                            0.0,
                        ],
                        [
                            sx_off * sy_off * radius * 0.25,
                            radius * (1.0 + sy_off.abs() * 0.38),
                            0.0,
                            0.0,
                        ],
                        [0.0, 0.0, 1.0, 0.0],
                        [ox, oy, pos[2] + 0.14, 1.0],
                    ];
                    pass.set_uniform(
                        1,
                        &DrawParams {
                            model,
                            tint: [1.0, 1.0, 1.0, 1.0],
                            flags: [0.0, 0.0, 0.0, 1.0],
                        },
                    );
                    pass.draw_indexed(0, 6, 1);
                    stats.draws += 1;
                    stats.triangles += 2;
                }
                if has_proj_shadows {
                    for dc in draws {
                        if dc.use_lightmap || dc.lm_gain > -1.5 {
                            continue;
                        }
                        let (obj_min, obj_max) = transform_aabb(
                            &dc.model,
                            dc.appearance.bounds.min,
                            dc.appearance.bounds.max,
                        );
                        if !frustum.intersects_aabb(obj_min, obj_max)
                            || !cull_sphere_intersects_xy(cull, obj_min, obj_max)
                        {
                            continue;
                        }
                        pass.set_uniform(
                            1,
                            &DrawParams {
                                model: dc.model,
                                tint: dc.tint,
                                flags: [0.0, 0.0, 3.0, 1.0],
                            },
                        );
                        for sm in &dc.appearance.submeshes {
                            if !sm.visible || matches!(sm.alpha_mode, AlphaMode::Additive) {
                                continue;
                            }
                            pass.set_bindings(&Bindings {
                                vertex_buffers: &[sm.vbo],
                                vertex_offsets: &[],
                                index_buffer: Some((sm.ibo, IndexType::U16, 0)),
                                textures: &[self.white_tex, self.white_tex],
                            });
                            pass.draw_indexed(0, sm.index_count, 1);
                            stats.draws += 1;
                            stats.triangles += (sm.index_count / 3) as usize;
                        }
                    }
                    if !self.decals.is_empty() {
                        if let Some(fx_tex) = self.fx_atlas_tex {
                            pass.set_bindings(&Bindings {
                                vertex_buffers: &[self.decal_vbo],
                                vertex_offsets: &[],
                                index_buffer: Some((self.decal_ibo, IndexType::U16, 0)),
                                textures: &[fx_tex, self.white_tex],
                            });
                        } else {
                            pass.set_bindings(&Bindings {
                                vertex_buffers: &[self.shadow_vbo],
                                vertex_offsets: &[],
                                index_buffer: Some((self.shadow_ibo, IndexType::U16, 0)),
                                textures: &[self.shadow_tex, self.white_tex],
                            });
                        }
                    }
                } else if !self.decals.is_empty() {
                    if let Some(fx_tex) = self.fx_atlas_tex {
                        pass.set_bindings(&Bindings {
                            vertex_buffers: &[self.decal_vbo],
                            vertex_offsets: &[],
                            index_buffer: Some((self.decal_ibo, IndexType::U16, 0)),
                            textures: &[fx_tex, self.white_tex],
                        });
                    }
                }
                for &(pos, radius, color) in self.decals.iter().take(28) {
                    if radius <= 0.05 || color[3] <= 0.02 {
                        continue;
                    }
                    let dmin = [pos[0] - radius, pos[1] - radius, pos[2] - 1.0];
                    let dmax = [pos[0] + radius, pos[1] + radius, pos[2] + 1.0];
                    if !frustum.intersects_aabb(dmin, dmax)
                        || !cull_sphere_intersects_xy(cull, dmin, dmax)
                    {
                        continue;
                    }
                    let model = [
                        [radius, 0.0, 0.0, 0.0],
                        [0.0, radius, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                        [pos[0], pos[1], pos[2] + 0.11, 1.0],
                    ];
                    let use_scorch = self.fx_atlas_tex.is_some()
                        && !(color[0] > color[1] * 1.6 && color[0] > 0.2);
                    let first_idx = if use_scorch { 6 } else { 0 };
                    let tint = if self.fx_atlas_tex.is_some() {
                        if use_scorch {
                            [
                                (color[0] * 1.45 + 0.35).min(1.0),
                                (color[1] * 1.45 + 0.25).min(1.0),
                                (color[2] * 1.45 + 0.25).min(1.0),
                                (color[3] * 1.18).min(0.95),
                            ]
                        } else {
                            [1.0, 0.85, 0.85, (color[3] * 1.25).min(0.95)]
                        }
                    } else {
                        color
                    };
                    pass.set_uniform(
                        1,
                        &DrawParams {
                            model,
                            tint,
                            flags: [0.0, 0.02, 0.0, 1.0],
                        },
                    );
                    pass.draw_indexed(first_idx, 6, 1);
                    stats.draws += 1;
                    stats.triangles += 2;
                }
            }
        }
        if !fx_rings.is_empty() {
            pass.set_pipeline(self.pipe_additive);
            pass.set_uniform(0, frame);
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.shadow_vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.shadow_ibo, IndexType::U16, 0)),
                textures: &[self.ring_tex, self.white_tex],
            });
            for &(pos, radius, tint) in fx_rings {
                if radius <= 0.05 || tint[3] <= 0.01 {
                    continue;
                }
                let rmin = [pos[0] - radius, pos[1] - radius, pos[2] - 1.5];
                let rmax = [pos[0] + radius, pos[1] + radius, pos[2] + 1.5];
                if !frustum.intersects_aabb(rmin, rmax) {
                    continue;
                }
                let model = mul_mat4(
                    [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                        [pos[0], pos[1], pos[2] + 0.32, 1.0],
                    ],
                    [
                        [radius, 0.0, 0.0, 0.0],
                        [0.0, radius, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                );
                pass.set_uniform(
                    1,
                    &DrawParams {
                        model,
                        tint,
                        flags: [0.0, 0.01, 0.0, 1.0],
                    },
                );
                pass.draw_indexed(0, 6, 1);
                stats.draws += 1;
                stats.triangles += 2;
            }
        }
        if !fx_beams.is_empty() {
            pass.set_pipeline(self.pipe_additive);
            pass.set_uniform(0, frame);
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.beam_vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.beam_ibo, IndexType::U16, 0)),
                textures: &[self.beam_tex, self.white_tex],
            });
            for b in fx_beams {
                if b.height <= 0.1 || b.radius <= 0.05 || b.color[3] <= 0.01 {
                    continue;
                }
                let bmin = [b.pos[0] - b.radius, b.pos[1] - b.radius, b.pos[2]];
                let bmax = [
                    b.pos[0] + b.radius,
                    b.pos[1] + b.radius,
                    b.pos[2] + b.height,
                ];
                if !frustum.intersects_aabb(bmin, bmax) {
                    continue;
                }
                let model = [
                    [b.radius, 0.0, 0.0, 0.0],
                    [0.0, b.radius, 0.0, 0.0],
                    [0.0, 0.0, b.height, 0.0],
                    [b.pos[0], b.pos[1], b.pos[2] + 0.1, 1.0],
                ];
                pass.set_uniform(
                    1,
                    &DrawParams {
                        model,
                        tint: b.color,
                        flags: [0.0, 0.01, 0.0, 1.0],
                    },
                );
                pass.draw_indexed(0, 12, 1);
                stats.draws += 1;
                stats.triangles += 4;
            }
        }
        if !fx_orbs.is_empty() {
            pass.set_pipeline(self.pipe_additive);
            pass.set_uniform(0, frame);
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.beam_vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.beam_ibo, IndexType::U16, 0)),
                textures: &[self.glow_tex, self.white_tex],
            });
            for o in fx_orbs {
                if o.radius <= 0.05 || o.color[3] <= 0.01 {
                    continue;
                }
                let omin = [o.pos[0] - o.radius, o.pos[1] - o.radius, o.pos[2]];
                let omax = [
                    o.pos[0] + o.radius,
                    o.pos[1] + o.radius,
                    o.pos[2] + o.radius * 2.0,
                ];
                if !frustum.intersects_aabb(omin, omax) {
                    continue;
                }
                let model = [
                    [o.radius, 0.0, 0.0, 0.0],
                    [0.0, o.radius, 0.0, 0.0],
                    [0.0, 0.0, o.radius * 2.0, 0.0],
                    [o.pos[0], o.pos[1], o.pos[2] - o.radius, 1.0],
                ];
                pass.set_uniform(
                    1,
                    &DrawParams {
                        model,
                        tint: o.color,
                        flags: [0.0, 0.01, 0.0, 1.0],
                    },
                );
                pass.draw_indexed(0, 12, 1);
                stats.draws += 1;
                stats.triangles += 4;
            }
        }
        if self.particle_count > 0 {
            pass.set_pipeline(self.pipe_additive);
            pass.set_uniform(0, frame);
            pass.set_uniform(
                1,
                &DrawParams {
                    model: MAT4_IDENTITY,
                    tint: [1.0, 1.0, 1.0, 1.0],
                    flags: [0.0, 0.0, 2.0, 1.0],
                },
            );
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.particle_vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.particle_ibo, IndexType::U16, 0)),
                textures: &[self.fx_atlas_tex.unwrap_or(self.glow_tex), self.white_tex],
            });
            pass.draw_indexed(0, (self.particle_count * 6) as u32, 1);
            stats.draws += 1;
            stats.triangles += self.particle_count * 2;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_offscreen_fx(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
        clear_rgba: [f32; 4],
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
        shadows: &[([f32; 3], f32)],
        fx_rings: &[([f32; 3], f32, [f32; 4])],
        cull: Option<CullSphere>,
    ) -> Result<(RenderTargetId, FrameStats), String> {
        self.render_to_offscreen_fx_ex(
            gpu,
            width,
            height,
            clear_rgba,
            frame,
            draws,
            shadows,
            fx_rings,
            &[],
            &[],
            cull,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_offscreen(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
        clear_rgba: [f32; 4],
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
        shadows: &[([f32; 3], f32)],
        cull: Option<CullSphere>,
    ) -> Result<(RenderTargetId, FrameStats), String> {
        self.render_to_offscreen_fx(
            gpu,
            width,
            height,
            clear_rgba,
            frame,
            draws,
            shadows,
            &[],
            cull,
        )
    }

    /// Blit `scene_rt` and overlay the queued HUD into either the swapchain (`target = None`)
    /// or a full-resolution compose target (used by `--screenshot` so HUD is captured too).
    pub fn compose(
        &mut self,
        gpu: &mut GfxDevice,
        scene_rt: RenderTargetId,
        target: Option<RenderTargetId>,
        screen_w: u32,
        screen_h: u32,
        draw_hud: bool,
    ) {
        let hud_mm = if draw_hud {
            Some(self.hud.upload(gpu))
        } else {
            None
        };
        let origin_top_left = if gpu.caps().origin_top_left { 1.0 } else { 0.0 };
        let (src_w, src_h) = self
            .offscreen
            .filter(|(id, _, _)| *id == scene_rt)
            .map(|(_, w, h)| (w, h))
            .unwrap_or((screen_w, screen_h));
        let rt_tex = gpu.render_target_texture(scene_rt);
        let mut pass = gpu.begin_pass(target, PassAction::clear([0.05, 0.05, 0.07, 1.0]));
        pass.set_pipeline(self.pipe_blit);
        pass.set_uniform(
            0,
            &BlitParams {
                flags: [
                    origin_top_left,
                    1.0 / src_w.max(1) as f32,
                    1.0 / src_h.max(1) as f32,
                    0.36,
                ],
            },
        );
        pass.set_bindings(&Bindings {
            vertex_buffers: &[],
            vertex_offsets: &[],
            index_buffer: None,
            textures: &[rt_tex],
        });
        pass.draw(0, 3, 1);
        if let Some(mm_first) = hud_mm {
            self.hud.draw(&mut pass, screen_w, screen_h, mm_first);
        }
        pass.end();
    }

    /// Render queued HUD/video primitives directly over a solid clear color without a 3D scene pass.
    pub fn compose_hud_only(
        &mut self,
        gpu: &mut GfxDevice,
        target: Option<RenderTargetId>,
        screen_w: u32,
        screen_h: u32,
        clear_rgba: [f32; 4],
    ) {
        let mm_first = self.hud.upload(gpu);
        let mut pass = gpu.begin_pass(target, PassAction::clear(clear_rgba));
        self.hud.draw(&mut pass, screen_w, screen_h, mm_first);
        pass.end();
    }

    pub fn save_screenshot<P: AsRef<Path>>(
        &self,
        gpu: &mut GfxDevice,
        rt: RenderTargetId,
        width: u32,
        height: u32,
        path: P,
    ) -> Result<(), String> {
        gpu.save_target_ppm(rt, width, height, path)
    }

    pub fn destroy(self, gpu: &mut GfxDevice) {
        self.hud.destroy(gpu);
        if let Some((rt, _, _)) = self.offscreen {
            gpu.destroy_render_target(rt);
        }
        if let Some((rt, _, _)) = self.compose_rt {
            gpu.destroy_render_target(rt);
        }
        for tid in self.tex_cache.into_values() {
            gpu.destroy_texture(tid);
        }
        for entry in self.packed_tex_cache.into_values() {
            gpu.destroy_texture(entry.id);
        }
        gpu.destroy_texture(self.white_tex);
        gpu.destroy_texture(self.shadow_tex);
        gpu.destroy_texture(self.ring_tex);
        gpu.destroy_texture(self.beam_tex);
        gpu.destroy_texture(self.glow_tex);
        gpu.destroy_buffer(self.shadow_vbo);
        gpu.destroy_buffer(self.shadow_ibo);
        gpu.destroy_buffer(self.decal_vbo);
        gpu.destroy_buffer(self.decal_ibo);
        gpu.destroy_buffer(self.beam_vbo);
        gpu.destroy_buffer(self.beam_ibo);
        gpu.destroy_buffer(self.particle_vbo);
        gpu.destroy_buffer(self.particle_ibo);
        gpu.destroy_pipeline(self.pipe_static);
        gpu.destroy_pipeline(self.pipe_opaque);
        gpu.destroy_pipeline(self.pipe_alphatest);
        gpu.destroy_pipeline(self.pipe_blend);
        gpu.destroy_pipeline(self.pipe_additive);
        gpu.destroy_pipeline(self.pipe_blit);
        gpu.destroy_shader(self.sh_mesh);
        gpu.destroy_shader(self.sh_opaque);
        gpu.destroy_shader(self.sh_static);
        gpu.destroy_shader(self.sh_blit);
    }
}

fn ensure_rt(
    slot: &mut Option<(RenderTargetId, u32, u32)>,
    gpu: &mut GfxDevice,
    width: u32,
    height: u32,
    label: &str,
) -> Result<RenderTargetId, String> {
    let width = width.max(1);
    let height = height.max(1);
    if let Some((rt, w, h)) = *slot {
        if w == width && h == height {
            return Ok(rt);
        }
        gpu.destroy_render_target(rt);
    }
    let rt = gpu.create_render_target(&RenderTargetDesc {
        width,
        height,
        with_depth: true,
        sampler: SamplerDesc {
            min_filter: Filter::Linear,
            mag_filter: Filter::Linear,
            mip_filter: None,
            wrap_u: Wrap::ClampToEdge,
            wrap_v: Wrap::ClampToEdge,
        },
        label,
    })?;
    *slot = Some((rt, width, height));
    Ok(rt)
}

#[inline]
fn cull_sphere_intersects_xy(cull: Option<CullSphere>, min: [f32; 3], max: [f32; 3]) -> bool {
    let Some(cs) = cull else {
        return true;
    };
    let cx = cs.center[0].clamp(min[0], max[0]);
    let cy = cs.center[1].clamp(min[1], max[1]);
    let dx = cs.center[0] - cx;
    let dy = cs.center[1] - cy;
    dx * dx + dy * dy <= cs.radius * cs.radius
}
