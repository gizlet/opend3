//! Single-batch 2D HUD renderer over `game-kit-host::font::FontAtlas` (CJK + Latin + solid rects)
//! plus a single-quad dynamic minimap texture (respecting RK3326's 2D vertex budget).

use game_kit_gfx::{
    impl_gfx_pod, slice_as_bytes, upload_font_atlas_dirty, Bindings, BlendState, BufferDesc,
    BufferId, BufferKind, BufferUsage, CullMode, DepthState, GfxDevice, IndexType, Pass,
    PipelineDesc, PipelineId, Primitive, SamplerDesc, ShaderId, TextureDesc, TextureFormat,
    TextureId, TextureMip, VertexAttr, VertexBufferLayout, VertexFormat, VertexStep,
};
use game_kit_host::font::{FontAtlas, FontConfig};

use crate::shaders_gen;

const MAX_QUADS: usize = 2048;
pub const MINIMAP_SIZE: usize = 48;

#[derive(Clone, Copy)]
#[repr(C)]
struct HudVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [u8; 4],
}
impl_gfx_pod!(HudVertex);

#[derive(Clone, Copy)]
#[repr(C)]
struct HudParams {
    screen: [f32; 4], // inv_w, inv_h, is_r8_alpha, unused
}
impl_gfx_pod!(HudParams);

pub struct HudRenderer {
    atlas: FontAtlas,
    font_tex: TextureId,
    minimap_tex: TextureId,
    sh_hud: ShaderId,
    pipe_hud: PipelineId,
    vbo: BufferId,
    ibo: BufferId,
    verts: Vec<HudVertex>,
    quad_count: usize,
    minimap_quad: Option<(f32, f32, f32, f32)>,
}

impl HudRenderer {
    pub fn new(gpu: &mut GfxDevice, has_depth_attachment: bool) -> Result<Self, String> {
        let atlas = FontAtlas::from_config(&FontConfig::default());
        let (aw, ah) = atlas.atlas_dims();
        let init_rgba = atlas.initial_rgba();
        let font_tex = gpu.create_texture(&TextureDesc {
            width: aw as u32,
            height: ah as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: aw as u32,
                height: ah as u32,
                data: &init_rgba,
            }],
            generate_mipmaps: false,
            label: "opend3_font_atlas",
        })?;

        let mm_init = vec![0u8; MINIMAP_SIZE * MINIMAP_SIZE * 4];
        let minimap_tex = gpu.create_texture(&TextureDesc {
            width: MINIMAP_SIZE as u32,
            height: MINIMAP_SIZE as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::nearest_clamp(),
            mips: &[TextureMip {
                width: MINIMAP_SIZE as u32,
                height: MINIMAP_SIZE as u32,
                data: &mm_init,
            }],
            generate_mipmaps: false,
            label: "opend3_minimap",
        })?;

        let sh_hud = gpu.create_shader(&shaders_gen::HUD)?;
        let layout = [VertexBufferLayout {
            stride: std::mem::size_of::<HudVertex>() as u32,
            step: VertexStep::PerVertex,
            attrs: &[
                VertexAttr {
                    location: 0,
                    offset: 0,
                    format: VertexFormat::Float2,
                },
                VertexAttr {
                    location: 1,
                    offset: 8,
                    format: VertexFormat::Float2,
                },
                VertexAttr {
                    location: 2,
                    offset: 16,
                    format: VertexFormat::UByte4Norm,
                },
            ],
        }];
        let pipe_hud = gpu.create_pipeline(&PipelineDesc {
            shader: sh_hud,
            vertex_buffers: &layout,
            primitive: Primitive::Triangles,
            cull: CullMode::None,
            depth: DepthState::DISABLED,
            blend: Some(BlendState::ALPHA),
            has_depth_attachment,
            label: "opend3_hud",
            ..Default::default()
        })?;

        let vbo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Vertex,
            usage: BufferUsage::Stream,
            size: MAX_QUADS * 4 * std::mem::size_of::<HudVertex>(),
            data: None,
            label: "opend3_hud_vbo",
        })?;

        let mut indices = Vec::with_capacity(MAX_QUADS * 6);
        for q in 0..MAX_QUADS as u16 {
            let b = q * 4;
            indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        let ibo = gpu.create_buffer(&BufferDesc {
            kind: BufferKind::Index,
            usage: BufferUsage::Immutable,
            size: 0,
            data: Some(slice_as_bytes(&indices)),
            label: "opend3_hud_ibo",
        })?;

        Ok(Self {
            atlas,
            font_tex,
            minimap_tex,
            sh_hud,
            pipe_hud,
            vbo,
            ibo,
            verts: Vec::with_capacity(1024),
            quad_count: 0,
            minimap_quad: None,
        })
    }

    pub fn font_name(&self) -> &str {
        self.atlas.font_name()
    }

    pub fn begin(&mut self) {
        self.atlas.begin_frame();
        self.verts.clear();
        self.quad_count = 0;
        self.minimap_quad = None;
    }

    pub fn update_minimap(&mut self, gpu: &mut GfxDevice, rgba: &[u8]) {
        if rgba.len() == MINIMAP_SIZE * MINIMAP_SIZE * 4 {
            gpu.update_texture_region(
                self.minimap_tex,
                0,
                0,
                MINIMAP_SIZE as u32,
                MINIMAP_SIZE as u32,
                rgba,
            );
        }
    }

    pub fn place_minimap(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.minimap_quad = Some((x, y, w, h));
    }

    pub fn clear_minimap(&mut self) {
        self.minimap_quad = None;
    }

    pub fn measure_text(&self, text: &str, scale: f32) -> f32 {
        self.atlas.measure_text(text, scale)
    }

    pub fn text_height(&self, scale: f32) -> f32 {
        self.atlas.text_height(scale)
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) {
        let (wu, wv) = self.atlas.white_uv();
        self.push_quad(x, y, x + w, y + h, wu, wv, wu, wv, color);
    }

    pub fn rect_outline(&mut self, x: f32, y: f32, w: f32, h: f32, t: f32, color: [u8; 4]) {
        self.rect(x, y, w, t, color);
        self.rect(x, y + h - t, w, t, color);
        self.rect(x, y + t, t, (h - 2.0 * t).max(0.0), color);
        self.rect(x + w - t, y + t, t, (h - 2.0 * t).max(0.0), color);
    }

    /// Semi-transparent obsidian panel framed by a subtle beveled gold border.
    pub fn panel(&mut self, x: f32, y: f32, w: f32, h: f32, title: &str, scale: f32) {
        self.rect(x, y, w, h, [14, 11, 10, 232]);
        self.rect_outline(x, y, w, h, 2.0, [156, 122, 62, 238]);
        self.rect_outline(x + 3.0, y + 3.0, w - 6.0, h - 6.0, 1.0, [74, 56, 30, 190]);
        if !title.is_empty() {
            let hdr_h = 24.0 * scale;
            self.rect(x + 2.0, y + 2.0, w - 4.0, hdr_h, [34, 22, 16, 235]);
            self.rect(x + 2.0, y + hdr_h + 2.0, w - 4.0, 1.0, [132, 100, 48, 220]);
            let tw = self.measure_text(title, scale * 0.95);
            self.text(
                x + (w - tw) * 0.5,
                y + 5.0 * scale,
                scale * 0.95,
                title,
                [242, 212, 138, 255],
            );
        }
    }

    /// Circular HP/Fury glass globe composed of horizontal quad slices (18 slices = ~37 quads).
    #[allow(clippy::too_many_arguments)]
    pub fn globe(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        fill: f32,
        bg: [u8; 4],
        fill_lo: [u8; 4],
        fill_hi: [u8; 4],
        rim: [u8; 4],
    ) {
        const SLICES: usize = 28;
        let fill = fill.clamp(0.0, 1.0);
        let r_out = radius + 2.0;
        let step = (r_out * 2.0) / SLICES as f32;
        let fill_y = cy + radius - fill * (radius * 2.0);
        for i in 0..SLICES {
            let y0 = cy - r_out + i as f32 * step;
            let ym = y0 + step * 0.5 - cy;
            let hw_out = (r_out * r_out - ym * ym).max(0.0).sqrt();
            if hw_out > 0.5 {
                self.rect(cx - hw_out, y0, hw_out * 2.0, step + 0.5, rim);
            }
            let hw_in = (radius * radius - ym * ym).max(0.0).sqrt();
            if hw_in > 0.5 {
                let col = if y0 + step * 0.5 >= fill_y && fill > 0.001 {
                    let g = ((cy + radius - (y0 + step * 0.5)) / (radius * 2.0)).clamp(0.0, 1.0);
                    [
                        (fill_lo[0] as f32 + (fill_hi[0] as f32 - fill_lo[0] as f32) * g) as u8,
                        (fill_lo[1] as f32 + (fill_hi[1] as f32 - fill_lo[1] as f32) * g) as u8,
                        (fill_lo[2] as f32 + (fill_hi[2] as f32 - fill_lo[2] as f32) * g) as u8,
                        245,
                    ]
                } else {
                    bg
                };
                self.rect(cx - hw_in, y0, hw_in * 2.0, step + 0.5, col);
            }
        }
        // Subtle specular sheen in upper-left quadrant
        let sr = (radius * 0.24).max(3.0);
        self.rect(
            cx - radius * 0.42,
            cy - radius * 0.48,
            sr,
            sr * 0.65,
            [255, 255, 255, 68],
        );
    }

    pub fn text(&mut self, x: f32, y: f32, scale: f32, text: &str, color: [u8; 4]) {
        let mut pending = Vec::new();
        self.atlas
            .layout_text(x, y, scale, text, |x0, y0, x1, y1, u0, v0, u1, v1| {
                pending.push((x0, y0, x1, y1, u0, v0, u1, v1));
            });
        for (x0, y0, x1, y1, u0, v0, u1, v1) in pending {
            self.push_quad(x0, y0, x1, y1, u0, v0, u1, v1, color);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        color: [u8; 4],
    ) {
        if self.quad_count + 1 >= MAX_QUADS {
            return;
        }
        self.verts.extend_from_slice(&[
            HudVertex {
                pos: [x0, y0],
                uv: [u0, v0],
                color,
            },
            HudVertex {
                pos: [x1, y0],
                uv: [u1, v0],
                color,
            },
            HudVertex {
                pos: [x1, y1],
                uv: [u1, v1],
                color,
            },
            HudVertex {
                pos: [x0, y1],
                uv: [u0, v1],
                color,
            },
        ]);
        self.quad_count += 1;
    }

    /// Upload dirty font atlas rows & HUD vertex buffer before starting the compose render pass.
    pub fn upload(&mut self, gpu: &mut GfxDevice) -> (u32, Option<u32>) {
        upload_font_atlas_dirty(gpu, &mut self.atlas, self.font_tex);
        let main_quads = self.quad_count as u32;
        let mm_first = if let Some((x, y, w, h)) = self.minimap_quad {
            let start_idx = main_quads * 6;
            self.verts.extend_from_slice(&[
                HudVertex {
                    pos: [x, y],
                    uv: [0.0, 0.0],
                    color: [255, 255, 255, 255],
                },
                HudVertex {
                    pos: [x + w, y],
                    uv: [1.0, 0.0],
                    color: [255, 255, 255, 255],
                },
                HudVertex {
                    pos: [x + w, y + h],
                    uv: [1.0, 1.0],
                    color: [255, 255, 255, 255],
                },
                HudVertex {
                    pos: [x, y + h],
                    uv: [0.0, 1.0],
                    color: [255, 255, 255, 255],
                },
            ]);
            Some(start_idx)
        } else {
            None
        };
        if !self.verts.is_empty() {
            gpu.update_buffer(self.vbo, slice_as_bytes(&self.verts));
        }
        (main_quads, mm_first)
    }

    /// Draw the uploaded HUD inside an active pass.
    pub fn draw(
        &self,
        pass: &mut Pass<'_>,
        screen_w: u32,
        screen_h: u32,
        main_quads: u32,
        mm_first: Option<u32>,
    ) {
        if main_quads == 0 && mm_first.is_none() {
            return;
        }
        let params = HudParams {
            screen: [
                1.0 / screen_w.max(1) as f32,
                1.0 / screen_h.max(1) as f32,
                0.0,
                0.0,
            ],
        };
        pass.set_pipeline(self.pipe_hud);
        pass.set_uniform(0, &params);
        if main_quads > 0 {
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.ibo, IndexType::U16, 0)),
                textures: &[self.font_tex],
            });
            pass.draw_indexed(0, main_quads * 6, 1);
        }
        if let Some(first) = mm_first {
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.ibo, IndexType::U16, 0)),
                textures: &[self.minimap_tex],
            });
            pass.draw_indexed(first, 6, 1);
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.verts.len()
    }

    pub fn destroy(self, gpu: &mut GfxDevice) {
        gpu.destroy_buffer(self.vbo);
        gpu.destroy_buffer(self.ibo);
        gpu.destroy_pipeline(self.pipe_hud);
        gpu.destroy_shader(self.sh_hud);
        gpu.destroy_texture(self.font_tex);
        gpu.destroy_texture(self.minimap_tex);
    }
}
