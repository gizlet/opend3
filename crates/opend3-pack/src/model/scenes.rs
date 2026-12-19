//! Index of every `Scene` in the archive: tileset family, grid coordinates, exits,
//! walkability, and the portal / start-location markers placed in it.

use std::collections::HashMap;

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
    start_ids: std::collections::HashSet<i32>,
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
                nav_exits: sc.compute_nav_edge_mask(2),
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
        Self {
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

    pub fn portals(&self) -> impl Iterator<Item = &PortalMarker> {
        self.scenes.iter().flat_map(|s| s.portals.iter())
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
    let grid_at = toks
        .windows(2)
        .position(|w| is_grid_token(w[0], b'E') && is_grid_token(w[1], b'S'));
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
