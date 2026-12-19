// Fullscreen offscreen FBO blit with single-pass Contrast-Adaptive Sharpening (CAS-lite),
// ACES filmic tone mapping, gothic warm/cool color grade, and subtle cinema vignette.

struct BlitParams {
    // x = origin_top_left (1 on Vulkan, 0 on GL)
    // y = inv_src_w (1.0 / render_width)
    // z = inv_src_h (1.0 / render_height)
    // w = sharpen_strength (e.g. 0.35; 0 disables 4-tap sharpen)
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
    let center = textureSample(tex_src, smp_src, in.uv).rgb;
    var col = center;

    // 4-tap contrast-adaptive sharpening (CAS-lite): crisps cobblestones & armor without halos.
    let sharp = blit_u.flags.w;
    if (sharp > 0.01) {
        let dx = vec2<f32>(blit_u.flags.y, 0.0);
        let dy = vec2<f32>(0.0, blit_u.flags.z);
        let n = textureSample(tex_src, smp_src, in.uv - dy).rgb;
        let s = textureSample(tex_src, smp_src, in.uv + dy).rgb;
        let w = textureSample(tex_src, smp_src, in.uv - dx).rgb;
        let e = textureSample(tex_src, smp_src, in.uv + dx).rgb;
        let mn = min(center, min(min(n, s), min(w, e)));
        let mx = max(center, max(max(n, s), max(w, e)));
        let avg = (n + s + w + e) * 0.25;
        let detail = center - avg;
        // Damp sharpening on already high-contrast edges to avoid dark/bright ringing.
        let contrast = mx - mn;
        let weight = clamp(vec3<f32>(1.0) - contrast * 1.15, vec3<f32>(0.18), vec3<f32>(1.0));
        col = clamp(center + detail * (sharp * 1.45) * weight, vec3<f32>(0.0), vec3<f32>(4.0));
    }

    // Filmic ACES curve tuned for moody Diablo III contrast (rich darks, glowing warm firelight).
    let x = max(col * 0.94, vec3<f32>(0.0));
    let aces = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);

    // Subtle Diablo III gothic grade: rich warm amber firelight, deep slate shadows, crisp saturation.
    let luma = dot(aces, vec3<f32>(0.299, 0.587, 0.114));
    var graded = mix(vec3<f32>(luma), aces, 1.16);
    // Warm highlights + cool deep shadows (subtle split-tone)
    let hi_w = smoothstep(0.32, 0.88, luma);
    let lo_w = 1.0 - smoothstep(0.04, 0.42, luma);
    graded = graded * (vec3<f32>(1.0) + vec3<f32>(0.06, 0.018, -0.045) * hi_w + vec3<f32>(-0.055, -0.02, 0.06) * lo_w);

    // Subtle gothic cinema vignette (bright center, softly framed dark edges).
    let centered = in.uv * 2.0 - vec2<f32>(1.0);
    let r2 = dot(centered, centered);
    let vig = 1.0 - smoothstep(0.52, 1.68, r2) * 0.34;
    graded = clamp(graded * vig, vec3<f32>(0.0), vec3<f32>(1.0));

    return vec4<f32>(graded, 1.0);
}
