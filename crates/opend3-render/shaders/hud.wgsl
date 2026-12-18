// 2D pixel-space HUD quads (solid rects & R8 fontdue glyph atlas).

struct HudParams {
    screen: vec4<f32>, // x = inv_width, y = inv_height, z = is_r8_alpha, w = unused
};

@group(0) @binding(0) var<uniform> hud_u: HudParams;
@group(1) @binding(0) var tex_hud: texture_2d<f32>;
@group(1) @binding(1) var smp_hud: sampler;

struct HudIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct HudOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_hud(in: HudIn) -> HudOut {
    var out: HudOut;
    let nx = in.pos.x * hud_u.screen.x * 2.0 - 1.0;
    let ny = 1.0 - in.pos.y * hud_u.screen.y * 2.0;
    out.clip_pos = vec4<f32>(nx, ny, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_hud(in: HudOut) -> @location(0) vec4<f32> {
    let s = textureSample(tex_hud, smp_hud, in.uv);
    if (hud_u.screen.z > 0.5) {
        return vec4<f32>(in.color.rgb, in.color.a * s.r);
    }
    return in.color * s;
}
