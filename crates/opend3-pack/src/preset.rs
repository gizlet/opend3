//! Shared playable-area presets and `MarkerSet` actor filtering reused by both
//! `opend3 pack` (offline) and raw-CASC `opend3 world` (live).

use std::collections::{HashMap, HashSet};

use opend3_formats::actor::Actor;
use opend3_formats::animset::{anim_tag, resolve_anim_tag, stance, AnimSet};
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::MarkerSet;
use opend3_formats::scene::{parse_grid_coords, Scene};
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;

use crate::anim::{
    ANIM_ATTACK1, ANIM_ATTACK2, ANIM_DASH, ANIM_DEATH, ANIM_HIT, ANIM_IDLE, ANIM_RUN,
    ANIM_SLOT_COUNT, ANIM_WHIRLWIND,
};

pub const LEVEL_AREA_NAMES_SNO: i32 = 52014;
pub const BARBARIAN_ACTOR_SNO: i32 = 3301;
pub const BARBARIAN_APPEARANCE_FALLBACK_SNO: i32 = 12742;
pub const HERO_WEAPON_APP_SNO: i32 = 12704; // Axe_norm_base_04
pub const SKELETON_WEAPON_APP_SNO: i32 = 15464; // Sword_norm_base_01
pub const TILE_WORLD_SIZE: f32 = 240.0;

pub const ALL_SUBSET_AREAS: &[&str] = &[
    "town_attack",
    "tristram",
    "cain",
    "inn",
    "old_ruins",
    "cathedral",
    "weeping_hollow",
    "festering_woods",
    "highlands",
];

/// Clean-room monster spawn archetype definitions referencing official actor names.
#[derive(Clone, Copy, Debug)]
pub struct MonsterDef {
    pub id: &'static str,
    pub actor_name: &'static str,
    pub fallback_name: &'static str,
    pub weapon_app_sno: i32,
    pub max_hp: f32,
    pub damage: f32,
    pub move_speed: f32,
    pub radius: f32,
    pub aggro_range: f32,
    pub attack_range: f32,
    pub xp: u32,
    /// `0=Melee, 1=Ranged, 2=Summoner, 3=Charger, 4=Exploder, 5=Resurrector, 6=Burrower, 7=Shielded, 8=Goblin`
    pub behavior: u8,
    pub is_skeleton: bool,
    /// Area bitmask: bit 0 = old_ruins/outdoor, bit 1 = cathedral/cath_*, bit 2 = crypt.
    pub area_mask: u8,
}

pub const MONSTER_DEFS: &[MonsterDef] = &[
    MonsterDef {
        id: "zombie_a",
        actor_name: "ZombieSkinny_A",
        fallback_name: "Risen",
        weapon_app_sno: -1,
        max_hp: 95.0,
        damage: 11.0,
        move_speed: 11.5,
        radius: 2.2,
        aggro_range: 46.0,
        attack_range: 7.2,
        xp: 30,
        behavior: 0,
        is_skeleton: false,
        area_mask: 0b111,
    },
    MonsterDef {
        id: "zombie_b",
        actor_name: "ZombieSkinny_B",
        fallback_name: "Ravenous Dead",
        weapon_app_sno: -1,
        max_hp: 120.0,
        damage: 14.0,
        move_speed: 12.5,
        radius: 2.3,
        aggro_range: 48.0,
        attack_range: 7.4,
        xp: 38,
        behavior: 0,
        is_skeleton: false,
        area_mask: 0b101,
    },
    MonsterDef {
        id: "skeleton_a",
        actor_name: "Skeleton_A",
        fallback_name: "Skeleton",
        weapon_app_sno: SKELETON_WEAPON_APP_SNO,
        max_hp: 80.0,
        damage: 15.0,
        move_speed: 16.0,
        radius: 2.0,
        aggro_range: 52.0,
        attack_range: 7.8,
        xp: 40,
        behavior: 0,
        is_skeleton: true,
        area_mask: 0b111,
    },
    MonsterDef {
        id: "skeleton_b",
        actor_name: "Skeleton_B",
        fallback_name: "Returned",
        weapon_app_sno: SKELETON_WEAPON_APP_SNO,
        max_hp: 110.0,
        damage: 18.0,
        move_speed: 17.0,
        radius: 2.1,
        aggro_range: 54.0,
        attack_range: 8.0,
        xp: 48,
        behavior: 0,
        is_skeleton: true,
        area_mask: 0b110,
    },
    MonsterDef {
        id: "skeleton_archer",
        actor_name: "SkeletonArcher_A",
        fallback_name: "骷髅弓手",
        weapon_app_sno: -1,
        max_hp: 72.0,
        damage: 14.0,
        move_speed: 14.0,
        radius: 1.9,
        aggro_range: 58.0,
        attack_range: 32.0,
        xp: 42,
        behavior: 1, // Ranged
        is_skeleton: true,
        area_mask: 0b110,
    },
    MonsterDef {
        id: "skeleton_summoner",
        actor_name: "SkeletonSummoner_A",
        fallback_name: "亡灵召唤师",
        weapon_app_sno: -1,
        max_hp: 105.0,
        damage: 15.0,
        move_speed: 12.0,
        radius: 2.1,
        aggro_range: 58.0,
        attack_range: 28.0,
        xp: 56,
        behavior: 2, // Summoner
        is_skeleton: true,
        area_mask: 0b110,
    },
    MonsterDef {
        id: "scavenger",
        actor_name: "Scavenger_A",
        fallback_name: "食腐蝠兽",
        weapon_app_sno: -1,
        max_hp: 88.0,
        damage: 16.0,
        move_speed: 19.0,
        radius: 2.0,
        aggro_range: 54.0,
        attack_range: 7.4,
        xp: 44,
        behavior: 3, // Charger
        is_skeleton: false,
        area_mask: 0b001,
    },
    MonsterDef {
        id: "quill_demon",
        actor_name: "QuillDemon_A",
        fallback_name: "豪猪恶魔",
        weapon_app_sno: -1,
        max_hp: 74.0,
        damage: 13.0,
        move_speed: 15.0,
        radius: 1.9,
        aggro_range: 56.0,
        attack_range: 30.0,
        xp: 40,
        behavior: 1, // Ranged
        is_skeleton: false,
        area_mask: 0b001,
    },
    MonsterDef {
        id: "corpulent",
        actor_name: "Corpulent_A",
        fallback_name: "怪诞魔",
        weapon_app_sno: -1,
        max_hp: 165.0,
        damage: 20.0,
        move_speed: 10.5,
        radius: 2.7,
        aggro_range: 48.0,
        attack_range: 8.2,
        xp: 64,
        behavior: 4, // Exploder
        is_skeleton: false,
        area_mask: 0b010,
    },
    MonsterDef {
        id: "triune_cultist",
        actor_name: "TriuneCultist_A",
        fallback_name: "黑暗教徒",
        weapon_app_sno: -1,
        max_hp: 92.0,
        damage: 16.0,
        move_speed: 14.5,
        radius: 2.0,
        aggro_range: 58.0,
        attack_range: 30.0,
        xp: 48,
        behavior: 1, // Ranged
        is_skeleton: false,
        area_mask: 0b010,
    },
    MonsterDef {
        id: "fallen_shaman",
        actor_name: "FallenShaman_A",
        fallback_name: "沉沦魔萨满",
        weapon_app_sno: -1,
        max_hp: 96.0,
        damage: 14.0,
        move_speed: 13.5,
        radius: 2.0,
        aggro_range: 56.0,
        attack_range: 28.0,
        xp: 52,
        behavior: 5, // Resurrector
        is_skeleton: false,
        area_mask: 0b101,
    },
    MonsterDef {
        id: "fallen_lunatic",
        actor_name: "FallenLunatic_A",
        fallback_name: "沉沦魔狂徒",
        weapon_app_sno: -1,
        max_hp: 62.0,
        damage: 24.0,
        move_speed: 20.0,
        radius: 1.8,
        aggro_range: 54.0,
        attack_range: 6.5,
        xp: 50,
        behavior: 4, // Exploder
        is_skeleton: false,
        area_mask: 0b101,
    },
    MonsterDef {
        id: "ghost",
        actor_name: "Ghost_A",
        fallback_name: "怨灵",
        weapon_app_sno: -1,
        max_hp: 86.0,
        damage: 17.0,
        move_speed: 16.5,
        radius: 2.0,
        aggro_range: 58.0,
        attack_range: 8.0,
        xp: 54,
        behavior: 6, // Burrower / Phase
        is_skeleton: true,
        area_mask: 0b100,
    },
    MonsterDef {
        id: "goatman_melee",
        actor_name: "Goatman_Melee_A",
        fallback_name: "月亮族勇士",
        weapon_app_sno: -1,
        max_hp: 140.0,
        damage: 19.0,
        move_speed: 16.5,
        radius: 2.3,
        aggro_range: 52.0,
        attack_range: 8.0,
        xp: 56,
        behavior: 3, // Charger
        is_skeleton: false,
        area_mask: 0b001,
    },
    MonsterDef {
        id: "goatman_shaman",
        actor_name: "Goatman_Shaman_A",
        fallback_name: "月亮族萨满",
        weapon_app_sno: -1,
        max_hp: 112.0,
        damage: 16.0,
        move_speed: 13.5,
        radius: 2.2,
        aggro_range: 56.0,
        attack_range: 26.0,
        xp: 58,
        behavior: 7, // Shielded
        is_skeleton: false,
        area_mask: 0b011,
    },
    MonsterDef {
        id: "unburied",
        actor_name: "Unburied_A",
        fallback_name: "无墓者",
        weapon_app_sno: -1,
        max_hp: 195.0,
        damage: 22.0,
        move_speed: 11.0,
        radius: 2.9,
        aggro_range: 50.0,
        attack_range: 9.0,
        xp: 72,
        behavior: 7, // Shielded
        is_skeleton: false,
        area_mask: 0b110,
    },
    MonsterDef {
        id: "treasure_goblin",
        actor_name: "treasureGoblin_C",
        fallback_name: "盗宝地精",
        weapon_app_sno: -1,
        max_hp: 240.0,
        damage: 0.0,
        move_speed: 23.5,
        radius: 2.0,
        aggro_range: 36.0,
        attack_range: 4.0,
        xp: 180,
        behavior: 8, // Goblin (fleeing loot pinata, spawned via dedicated helper)
        is_skeleton: false,
        area_mask: 0b000,
    },
];

#[derive(Clone, Copy, Debug)]
pub struct WorldTileSpec {
    pub scene_sno: i32,
    pub origin_x: f32,
    pub origin_y: f32,
}

#[derive(Clone, Debug)]
pub struct AreaPreset {
    pub id: &'static str,
    pub display_key: &'static str,
    pub fallback_title: &'static str,
    pub tiles: Vec<WorldTileSpec>,
    pub spawn_hint: Option<[f32; 2]>,
    pub default_yaw: f32,
    pub default_pitch: f32,
    pub default_dist: f32,
    pub clear_rgba: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct PropPlacement {
    pub app_sno: i32,
    pub quat_xyzw: [f32; 4],
    pub pos: [f32; 3],
    pub scale: f32,
    pub has_shadow: bool,
    pub idle_anim_sno: i32,
}

pub fn load_area_preset(arc: &CascArchive, area: &str) -> Result<AreaPreset, String> {
    match area {
        "tristram" | "newtristram" => {
            let mut tiles = Vec::new();
            for e in arc.all_in_group(SnoGroup::Scene as i32) {
                let lower = e.name.to_ascii_lowercase();
                if !lower.starts_with("trout_tristram_e") || lower.contains("mb313") {
                    continue;
                }
                if let Some((east, south)) = parse_grid_coords(&e.name) {
                    // South -> +X, East -> +Y (verified against adjacent NavGridSquare edges).
                    // Shift origin so E10_S15 starts at (0, 0) for friendly world coordinates.
                    if (8..=10).contains(&east) && (14..=16).contains(&south) {
                        tiles.push(WorldTileSpec {
                            scene_sno: e.sno_id,
                            origin_x: (south - 15) as f32 * TILE_WORLD_SIZE,
                            origin_y: (east - 10) as f32 * TILE_WORLD_SIZE,
                        });
                    }
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_Tristram_E*_S* scenes found".into());
            }
            Ok(AreaPreset {
                id: "tristram",
                display_key: "A1_trOUT_NewTristram",
                fallback_title: "New Tristram",
                tiles,
                // Right beside the OpenWorld Waypoint in E10_S15 (161.7, 75.0)
                spawn_hint: Some([158.0, 78.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 44.0,
                clear_rgba: [0.06, 0.08, 0.11, 1.0],
            })
        }
        "cain" | "cainshouse" => {
            let sid = arc
                .find_sno(SnoGroup::Scene as i32, "trOut_Tristram_CainsHouse")
                .ok_or_else(|| "missing trOut_Tristram_CainsHouse".to_string())?;
            Ok(AreaPreset {
                id: "cain",
                display_key: "A1_trOut_Tristram_CainsHouse",
                fallback_title: "Cain's House",
                tiles: vec![WorldTileSpec {
                    scene_sno: sid,
                    origin_x: 0.0,
                    origin_y: 0.0,
                }],
                spawn_hint: None,
                default_yaw: 45.0,
                default_pitch: 48.0,
                default_dist: 38.0,
                clear_rgba: [0.04, 0.04, 0.05, 1.0],
            })
        }
        "cathedral" | "cath" => {
            let sid = arc
                .find_sno(SnoGroup::Scene as i32, "trDun_Cath_Cain_Intro_01")
                .ok_or_else(|| "missing trDun_Cath_Cain_Intro_01".to_string())?;
            Ok(AreaPreset {
                id: "cathedral",
                display_key: "A1_trDun_Cain_Intro",
                fallback_title: "Cathedral",
                tiles: vec![WorldTileSpec {
                    scene_sno: sid,
                    origin_x: 0.0,
                    origin_y: 0.0,
                }],
                spawn_hint: None,
                default_yaw: 45.0,
                default_pitch: 48.0,
                default_dist: 42.0,
                clear_rgba: [0.03, 0.04, 0.06, 1.0],
            })
        }
        "inn" => {
            let sid = arc
                .find_sno(SnoGroup::Scene as i32, "trOut_Tristram_Inn")
                .ok_or_else(|| "missing trOut_Tristram_Inn".to_string())?;
            Ok(AreaPreset {
                id: "inn",
                display_key: "A1_trOut_Tristram_Inn",
                fallback_title: "Slaughtered Calf Inn",
                tiles: vec![WorldTileSpec {
                    scene_sno: sid,
                    origin_x: 0.0,
                    origin_y: 0.0,
                }],
                spawn_hint: None,
                default_yaw: 45.0,
                default_pitch: 48.0,
                default_dist: 40.0,
                clear_rgba: [0.04, 0.03, 0.03, 1.0],
            })
        }
        "old_ruins" | "oldruins" => {
            let mut tiles = Vec::new();
            for e in arc.all_in_group(SnoGroup::Scene as i32) {
                let low = e.name.to_ascii_lowercase();
                if !low.starts_with("trout_old_tristram_") {
                    continue;
                }
                if let Some((east, south)) = parse_grid_coords(&e.name) {
                    if (2..=3).contains(&east) && (2..=3).contains(&south) {
                        tiles.push(WorldTileSpec {
                            scene_sno: e.sno_id,
                            origin_x: (south - 2) as f32 * TILE_WORLD_SIZE,
                            origin_y: (east - 2) as f32 * TILE_WORLD_SIZE,
                        });
                    }
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_Old_Tristram_E*_S* scenes found".into());
            }
            tiles.sort_by_key(|t| t.scene_sno);
            Ok(AreaPreset {
                id: "old_ruins",
                display_key: "A1_trOut_OldRuins",
                fallback_title: "旧废墟",
                tiles,
                spawn_hint: Some([220.0, 220.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 42.0,
                clear_rgba: [0.05, 0.06, 0.09, 1.0],
            })
        }
        "town_attack" | "townattack" | "gate" => {
            // Authentic Act I opening road (`E08_S13 -> E08_S14 -> E09_S14 -> E09_S15`)
            // leading straight to New Tristram Gate where Captain Rumford holds the line.
            let mut tiles = Vec::new();
            let wanted = [(8, 13), (8, 14), (9, 14), (9, 15)];
            for e in arc.all_in_group(SnoGroup::Scene as i32) {
                let low = e.name.to_ascii_lowercase();
                if !low.starts_with("trout_townattack_") {
                    continue;
                }
                if let Some((east, south)) = parse_grid_coords(&e.name) {
                    if wanted.contains(&(east, south)) {
                        tiles.push(WorldTileSpec {
                            scene_sno: e.sno_id,
                            origin_x: (south - 14) as f32 * TILE_WORLD_SIZE,
                            origin_y: (east - 8) as f32 * TILE_WORLD_SIZE,
                        });
                    }
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_TownAttack_E*_S* scenes found".into());
            }
            tiles.sort_by_key(|t| t.scene_sno);
            Ok(AreaPreset {
                id: "town_attack",
                display_key: "A1_trOut_OldTristramRoad",
                fallback_title: "新崔斯特姆镇门",
                tiles,
                // Start on the Old Tristram Road (`E08_S14`) approaching New Tristram Gate & Captain Rumford
                spawn_hint: Some([112.0, 186.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 42.0,
                clear_rgba: [0.05, 0.06, 0.09, 1.0],
            })
        }
        "weeping_hollow" | "weepinghollow" => {
            // 48x48 NavGridSquare exterior tiles => 120.0 world units per tile.
            let mut tiles = Vec::new();
            let half_tile = TILE_WORLD_SIZE * 0.5;
            for e in arc.all_in_group(SnoGroup::Scene as i32) {
                let low = e.name.to_ascii_lowercase();
                if !low.starts_with("trout_wilderness_maingraveyard_") {
                    continue;
                }
                if let Some((east, south)) = parse_grid_coords(&e.name) {
                    if (2..=3).contains(&east) && (2..=3).contains(&south) {
                        tiles.push(WorldTileSpec {
                            scene_sno: e.sno_id,
                            origin_x: (south - 2) as f32 * half_tile,
                            origin_y: (east - 2) as f32 * half_tile,
                        });
                    }
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_Wilderness_MainGraveyard_E*_S* scenes found".into());
            }
            tiles.sort_by_key(|t| t.scene_sno);
            Ok(AreaPreset {
                id: "weeping_hollow",
                display_key: "A1_trOut_WeepingHollow",
                fallback_title: "悲泣荒原",
                tiles,
                spawn_hint: Some([64.0, 64.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 42.0,
                clear_rgba: [0.04, 0.06, 0.09, 1.0],
            })
        }
        "festering_woods" | "festeringwoods" => {
            let half_tile = TILE_WORLD_SIZE * 0.5;
            let specs = [
                ("trOut_FesteringWoods_Sub120_Waypoint", 0.0, 0.0),
                ("trOut_FesteringWoods_Sub120_Generic_01", half_tile, 0.0),
                (
                    "trOut_FesteringWoods_Sub120_NephalemEntranceA",
                    0.0,
                    half_tile,
                ),
                (
                    "trOut_FesteringWoods_Sub120_NephalemEntranceB",
                    half_tile,
                    half_tile,
                ),
            ];
            let mut tiles = Vec::new();
            for (name, ox, oy) in specs {
                if let Some(sid) = arc.find_sno(SnoGroup::Scene as i32, name) {
                    tiles.push(WorldTileSpec {
                        scene_sno: sid,
                        origin_x: ox,
                        origin_y: oy,
                    });
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_FesteringWoods_Sub120_* scenes found".into());
            }
            Ok(AreaPreset {
                id: "festering_woods",
                display_key: "A1_trOut_FesteringWoods",
                fallback_title: "腐溃之林",
                tiles,
                spawn_hint: Some([60.0, 60.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 42.0,
                clear_rgba: [0.03, 0.06, 0.05, 1.0],
            })
        }
        "highlands" | "leoric_manor" => {
            let mut tiles = Vec::new();
            for e in arc.all_in_group(SnoGroup::Scene as i32) {
                let low = e.name.to_ascii_lowercase();
                if !low.starts_with("trout_highlands_leoricmanor_")
                    || low.contains("dungeonstone")
                {
                    continue;
                }
                if let Some((east, south)) = parse_grid_coords(&e.name) {
                    if (2..=3).contains(&east) && (1..=2).contains(&south) {
                        tiles.push(WorldTileSpec {
                            scene_sno: e.sno_id,
                            origin_x: (south - 1) as f32 * TILE_WORLD_SIZE,
                            origin_y: (east - 2) as f32 * TILE_WORLD_SIZE,
                        });
                    }
                }
            }
            if tiles.is_empty() {
                return Err("no trOut_Highlands_LeoricManor_E*_S* scenes found".into());
            }
            tiles.sort_by_key(|t| t.scene_sno);
            Ok(AreaPreset {
                id: "highlands",
                display_key: "A1_trOut_Highlands",
                fallback_title: "高地庄园",
                tiles,
                spawn_hint: Some([340.0, 140.0]),
                default_yaw: 45.0,
                default_pitch: 46.0,
                default_dist: 42.0,
                clear_rgba: [0.05, 0.06, 0.08, 1.0],
            })
        }
        other => Err(format!(
            "unknown --area `{other}` (expected town_attack|tristram|cain|inn|old_ruins|cathedral|weeping_hollow|festering_woods|highlands)"
        )),
    }
}

pub fn resolve_area_title(arc: &CascArchive, display_key: &str, fallback: &str) -> String {
    arc.read_sno(LEVEL_AREA_NAMES_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .and_then(|sl| sl.to_map().get(&display_key.to_ascii_lowercase()).cloned())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn resolve_hero_appearance_sno(arc: &CascArchive) -> i32 {
    arc.read_sno(BARBARIAN_ACTOR_SNO)
        .ok()
        .and_then(|b| Actor::parse(&b).ok())
        .map(|a| a.appearance_sno)
        .filter(|&id| id > 0)
        .unwrap_or(BARBARIAN_APPEARANCE_FALLBACK_SNO)
}

/// Resolve the 8 canonical animation SNOs (`-1` if absent) for any hero actor.
pub fn resolve_hero_anims_for_actor(
    arc: &CascArchive,
    cache: &mut HashMap<i32, Option<AnimSet>>,
    actor_sno: i32,
    stance_idx: usize,
    overrides: [Option<&str>; 4], // [attack1, attack2, secondary/whirlwind, dash]
) -> [i32; ANIM_SLOT_COUNT] {
    let mut out = [-1i32; ANIM_SLOT_COUNT];
    let aset = arc
        .read_sno_base(actor_sno)
        .ok()
        .and_then(|b| Actor::parse(&b).ok())
        .map(|a| a.anim_set_sno)
        .unwrap_or(-1);
    let pick = |tags: &[u32], c: &mut HashMap<i32, Option<AnimSet>>| {
        resolve_anim_tag(arc, c, aset, stance_idx, tags)
            .or_else(|| resolve_anim_tag(arc, c, aset, stance::ONE_HAND_SLASH, tags))
            .or_else(|| resolve_anim_tag(arc, c, aset, stance::DEFAULT, tags))
            .unwrap_or(-1)
    };
    let find_opt = |name: Option<&str>| name.and_then(|n| arc.find_sno(SnoGroup::Anim as i32, n));
    out[ANIM_IDLE] = pick(&[anim_tag::IDLE, anim_tag::TOWN_IDLE], cache);
    out[ANIM_RUN] = pick(&[anim_tag::RUN, anim_tag::WALK], cache);
    out[ANIM_ATTACK1] = find_opt(overrides[0]).unwrap_or_else(|| pick(&[anim_tag::ATTACK1], cache));
    out[ANIM_ATTACK2] = find_opt(overrides[1])
        .unwrap_or_else(|| pick(&[anim_tag::ATTACK2, anim_tag::ATTACK1], cache));
    out[ANIM_WHIRLWIND] = find_opt(overrides[2]).unwrap_or(out[ANIM_ATTACK1]);
    out[ANIM_DASH] = find_opt(overrides[3]).unwrap_or(out[ANIM_RUN]);
    out[ANIM_HIT] = pick(&[anim_tag::HIT], cache);
    out[ANIM_DEATH] = pick(&[anim_tag::DEATH, anim_tag::DEATH_ALT], cache);
    out
}

/// Resolve the 8 canonical Barbarian 1H-slash animation SNOs (`-1` if absent).
pub fn resolve_hero_anims(
    arc: &CascArchive,
    cache: &mut HashMap<i32, Option<AnimSet>>,
) -> [i32; ANIM_SLOT_COUNT] {
    let mut out = resolve_hero_anims_for_actor(
        arc,
        cache,
        BARBARIAN_ACTOR_SNO,
        stance::ONE_HAND_SLASH,
        [
            Some("barbarian_male_1HS_Cleave_01"),
            Some("barbarian_male_1HS_Cleave_02"),
            Some("barbarian_male_1HS_Whirlwind"),
            Some("barbarian_male_1HS_Furious_Charge_Loop"),
        ],
    );
    if out[ANIM_DASH] == out[ANIM_RUN] {
        if let Some(leap) = arc.find_sno(SnoGroup::Anim as i32, "barbarian_male_Leap_Attack_Air") {
            out[ANIM_DASH] = leap;
        }
    }
    out
}

pub fn resolve_actor_combat_anims(
    arc: &CascArchive,
    cache: &mut HashMap<i32, Option<AnimSet>>,
    animset_sno: i32,
) -> [i32; ANIM_SLOT_COUNT] {
    let mut out = [-1i32; ANIM_SLOT_COUNT];
    let pick = |tags: &[u32], c: &mut HashMap<i32, Option<AnimSet>>| {
        resolve_anim_tag(arc, c, animset_sno, stance::DEFAULT, tags).unwrap_or(-1)
    };
    out[ANIM_IDLE] = pick(&[anim_tag::IDLE, anim_tag::TOWN_IDLE], cache);
    out[ANIM_RUN] = pick(&[anim_tag::RUN, anim_tag::WALK], cache);
    out[ANIM_ATTACK1] = pick(&[anim_tag::ATTACK1], cache);
    out[ANIM_ATTACK2] = pick(&[anim_tag::ATTACK2, anim_tag::ATTACK1], cache);
    out[ANIM_WHIRLWIND] = out[ANIM_ATTACK1];
    out[ANIM_DASH] = out[ANIM_RUN];
    out[ANIM_HIT] = pick(&[anim_tag::HIT], cache);
    out[ANIM_DEATH] = pick(&[anim_tag::DEATH, anim_tag::DEATH_ALT], cache);
    out
}

pub fn resolve_monster_names(arc: &CascArchive) -> HashMap<String, String> {
    arc.find_sno(SnoGroup::StringList as i32, "Monsters")
        .and_then(|sid| arc.read_sno(sid).ok())
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default()
}

pub fn should_load_markerset(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    let skip = [
        "(lighting)",
        "(audio)",
        "(special markers)",
        "(tristram save point)",
        "(uber boss",
        "(no uber boss",
        "(storymode",
        "(particles)",
        "(encounters)",
        "(loot)",
        "(open world portal",
        "(challenge rift",
        "(mailbox)",
        "(bug patch)",
        "(actors)",
        "prototype",
    ];
    !skip.iter().any(|s| l.contains(s))
}

pub fn should_load_actor_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    let skip = [
        "proxy",
        "trigger",
        "invisi",
        "marker",
        "blocker",
        "blocking",
        "camera",
        "dummy",
        "sound",
        "emitter",
        "collision",
        "portal",
        "banter",
        "event",
        "startloc",
        "waypoint_spawn",
        "probe",
        "helper",
        "spawn",
        "savepoint",
        "checkpoint",
        "start_location",
        "_mm_icon",
    ];
    !skip.iter().any(|s| l.contains(s))
}

pub fn collect_scene_props(arc: &CascArchive, scenes: &[(Scene, f32, f32)]) -> Vec<PropPlacement> {
    let mut actor_cache: HashMap<i32, Option<Actor>> = HashMap::new();
    let mut aset_cache: HashMap<i32, Option<AnimSet>> = HashMap::new();
    let mut seen_ms = HashSet::new();
    let mut props = Vec::new();
    for (sc, ox, oy) in scenes {
        for &ms_sno in &sc.marker_set_snos {
            if !seen_ms.insert(ms_sno) {
                continue;
            }
            let ms_name = arc.sno_name(ms_sno).unwrap_or("");
            if !should_load_markerset(ms_name) {
                continue;
            }
            let Ok(raw_ms) = arc.read_sno(ms_sno) else {
                continue;
            };
            let Ok(ms) = MarkerSet::parse(&raw_ms) else {
                continue;
            };
            for m in ms.markers {
                if m.sno_group != SnoGroup::Actor as i32 || m.sno_id <= 0 {
                    continue;
                }
                let aname = arc.sno_name(m.sno_id).unwrap_or("");
                if !should_load_actor_name(aname) || !should_load_actor_name(&m.name) {
                    continue;
                }
                let actor = actor_cache
                    .entry(m.sno_id)
                    .or_insert_with(|| {
                        arc.read_sno(m.sno_id)
                            .ok()
                            .and_then(|b| Actor::parse(&b).ok())
                    })
                    .clone();
                let Some(actor) = actor else { continue };
                if actor.appearance_sno <= 0 {
                    continue;
                }
                let wpos = [m.pos[0] + ox, m.pos[1] + oy, m.pos[2]];
                let al = aname.to_ascii_lowercase();
                let is_char = matches!(actor.actor_type, 1 | 7)
                    || al.contains("npc")
                    || al.contains("tyrael")
                    || al.contains("mayor");
                let idle_anim_sno = if is_char && actor.anim_set_sno > 0 {
                    resolve_anim_tag(
                        arc,
                        &mut aset_cache,
                        actor.anim_set_sno,
                        stance::DEFAULT,
                        &[anim_tag::TOWN_IDLE, anim_tag::IDLE],
                    )
                    .unwrap_or(-1)
                } else {
                    -1
                };
                props.push(PropPlacement {
                    app_sno: actor.appearance_sno,
                    quat_xyzw: m.quat_xyzw,
                    pos: wpos,
                    scale: m.scale,
                    has_shadow: is_char,
                    idle_anim_sno,
                });
            }
        }
    }
    props
}

/// Discovered DRLG dungeon tile candidate from CASC `Scene` entries.
#[derive(Clone, Debug)]
pub struct DiscoveredDrlgTile {
    pub scene_sno: i32,
    pub exit_mask: u8,
    pub role: opend3_formats::world_data::SceneRole,
}

/// Scan CASC `Scene` records matching `prefix` (case-insensitive, e.g. `"trdun_cath_"`) and
/// select up to `max_tiles` standard `96×96` tiles giving broad cardinal-exit coverage for DRLG.
/// Combines the scene-name cardinal mask with actual `NavGridSquare` border walkability.
pub fn discover_drlg_pool(
    arc: &CascArchive,
    prefix: &str,
    max_tiles: usize,
) -> Vec<DiscoveredDrlgTile> {
    use opend3_formats::world_data::{classify_scene_role, parse_scene_exit_mask, SceneRole};

    let pref = prefix.to_ascii_lowercase();
    let mut entries = arc.all_in_group(SnoGroup::Scene as i32);
    entries.sort_by_key(|e| e.sno_id);

    let mut chosen: Vec<DiscoveredDrlgTile> = Vec::new();
    let mut seen_key: HashMap<(u8, u8), usize> = HashMap::new(); // (exit_mask, role_u8) -> count
    for e in entries {
        if chosen.len() >= max_tiles {
            break;
        }
        let low = e.name.to_ascii_lowercase();
        if !low.starts_with(&pref)
            || low.contains("filler")
            || low.contains("pillar")
            || low.contains("throne")
            || low.contains("event")
            || low.contains("cain_intro")
            || low.contains("skeletonking")
            || low.contains("1000dead")
            || low.contains("jarsouls")
            || low.contains("warden")
            || low.contains("pof")
            || low.contains("dungeonstone")
        {
            continue;
        }
        let name_mask = parse_scene_exit_mask(&e.name);
        if name_mask == 0 {
            continue;
        }
        let role = classify_scene_role(&e.name);
        if role == SceneRole::Filler {
            continue;
        }
        let role_u8 = role as u8;
        if seen_key.get(&(name_mask, role_u8)).copied().unwrap_or(0) >= 1 {
            continue;
        }
        let Ok(raw) = arc.read_sno(e.sno_id) else {
            continue;
        };
        let Ok(sc) = Scene::parse(&raw) else {
            continue;
        };
        if sc.squares_x != 96 || sc.squares_y != 96 || sc.appearance_sno <= 0 {
            continue;
        }
        if sc.walkable_count() < 120 {
            continue;
        }
        let nav_mask = sc.compute_nav_edge_mask(1);
        let eff_mask = if (name_mask & nav_mask) != 0 {
            name_mask
        } else if nav_mask != 0 {
            nav_mask
        } else {
            continue;
        };
        *seen_key.entry((name_mask, role_u8)).or_insert(0) += 1;
        chosen.push(DiscoveredDrlgTile {
            scene_sno: e.sno_id,
            exit_mask: eff_mask,
            role,
        });
    }
    chosen
}
