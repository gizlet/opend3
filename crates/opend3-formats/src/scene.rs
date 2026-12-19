//! Parser for SNO `Scene` records (version 171), including `NavGridSquare` height/walkability.

use crate::{
    read_f32, read_i32, read_sno_header, read_u16, read_u32, FormatError, Result, SerData,
    NAV_CELL_SIZE,
};

pub const EXPECTED_SCENE_VERSION: u32 = 171;
pub const NAV_FLAG_ALLOW_WALK: u16 = 0x0001;
const NAV_SQUARE_STRIDE: usize = 8;
const NAV_CELL_STRIDE: usize = 32;

#[derive(Clone, Copy, Debug, Default)]
pub struct NavGridSquare {
    pub height: f32,
    pub flags: u16,
}

impl NavGridSquare {
    #[inline]
    pub fn is_walkable(self) -> bool {
        (self.flags & NAV_FLAG_ALLOW_WALK) != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NavCell {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub flags: u16,
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub version: u32,
    pub sno_id: i32,
    pub squares_x: usize,
    pub squares_y: usize,
    pub nav_squares: Vec<NavGridSquare>,
    pub nav_cells: Vec<NavCell>,
    pub marker_set_snos: Vec<i32>,
    pub appearance_sno: i32,
}

impl Scene {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x220 {
            return Err(FormatError::Invalid("Scene SNO too short".into()));
        }
        let squares_x = read_i32(buf, 0x50)?.max(0) as usize;
        let squares_y = read_i32(buf, 0x54)?.max(0) as usize;
        let ser_sq = SerData::read(buf, 0x64)?;
        let ser_ms = SerData::read(buf, 0xF8)?;
        let n_cells = read_u32(buf, 0x190)? as usize;
        let ser_cells = SerData::read(buf, 0x1A0)?;
        let appearance_sno = read_i32(buf, 0x21C)?;

        let sq_bytes = ser_sq.slice(buf)?;
        let expected_sq = squares_x * squares_y;
        let actual_sq = expected_sq.min(sq_bytes.len() / NAV_SQUARE_STRIDE);
        let mut nav_squares = Vec::with_capacity(actual_sq);
        for i in 0..actual_sq {
            let p = i * NAV_SQUARE_STRIDE;
            nav_squares.push(NavGridSquare {
                height: read_f32(sq_bytes, p)?,
                flags: read_u16(sq_bytes, p + 4)?,
            });
        }

        let ms_bytes = ser_ms.slice(buf).unwrap_or(&[]);
        let mut marker_set_snos = Vec::with_capacity(ms_bytes.len() / 4);
        for i in 0..(ms_bytes.len() / 4) {
            let id = read_i32(ms_bytes, i * 4)?;
            if id > 0 {
                marker_set_snos.push(id);
            }
        }

        let cell_bytes = ser_cells.slice(buf).unwrap_or(&[]);
        let actual_cells = n_cells.min(cell_bytes.len() / NAV_CELL_STRIDE);
        let mut nav_cells = Vec::with_capacity(actual_cells);
        for i in 0..actual_cells {
            let p = i * NAV_CELL_STRIDE;
            nav_cells.push(NavCell {
                min: [
                    read_f32(cell_bytes, p)?,
                    read_f32(cell_bytes, p + 4)?,
                    read_f32(cell_bytes, p + 8)?,
                ],
                max: [
                    read_f32(cell_bytes, p + 12)?,
                    read_f32(cell_bytes, p + 16)?,
                    read_f32(cell_bytes, p + 20)?,
                ],
                flags: read_u16(cell_bytes, p + 24)?,
            });
        }

        Ok(Self {
            version,
            sno_id,
            squares_x,
            squares_y,
            nav_squares,
            nav_cells,
            marker_set_snos,
            appearance_sno,
        })
    }

    pub fn world_width(&self) -> f32 {
        self.squares_x as f32 * NAV_CELL_SIZE
    }

    pub fn world_height(&self) -> f32 {
        self.squares_y as f32 * NAV_CELL_SIZE
    }

    pub fn square_at(&self, lx: f32, ly: f32) -> Option<NavGridSquare> {
        if lx < 0.0 || ly < 0.0 {
            return None;
        }
        let gx = (lx / NAV_CELL_SIZE).floor() as usize;
        let gy = (ly / NAV_CELL_SIZE).floor() as usize;
        if gx >= self.squares_x || gy >= self.squares_y {
            return None;
        }
        self.nav_squares.get(gy * self.squares_x + gx).copied()
    }

    pub fn walkable_count(&self) -> usize {
        self.nav_squares.iter().filter(|s| s.is_walkable()).count()
    }

    /// Find a reasonable walkable spawn point near the centroid of walkable squares.
    pub fn find_spawn_local(&self) -> Option<[f32; 3]> {
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        let mut count = 0usize;
        for gy in 0..self.squares_y {
            for gx in 0..self.squares_x {
                if let Some(sq) = self.nav_squares.get(gy * self.squares_x + gx) {
                    if sq.is_walkable() {
                        sx += (gx as f64 + 0.5) * NAV_CELL_SIZE as f64;
                        sy += (gy as f64 + 0.5) * NAV_CELL_SIZE as f64;
                        count += 1;
                    }
                }
            }
        }
        if count == 0 {
            return None;
        }
        let cx = (sx / count as f64) as f32;
        let cy = (sy / count as f64) as f32;
        // Pick closest walkable square to centroid
        let mut best = None;
        let mut best_d2 = f32::MAX;
        for gy in 0..self.squares_y {
            for gx in 0..self.squares_x {
                if let Some(sq) = self.nav_squares.get(gy * self.squares_x + gx) {
                    if sq.is_walkable() {
                        let px = (gx as f32 + 0.5) * NAV_CELL_SIZE;
                        let py = (gy as f32 + 0.5) * NAV_CELL_SIZE;
                        let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best = Some([px, py, sq.height]);
                        }
                    }
                }
            }
        }
        best
    }

    /// Count walkable `NavGridSquare` cells along the 4 outer border strips `[N, E, S, W]`
    /// (matching `South -> +X`, `East -> +Y`).
    pub fn compute_nav_edge_counts(&self) -> [u16; 4] {
        let mut out = [0u16; 4];
        if self.squares_x < 2 || self.squares_y < 2 {
            return out;
        }
        let sx = self.squares_x;
        let sy = self.squares_y;
        let band = 2usize.min(sx / 2).min(sy / 2);
        // N: x in 0..band
        for gy in 0..sy {
            if (0..band).any(|gx| {
                self.nav_squares
                    .get(gy * sx + gx)
                    .is_some_and(|s| s.is_walkable())
            }) {
                out[0] = out[0].saturating_add(1);
            }
            if ((sx - band)..sx).any(|gx| {
                self.nav_squares
                    .get(gy * sx + gx)
                    .is_some_and(|s| s.is_walkable())
            }) {
                out[2] = out[2].saturating_add(1);
            }
        }
        // E: y in (sy-band)..sy, W: y in 0..band
        for gx in 0..sx {
            if ((sy - band)..sy).any(|gy| {
                self.nav_squares
                    .get(gy * sx + gx)
                    .is_some_and(|s| s.is_walkable())
            }) {
                out[1] = out[1].saturating_add(1);
            }
            if (0..band).any(|gy| {
                self.nav_squares
                    .get(gy * sx + gx)
                    .is_some_and(|s| s.is_walkable())
            }) {
                out[3] = out[3].saturating_add(1);
            }
        }
        out
    }

    /// Compute a cardinal exit bitmask (`EXIT_N | EXIT_E | EXIT_S | EXIT_W`) from actual
    /// border `NavGridSquare` walkability counts (`>= min_cells` walkable border squares).
    pub fn compute_nav_edge_mask(&self, min_cells: u16) -> u8 {
        let counts = self.compute_nav_edge_counts();
        let mut mask = 0u8;
        for (i, &c) in counts.iter().enumerate() {
            if c >= min_cells {
                mask |= 1u8 << i;
            }
        }
        mask
    }
}

/// Parse trailing `_[EW]{east}_[SN]{south}` grid coordinates from a D3 exterior scene name.
/// In D3 world coordinates, South (`S`) maps to `+X` (North `N` to `1 - n` / `-X`) and
/// East (`E`) maps to `+Y` (West `W` to `1 - w` / `-Y`).
pub fn parse_grid_coords(name: &str) -> Option<(i32, i32)> {
    let parts: Vec<&str> = name.split('_').collect();
    if parts.len() < 2 {
        return None;
    }
    let e_part = parts[parts.len() - 2];
    let s_part = parts[parts.len() - 1];
    let east = if let Some(r) = e_part
        .strip_prefix('E')
        .or_else(|| e_part.strip_prefix('e'))
    {
        r.parse::<i32>().ok()?
    } else {
        let r = e_part
            .strip_prefix('W')
            .or_else(|| e_part.strip_prefix('w'))?;
        1 - r.parse::<i32>().ok()?
    };
    let south = if let Some(r) = s_part
        .strip_prefix('S')
        .or_else(|| s_part.strip_prefix('s'))
    {
        r.parse::<i32>().ok()?
    } else {
        let r = s_part
            .strip_prefix('N')
            .or_else(|| s_part.strip_prefix('n'))?;
        1 - r.parse::<i32>().ok()?
    };
    Some((east, south))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exterior_grid_coords() {
        assert_eq!(parse_grid_coords("trOut_Tristram_E10_S15"), Some((10, 15)));
        assert_eq!(parse_grid_coords("trOut_Tristram_E08_S14"), Some((8, 14)));
        assert_eq!(
            parse_grid_coords("trOut_Old_Tristram_E01_N01"),
            Some((1, 0))
        );
        assert_eq!(
            parse_grid_coords("trOut_Old_Tristram_E01_N02"),
            Some((1, -1))
        );
        assert_eq!(parse_grid_coords("trOut_Tristram_E10_S15_mb313"), None);
        assert_eq!(parse_grid_coords("trOut_Tristram_CainsHouse"), None);
    }
}
