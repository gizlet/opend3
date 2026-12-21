//! Index of every `Scene` in the archive: tileset family, grid coordinates, exits,
//! walkability, and the portal / start-location markers placed in it.

use opend3_sim::drlg::TileConnectivity;
use std::collections::{HashMap, HashSet};

use opend3_formats::actor::Actor;
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::{
    MarkerSet, TAG_DEST_LEVEL_AREA, TAG_DEST_START_ID, TAG_DEST_WORLD, TAG_QUEST_RANGE,
    TAG_START_LOCATION_ID,
};
use opend3_formats::scene::{parse_grid_coords, Scene};
use opend3_formats::world_data::{classify_scene_role, parse_scene_exit_mask, SceneRole};
use opend3_formats::{SnoGroup, NAV_CELL_SIZE};

/// Marker type of an `Actor` placement inside a `MarkerSet`.
const MARKER_ACTOR: i32 = 0;
/// Marker type of an `Encounter` placement inside a `MarkerSet`.
const MARKER_ENCOUNTER: i32 = 10;

#[derive(Clone, Debug)]
pub struct PortalMarker {
    pub actor_sno: i32,
    pub pos: [f32; 3],
    pub dest_world: i32,
    pub dest_level_area: i32,
    pub dest_start_id: i32,
    pub quest_range: i32,
}

#[derive(Clone, Debug)]
pub struct StartMarker {
    pub actor_sno: i32,
    pub pos: [f32; 3],
    pub id: i32,
}

/// Actor or encounter placed in a scene (used for monster / NPC / gizmo discovery).
#[derive(Clone, Debug)]
pub struct ScenePlacement {
    pub sno: i32,
    pub is_encounter: bool,
    pub pos: [f32; 3],
    pub marker_set: i32,
}

#[derive(Clone, Debug)]
pub struct SceneEntry {
    pub sno: i32,
    pub name: String,
    /// Tileset family with variant prefixes removed, e.g. `trdun_cath`, `trout_tristram`.
    pub family: String,
    /// Seasonal / rift / test copy (`p76_`, `ls_`, `x1_lr_`, `_MB313`, ...).
    pub variant: bool,
    pub squares: (usize, usize),
    pub appearance_sno: i32,
    pub walkable: usize,
    /// Exits named in the scene (`NSEW`).
    pub name_exits: u8,
    /// Exits whose NavMesh border is actually walkable.
    pub nav_exits: u8,
    pub role: SceneRole,
    /// `(east, south)` grid coordinates for static grid tiles.
    pub grid: Option<(i32, i32)>,
    pub marker_sets: Vec<i32>,
    pub portals: Vec<PortalMarker>,
    pub starts: Vec<StartMarker>,
    pub placements: Vec<ScenePlacement>,
}

impl SceneEntry {
    pub fn world_size(&self) -> (f32, f32) {
        (
            self.squares.0 as f32 * NAV_CELL_SIZE,
            self.squares.1 as f32 * NAV_CELL_SIZE,
        )
    }

    /// Renderable and walkable enough to stand in.
    pub fn buildable(&self) -> bool {
        self.appearance_sno > 0 && self.walkable >= 64 && self.squares.0 >= 16
    }
}

pub struct SceneIndex {
    pub scenes: Vec<SceneEntry>,
    by_sno: HashMap<i32, usize>,
    by_family: HashMap<String, Vec<usize>>,
    start_ids: HashSet<i32>,
    shared_worlds: HashSet<i32>,
}

// A world-only destination cannot identify a level area when several areas share the world.
fn shared_worlds(destinations: impl Iterator<Item = (i32, i32)>) -> HashSet<i32> {
    let mut first = HashMap::new();
    let mut shared = HashSet::new();
    for (world, area) in destinations {
        if world > 0 && area > 0 && *first.entry(world).or_insert(area) != area {
            shared.insert(world);
        }
    }
    shared
}

impl SceneIndex {
    /// Every start-location id placed in any scene.
    pub fn start_ids(&self) -> &std::collections::HashSet<i32> {
        &self.start_ids
    }

    pub fn build(arc: &CascArchive) -> Self {
        let mut actor_kind: HashMap<i32, bool> = HashMap::new();
        let mut scenes = Vec::new();
        let mut entries = arc.all_in_group(SnoGroup::Scene as i32);
        entries.sort_by_key(|e| e.sno_id);
        for e in entries {
            let Ok(raw) = arc.read_sno(e.sno_id) else {
                continue;
            };
            let Ok(sc) = Scene::parse(&raw) else {
                continue;
            };
            let (family, variant) = scene_family(&e.name);
            let mut entry = SceneEntry {
                sno: e.sno_id,
                name: e.name.clone(),
                family,
                variant,
                squares: (sc.squares_x, sc.squares_y),
                appearance_sno: sc.appearance_sno,
                walkable: sc.walkable_count(),
                name_exits: parse_scene_exit_mask(&e.name),
                nav_exits: TileConnectivity::from_squares(
                    sc.squares_x,
                    sc.squares_y,
                    &sc.nav_squares,
                )
                .exit_mask(),
                role: classify_scene_role(&e.name),
                grid: parse_grid_coords(&e.name),
                marker_sets: sc.marker_set_snos.clone(),
                portals: Vec::new(),
                starts: Vec::new(),
                placements: Vec::new(),
            };
            for &ms_sno in &sc.marker_set_snos {
                let Ok(ms) = arc.read_sno(ms_sno).and_then(|b| MarkerSet::parse(&b)) else {
                    continue;
                };
                for m in &ms.markers {
                    if m.marker_type == MARKER_ENCOUNTER
                        && m.sno_group == SnoGroup::Encounter as i32
                    {
                        entry.placements.push(ScenePlacement {
                            sno: m.sno_id,
                            is_encounter: true,
                            pos: m.pos,
                            marker_set: ms_sno,
                        });
                        continue;
                    }
                    if m.marker_type != MARKER_ACTOR || m.sno_group != SnoGroup::Actor as i32 {
                        continue;
                    }
                    if let Some(world) = m.tag_sno(TAG_DEST_WORLD) {
                        entry.portals.push(PortalMarker {
                            actor_sno: m.sno_id,
                            pos: m.pos,
                            dest_world: world,
                            dest_level_area: m.tag_sno(TAG_DEST_LEVEL_AREA).unwrap_or(-1),
                            dest_start_id: m.tag(TAG_DEST_START_ID).map_or(-1, |v| v as i32),
                            quest_range: m.tag_sno(TAG_QUEST_RANGE).unwrap_or(-1),
                        });
                    }
                    if let Some(id) = m.tag(TAG_START_LOCATION_ID) {
                        entry.starts.push(StartMarker {
                            actor_sno: m.sno_id,
                            pos: m.pos,
                            id: id as i32,
                        });
                    }
                    let interesting = *actor_kind.entry(m.sno_id).or_insert_with(|| {
                        arc.read_sno(m.sno_id)
                            .ok()
                            .and_then(|b| Actor::parse(&b).ok())
                            .is_some_and(|a| a.is_monster() || a.is_gizmo())
                    });
                    if interesting {
                        entry.placements.push(ScenePlacement {
                            sno: m.sno_id,
                            is_encounter: false,
                            pos: m.pos,
                            marker_set: ms_sno,
                        });
                    }
                }
            }
            scenes.push(entry);
        }
        Self::from_entries(scenes)
    }

    fn from_entries(scenes: Vec<SceneEntry>) -> Self {
        let mut by_sno = HashMap::new();
        let mut by_family: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, s) in scenes.iter().enumerate() {
            by_sno.insert(s.sno, i);
            by_family.entry(s.family.clone()).or_default().push(i);
        }
        let start_ids = scenes
            .iter()
            .flat_map(|s| s.starts.iter().map(|st| st.id))
            .collect();
        let shared_worlds = shared_worlds(
            scenes
                .iter()
                .flat_map(|s| &s.portals)
                .map(|p| (p.dest_world, p.dest_level_area)),
        );
        Self {
            shared_worlds,
            scenes,
            by_sno,
            by_family,
            start_ids,
        }
    }

    pub fn get(&self, sno: i32) -> Option<&SceneEntry> {
        self.by_sno.get(&sno).map(|&i| &self.scenes[i])
    }

    pub fn families(&self) -> impl Iterator<Item = (&String, &Vec<usize>)> {
        self.by_family.iter()
    }

    pub fn family(&self, fam: &str) -> Vec<&SceneEntry> {
        self.by_family
            .get(fam)
            .map(|v| v.iter().map(|&i| &self.scenes[i]).collect())
            .unwrap_or_default()
    }

    /// Scenes of `fam` and of its sub-families (`fam_edge`, `fam_sub80_*`, ...).
    pub fn theme(&self, fam: &str) -> Vec<&SceneEntry> {
        let sub = format!("{fam}_");
        let mut out: Vec<&SceneEntry> = self
            .by_family
            .iter()
            .filter(|(k, _)| k.as_str() == fam || k.starts_with(&sub))
            .flat_map(|(_, v)| v.iter().map(|&i| &self.scenes[i]))
            .collect();
        out.sort_by_key(|s| s.sno);
        out
    }

    /// Destinations usable for area resolution. All raw markers remain on each SceneEntry.
    pub fn portals(&self) -> impl Iterator<Item = &PortalMarker> {
        self.scenes
            .iter()
            .flat_map(|s| s.portals.iter())
            .filter(|p| p.dest_level_area > 0 || !self.shared_worlds.contains(&p.dest_world))
    }
}

fn is_variant_prefix(tok: &str) -> bool {
    let t = tok.to_ascii_lowercase();
    if matches!(
        t.as_str(),
        "px" | "ls" | "lr" | "pvp" | "lost" | "souls" | "qa" | "test"
    ) {
        return true;
    }
    t.len() >= 2 && t.starts_with('p') && t[1..].bytes().all(|b| b.is_ascii_digit())
}

fn is_stop_token(tok: &str) -> bool {
    let up = tok.to_ascii_uppercase();
    if !tok.is_empty()
        && tok.len() <= 4
        && up.bytes().all(|b| matches!(b, b'N' | b'E' | b'S' | b'W'))
    {
        return true;
    }
    if tok.len() >= 2
        && matches!(up.as_bytes()[0], b'E' | b'S')
        && tok[1..].bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    if tok.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "entrance" | "exit" | "dead" | "end" | "deadend" | "hall" | "filler"
    )
}

fn is_grid_token(tok: &str, lead: u8) -> bool {
    tok.len() >= 2
        && tok.as_bytes()[0].to_ascii_uppercase() == lead
        && tok[1..].bytes().all(|b| b.is_ascii_digit())
}

/// `(family, is_variant)` of a scene name: variant prefixes (`p76`, `px`, `ls`, `x1_lr`, ...)
/// and trailing variant suffixes after grid coordinates (`_MB313`) mark copies.
pub fn scene_family(name: &str) -> (String, bool) {
    let toks: Vec<&str> = name.split('_').filter(|t| !t.is_empty()).collect();
    let mut i = 0;
    let mut variant = false;
    while i < toks.len() {
        let t = toks[i];
        let next_lr = toks
            .get(i + 1)
            .is_some_and(|n| n.eq_ignore_ascii_case("lr"));
        if is_variant_prefix(t) || (t.eq_ignore_ascii_case("x1") && next_lr) {
            variant = true;
            i += 1;
            continue;
        }
        break;
    }
    let mut fam: Vec<String> = Vec::new();
    let mut stopped_at = None;
    // Grid tiles (`..._E08_S01`) belong to the family named before their coordinates, even
    // when that name contains a layout word (`trOut_Highlands_Entrance_E08_S01`).
    let grid_at = toks.windows(2).position(|w| {
        (is_grid_token(w[0], b'E') || is_grid_token(w[0], b'W'))
            && (is_grid_token(w[1], b'S') || is_grid_token(w[1], b'N'))
    });
    for (k, t) in toks.iter().enumerate().skip(i) {
        if Some(k) == grid_at || (grid_at.is_none() && is_stop_token(t)) {
            stopped_at = Some(k);
            break;
        }
        fam.push(t.to_ascii_lowercase());
    }
    if let Some(k) = stopped_at {
        // `..._E08_S15_MB313`: anything after the grid coordinates is a variant tag.
        let tail: Vec<&&str> = toks[k..].iter().collect();
        if tail.len() >= 3
            && is_stop_token(tail[0])
            && is_stop_token(tail[1])
            && tail[2..].iter().any(|t| !is_stop_token(t))
            && parse_grid_coords(name).is_some()
        {
            variant = true;
        }
        if tail.iter().any(|t| {
            matches!(
                t.to_ascii_lowercase().as_str(),
                "mb313" | "dungeonstone" | "benchmark" | "tieredrift" | "ancient"
            )
        }) {
            variant = true;
        }
    }
    if fam.is_empty() {
        (name.to_ascii_lowercase(), variant)
    } else {
        (fam.join("_"), variant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrival_fixture() -> crate::model::DataModel {
        use crate::model::DataModel;
        let entry =
            |sno, name: &str, start, dest_world, dest_level_area, dest_start_id| SceneEntry {
                sno,
                name: name.into(),
                family: name.to_ascii_lowercase(),
                variant: false,
                squares: (16, 16),
                appearance_sno: 1,
                walkable: 256,
                name_exits: 0,
                nav_exits: 0,
                role: SceneRole::Normal,
                grid: None,
                marker_sets: vec![],
                placements: vec![],
                starts: vec![StartMarker {
                    actor_sno: 1,
                    pos: [1.; 3],
                    id: start,
                }],
                portals: vec![PortalMarker {
                    actor_sno: 2,
                    pos: [1.; 3],
                    dest_world,
                    dest_level_area,
                    dest_start_id,
                    quest_range: -1,
                }],
            };
        let mut model = DataModel {
            acts: vec![],
            inferred_pairs: Default::default(),
            quest_floors: Default::default(),
            aftermaths: vec![],
            quest_caves: vec![],
            worlds: HashMap::new(),
            level_areas: HashMap::new(),
            area_titles: HashMap::new(),
            idf: HashMap::new(),
            names: HashMap::from([
                (11, (48, "Cabin".into())),
                (12, (48, "Valley".into())),
                (13, (48, "Farm".into())),
                (20, (22, "Valley".into())),
            ]),
            scenes: SceneIndex::from_entries(vec![
                entry(1, "Cabin", 10, 12, 20, 21),
                entry(2, "Valley", 40, 13, 30, 50),
                entry(3, "Hollow", 21, 11, 31, 10),
                entry(4, "Brook", 21, 13, 31, 10),
            ]),
        };
        model.idf = model.token_idf();
        model
    }

    #[test]
    fn reciprocal_arrival_requires_an_unambiguous_return_world() {
        let mut model = arrival_fixture();
        let plan = model.plan_area(12, 20).unwrap();
        assert_eq!(plan.tiles[0].scene_sno, 3);
        assert_eq!(model.verify_plan(&plan), Some(true));
        model.scenes.scenes[3].portals[0].dest_world = 11;
        let ambiguous = model.plan_area(12, 20).unwrap();
        assert_eq!(model.verify_plan(&ambiguous), Some(false));
    }

    #[test]
    fn portals_for_the_same_area_in_other_worlds_do_not_verify_a_plan() {
        let mut model = arrival_fixture();
        let mut other = model.scenes.scenes[0].portals[0].clone();
        other.dest_world = 13;
        other.dest_start_id = 40;
        model.scenes.scenes[0].portals.push(other);
        assert_eq!(model.expected_starts(12, 20), vec![21]);
        assert_eq!(model.expected_starts(13, 20), vec![40]);
        assert!(model.expected_starts(11, 20).is_empty());
        let plan = model.plan_area(12, 20).unwrap();
        assert_eq!(plan.tiles[0].scene_sno, 3);
        assert_eq!(model.verify_plan(&plan), Some(true));
    }

    #[test]
    fn graph_checks_the_world_of_an_aliased_portal_destination() {
        let mut model = arrival_fixture();
        model.names.extend([
            (14, (48, "Brook".into())),
            (31, (22, "Cabin".into())),
            (34, (22, "Brook".into())),
            (35, (22, "Valley_Side".into())),
        ]);
        model.acts.push(super::super::ActInfo {
            number: 1,
            name: "A1".into(),
            sno: 100,
            quests: vec![],
            areas: vec![(14, 34), (11, 31), (12, 20), (12, 35)],
        });
        let portal = &mut model.scenes.scenes[0].portals[0];
        portal.dest_level_area = 35;
        portal.dest_start_id = 40;
        portal.dest_world = 13;
        let graph = model.area_graph(&[1]);
        assert_eq!(graph.by_level_area(35).unwrap().plan.level_area_sno, 20);
        assert_eq!(graph.get("cabin").unwrap().links, ["brook"]);
        model.scenes.scenes[0].portals[0].dest_world = 12;
        let graph = model.area_graph(&[1]);
        assert_eq!(graph.get("cabin").unwrap().links, ["brook", "valley"]);
        assert_eq!(graph.get("valley").unwrap().links, ["cabin"]);
    }

    #[test]
    fn parent_grid_requires_same_world_evidence() {
        use opend3_formats::world_data::LevelAreaRecord;
        let mut model = arrival_fixture();
        model.names.insert(32, (22, "Act_Hills".into()));
        model.names.insert(33, (22, "Act_Plateau".into()));
        model.level_areas.insert(
            33,
            LevelAreaRecord {
                sno_id: 33,
                flags: 0,
                parent_sno: 32,
                parent2_sno: -1,
            },
        );
        let mut entries = model.scenes.scenes;
        entries[0].portals[0].dest_level_area = 32;
        for (i, s) in entries[2..].iter_mut().enumerate() {
            s.family = "hills".into();
            s.grid = Some((i as i32, 0));
        }
        model.scenes = SceneIndex::from_entries(entries);
        model.idf = model.token_idf();
        let plan = model.plan_area(12, 33).unwrap();
        assert_eq!(plan.theme.family, "hills");
        assert_eq!(plan.tiles.len(), 2);
        assert_eq!(model.verify_plan(&plan), None);
        model.scenes.scenes[0].portals[0].dest_world = 13;
        assert_ne!(model.plan_area(12, 33).unwrap().theme.family, "hills");
    }

    #[test]
    fn world_only_destinations_do_not_identify_regions() {
        assert_eq!(
            shared_worlds([(1, 2), (1, -1), (1, 2), (3, 4), (3, 5)].into_iter()),
            HashSet::from([3])
        );
        assert_eq!(
            scene_family("Hills_Entrance_W01_N02"),
            ("hills_entrance".into(), false)
        );
    }

    #[test]
    fn families_strip_variants_and_layout_tokens() {
        assert_eq!(
            scene_family("trDun_Cath_NEW_01"),
            ("trdun_cath".into(), false)
        );
        assert_eq!(
            scene_family("trOut_Tristram_E10_S15"),
            ("trout_tristram".into(), false)
        );
        assert_eq!(
            scene_family("trOut_Tristram_E08_S15_MB313"),
            ("trout_tristram".into(), true)
        );
        assert_eq!(
            scene_family("p76_trOut_Tristram_E10_S15"),
            ("trout_tristram".into(), true)
        );
        assert_eq!(
            scene_family("x1_LR_Tileset_Cath_01"),
            ("tileset_cath".into(), true)
        );
        assert_eq!(
            scene_family("x1_westm_Graveyard_NS_01"),
            ("x1_westm_graveyard".into(), false)
        );
        assert_eq!(
            scene_family("trDun_Crypt_E_Dead_End_01"),
            ("trdun_crypt".into(), false)
        );
        assert_eq!(
            scene_family("caOut_StingingWinds_E05_S09"),
            ("caout_stingingwinds".into(), false)
        );
        assert_eq!(
            scene_family("trOut_FesteringWoods_Sub120_Generic_01"),
            ("trout_festeringwoods_sub120_generic".into(), false)
        );
        assert_eq!(
            scene_family("LS_trDun_Cath_EW_Hall_01"),
            ("trdun_cath".into(), true)
        );
        assert_eq!(
            scene_family("trOut_Highlands_Entrance_E08_S01"),
            ("trout_highlands_entrance".into(), false)
        );
    }
}
