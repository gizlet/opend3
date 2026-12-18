//! Offline handheld asset optimizer and runtime pack reader over `game-kit-pack`.
//!
//! Compiles read-only unencrypted CASC/SNO datasets into `<output>/.opend3/`:
//! - `pack.json` — zero-dependency manifest recording profile, counts, and sizes
//! - `textures.od3tex` — indexed mip-chained ETC2 archive (`game-kit-pack::texpack`)
//! - `world.od3pak` — indexed binary archive of areas, NavMesh tiles, props, and batched meshes

pub use game_kit_pack as core;

pub mod archive;
pub mod floor;
pub mod manifest;
pub mod mesh;
pub mod packer;
pub mod preset;

pub use archive::{
    PackedArea, PackedProp, PackedTile, WorldPack, OD3TEX_SPEC, PACK_DIR_NAME, PACK_FORMAT_VERSION,
    PACK_MANIFEST_FILE, PACK_TEXTURES_FILE, PACK_WORLD_FILE,
};
pub use manifest::{find_pack_dir, PackManifest};
pub use mesh::{PackedAppearance, PackedSkin, PackedSubMesh, PackedVertex};
pub use packer::{build_pack, PackMode, PackOptions, PackProfile, PackReport, PackRuntime};
