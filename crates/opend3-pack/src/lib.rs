//! Offline handheld asset-packing glue over `game-kit-pack` (full implementation in M1).

pub use game_kit_pack as core;

pub const PACK_FORMAT_VERSION: u32 = 1;
pub const PACK_MANIFEST_REL: &str = ".opend3/pack.json";

#[derive(Clone, Debug)]
pub struct PackOptions {
    pub max_tex_dim: u32,
    pub lod_ratio: f32,
    pub strip_videos: bool,
    pub locale: Option<String>,
}

impl Default for PackOptions {
    fn default() -> Self {
        Self {
            max_tex_dim: 256,
            lod_ratio: 0.45,
            strip_videos: true,
            locale: None,
        }
    }
}
