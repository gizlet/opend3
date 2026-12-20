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
        _ => return None,
    })
}

impl AreaDirectory {
    pub fn from_pack(pack: &PackRuntime) -> Self {
        let mut dir = Self {
            nodes: pack.catalog.world_nodes(),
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

    pub fn skills(&self, monster_id: &str) -> &[MonsterSkill] {
        self.skills.get(monster_id).map_or(&[], Vec::as_slice)
    }

    /// Where a new game begins: the first act's hub, else the first area.
    pub fn start_area(&self) -> Option<&str> {
        let min_act = self.nodes.iter().map(|n| n.act).min()?;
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

static DIRECTORY: std::sync::OnceLock<AreaDirectory> = std::sync::OnceLock::new();

/// Install the directory for this run (first call wins).
pub fn install(dir: AreaDirectory) {
    let _ = DIRECTORY.set(dir);
}

/// The installed directory (empty before [`install`]).
pub fn dir() -> &'static AreaDirectory {
    static EMPTY: std::sync::OnceLock<AreaDirectory> = std::sync::OnceLock::new();
    DIRECTORY
        .get()
        .unwrap_or_else(|| EMPTY.get_or_init(AreaDirectory::default))
}
