//! Shared playable-area presets and `MarkerSet` actor filtering reused by both
//! `opend3 pack` (offline) and raw-CASC `opend3 world` (live).

use std::collections::{HashMap, HashSet};

use opend3_formats::actor::Actor;
use opend3_formats::animset::{anim_tag, resolve_anim_tag, stance, AnimSet};
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::MarkerSet;
use opend3_formats::scene::Scene;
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

#[derive(Clone, Copy, Debug)]
pub struct PropPlacement {
    pub app_sno: i32,
    pub quat_xyzw: [f32; 4],
    pub pos: [f32; 3],
    pub scale: f32,
    pub has_shadow: bool,
    pub idle_anim_sno: i32,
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
