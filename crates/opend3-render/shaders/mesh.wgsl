// Single-source WGSL shaders for opend3 (compiled offline by `game-kit-shader`).
// Hybrid per-pixel directional/hemisphere/Blinn-Phong/Fresnel lighting + vertex-accumulated
// dynamic point lights (up to 8) keeps GLES 3.0 fragment cost lean for Mali-G31 while
// delivering crisp gothic armor glints, stone depth, and warm torch pools.

struct FrameParams {
    view_proj: mat4x4<f32>,
    sun_dir: vec4<f32>,               // xyz normalized towards sun, w = point_light_count (0..8)
    sun_color: vec4<f32>,             // rgb intensity
    hemi_sky: vec4<f32>,              // rgb
    hemi_ground: vec4<f32>,           // rgb
    fog_color: vec4<f32>,             // rgb, w = fog_start
    fog_params: vec4<f32>,            // x = inv_fog_range (0 = disabled), y = cam_x, z = cam_y, w = cam_z
    light_pos: array<vec4<f32>, 8>,   // xyz = world pos, w = inv_radius
    light_color: array<vec4<f32>, 8>, // rgb = color * intensity, w = unused
};

struct DrawParams {
    model: mat4x4<f32>,
    tint: vec4<f32>,
    flags: vec4<f32>, // x = use_lightmap, y = alpha_cutoff, z = 0 none / 1 vcolor dye / 2 unlit particle, w = lm_gain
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
    @location(2) pt_lit: vec4<f32>,   // rgb = dynamic point lights (or unlit particle rgb*a), a = fog factor
    @location(3) w_norm: vec3<f32>,   // interpolated world normal
    @location(4) view_dir: vec3<f32>, // interpolated view direction (world)
    @location(5) v_dye: vec3<f32>,    // vertex color dye (1,1,1 when unused)
};

@vertex
fn vs_mesh(in: MeshIn) -> MeshOut {
    var out: MeshOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;

    if (draw_u.flags.z > 1.5) {
        out.pt_lit = vec4<f32>(in.color.rgb * in.color.a, 0.0);
        out.w_norm = vec3<f32>(0.0, 0.0, 1.0);
        out.view_dir = vec3<f32>(0.0, 0.0, 1.0);
        out.v_dye = vec3<f32>(1.0, 1.0, 1.0);
        return out;
    }

    let wn_raw = (draw_u.model * vec4<f32>(in.normal, 0.0)).xyz;
    let wn_len = max(length(wn_raw), 0.0001);
    let wn = wn_raw / wn_len;
    out.w_norm = wn;

    let to_cam = frame_u.fog_params.yzw - wp.xyz;
    let cam_dist = length(to_cam);
    out.view_dir = to_cam / max(cam_dist, 0.001);

    // Accumulate up to 8 dynamic point lights per vertex (zero loop in fragment stage).
    var pt_rgb = vec3<f32>(0.0, 0.0, 0.0);
    let n_lights = i32(frame_u.sun_dir.w + 0.5);
    for (var i = 0; i < 8; i = i + 1) {
        if (i >= n_lights) {
            break;
        }
        let lp = frame_u.light_pos[i];
        let to_l = lp.xyz - wp.xyz;
        let dist = length(to_l);
        let att = clamp(1.0 - dist * lp.w, 0.0, 1.0);
        if (att > 0.0) {
            let ldir = to_l / max(dist, 0.001);
            let wrap = max(dot(wn, ldir) * 0.72 + 0.28, 0.14);
            pt_rgb = pt_rgb + frame_u.light_color[i].rgb * (att * att * wrap);
        }
    }

    if (draw_u.flags.z > 0.5) {
        out.v_dye = in.color.rgb;
    } else {
        out.v_dye = vec3<f32>(1.0, 1.0, 1.0);
    }

    var fog = 0.0;
    if (frame_u.fog_params.x > 0.0) {
        fog = clamp((cam_dist - frame_u.fog_color.w) * frame_u.fog_params.x, 0.0, 1.0);
    }

    out.pt_lit = vec4<f32>(pt_rgb, fog);
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex_diff, smp_diff, in.uv0);
    if (draw_u.flags.z > 1.5) {
        let c = albedo.rgb * in.pt_lit.rgb * draw_u.tint.rgb;
        if (albedo.a < 0.02) {
            discard;
        }
        return vec4<f32>(c, albedo.a * draw_u.tint.a);
    }
    if (draw_u.flags.y > 0.0 && albedo.a < draw_u.flags.y) {
        discard;
    }

    let wn = normalize(in.w_norm);
    let vd = normalize(in.view_dir);
    let luma = dot(albedo.rgb, vec3<f32>(0.299, 0.587, 0.114));

    // Per-pixel hemisphere + directional sun + albedo-weighted metallic specular
    let ndl = max(dot(wn, frame_u.sun_dir.xyz), 0.0);
    let hemi_t = clamp(wn.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi = mix(frame_u.hemi_ground.rgb, frame_u.hemi_sky.rgb, hemi_t);
    let half_v = normalize(frame_u.sun_dir.xyz + vd);
    let ndh = max(dot(wn, half_v), 0.0);

    var light = hemi + frame_u.sun_color.rgb * ndl + in.pt_lit.rgb;
    var spec_add = vec3<f32>(0.0, 0.0, 0.0);
    // Fast algebraic squaring (ndh^16) avoids expensive transcendental pow() on Mali-G31.
    let s2 = ndh * ndh;
    let s4 = s2 * s2;
    let s8 = s4 * s4;
    let s16 = s8 * s8;

    if (draw_u.flags.x > 0.5) {
        // Lightmapped static architecture/floor: moody gothic stone occlusion + warm torch pools.
        let lm_raw = textureSample(tex_lm, smp_lm, in.uv1).rgb * draw_u.flags.w;
        // S-curve deepens stone shadows & prevents cathedral tiles from washing out to pale grey.
        let lm_c = clamp(lm_raw, vec3<f32>(0.0), vec3<f32>(1.5));
        let lm_shaped = lm_c * mix(vec3<f32>(0.56), vec3<f32>(0.90), clamp(lm_c, vec3<f32>(0.0), vec3<f32>(1.0)));
        let dyn_l = (frame_u.sun_color.rgb * (ndl * 0.22) + in.pt_lit.rgb * 0.52);
        light = max(lm_shaped, frame_u.hemi_ground.rgb * 0.18) + dyn_l / (vec3<f32>(1.0) + dyn_l * 0.35);
        let floor_spec = s16 * (0.06 + luma * 0.11);
        spec_add = (frame_u.sun_color.rgb * 0.65 + in.pt_lit.rgb * 0.35) * floor_spec;
    } else {
        // Dynamic heroes, monsters, weapons & props: crisp metallic specular + gothic Fresnel rim.
        light = light / (vec3<f32>(1.0) + light * 0.26);
        let gloss = 0.16 + luma * 0.28;
        let spec = s16 * gloss;
        let f1 = clamp(1.0 - max(dot(wn, vd), 0.0), 0.0, 1.0);
        let rim = (f1 * f1 * f1) * 0.34;
        spec_add = frame_u.sun_color.rgb * spec + mix(frame_u.hemi_sky.rgb, vec3<f32>(0.85, 0.68, 0.46), 0.28) * rim;
    }

    var rgb = (albedo.rgb * in.v_dye * draw_u.tint.rgb) * light + spec_add;

    // Hit-flash white-hot blend when `tint.r > 1.8` (triggered on monster/hero damage).
    if (draw_u.tint.r > 1.8) {
        let flash = clamp((draw_u.tint.r - 1.5) * 0.48, 0.0, 0.72);
        rgb = mix(rgb, vec3<f32>(1.0, 0.96, 0.88), flash);
    }
    rgb = mix(rgb, frame_u.fog_color.rgb, in.pt_lit.a);
    return vec4<f32>(rgb, albedo.a * draw_u.tint.a);
}
