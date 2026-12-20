//! Monsters placed in an act's areas, resolved from scene markers and `Encounter` tables, with
//! their render/animation data and the powers linked to them.
//!
//! A `Monster` can specify eight sparse power slots. Some creatures have none. Keep
//! explicit references first and supplement them with the actor's named power family.

use std::collections::{BTreeSet, HashMap};

use opend3_formats::actor::{Actor, ScalarTag};
use opend3_formats::animset::AnimSet;
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::Marker;
use opend3_formats::monster::{Monster, EXPECTED_MONSTER_VERSION};
use opend3_formats::world_data::EncounterRecord;
use opend3_formats::{read_i32, SnoGroup};

use super::{AreaLayoutKind, AreaPlan, DataModel};
use crate::anim::{
    ANIM_ATTACK1, ANIM_ATTACK2, ANIM_DEATH, ANIM_IDLE, ANIM_RUN, ANIM_SLOT_COUNT, ANIM_WHIRLWIND,
};
use crate::preset::resolve_actor_combat_anims;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FixedSpawn {
    pub actor_sno: i32,
    /// Spawner limits describe a configured wave. Activation is still inferred.
    pub count: Option<u32>,
    pub from_spawner: bool,
}

#[derive(Default)]
struct SpawnTags {
    gizmo: Option<i32>,
    target: Option<i32>,
    limits: [Option<i32>; 2],
    batch: Option<i32>,
}

impl SpawnTags {
    // The actor defaults and the placement overrides use separate tag IDs.
    // A wrong type or duplicate must not masquerade as an absent override.
    fn read(tags: &[ScalarTag], marker: bool) -> Option<Self> {
        let mut out = Self::default();
        for &(ty, key, raw) in tags {
            let value = raw as i32;
            let (field, expected) = match (marker, key) {
                (false, 0x10301) => (&mut out.gizmo, 0),
                (false, 0x1ff30) | (true, 0x82010) => (&mut out.target, 2),
                (false, 0x10035) | (true, 0x82004) => (&mut out.limits[0], 0),
                (false, 0x1003e) | (true, 0x82005) => (&mut out.limits[1], 0),
                (false, 0x10039) | (true, 0x82006) => (&mut out.batch, 0),
                // A Monster or Encounter override could change the target or
                // its stats. Only the explicit unset sentinel is harmless.
                (false, 0x1ff34 | 0x1ff35) | (true, 0x82013 | 0x82014)
                    if (ty, value) != (2, -1) =>
                {
                    return None
                }
                _ => continue,
            };
            if ty != expected || field.replace(value).is_some() {
                return None;
            }
        }
        Some(out)
    }

    fn count(&self, placement: &Self) -> Option<u32> {
        // Both limits follow the independently numbered Max1..Max4 variants.
        // They can also differ, be open-ended or be overridden individually.
        // Do not mix two scopes or multiply by the per-batch setting.
        let [left, right] = match placement.limits {
            [None, None] => self.limits,
            pair => pair,
        };
        let n = left?;
        if n <= 0
            || n != right?
            || placement
                .batch
                .or(self.batch)
                .is_some_and(|v| v <= 0 || v > n)
        {
            return None;
        }
        Some(n as u32)
    }
}

/// Resolve one fixed placement. Callers must still apply the combat checks
/// to every member before binding the group. Never follow a chain of spawns.
pub(super) fn fixed_spawn(
    arc: &CascArchive,
    model: &DataModel,
    marker: &Marker,
) -> Option<FixedSpawn> {
    resolve_spawn(marker, |sno, group| {
        if sno <= 0 || model.group_of(sno) != Some(group as i32) {
            return None;
        }
        arc.read_sno(sno).ok()
    })
}

fn resolve_spawn(
    marker: &Marker,
    read: impl Fn(i32, SnoGroup) -> Option<Vec<u8>>,
) -> Option<FixedSpawn> {
    const SPAWNER: i32 = 28;
    if marker.marker_type != 0 || marker.sno_group != SnoGroup::Actor as i32 {
        return None;
    }
    let load_actor = |id| {
        let (actor, tags) = Actor::parse_with_tags(&read(id, SnoGroup::Actor)?).ok()?;
        if actor.sno_id != id {
            return None;
        }
        Some((actor, SpawnTags::read(&tags, false)?))
    };
    let (source, defaults) = load_actor(marker.sno_id)?;
    let placement = SpawnTags::read(&marker.tags, true)?;
    let direct = |actor: &Actor, tags: &SpawnTags| {
        actor.is_monster()
            && actor.monster_sno > 0
            && tags.gizmo != Some(SPAWNER)
            && tags.target.is_none()
    };
    if direct(&source, &defaults)
        && !marker
            .tags
            .iter()
            .any(|t| (0x82000..0x82100).contains(&t.1))
    {
        return Some(FixedSpawn {
            actor_sno: source.sno_id,
            count: Some(1),
            from_spawner: false,
        });
    }
    if !source.is_gizmo() || source.monster_sno != -1 || defaults.gizmo != Some(SPAWNER) {
        return None;
    }
    let base = defaults.target.filter(|&id| id > 0)?;
    let actor_sno = placement.target.unwrap_or(base);
    let (target, tags) = load_actor(actor_sno)?;
    if !direct(&target, &tags) {
        return None;
    }
    let monster = Monster::parse(&read(target.monster_sno, SnoGroup::Monster)?).ok()?;
    if monster.version != EXPECTED_MONSTER_VERSION
        || monster.sno_id != target.monster_sno
        || monster.actor_sno != actor_sno
    {
        return None;
    }
    Some(FixedSpawn {
        actor_sno,
        count: defaults.count(&placement),
        from_spawner: true,
    })
}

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

    fn spawn_record(id: i32, group: SnoGroup) -> Option<Vec<u8>> {
        use opend3_formats::actor::{actor_type, EXPECTED_ACTOR_VERSION};
        let mut b = vec![0u8; 0xb8];
        b[..4].copy_from_slice(&opend3_formats::SNO_MAGIC.to_le_bytes());
        b[0x10..0x14].copy_from_slice(&id.to_le_bytes());
        match (id, group) {
            (1..=3, SnoGroup::Actor) => {
                b[4..8].copy_from_slice(&EXPECTED_ACTOR_VERSION.to_le_bytes());
                let (kind, monster, tags): (_, _, &[ScalarTag]) = if id == 1 {
                    (
                        actor_type::GIZMO,
                        -1,
                        &[
                            (0, 0x10301, 28),
                            (2, 0x1ff30, 2),
                            (0, 0x10035, 3),
                            (0, 0x1003e, 3),
                        ],
                    )
                } else {
                    (actor_type::MONSTER, id + 10, &[])
                };
                b[0x20..0x24].copy_from_slice(&kind.to_le_bytes());
                b[0x7c..0x80].copy_from_slice(&monster.to_le_bytes());
                b[0x68] = 0xa8;
                b[0x6c] = (4 + tags.len() * 12) as u8;
                b.extend((tags.len() as u32).to_le_bytes());
                for (ty, key, value) in tags {
                    b.extend(ty.to_le_bytes());
                    b.extend(key.to_le_bytes());
                    b.extend(value.to_le_bytes());
                }
            }
            (12 | 13, SnoGroup::Monster) => {
                b[4..8].copy_from_slice(&EXPECTED_MONSTER_VERSION.to_le_bytes());
                b[0x20..0x24].copy_from_slice(&(id - 10).to_le_bytes());
            }
            _ => return None,
        }
        Some(b)
    }

    #[test]
    fn fixed_spawns_require_one_typed_reciprocal_monster() {
        let mut marker = Marker {
            name: String::new(),
            marker_type: 0,
            quat_xyzw: [0.; 4],
            pos: [0.; 3],
            sno_group: SnoGroup::Actor as i32,
            sno_id: 2,
            scale: 1.,
            tags: vec![],
        };
        let resolve = |m: &Marker| resolve_spawn(m, spawn_record);
        assert_eq!(
            resolve(&marker),
            Some(FixedSpawn {
                actor_sno: 2,
                count: Some(1),
                from_spawner: false
            })
        );
        marker.sno_id = 1;
        assert_eq!(
            resolve(&marker),
            Some(FixedSpawn {
                actor_sno: 2,
                count: Some(3),
                from_spawner: true
            })
        );
        marker.tags = vec![
            (2, 0x82010, 3),
            (0, 0x82004, 4),
            (0, 0x82005, 4),
            (0, 0x82006, 2),
        ];
        assert_eq!(
            resolve(&marker),
            Some(FixedSpawn {
                actor_sno: 3,
                count: Some(4),
                from_spawner: true
            })
        );
        assert_eq!(
            resolve_spawn(&marker, |id, group| {
                let mut raw = spawn_record(id, group)?;
                if id == 13 {
                    raw[0x20] = 2;
                }
                Some(raw)
            }),
            None
        );
        for tags in [
            vec![(2, 0x82010, 1)],  // recursive
            vec![(2, 0x82010, 13)], // Monster instead of Actor
            vec![(2, 0x82010, u32::MAX)],
            vec![(0, 0x82010, 3)],
            vec![(2, 0x82010, 3), (2, 0x82010, 2)],
            vec![(2, 0x82013, 13)],
            vec![(2, 0x82014, 45)],
            vec![(1, 0x82004, 3)],
        ] {
            marker.tags = tags;
            assert_eq!(resolve(&marker), None);
        }
        marker.tags.clear();
        marker.marker_type = 10;
        assert_eq!(resolve(&marker), None);
    }

    #[test]
    fn fixed_limits_never_mix_defaults_and_placement_or_infer_one() {
        let defaults = SpawnTags::read(&[(0, 0x10035, 2), (0, 0x1003e, 2)], false).unwrap();
        for tags in [
            vec![(0, 0x82004, 2)],
            vec![(0, 0x82005, 2)],
            vec![(0, 0x82004, 2), (0, 0x82005, 3)],
            vec![(0, 0x82004, 0), (0, 0x82005, 0)],
            vec![(0, 0x82004, u32::MAX), (0, 0x82005, u32::MAX)],
            vec![(0, 0x82006, 3)],
        ] {
            assert_eq!(defaults.count(&SpawnTags::read(&tags, true).unwrap()), None);
        }
        assert_eq!(SpawnTags::default().count(&SpawnTags::default()), None);
        assert!(SpawnTags::read(&[(1, 0x10035, 2)], false).is_none());
        assert!(SpawnTags::read(&[(0, 0x1ff30, 3)], false).is_none());
        assert!(SpawnTags::read(&[(2, 0x1ff35, 40)], false).is_none());
    }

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
