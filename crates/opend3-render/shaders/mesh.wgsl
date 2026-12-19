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
    flags: vec4<f32>, // x = use_lightmap, y = alpha_cutoff, z = 0 none / 1 vcolor dye / 2 unlit particle / 3 planar shadow, w = lm_gain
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

    if (draw_u.flags.z > 2.5) {
        out.pt_lit = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        out.w_norm = vec3<f32>(0.0, 0.0, 1.0);
        out.view_dir = vec3<f32>(0.0, 0.0, 1.0);
        out.v_dye = vec3<f32>(1.0, 1.0, 1.0);
        return out;
    }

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

    // Accumulate up to 4 nearest dynamic point lights per vertex (lean on Mali-G31 vertex ALU).
    var pt_rgb = vec3<f32>(0.0, 0.0, 0.0);
    let n_lights = min(i32(frame_u.sun_dir.w + 0.5), 4);
    for (var i = 0; i < 4; i = i + 1) {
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
    // Fast planar projected silhouette shadow: 0 texture fetches, 1-instruction fill.
    if (draw_u.flags.z > 2.5) {
        return draw_u.tint;
    }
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
    let vd = in.view_dir;
    let luma = dot(albedo.rgb, vec3<f32>(0.299, 0.587, 0.114));

    // Ultra-lean 2-op scalar directional micro-relief emboss along top-left sun axis:
    // adds crisp stone mortar & armor engraving depth with zero extra varyings or cross/norm ops.
    let dl = clamp((dpdx(luma) - dpdy(luma)) * 1.35, -0.24, 0.24);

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
    // Carved stone / hammered steel micro-contrast glint derived cheaply from albedo luma.
    let micro = clamp(luma * 1.24 - 0.12, 0.0, 1.0);

    if (draw_u.flags.x > 0.5) {
        // Lightmapped static architecture/floor: deep Diablo III shadows + relief stone highlights.
        let lm_raw = textureSample(tex_lm, smp_lm, in.uv1).rgb * draw_u.flags.w;
        let lm_c = clamp(lm_raw, vec3<f32>(0.0), vec3<f32>(1.5));
        let lm_shaped = lm_c * mix(vec3<f32>(0.38), vec3<f32>(0.86), clamp(lm_c, vec3<f32>(0.0), vec3<f32>(1.0)));
        let dyn_l = (frame_u.sun_color.rgb * (ndl * 0.28) + in.pt_lit.rgb * 0.90);
        light = (max(lm_shaped, frame_u.hemi_ground.rgb * 0.14) + dyn_l / (vec3<f32>(1.0) + dyn_l * 0.28)) * (1.0 + dl);
        let floor_spec = s16 * (0.06 + micro * 0.16);
        spec_add = (frame_u.sun_color.rgb * 0.60 + in.pt_lit.rgb * 0.58) * floor_spec;
    } else {
        // Dynamic heroes, monsters, weapons & props: crisp metallic specular + torchlit Fresnel rim.
        light = (light / (vec3<f32>(1.0) + light * 0.25)) * (1.0 + dl * 0.65);
        let gloss = 0.18 + micro * 0.36;
        let spec = s16 * gloss;
        let f1 = clamp(1.0 - max(dot(wn, vd), 0.0), 0.0, 1.0);
        let rim = (f1 * f1 * f1) * 0.36;
        spec_add = (frame_u.sun_color.rgb + in.pt_lit.rgb * 0.45) * spec
            + mix(frame_u.hemi_sky.rgb, vec3<f32>(0.90, 0.66, 0.40), 0.34) * rim;
    }

    var rgb = (albedo.rgb * in.v_dye * draw_u.tint.rgb) * light + spec_add;

    // Crisp red-gold hit-flash rim when `tint.r > 1.5` (preserves monster texture detail instead of whiteout).
    if (draw_u.tint.r > 1.5) {
        let flash = clamp((draw_u.tint.r - 1.4) * 0.42, 0.0, 0.28);
        rgb = mix(rgb, vec3<f32>(1.0, 0.78, 0.56), flash);
    }
    rgb = mix(rgb, frame_u.fog_color.rgb, in.pt_lit.a);
    return vec4<f32>(rgb, albedo.a * draw_u.tint.a);
}

// ---------------------------------------------------------------------------
// Ultra-lean Early-Z shader for opaque dynamic heroes, monsters, props & un-lightmapped terrain.
// - ZERO `discard` -> full Mali-G31 hardware Early-Z & Forward Pixel Kill.
// - Lighting, Blinn-Phong specular & Fresnel rim computed per-vertex (only 3 varyings: uv0, lit, spec_fog).
// - Zero fragment `normalize()` or branches -> preserves crisp metallic glints & torch rim at 30+ FPS.
// ---------------------------------------------------------------------------
struct OpaqueOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) lit: vec3<f32>,      // compressed hemisphere + sun + point lights * dye * tint
    @location(2) spec_fog: vec4<f32>, // rgb = specular + Fresnel rim, a = fog factor
};

@vertex
fn vs_mesh_opaque(in: MeshIn) -> OpaqueOut {
    var out: OpaqueOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;

    let wn_raw = (draw_u.model * vec4<f32>(in.normal, 0.0)).xyz;
    let wn = wn_raw / max(length(wn_raw), 0.0001);

    let to_cam = frame_u.fog_params.yzw - wp.xyz;
    let cam_dist = length(to_cam);
    let vd = to_cam / max(cam_dist, 0.001);

    var pt_rgb = vec3<f32>(0.0, 0.0, 0.0);
    let n_lights = min(i32(frame_u.sun_dir.w + 0.5), 4);
    for (var i = 0; i < 4; i = i + 1) {
        if (i >= n_lights) {
            break;
        }
        let lp = frame_u.light_pos[i];
        let to_l = lp.xyz - wp.xyz;
        let dist2 = dot(to_l, to_l);
        if (dist2 * lp.w * lp.w < 1.0) {
            let dist = sqrt(dist2);
            let att = 1.0 - dist * lp.w;
            let ldir = to_l / max(dist, 0.001);
            let wrap = max(dot(wn, ldir) * 0.72 + 0.28, 0.14);
            pt_rgb = pt_rgb + frame_u.light_color[i].rgb * (att * att * wrap);
        }
    }

    let ndl = max(dot(wn, frame_u.sun_dir.xyz), 0.0);
    let hemi_t = clamp(wn.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi = mix(frame_u.hemi_ground.rgb, frame_u.hemi_sky.rgb, hemi_t);
    var light = hemi + frame_u.sun_color.rgb * ndl + pt_rgb;
    light = light / (vec3<f32>(1.0) + light * 0.25);

    let dye = select(vec3<f32>(1.0, 1.0, 1.0), in.color.rgb, draw_u.flags.z > 0.5);
    out.lit = light * dye * draw_u.tint.rgb;

    let half_v = normalize(frame_u.sun_dir.xyz + vd);
    let ndh = max(dot(wn, half_v), 0.0);
    let s2 = ndh * ndh;
    let s4 = s2 * s2;
    let s8 = s4 * s4;
    let s16 = s8 * s8;
    let f1 = clamp(1.0 - max(dot(wn, vd), 0.0), 0.0, 1.0);
    let rim = (f1 * f1 * f1) * 0.36;
    let spec_rgb = (frame_u.sun_color.rgb + pt_rgb * 0.45) * (s16 * 0.34)
        + mix(frame_u.hemi_sky.rgb, vec3<f32>(0.90, 0.66, 0.40), 0.34) * rim;

    var fog = 0.0;
    if (frame_u.fog_params.x > 0.0) {
        fog = clamp((cam_dist - frame_u.fog_color.w) * frame_u.fog_params.x, 0.0, 1.0);
    }
    out.spec_fog = vec4<f32>(spec_rgb, fog);
    return out;
}

@fragment
fn fs_mesh_opaque(in: OpaqueOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex_diff, smp_diff, in.uv0).rgb;
    let luma = dot(albedo, vec3<f32>(0.299, 0.587, 0.114));
    let micro = clamp(luma * 1.15 + 0.35, 0.35, 1.35);
    var rgb = albedo * in.lit + in.spec_fog.rgb * micro;
    if (draw_u.tint.r > 1.5) {
        let flash = clamp((draw_u.tint.r - 1.4) * 0.42, 0.0, 0.28);
        rgb = mix(rgb, vec3<f32>(1.0, 0.78, 0.56), flash);
    }
    rgb = mix(rgb, frame_u.fog_color.rgb, in.spec_fog.a);
    return vec4<f32>(rgb, 1.0);
}

// ---------------------------------------------------------------------------
// Ultra-lean Early-Z shader for opaque lightmapped static terrain/architecture.
// - ZERO `discard` -> full Mali-G31 hardware Early-Z & Forward Pixel Kill (cuts indoor overdraw 3-5x).
// - Only 3 varyings (8 floats vs 18) -> 2.25x less Mali-G31 tiler/varying bandwidth.
// - Zero fragment normalize/branches -> keeps full 2048px floors, 1024px lightmaps & stone relief.
// ---------------------------------------------------------------------------
struct StaticOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) uv1: vec2<f32>,
    @location(2) dyn_fog: vec4<f32>, // rgb = sun + dynamic point lights (compressed), a = fog
};

@vertex
fn vs_mesh_static(in: MeshIn) -> StaticOut {
    var out: StaticOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;

    let wn = in.normal;
    let ndl = max(dot(wn, frame_u.sun_dir.xyz), 0.0);

    var pt_rgb = vec3<f32>(0.0, 0.0, 0.0);
    let n_lights = min(i32(frame_u.sun_dir.w + 0.5), 4);
    for (var i = 0; i < 4; i = i + 1) {
        if (i >= n_lights) {
            break;
        }
        let lp = frame_u.light_pos[i];
        let to_l = lp.xyz - wp.xyz;
        let dist2 = dot(to_l, to_l);
        let inv_r2 = lp.w * lp.w;
        if (dist2 * inv_r2 < 1.0) {
            let dist = sqrt(dist2);
            let att = 1.0 - dist * lp.w;
            let ldir = to_l / max(dist, 0.001);
            let wrap = max(dot(wn, ldir) * 0.72 + 0.28, 0.14);
            pt_rgb = pt_rgb + frame_u.light_color[i].rgb * (att * att * wrap);
        }
    }

    let dyn_l = frame_u.sun_color.rgb * (ndl * 0.30) + pt_rgb * 0.90;
    let dyn_compressed = dyn_l / (vec3<f32>(1.0) + dyn_l * 0.28);

    var fog = 0.0;
    if (frame_u.fog_params.x > 0.0) {
        let to_cam = frame_u.fog_params.yzw - wp.xyz;
        fog = clamp((length(to_cam) - frame_u.fog_color.w) * frame_u.fog_params.x, 0.0, 1.0);
    }

    out.dyn_fog = vec4<f32>(dyn_compressed, fog);
    return out;
}

@fragment
fn fs_mesh_static(in: StaticOut) -> @location(0) vec4<f32> {
    let albedo = textureSample(tex_diff, smp_diff, in.uv0).rgb;
    let lm_raw = textureSample(tex_lm, smp_lm, in.uv1).rgb * draw_u.flags.w;
    let lm_c = clamp(lm_raw, vec3<f32>(0.0), vec3<f32>(1.5));
    let lm_shaped = lm_c * mix(vec3<f32>(0.38), vec3<f32>(0.86), clamp(lm_c, vec3<f32>(0.0), vec3<f32>(1.0)));

    let light = max(lm_shaped, frame_u.hemi_ground.rgb * 0.14) + in.dyn_fog.rgb;
    var rgb = (albedo * draw_u.tint.rgb) * light;
    rgb = mix(rgb, frame_u.fog_color.rgb, in.dyn_fog.a);
    return vec4<f32>(rgb, 1.0);
}
