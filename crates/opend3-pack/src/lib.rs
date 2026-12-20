//! Offline handheld asset optimizer and runtime pack reader over `game-kit-pack`.
//!
//! Compiles read-only unencrypted CASC/SNO datasets into `<output>/.opend3/`:
//! - `pack.json` — zero-dependency manifest recording profile, counts, and sizes
//! - `textures.od3tex` — indexed mip-chained ETC2 archive (`game-kit-pack::texpack`)
//! - `world.od3pak` — indexed binary archive of areas, NavMesh tiles, props, monsters,
//!   batched meshes with skeletons, and pre-baked animation clips

pub use game_kit_pack as core;

pub mod anim;
pub mod archive;
pub mod audio;
pub mod catalog;
pub mod floor;
pub mod gzla;
pub mod manifest;
pub mod mesh;
pub mod model;
pub mod packer;
pub mod preset;
pub mod story_io;
pub mod trigger;
pub mod ui_atlas;
pub mod video;
pub mod world_build;

pub use anim::{
    PackedAnimClip, PackedBone, PackedBoneTrack, ANIM_ATTACK1, ANIM_ATTACK2, ANIM_DASH, ANIM_DEATH,
    ANIM_HIT, ANIM_IDLE, ANIM_RUN, ANIM_SLOT_COUNT, ANIM_WHIRLWIND,
};
pub use archive::{
    PackedArea, PackedMonsterArchetype, PackedProp, PackedTile, WorldPack, WorldPackInput,
    OD3TEX_SPEC, PACK_AUDIO_FILE, PACK_CATALOG_FILE, PACK_DIR_NAME, PACK_FORMAT_VERSION,
    PACK_MANIFEST_FILE, PACK_TEXTURES_FILE, PACK_WORLD_FILE,
};
pub use audio::{AudioAsset, AudioPack, AUDIO_CODEC_FSB5, AUDIO_CODEC_OGG, AUDIO_CODEC_WAV};
pub use catalog::{
    npc_role, portal_kind, CatalogPack, PackedAffix, PackedAreaContent, PackedAreaLight,
    PackedAreaWeather, PackedBossDef, PackedDrlgPoolTile, PackedGem, PackedGemRecipe, PackedGizmo,
    PackedHeroAnims, PackedHeroDef, PackedInteractProp, PackedItemTemplate, PackedLore,
    PackedMonsterAffix, PackedMonsterMeta, PackedMonsterSkills, PackedPortal, PackedPowerInfo,
    PackedRecipe, PackedShake, PackedSkill, PackedSkillEntry, PackedSkillKit, PackedTownNpc,
    PackedUiSprite, PackedVfxPreset, PackedWorldNode, TAG_AFFIXES, TAG_AREA_CONTENT, TAG_BOSSES,
    TAG_DRLG_POOLS, TAG_EXP, TAG_GEMS, TAG_GEM_RECIPES, TAG_GIZMOS, TAG_HANDICAP, TAG_HEROES,
    TAG_HERO_ANIMS, TAG_ITEMS, TAG_LIGHTS, TAG_LORE, TAG_MONSTER_AFFIXES, TAG_MONSTER_LEVELS,
    TAG_MONSTER_META, TAG_MONSTER_SKILLS, TAG_PARTICLES, TAG_PORTALS, TAG_POWERS,
    TAG_PROPS_INTERACT, TAG_RECIPES, TAG_SHAKES, TAG_SKILLKITS, TAG_SKILL_CATALOG, TAG_STORY,
    TAG_TOWN_NPCS, TAG_UI_SPRITES, TAG_WEATHER, TAG_WORLD_NODES,
};
pub use manifest::{act_pack_dirs, find_pack_dir, PackManifest};
pub use mesh::{PackedAppearance, PackedSkin, PackedSubMesh, PackedVertex};
pub use packer::{build_pack, PackMode, PackOptions, PackProfile, PackReport, PackRuntime};
pub use ui_atlas::{FX_ATLAS_KEY, UI_ATLAS_KEY, UI_MENU_ATLAS_KEY};
pub use video::{
    build_video_pack_from_casc, write_video_pack, VideoClipInput, VideoClipMeta, VideoPack,
    PACK_VIDEO_FILE,
};
