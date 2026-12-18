//! Thin isometric renderer for `opend3` over `game-kit-gfx` (GL 3.3/GLES 3.0 + Vulkan 1.3)
//! using offline-compiled single-source WGSL shaders (`game-kit-shader`).

pub mod math;
#[rustfmt::skip]
mod shaders_gen;

use std::collections::HashMap;
use std::path::Path;

use game_kit_gfx::{
    impl_gfx_pod, slice_as_bytes, Bindings, BlendState, BufferDesc, BufferId, BufferUsage,
    CullMode, DepthState, Filter, FrontFace, GfxDevice, IndexType, PassAction, PipelineDesc,
    PipelineId, Primitive, RenderTargetDesc, RenderTargetId, SamplerDesc, ShaderId, TextureDesc,
    TextureFormat, TextureId, TextureMip, VertexAttr, VertexBufferLayout, VertexFormat, VertexStep,
    Wrap,
};
use game_kit_pack::Aabb;
use opend3_formats::appearance::{AlphaMode, Appearance};
use opend3_formats::casc::CascArchive;
use opend3_formats::texture::decode_texture_sno;

use crate::math::Mat4;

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
}
impl_gfx_pod!(FrameParams);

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

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub draws: usize,
    pub triangles: usize,
    pub textures_cached: usize,
    pub vram_tex_bytes: usize,
}

pub struct Renderer {
    sh_mesh: ShaderId,
    sh_blit: ShaderId,
    pipe_opaque: PipelineId,
    pipe_alphatest: PipelineId,
    pipe_blend: PipelineId,
    pipe_additive: PipelineId,
    pipe_blit: PipelineId,
    white_tex: TextureId,
    tex_cache: HashMap<(i32, u32), TextureId>,
    tex_failed: HashMap<(i32, u32), ()>,
    vram_tex_bytes: usize,
    offscreen: Option<(RenderTargetId, u32, u32)>,
}

impl Renderer {
    pub fn new(gpu: &mut GfxDevice) -> Result<Self, String> {
        let sh_mesh = gpu.create_shader(&shaders_gen::MESH)?;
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

        let pipe_opaque = gpu.create_pipeline(&PipelineDesc {
            shader: sh_mesh,
            vertex_buffers: &mesh_layout,
            primitive: Primitive::Triangles,
            cull: CullMode::None,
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

        Ok(Self {
            sh_mesh,
            sh_blit,
            pipe_opaque,
            pipe_alphatest,
            pipe_blend,
            pipe_additive,
            pipe_blit,
            white_tex,
            tex_cache: HashMap::new(),
            tex_failed: HashMap::new(),
            vram_tex_bytes: 4,
            offscreen: None,
        })
    }

    pub fn ensure_offscreen(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
    ) -> Result<RenderTargetId, String> {
        let width = width.max(1);
        let height = height.max(1);
        if let Some((rt, w, h)) = self.offscreen {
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
            label: "opend3_scene_rt",
        })?;
        self.offscreen = Some((rt, width, height));
        Ok(rt)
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
            mip_filter: Some(Filter::Linear),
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
            let verts: Vec<MeshVertex> = sub
                .vertices
                .iter()
                .map(|v| {
                    bounds.expand(v.pos);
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
                kind: game_kit_gfx::BufferKind::Vertex,
                usage: BufferUsage::Immutable,
                size: 0,
                data: Some(slice_as_bytes(&verts)),
                label: "app_vbo",
            })?;
            let ibo = gpu.create_buffer(&BufferDesc {
                kind: game_kit_gfx::BufferKind::Index,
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
            let lightmap = sm
                .and_then(|m| m.lightmap_sno)
                .and_then(|tid| self.get_or_load_texture(gpu, arc, tid, max_tex.max(512), true));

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

    pub fn render_to_offscreen(
        &mut self,
        gpu: &mut GfxDevice,
        width: u32,
        height: u32,
        clear_rgba: [f32; 4],
        frame: &FrameParams,
        draws: &[DrawCall<'_>],
    ) -> Result<(RenderTargetId, FrameStats), String> {
        let rt = self.ensure_offscreen(gpu, width, height)?;
        let mut stats = FrameStats {
            textures_cached: self.tex_cache.len(),
            vram_tex_bytes: self.vram_tex_bytes,
            ..Default::default()
        };

        let mut pass = gpu.begin_pass(Some(rt), PassAction::clear(clear_rgba));
        // Two-pass order: opaque + alphatest, then alphablend + additive.
        for transparent_pass in [false, true] {
            for dc in draws {
                for sm in &dc.appearance.submeshes {
                    let is_trans =
                        matches!(sm.alpha_mode, AlphaMode::AlphaBlend | AlphaMode::Additive);
                    if is_trans != transparent_pass {
                        continue;
                    }
                    let (pipe, cutoff) = match sm.alpha_mode {
                        AlphaMode::Opaque => (self.pipe_opaque, 0.0),
                        AlphaMode::AlphaTest => (self.pipe_alphatest, 0.4),
                        AlphaMode::AlphaBlend => (self.pipe_blend, 0.01),
                        AlphaMode::Additive => (self.pipe_additive, 0.01),
                    };
                    let (lm_tex, use_lm) = match (dc.use_lightmap, sm.lightmap) {
                        (true, Some(t)) => (t, 1.0),
                        _ => (self.white_tex, 0.0),
                    };
                    pass.set_pipeline(pipe);
                    pass.set_uniform(0, frame);
                    pass.set_uniform(
                        1,
                        &DrawParams {
                            model: dc.model,
                            tint: dc.tint,
                            flags: [use_lm, cutoff, 0.0, dc.lm_gain],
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
        }
        pass.end();
        Ok((rt, stats))
    }

    pub fn blit_to_screen(&self, gpu: &mut GfxDevice, rt: RenderTargetId) {
        let origin_top_left = if gpu.caps().origin_top_left { 1.0 } else { 0.0 };
        let rt_tex = gpu.render_target_texture(rt);
        let mut pass = gpu.begin_pass(None, PassAction::clear([0.05, 0.05, 0.07, 1.0]));
        pass.set_pipeline(self.pipe_blit);
        pass.set_uniform(
            0,
            &BlitParams {
                flags: [origin_top_left, 0.0, 0.0, 0.0],
            },
        );
        pass.set_bindings(&Bindings {
            vertex_buffers: &[],
            vertex_offsets: &[],
            index_buffer: None,
            textures: &[rt_tex],
        });
        pass.draw(0, 3, 1);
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
        if let Some((rt, _, _)) = self.offscreen {
            gpu.destroy_render_target(rt);
        }
        for tid in self.tex_cache.into_values() {
            gpu.destroy_texture(tid);
        }
        gpu.destroy_texture(self.white_tex);
        gpu.destroy_pipeline(self.pipe_opaque);
        gpu.destroy_pipeline(self.pipe_alphatest);
        gpu.destroy_pipeline(self.pipe_blend);
        gpu.destroy_pipeline(self.pipe_additive);
        gpu.destroy_pipeline(self.pipe_blit);
        gpu.destroy_shader(self.sh_mesh);
        gpu.destroy_shader(self.sh_blit);
    }
}
