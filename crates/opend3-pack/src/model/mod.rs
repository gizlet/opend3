//! Data model derived from game data alone (no per-area / per-act tables).
//!
//! The client data does not contain the server's world layouts, so areas are reconstructed
//! from what the client does ship:
//! - `Act` waypoint tables name every story `(World, LevelArea)` pair of an act;
//! - `Worlds` records reference the area's weather, ambience and reverb;
//! - `Scene` names carry a tileset family, grid coordinates (`_E08_S14`) or cardinal exits;
//! - `Scene` NavMesh borders tell which sides of a tile actually connect;
//! - `MarkerSet` portal markers name their destination world, level area and start location.
//!
//! [`DataModel`] indexes all of it once and resolves each level area to an [`AreaPlan`].

pub mod actors;
pub mod content;
pub mod coverage;
pub mod graph;
pub mod items;
pub mod powers;
pub mod quests;
pub mod resolve;
pub mod scenes;
pub mod story;

use std::collections::{BTreeMap, HashMap};

use opend3_formats::act::Act;
use opend3_formats::casc::CascArchive;
use opend3_formats::stringlist::StringList;
use opend3_formats::world_data::{LevelAreaRecord, WorldRecord};
use opend3_formats::SnoGroup;

pub use resolve::{AreaLayoutKind, AreaPlan, PlanTile, ThemeMatch};
pub use scenes::{PortalMarker, SceneEntry, SceneIndex, StartMarker};

/// `StringList` holding level-area display names keyed by lower-case `LevelArea` name.
pub const LEVEL_AREA_NAMES_SNO: i32 = 52014;

/// One act: its story quests and the level areas its waypoints reach.
#[derive(Clone, Debug)]
pub struct ActInfo {
    pub sno: i32,
    pub name: String,
    /// 1-based act number (`A1`..`A5`), `0` for non-story acts.
    pub number: u8,
    pub quests: Vec<i32>,
    pub areas: Vec<(i32, i32)>,
}

/// Everything the packer needs to know about the game's worlds, built from data.
pub struct DataModel {
    pub acts: Vec<ActInfo>,
    pub scenes: SceneIndex,
    pub worlds: HashMap<i32, WorldRecord>,
    pub level_areas: HashMap<i32, LevelAreaRecord>,
    pub area_titles: HashMap<String, String>,
    names: HashMap<i32, (i32, String)>,
    pub(crate) idf: HashMap<String, f32>,
}

impl DataModel {
    pub fn build(arc: &CascArchive) -> Self {
        let mut names = HashMap::new();
        for e in arc.all_toc_entries() {
            names.insert(e.sno_id, (e.group, e.name.clone()));
        }
        let mut acts = Vec::new();
        for e in arc.all_in_group(SnoGroup::Act as i32) {
            let number = act_number(&e.name);
            if number == 0 {
                continue;
            }
            let Ok(raw) = arc.read_sno(e.sno_id) else {
                continue;
            };
            let Ok(act) = Act::parse(&raw) else {
                continue;
            };
            acts.push(ActInfo {
                sno: e.sno_id,
                name: e.name.clone(),
                number,
                quests: act.quests.clone(),
                areas: act.areas(),
            });
        }
        acts.sort_by_key(|a| a.number);

        let mut worlds = HashMap::new();
        for act in &acts {
            for &(w, _) in &act.areas {
                if worlds.contains_key(&w) {
                    continue;
                }
                if let Ok(rec) = arc.read_sno(w).and_then(|b| WorldRecord::parse(&b)) {
                    worlds.insert(w, rec);
                }
            }
        }
        let scenes = SceneIndex::build(arc);
        for p in scenes.portals() {
            if let std::collections::hash_map::Entry::Vacant(slot) = worlds.entry(p.dest_world) {
                if let Ok(rec) = arc
                    .read_sno(p.dest_world)
                    .and_then(|b| WorldRecord::parse(&b))
                {
                    slot.insert(rec);
                }
            }
        }
        let area_titles = arc
            .read_sno(LEVEL_AREA_NAMES_SNO)
            .ok()
            .and_then(|b| StringList::parse(&b).ok())
            .map(|sl| sl.to_map())
            .unwrap_or_default();
        let mut model = Self {
            acts,
            scenes,
            worlds,
            area_titles,
            names,
            level_areas: HashMap::new(),
            idf: HashMap::new(),
        };
        for e in arc.all_in_group(SnoGroup::LevelArea as i32) {
            if let Ok(rec) = arc
                .read_sno(e.sno_id)
                .and_then(|b| LevelAreaRecord::parse(&b))
            {
                model.level_areas.insert(e.sno_id, rec);
            }
        }
        model.idf = model.token_idf();
        model
    }

    /// Start-location ids that portals into `la` (or into `world`, when they name no level
    /// area) expect to find in it.
    pub fn expected_starts(&self, world: i32, la: i32) -> Vec<i32> {
        let mut out: Vec<i32> = self
            .scenes
            .portals()
            .filter(|p| {
                p.dest_start_id >= 0
                    && (p.dest_level_area == la
                        || (p.dest_level_area <= 0 && p.dest_world == world))
            })
            .map(|p| p.dest_start_id)
            .collect();
        out.sort_unstable();
        out.dedup();
        // Start locations no scene holds are spawned by the server: they cannot guide us.
        out.retain(|id| self.scenes.start_ids().contains(id));
        out
    }

    /// `Some(true)` when the plan's scenes hold a start location a portal into the area
    /// targets, `Some(false)` when they do not, `None` when no portal targets the area.
    pub fn verify_plan(&self, plan: &AreaPlan) -> Option<bool> {
        let expected = self.expected_starts(plan.world_sno, plan.level_area_sno);
        if expected.is_empty() {
            return None;
        }
        let pool: Vec<i32> = match plan.kind {
            AreaLayoutKind::Grid | AreaLayoutKind::Single => {
                plan.tiles.iter().map(|t| t.scene_sno).collect()
            }
            AreaLayoutKind::Stitched { .. } => self
                .scenes
                .theme(&plan.theme.family)
                .iter()
                .map(|s| s.sno)
                .collect(),
        };
        Some(pool.iter().any(|&sno| {
            self.scenes
                .get(sno)
                .is_some_and(|s| s.starts.iter().any(|st| expected.contains(&st.id)))
        }))
    }

    pub fn name(&self, sno: i32) -> Option<&str> {
        self.names.get(&sno).map(|(_, n)| n.as_str())
    }

    pub fn group_of(&self, sno: i32) -> Option<i32> {
        self.names.get(&sno).map(|(g, _)| *g)
    }

    /// Display title of a level area (localized when the archive's locale has it).
    pub fn area_title(&self, la: i32) -> String {
        let key = self.name(la).unwrap_or_default().to_ascii_lowercase();
        self.area_titles
            .get(&key)
            .cloned()
            .unwrap_or_else(|| self.name(la).unwrap_or("?").to_string())
    }

    /// Every `(World, LevelArea)` of an act: its waypoint areas plus areas reachable from
    /// them through portal markers whose destination level area belongs to the act.
    pub fn act_areas(&self, act: &ActInfo) -> Vec<(i32, i32)> {
        let mut out: Vec<(i32, i32)> = act.areas.clone();
        let prefix = format!("a{}_", act.number);
        let x1 = act.number == 5;
        let mut by_la: BTreeMap<i32, i32> = BTreeMap::new();
        for p in self.scenes.portals() {
            if p.dest_level_area <= 0 || p.dest_world <= 0 {
                continue;
            }
            let Some(name) = self.name(p.dest_level_area) else {
                continue;
            };
            let low = name.to_ascii_lowercase();
            if low.starts_with(&prefix) || (x1 && low.starts_with("x1_")) {
                by_la.entry(p.dest_level_area).or_insert(p.dest_world);
            }
        }
        for (la, w) in by_la {
            if !out.iter().any(|&(_, l)| l == la) {
                out.push((w, la));
            }
        }
        out
    }

    /// Text signals describing a `(World, LevelArea)`: names of the area, world, weather,
    /// ambience and reverb, each with a weight.
    pub fn area_signals(&self, world: i32, la: i32) -> Vec<(String, f32)> {
        let mut sig = Vec::new();
        if let Some(n) = self.name(la) {
            sig.push((n.to_string(), 3.0));
        }
        if let Some(n) = self.name(world) {
            sig.push((n.to_string(), 2.0));
        }
        if let Some(w) = self.worlds.get(&world) {
            for s in [w.weather_sno, w.ambient_sno, w.reverb_sno] {
                if let Some(n) = self.name(s) {
                    sig.push((n.to_string(), 1.0));
                }
            }
        }
        sig
    }
}

/// `A1`..`A5` → 1..5; anything else (OpenWorld, WeeklyChallenge, test data) → 0.
pub fn act_number(name: &str) -> u8 {
    let b = name.as_bytes();
    if b.len() == 2 && (b[0] == b'A' || b[0] == b'a') && (b'1'..=b'5').contains(&b[1]) {
        b[1] - b'0'
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn act_numbers() {
        assert_eq!(act_number("A1"), 1);
        assert_eq!(act_number("A5"), 5);
        assert_eq!(act_number("OpenWorld"), 0);
        assert_eq!(act_number("Axe Bad Data"), 0);
    }
}
