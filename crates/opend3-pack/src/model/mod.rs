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
pub mod affix_groups;
mod aftermath;
pub mod casts;
pub mod content;
pub mod coverage;
pub mod graph;
pub mod hits;
pub mod items;
pub mod passives;
pub mod powers;
pub mod primary;
mod quest_cave;
mod quest_floor;
mod quest_grid;
pub mod quests;
pub mod resolve;
pub mod runes;
pub mod scenes;
pub mod story;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use opend3_formats::act::Act;
use opend3_formats::casc::CascArchive;
use opend3_formats::stringlist::StringList;
use opend3_formats::world_data::{LevelAreaRecord, WorldRecord};
use opend3_formats::SnoGroup;

pub use resolve::{AreaLayoutKind, AreaPlan, PlanTile, ThemeMatch};
pub use scenes::{PortalMarker, SceneEntry, SceneIndex, StartMarker};

/// `StringList` holding level-area display names keyed by lower-case `LevelArea` name.
pub const LEVEL_AREA_NAMES_SNO: i32 = 52014;

/// One act: its story quests and the areas identified by waypoints or quests.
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
    aftermaths: Vec<aftermath::Aftermath>,
    quest_caves: Vec<quest_cave::QuestCave>,
    quest_floors: BTreeMap<(i32, i32), quest_floor::QuestFloor>,
    pub scenes: SceneIndex,
    pub worlds: HashMap<i32, WorldRecord>,
    pub level_areas: HashMap<i32, LevelAreaRecord>,
    pub area_titles: HashMap<String, String>,
    /// Destinations inferred from quest context and the matching tile family.
    inferred_pairs: BTreeSet<(i32, i32)>,
    names: HashMap<i32, (i32, String)>,
    pub(crate) idf: HashMap<String, f32>,
}

impl DataModel {
    pub fn build(arc: &CascArchive) -> Self {
        let mut names = HashMap::new();
        for e in arc.all_toc_entries() {
            names.insert(e.sno_id, (e.group, e.name.clone()));
        }
        let scenes = SceneIndex::build(arc);
        let mut inferred_pairs = BTreeSet::new();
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
            // Scripted interiors may have a quest destination but no waypoint or
            // inbound portal. Prefer exact names and flag contextual joins as inferred.
            let mut areas = act.areas();
            for q in act.quests.iter().filter_map(|q| quests::decode(arc, *q)) {
                let quest_worlds: BTreeSet<_> = q
                    .chain()
                    .into_iter()
                    .flat_map(|step| &step.sets)
                    .flat_map(|set| &set.objectives)
                    .filter(|o| {
                        o.kind == quests::objective_type::ENTER_WORLD
                            && o.group1 == SnoGroup::Worlds as i32
                            && o.sno1 > 0
                    })
                    .map(|o| o.sno1)
                    .collect();
                for o in q
                    .steps
                    .iter()
                    .flat_map(|s| &s.sets)
                    .flat_map(|set| &set.objectives)
                {
                    let Some(entry) = arc.toc_entry(o.sno1) else {
                        continue;
                    };
                    if o.sno1 <= 0 || entry.group != o.group1 {
                        continue;
                    }
                    let pair = quest_destination(
                        number,
                        o.kind,
                        entry.group,
                        o.sno1,
                        &entry.name,
                        |g, n| arc.find_sno(g as i32, n),
                    );
                    let inferred = pair.is_none();
                    let pair = pair.or_else(|| {
                        use quests::objective_type::{ENTER_LEVEL_AREA, ENTER_WORLD};
                        let family = |key: &str| {
                            scenes
                                .family(key)
                                .iter()
                                .any(|s| !s.variant && s.buildable())
                        };
                        match o.kind {
                            ENTER_WORLD if o.group1 == SnoGroup::Worlds as i32 => {
                                // A numbered instance may use an unnumbered LevelArea.
                                // Require the whole stem to be a usable, original scene family.
                                let base = numbered_world_base(&entry.name)?;
                                if !family(&base.to_ascii_lowercase()) {
                                    return None;
                                }
                                Some((o.sno1, arc.find_sno(SnoGroup::LevelArea as i32, base)?))
                            }
                            ENTER_LEVEL_AREA
                                if o.group1 == SnoGroup::LevelArea as i32
                                    && quest_worlds.len() == 1 =>
                            {
                                let w = *quest_worlds.first()?;
                                let world = arc
                                    .toc_entry(w)
                                    .filter(|e| e.group == SnoGroup::Worlds as i32)?;
                                let base = quest_sector(&entry.name, &world.name)?;
                                let area = arc
                                    .read_sno(o.sno1)
                                    .and_then(|raw| LevelAreaRecord::parse(&raw))
                                    .ok()?;
                                let parent = arc.sno_name(area.parent_sno)?;
                                if !parent.eq_ignore_ascii_case(&format!("{base}_Master"))
                                    || !family(&base.to_ascii_lowercase())
                                {
                                    return None;
                                }
                                Some((w, o.sno1))
                            }
                            _ => None,
                        }
                    });
                    if let Some((w, la)) =
                        pair.filter(|(_, la)| !areas.iter().any(|(_, l)| l == la))
                    {
                        if inferred {
                            inferred_pairs.insert((w, la));
                        }
                        areas.push((w, la));
                    }
                }
            }
            acts.push(ActInfo {
                sno: e.sno_id,
                name: e.name.clone(),
                number,
                quests: act.quests.clone(),
                areas,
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
            inferred_pairs,
            quest_floors: BTreeMap::new(),
            aftermaths: vec![],
            quest_caves: vec![],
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
        model.quest_floors = quest_floor::discover(arc, &model);
        model.aftermaths = aftermath::discover(arc, &model);
        model.quest_caves = quest_cave::discover(arc, &model);
        model
    }

    /// Start locations are local to a world, even when portals reuse a level area ID.
    /// The scene index already excludes ambiguous world-only destinations.
    pub fn expected_starts(&self, world: i32, la: i32) -> Vec<i32> {
        let mut out: Vec<i32> = self
            .scenes
            .portals()
            .filter(|p| {
                p.dest_start_id >= 0
                    && p.dest_world == world
                    && (p.dest_level_area == la || p.dest_level_area <= 0)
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

    /// Waypoint and quest pairs plus portal destinations whose level area belongs to the act.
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

fn numbered_world_base(name: &str) -> Option<&str> {
    let (base, n) = name.rsplit_once('_')?;
    (base.contains('_') && n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit())).then_some(base)
}

/// Only a single-letter sector of the quest's sole world qualifies. A second
/// check at the call site requires its master record and the exact scene family.
fn quest_sector<'a>(area: &'a str, world: &str) -> Option<&'a str> {
    let (base, sector) = area.rsplit_once('_')?;
    let stem = numbered_world_base(world)?;
    (sector.len() == 1
        && sector.as_bytes()[0].is_ascii_alphabetic()
        && (base.eq_ignore_ascii_case(stem) || format!("{base}s").eq_ignore_ascii_case(stem)))
    .then_some(base)
}

/// A quest may name either side of the pair. Preserve every token except an
/// optional act prefix or a single separator immediately after the act number.
fn quest_destination(
    act: u8,
    kind: i32,
    group: i32,
    id: i32,
    name: &str,
    lookup: impl Fn(SnoGroup, &str) -> Option<i32>,
) -> Option<(i32, i32)> {
    use quests::objective_type::{ENTER_LEVEL_AREA, ENTER_WORLD};
    match kind {
        ENTER_WORLD if group == SnoGroup::Worlds as i32 => {
            let area = lookup(SnoGroup::LevelArea, name)
                .or_else(|| lookup(SnoGroup::LevelArea, &format!("A{act}_{name}")))
                .or_else(|| {
                    let prefix = name.get(..2)?;
                    let tail = name.get(2..)?;
                    if act_number(prefix) != act || !tail.as_bytes().first()?.is_ascii_alphabetic()
                    {
                        return None;
                    }
                    lookup(SnoGroup::LevelArea, &format!("A{act}_{tail}"))
                })?;
            Some((id, area))
        }
        ENTER_LEVEL_AREA if group == SnoGroup::LevelArea as i32 => {
            let world = lookup(SnoGroup::Worlds, name).or_else(|| {
                let (prefix, rest) = name.split_once('_')?;
                if act_number(prefix) != act || rest.is_empty() {
                    return None;
                }
                lookup(SnoGroup::Worlds, rest).or_else(|| {
                    if !rest.as_bytes().first()?.is_ascii_alphabetic() {
                        return None;
                    }
                    lookup(SnoGroup::Worlds, &format!("{prefix}{rest}"))
                })
            })?;
            Some((world, id))
        }
        _ => None,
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
    fn quest_destinations_require_a_typed_exact_counterpart() {
        use quests::objective_type::{ENTER_LEVEL_AREA, ENTER_WORLD};
        let lookup = |group, name: &str| match (group, name) {
            (SnoGroup::Worlds, "Tower_02") => Some(10),
            (SnoGroup::LevelArea, "A3_Tower_02") => Some(20),
            (SnoGroup::Worlds, "A3Hall_01") => Some(11),
            (SnoGroup::LevelArea, "A3_Hall_01") => Some(21),
            _ => None,
        };
        let area = |name| quest_destination(3, ENTER_LEVEL_AREA, 22, 20, name, lookup);
        assert_eq!(area("A3_Tower_02"), Some((10, 20)));
        assert_eq!(area("A2_Tower_02"), None);
        assert_eq!(
            quest_destination(3, ENTER_WORLD, 48, 11, "a3Hall_01", lookup),
            Some((11, 21))
        );
        assert_eq!(
            quest_destination(3, ENTER_LEVEL_AREA, 22, 21, "A3_Hall_01", lookup),
            Some((11, 21))
        );
        assert_eq!(
            quest_destination(3, ENTER_WORLD, 48, 11, "a2Hall_01", lookup),
            None
        );
        assert_eq!(
            quest_destination(3, ENTER_WORLD, 48, 11, "a30Hall_01", lookup),
            None
        );
        assert_eq!(area("A3_Tower_02_Annex"), None);
        assert_eq!(area("A3_Tower"), None);
        assert_eq!(
            quest_destination(3, ENTER_WORLD, 48, 10, "Tower_02", lookup),
            Some((10, 20))
        );
        assert_eq!(
            quest_destination(3, ENTER_WORLD, 22, 10, "Tower_02", lookup),
            None
        );
    }

    #[test]
    fn numbered_instances_and_lettered_sectors_require_the_full_stem() {
        assert_eq!(numbered_world_base("x1_Vault_02"), Some("x1_Vault"));
        assert_eq!(numbered_world_base("x1_Vault_2x"), None);
        assert_eq!(quest_sector("A3_Field_B", "A3_Fields_02"), Some("A3_Field"));
        assert_eq!(quest_sector("A3_Field_B", "A4_Fields_02"), None);
        assert_eq!(quest_sector("A3_Field_Hub", "A3_Fields_02"), None);
    }

    #[test]
    fn act_numbers() {
        assert_eq!(act_number("A1"), 1);
        assert_eq!(act_number("A5"), 5);
        assert_eq!(act_number("OpenWorld"), 0);
        assert_eq!(act_number("Axe Bad Data"), 0);
    }
}
