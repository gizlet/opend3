// Single-source WGSL shaders for opend3 (compiled offline by `game-kit-shader`).
// Vertex-lit directional + hemisphere lighting keeps the GLES 3.0 fragment stage
// to pure texture sampling + multiply in mediump FP16 (Mali-G31 budget).

struct FrameParams {
    view_proj: mat4x4<f32>,
    sun_dir: vec4<f32>,     // xyz normalized towards sun, w = unused
    sun_color: vec4<f32>,   // rgb intensity
    hemi_sky: vec4<f32>,    // rgb
    hemi_ground: vec4<f32>, // rgb
    fog_color: vec4<f32>,   // rgb, w = fog_start
    fog_params: vec4<f32>,  // x = inv_fog_range (0 = disabled), y = cam_x, z = cam_y, w = cam_z
};

struct DrawParams {
    model: mat4x4<f32>,
    tint: vec4<f32>,
    flags: vec4<f32>,       // x = use_lightmap, y = alpha_cutoff, z = use_vcolor, w = lm_gain
};

@group(0) @binding(0) var<uniform> frame_u: FrameParams;
@group(0) @binding(1) var<uniform> draw_u: DrawParams;

@group(1) @binding(0) var tex_diff: texture_2d<f32>;
@group(1) @binding(1) var smp_diff: sampler;
@group(1) @binding(2) var tex_lm: texture_2d<f32>;
@group(1) @binding(3) var smp_lm: sampler;

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) color: vec4<f32>,
};

struct MeshOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) uv1: vec2<f32>,
    @location(2) lit: vec4<f32>, // rgb = vertex lighting, a = fog factor
};

@vertex
fn vs_mesh(in: MeshIn) -> MeshOut {
    var out: MeshOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;

    let wn_raw = (draw_u.model * vec4<f32>(in.normal, 0.0)).xyz;
    let wn_len = max(length(wn_raw), 0.0001);
    let wn = wn_raw / wn_len;

    let ndl = max(dot(wn, frame_u.sun_dir.xyz), 0.0);
    // D3 world coordinates are Z-up
    let hemi_t = clamp(wn.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi = mix(frame_u.hemi_ground.rgb, frame_u.hemi_sky.rgb, hemi_t);
    var lit_rgb = hemi + frame_u.sun_color.rgb * ndl;
    if (draw_u.flags.z > 0.5) {
        lit_rgb = lit_rgb * in.color.rgb;
    }

    var fog = 0.0;
    if (frame_u.fog_params.x > 0.0) {
        let d = length(wp.xyz - frame_u.fog_params.yzw);
        fog = clamp((d - frame_u.fog_color.w) * frame_u.fog_params.x, 0.0, 1.0);
    }

    out.lit = vec4<f32>(lit_rgb, fog);
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex_diff, smp_diff, in.uv0);
    if (draw_u.flags.y > 0.0 && albedo.a < draw_u.flags.y) {
        discard;
    }
    var light = in.lit.rgb;
    if (draw_u.flags.x > 0.5) {
        let lm = textureSample(tex_lm, smp_lm, in.uv1).rgb * draw_u.flags.w;
        light = max(lm, frame_u.hemi_ground.rgb * 0.45) + in.lit.rgb * 0.25;
    }
    var rgb = albedo.rgb * draw_u.tint.rgb * light;
    rgb = mix(rgb, frame_u.fog_color.rgb, in.lit.a);
    return vec4<f32>(rgb, albedo.a * draw_u.tint.a);
}
