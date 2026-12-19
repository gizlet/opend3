//! Monsters placed in an act's areas, resolved from scene markers and `Encounter` tables, with
//! their render/animation data and the powers linked to them.
//!
//! The client ships each `Monster` record's primary weapon power but not its AI skill list.
//! Monster skills are linked by name instead: `SkeletonKing` owns `SkeletonKing_Cleave`,
//! `SkeletonKing_Whirlwind`, ... (copies such as `Uber_`, `X1_LR_`, `p43_` are excluded).

use std::collections::{BTreeSet, HashMap};

use opend3_formats::actor::Actor;
use opend3_formats::animset::AnimSet;
use opend3_formats::casc::CascArchive;
use opend3_formats::monster::Monster;
use opend3_formats::world_data::EncounterRecord;
use opend3_formats::{read_i32, SnoGroup};

use super::{AreaLayoutKind, AreaPlan, DataModel};
use crate::anim::{ANIM_ATTACK1, ANIM_DEATH, ANIM_IDLE, ANIM_RUN, ANIM_SLOT_COUNT};
use crate::preset::resolve_actor_combat_anims;

/// Offset of the primary weapon `Power` SNO inside a `Monster` record.
const MONSTER_PRIMARY_POWER: usize = 0x10 + 732;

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
    /// Fights: owns a weapon power.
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
        let primary_power = monster_raw
            .as_deref()
            .and_then(|b| read_i32(b, MONSTER_PRIMARY_POWER).ok())
            .filter(|&p| model.group_of(p) == Some(SnoGroup::Power as i32))
            .unwrap_or(-1);
        let key = format!("{}_", power_owner_key(&name));
        let linked_powers = power_names
            .iter()
            .filter(|(n, _)| n.starts_with(&key))
            .map(|(_, s)| *s)
            .collect();
        let anims = resolve_actor_combat_anims(arc, &mut anim_cache, actor.anim_set_sno);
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
    fn owner_keys_drop_variant_letters() {
        assert_eq!(power_owner_key("SkeletonKing"), "skeletonking");
        assert_eq!(power_owner_key("ZombieSkinny_A"), "zombieskinny");
        assert_eq!(power_owner_key("FallenShaman_A_01"), "fallenshaman");
        assert!(is_power_copy("Uber_SkeletonKing_Whirlwind"));
        assert!(!is_power_copy("SkeletonKing_Whirlwind"));
    }
}
