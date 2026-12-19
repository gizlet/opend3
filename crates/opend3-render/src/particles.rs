//! Pooled CPU particle system with strict handheld budgets (`256` on RK3326, `512` on desktop).
//!
//! Emits into a compact `ParticleQuad` slice rendered in a single batched additive draw call,
//! supporting camera-facing billboards, vertical streaks (rain/embers), ground-flat shockwaves,
//! melee slash arcs, projectile ribbons, death bursts, and elemental VFX blueprint replays.

pub const MAX_PARTICLES_HANDHELD: usize = 256;
pub const MAX_PARTICLES_DESKTOP: usize = 512;

/// Tile indices inside the `4×4` `512×512` CASC VFX atlas (`fx/atlas`).
pub mod fx_tile {
    pub const GLOW: u8 = 0;
    pub const RING: u8 = 1;
    pub const FIRE_CLOUD: u8 = 2;
    pub const SMOKE: u8 = 3;
    pub const SPARKS: u8 = 4;
    pub const HIT_SPARK: u8 = 5;
    pub const SLASH_TRAIL: u8 = 6;
    pub const WHIRLWIND: u8 = 7;
    pub const ARCANE_TRAIL: u8 = 8;
    pub const LIGHTNING: u8 = 9;
    pub const BLOOD_SPRAY: u8 = 10;
    pub const BLOOD_DECAL: u8 = 11;
    pub const SCORCH_DECAL: u8 = 12;
    pub const DUST: u8 = 13;
    pub const BONE_SHARD: u8 = 14;
    pub const SOFT_GLOW: u8 = 15;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParticleOrient {
    Billboard,
    /// Orient vertically in world Z (rain streaks, rising embers, lightning).
    Vertical,
    /// Flat on the world XY ground plane (shockwaves, impact rings, scorch glow).
    Ground,
    /// Swept 3D curved weapon ribbon segment aligned along `yaw` (radians around +Z).
    Ribbon {
        yaw: f32,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct ParticleQuad {
    pub pos: [f32; 3],
    pub width: f32,
    pub height: f32,
    pub color: [u8; 4],
    pub orient: ParticleOrient,
    pub fx_tile: u8,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: [f32; 3],
    vel: [f32; 3],
    width: f32,
    height: f32,
    grow: f32,
    age: f32,
    max_age: f32,
    gravity: f32,
    floor_z: Option<f32>,
    color: [f32; 4],
    orient: ParticleOrient,
    fx_tile: u8,
}

pub struct ParticleSystem {
    items: Vec<Particle>,
    max_particles: usize,
    rng: u64,
    rain_accum: f32,
    mote_accum: f32,
}

impl ParticleSystem {
    pub fn new(max_particles: usize) -> Self {
        let cap = max_particles.clamp(16, MAX_PARTICLES_DESKTOP);
        Self {
            items: Vec::with_capacity(cap),
            max_particles: cap,
            rng: 0xD1B5_4A32_D192_ED03,
            rain_accum: 0.0,
            mote_accum: 0.0,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn max_particles(&self) -> usize {
        self.max_particles
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.rain_accum = 0.0;
        self.mote_accum = 0.0;
    }

    #[inline]
    fn rand_f32(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn push(&mut self, p: Particle) {
        if self.items.len() >= self.max_particles {
            self.items.swap_remove(0);
        }
        self.items.push(p);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_burst(
        &mut self,
        pos: [f32; 3],
        count: usize,
        speed: f32,
        size: f32,
        life: f32,
        color: [f32; 4],
        gravity: f32,
    ) {
        self.emit_burst_tile(
            pos,
            count,
            speed,
            size,
            life,
            color,
            gravity,
            fx_tile::SPARKS,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_burst_tile(
        &mut self,
        pos: [f32; 3],
        count: usize,
        speed: f32,
        size: f32,
        life: f32,
        color: [f32; 4],
        gravity: f32,
        tile: u8,
        floor_z: Option<f32>,
    ) {
        for _ in 0..count {
            let ang = self.rand_f32() * std::f32::consts::TAU;
            let spd = speed * (0.45 + self.rand_f32() * 0.75);
            let vz = speed * (0.25 + self.rand_f32() * 0.65);
            let s = size * (0.65 + self.rand_f32() * 0.65);
            let max_age = (life * (0.65 + self.rand_f32() * 0.55)).max(0.08);
            self.push(Particle {
                pos,
                vel: [ang.cos() * spd, ang.sin() * spd, vz],
                width: s,
                height: s,
                grow: 0.0,
                age: 0.0,
                max_age,
                gravity,
                floor_z,
                color,
                orient: ParticleOrient::Billboard,
                fx_tile: tile,
            });
        }
    }

    /// Expanding ground-flat shockwave flash for slams, crits, and explosions.
    pub fn emit_shockwave(
        &mut self,
        pos: [f32; 3],
        start_r: f32,
        grow_rate: f32,
        life: f32,
        color: [f32; 4],
    ) {
        self.push(Particle {
            pos: [pos[0], pos[1], pos[2] + 0.36],
            vel: [0.0; 3],
            width: start_r * 2.0,
            height: start_r * 2.0,
            grow: grow_rate * 2.0,
            age: 0.0,
            max_age: life.max(0.08),
            gravity: 0.0,
            floor_z: None,
            color,
            orient: ParticleOrient::Ground,
            fx_tile: fx_tile::RING,
        });
    }

    /// Continuous curved 3D weapon slash ribbon + trailing sparks.
    pub fn emit_slash_arc(
        &mut self,
        origin: [f32; 3],
        yaw: f32,
        arc_rad: f32,
        radius: f32,
        color: [f32; 4],
    ) {
        let steps = 10usize;
        let half = arc_rad * 0.5;
        let tile = if arc_rad > 3.5 {
            fx_tile::WHIRLWIND
        } else {
            fx_tile::SLASH_TRAIL
        };
        let seg_len = (radius * arc_rad / steps as f32).max(1.8) * 1.45;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let a = yaw - half + arc_rad * t;
            let swell = (t * std::f32::consts::PI).sin();
            let r = radius * (0.76 + 0.24 * swell);
            let px = origin[0] + a.cos() * r;
            let py = origin[1] + a.sin() * r;
            let pz = origin[2] + 3.1 + (t - 0.5) * 1.1;
            self.push(Particle {
                pos: [px, py, pz],
                vel: [a.cos() * 3.8, a.sin() * 3.8, 0.8],
                width: seg_len,
                height: 1.55 + 1.15 * swell,
                grow: -1.8,
                age: 0.0,
                max_age: 0.22 + t * 0.08,
                gravity: 0.0,
                floor_z: None,
                color: [color[0], color[1], color[2], (color[3] * 1.05).min(1.0)],
                orient: ParticleOrient::Ribbon { yaw: a },
                fx_tile: tile,
            });
            if i % 2 == 1 {
                self.push(Particle {
                    pos: [px, py, pz + 0.25],
                    vel: [a.cos() * 8.5, a.sin() * 8.5, 3.2],
                    width: 1.05,
                    height: 1.05,
                    grow: -1.2,
                    age: 0.0,
                    max_age: 0.24,
                    gravity: 9.0,
                    floor_z: None,
                    color: [1.0, 0.92, 0.68, 0.88],
                    orient: ParticleOrient::Billboard,
                    fx_tile: fx_tile::SPARKS,
                });
            }
        }
    }

    /// Crisp directional impact burst (CASC hit sparks + blood mist + shockwave ring on crit).
    pub fn emit_hit_burst(&mut self, pos: [f32; 3], color: [f32; 4], is_crit: bool) {
        let n = if is_crit { 14 } else { 7 };
        let spd = if is_crit { 20.0 } else { 12.5 };
        let sz = if is_crit { 1.45 } else { 0.92 };
        self.emit_burst_tile(
            [pos[0], pos[1], pos[2] + 3.8],
            n,
            spd,
            sz,
            if is_crit { 0.36 } else { 0.24 },
            if is_crit {
                [1.0, 0.92, 0.42, 0.98]
            } else {
                color
            },
            18.0,
            if is_crit {
                fx_tile::HIT_SPARK
            } else {
                fx_tile::SPARKS
            },
            Some(pos[2] + 0.25),
        );
        self.emit_burst_tile(
            [pos[0], pos[1], pos[2] + 3.4],
            if is_crit { 5 } else { 2 },
            9.0,
            if is_crit { 1.35 } else { 0.95 },
            0.30,
            [0.95, 0.16, 0.14, 0.85],
            14.0,
            fx_tile::BLOOD_SPRAY,
            None,
        );
        if is_crit {
            self.emit_shockwave(pos, 1.4, 24.0, 0.26, [1.0, 0.86, 0.35, 0.84]);
        }
    }

    /// Multi-stage death shatter & gib burst: gravity-bouncing bone shards (skeletons) or
    /// crimson blood chunks/mist (flesh), billowing smoke/fire cloud, and dramatic shockwave.
    pub fn emit_death_burst(&mut self, pos: [f32; 3], is_skeleton: bool, is_boss: bool) {
        let floor = Some(pos[2] + 0.35);
        let (core, accent, gib_tile) = if is_boss {
            (
                [1.0, 0.72, 0.24, 0.88],
                [0.42, 0.82, 1.0, 0.55],
                fx_tile::BONE_SHARD,
            )
        } else if is_skeleton {
            (
                [0.92, 0.82, 0.58, 0.76],
                [0.42, 0.74, 0.96, 0.42],
                fx_tile::BONE_SHARD,
            )
        } else {
            (
                [0.90, 0.14, 0.12, 0.82],
                [1.0, 0.42, 0.16, 0.48],
                fx_tile::BLOOD_SPRAY,
            )
        };
        let count = if is_boss { 26 } else { 12 };
        self.emit_burst_tile(
            [pos[0], pos[1], pos[2] + 3.4],
            count,
            if is_boss { 26.0 } else { 16.5 },
            if is_boss { 1.65 } else { 0.95 },
            if is_boss { 0.84 } else { 0.52 },
            core,
            26.0,
            gib_tile,
            floor,
        );
        self.emit_burst_tile(
            [pos[0], pos[1], pos[2] + 4.0],
            if is_boss { 12 } else { 4 },
            if is_boss { 14.0 } else { 8.5 },
            if is_boss { 1.7 } else { 1.05 },
            if is_boss { 0.82 } else { 0.48 },
            accent,
            -3.0,
            if is_boss {
                fx_tile::FIRE_CLOUD
            } else {
                fx_tile::SMOKE
            },
            None,
        );
        self.emit_shockwave(
            pos,
            if is_boss { 3.0 } else { 1.2 },
            if is_boss { 44.0 } else { 19.0 },
            if is_boss { 0.58 } else { 0.32 },
            core,
        );
    }

    pub fn emit_trail(&mut self, pos: [f32; 3], size: f32, life: f32, color: [f32; 4]) {
        self.emit_trail_tile(pos, size, life, color, fx_tile::FIRE_CLOUD);
    }

    pub fn emit_trail_tile(
        &mut self,
        pos: [f32; 3],
        size: f32,
        life: f32,
        color: [f32; 4],
        tile: u8,
    ) {
        let jx = (self.rand_f32() - 0.5) * 1.2;
        let jy = (self.rand_f32() - 0.5) * 1.2;
        let jz = self.rand_f32() * 1.6;
        let vz = 2.5 + self.rand_f32() * 2.0;
        self.push(Particle {
            pos: [pos[0] + jx, pos[1] + jy, pos[2] + jz],
            vel: [jx * 1.2, jy * 1.2, vz],
            width: size,
            height: size,
            grow: -0.35,
            age: 0.0,
            max_age: life.max(0.08),
            gravity: -1.5,
            floor_z: None,
            color,
            orient: ParticleOrient::Billboard,
            fx_tile: tile,
        });
    }

    pub fn emit_weather(
        &mut self,
        center: [f32; 3],
        rain_rate: f32,
        mote_rate: f32,
        mote_color: [f32; 3],
        dt: f32,
    ) {
        let budget_scale = self.max_particles as f32 / MAX_PARTICLES_DESKTOP as f32;
        if rain_rate > 0.0 {
            self.rain_accum += rain_rate * budget_scale.max(0.45) * dt;
            while self.rain_accum >= 1.0 {
                self.rain_accum -= 1.0;
                let rx = center[0] + (self.rand_f32() - 0.5) * 76.0;
                let ry = center[1] + (self.rand_f32() - 0.5) * 76.0;
                let rz = center[2] + 18.0 + self.rand_f32() * 22.0;
                let vz = -58.0 - self.rand_f32() * 18.0;
                self.push(Particle {
                    pos: [rx, ry, rz],
                    vel: [-6.5, -3.5, vz],
                    width: 0.22,
                    height: 3.4,
                    grow: 0.0,
                    age: 0.0,
                    max_age: 0.62,
                    gravity: 0.0,
                    floor_z: None,
                    color: [0.68, 0.84, 1.0, 0.52],
                    orient: ParticleOrient::Vertical,
                    fx_tile: fx_tile::SOFT_GLOW,
                });
            }
        }
        if mote_rate > 0.0 {
            self.mote_accum += mote_rate * budget_scale.max(0.5) * dt;
            while self.mote_accum >= 1.0 {
                self.mote_accum -= 1.0;
                let rx = center[0] + (self.rand_f32() - 0.5) * 68.0;
                let ry = center[1] + (self.rand_f32() - 0.5) * 68.0;
                let rz = center[2] + 1.0 + self.rand_f32() * 14.0;
                let vx = (self.rand_f32() - 0.5) * 2.4;
                let vy = (self.rand_f32() - 0.5) * 2.4;
                let vz = 1.4 + self.rand_f32() * 1.8;
                let max_age = 1.8 + self.rand_f32() * 1.0;
                self.push(Particle {
                    pos: [rx, ry, rz],
                    vel: [vx, vy, vz],
                    width: 0.72,
                    height: 0.72,
                    grow: 0.0,
                    age: 0.0,
                    max_age,
                    gravity: -0.4,
                    floor_z: None,
                    color: [mote_color[0], mote_color[1], mote_color[2], 0.58],
                    orient: ParticleOrient::Billboard,
                    fx_tile: fx_tile::SOFT_GLOW,
                });
            }
        }
    }

    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        for p in &mut self.items {
            p.age += dt;
            p.vel[2] -= p.gravity * dt;
            p.pos[0] += p.vel[0] * dt;
            p.pos[1] += p.vel[1] * dt;
            p.pos[2] += p.vel[2] * dt;
            if let Some(fz) = p.floor_z {
                if p.pos[2] < fz && p.vel[2] < 0.0 {
                    p.pos[2] = fz;
                    p.vel[2] = -p.vel[2] * 0.42;
                    p.vel[0] *= 0.62;
                    p.vel[1] *= 0.62;
                }
            }
            if p.grow != 0.0 {
                p.width = (p.width + p.grow * dt).max(0.12);
                p.height = (p.height + p.grow * dt).max(0.12);
            }
        }
        self.items.retain(|p| p.age < p.max_age);
    }

    pub fn fill_quads(&self, out: &mut Vec<ParticleQuad>) {
        out.clear();
        out.reserve(self.items.len());
        for p in &self.items {
            let t = (p.age / p.max_age).clamp(0.0, 1.0);
            let fade = match p.orient {
                ParticleOrient::Vertical => (1.0 - t * t).clamp(0.0, 1.0),
                ParticleOrient::Ground => (1.0 - t).powi(2),
                ParticleOrient::Ribbon { .. } => (1.0 - t).powf(1.35).clamp(0.0, 1.0),
                ParticleOrient::Billboard => ((t * 5.0).min(1.0) * (1.0 - t)).clamp(0.0, 1.0),
            };
            let a = (p.color[3] * fade * 255.0).clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            out.push(ParticleQuad {
                pos: p.pos,
                width: p.width,
                height: p.height,
                color: [
                    (p.color[0].clamp(0.0, 1.0) * 255.0) as u8,
                    (p.color[1].clamp(0.0, 1.0) * 255.0) as u8,
                    (p.color[2].clamp(0.0, 1.0) * 255.0) as u8,
                    a,
                ],
                orient: p.orient,
                fx_tile: p.fx_tile,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_handheld_cap_and_expires() {
        let mut ps = ParticleSystem::new(MAX_PARTICLES_HANDHELD);
        ps.emit_burst([0.0; 3], 400, 12.0, 0.8, 0.5, [1.0, 0.6, 0.2, 1.0], 9.8);
        assert_eq!(ps.len(), MAX_PARTICLES_HANDHELD);
        for _ in 0..10 {
            ps.step(0.1);
        }
        assert!(ps.is_empty());
        ps.emit_slash_arc([0.0; 3], 0.0, 1.8, 8.0, [1.0, 0.7, 0.2, 0.9]);
        ps.emit_death_burst([0.0; 3], true, false);
        assert!(!ps.is_empty());
        assert!(ps.len() <= MAX_PARTICLES_HANDHELD);
    }
}
