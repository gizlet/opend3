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

const MONSTER_RACE_SKELETON: i32 = 4;
const MONSTER_RACE_FLEER: i32 = 11;

// In v1492, the role word follows type and family. Keep it optional so
// missing data cannot silently remove an actor from coverage.
fn monster_role(arc: &CascArchive, m: &MonsterInfo) -> Option<i32> {
    read_i32(&arc.read_sno(m.monster_sno).ok()?, 0x30).ok()
}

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
    /// The summed marker/encounter weights, in the same order as monsters.
    pub weights: Vec<f32>,
    pub bosses: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct WorldContent {
    pub monsters: Vec<MonsterData>,
    /// Placed variants available by explicit actor ID only. Never sample these
    /// as random waves or infer an event's activation from its name.
    pub conditional: std::collections::BTreeSet<i32>,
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

fn has_word(name: &str, words: &[&str]) -> bool {
    let low = name.to_ascii_lowercase();
    words.iter().any(|w| low.contains(w))
}

/// Recognize damageable scenery only for explicit kill objectives. A missing
/// locomotion clip alone is insufficient to reclassify a combatant.
fn destructible_target(m: &MonsterInfo) -> bool {
    use crate::anim::{ANIM_ATTACK1, ANIM_ATTACK2, ANIM_DEATH, ANIM_IDLE, ANIM_RUN};
    m.playable()
        && m.powers().is_empty()
        && m.anims[ANIM_DEATH] > 0
        && m.anims[ANIM_IDLE] != m.anims[ANIM_DEATH]
        && [ANIM_ATTACK1, ANIM_ATTACK2, ANIM_RUN]
            .iter()
            .all(|&i| m.anims[i] <= 0)
}

/// Classify a monster's powers and derive its behaviour.
pub fn monster_data(arc: &CascArchive, model: &DataModel, info: MonsterInfo) -> MonsterData {
    let mut powers = Vec::new();
    for p in info.powers() {
        if let Ok(Some(spec)) = resolve(arc, p) {
            powers.push(spec);
        }
    }
    let power_names: Vec<&str> = powers.iter().filter_map(|p| model.name(p.sno)).collect();
    let primary = powers.first().map(|p| p.archetype);
    let has = |a: PowerArchetype| powers.iter().any(|p| p.archetype == a);
    let behavior = if info
        .stats
        .as_ref()
        .is_some_and(|m| m.race == MONSTER_RACE_FLEER)
        || power_names
            .iter()
            .any(|n| has_word(n, &["escape", "flee", "runaway"]))
    {
        behavior::FLEER
    } else if power_names
        .iter()
        .any(|n| has_word(n, &["resurrect", "revive"]))
    {
        opend3_sim::combat::MonsterBehavior::Resurrector as u8
    } else if power_names.iter().any(|n| has_word(n, &["burrow"])) {
        opend3_sim::combat::MonsterBehavior::Burrower as u8
    } else if has(PowerArchetype::OnDeath)
        && power_names
            .iter()
            .any(|n| has_word(n, &["explod", "explosion"]))
    {
        opend3_sim::combat::MonsterBehavior::Exploder as u8
    } else if has(PowerArchetype::Summon) {
        behavior::SUMMONER
    } else if primary == Some(PowerArchetype::Projectile)
        || (primary.is_none() && monster_role(arc, &info) == Some(5))
    {
        behavior::RANGED
    } else if has(PowerArchetype::Movement) {
        behavior::CHARGER
    } else if has(PowerArchetype::Buff) {
        behavior::SHIELDED
    } else {
        behavior::MELEE
    };

    MonsterData {
        id: info.name.to_ascii_lowercase(),
        behavior,
        is_skeleton: info
            .stats
            .as_ref()
            .is_some_and(|s| s.race == MONSTER_RACE_SKELETON),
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

/// The placement table also uses Monster actors for allies, scripted props and
/// environmental damage. Classify before trying to resolve powers or animations.
/// Unknown or unreadable metadata stays in the combat denominator as a gap.
fn noncombat_kind(kind: i32, name: &str) -> bool {
    // Unassigned NPCs, critters, static actors, allies, devices and helpers.
    if matches!(kind, -1 | 4..=8) {
        return true;
    }
    let low = name.to_ascii_lowercase();
    low.split('_').any(|w| {
        matches!(
            w,
            "proxy"
                | "marker"
                | "vo"
                | "voiceover"
                | "npc"
                | "trap"
                | "spawner"
                | "invisible"
                | "corpse"
                | "friendly"
                | "forge"
        ) || w.ends_with("npc")
            || w.ends_with("voiceover")
            || w.ends_with("spawner")
            || w.ends_with("trap")
            || w.starts_with("firewall")
    })
}

pub(super) fn combat_candidate(arc: &CascArchive, m: &MonsterInfo) -> bool {
    let Some(stats) = &m.stats else { return true };
    // Human civilians (e.g. townsfolk) can share a full animation set with
    // fighters. Cultists (family 7) may have an unset role even when armed.
    let civilian =
        stats.monster_type == 3 && matches!(stats.race, 0 | 9) && monster_role(arc, m) == Some(-1);
    !civilian
        && !noncombat_kind(stats.monster_type, &m.name)
        && !m.name.ends_with("VO")
        && !arc
            .sno_name(m.appearance_sno)
            .is_some_and(|n| n.to_ascii_lowercase().starts_with("critter"))
}

/// A monster without a weapon slot can still perform the simulation's basic
/// attack when its own set supplies the full idle, move, strike and death cycle.
pub(super) fn combat_ready(m: &MonsterInfo) -> bool {
    use crate::anim::{ANIM_ATTACK1, ANIM_DEATH, ANIM_RUN};
    m.playable()
        && [ANIM_RUN, ANIM_ATTACK1, ANIM_DEATH]
            .iter()
            .all(|&slot| m.anims[slot] > 0)
}

pub fn is_enemy(arc: &CascArchive, m: &MonsterInfo) -> bool {
    combat_candidate(arc, m) && combat_ready(m)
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
        let mut w = placement_weights(arc, model, &node_scenes(model, node), &mut actor_cache);
        w.retain(|_, weight| weight.is_finite() && *weight > 0.);
        all_actors.extend(w.keys().copied());
        // A safe map may contain a scripted ambush, never an ambient wave.
        if node.plan.is_safe {
            w.clear();
        }
        weights.push((node.plan.id.clone(), w));
    }
    // A named kill target is not part of the random encounter budget. Otherwise
    // a low-weight unique creature gets silently replaced by an arbitrary wave.
    let mut named = std::collections::BTreeSet::new();
    for act in model
        .acts
        .iter()
        .filter(|a| graph.nodes.iter().any(|n| n.act == a.number))
    {
        for quest in act
            .quests
            .iter()
            .filter_map(|s| super::quests::decode(arc, *s))
        {
            for o in quest
                .steps
                .iter()
                .flat_map(|s| &s.sets)
                .flat_map(|set| &set.objectives)
            {
                if o.kind == super::quests::objective_type::KILL_ACTOR
                    && o.group1 == SnoGroup::Actor as i32
                    && o.sno1 > 0
                {
                    named.insert(o.sno1);
                }
            }
        }
    }
    all_actors.extend(&named);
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
    for id in named {
        if let Some(info) = infos
            .get(&id)
            .filter(|m| !boss_actors.contains(&id) && m.playable())
        {
            let mut target = monster_data(arc, model, info.clone());
            if destructible_target(info) {
                target.behavior = opend3_sim::combat::MonsterBehavior::Destructible as u8;
            }
            kept.insert(id, target);
        }
    }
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
        let weights = ranked.iter().map(|(_, w)| *w).collect();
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
            weights,
            bosses,
        });
    }
    // Explicit encounter requests (including marker groups) must work even
    // when their actors should never appear in an area's normal random pool.
    // Keep the ambient/quest indices stable and append the reserved records.
    for id in &all_actors {
        if !boss_actors.contains(id)
            && !kept.contains_key(id)
            && infos.get(id).is_some_and(|m| is_enemy(arc, m))
        {
            content.conditional.insert(*id);
        }
    }
    content.monsters = kept
        .into_values()
        .chain(
            content
                .conditional
                .iter()
                .map(|id| monster_data(arc, model, infos[id].clone())),
        )
        .collect();
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_only_actor_without_a_primary_does_not_pass_combat_coverage() {
        use crate::anim::{ANIM_ATTACK1, ANIM_DEATH, ANIM_IDLE, ANIM_RUN, ANIM_SLOT_COUNT};
        let mut raw = [0u8; 0xb8];
        raw[..4].copy_from_slice(&opend3_formats::SNO_MAGIC.to_le_bytes());
        let mut actor = MonsterInfo {
            actor_sno: 1,
            monster_sno: 2,
            name: "Synthetic".into(),
            appearance_sno: 3,
            anim_set_sno: 4,
            anims: [-1; ANIM_SLOT_COUNT],
            stats: Some(opend3_formats::monster::Monster::parse(&raw).unwrap()),
            primary_power: -1,
            linked_powers: Vec::new(),
        };
        actor.anims[ANIM_IDLE] = 5;
        assert!(actor.playable());
        assert!(!combat_ready(&actor));
        assert!(!destructible_target(&actor));
        actor.anims[ANIM_DEATH] = 8;
        assert!(destructible_target(&actor));
        assert!(!combat_ready(&actor));
        actor.linked_powers.push(42);
        assert!(!destructible_target(&actor));
        actor.linked_powers.clear();
        actor.anims[ANIM_RUN] = 6;
        assert!(!destructible_target(&actor));
        actor.anims[ANIM_ATTACK1] = 7;
        actor.anims[ANIM_DEATH] = 8;
        assert!(combat_ready(&actor));
        actor.stats = None;
        assert!(!combat_ready(&actor));
    }

    #[test]
    fn candidate_depends_on_type_and_role_only() {
        assert!(noncombat_kind(6, "TownGuard"));
        assert!(noncombat_kind(1, "Hall_Blade_Trap_A"));
        assert!(noncombat_kind(2, "Storm_Proxy"));
        assert!(!noncombat_kind(9, "Raider_Unique"));
        assert!(!noncombat_kind(2, "Trapper_B"));
        assert!(!noncombat_kind(42, "Unknown"));
    }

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
