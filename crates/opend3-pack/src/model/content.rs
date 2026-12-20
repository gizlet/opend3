//! What lives in each area, from data: the monsters its scenes and encounter tables place,
//! and the bosses `BossEncounter` records stage there.

use std::collections::{BTreeMap, HashMap};

use opend3_formats::actor::Actor;
use opend3_formats::casc::CascArchive;
use opend3_formats::world_data::EncounterRecord;
use opend3_formats::{read_i32, SnoGroup};

use super::actors::{monster_infos, MonsterInfo};
use super::graph::{AreaGraph, AreaNode};
use super::powers::{resolve, PowerArchetype, PowerSpec};
use super::{AreaLayoutKind, DataModel};

/// `Monster` record field: creature type (`6` = ally / NPC).
const MONSTER_TYPE: usize = 0x28;
const MONSTER_TYPE_ALLY: i32 = 6;
/// `Monster` record field: race (`4` = skeletal).
const MONSTER_RACE: usize = 0x2C;
const MONSTER_RACE_SKELETON: i32 = 4;

/// Behaviour codes understood by the simulation (`MonsterBehavior`).
pub mod behavior {
    pub const MELEE: u8 = 0;
    pub const RANGED: u8 = 1;
    pub const SUMMONER: u8 = 2;
    pub const CHARGER: u8 = 3;
    pub const SHIELDED: u8 = 7;
    pub const FLEER: u8 = 8;
}

#[derive(Clone, Debug)]
pub struct MonsterData {
    pub info: MonsterInfo,
    /// Stable id: lower-case actor name.
    pub id: String,
    pub behavior: u8,
    pub is_skeleton: bool,
    /// Classified powers (primary first).
    pub powers: Vec<PowerSpec>,
}

#[derive(Clone, Debug)]
pub struct BossData {
    pub encounter_sno: i32,
    pub monster: MonsterData,
    /// Area node id the boss is staged in.
    pub area_id: String,
    pub quest_range_sno: i32,
}

#[derive(Clone, Debug, Default)]
pub struct AreaContent {
    pub area_id: String,
    /// Monster ids, most frequently placed first.
    pub monsters: Vec<String>,
    pub bosses: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct WorldContent {
    pub monsters: Vec<MonsterData>,
    pub bosses: Vec<BossData>,
    pub areas: Vec<AreaContent>,
}

fn node_scenes(model: &DataModel, node: &AreaNode) -> Vec<i32> {
    match node.plan.kind {
        AreaLayoutKind::Stitched { .. } => model
            .scenes
            .theme(&node.plan.theme.family)
            .iter()
            .map(|s| s.sno)
            .collect(),
        _ => node.plan.tiles.iter().map(|t| t.scene_sno).collect(),
    }
}

/// Monster actor placement weights in the given scenes (encounter options by weight).
pub fn placement_weights(
    arc: &CascArchive,
    model: &DataModel,
    scenes: &[i32],
    actor_cache: &mut HashMap<i32, Option<Actor>>,
) -> BTreeMap<i32, f32> {
    let mut out: BTreeMap<i32, f32> = BTreeMap::new();
    let mut is_monster = |sno: i32| -> bool {
        actor_cache
            .entry(sno)
            .or_insert_with(|| arc.read_sno(sno).ok().and_then(|b| Actor::parse(&b).ok()))
            .as_ref()
            .is_some_and(|a| a.is_monster())
    };
    for &s in scenes {
        let Some(scene) = model.scenes.get(s) else {
            continue;
        };
        for p in &scene.placements {
            if p.is_encounter {
                let Ok(enc) = arc.read_sno(p.sno).and_then(|b| EncounterRecord::parse(&b)) else {
                    continue;
                };
                let total: f32 = enc.options.iter().map(|o| o.weight).sum::<f32>().max(1.0);
                for o in &enc.options {
                    if is_monster(o.actor_sno) {
                        *out.entry(o.actor_sno).or_default() += o.weight / total;
                    }
                }
            } else if is_monster(p.sno) {
                *out.entry(p.sno).or_default() += 1.0;
            }
        }
    }
    out
}

fn monster_field(arc: &CascArchive, monster_sno: i32, off: usize) -> i32 {
    arc.read_sno(monster_sno)
        .ok()
        .and_then(|b| read_i32(&b, off).ok())
        .unwrap_or(-1)
}

fn has_word(name: &str, words: &[&str]) -> bool {
    let low = name.to_ascii_lowercase();
    words.iter().any(|w| low.contains(w))
}

/// Classify a monster's powers and derive its behaviour.
pub fn monster_data(arc: &CascArchive, model: &DataModel, info: MonsterInfo) -> MonsterData {
    let mut powers = Vec::new();
    for p in info.powers() {
        if let Ok(Some(spec)) = resolve(arc, p) {
            powers.push(spec);
        }
    }
    let power_names: Vec<&str> = info
        .powers()
        .iter()
        .filter_map(|&p| model.name(p))
        .collect();
    let primary = powers.first().map(|p| p.archetype);
    let has = |a: PowerArchetype| powers.iter().any(|p| p.archetype == a);
    let behavior = if power_names
        .iter()
        .any(|n| has_word(n, &["escape", "flee", "runaway"]))
    {
        behavior::FLEER
    } else if has(PowerArchetype::Summon) {
        behavior::SUMMONER
    } else if primary == Some(PowerArchetype::Projectile) {
        behavior::RANGED
    } else if has(PowerArchetype::Movement) {
        behavior::CHARGER
    } else if has(PowerArchetype::Buff) {
        behavior::SHIELDED
    } else {
        behavior::MELEE
    };
    let race = monster_field(arc, info.monster_sno, MONSTER_RACE);
    MonsterData {
        id: info.name.to_ascii_lowercase(),
        behavior,
        is_skeleton: race == MONSTER_RACE_SKELETON,
        powers,
        info,
    }
}

/// Story monster (not an NPC/event variant, seasonal or rift copy, or uber keywarden).
pub fn is_story_monster(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    let toks: Vec<&str> = low.split('_').collect();
    let copy_prefix = toks.first().is_some_and(|t| {
        matches!(*t, "px" | "lr" | "pvp" | "p" | "test")
            || (t.len() >= 2 && t.starts_with('p') && t[1..].bytes().all(|b| b.is_ascii_digit()))
    }) || low.starts_with("x1_lr_");
    let variant = toks.iter().any(|t| {
        matches!(
            *t,
            "npc" | "event" | "uber" | "temp" | "tempprojection" | "projection" | "test" | "dev"
        ) || t.ends_with("event")
            || t.ends_with("npc")
    });
    !copy_prefix && !variant && !low.starts_with("monster_m") && !low.contains("unique")
}

/// Hostile, renderable and animated: can be spawned as an enemy.
pub fn is_enemy(arc: &CascArchive, m: &MonsterInfo) -> bool {
    m.playable()
        && m.is_combatant()
        && monster_field(arc, m.monster_sno, MONSTER_TYPE) != MONSTER_TYPE_ALLY
}

/// `(actor, level area, worlds, quest range)` of every boss encounter.
fn boss_encounters(arc: &CascArchive, model: &DataModel) -> Vec<(i32, i32, i32, Vec<i32>, i32)> {
    let mut out = Vec::new();
    for e in arc.all_in_group(SnoGroup::BossEncounter as i32) {
        let Ok(raw) = arc.read_sno(e.sno_id) else {
            continue;
        };
        let (mut actor, mut la, mut range) = (-1, -1, -1);
        let mut worlds = Vec::new();
        for off in (0x14..raw.len().saturating_sub(3)).step_by(4) {
            let v = read_i32(&raw, off).unwrap_or(-1);
            if v <= 0 {
                continue;
            }
            match model.group_of(v) {
                Some(g) if g == SnoGroup::Actor as i32 && actor < 0 => actor = v,
                Some(g) if g == SnoGroup::LevelArea as i32 && la < 0 => la = v,
                Some(g) if g == SnoGroup::QuestRange as i32 && range < 0 => range = v,
                Some(g) if g == SnoGroup::Worlds as i32 && !worlds.contains(&v) => worlds.push(v),
                _ => {}
            }
        }
        if actor > 0 {
            out.push((e.sno_id, actor, la, worlds, range));
        }
    }
    out
}

/// Build the content of every area in `graph`, keeping at most `per_area` monster kinds per
/// area (the most frequently placed ones).
pub fn build_content(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    per_area: usize,
) -> WorldContent {
    let mut actor_cache = HashMap::new();
    let mut weights: Vec<(String, BTreeMap<i32, f32>)> = Vec::new();
    let mut all_actors = std::collections::BTreeSet::new();
    for node in &graph.nodes {
        if node.plan.is_safe {
            weights.push((node.plan.id.clone(), BTreeMap::new()));
            continue;
        }
        let w = placement_weights(arc, model, &node_scenes(model, node), &mut actor_cache);
        all_actors.extend(w.keys().copied());
        weights.push((node.plan.id.clone(), w));
    }
    let infos: HashMap<i32, MonsterInfo> = monster_infos(arc, model, &all_actors)
        .into_iter()
        .map(|m| (m.actor_sno, m))
        .collect();

    // Bosses: attach each encounter to the node of its arena world, else of its level area.
    let mut content = WorldContent::default();
    let mut boss_actors = std::collections::BTreeSet::new();
    for (enc, actor, la, worlds, range) in boss_encounters(arc, model) {
        let node = graph
            .nodes
            .iter()
            .find(|n| worlds.contains(&n.plan.world_sno))
            .or_else(|| graph.by_level_area(la));
        let Some(node) = node else {
            continue;
        };
        let set: std::collections::BTreeSet<i32> = [actor].into_iter().collect();
        let Some(info) = monster_infos(arc, model, &set).into_iter().next() else {
            continue;
        };
        let name = info.name.to_ascii_lowercase();
        let seasonal = name.split('_').next().is_some_and(|t| {
            t.len() >= 2 && t.starts_with('p') && t[1..].bytes().all(|b| b.is_ascii_digit())
        });
        if !info.playable() || name.contains("uber") || seasonal {
            continue;
        }
        boss_actors.insert(actor);
        content.bosses.push(BossData {
            encounter_sno: enc,
            monster: monster_data(arc, model, info),
            area_id: node.plan.id.clone(),
            quest_range_sno: range,
        });
    }

    let mut kept: BTreeMap<i32, MonsterData> = BTreeMap::new();
    for (area_id, w) in weights {
        let mut ranked: Vec<(i32, f32)> = w
            .into_iter()
            .filter(|(a, _)| !boss_actors.contains(a))
            .filter(|(a, _)| {
                infos
                    .get(a)
                    .is_some_and(|m| is_enemy(arc, m) && is_story_monster(&m.name))
            })
            .collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(per_area);
        let mut ids = Vec::new();
        for (a, _) in ranked {
            let data = kept
                .entry(a)
                .or_insert_with(|| monster_data(arc, model, infos[&a].clone()));
            ids.push(data.id.clone());
        }
        let bosses = content
            .bosses
            .iter()
            .filter(|b| b.area_id == area_id)
            .map(|b| b.monster.id.clone())
            .collect();
        content.areas.push(AreaContent {
            area_id,
            monsters: ids,
            bosses,
        });
    }
    content.monsters = kept.into_values().collect();
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_monster_filter() {
        assert!(is_story_monster("Skeleton_A"));
        assert!(is_story_monster("x1_TemplarInquisitor"));
        assert!(!is_story_monster("ScoundrelNPC"));
        assert!(!is_story_monster("Scavenger_B_ArmorerEvent"));
        assert!(!is_story_monster("p43_d1_Skeleton_2"));
        assert!(!is_story_monster("Monster_M018"));
        assert!(!is_story_monster("Spider_A_Unique"));
        assert!(!is_story_monster("Maghda_A_TempProjection"));
    }
}
