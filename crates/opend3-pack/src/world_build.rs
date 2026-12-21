//! Turn the data model's area graph into packed areas, stitching pools, world-map nodes and
//! portals. Nothing here names an area, act or tileset.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use opend3_formats::casc::CascArchive;
use opend3_formats::scene::Scene;
use opend3_sim::drlg::{generate_with_exits, ConnectedDungeon, DrlgTileDef};

mod quest_rooms;
pub use quest_rooms::quest_exits;
pub(crate) use quest_rooms::{pack_quest_rooms, verify_quest_rooms};

use crate::archive::{PackedArea, PackedProp, PackedTile};
use crate::catalog::{portal_kind, PackedDrlgPoolTile, PackedPortal, PackedWorldNode};
use crate::model::graph::{AreaGraph, AreaNode};
use crate::model::{AreaLayoutKind, DataModel};
use crate::preset::collect_scene_props;

/// Default stitched pool size per tileset (unique `(exits, role)` shapes first).
pub const DEFAULT_POOL_TILES: usize = 14;
/// Props kept per stitched pool tile.
const POOL_TILE_PROPS: usize = 48;

pub struct BuiltWorld {
    pub graph: AreaGraph,
    pub areas: Vec<PackedArea>,
    pub pools: Vec<PackedDrlgPoolTile>,
    pub nodes: Vec<PackedWorldNode>,
    pub portals: Vec<PackedPortal>,
}

const DEFAULT_CLEAR: [f32; 4] = [0.04, 0.05, 0.07, 1.0];

fn pool_id_of(family: &str) -> String {
    format!("pool_{family}")
}

/// Use the same measured borders and walkable room centers for play and verification.
/// Read one pool member at a time so the entire set of scenes need not stay resident.
pub fn generate_packed_dungeon(
    world: &crate::WorldPack,
    pool: &[DrlgTileDef],
    seed: u64,
    rooms: usize,
) -> Result<ConnectedDungeon, String> {
    generate_area_dungeon(world, pool, &[], seed, rooms)
}

/// Additional exits are scoped to a single area, outside the shared family pool.
pub fn generate_area_dungeon(
    world: &crate::WorldPack,
    pool: &[DrlgTileDef],
    exits: &[DrlgTileDef],
    seed: u64,
    rooms: usize,
) -> Result<ConnectedDungeon, String> {
    generate_with_exits(pool, exits, seed, rooms, |def| {
        let area = world.read_area(&def.area_key).map_err(|e| e.to_string())?;
        let tile = area
            .tiles
            .into_iter()
            .next()
            .ok_or_else(|| format!("missing tile {}", def.area_key))?;
        Ok((
            tile.squares_x as usize,
            tile.squares_y as usize,
            tile.squares,
        ))
    })
}

/// Build every area of `acts`. `needed_apps` / `needed_clips` collect the appearances and
/// idle clips the areas reference.
pub fn build_world(
    arc: &CascArchive,
    model: &DataModel,
    acts: &[u8],
    pool_tiles: usize,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
) -> Result<BuiltWorld, String> {
    let graph = model.campaign_graph(arc, acts);
    let mut areas = Vec::new();
    let mut pools = Vec::new();
    let mut packed_pools: BTreeSet<String> = BTreeSet::new();
    let mut portals = Vec::new();

    for node in &graph.nodes {
        let plan = &node.plan;
        match plan.kind {
            AreaLayoutKind::Stitched { .. } => {
                let pool_id = pool_id_of(&plan.theme.family);
                if packed_pools.insert(pool_id.clone()) {
                    pack_pool(
                        arc,
                        node,
                        &pool_id,
                        pool_tiles,
                        &mut areas,
                        &mut pools,
                        needed_apps,
                        needed_clips,
                    )?;
                }
            }
            AreaLayoutKind::Grid | AreaLayoutKind::Single => {
                let (area, area_portals) =
                    pack_fixed_area(arc, model, &graph, node, needed_apps, needed_clips)?;
                areas.push(area);
                portals.extend(area_portals);
            }
        }
    }

    let nodes = world_nodes(model, &graph);
    Ok(BuiltWorld {
        graph,
        areas,
        pools,
        nodes,
        portals,
    })
}

#[allow(clippy::too_many_arguments)]
fn pack_pool(
    arc: &CascArchive,
    node: &AreaNode,
    pool_id: &str,
    max_tiles: usize,
    areas: &mut Vec<PackedArea>,
    pools: &mut Vec<PackedDrlgPoolTile>,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
) -> Result<(), String> {
    // Keep one tile per `(exits, role)` shape first, then fill up with repeats.
    let mut chosen = Vec::new();
    let mut shapes = BTreeSet::new();
    for t in &node.plan.tiles {
        if chosen.len() < max_tiles && shapes.insert((t.exits, t.role as u8)) {
            chosen.push(t.clone());
        }
    }
    for t in &node.plan.tiles {
        if chosen.len() >= max_tiles {
            break;
        }
        if !chosen.iter().any(|c| c.scene_sno == t.scene_sno) {
            chosen.push(t.clone());
        }
    }
    for t in chosen {
        let raw = arc.read_sno(t.scene_sno).map_err(|e| e.to_string())?;
        let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
        let area_key = tile_key(pool_id, t.scene_sno);
        areas.push(pack_tile(arc, &area_key, sc, needed_apps, needed_clips));
        pools.push(PackedDrlgPoolTile {
            pool_id: pool_id.to_string(),
            area_key,
            scene_sno: t.scene_sno,
            exit_mask: t.exits,
            role: t.role as u8,
        });
    }
    Ok(())
}

fn tile_key(pool: &str, scene: i32) -> String {
    format!("__drlg_{pool}_{scene}")
}

fn pack_tile(
    arc: &CascArchive,
    area_key: &str,
    sc: Scene,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
) -> PackedArea {
    if sc.appearance_sno > 0 {
        needed_apps.insert(sc.appearance_sno, (true, false));
    }
    let tile = PackedTile {
        origin_x: 0.0,
        origin_y: 0.0,
        app_sno: sc.appearance_sno,
        squares_x: sc.squares_x.min(u16::MAX as usize) as u16,
        squares_y: sc.squares_y.min(u16::MAX as usize) as u16,
        squares: sc.nav_squares.clone(),
    };
    let props = to_props(
        collect_scene_props(arc, &[(sc, 0.0, 0.0)])
            .into_iter()
            .take(POOL_TILE_PROPS)
            .collect(),
        needed_apps,
        needed_clips,
    );
    PackedArea {
        id: area_key.to_owned(),
        title: area_key.to_owned(),
        clear_rgba: DEFAULT_CLEAR,
        spawn_hint: None,
        default_yaw: 45.0,
        default_pitch: 48.0,
        default_dist: 42.0,
        tiles: vec![tile],
        props,
    }
}

fn to_props(
    placements: Vec<crate::preset::PropPlacement>,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
) -> Vec<PackedProp> {
    placements
        .into_iter()
        .map(|p| {
            needed_apps.entry(p.app_sno).or_insert((false, false));
            if p.idle_anim_sno > 0 {
                needed_clips.insert((p.app_sno, p.idle_anim_sno));
            }
            PackedProp {
                app_sno: p.app_sno,
                quat_xyzw: p.quat_xyzw,
                pos: p.pos,
                scale: p.scale,
                has_shadow: p.has_shadow,
                idle_anim_sno: p.idle_anim_sno,
            }
        })
        .collect()
}

/// Arrival hint shared by fixed-area packing and scene objective validation.
fn fixed_spawn(model: &DataModel, node: &AreaNode) -> Option<[f32; 2]> {
    if let Some(floor) = &node.quest_floor {
        return Some([floor.stairs[0][0], floor.stairs[0][1]]);
    }
    if let Some(grid) = &node.quest_grid {
        return Some(grid.start);
    }
    if let Some(cave) = model.quest_cave(node.plan.world_sno, node.plan.level_area_sno) {
        return Some(cave.spawn);
    }
    let plan = &node.plan;
    let wanted: BTreeSet<i32> = model
        .scenes
        .portals()
        .filter(|p| {
            p.dest_world == plan.world_sno
                && (p.dest_level_area <= 0
                    || p.dest_level_area == plan.level_area_sno
                    || node.aliases.contains(&p.dest_level_area))
        })
        .map(|p| p.dest_start_id)
        .filter(|&id| id >= 0)
        .collect();
    let mut spawn: Option<(bool, [f32; 2])> = None;
    for t in &plan.tiles {
        let Some(s) = model.scenes.get(t.scene_sno) else {
            continue;
        };
        for st in &s.starts {
            let pos = [st.pos[0] + t.origin[0], st.pos[1] + t.origin[1]];
            let preferred = wanted.contains(&st.id);
            if spawn.is_none_or(|(p, _)| preferred && !p) {
                spawn = Some((preferred, pos));
            }
        }
    }
    spawn.map(|(_, p)| p)
}

/// Walkable navigation world and arrival spawn for a fixed area, mirroring
/// `pack_fixed_area` tile filtering so pack-time validation matches runtime.
pub(crate) fn fixed_nav(
    arc: &CascArchive,
    model: &DataModel,
    node: &AreaNode,
) -> Option<(opend3_sim::NavWorld, [f32; 3])> {
    let plan = &node.plan;
    if matches!(plan.kind, AreaLayoutKind::Stitched { .. }) {
        return None;
    }
    let mut nav = opend3_sim::NavWorld::default();
    for tile in &plan.tiles {
        let s = Scene::parse(&arc.read_sno(tile.scene_sno).ok()?).ok()?;
        if s.walkable_count() != 0 || plan.tiles.len() == 1 {
            nav.push_tile(opend3_sim::NavTile::from_scene(
                &s,
                tile.origin[0],
                tile.origin[1],
            ));
        }
    }
    let spawn = nav.find_spawn(fixed_spawn(model, node))?;
    Some((nav, spawn))
}

/// A pool member has no guaranteed origin. A fixed scene can be an exact
/// target only if there is a walkable route from the normal arrival point.
pub(crate) fn fixed_scene_target(
    arc: &CascArchive,
    model: &DataModel,
    node: &AreaNode,
    sno: i32,
) -> Option<opend3_sim::story::SceneTarget> {
    let plan = &node.plan;
    if matches!(plan.kind, AreaLayoutKind::Stitched { .. }) {
        return None;
    }
    let mut matches = plan.tiles.iter().filter(|t| t.scene_sno == sno);
    let origin = matches.next()?.origin;
    if matches.next().is_some() {
        return None;
    }
    let scene = model.scenes.get(sno)?;
    let target = opend3_sim::story::SceneTarget {
        sno,
        appearance: scene.appearance_sno,
        origin,
        cells: [
            u16::try_from(scene.squares.0).ok()?,
            u16::try_from(scene.squares.1).ok()?,
        ],
    };
    let (nav, spawn) = fixed_nav(arc, model, node)?;
    target.reachable_point(&nav, spawn)?;
    Some(target)
}

fn pack_fixed_area(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    node: &AreaNode,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
) -> Result<(PackedArea, Vec<PackedPortal>), String> {
    let plan = &node.plan;
    let single = plan.tiles.len() == 1;
    let mut tiles = Vec::new();
    let mut parsed = Vec::new();
    for t in &plan.tiles {
        let raw = arc.read_sno(t.scene_sno).map_err(|e| e.to_string())?;
        let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
        if sc.walkable_count() == 0 && !single {
            continue;
        }
        if sc.appearance_sno > 0 {
            needed_apps.insert(sc.appearance_sno, (true, single));
        }
        tiles.push(PackedTile {
            origin_x: t.origin[0],
            origin_y: t.origin[1],
            app_sno: sc.appearance_sno,
            squares_x: sc.squares_x.min(u16::MAX as usize) as u16,
            squares_y: sc.squares_y.min(u16::MAX as usize) as u16,
            squares: sc.nav_squares.clone(),
        });
        parsed.push((sc, t.origin[0], t.origin[1]));
    }
    let props = to_props(collect_scene_props(arc, &parsed), needed_apps, needed_clips);

    // Identify the return portal through the first graph link.
    let back_la: Vec<i32> = node
        .links
        .first()
        .and_then(|id| graph.get(id))
        .map(|b| {
            let mut v = vec![b.plan.level_area_sno];
            v.extend(&b.aliases);
            v
        })
        .unwrap_or_default();
    let mut portals = Vec::new();
    for t in &plan.tiles {
        let Some(s) = model.scenes.get(t.scene_sno) else {
            continue;
        };
        for p in &s.portals {
            let Some(target) = graph.by_level_area(p.dest_level_area) else {
                continue;
            };
            if target.plan.id == plan.id {
                continue;
            }
            let back = back_la.contains(&p.dest_level_area);
            let kind = if back || target.depth < node.depth {
                portal_kind::STAIRS_UP
            } else if matches!(target.plan.kind, AreaLayoutKind::Stitched { .. }) {
                portal_kind::STAIRS_DOWN
            } else {
                portal_kind::PORTAL
            };
            portals.push(PackedPortal {
                from_area: plan.id.clone(),
                to_area: target.plan.id.clone(),
                pos: [p.pos[0] + t.origin[0], p.pos[1] + t.origin[1], p.pos[2]],
                label: target.plan.title.clone(),
                kind,
            });
        }
    }
    if let Some(grid) = &node.quest_grid {
        let parent = graph.get(&grid.parent).ok_or("missing quest grid parent")?;
        portals.push(PackedPortal {
            from_area: plan.id.clone(),
            to_area: parent.plan.id.clone(),
            pos: grid.return_point,
            label: parent.plan.title.clone(),
            kind: portal_kind::STAIRS_UP,
        });
        // The parent is generated at load time. Its outgoing position is
        // chosen from the seeded layout, never copied from a different map.
        portals.push(PackedPortal {
            from_area: parent.plan.id.clone(),
            to_area: plan.id.clone(),
            pos: [f32::NAN; 3],
            label: plan.title.clone(),
            kind: portal_kind::STAIRS_DOWN,
        });
    }
    if let Some(cave) = model.quest_cave(plan.world_sno, plan.level_area_sno) {
        let parent = graph
            .by_level_area(cave.parent_la)
            .ok_or("missing quest cave parent")?;
        if !portals.iter().any(|p| p.to_area == parent.plan.id) {
            portals.push(PackedPortal {
                from_area: plan.id.clone(),
                to_area: parent.plan.id.clone(),
                pos: cave.return_point,
                label: parent.plan.title.clone(),
                kind: portal_kind::STAIRS_UP,
            });
        }
    }
    if let Some(floor) = &node.quest_floor {
        // The two fixed landing markers have no authored destinations. The
        // flanking numbered worlds uniquely establish the direction here.
        for (index, world) in floor.adjacent.into_iter().enumerate() {
            let target = graph
                .nodes
                .iter()
                .find(|n| {
                    n.act == node.act
                        && n.plan.world_sno == world
                        && node.links.contains(&n.plan.id)
                        && n.links.contains(&node.plan.id)
                })
                .ok_or("missing numbered floor neighbor")?;
            let up = index == 0;
            portals.push(PackedPortal {
                from_area: plan.id.clone(),
                to_area: target.plan.id.clone(),
                pos: floor.stairs[index],
                label: target.plan.title.clone(),
                kind: if up {
                    portal_kind::STAIRS_UP
                } else {
                    portal_kind::STAIRS_DOWN
                },
            });
            // The loader creates the first two links of a generated level
            // at its own entrance and exit. Preserve any additional branch.
            if target
                .links
                .iter()
                .position(|id| *id == plan.id)
                .is_some_and(|i| i >= 2)
            {
                portals.push(PackedPortal {
                    from_area: target.plan.id.clone(),
                    to_area: plan.id.clone(),
                    pos: [f32::NAN; 3],
                    label: plan.title.clone(),
                    kind: if up {
                        portal_kind::STAIRS_DOWN
                    } else {
                        portal_kind::STAIRS_UP
                    },
                });
            }
        }
    }
    let area = PackedArea {
        id: plan.id.clone(),
        title: plan.title.clone(),
        clear_rgba: DEFAULT_CLEAR,
        spawn_hint: fixed_spawn(model, node),
        default_yaw: 45.0,
        default_pitch: 46.0,
        default_dist: 42.0,
        tiles,
        props,
    };
    Ok((area, portals))
}

/// World-map nodes laid out by depth (x) and order within a depth (y).
pub(crate) fn world_nodes(model: &DataModel, graph: &AreaGraph) -> Vec<PackedWorldNode> {
    let max_depth = graph
        .nodes
        .iter()
        .map(|n| n.depth)
        .filter(|&d| d != u32::MAX)
        .max()
        .unwrap_or(0)
        .max(1);
    let mut per_depth: HashMap<(u8, u32), usize> = HashMap::new();
    for n in &graph.nodes {
        *per_depth.entry((n.act, n.depth)).or_default() += 1;
    }
    let mut seen: HashMap<(u8, u32), usize> = HashMap::new();
    graph
        .nodes
        .iter()
        .map(|n| {
            let key = (n.act, n.depth);
            let row = seen.entry(key).or_default();
            let count = per_depth[&key].max(1);
            let y = 0.1 + 0.8 * (*row as f32 + 0.5) / count as f32;
            *row += 1;
            let stitched = matches!(n.plan.kind, AreaLayoutKind::Stitched { .. });
            PackedWorldNode {
                id: n.plan.id.clone(),
                title: n.plan.title.clone(),
                subtitle: String::new(),
                act: n.act,
                is_town: n.plan.is_safe,
                is_drlg: stitched,
                is_outdoor: n.quest_floor.is_none()
                    && model
                        .aftermath_map(n.plan.world_sno, n.plan.level_area_sno)
                        .is_none()
                    && model
                        .quest_cave_map(n.plan.world_sno, n.plan.level_area_sno)
                        .is_none()
                    && matches!(n.plan.kind, AreaLayoutKind::Grid),
                is_hub: n.plan.is_hub,
                level_area_sno: n.plan.level_area_sno,
                world_sno: n.plan.world_sno,
                pool_id: if stitched {
                    pool_id_of(&n.plan.theme.family)
                } else {
                    String::new()
                },
                rooms: if stitched {
                    (5 + n.depth.min(6)) as u8
                } else {
                    0
                },
                seed: if stitched { stable_seed(&n.plan.id) } else { 0 },
                map_x: 0.08 + 0.84 * n.depth.min(max_depth) as f32 / max_depth as f32,
                map_y: y,
                links: n.links.clone(),
            }
        })
        .collect()
}

fn stable_seed(id: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01B3);
    }
    h
}
