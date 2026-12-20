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

    /// Indices (into the pack's monster archetypes) of the monsters placed in `id`.
    pub fn allowed_monsters(&self, id: &str) -> Vec<usize> {
        self.monsters
            .get(id)
            .map(|v| {
                v.iter()
                    .filter_map(|m| self.monster_index.get(m).copied())
                    .collect()
            })
            .unwrap_or_default()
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
    fn switching_act_releases_previous_directory() {
        install(AreaDirectory::default());
        let old = std::rc::Rc::downgrade(&dir());
        install(AreaDirectory::default());
        assert!(old.upgrade().is_none());
    }
}
