//! Shared playable-area presets and `MarkerSet` actor filtering reused by both
//! `opend3 pack` (offline) and raw-CASC `opend3 world` (live).

use std::collections::{HashMap, HashSet};

use opend3_formats::actor::Actor;
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::MarkerSet;
use opend3_formats::scene::{parse_grid_coords, Scene};
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;

pub const LEVEL_AREA_NAMES_SNO: i32 = 52014;
pub const BARBARIAN_ACTOR_SNO: i32 = 3301;
pub const BARBARIAN_APPEARANCE_FALLBACK_SNO: i32 = 12742;
pub const TILE_WORLD_SIZE: f32 = 240.0;

pub const ALL_SUBSET_AREAS: &[&str] = &["tristram", "cain", "cathedral", "inn"];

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
                default_dist: 62.0,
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
                default_dist: 48.0,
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
                default_dist: 68.0,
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
                default_dist: 52.0,
                clear_rgba: [0.04, 0.03, 0.03, 1.0],
            })
        }
        other => Err(format!(
            "unknown --area `{other}` (expected tristram|cain|cathedral|inn)"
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
                props.push(PropPlacement {
                    app_sno: actor.appearance_sno,
                    quat_xyzw: m.quat_xyzw,
                    pos: wpos,
                    scale: m.scale,
                    has_shadow: is_char,
                });
            }
        }
    }
    props
}
