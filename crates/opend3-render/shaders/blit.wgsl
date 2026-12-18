// Fullscreen offscreen FBO blit and 2D HUD / font shaders.

struct BlitParams {
    flags: vec4<f32>, // x = origin_top_left (1 on Vulkan, 0 on GL)
};

@group(0) @binding(0) var<uniform> blit_u: BlitParams;
@group(1) @binding(0) var tex_src: texture_2d<f32>;
@group(1) @binding(1) var smp_src: sampler;

struct BlitOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) vid: u32) -> BlitOut {
    let x = select(-1.0, 3.0, vid == 1u);
    let y = select(-1.0, 3.0, vid == 2u);
    var out: BlitOut;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    let u = x * 0.5 + 0.5;
    let v = select(y * 0.5 + 0.5, 0.5 - y * 0.5, blit_u.flags.x > 0.5);
    out.uv = vec2<f32>(u, v);
    return out;
}

@fragment
fn fs_blit(in: BlitOut) -> @location(0) vec4<f32> {
    return textureSample(tex_src, smp_src, in.uv);
}
