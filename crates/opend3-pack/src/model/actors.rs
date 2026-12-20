//! Monsters placed in an act's areas, resolved from scene markers and `Encounter` tables, with
//! their render/animation data and the powers linked to them.
//!
//! A `Monster` can specify eight sparse power slots. Some creatures have none. Keep
//! explicit references first and supplement them with the actor's named power family.

use std::collections::{BTreeSet, HashMap};

use opend3_formats::actor::Actor;
use opend3_formats::animset::AnimSet;
use opend3_formats::casc::CascArchive;
use opend3_formats::monster::Monster;
use opend3_formats::world_data::EncounterRecord;
use opend3_formats::{read_i32, SnoGroup};

use super::{AreaLayoutKind, AreaPlan, DataModel};
use crate::anim::{
    ANIM_ATTACK1, ANIM_ATTACK2, ANIM_DEATH, ANIM_IDLE, ANIM_RUN, ANIM_SLOT_COUNT, ANIM_WHIRLWIND,
};
use crate::preset::resolve_actor_combat_anims;

/// Monster v1492 has eight (Power SNO, flags) pairs before the targeting parameters.
/// Keep slot zero distinct even if empty. Later slots can follow holes and include AI jobs.
fn power_slots(raw: &[u8]) -> [i32; 8] {
    std::array::from_fn(|i| read_i32(raw, 0x10 + 732 + 8 * i).unwrap_or(-1))
}

#[derive(Clone, Debug)]
pub struct MonsterInfo {
    pub actor_sno: i32,
    pub monster_sno: i32,
    pub name: String,
    pub appearance_sno: i32,
    pub anim_set_sno: i32,
    pub anims: [i32; ANIM_SLOT_COUNT],
    pub stats: Option<Monster>,
    pub primary_power: i32,
    pub linked_powers: Vec<i32>,
}

impl MonsterInfo {
    /// Historical raw metric: a Power SNO is present in slot zero. This can
    /// also be a navigation job on an ambient actor.
    pub fn is_combatant(&self) -> bool {
        self.primary_power > 0
    }

    /// Renderable with stats and the animations its role needs: idle for NPCs and critters;
    /// idle / move / attack / death for combatants.
    pub fn playable(&self) -> bool {
        if self.appearance_sno <= 0 || self.stats.is_none() || self.anims[ANIM_IDLE] <= 0 {
            return false;
        }
        !self.is_combatant()
            || [ANIM_RUN, ANIM_ATTACK1, ANIM_DEATH]
                .iter()
                .all(|&s| self.anims[s] > 0)
    }

    pub fn powers(&self) -> Vec<i32> {
        let mut v: Vec<i32> = Vec::new();
        if self.primary_power > 0 {
            v.push(self.primary_power);
        }
        for &p in &self.linked_powers {
            if !v.contains(&p) {
                v.push(p);
            }
        }
        v
    }
}

/// Scenes that make up an area plan (every pool scene for stitched areas).
pub fn plan_scenes(model: &DataModel, plan: &AreaPlan) -> Vec<i32> {
    match plan.kind {
        AreaLayoutKind::Stitched { .. } => plan.tiles.iter().map(|t| t.scene_sno).collect(),
        _ => plan.tiles.iter().map(|t| t.scene_sno).collect::<Vec<_>>(),
    }
    .into_iter()
    .filter(|s| model.scenes.get(*s).is_some())
    .collect()
}

/// Monster actor SNOs placed in the given scenes, directly or through `Encounter` tables.
pub fn placed_monster_actors(
    arc: &CascArchive,
    model: &DataModel,
    scenes: &[i32],
    actor_cache: &mut HashMap<i32, Option<Actor>>,
) -> BTreeSet<i32> {
    let mut out = BTreeSet::new();
    let is_monster = |sno: i32, cache: &mut HashMap<i32, Option<Actor>>| -> bool {
        cache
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
                for o in &enc.options {
                    if is_monster(o.actor_sno, actor_cache) {
                        out.insert(o.actor_sno);
                    }
                }
            } else if is_monster(p.sno, actor_cache) {
                out.insert(p.sno);
            }
        }
    }
    out
}

/// Name prefix used to link powers to a monster actor (`SkeletonKing_A` → `skeletonking`).
fn power_owner_key(actor_name: &str) -> String {
    let mut toks: Vec<&str> = actor_name.split('_').collect();
    while toks.len() > 1 {
        let last = toks[toks.len() - 1];
        if last.len() <= 2 || last.bytes().all(|b| b.is_ascii_digit()) {
            toks.pop();
        } else {
            break;
        }
    }
    toks.join("_").to_ascii_lowercase()
}

fn is_power_copy(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [
        "uber_", "x1_lr_", "p43_", "p6_", "p4_", "p2_", "lr_", "pvp_", "test",
    ]
    .iter()
    .any(|p| low.starts_with(p))
}

/// The original report covered slot zero plus the actor's named powers. Keep
/// exactly that set for comparisons even when we discover additional bindings.
pub(super) fn original_power(m: &MonsterInfo, model: &DataModel, power: i32) -> bool {
    power == m.primary_power
        || model.name(power).is_some_and(|n| {
            !is_power_copy(n)
                && n.to_ascii_lowercase()
                    .starts_with(&format!("{}_", power_owner_key(&m.name)))
        })
}

/// Casts and alternate attacks sometimes live under a special-action tag. Search
/// this actor's own animation sets, including inherited and weapon stances. A
/// spawn, hold or dead pose cannot stand in for a combat clip.
fn alternate_attack(
    cache: &HashMap<i32, Option<AnimSet>>,
    mut set: i32,
    name: impl Fn(i32) -> bool,
) -> Option<i32> {
    for _ in 0..5 {
        let data = cache.get(&set)?.as_ref()?;
        for stance in &data.stances {
            if let Some((_, &sno)) = stance
                .iter()
                .filter(|(_, sno)| name(**sno))
                .min_by_key(|(tag, _)| **tag)
            {
                return Some(sno);
            }
        }
        set = data.parent_sno;
    }
    None
}

/// Build [`MonsterInfo`] for each actor.
pub fn monster_infos(
    arc: &CascArchive,
    model: &DataModel,
    actors: &BTreeSet<i32>,
) -> Vec<MonsterInfo> {
    let mut power_names: Vec<(String, i32)> = arc
        .all_in_group(SnoGroup::Power as i32)
        .into_iter()
        .filter(|e| !is_power_copy(&e.name))
        .map(|e| (e.name.to_ascii_lowercase(), e.sno_id))
        .collect();
    power_names.sort();
    let mut anim_cache: HashMap<i32, Option<AnimSet>> = HashMap::new();
    let mut out = Vec::new();
    for &a in actors {
        let Some(actor) = arc.read_sno(a).ok().and_then(|b| Actor::parse(&b).ok()) else {
            continue;
        };
        let name = model.name(a).unwrap_or("?").to_string();
        let monster_raw = (actor.monster_sno > 0)
            .then(|| arc.read_sno(actor.monster_sno).ok())
            .flatten();
        let stats = monster_raw.as_deref().and_then(|b| Monster::parse(b).ok());
        let slots = power_slots(monster_raw.as_deref().unwrap_or_default()).map(|p| {
            if p > 0 && model.group_of(p) == Some(SnoGroup::Power as i32) {
                p
            } else {
                -1
            }
        });
        let primary_power = slots[0];
        let key = format!("{}_", power_owner_key(&name));
        let start = power_names.partition_point(|(n, _)| n < &key);
        let named = power_names[start..]
            .iter()
            .take_while(|(n, _)| n.starts_with(&key))
            .map(|(_, s)| *s);
        let mut linked_powers = Vec::new();
        for p in slots[1..].iter().copied().chain(named) {
            if p > 0 && p != primary_power && !linked_powers.contains(&p) {
                linked_powers.push(p);
            }
        }
        let mut anims = resolve_actor_combat_anims(arc, &mut anim_cache, actor.anim_set_sno);
        if anims[ANIM_ATTACK1] <= 0 {
            let alt = alternate_attack(&anim_cache, actor.anim_set_sno, |sno| {
                model.group_of(sno) == Some(SnoGroup::Anim as i32)
                    && model.name(sno).is_some_and(|n| {
                        let low = n.to_ascii_lowercase();
                        let action = low
                            .rsplit('_')
                            .find(|w| !w.bytes().all(|b| b.is_ascii_digit()));
                        matches!(
                            action,
                            Some("attack" | "cast" | "spellcast" | "melee" | "strike")
                        ) || (anims[ANIM_ATTACK2] == sno && action == Some("channel"))
                    })
            });
            if let Some(attack) = alt {
                anims[ANIM_ATTACK1] = attack;
                anims[ANIM_WHIRLWIND] = attack;
                if anims[ANIM_ATTACK2] <= 0 {
                    anims[ANIM_ATTACK2] = attack;
                }
            }
        }
        out.push(MonsterInfo {
            actor_sno: a,
            monster_sno: actor.monster_sno,
            name,
            appearance_sno: actor.appearance_sno,
            anim_set_sno: actor.anim_set_sno,
            anims,
            stats,
            primary_power,
            linked_powers,
        });
    }
    out
}

/// Every monster placed anywhere in an act.
pub fn act_monsters(arc: &CascArchive, model: &DataModel, act_number: u8) -> Vec<MonsterInfo> {
    let Some(act) = model.acts.iter().find(|a| a.number == act_number) else {
        return Vec::new();
    };
    let mut scenes = Vec::new();
    for (w, la) in model.act_areas(act) {
        if let Some(plan) = model.plan_area(w, la) {
            scenes.extend(plan_scenes(model, &plan));
        }
    }
    scenes.sort_unstable();
    scenes.dedup();
    let mut cache = HashMap::new();
    let actors = placed_monster_actors(arc, model, &scenes, &mut cache);
    monster_infos(arc, model, &actors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_actions_stay_in_the_actors_inheritance_chain() {
        let set = |sno_id, parent_sno, stances| {
            Some(AnimSet {
                version: 24,
                sno_id,
                parent_sno,
                stances,
            })
        };
        let cache = HashMap::from([
            (1, set(1, 2, vec![HashMap::from([(1, 11)])])),
            (2, set(2, 1, vec![HashMap::from([(6, 22), (5, 21)])])),
            (3, set(3, -1, vec![HashMap::from([(1, 33)])])),
        ]);
        assert_eq!(alternate_attack(&cache, 1, |id| id > 20), Some(21));
        assert_eq!(alternate_attack(&cache, 1, |id| id == 33), None);
    }

    #[test]
    fn sparse_power_slots_ignore_flags_and_following_fields() {
        let mut raw = vec![0xff; 0x10 + 732 + 72];
        for (offset, value) in [(0, 81i32), (4, 1), (16, 33), (56, 22), (64, 42)] {
            let start = 0x10 + 732 + offset;
            raw[start..start + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(power_slots(&raw), [81, -1, 33, -1, -1, -1, -1, 22]);
        assert_eq!(power_slots(&raw[..0x10 + 734]), [-1; 8]);
    }

    #[test]
    fn owner_keys_drop_variant_letters() {
        assert_eq!(power_owner_key("SkeletonKing"), "skeletonking");
        assert_eq!(power_owner_key("ZombieSkinny_A"), "zombieskinny");
        assert_eq!(power_owner_key("FallenShaman_A_01"), "fallenshaman");
        assert!(is_power_copy("Uber_SkeletonKing_Whirlwind"));
        assert!(!is_power_copy("SkeletonKing_Whirlwind"));
    }
}
