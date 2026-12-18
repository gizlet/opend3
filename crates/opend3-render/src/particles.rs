//! Pooled CPU particle system with strict handheld budgets (`192` on RK3326, `512` on desktop).
//!
//! Emits into a compact `ParticleQuad` slice rendered in a single batched additive draw call.

pub const MAX_PARTICLES_HANDHELD: usize = 192;
pub const MAX_PARTICLES_DESKTOP: usize = 512;

#[derive(Clone, Copy, Debug)]
pub struct ParticleQuad {
    pub pos: [f32; 3],
    pub width: f32,
    pub height: f32,
    pub color: [u8; 4],
    /// If true, orient quad vertically in world Z (ideal for rain streaks & rising embers).
    pub vertical: bool,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: [f32; 3],
    vel: [f32; 3],
    width: f32,
    height: f32,
    age: f32,
    max_age: f32,
    gravity: f32,
    color: [f32; 4],
    vertical: bool,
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
                age: 0.0,
                max_age,
                gravity,
                color,
                vertical: false,
            });
        }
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
            age: 0.0,
            max_age: life.max(0.08),
            gravity: -1.5,
            color,
            vertical: false,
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
                    age: 0.0,
                    max_age: 0.62,
                    gravity: 0.0,
                    color: [0.68, 0.84, 1.0, 0.52],
                    vertical: true,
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
                    age: 0.0,
                    max_age,
                    gravity: -0.4,
                    color: [mote_color[0], mote_color[1], mote_color[2], 0.58],
                    vertical: false,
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
        }
        self.items.retain(|p| p.age < p.max_age);
    }

    pub fn fill_quads(&self, out: &mut Vec<ParticleQuad>) {
        out.clear();
        out.reserve(self.items.len());
        for p in &self.items {
            let t = (p.age / p.max_age).clamp(0.0, 1.0);
            let fade = if p.vertical {
                (1.0 - t * t).clamp(0.0, 1.0)
            } else {
                ((t * 5.0).min(1.0) * (1.0 - t)).clamp(0.0, 1.0)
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
                vertical: p.vertical,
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
        ps.emit_weather([0.0; 3], 120.0, 40.0, [1.0, 0.8, 0.4], 0.5);
        assert!(!ps.is_empty());
        assert!(ps.len() <= MAX_PARTICLES_HANDHELD);
    }
}
