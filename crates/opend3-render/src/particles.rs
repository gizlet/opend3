//! Pooled CPU particle system with strict handheld budgets (`256` on RK3326, `512` on desktop).
//!
//! Emits into a compact `ParticleQuad` slice rendered in a single batched additive draw call,
//! supporting camera-facing billboards, vertical streaks (rain/embers), ground-flat shockwaves,
//! melee slash arcs, projectile ribbons, death bursts, and elemental VFX blueprint replays.

pub const MAX_PARTICLES_HANDHELD: usize = 256;
pub const MAX_PARTICLES_DESKTOP: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleOrient {
    Billboard,
    /// Orient vertically in world Z (rain streaks, rising embers, lightning).
    Vertical,
    /// Flat on the world XY ground plane (shockwaves, impact rings, scorch glow).
    Ground,
}

#[derive(Clone, Copy, Debug)]
pub struct ParticleQuad {
    pub pos: [f32; 3],
    pub width: f32,
    pub height: f32,
    pub color: [u8; 4],
    pub orient: ParticleOrient,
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
    color: [f32; 4],
    orient: ParticleOrient,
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
                color,
                orient: ParticleOrient::Billboard,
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
            color,
            orient: ParticleOrient::Ground,
        });
    }

    /// Curved sweeping arc of glowing embers representing a melee cleave/slash ribbon.
    pub fn emit_slash_arc(
        &mut self,
        origin: [f32; 3],
        yaw: f32,
        arc_rad: f32,
        radius: f32,
        color: [f32; 4],
    ) {
        let steps = 8usize;
        let half = arc_rad * 0.5;
        for i in 0..steps {
            let t = i as f32 / (steps - 1) as f32;
            let a = yaw - half + arc_rad * t;
            let r = radius * (0.72 + 0.28 * (t * std::f32::consts::PI).sin());
            let px = origin[0] + a.cos() * r;
            let py = origin[1] + a.sin() * r;
            let pz = origin[2] + 3.0 + (t - 0.5) * 1.4;
            let sz = 1.15 + 0.65 * (t * std::f32::consts::PI).sin();
            self.push(Particle {
                pos: [px, py, pz],
                vel: [a.cos() * 4.5, a.sin() * 4.5, 1.8],
                width: sz,
                height: sz * 0.85,
                grow: -1.6,
                age: 0.0,
                max_age: 0.20 + t * 0.06,
                gravity: 2.0,
                color,
                orient: ParticleOrient::Billboard,
            });
        }
    }

    /// Crisp directional impact burst (sparks + tiny shockwave on crit).
    pub fn emit_hit_burst(&mut self, pos: [f32; 3], color: [f32; 4], is_crit: bool) {
        let n = if is_crit { 14 } else { 6 };
        let spd = if is_crit { 20.0 } else { 12.0 };
        let sz = if is_crit { 1.15 } else { 0.72 };
        self.emit_burst(
            [pos[0], pos[1], pos[2] + 3.8],
            n,
            spd,
            sz,
            if is_crit { 0.36 } else { 0.22 },
            if is_crit {
                [1.0, 0.92, 0.42, 0.98]
            } else {
                color
            },
            18.0,
        );
        if is_crit {
            self.emit_shockwave(pos, 1.4, 22.0, 0.24, [1.0, 0.86, 0.35, 0.78]);
        }
    }

    /// Multi-stage death shatter burst (bone shards for skeletons, crimson mist for flesh,
    /// dramatic shockwave + vertical pillar burst for bosses).
    pub fn emit_death_burst(&mut self, pos: [f32; 3], is_skeleton: bool, is_boss: bool) {
        let (core, accent) = if is_boss {
            ([1.0, 0.72, 0.24, 0.96], [0.42, 0.88, 1.0, 0.92])
        } else if is_skeleton {
            ([0.92, 0.88, 0.74, 0.92], [0.48, 0.78, 0.95, 0.72])
        } else {
            ([0.92, 0.14, 0.14, 0.94], [1.0, 0.42, 0.18, 0.78])
        };
        let count = if is_boss { 34 } else { 16 };
        self.emit_burst(
            [pos[0], pos[1], pos[2] + 3.4],
            count,
            if is_boss { 28.0 } else { 17.0 },
            if is_boss { 1.6 } else { 0.98 },
            if is_boss { 0.78 } else { 0.46 },
            core,
            22.0,
        );
        self.emit_burst(
            [pos[0], pos[1], pos[2] + 4.2],
            if is_boss { 18 } else { 6 },
            if is_boss { 18.0 } else { 10.0 },
            if is_boss { 1.3 } else { 0.75 },
            if is_boss { 0.92 } else { 0.52 },
            accent,
            -4.0,
        );
        self.emit_shockwave(
            pos,
            if is_boss { 3.0 } else { 1.2 },
            if is_boss { 42.0 } else { 18.0 },
            if is_boss { 0.55 } else { 0.30 },
            core,
        );
    }

    pub fn emit_trail(&mut self, pos: [f32; 3], size: f32, life: f32, color: [f32; 4]) {
        let jx = (self.rand_f32() - 0.5) * 1.2;
        let jy = (self.rand_f32() - 0.5) * 1.2;
        let jz = self.rand_f32() * 1.6;
        let vz = 2.5 + self.rand_f32() * 2.0;
        self.push(Particle {
            pos: [pos[0] + jx, pos[1] + jy, pos[2] + jz],
            vel: [jx * 1.2, jy * 1.2, vz],
            width: size,
            height: size,
            grow: -0.4,
            age: 0.0,
            max_age: life.max(0.08),
            gravity: -1.5,
            color,
            orient: ParticleOrient::Billboard,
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
                    color: [0.68, 0.84, 1.0, 0.52],
                    orient: ParticleOrient::Vertical,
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
                    color: [mote_color[0], mote_color[1], mote_color[2], 0.58],
                    orient: ParticleOrient::Billboard,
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
