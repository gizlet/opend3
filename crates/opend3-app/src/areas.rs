//! Per-area facts the runtime needs, read from the pack (world nodes, area content and
//! monster skills). The runtime never branches on an area id.

use std::collections::HashMap;

use opend3_pack::{PackRuntime, PackedBossDef, PackedWorldNode};
use opend3_sim::combat::{MonsterSkill, SkillKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AreaFlags {
    /// No combat: towns, inns, houses.
    pub safe: bool,
    /// Open outdoor map.
    pub outdoor: bool,
    /// Generated dungeon level.
    pub dungeon: bool,
    /// Act hub.
    pub hub: bool,
}

#[derive(Default)]
pub struct AreaDirectory {
    pub nodes: Vec<PackedWorldNode>,
    pub monster_types: std::collections::BTreeMap<String, i32>,
    monsters: HashMap<String, Vec<String>>,
    weights: HashMap<String, Vec<f32>>,
    seeds: std::cell::RefCell<HashMap<String, u64>>,
    bosses: HashMap<String, Vec<String>>,
    skills: HashMap<String, Vec<MonsterSkill>>,
    monster_index: HashMap<String, usize>,
}

fn skill_kind(v: u8) -> Option<SkillKind> {
    Some(match v {
        0 => SkillKind::Burst,
        1 => SkillKind::Summon,
        2 => SkillKind::Movement,
        3 => SkillKind::Hazard,
        4 => SkillKind::Volley,
        5 => SkillKind::Buff,
        6 => SkillKind::DeathBurst,
        7 => SkillKind::Basic,
        _ => return None,
    })
}

impl AreaDirectory {
    pub fn from_pack(pack: &PackRuntime) -> Self {
        let mut dir = Self {
            nodes: pack.catalog.world_nodes(),
            monster_types: pack.catalog.monster_types(),
            ..Self::default()
        };
        for a in pack.catalog.area_content() {
            dir.weights.insert(a.area_id.clone(), a.weights);
            dir.monsters.insert(a.area_id.clone(), a.monsters);
            dir.bosses.insert(a.area_id, a.bosses);
        }
        for m in pack.catalog.monster_skills() {
            let skills = m
                .skills
                .iter()
                .filter_map(|s| {
                    Some(MonsterSkill {
                        kind: skill_kind(s.kind)?,
                        params: s.params,
                        range: s.range,
                        cooldown: s.cooldown,
                    })
                })
                .collect();
            dir.skills.insert(m.id, skills);
        }
        for (i, m) in pack.world.monsters().iter().enumerate() {
            dir.monster_index.insert(m.id.clone(), i);
        }
        dir
    }

    pub fn node(&self, id: &str) -> Option<&PackedWorldNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn flags(&self, id: &str) -> AreaFlags {
        self.node(id)
            .map_or_else(AreaFlags::default, |n| AreaFlags {
                safe: n.is_town,
                outdoor: n.is_outdoor,
                dungeon: n.is_drlg,
                hub: n.is_hub,
            })
    }

    pub fn set_seed(&self, id: &str, seed: Option<u64>) {
        if let Some(seed) = seed {
            self.seeds.borrow_mut().insert(id.to_owned(), seed);
        } else {
            self.seeds.borrow_mut().remove(id);
        }
    }

    /// Select a small set to upload. The full pool stays on disk. Generating
    /// the same set for the GPU and simulation also avoids invisible enemies.
    pub fn allowed_monsters(&self, id: &str, source: &str) -> Vec<usize> {
        // An empty area's fallback may borrow placement weights. The seed
        // belongs to the destination, independent of earlier map visits.
        let Some(ids) = self.monsters.get(source) else {
            return Vec::new();
        };
        let weights = self.weights.get(source).map_or(&[][..], Vec::as_slice);
        let choices: Vec<_> = ids
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                Some((
                    *self.monster_index.get(m)?,
                    weights.get(i).copied().unwrap_or(1.),
                ))
            })
            .collect();
        let seed = self
            .seeds
            .borrow()
            .get(id)
            .copied()
            .or_else(|| self.node(id).map(|n| n.seed))
            .unwrap_or(0);
        let state = id.bytes().fold(0xcbf29ce484222325u64 ^ seed, |s, b| {
            (s ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        select_pool(choices, state)
    }

    /// The first boss staged in `id`.
    pub fn boss<'a>(&self, all: &'a [PackedBossDef], id: &str) -> Option<&'a PackedBossDef> {
        let wanted = self.bosses.get(id)?;
        wanted.iter().find_map(|b| all.iter().find(|x| &x.id == b))
    }

    pub fn loadouts(&self, pack: &PackRuntime) -> Vec<Vec<MonsterSkill>> {
        pack.world
            .monsters()
            .iter()
            .map(|m| self.skills(&m.id).to_vec())
            .collect()
    }

    pub fn skills(&self, monster_id: &str) -> &[MonsterSkill] {
        self.skills.get(monster_id).map_or(&[], Vec::as_slice)
    }

    /// Where a new game begins: the first act's hub, else the first area.
    pub fn start_area(&self) -> Option<&str> {
        self.hub(self.nodes.iter().map(|n| n.act).min()?)
    }

    pub fn hub(&self, min_act: u8) -> Option<&str> {
        self.nodes
            .iter()
            .filter(|n| n.act == min_act)
            .find(|n| n.is_hub)
            .or_else(|| self.nodes.iter().find(|n| n.act == min_act))
            .map(|n| n.id.as_str())
    }

    /// Area ids in world-map order (for debug cycling).
    pub fn ids(&self) -> Vec<&str> {
        self.nodes.iter().map(|n| n.id.as_str()).collect()
    }
}

/// Weighted sampling without replacement keeps up to five resident types.
/// A small cumulative table approximates their weights for uniform index draws
/// in the simulation. Unweighted legacy packs retain their original order.
pub(crate) const RESIDENT: usize = 5;

fn select_pool(mut choices: Vec<(usize, f32)>, mut state: u64) -> Vec<usize> {
    choices.retain(|(_, w)| w.is_finite() && *w > 0.);
    state = state.max(1);
    let mut active = Vec::new();
    if choices.len() <= RESIDENT {
        active = choices;
    } else {
        for _ in 0..RESIDENT {
            let total: f64 = choices.iter().map(|(_, w)| f64::from(*w)).sum();
            let mut target = f64::from(opend3_sim::items::next_rand_f32(&mut state)) * total;
            let index = choices
                .iter()
                .position(|(_, w)| {
                    target -= f64::from(*w);
                    target < 0.
                })
                .unwrap_or(choices.len() - 1);
            active.push(choices.swap_remove(index));
        }
    }
    if active.windows(2).all(|p| p[0].1 == p[1].1) {
        return active.into_iter().map(|(i, _)| i).collect();
    }
    let total: f64 = active.iter().map(|(_, w)| f64::from(*w)).sum();
    let mut slots = Vec::with_capacity(256);
    for (idx, w) in active {
        let n = (f64::from(w) * 256. / total).round().max(1.) as usize;
        slots.extend(std::iter::repeat_n(idx, n));
    }
    slots
}

// Gameplay and the UI share a directory on the world thread. A reader can keep
// its snapshot across a transition without pinning older acts for the process.
thread_local! {
    static DIRECTORY: std::cell::RefCell<std::rc::Rc<AreaDirectory>> = Default::default();
}

pub fn install(dir: AreaDirectory) {
    DIRECTORY.with(|d| d.replace(std::rc::Rc::new(dir)));
}

pub fn dir() -> std::rc::Rc<AreaDirectory> {
    DIRECTORY.with(|d| d.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_pool_is_reproducible_and_has_a_bounded_resident_set() {
        let picks = select_pool(vec![(7, 1.), (3, 3.), (8, 0.)], 1);
        assert_eq!(picks.iter().filter(|&&i| i == 3).count(), 192);
        assert_eq!(picks.iter().filter(|&&i| i == 7).count(), 64);
        assert!(!picks.contains(&8));
        let sample = |seed| select_pool((0..15).map(|i| (i, 1.)).collect(), seed);
        assert_eq!(sample(4), sample(4));
        let mut distinct = std::collections::BTreeSet::new();
        for i in 1..100 {
            let draw = sample(i);
            assert_eq!(draw.len(), 5);
            distinct.extend(draw);
        }
        assert_eq!(distinct.len(), 15);
        assert_eq!(select_pool(vec![(2, 1.), (1, 1.)], 0), vec![2, 1]);
    }

    #[test]
    fn borrowed_pool_uses_the_destination_seed_and_never_an_unrelated_kind() {
        let mut d = AreaDirectory::default();
        let ids: Vec<_> = (0..18).map(|i| format!("actor{i}")).collect();
        d.monster_index = ids.iter().cloned().zip(0..).collect();
        d.monsters.insert("source".into(), ids[3..].to_vec());
        d.set_seed("destination", Some(12));
        let pool = || d.allowed_monsters("destination", "source");
        let original = pool();
        assert_eq!(original.len(), 5);
        assert!(original.iter().all(|&i| i >= 3));
        d.set_seed("source", Some(456));
        assert_eq!(original, pool());
        d.set_seed("destination", Some(19));
        assert_ne!(original, pool());
        assert!(d.allowed_monsters("destination", "unknown").is_empty());
    }

    #[test]
    fn switching_act_releases_previous_directory() {
        install(AreaDirectory::default());
        let old = std::rc::Rc::downgrade(&dir());
        install(AreaDirectory::default());
        assert!(old.upgrade().is_none());
    }
}
