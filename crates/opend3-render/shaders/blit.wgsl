// Single-tap fullscreen offscreen FBO blit with ACES filmic tone mapping, gothic warm/cool
// color grading, and subtle cinema vignette (1 texture fetch per pixel for Mali-G31 bandwidth).

struct BlitParams {
    // x = origin_top_left (1 on Vulkan, 0 on GL)
    // y = inv_src_w, z = inv_src_h, w = unused
    flags: vec4<f32>,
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
    let col = textureSample(tex_src, smp_src, in.uv).rgb;

    // Filmic ACES curve tuned for moody Diablo III contrast (rich darks, glowing warm firelight).
    let x = max(col * 0.94, vec3<f32>(0.0));
    let aces = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);

    // Subtle Diablo III gothic grade: warm amber torch highlights, cool indigo shadows, rich contrast.
    let luma = dot(aces, vec3<f32>(0.299, 0.587, 0.114));
    var graded = mix(vec3<f32>(luma), aces, 1.18);
    let hi_w = clamp((luma - 0.30) * 1.85, 0.0, 1.0);
    let lo_w = clamp((0.40 - luma) * 2.7, 0.0, 1.0);
    graded = graded * (vec3<f32>(1.0) + vec3<f32>(0.07, 0.022, -0.05) * hi_w + vec3<f32>(-0.065, -0.022, 0.07) * lo_w);

    // Fast radial gothic cinema vignette (bright center, softly framed dark edges).
    let centered = in.uv * 2.0 - vec2<f32>(1.0);
    let r2 = dot(centered, centered);
    let vig = 1.0 - clamp((r2 - 0.50) * 0.88, 0.0, 1.0) * 0.38;
    graded = clamp(graded * vig, vec3<f32>(0.0), vec3<f32>(1.0));

    return vec4<f32>(graded, 1.0);
}
