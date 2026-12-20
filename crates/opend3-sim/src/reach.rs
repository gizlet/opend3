//! Conservative walking paths. Use cardinal neighbours on the actual tile grids,
//! never diagonal corner cuts, dashes, or jumps across gaps. Non-aligned seams
//! are conservatively excluded. Heights snap on entry just as in step_walk.
use super::{NavTile, NavWorld, NAV_CELL_SIZE};
use std::collections::VecDeque;

/// One bit per loaded square (not per bounding-box cell) plus a bounded frontier.
/// A limit failure rejects the entire query, never returning a partial component.
pub struct NavComponent<'a> {
    nav: &'a NavWorld,
    seen: Vec<Vec<u64>>,
}

fn center(t: &NavTile, i: usize) -> [f32; 3] {
    [
        t.origin_x + (i % t.squares_x) as f32 * NAV_CELL_SIZE + NAV_CELL_SIZE * 0.5,
        t.origin_y + (i / t.squares_x) as f32 * NAV_CELL_SIZE + NAV_CELL_SIZE * 0.5,
        t.squares[i].height,
    ]
}

impl NavWorld {
    fn locate(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.tiles
            .iter()
            .enumerate()
            .find_map(|(k, t)| Some((k, t.cell_index(x, y)?)))
    }

    pub fn component(&self, spawn: [f32; 3]) -> Result<NavComponent<'_>, &'static str> {
        self.flood(spawn, None)
    }

    /// Reconstruct a route on the same cells and seams used by the runtime.
    /// Parent directions are allocated only when an actual walk is requested.
    pub fn walk_route(
        &self,
        start: [f32; 3],
        end: [f32; 3],
    ) -> Result<Vec<[f32; 3]>, &'static str> {
        let mut parents = Vec::new();
        let component = self.flood(start, Some(&mut parents))?;
        if !component.contains(end) {
            return Err("destination outside arrival component");
        }
        let mut cell = self
            .locate(end[0], end[1])
            .ok_or("destination outside map")?;
        let mut path = Vec::new();
        loop {
            if path.len() >= 1 << 20 {
                return Err("walking path exceeds limit");
            }
            let pos = center(&self.tiles[cell.0], cell.1);
            path.push(pos);
            let (dx, dy) = match parents[cell.0][cell.1] {
                0 => break,
                1 => (1., 0.),
                2 => (-1., 0.),
                3 => (0., 1.),
                4 => (0., -1.),
                _ => return Err("invalid path direction"),
            };
            cell = self
                .locate(pos[0] + dx * NAV_CELL_SIZE, pos[1] + dy * NAV_CELL_SIZE)
                .ok_or("broken path seam")?;
        }
        if self.locate(start[0], start[1]) != Some(cell) {
            return Err("path does not reach start");
        }
        path.reverse();
        if path.last() != Some(&end) {
            path.push(end);
        }
        Ok(path)
    }

    fn flood(
        &self,
        spawn: [f32; 3],
        mut parents: Option<&mut Vec<Vec<u8>>>,
    ) -> Result<NavComponent<'_>, &'static str> {
        let mut budget = 64 * 1024 * 1024usize;
        if self.tiles.len() > 16384 {
            return Err("too many NavMesh tiles");
        }
        for t in &self.tiles {
            if t.squares_x.checked_mul(t.squares_y) != Some(t.squares.len())
                || !t.origin_x.is_finite()
                || !t.origin_y.is_finite()
            {
                return Err("invalid NavMesh tile");
            }
            budget = budget
                .checked_sub(t.squares.len())
                .ok_or("NavMesh bitmap limit")?;
        }
        let (k, i) = self
            .locate(spawn[0], spawn[1])
            .ok_or("spawn outside NavMesh")?;
        let sq = self.tiles[k].squares[i];
        if !sq.is_walkable() || !sq.height.is_finite() {
            return Err("blocked NavMesh spawn");
        }
        if let Some(p) = parents.as_deref_mut() {
            p.extend(self.tiles.iter().map(|tile| vec![0; tile.squares.len()]));
        }
        let mut seen: Vec<_> = self
            .tiles
            .iter()
            .map(|t| vec![0u64; t.squares.len().div_ceil(64)])
            .collect();
        // Interior neighbours can be indexed directly unless an earlier tile
        // overlaps this one. At seams always use the runtime first-hit order.
        let overlaps: Vec<_> = self
            .tiles
            .iter()
            .enumerate()
            .map(|(k, t)| {
                self.tiles[..k].iter().any(|p| {
                    p.origin_x < t.origin_x + t.squares_x as f32 * NAV_CELL_SIZE
                        && p.origin_y < t.origin_y + t.squares_y as f32 * NAV_CELL_SIZE
                        && t.origin_x < p.origin_x + p.squares_x as f32 * NAV_CELL_SIZE
                        && t.origin_y < p.origin_y + p.squares_y as f32 * NAV_CELL_SIZE
                })
            })
            .collect();
        seen[k][i / 64] |= 1 << (i % 64);
        let mut queue = VecDeque::from([(k as u32, i as u32)]);
        while let Some((k, i)) = queue.pop_front() {
            let (k, i) = (k as usize, i as usize);
            let t = &self.tiles[k];
            let w = t.squares_x;
            let x = i % w;
            for (dir, (inside, j, dx, dy)) in [
                (x > 0, i.wrapping_sub(1), -1., 0.),
                (x + 1 < w, i + 1, 1., 0.),
                (i >= w, i.wrapping_sub(w), 0., -1.),
                (i + w < t.squares.len(), i + w, 0., 1.),
            ]
            .into_iter()
            .enumerate()
            {
                let (a, b) = if inside && !overlaps[k] {
                    (k, j)
                } else {
                    let [cx, cy, _] = center(t, i);
                    let (nx, ny) = (cx + dx * NAV_CELL_SIZE, cy + dy * NAV_CELL_SIZE);
                    let Some((a, b)) = self.locate(nx, ny) else {
                        continue;
                    };
                    let [tx, ty, _] = center(&self.tiles[a], b);
                    if tx != nx || ty != ny {
                        continue;
                    }
                    (a, b)
                };
                let bits = &mut seen[a][b / 64];
                let mask = 1 << (b % 64);
                let sq = self.tiles[a].squares[b];
                if *bits & mask == 0 && sq.is_walkable() && sq.height.is_finite() {
                    if queue.len() == 1 << 20 {
                        return Err("NavMesh frontier limit");
                    }
                    *bits |= mask;
                    if let Some(p) = parents.as_deref_mut() {
                        p[a][b] = dir as u8 + 1;
                    }
                    queue.push_back((a as u32, b as u32));
                }
            }
        }
        Ok(NavComponent { nav: self, seen })
    }
}

impl NavComponent<'_> {
    pub fn contains(&self, pos: [f32; 3]) -> bool {
        pos.into_iter().all(f32::is_finite)
            && self
                .nav
                .locate(pos[0], pos[1])
                .is_some_and(|(k, i)| self.seen[k][i / 64] & (1 << (i % 64)) != 0)
    }

    pub fn nearest(&self, hint: [f32; 2]) -> Option<[f32; 3]> {
        self.nearest_where(hint, |_| true)
    }

    pub fn nearest_where(
        &self,
        hint: [f32; 2],
        accept: impl Fn([f32; 3]) -> bool,
    ) -> Option<[f32; 3]> {
        let mut best = None;
        let mut distance = f64::INFINITY;
        for (tile, words) in self.nav.tiles.iter().zip(&self.seen) {
            for (n, &word) in words.iter().enumerate() {
                let mut bits = word;
                while bits != 0 {
                    let p = center(tile, n * 64 + bits.trailing_zeros() as usize);
                    bits &= bits - 1;
                    let d = (p[0] as f64 - hint[0] as f64).powi(2)
                        + (p[1] as f64 - hint[1] as f64).powi(2);
                    if d < distance && self.contains(p) && accept(p) {
                        distance = d;
                        best = Some(p);
                    }
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NavGridSquare, PlayerState};
    use opend3_formats::scene::NAV_FLAG_ALLOW_WALK;

    fn row(x: f32, cells: &str) -> NavTile {
        NavTile {
            origin_x: x,
            origin_y: -1.0,
            squares_x: cells.len(),
            squares_y: 1,
            squares: cells
                .bytes()
                .map(|b| NavGridSquare {
                    height: 7.,
                    flags: if b == b'.' { NAV_FLAG_ALLOW_WALK } else { 0 },
                })
                .collect(),
        }
    }

    #[test]
    fn routes_follow_the_collision_grid_across_seams() {
        let mut nav = NavWorld::default();
        nav.push_tile(row(0., "..."));
        nav.push_tile(row(7.5, "..#."));
        let start = [1.25, 0.25, 7.];
        let goal = [11.25, 0.25, 7.];
        let path = nav.walk_route(start, goal).unwrap();
        assert_eq!(path.len(), 5);
        assert_eq!(path.last(), Some(&goal));
        assert_eq!(nav.walk_route(goal, start).unwrap().last(), Some(&start));
        assert!(nav.walk_route(start, [16.25, 1.25, 7.]).is_err());
        assert!(nav.walk_route(start, [f32::INFINITY, 1.25, 7.]).is_err());
    }

    #[test]
    fn sparse_fixed_tiles_cross_only_walkable_seams() {
        let nav = NavWorld {
            tiles: vec![row(-4., ".."), row(1., "..#.."), row(10_000_000., ".")],
        };
        let spawn = nav.find_spawn(Some([-4., 0.])).unwrap();
        let component = nav.component(spawn).unwrap();
        let mut player = PlayerState {
            pos: spawn,
            speed: 10.,
            yaw: 0.,
        };
        for _ in 0..15 {
            assert!(player.step_walk(&nav, 1., 0., 0.05));
            assert!(component.contains(player.pos));
        }
        assert_eq!(component.nearest([10., 0.]), Some(player.pos));
        assert!(nav.is_walkable(10., 0.) && !component.contains([10., 0., 7.]));
        assert!(!component.contains([10_000_001., 0., 7.]));
        assert!(nav.component([7., 0., 7.]).is_err());
        assert!(!component.contains([f32::NAN, 0., 0.]));
    }

    #[test]
    fn first_tile_masks_walkable_underlay_and_bad_dimensions_fail() {
        let mut nav = NavWorld {
            tiles: vec![row(2.5, "#"), row(0., "...")],
        };
        let s = nav.find_spawn(Some([3.75, 0.])).unwrap();
        assert_eq!(s[0], 1.25);
        assert!(!nav.component(s).unwrap().contains([6., 0., 7.]));
        nav.tiles[0].squares_x = usize::MAX;
        nav.tiles[0].squares_y = 2;
        assert!(nav.component(s).is_err());
        assert!(nav.find_spawn(None).is_none());
    }
}
