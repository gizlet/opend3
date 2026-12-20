//! Fit the ordered encounter tiles together, with one entrance and a closed
//! end on every spare branch. A matching name alone never verifies a seam.
use super::{CascArchive, DataModel, PlanTile, SceneEntry};
use opend3_formats::{
    scene::Scene,
    world_data::{exit_delta, opposite_exit, SceneRole, EXIT_E, EXIT_N, EXIT_S, EXIT_W},
    NAV_CELL_SIZE,
};
use opend3_sim::{drlg::TileConnectivity, NavTile, NavWorld};

const SIDES: [u8; 4] = [EXIT_N, EXIT_E, EXIT_S, EXIT_W];
type Cell = (i32, i32);

fn adjacent((x, y): Cell, side: u8) -> Cell {
    let (dx, dy) = exit_delta(side);
    (x + dx, y + dy)
}

fn extend(path: &mut Vec<Cell>, masks: &[u8]) -> bool {
    let i = path.len();
    if i == masks.len() {
        return true;
    }
    for side in SIDES {
        if masks[i - 1] & side == 0 || masks[i] & opposite_exit(side) == 0 {
            continue;
        }
        let next = adjacent(path[i - 1], side);
        if path.contains(&next) {
            continue;
        }
        path.push(next);
        if extend(path, masks) {
            return true;
        }
        path.pop();
    }
    false
}

/// Reject two competing claims on a cap or a nonreciprocal internal edge.
fn missing_edges(path: &[Cell], masks: &[u8]) -> Option<Vec<(Cell, u8)>> {
    let mut caps = vec![];
    for (&cell, &mask) in path.iter().zip(masks) {
        for side in SIDES.into_iter().filter(|s| mask & s != 0) {
            let next = adjacent(cell, side);
            let back = opposite_exit(side);
            if let Some(j) = path.iter().position(|&c| c == next) {
                if masks[j] & back == 0 {
                    return None;
                }
            } else if caps.iter().any(|&(c, _)| c == next) {
                return None;
            } else {
                caps.push((next, back));
            }
        }
    }
    Some(caps)
}

pub(super) struct Layout {
    pub tiles: Vec<PlanTile>,
    pub nav: NavWorld,
    pub stairs: [[f32; 3]; 2],
}

impl Layout {
    /// Quantize to one reachable grid cell on the source tile. Do not move
    /// markers to the nearest corridor on the other side of a wall.
    pub fn ground(&self, scene: i32, pos: [f32; 3]) -> Option<[f32; 3]> {
        let tile = self.tiles.iter().find(|t| t.scene_sno == scene)?;
        let [x, y, z] = pos;
        let p = [x + tile.origin[0], y + tile.origin[1], z];
        let region = self.nav.component(self.stairs[0]).ok()?;
        let near = region.nearest([p[0], p[1]])?;
        (p.into_iter().all(f32::is_finite)
            && region.contains(p)
            && (near[0] - p[0]).hypot(near[1] - p[1]) <= NAV_CELL_SIZE
            && (near[2] - p[2]).abs() <= NAV_CELL_SIZE)
            .then_some(near)
    }
}

fn fit<'a>(pool: &[&'a SceneEntry], route: [&'a SceneEntry; 4]) -> Option<Vec<PlanTile>> {
    let masks = route.map(|s| s.nav_exits);
    let mut path = vec![(0, 0)];
    if !extend(&mut path, &masks) {
        return None;
    }
    let mut selected = route.to_vec();
    for (cell, mask) in missing_edges(&path, &masks)? {
        let cap = pool
            .iter()
            .copied()
            .filter(|s| {
                s.role == SceneRole::DeadEnd
                    && s.nav_exits == mask
                    && s.starts.is_empty()
                    && !selected.iter().any(|t| t.sno == s.sno)
            })
            .min_by_key(|s| (s.name.len(), s.sno))?;
        path.push(cell);
        selected.push(cap);
    }
    let x = path.iter().map(|p| p.0).min()?;
    let y = path.iter().map(|p| p.1).min()?;
    let size = route[0].world_size().0;
    Some(
        selected
            .into_iter()
            .zip(path)
            .map(|(s, (i, j))| PlanTile {
                scene_sno: s.sno,
                role: s.role,
                exits: s.nav_exits,
                origin: [(i - x) as f32 * size, (j - y) as f32 * size],
            })
            .collect(),
    )
}

fn connected(arc: &CascArchive, model: &DataModel, tiles: Vec<PlanTile>) -> Option<Layout> {
    let mut nav = NavWorld::default();
    let mut checks = vec![];
    let mut gates = vec![];
    for t in &tiles {
        let sc = Scene::parse(&arc.read_sno(t.scene_sno).ok()?).ok()?;
        if sc.sno_id != t.scene_sno {
            return None;
        }
        let [x, y] = t.origin;
        let c = TileConnectivity::from_squares(sc.squares_x, sc.squares_y, &sc.nav_squares);
        if c.exit_mask() != t.exits {
            return None;
        }
        let [cx, cy, cz] = c.center();
        checks.push([cx + x, cy + y, cz]);
        nav.push_tile(NavTile::from_scene(&sc, x, y));
        if matches!(t.role, SceneRole::Entrance | SceneRole::Exit) {
            let [start] = model.scenes.get(t.scene_sno)?.starts.as_slice() else {
                return None;
            };
            let [sx, sy, sz] = start.pos;
            if start.id < 0 || !start.pos.into_iter().all(f32::is_finite) {
                return None;
            }
            gates.push([sx + x, sy + y, sz]);
        }
    }
    let [a, b] = gates.as_slice() else {
        return None;
    };
    let spawn = nav.find_spawn(Some([a[0], a[1]]))?;
    let region = nav.component(spawn).ok()?;
    if checks.into_iter().any(|p| !region.contains(p)) {
        return None;
    }
    let mut stairs = [[0.; 3]; 2];
    for (dst, src) in stairs.iter_mut().zip([a, b]) {
        *dst = region.nearest([src[0], src[1]])?;
        if (dst[0] - src[0]).hypot(dst[1] - src[1]) > 2. * NAV_CELL_SIZE {
            return None;
        }
    }
    Some(Layout { tiles, nav, stairs })
}

pub(super) fn assemble(
    arc: &CascArchive,
    model: &DataModel,
    rooms: [&SceneEntry; 3],
) -> Option<Layout> {
    let [first, middle, last] = rooms;
    if first.role != SceneRole::Normal
        || middle.role != SceneRole::Normal
        || last.role != SceneRole::Exit
        || !first.starts.is_empty()
        || !middle.starts.is_empty()
        || last.nav_exits.count_ones() != 1
    {
        return None;
    }
    let mut pool = model.scenes.family(&first.family);
    pool.retain(|s| {
        !s.variant
            && s.buildable()
            && s.grid.is_none()
            && s.portals.is_empty()
            && s.squares == first.squares
            && s.squares.0 == s.squares.1
            && s.nav_exits != 0
            && s.nav_exits == s.name_exits
    });
    if !rooms
        .iter()
        .all(|target| pool.iter().any(|s| s.sno == target.sno))
    {
        return None;
    }
    pool.sort_by_key(|s| s.sno);
    pool.iter()
        .copied()
        .filter(|s| {
            s.role == SceneRole::Entrance && s.starts.len() == 1 && s.nav_exits.count_ones() == 1
        })
        .find_map(|entry| connected(arc, model, fit(&pool, [entry, first, middle, last])?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chain_uses_reciprocal_unoccupied_edges_and_caps_all_spares() {
        let masks = [EXIT_W, EXIT_E | EXIT_W, 15, EXIT_S];
        let mut path = vec![(0, 0)];
        assert!(extend(&mut path, &masks));
        assert_eq!(path, [(0, 0), (0, -1), (0, -2), (-1, -2)]);
        let caps = missing_edges(&path, &masks).unwrap();
        assert_eq!(caps, [((1, -2), EXIT_N), ((0, -3), EXIT_E)]);
        let mut blocked = masks;
        blocked[1] = EXIT_E;
        assert!(!extend(&mut vec![(0, 0)], &blocked));
        assert!(missing_edges(&path, &blocked).is_none());
        assert!(missing_edges(&[(0, 0), (0, 2)], &[EXIT_E, EXIT_W]).is_none());
    }
}
