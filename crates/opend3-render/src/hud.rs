//! Multi-batch 2D HUD renderer over `game-kit-host::font::FontAtlas` (CJK + Latin + solid rects),
//! a packed Console/Switch 2DUI sprite atlas (`ui/atlas`), and a dynamic minimap texture.

use std::f32::consts::{FRAC_PI_2, TAU};

use game_kit_gfx::{
    impl_gfx_pod, slice_as_bytes, upload_font_atlas_dirty, Bindings, BlendState, BufferDesc,
    BufferId, BufferKind, BufferUsage, CullMode, DepthState, GfxDevice, IndexType, Pass,
    PipelineDesc, PipelineId, Primitive, SamplerDesc, ShaderId, TextureDesc, TextureFormat,
    TextureId, TextureMip, VertexAttr, VertexBufferLayout, VertexFormat, VertexStep,
};
use game_kit_host::font::{FontAtlas, FontConfig};

use crate::shaders_gen;

const MAX_QUADS: usize = 4096;
pub const MINIMAP_SIZE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HudTexKind {
    Font,
    UiAtlas,
    MenuAtlas,
    Minimap,
    Custom,
}

#[derive(Clone, Copy)]
struct HudBatch {
    tex: HudTexKind,
    start_quad: u32,
    quad_count: u32,
}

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
    ui_atlas_tex: Option<TextureId>,
    menu_atlas_tex: Option<TextureId>,
    custom_tex: Option<TextureId>,
    minimap_tex: [TextureId; 2],
    minimap_cur: usize,
    sh_hud: ShaderId,
    pipe_hud: PipelineId,
    vbo: BufferId,
    ibo: BufferId,
    verts: Vec<HudVertex>,
    batches: Vec<HudBatch>,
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
        let mm_desc = TextureDesc {
            width: MINIMAP_SIZE as u32,
            height: MINIMAP_SIZE as u32,
            format: TextureFormat::Rgba8,
            sampler: SamplerDesc::linear_clamp(),
            mips: &[TextureMip {
                width: MINIMAP_SIZE as u32,
                height: MINIMAP_SIZE as u32,
                data: &mm_init,
            }],
            generate_mipmaps: false,
            label: "opend3_minimap",
        };
        let minimap_tex = [gpu.create_texture(&mm_desc)?, gpu.create_texture(&mm_desc)?];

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
            ui_atlas_tex: None,
            menu_atlas_tex: None,
            custom_tex: None,
            minimap_tex,
            minimap_cur: 0,
            sh_hud,
            pipe_hud,
            vbo,
            ibo,
            verts: Vec::with_capacity(2048),
            batches: Vec::with_capacity(16),
            quad_count: 0,
            minimap_quad: None,
        })
    }

    /// Bind (or clear) the packed 2DUI sprite atlas texture. Lifetime is owned by `Renderer`.
    pub fn set_ui_atlas(&mut self, tex: Option<TextureId>) {
        self.ui_atlas_tex = tex;
    }

    pub fn ui_atlas_id(&self) -> Option<TextureId> {
        self.ui_atlas_tex
    }

    /// Bind (or clear) the packed gothic menu/character-select 2DUI atlas (`ui/menu_atlas`).
    pub fn set_menu_atlas(&mut self, tex: Option<TextureId>) {
        self.menu_atlas_tex = tex;
    }

    pub fn menu_atlas_id(&self) -> Option<TextureId> {
        self.menu_atlas_tex
    }

    pub fn has_menu_atlas(&self) -> bool {
        self.menu_atlas_tex.is_some()
    }

    /// Draw a sprite from the packed gothic menu atlas (`ui/menu_atlas`).
    pub fn menu_sprite(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        color: [u8; 4],
    ) -> bool {
        if self.menu_atlas_tex.is_none() {
            return false;
        }
        self.push_quad_tex(
            HudTexKind::MenuAtlas,
            x,
            y,
            x + w,
            y + h,
            uv[0],
            uv[1],
            uv[2],
            uv[3],
            color,
        );
        true
    }

    /// Draw the left `fill` fraction (`0.0..=1.0`) of a menu atlas sprite (e.g. Boss HP bar fill).
    #[allow(clippy::too_many_arguments)]
    pub fn menu_sprite_clipped_left(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        fill: f32,
        color: [u8; 4],
    ) -> bool {
        if self.menu_atlas_tex.is_none() {
            return false;
        }
        let f = fill.clamp(0.0, 1.0);
        if f <= 0.002 {
            return true;
        }
        let u1 = uv[0] + (uv[2] - uv[0]) * f;
        self.push_quad_tex(
            HudTexKind::MenuAtlas,
            x,
            y,
            x + w * f,
            y + h,
            uv[0],
            uv[1],
            u1,
            uv[3],
            color,
        );
        true
    }

    /// Bind (or clear) a temporary full-color RGBA texture (e.g. cutscene video frame).
    /// Lifetime is owned by the caller.
    pub fn set_custom_tex(&mut self, tex: Option<TextureId>) {
        self.custom_tex = tex;
    }

    /// Draw a quad sampled from the currently bound `custom_tex` in painter's order.
    pub fn draw_custom(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) -> bool {
        if self.custom_tex.is_none() {
            return false;
        }
        self.push_quad_tex(
            HudTexKind::Custom,
            x,
            y,
            x + w,
            y + h,
            0.0,
            0.0,
            1.0,
            1.0,
            color,
        );
        true
    }

    pub fn has_ui_atlas(&self) -> bool {
        self.ui_atlas_tex.is_some()
    }

    pub fn font_name(&self) -> &str {
        self.atlas.font_name()
    }

    pub fn begin(&mut self) {
        self.atlas.begin_frame();
        self.verts.clear();
        self.batches.clear();
        self.quad_count = 0;
        self.minimap_quad = None;
    }

    pub fn update_minimap(&mut self, gpu: &mut GfxDevice, rgba: &[u8]) {
        if rgba.len() == MINIMAP_SIZE * MINIMAP_SIZE * 4 {
            // Ping-pong between two textures so glTexSubImage2D never stalls an in-flight
            // Mali-G31 / Panfrost frame still sampling the previous minimap texture.
            self.minimap_cur ^= 1;
            gpu.update_texture_region(
                self.minimap_tex[self.minimap_cur],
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

    /// Draw the dynamic minimap quad inline in painter's order (allowing borders/icons on top).
    pub fn draw_minimap(&mut self, x: f32, y: f32, w: f32, h: f32, alpha: u8) {
        self.push_quad_tex(
            HudTexKind::Minimap,
            x,
            y,
            x + w,
            y + h,
            0.0,
            0.0,
            1.0,
            1.0,
            [255, 255, 255, alpha],
        );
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
        self.push_quad_tex(HudTexKind::Font, x, y, x + w, y + h, wu, wv, wu, wv, color);
    }

    /// Vertical gradient rectangle (interpolated per-vertex on GPU, zero extra draw calls).
    pub fn rect_grad_v(&mut self, x: f32, y: f32, w: f32, h: f32, top: [u8; 4], bot: [u8; 4]) {
        let (wu, wv) = self.atlas.white_uv();
        self.push_quad_colors(
            HudTexKind::Font,
            [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            [[wu, wv]; 4],
            [top, top, bot, bot],
        );
    }

    /// Horizontal gradient rectangle (interpolated per-vertex on GPU, zero extra draw calls).
    pub fn rect_grad_h(&mut self, x: f32, y: f32, w: f32, h: f32, left: [u8; 4], right: [u8; 4]) {
        let (wu, wv) = self.atlas.white_uv();
        self.push_quad_colors(
            HudTexKind::Font,
            [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            [[wu, wv]; 4],
            [left, right, right, left],
        );
    }

    /// Draw a sprite from the packed Console/Switch 2DUI atlas (`ui/atlas`).
    /// Returns `true` if the UI atlas is bound and the quad was queued.
    pub fn sprite(&mut self, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], color: [u8; 4]) -> bool {
        if self.ui_atlas_tex.is_none() {
            return false;
        }
        self.push_quad_tex(
            HudTexKind::UiAtlas,
            x,
            y,
            x + w,
            y + h,
            uv[0],
            uv[1],
            uv[2],
            uv[3],
            color,
        );
        true
    }

    /// Draw the bottom `fill` fraction (`0.0..=1.0`) of a 2DUI sprite (e.g. swirling resource orb).
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_clipped_bottom(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv: [f32; 4],
        fill: f32,
        color: [u8; 4],
    ) -> bool {
        if self.ui_atlas_tex.is_none() {
            return false;
        }
        let f = fill.clamp(0.0, 1.0);
        if f <= 0.002 {
            return true;
        }
        let y0 = y + h * (1.0 - f);
        let v0 = uv[1] + (uv[3] - uv[1]) * (1.0 - f);
        self.push_quad_tex(
            HudTexKind::UiAtlas,
            x,
            y0,
            x + w,
            y + h,
            uv[0],
            v0,
            uv[2],
            uv[3],
            color,
        );
        true
    }

    /// Smooth filled circle composed of radial triangle-pair quads (2 segments per quad).
    pub fn circle_disc(&mut self, cx: f32, cy: f32, radius: f32, segments: usize, color: [u8; 4]) {
        if radius <= 0.25 {
            return;
        }
        let segs = segments.clamp(8, 48);
        let (wu, wv) = self.atlas.white_uv();
        let uvs = [[wu, wv]; 4];
        let mut i = 0usize;
        while i < segs {
            let a0 = (i as f32 / segs as f32) * TAU;
            let a1 = ((i + 1).min(segs) as f32 / segs as f32) * TAU;
            let a2 = ((i + 2).min(segs) as f32 / segs as f32) * TAU;
            let p0 = [cx, cy];
            let p1 = [cx + a0.cos() * radius, cy + a0.sin() * radius];
            let p2 = [cx + a1.cos() * radius, cy + a1.sin() * radius];
            let p3 = if i + 1 < segs {
                [cx + a2.cos() * radius, cy + a2.sin() * radius]
            } else {
                p2
            };
            self.push_poly_quad(HudTexKind::Font, [p0, p1, p2, p3], uvs, color);
            i += 2;
        }
    }

    /// Smooth circular ring/bezel between `r_in` and `r_out`.
    pub fn circle_ring(
        &mut self,
        cx: f32,
        cy: f32,
        r_in: f32,
        r_out: f32,
        segments: usize,
        color: [u8; 4],
    ) {
        if r_out <= r_in || r_out <= 0.25 {
            return;
        }
        let segs = segments.clamp(8, 48);
        let (wu, wv) = self.atlas.white_uv();
        let uvs = [[wu, wv]; 4];
        for i in 0..segs {
            let a0 = (i as f32 / segs as f32) * TAU;
            let a1 = ((i + 1) as f32 / segs as f32) * TAU;
            let (c0, s0) = (a0.cos(), a0.sin());
            let (c1, s1) = (a1.cos(), a1.sin());
            let p0 = [cx + c0 * r_in, cy + s0 * r_in];
            let p1 = [cx + c0 * r_out, cy + s0 * r_out];
            let p2 = [cx + c1 * r_out, cy + s1 * r_out];
            let p3 = [cx + c1 * r_in, cy + s1 * r_in];
            self.push_poly_quad(HudTexKind::Font, [p0, p1, p2, p3], uvs, color);
        }
    }

    /// Clockwise radial cooldown sweep overlay covering the remaining `frac` (`0.0..=1.0`)
    /// of a circular skill button (unveiling clockwise from 12 o'clock as cooldown completes).
    pub fn radial_cooldown(&mut self, cx: f32, cy: f32, radius: f32, frac: f32, color: [u8; 4]) {
        let f = frac.clamp(0.0, 1.0);
        if f <= 0.005 || radius <= 0.5 {
            return;
        }
        if f >= 0.995 {
            self.circle_disc(cx, cy, radius, 24, color);
            return;
        }
        let start = -FRAC_PI_2 + (1.0 - f) * TAU;
        let span = f * TAU;
        let segs = ((f * 24.0).ceil() as usize).clamp(2, 24);
        let (wu, wv) = self.atlas.white_uv();
        let uvs = [[wu, wv]; 4];
        let mut i = 0usize;
        while i < segs {
            let a0 = start + (i as f32 / segs as f32) * span;
            let a1 = start + ((i + 1).min(segs) as f32 / segs as f32) * span;
            let a2 = start + ((i + 2).min(segs) as f32 / segs as f32) * span;
            let p0 = [cx, cy];
            let p1 = [cx + a0.cos() * radius, cy + a0.sin() * radius];
            let p2 = [cx + a1.cos() * radius, cy + a1.sin() * radius];
            let p3 = if i + 1 < segs {
                [cx + a2.cos() * radius, cy + a2.sin() * radius]
            } else {
                p2
            };
            self.push_poly_quad(HudTexKind::Font, [p0, p1, p2, p3], uvs, color);
            i += 2;
        }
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
            self.push_quad_tex(HudTexKind::Font, x0, y0, x1, y1, u0, v0, u1, v1, color);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad_tex(
        &mut self,
        tex: HudTexKind,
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
        self.push_poly_quad(
            tex,
            [[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            color,
        );
    }

    fn push_poly_quad(
        &mut self,
        tex: HudTexKind,
        p: [[f32; 2]; 4],
        uv: [[f32; 2]; 4],
        color: [u8; 4],
    ) {
        self.push_quad_colors(tex, p, uv, [color; 4]);
    }

    fn push_quad_colors(
        &mut self,
        tex: HudTexKind,
        p: [[f32; 2]; 4],
        uv: [[f32; 2]; 4],
        colors: [[u8; 4]; 4],
    ) {
        if self.quad_count + 1 >= MAX_QUADS {
            return;
        }
        let start = self.quad_count as u32;
        self.verts.extend_from_slice(&[
            HudVertex {
                pos: p[0],
                uv: uv[0],
                color: colors[0],
            },
            HudVertex {
                pos: p[1],
                uv: uv[1],
                color: colors[1],
            },
            HudVertex {
                pos: p[2],
                uv: uv[2],
                color: colors[2],
            },
            HudVertex {
                pos: p[3],
                uv: uv[3],
                color: colors[3],
            },
        ]);
        if let Some(last) = self.batches.last_mut() {
            if last.tex == tex && last.start_quad + last.quad_count == start {
                last.quad_count += 1;
            } else {
                self.batches.push(HudBatch {
                    tex,
                    start_quad: start,
                    quad_count: 1,
                });
            }
        } else {
            self.batches.push(HudBatch {
                tex,
                start_quad: start,
                quad_count: 1,
            });
        }
        self.quad_count += 1;
    }

    /// Upload dirty font atlas rows & HUD vertex buffer before starting the compose render pass.
    pub fn upload(&mut self, gpu: &mut GfxDevice) -> Option<u32> {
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
        mm_first
    }

    /// Draw the uploaded HUD inside an active pass.
    pub fn draw(&self, pass: &mut Pass<'_>, screen_w: u32, screen_h: u32, mm_first: Option<u32>) {
        if self.batches.is_empty() && mm_first.is_none() {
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
        for b in &self.batches {
            let tex = match b.tex {
                HudTexKind::Font => self.font_tex,
                HudTexKind::UiAtlas => self.ui_atlas_tex.unwrap_or(self.font_tex),
                HudTexKind::MenuAtlas => self.menu_atlas_tex.unwrap_or(self.font_tex),
                HudTexKind::Minimap => self.minimap_tex[self.minimap_cur],
                HudTexKind::Custom => self.custom_tex.unwrap_or(self.font_tex),
            };
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.ibo, IndexType::U16, 0)),
                textures: &[tex],
            });
            pass.draw_indexed(b.start_quad * 6, b.quad_count * 6, 1);
        }
        if let Some(first) = mm_first {
            pass.set_bindings(&Bindings {
                vertex_buffers: &[self.vbo],
                vertex_offsets: &[],
                index_buffer: Some((self.ibo, IndexType::U16, 0)),
                textures: &[self.minimap_tex[self.minimap_cur]],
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
        gpu.destroy_texture(self.minimap_tex[0]);
        gpu.destroy_texture(self.minimap_tex[1]);
    }
}
