// Single-source WGSL shaders for opend3 (compiled offline by `game-kit-shader`).
// Vertex-lit directional + hemisphere + Blinn-Phong specular + Fresnel rim + up to 8 dynamic
// point lights keeps the GLES 3.0 fragment stage lean for Mali-G31 / RK3326.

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
    @location(2) lit: vec4<f32>, // rgb = vertex lighting (or unlit particle rgb*a), a = fog factor
};

@vertex
fn vs_mesh(in: MeshIn) -> MeshOut {
    var out: MeshOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;

    if (draw_u.flags.z > 1.5) {
        out.lit = vec4<f32>(in.color.rgb * in.color.a, 0.0);
        return out;
    }

    let wn_raw = (draw_u.model * vec4<f32>(in.normal, 0.0)).xyz;
    let wn_len = max(length(wn_raw), 0.0001);
    let wn = wn_raw / wn_len;

    let to_cam = frame_u.fog_params.yzw - wp.xyz;
    let cam_dist = length(to_cam);
    let vdir = to_cam / max(cam_dist, 0.001);

    let ndl = max(dot(wn, frame_u.sun_dir.xyz), 0.0);
    // D3 world coordinates are Z-up
    let hemi_t = clamp(wn.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi = mix(frame_u.hemi_ground.rgb, frame_u.hemi_sky.rgb, hemi_t);
    var lit_rgb = hemi + frame_u.sun_color.rgb * ndl;

    // Blinn-Phong specular + cool-sky Fresnel rim on dynamic meshes (heroes, monsters, props)
    // to lift dark silhouettes cleanly off dungeon stone floors at zero fragment cost.
    if (draw_u.flags.x < 0.5) {
        let half_v = normalize(frame_u.sun_dir.xyz + vdir);
        let ndh = max(dot(wn, half_v), 0.0);
        let spec = pow(ndh, 16.0) * 0.28;
        let rim = pow(clamp(1.0 - max(dot(wn, vdir), 0.0), 0.0, 1.0), 3.0) * 0.34;
        lit_rgb = lit_rgb + frame_u.sun_color.rgb * spec + frame_u.hemi_sky.rgb * rim;
    }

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
            let wrap = max(dot(wn, ldir) * 0.75 + 0.25, 0.15);
            lit_rgb = lit_rgb + frame_u.light_color[i].rgb * (att * att * wrap);
        }
    }

    if (draw_u.flags.z > 0.5) {
        lit_rgb = lit_rgb * in.color.rgb;
    }

    var fog = 0.0;
    if (frame_u.fog_params.x > 0.0) {
        fog = clamp((cam_dist - frame_u.fog_color.w) * frame_u.fog_params.x, 0.0, 1.0);
    }

    out.lit = vec4<f32>(lit_rgb, fog);
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex_diff, smp_diff, in.uv0);
    if (draw_u.flags.z > 1.5) {
        let c = albedo.rgb * in.lit.rgb * draw_u.tint.rgb;
        if (albedo.a < 0.02) {
            discard;
        }
        return vec4<f32>(c, albedo.a * draw_u.tint.a);
    }
    if (draw_u.flags.y > 0.0 && albedo.a < draw_u.flags.y) {
        discard;
    }
    var light = in.lit.rgb;
    if (draw_u.flags.x > 0.5) {
        let lm = textureSample(tex_lm, smp_lm, in.uv1).rgb * draw_u.flags.w;
        // Soft-knee highlight roll-off preserves stone tile detail under overlapping point lights.
        let dyn_l = in.lit.rgb * 0.42;
        light = max(lm, frame_u.hemi_ground.rgb * 0.36) + dyn_l / (vec3<f32>(1.0) + dyn_l * 0.28);
    } else {
        light = light / (vec3<f32>(1.0) + light * 0.14);
    }
    var rgb = albedo.rgb * draw_u.tint.rgb * light;
    // Hit-flash white-hot blend when `tint.r > 1.8` (triggered on monster/hero damage).
    if (draw_u.tint.r > 1.8) {
        let flash = clamp((draw_u.tint.r - 1.5) * 0.48, 0.0, 0.72);
        rgb = mix(rgb, vec3<f32>(1.0, 0.96, 0.88), flash);
    }
    rgb = mix(rgb, frame_u.fog_color.rgb, in.lit.a);
    return vec4<f32>(rgb, albedo.a * draw_u.tint.a);
}
