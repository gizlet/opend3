//! Deterministic seeded DRLG (Dungeon Random Level Generator) for stitching real D3
//! `Scene` tiles (`240×240` world units, `96×96` NavMesh cells) into connected multi-room
//! dungeons using cardinal exit masks (`South -> +X`, `East -> +Y`).

use std::collections::{HashMap, HashSet, VecDeque};

use opend3_formats::world_data::{
    exit_delta, opposite_exit, SceneRole, EXIT_E, EXIT_N, EXIT_S, EXIT_W,
};
use opend3_formats::NAV_CELL_SIZE;

use crate::NavWorld;

pub const DRLG_TILE_SIZE: f32 = 240.0;
const CARDINALS: [u8; 4] = [EXIT_N, EXIT_E, EXIT_S, EXIT_W];

#[derive(Clone, Debug)]
pub struct DrlgTileDef {
    pub scene_sno: i32,
    pub area_key: String,
    pub exit_mask: u8,
    pub role: SceneRole,
}

#[derive(Clone, Debug)]
pub struct DrlgPlacement {
    pub pool_idx: usize,
    pub scene_sno: i32,
    pub area_key: String,
    pub gx: i32,
    pub gy: i32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub role: SceneRole,
}

#[derive(Clone, Debug)]
pub struct DrlgLayout {
    pub seed: u64,
    pub placements: Vec<DrlgPlacement>,
    pub entrance_idx: usize,
    pub exit_idx: usize,
}

impl DrlgLayout {
    /// Re-space placements for tiles `size` world units wide (layouts are generated on a
    /// [`DRLG_TILE_SIZE`] grid; outdoor tilesets use smaller tiles).
    pub fn with_tile_size(mut self, size: f32) -> Self {
        if size > 0.0 && (size - DRLG_TILE_SIZE).abs() > 0.01 {
            let k = size / DRLG_TILE_SIZE;
            for p in &mut self.placements {
                p.origin_x *= k;
                p.origin_y *= k;
            }
        }
        self
    }

    /// Compact fingerprint of `(gx, gy, scene_sno)` useful for verifying distinct seeds produce
    /// genuinely distinct dungeon layouts.
    pub fn signature(&self) -> u64 {
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        for p in &self.placements {
            for v in [p.gx as u64, p.gy as u64, p.scene_sno as u64] {
                h ^= v;
                h = h.wrapping_mul(0x1000_0000_01B3);
            }
        }
        h
    }
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            0
        } else {
            (self.next_u64() as usize) % bound
        }
    }
}

/// Generate a connected dungeon layout from `pool` targeting `target_rooms` stitched tiles.
/// Retries with derived seeds if a candidate layout does not yield a connected multi-tile graph.
pub fn generate_dungeon(
    pool: &[DrlgTileDef],
    seed: u64,
    target_rooms: usize,
) -> Result<DrlgLayout, String> {
    if pool.is_empty() {
        return Err("DRLG tile pool is empty".into());
    }
    let want = target_rooms.clamp(1, 16);
    for attempt in 0..32u64 {
        let derived = seed.wrapping_add(attempt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        if let Some(layout) = try_generate(pool, derived, want) {
            if layout.placements.len() >= want.min(2) || pool.len() == 1 {
                return Ok(layout);
            }
        }
    }
    // Guaranteed single-tile fallback using the best entrance or first tile.
    let idx = pick_entrance(pool, &mut Rng::new(seed));
    let t = &pool[idx];
    Ok(DrlgLayout {
        seed,
        placements: vec![DrlgPlacement {
            pool_idx: idx,
            scene_sno: t.scene_sno,
            area_key: t.area_key.clone(),
            gx: 0,
            gy: 0,
            origin_x: 0.0,
            origin_y: 0.0,
            role: SceneRole::Entrance,
        }],
        entrance_idx: 0,
        exit_idx: 0,
    })
}

fn pick_entrance(pool: &[DrlgTileDef], rng: &mut Rng) -> usize {
    let preferred: Vec<usize> = pool
        .iter()
        .enumerate()
        .filter(|(_, t)| t.role == SceneRole::Entrance && t.exit_mask != 0)
        .map(|(i, _)| i)
        .collect();
    if !preferred.is_empty() {
        return preferred[rng.usize(preferred.len())];
    }
    let open: Vec<usize> = pool
        .iter()
        .enumerate()
        .filter(|(_, t)| t.exit_mask.count_ones() >= 2)
        .map(|(i, _)| i)
        .collect();
    if !open.is_empty() {
        return open[rng.usize(open.len())];
    }
    let any_open: Vec<usize> = pool
        .iter()
        .enumerate()
        .filter(|(_, t)| t.exit_mask != 0)
        .map(|(i, _)| i)
        .collect();
    if !any_open.is_empty() {
        return any_open[rng.usize(any_open.len())];
    }
    rng.usize(pool.len())
}

fn try_generate(pool: &[DrlgTileDef], seed: u64, want: usize) -> Option<DrlgLayout> {
    let mut rng = Rng::new(seed);
    let mut grid: HashMap<(i32, i32), usize> = HashMap::new(); // (gx, gy) -> pool_idx
    let mut roles: HashMap<(i32, i32), SceneRole> = HashMap::new();
    let mut frontier: Vec<(i32, i32)> = Vec::new();
    let mut frontier_set: HashSet<(i32, i32)> = HashSet::new();

    let start_idx = pick_entrance(pool, &mut rng);
    grid.insert((0, 0), start_idx);
    roles.insert((0, 0), SceneRole::Entrance);
    push_neighbors(
        0,
        0,
        pool[start_idx].exit_mask,
        &grid,
        &mut frontier,
        &mut frontier_set,
    );

    let mut used_counts: HashMap<usize, usize> = HashMap::new();
    *used_counts.entry(start_idx).or_insert(0) += 1;

    while grid.len() < want && !frontier.is_empty() {
        let fi = rng.usize(frontier.len());
        let (cx, cy) = frontier.swap_remove(fi);
        frontier_set.remove(&(cx, cy));
        if grid.contains_key(&(cx, cy)) {
            continue;
        }
        let (req_open, req_closed) = neighbor_constraints(cx, cy, &grid, pool);
        let remaining = want.saturating_sub(grid.len());
        let prefer_cap = remaining <= 1;
        let Some(chosen) = pick_tile(
            pool,
            req_open,
            req_closed,
            prefer_cap,
            &used_counts,
            &mut rng,
        ) else {
            continue;
        };
        grid.insert((cx, cy), chosen);
        roles.insert((cx, cy), pool[chosen].role);
        *used_counts.entry(chosen).or_insert(0) += 1;
        if grid.len() < want {
            push_neighbors(
                cx,
                cy,
                pool[chosen].exit_mask,
                &grid,
                &mut frontier,
                &mut frontier_set,
            );
        }
    }

    // Build ordered placements and verify BFS connectivity from (0, 0) via matching exits.
    let mut coords: Vec<(i32, i32)> = grid.keys().copied().collect();
    coords.sort();
    let coord_to_idx: HashMap<(i32, i32), usize> =
        coords.iter().enumerate().map(|(i, &c)| (c, i)).collect();
    let entrance_idx = *coord_to_idx.get(&(0, 0))?;

    let mut dist = vec![usize::MAX; coords.len()];
    let mut q = VecDeque::new();
    dist[entrance_idx] = 0;
    q.push_back(entrance_idx);
    while let Some(u) = q.pop_front() {
        let (ux, uy) = coords[u];
        let umask = pool[grid[&(ux, uy)]].exit_mask;
        for bit in CARDINALS {
            if (umask & bit) == 0 {
                continue;
            }
            let (dx, dy) = exit_delta(bit);
            let nb = (ux + dx, uy + dy);
            if let Some(&v) = coord_to_idx.get(&nb) {
                let vmask = pool[grid[&nb]].exit_mask;
                if (vmask & opposite_exit(bit)) != 0 && dist[v] == usize::MAX {
                    dist[v] = dist[u] + 1;
                    q.push_back(v);
                }
            }
        }
    }

    // Keep only the connected component reachable from entrance, picking farthest tile as exit.
    let mut placements = Vec::new();
    let mut new_entrance = 0usize;
    let mut new_exit = 0usize;
    let mut best_d = 0usize;
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    for (i, &(gx, gy)) in coords.iter().enumerate() {
        if dist[i] == usize::MAX {
            continue;
        }
        min_x = min_x.min(gx);
        min_y = min_y.min(gy);
    }
    for (i, &(gx, gy)) in coords.iter().enumerate() {
        if dist[i] == usize::MAX {
            continue;
        }
        let pool_idx = grid[&(gx, gy)];
        let t = &pool[pool_idx];
        let out_i = placements.len();
        if i == entrance_idx {
            new_entrance = out_i;
        }
        if dist[i] >= best_d && i != entrance_idx {
            best_d = dist[i];
            new_exit = out_i;
        }
        placements.push(DrlgPlacement {
            pool_idx,
            scene_sno: t.scene_sno,
            area_key: t.area_key.clone(),
            gx: gx - min_x,
            gy: gy - min_y,
            origin_x: (gx - min_x) as f32 * DRLG_TILE_SIZE,
            origin_y: (gy - min_y) as f32 * DRLG_TILE_SIZE,
            role: *roles.get(&(gx, gy)).unwrap_or(&t.role),
        });
    }
    if placements.is_empty() {
        return None;
    }
    if placements.len() > 1 && new_exit == new_entrance {
        new_exit = placements.len() - 1;
    }
    placements[new_entrance].role = SceneRole::Entrance;
    if new_exit != new_entrance {
        placements[new_exit].role = SceneRole::Exit;
    }
    Some(DrlgLayout {
        seed,
        placements,
        entrance_idx: new_entrance,
        exit_idx: new_exit,
    })
}

fn push_neighbors(
    gx: i32,
    gy: i32,
    mask: u8,
    grid: &HashMap<(i32, i32), usize>,
    frontier: &mut Vec<(i32, i32)>,
    frontier_set: &mut HashSet<(i32, i32)>,
) {
    for bit in CARDINALS {
        if (mask & bit) == 0 {
            continue;
        }
        let (dx, dy) = exit_delta(bit);
        let nb = (gx + dx, gy + dy);
        if !grid.contains_key(&nb) && frontier_set.insert(nb) {
            frontier.push(nb);
        }
    }
}

fn neighbor_constraints(
    gx: i32,
    gy: i32,
    grid: &HashMap<(i32, i32), usize>,
    pool: &[DrlgTileDef],
) -> (u8, u8) {
    let mut req_open = 0u8;
    let mut req_closed = 0u8;
    for bit in CARDINALS {
        let (dx, dy) = exit_delta(bit);
        if let Some(&nidx) = grid.get(&(gx + dx, gy + dy)) {
            let nmask = pool[nidx].exit_mask;
            if (nmask & opposite_exit(bit)) != 0 {
                req_open |= bit;
            } else {
                req_closed |= bit;
            }
        }
    }
    (req_open, req_closed)
}

fn pick_tile(
    pool: &[DrlgTileDef],
    req_open: u8,
    req_closed: u8,
    prefer_cap: bool,
    used: &HashMap<usize, usize>,
    rng: &mut Rng,
) -> Option<usize> {
    let mut strict = Vec::new();
    let mut relaxed = Vec::new();
    for (i, t) in pool.iter().enumerate() {
        if t.role == SceneRole::Filler || t.role == SceneRole::Entrance {
            continue;
        }
        if (t.exit_mask & req_open) != req_open {
            continue;
        }
        if (t.exit_mask & req_closed) == 0 {
            strict.push(i);
        } else {
            relaxed.push(i);
        }
    }
    let cands = if !strict.is_empty() {
        strict
    } else if !relaxed.is_empty() {
        relaxed
    } else {
        // Fallback: allow Entrance tiles too if they satisfy req_open.
        pool.iter()
            .enumerate()
            .filter(|(_, t)| t.role != SceneRole::Filler && (t.exit_mask & req_open) == req_open)
            .map(|(i, _)| i)
            .collect()
    };
    if cands.is_empty() {
        return None;
    }
    // Score candidates: prefer least-used, prefer DeadEnd/Exit when capping, prefer 2-3 exits when expanding.
    let mut best_score = i32::MIN;
    let mut top = Vec::new();
    for &i in &cands {
        let t = &pool[i];
        let u = *used.get(&i).unwrap_or(&0) as i32;
        let deg = t.exit_mask.count_ones() as i32;
        let role_bonus = if prefer_cap {
            match t.role {
                SceneRole::Exit => 12,
                SceneRole::DeadEnd => 10,
                _ => -deg * 2,
            }
        } else {
            match t.role {
                SceneRole::Hall | SceneRole::Normal => 6 + deg.min(3),
                SceneRole::Exit => 2,
                SceneRole::DeadEnd => -4,
                _ => 0,
            }
        };
        let score = role_bonus - u * 5;
        if score > best_score {
            best_score = score;
            top.clear();
            top.push(i);
        } else if score >= best_score - 2 {
            top.push(i);
        }
    }
    Some(top[rng.usize(top.len())])
}

/// Check whether `goal` is reachable from `start` over actual stitched `NavWorld` walkable cells.
/// Uses a `step`-cell stride BFS (`step = 2` = 5.0 units) for speed and falls back to `step = 1`.
pub fn verify_nav_connected(nav: &NavWorld, start: [f32; 2], goal: [f32; 2]) -> bool {
    if nav.tiles.is_empty() {
        return false;
    }
    bfs_nav(nav, start, goal, 2) || bfs_nav(nav, start, goal, 1)
}

fn bfs_nav(nav: &NavWorld, start: [f32; 2], goal: [f32; 2], step: i32) -> bool {
    let cell = NAV_CELL_SIZE * step as f32;
    let to_key = |p: [f32; 2]| -> (i32, i32) {
        ((p[0] / cell).floor() as i32, (p[1] / cell).floor() as i32)
    };
    let to_world =
        |k: (i32, i32)| -> [f32; 2] { [(k.0 as f32 + 0.5) * cell, (k.1 as f32 + 0.5) * cell] };
    let s = to_key(start);
    let g = to_key(goal);
    if s == g {
        return true;
    }
    let mut visited = HashSet::with_capacity(4096);
    let mut q = VecDeque::with_capacity(1024);
    visited.insert(s);
    q.push_back(s);
    let max_visits = if step == 1 { 45_000 } else { 15_000 };
    while let Some((x, y)) = q.pop_front() {
        if visited.len() > max_visits {
            return false;
        }
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let nk = (x + dx, y + dy);
            if nk == g
                || ((nk.0 - g.0).abs() + (nk.1 - g.1).abs() <= 1
                    && nav.is_walkable(to_world(nk)[0], to_world(nk)[1]))
            {
                return true;
            }
            if !visited.insert(nk) {
                continue;
            }
            let wp = to_world(nk);
            if nav.is_walkable(wp[0], wp[1]) {
                q.push_back(nk);
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pool() -> Vec<DrlgTileDef> {
        vec![
            DrlgTileDef {
                scene_sno: 1,
                area_key: "t_ent".into(),
                exit_mask: EXIT_E | EXIT_S,
                role: SceneRole::Entrance,
            },
            DrlgTileDef {
                scene_sno: 2,
                area_key: "t_ew".into(),
                exit_mask: EXIT_E | EXIT_W,
                role: SceneRole::Hall,
            },
            DrlgTileDef {
                scene_sno: 3,
                area_key: "t_ns".into(),
                exit_mask: EXIT_N | EXIT_S,
                role: SceneRole::Hall,
            },
            DrlgTileDef {
                scene_sno: 4,
                area_key: "t_nsew".into(),
                exit_mask: EXIT_N | EXIT_E | EXIT_S | EXIT_W,
                role: SceneRole::Normal,
            },
            DrlgTileDef {
                scene_sno: 5,
                area_key: "t_ne".into(),
                exit_mask: EXIT_N | EXIT_E,
                role: SceneRole::Normal,
            },
            DrlgTileDef {
                scene_sno: 6,
                area_key: "t_sw".into(),
                exit_mask: EXIT_S | EXIT_W,
                role: SceneRole::Normal,
            },
            DrlgTileDef {
                scene_sno: 7,
                area_key: "t_w_exit".into(),
                exit_mask: EXIT_W,
                role: SceneRole::Exit,
            },
            DrlgTileDef {
                scene_sno: 8,
                area_key: "t_n_end".into(),
                exit_mask: EXIT_N,
                role: SceneRole::DeadEnd,
            },
            DrlgTileDef {
                scene_sno: 9,
                area_key: "t_e_end".into(),
                exit_mask: EXIT_E,
                role: SceneRole::DeadEnd,
            },
            DrlgTileDef {
                scene_sno: 10,
                area_key: "t_s_end".into(),
                exit_mask: EXIT_S,
                role: SceneRole::DeadEnd,
            },
        ]
    }

    #[test]
    fn generates_deterministic_connected_dungeons() {
        let pool = sample_pool();
        let a = generate_dungeon(&pool, 42, 5).unwrap();
        let b = generate_dungeon(&pool, 42, 5).unwrap();
        assert_eq!(a.signature(), b.signature());
        assert_eq!(a.placements.len(), 5);
        assert_ne!(a.entrance_idx, a.exit_idx);

        let mut sigs = HashSet::new();
        for seed in 1..=10 {
            let l = generate_dungeon(&pool, seed, 5).unwrap();
            assert!(
                l.placements.len() >= 4,
                "seed {seed} too small: {}",
                l.placements.len()
            );
            sigs.insert(l.signature());
        }
        assert!(
            sigs.len() >= 3,
            "expected varied layouts across 10 seeds, got {}",
            sigs.len()
        );
    }
}
