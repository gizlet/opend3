//! Optional scene geometry for a single area's named movement objectives.
//! The family pool never acquires a quest room just because a sibling needs it.
use super::{pack_tile, AreaGraph, CascArchive, DataModel, DrlgTileDef, PackedArea, Scene};
use crate::model::{story::StoryBuild, AreaLayoutKind, SceneEntry};
use crate::trigger::TriggerVolume;
use crate::{PackedGizmo, PackedWorldNode, WorldPack};
use opend3_formats::world_data::SceneRole;
use opend3_sim::{drlg::TileConnectivity, NavTile, NavWorld};
use std::collections::{BTreeMap, BTreeSet};

fn exit_key(area: &str, scene: i32) -> String {
    format!("__quest_exit_{area}_{scene}")
}

fn eligible_exit(entry: &SceneEntry, side: f32) -> bool {
    entry.role == SceneRole::Exit
        && entry.grid.is_none()
        && entry.buildable()
        && entry.world_size() == (side, side)
        && entry.nav_exits.count_ones() == 1
        && (entry.name_exits == 0 || entry.name_exits == entry.nav_exits)
}

fn reaches_bounds(scene: &Scene, bounds: &[TriggerVolume]) -> bool {
    let component =
        TileConnectivity::from_squares(scene.squares_x, scene.squares_y, &scene.nav_squares);
    if component.exit_mask().count_ones() != 1 {
        return false;
    }
    let nav = NavWorld {
        tiles: vec![NavTile::from_scene(scene, 0., 0.)],
    };
    let Ok(region) = nav.component(component.center()) else {
        return false;
    };
    bounds.iter().filter(|v| v.scene == scene.sno_id).any(|v| {
        let zone = v.translated([0., 0.]);
        region
            .nearest_where([v.center[0], v.center[1]], |p| zone.contains(p))
            .is_some()
    })
}

/// Each candidate must carry the exact typed trigger. Multiple markers in the
/// same room share the geometry. Do not pick one of several competing goals.
fn visit_exits(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    story: &StoryBuild,
    mut visit: impl FnMut(String, Scene) -> Result<(), String>,
) -> Result<(), String> {
    for ((area, trigger), bounds) in &story.volumes {
        let Some(node) = graph.get(area) else {
            continue;
        };
        let AreaLayoutKind::Stitched { tile_size } = node.plan.kind else {
            continue;
        };
        if story
            .gizmos
            .iter()
            .filter(|g| g.area_id == *area && g.id == *trigger)
            .count()
            != 1
        {
            continue;
        }
        let family = model.scenes.theme(&node.plan.theme.family);
        for entry in family
            .into_iter()
            .filter(|s| bounds.iter().any(|v| v.scene == s.sno) && eligible_exit(s, tile_size))
        {
            let raw = arc.read_sno(entry.sno).map_err(|e| e.to_string())?;
            let scene = Scene::parse(&raw).map_err(|e| e.to_string())?;
            if scene.sno_id == entry.sno && reaches_bounds(&scene, bounds) {
                visit(exit_key(area, entry.sno), scene)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn pack_quest_rooms(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    story: &StoryBuild,
    areas: &mut Vec<PackedArea>,
    apps: &mut BTreeMap<i32, (bool, bool)>,
    clips: &mut BTreeSet<(i32, i32)>,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    visit_exits(arc, model, graph, story, |key, scene| {
        if seen.insert(key.clone()) {
            areas.push(pack_tile(arc, &key, scene, apps, clips));
        }
        Ok(())
    })
}

fn matches_scene(tile: &crate::PackedTile, scene: &Scene, origin: [f32; 2]) -> bool {
    tile.app_sno == scene.appearance_sno
        && [tile.origin_x, tile.origin_y] == origin
        && [tile.squares_x as usize, tile.squares_y as usize] == [scene.squares_x, scene.squares_y]
        && tile.squares.len() == scene.nav_squares.len()
        && tile
            .squares
            .iter()
            .zip(&scene.nav_squares)
            .all(|(a, b)| a.flags == b.flags && a.height.to_bits() == b.height.to_bits())
}

pub(crate) fn verify_quest_rooms(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    story: &StoryBuild,
    world: &WorldPack,
) -> Result<(), String> {
    for node in graph.nodes.iter().filter(|n| {
        n.quest_grid.is_some()
            || n.quest_floor.is_some()
            || model
                .aftermath_map(n.plan.world_sno, n.plan.level_area_sno)
                .is_some()
            || model
                .quest_cave_map(n.plan.world_sno, n.plan.level_area_sno)
                .is_some()
    }) {
        let id = &node.plan.id;
        let valid = world.read_area(id).is_ok_and(|area| {
            area.spawn_hint == super::fixed_spawn(model, node)
                && area.tiles.len() == node.plan.tiles.len()
                && area.tiles.iter().zip(&node.plan.tiles).all(|(tile, plan)| {
                    world.has_appearance(tile.app_sno)
                        && arc
                            .read_sno(plan.scene_sno)
                            .and_then(|b| Scene::parse(&b))
                            .is_ok_and(|s| {
                                s.sno_id == plan.scene_sno && matches_scene(tile, &s, plan.origin)
                            })
                })
        });
        if !valid {
            return Err(format!(
                "story refresh needs quest grid {id}, run a full pack without --story-only"
            ));
        }
    }
    visit_exits(arc, model, graph, story, |key, scene| {
        if !world.read_area(&key).is_ok_and(|area| {
            let [tile] = area.tiles.as_slice() else {
                return false;
            };
            world.has_appearance(tile.app_sno) && matches_scene(tile, &scene, [0., 0.])
        }) {
            return Err(format!(
                "story refresh needs quest room {key}, run a full pack without --story-only"
            ));
        }
        Ok(())
    })
}

/// A shared geometry key is insufficient. Both the objective's own area and
/// the exact scene in its marker list must match the private area index.
pub fn quest_exits(
    world: &WorldPack,
    node: &PackedWorldNode,
    gizmos: &[PackedGizmo],
) -> Vec<DrlgTileDef> {
    if !node.is_drlg {
        return vec![];
    }
    select_exits(&node.id, gizmos, |key| world.has_area(key))
}

fn select_exits(
    area: &str,
    gizmos: &[PackedGizmo],
    present: impl Fn(&str) -> bool,
) -> Vec<DrlgTileDef> {
    let mut candidates: Option<BTreeSet<i32>> = None;
    let mut triggers = BTreeSet::new();
    for g in gizmos.iter().filter(|g| g.area_id == area) {
        let ids: BTreeSet<_> = g
            .volumes
            .iter()
            .map(|v| v.scene)
            .filter(|&id| id > 0 && present(&exit_key(area, id)))
            .collect();
        if ids.is_empty() {
            continue;
        }
        if !triggers.insert(&g.id) {
            return vec![];
        }
        if let Some(common) = &mut candidates {
            common.retain(|id| ids.contains(id));
        } else {
            candidates = Some(ids);
        }
    }
    candidates
        .into_iter()
        .flatten()
        .map(|scene_sno| DrlgTileDef {
            scene_sno,
            area_key: exit_key(area, scene_sno),
            // The builder proved there is exactly one physical border. The
            // generator measures it again from the packed squares before use.
            exit_mask: 0b1111,
            role: SceneRole::Exit,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::TriggerShape;
    use opend3_formats::scene::NavGridSquare;

    fn gizmo(name: &str, area: &str, scenes: &[i32]) -> PackedGizmo {
        PackedGizmo {
            id: name.into(),
            area_id: area.into(),
            name: name.into(),
            pos: [f32::NAN; 3],
            app_sno: -1,
            volumes: scenes
                .iter()
                .map(|&scene| TriggerVolume {
                    scene,
                    center: [1.25, 1.25, 0.],
                    shape: TriggerShape::Circle(0.5),
                })
                .collect(),
        }
    }

    #[test]
    fn exit_candidates_are_scoped_and_require_the_exact_area_index() {
        let g = gizmo("one", "a", &[4, 4, -1, 8]);
        let rows = [g.clone(), gizmo("one", "b", &[12])];
        let present = |id: &str| id == "__quest_exit_a_4" || id == "__quest_exit_b_12";
        let defs = select_exits("a", &rows, present);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].scene_sno, 4);
        assert_eq!(defs[0].role, SceneRole::Exit);
        assert!(select_exits("a", &rows, |_| false).is_empty());
        assert!(select_exits("a", &[g.clone(), g.clone()], present).is_empty());
        assert!(select_exits("a", &[g.clone(), gizmo("two", "a", &[7])], |_| true).is_empty());
        let shared = select_exits("a", &[g, gizmo("two", "a", &[7, 8])], |_| true);
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].scene_sno, 8);
    }

    #[test]
    fn a_walkable_island_inside_the_box_cannot_bind_the_connected_exit() {
        let grid = [".####", "#####", "...##", "#####", "#####"];
        let scene = Scene {
            version: 171,
            sno_id: 4,
            squares_x: 5,
            squares_y: 5,
            nav_squares: grid
                .iter()
                .flat_map(|row| row.bytes())
                .map(|b| NavGridSquare {
                    flags: u16::from(b == b'.'),
                    height: 0.,
                })
                .collect(),
            nav_cells: vec![],
            marker_set_snos: vec![],
            appearance_sno: 12,
        };
        let mut packed = crate::PackedTile {
            origin_x: 0.,
            origin_y: 0.,
            app_sno: scene.appearance_sno,
            squares_x: 5,
            squares_y: 5,
            squares: scene.nav_squares.clone(),
        };
        assert!(matches_scene(&packed, &scene, [0., 0.]));
        assert!(!matches_scene(&packed, &scene, [0., 12.5]));
        packed.squares[0].height = 1.;
        assert!(!matches_scene(&packed, &scene, [0., 0.]));
        packed.squares[0].height = 0.;
        packed.squares[0].flags = 0;
        assert!(!matches_scene(&packed, &scene, [0., 0.]));
        let mut zones = gizmo("one", "a", &[4]).volumes;
        assert!(!reaches_bounds(&scene, &zones));
        zones[0].center[1] = 6.25;
        assert!(reaches_bounds(&scene, &zones));
        zones[0].scene = 5;
        assert!(!reaches_bounds(&scene, &zones));
    }
}
