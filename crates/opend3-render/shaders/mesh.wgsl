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
    @location(6) w_pos: vec3<f32>,    // world-space position for screen-space relief bump
};

@vertex
fn vs_mesh(in: MeshIn) -> MeshOut {
    var out: MeshOut;
    let wp = draw_u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = frame_u.view_proj * wp;
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;
    out.w_pos = wp.xyz;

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

    let wn_geo = normalize(in.w_norm);
    let vd = normalize(in.view_dir);
    let luma = dot(albedo.rgb, vec3<f32>(0.299, 0.587, 0.114));

    // Tangent-free screen-space relief normal perturbation derived from albedo luminance gradient
    // via hardware dpdx/dpdy: turns brick mortar, cobblestones & armor engravings into crisp 3D
    // lit relief with 0 extra texture fetches and 0 extra VRAM on Mali-G31.
    let dpx = dpdx(in.w_pos);
    let dpy = dpdy(in.w_pos);
    let r1 = cross(dpy, wn_geo);
    let r2 = cross(wn_geo, dpx);
    let det = dot(dpx, r1);
    let dlx = clamp(dpdx(luma), -0.35, 0.35);
    let dly = clamp(dpdy(luma), -0.35, 0.35);
    var wn = wn_geo;
    if (abs(det) > 0.00001) {
        let bump_str = select(0.75, 1.35, draw_u.flags.x > 0.5);
        let surf_grad = sign(det) * (dlx * r1 + dly * r2);
        wn = normalize(abs(det) * wn_geo - bump_str * surf_grad);
    }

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
        // Gothic contrast curve deepens shadows while keeping torchlit stone & gold trim glowing.
        let lm_c = clamp(lm_raw, vec3<f32>(0.0), vec3<f32>(1.5));
        let lm_shaped = lm_c * mix(vec3<f32>(0.38), vec3<f32>(0.86), clamp(lm_c, vec3<f32>(0.0), vec3<f32>(1.0)));
        let relief_mod = clamp(0.84 + ndl * 0.34, 0.78, 1.18);
        let dyn_l = (frame_u.sun_color.rgb * (ndl * 0.30) + in.pt_lit.rgb * 0.90);
        light = max(lm_shaped * relief_mod, frame_u.hemi_ground.rgb * 0.14) + dyn_l / (vec3<f32>(1.0) + dyn_l * 0.28);
        let floor_spec = s16 * (0.06 + micro * 0.18);
        spec_add = (frame_u.sun_color.rgb * 0.62 + in.pt_lit.rgb * 0.60) * floor_spec;
    } else {
        // Dynamic heroes, monsters, weapons & props: crisp metallic specular + torchlit Fresnel rim.
        light = light / (vec3<f32>(1.0) + light * 0.25);
        let gloss = 0.18 + micro * 0.38;
        let spec = s16 * gloss;
        let f1 = clamp(1.0 - max(dot(wn, vd), 0.0), 0.0, 1.0);
        let rim = (f1 * f1 * f1) * 0.38;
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
