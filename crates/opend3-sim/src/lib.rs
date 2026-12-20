//! Headless, graphics-free authoritative simulation shared by offline solo play and `opend3-server`.

pub mod combat;
pub mod drlg;
pub mod formula;
pub mod items;
pub mod passives;
pub mod quest;
mod reach;
pub use reach::NavComponent;
pub mod save;
pub mod skills;
pub mod story;

use opend3_formats::scene::{NavGridSquare, Scene};
use opend3_formats::NAV_CELL_SIZE;

#[derive(Clone, Debug)]
pub struct NavTile {
    pub origin_x: f32,
    pub origin_y: f32,
    pub squares_x: usize,
    pub squares_y: usize,
    pub squares: Vec<NavGridSquare>,
}

impl NavTile {
    pub fn from_scene(scene: &Scene, origin_x: f32, origin_y: f32) -> Self {
        Self {
            origin_x,
            origin_y,
            squares_x: scene.squares_x,
            squares_y: scene.squares_y,
            squares: scene.nav_squares.clone(),
        }
    }

    pub fn square_at(&self, wx: f32, wy: f32) -> Option<NavGridSquare> {
        self.squares.get(self.cell_index(wx, wy)?).copied()
    }

    fn cell_index(&self, wx: f32, wy: f32) -> Option<usize> {
        let lx = wx - self.origin_x;
        let ly = wy - self.origin_y;
        if !lx.is_finite() || !ly.is_finite() || lx < 0.0 || ly < 0.0 {
            return None;
        }
        let gx = (lx / NAV_CELL_SIZE).floor() as usize;
        let gy = (ly / NAV_CELL_SIZE).floor() as usize;
        if gx >= self.squares_x || gy >= self.squares_y {
            return None;
        }
        gy.checked_mul(self.squares_x)?.checked_add(gx)
    }
}

#[derive(Clone, Debug, Default)]
pub struct NavWorld {
    pub tiles: Vec<NavTile>,
}

impl NavWorld {
    pub fn push_tile(&mut self, tile: NavTile) {
        self.tiles.push(tile);
    }

    pub fn sample(&self, wx: f32, wy: f32) -> Option<NavGridSquare> {
        for t in &self.tiles {
            if let Some(sq) = t.square_at(wx, wy) {
                return Some(sq);
            }
        }
        None
    }

    pub fn is_walkable(&self, wx: f32, wy: f32) -> bool {
        self.sample(wx, wy).is_some_and(|s| s.is_walkable())
    }

    pub fn height_at(&self, wx: f32, wy: f32) -> Option<f32> {
        self.sample(wx, wy).map(|s| s.height)
    }

    pub fn walkable_count(&self) -> usize {
        self.tiles
            .iter()
            .flat_map(|t| t.squares.iter())
            .filter(|s| s.is_walkable())
            .count()
    }

    /// Run a deterministic headless walk smoke test starting near `hint`.
    /// Verifies the player can move across walkable NavMesh cells, snaps Z to `NavGridSquare.height`,
    /// and never steps onto a non-walkable cell even when pushed hard against walls.
    pub fn run_walk_smoke(
        &self,
        hint: Option<[f32; 2]>,
    ) -> Result<([f32; 3], [f32; 3], f32, usize), String> {
        let spawn = self
            .find_spawn(hint)
            .ok_or_else(|| "no walkable spawn square in NavWorld".to_string())?;
        if !self.is_walkable(spawn[0], spawn[1]) {
            return Err("spawn is not walkable".into());
        }
        let mut player = PlayerState {
            pos: spawn,
            yaw: 0.0,
            speed: 24.0,
        };
        let dirs: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (0.0, -1.0),
            (0.707, 0.707),
            (-0.707, 0.707),
            (-0.707, -0.707),
            (0.707, -0.707),
        ];
        let mut total_dist = 0.0f32;
        let mut wall_blocks = 0usize;
        for &(dx, dy) in &dirs {
            for _ in 0..80 {
                let prev = player.pos;
                let moved = player.step_walk(self, dx, dy, 1.0 / 30.0);
                if !self.is_walkable(player.pos[0], player.pos[1]) {
                    return Err(format!(
                        "player escaped NavMesh to ({:.2},{:.2},{:.2})",
                        player.pos[0], player.pos[1], player.pos[2]
                    ));
                }
                let expected_z = self.height_at(player.pos[0], player.pos[1]).unwrap_or(0.0);
                if (player.pos[2] - expected_z).abs() > 1e-3 {
                    return Err(format!(
                        "player Z mismatch: {:.3} vs nav {:.3}",
                        player.pos[2], expected_z
                    ));
                }
                if moved {
                    total_dist += ((player.pos[0] - prev[0]).powi(2)
                        + (player.pos[1] - prev[1]).powi(2))
                    .sqrt();
                } else {
                    wall_blocks += 1;
                }
            }
        }
        if total_dist < 5.0 {
            return Err(format!(
                "player barely moved ({total_dist:.2} units) from spawn {spawn:?}"
            ));
        }
        Ok((spawn, player.pos, total_dist, wall_blocks))
    }

    /// Find the closest walkable tile-center spawn near `(hint_x, hint_y)`.
    pub fn find_spawn(&self, hint: Option<[f32; 2]>) -> Option<[f32; 3]> {
        if self
            .tiles
            .iter()
            .any(|t| t.squares_x.checked_mul(t.squares_y) != Some(t.squares.len()))
        {
            return None;
        }
        let (hx, hy) = hint.map(|h| (h[0], h[1])).unwrap_or_else(|| {
            let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0usize);
            for t in &self.tiles {
                for gy in 0..t.squares_y {
                    for gx in 0..t.squares_x {
                        if t.squares[gy * t.squares_x + gx].is_walkable() {
                            sx += (t.origin_x + (gx as f32 + 0.5) * NAV_CELL_SIZE) as f64;
                            sy += (t.origin_y + (gy as f32 + 0.5) * NAV_CELL_SIZE) as f64;
                            n += 1;
                        }
                    }
                }
            }
            if n == 0 {
                (0.0, 0.0)
            } else {
                ((sx / n as f64) as f32, (sy / n as f64) as f32)
            }
        });
        let mut best = None;
        let mut best_d2 = f32::MAX;
        for t in &self.tiles {
            for gy in 0..t.squares_y {
                for gx in 0..t.squares_x {
                    let sq = t.squares[gy * t.squares_x + gx];
                    if sq.is_walkable() {
                        let px = t.origin_x + (gx as f32 + 0.5) * NAV_CELL_SIZE;
                        let py = t.origin_y + (gy as f32 + 0.5) * NAV_CELL_SIZE;
                        let d2 = (px - hx) * (px - hx) + (py - hy) * (py - hy);
                        if d2 < best_d2 {
                            // Overlapping tiles use the first sample, including blocked cells.
                            let Some(actual) = self
                                .sample(px, py)
                                .filter(|s| s.is_walkable() && s.height.is_finite())
                            else {
                                continue;
                            };
                            best_d2 = d2;
                            best = Some([px, py, actual.height]);
                        }
                    }
                }
            }
        }
        best
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerState {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub speed: f32,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            pos: [0.0, 0.0, 0.0],
            yaw: 0.0,
            speed: 24.0,
        }
    }
}

impl PlayerState {
    /// Advance horizontal movement along `(dir_x, dir_y)` with axis-separated NavMesh sliding.
    /// Returns `true` if the player moved.
    pub fn step_walk(&mut self, nav: &NavWorld, dir_x: f32, dir_y: f32, dt: f32) -> bool {
        let len = (dir_x * dir_x + dir_y * dir_y).sqrt();
        if len < 1e-4 || dt <= 0.0 {
            return false;
        }
        let scale = if len > 1.0 { 1.0 / len } else { 1.0 };
        let vx = dir_x * scale * self.speed * dt;
        let vy = dir_y * scale * self.speed * dt;
        self.yaw = vy.atan2(vx);

        let orig = self.pos;
        let nx = self.pos[0] + vx;
        let ny = self.pos[1] + vy;
        if let Some(sq) = nav.sample(nx, ny) {
            if sq.is_walkable() {
                self.pos = [nx, ny, sq.height];
                return true;
            }
        }
        // Axis slide fallback
        if let Some(sq) = nav.sample(nx, self.pos[1]) {
            if sq.is_walkable() {
                self.pos = [nx, self.pos[1], sq.height];
            }
        }
        if let Some(sq) = nav.sample(self.pos[0], ny) {
            if sq.is_walkable() {
                self.pos = [self.pos[0], ny, sq.height];
            }
        }
        (self.pos[0] - orig[0]).abs() > 1e-5 || (self.pos[1] - orig[1]).abs() > 1e-5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_formats::scene::NAV_FLAG_ALLOW_WALK;

    #[test]
    fn player_slides_and_respects_nav_walls() {
        let mut squares = vec![NavGridSquare::default(); 4 * 4];
        for gy in 1..=2 {
            for gx in 1..=2 {
                squares[gy * 4 + gx] = NavGridSquare {
                    height: 10.0 + gx as f32,
                    flags: NAV_FLAG_ALLOW_WALK,
                };
            }
        }
        let mut nav = NavWorld::default();
        nav.push_tile(NavTile {
            origin_x: 0.0,
            origin_y: 0.0,
            squares_x: 4,
            squares_y: 4,
            squares,
        });
        let spawn = nav.find_spawn(None).unwrap();
        assert!(nav.is_walkable(spawn[0], spawn[1]));
        let mut p = PlayerState {
            pos: [3.75, 3.75, 11.0],
            yaw: 0.0,
            speed: 10.0,
        };
        assert!(p.step_walk(&nav, 1.0, 0.0, 0.25));
        assert!((p.pos[0] - 6.25).abs() < 1e-3);
        assert!((p.pos[2] - 12.0).abs() < 1e-3);
        // Push into blocked wall x < 2.5
        p.pos = [2.6, 3.75, 11.0];
        assert!(!p.step_walk(&nav, -1.0, 0.0, 0.25));
        assert!(p.pos[0] >= 2.5);
    }
}
