//! Offline 5-layer terrain splat baker.
//!
//! 5-layer floor materials (`scene_opaque_5_layer_floor*`) reference a `256×256` RGBA
//! `worldMask` (stage 19, `uv_scale = (1, 1)`) plus up to five tiled diffuse layers:
//! base stage 1, then R→11, G→13, B→15, A→17 (each with its own `uv_scale` in the
//! material texture entry). Because Mali-G31 / `game-kit-gfx` stays within 2–4 texture
//! samplers per pass, we bake each unique 5-layer floor material once into a single
//! `bake_size × bake_size` opaque RGB8 texture in `uv0 ∈ [0, 1]²` space.

use std::collections::HashMap;

use game_kit_pack::dds::DecodedTexture;
use opend3_formats::appearance::{tex_stage, MatTexSlot, SubMaterial};
use opend3_formats::casc::CascArchive;
use opend3_formats::texture::decode_texture_sno;

const SPLAT_SOURCE_MAX_DIM: u32 = 1024;

/// Resolved recipe for a single 5-layer splatted floor material.
#[derive(Clone, Copy, Debug)]
pub struct FiveLayerRecipe {
    pub mask: MatTexSlot,
    pub base: MatTexSlot,
    /// `[R(11), G(13), B(15), A(17)]`
    pub layers: [Option<MatTexSlot>; 4],
}

impl FiveLayerRecipe {
    /// Detect whether `sm` with shader name `shader_name` is a 5-layer `worldMask` floor.
    pub fn from_material(sm: &SubMaterial, shader_name: Option<&str>) -> Option<Self> {
        let sname = shader_name?.to_ascii_lowercase();
        if !sname.contains("5_layer") || sname.contains("puddle") {
            return None;
        }
        let mask = sm.slot(tex_stage::WORLD_MASK)?;
        let base = sm.slot(tex_stage::DIFFUSE)?;
        let layers = [
            sm.slot(tex_stage::SPLAT_R),
            sm.slot(tex_stage::SPLAT_G),
            sm.slot(tex_stage::SPLAT_B),
            sm.slot(tex_stage::SPLAT_A),
        ];
        if layers.iter().all(Option::is_none) {
            return None;
        }
        Some(Self { mask, base, layers })
    }

    /// Deterministic deduplication key in `textures.od3tex`.
    pub fn cache_key(&self, bake_size: u32) -> String {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |bytes: &[u8]| {
            for &b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        mix(&bake_size.to_le_bytes());
        mix(&self.mask.sno_id.to_le_bytes());
        mix(&self.base.sno_id.to_le_bytes());
        mix(&self.base.uv_scale[0].to_bits().to_le_bytes());
        mix(&self.base.uv_scale[1].to_bits().to_le_bytes());
        for l in self.layers {
            if let Some(s) = l {
                mix(&[1]);
                mix(&s.sno_id.to_le_bytes());
                mix(&s.uv_scale[0].to_bits().to_le_bytes());
                mix(&s.uv_scale[1].to_bits().to_le_bytes());
            } else {
                mix(&[0]);
            }
        }
        format!("floor/{h:016x}")
    }
}

/// Bake a 5-layer splat material using an optional decoded-texture cache for source layers.
pub fn bake_five_layer_floor(
    arc: &CascArchive,
    recipe: &FiveLayerRecipe,
    bake_size: u32,
    src_cache: &mut HashMap<i32, Option<DecodedTexture>>,
) -> Option<DecodedTexture> {
    let mut load = |sno_id: i32| -> Option<DecodedTexture> {
        if let Some(cached) = src_cache.get(&sno_id) {
            return cached.clone();
        }
        let dec = arc
            .read_sno(sno_id)
            .ok()
            .and_then(|b| decode_texture_sno(&b, SPLAT_SOURCE_MAX_DIM).ok());
        src_cache.insert(sno_id, dec.clone());
        dec
    };

    let mask = load(recipe.mask.sno_id)?;
    let base = load(recipe.base.sno_id)?;
    let layers: [Option<(DecodedTexture, [f32; 2])>; 4] = [
        recipe.layers[0].and_then(|s| Some((load(s.sno_id)?, s.uv_scale))),
        recipe.layers[1].and_then(|s| Some((load(s.sno_id)?, s.uv_scale))),
        recipe.layers[2].and_then(|s| Some((load(s.sno_id)?, s.uv_scale))),
        recipe.layers[3].and_then(|s| Some((load(s.sno_id)?, s.uv_scale))),
    ];
    let layer_refs: [Option<(&DecodedTexture, [f32; 2])>; 4] = [
        layers[0].as_ref().map(|(t, s)| (t, *s)),
        layers[1].as_ref().map(|(t, s)| (t, *s)),
        layers[2].as_ref().map(|(t, s)| (t, *s)),
        layers[3].as_ref().map(|(t, s)| (t, *s)),
    ];
    Some(composite_five_layer(
        &mask,
        (&base, recipe.base.uv_scale),
        &layer_refs,
        bake_size.max(16),
    ))
}

/// Pure-CPU forward sequential over-lerp in `uv0 ∈ [0, 1]²`:
/// `c = base -> lerp(R) -> lerp(G) -> lerp(B) -> lerp(A)`.
pub fn composite_five_layer(
    mask: &DecodedTexture,
    base: (&DecodedTexture, [f32; 2]),
    layers: &[Option<(&DecodedTexture, [f32; 2])>; 4],
    bake_size: u32,
) -> DecodedTexture {
    let sz = bake_size as usize;
    let inv = 1.0 / bake_size as f32;
    let mut rgba = vec![0u8; sz * sz * 4];
    for y in 0..sz {
        let v = (y as f32 + 0.5) * inv;
        let row = y * sz * 4;
        for x in 0..sz {
            let u = (x as f32 + 0.5) * inv;
            let m = sample_bilinear_clamp(mask, u, v);
            let mut rgb = sample_bilinear_repeat_rgb(base.0, u * base.1[0], v * base.1[1]);
            for ch in 0..4 {
                let w = m[ch];
                if w <= 0.002 {
                    continue;
                }
                if let Some((tex, scale)) = layers[ch] {
                    let lr = sample_bilinear_repeat_rgb(tex, u * scale[0], v * scale[1]);
                    let inv_w = 1.0 - w;
                    rgb[0] = rgb[0] * inv_w + lr[0] * w;
                    rgb[1] = rgb[1] * inv_w + lr[1] * w;
                    rgb[2] = rgb[2] * inv_w + lr[2] * w;
                }
            }
            let di = row + x * 4;
            rgba[di] = (rgb[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            rgba[di + 1] = (rgb[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            rgba[di + 2] = (rgb[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            rgba[di + 3] = 255;
        }
    }
    DecodedTexture {
        width: bake_size,
        height: bake_size,
        has_alpha: false,
        rgba,
    }
}

#[inline]
fn sample_bilinear_clamp(tex: &DecodedTexture, u: f32, v: f32) -> [f32; 4] {
    let w = tex.width as i32;
    let h = tex.height as i32;
    let fx = u.clamp(0.0, 1.0) * (w as f32) - 0.5;
    let fy = v.clamp(0.0, 1.0) * (h as f32) - 0.5;
    let x0 = (fx.floor() as i32).clamp(0, w - 1) as usize;
    let y0 = (fy.floor() as i32).clamp(0, h - 1) as usize;
    let x1 = (x0 + 1).min(w as usize - 1);
    let y1 = (y0 + 1).min(h as usize - 1);
    let tx = (fx - fx.floor()).clamp(0.0, 1.0);
    let ty = (fy - fy.floor()).clamp(0.0, 1.0);
    let wu = w as usize;
    let i00 = (y0 * wu + x0) * 4;
    let i10 = (y0 * wu + x1) * 4;
    let i01 = (y1 * wu + x0) * 4;
    let i11 = (y1 * wu + x1) * 4;
    let w00 = (1.0 - tx) * (1.0 - ty) / 255.0;
    let w10 = tx * (1.0 - ty) / 255.0;
    let w01 = (1.0 - tx) * ty / 255.0;
    let w11 = tx * ty / 255.0;
    let p = &tex.rgba;
    [
        p[i00] as f32 * w00 + p[i10] as f32 * w10 + p[i01] as f32 * w01 + p[i11] as f32 * w11,
        p[i00 + 1] as f32 * w00
            + p[i10 + 1] as f32 * w10
            + p[i01 + 1] as f32 * w01
            + p[i11 + 1] as f32 * w11,
        p[i00 + 2] as f32 * w00
            + p[i10 + 2] as f32 * w10
            + p[i01 + 2] as f32 * w01
            + p[i11 + 2] as f32 * w11,
        p[i00 + 3] as f32 * w00
            + p[i10 + 3] as f32 * w10
            + p[i01 + 3] as f32 * w01
            + p[i11 + 3] as f32 * w11,
    ]
}

#[inline]
fn sample_bilinear_repeat_rgb(tex: &DecodedTexture, u: f32, v: f32) -> [f32; 3] {
    let w = tex.width as i32;
    let h = tex.height as i32;
    let fx = u.rem_euclid(1.0) * (w as f32) - 0.5;
    let fy = v.rem_euclid(1.0) * (h as f32) - 0.5;
    let ix0 = fx.floor() as i32;
    let iy0 = fy.floor() as i32;
    let x0 = ix0.rem_euclid(w) as usize;
    let y0 = iy0.rem_euclid(h) as usize;
    let x1 = (ix0 + 1).rem_euclid(w) as usize;
    let y1 = (iy0 + 1).rem_euclid(h) as usize;
    let tx = fx - fx.floor();
    let ty = fy - fy.floor();
    let wu = w as usize;
    let i00 = (y0 * wu + x0) * 4;
    let i10 = (y0 * wu + x1) * 4;
    let i01 = (y1 * wu + x0) * 4;
    let i11 = (y1 * wu + x1) * 4;
    let w00 = (1.0 - tx) * (1.0 - ty) / 255.0;
    let w10 = tx * (1.0 - ty) / 255.0;
    let w01 = (1.0 - tx) * ty / 255.0;
    let w11 = tx * ty / 255.0;
    let p = &tex.rgba;
    [
        p[i00] as f32 * w00 + p[i10] as f32 * w10 + p[i01] as f32 * w01 + p[i11] as f32 * w11,
        p[i00 + 1] as f32 * w00
            + p[i10 + 1] as f32 * w10
            + p[i01 + 1] as f32 * w01
            + p[i11 + 1] as f32 * w11,
        p[i00 + 2] as f32 * w00
            + p[i10 + 2] as f32 * w10
            + p[i01 + 2] as f32 * w01
            + p[i11 + 2] as f32 * w11,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8, a: u8) -> DecodedTexture {
        DecodedTexture {
            width: 2,
            height: 2,
            has_alpha: a < 255,
            rgba: [r, g, b, a].repeat(4),
        }
    }

    #[test]
    fn composites_base_and_rgba_layers_in_order() {
        let base = solid(200, 150, 50, 255);
        let r_layer = solid(100, 100, 100, 255);
        let a_layer = solid(20, 200, 40, 255);

        // Pure R -> 100% r_layer
        let mask_r = solid(255, 0, 0, 0);
        let out_r = composite_five_layer(
            &mask_r,
            (&base, [10.0, 10.0]),
            &[Some((&r_layer, [10.0, 10.0])), None, None, None],
            4,
        );
        assert_eq!(&out_r.rgba[0..4], &[100, 100, 100, 255]);
        assert!(!out_r.has_alpha);

        // Zero mask -> base
        let mask_0 = solid(0, 0, 0, 0);
        let out_0 = composite_five_layer(
            &mask_0,
            (&base, [10.0, 10.0]),
            &[Some((&r_layer, [10.0, 10.0])), None, None, None],
            4,
        );
        assert_eq!(&out_0.rgba[0..4], &[200, 150, 50, 255]);

        // R=255 and A=255 -> A sits on top of R
        let mask_ra = solid(255, 0, 0, 255);
        let out_ra = composite_five_layer(
            &mask_ra,
            (&base, [10.0, 10.0]),
            &[
                Some((&r_layer, [10.0, 10.0])),
                None,
                None,
                Some((&a_layer, [10.0, 10.0])),
            ],
            4,
        );
        assert_eq!(&out_ra.rgba[0..4], &[20, 200, 40, 255]);
    }
}
