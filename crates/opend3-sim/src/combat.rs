//! Deterministic, graphics-free ARPG combat simulation (hero skills, monster AI,
//! NavMesh-constrained knockback/separation, floating damage popups, and VFX rings).

use opend3_formats::NAV_CELL_SIZE;

use crate::{NavWorld, PlayerState};

pub const HERO_BASE_SPEED: f32 = 27.0;
pub const HERO_WW_SPEED: f32 = 21.0;
pub const HERO_DASH_SPEED: f32 = 86.0;
pub const HERO_DASH_DURATION: f32 = 0.24;
pub const HERO_DASH_COOLDOWN: f32 = 2.8;
pub const HERO_POTION_COOLDOWN: f32 = 8.0;
pub const HERO_CLEAVE_DURATION: f32 = 0.44;
pub const HERO_CLEAVE_HIT_TIME: f32 = 0.17;
pub const HERO_CLEAVE_CHAIN_TIME: f32 = 0.36;
pub const HERO_CLEAVE_RANGE: f32 = 15.5;
pub const HERO_CLEAVE_FURY: f32 = 12.0;
pub const HERO_WW_RANGE: f32 = 14.0;
pub const HERO_WW_FURY_PER_SEC: f32 = 18.0;
pub const HERO_WW_MIN_FURY: f32 = 8.0;
pub const HERO_WW_TICK: f32 = 0.20;
pub const HERO_DASH_FURY: f32 = 15.0;
pub const HERO_RADIUS: f32 = 2.3;

const MONSTER_ATTACK_DURATION: f32 = 0.88;
const MONSTER_ATTACK_HIT_TIME: f32 = 0.40;
const MONSTER_ATTACK_COOLDOWN: f32 = 1.05;
const MONSTER_HIT_STAGGER: f32 = 0.26;
const MONSTER_CORPSE_TTL: f32 = 10.0;

/// Animation state index matching `opend3_pack::ANIM_*` (`0..8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AnimState {
    Idle = 0,
    Run = 1,
    Attack1 = 2,
    Attack2 = 3,
    Whirlwind = 4,
    Dash = 5,
    Hit = 6,
    Death = 7,
}

impl AnimState {
    #[inline]
    pub const fn as_index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn is_looping(self) -> bool {
        matches!(self, Self::Idle | Self::Run | Self::Whirlwind | Self::Dash)
    }

    #[inline]
    pub const fn playback_speed(self) -> f32 {
        match self {
            Self::Attack1 | Self::Attack2 => 1.55,
            Self::Whirlwind => 1.75,
            Self::Dash => 1.4,
            Self::Run => 1.15,
            _ => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MonsterStats {
    pub max_hp: f32,
    pub damage: f32,
    pub move_speed: f32,
    pub radius: f32,
    pub aggro_range: f32,
    pub attack_range: f32,
    pub xp: u32,
}

#[derive(Clone, Debug)]
pub struct HeroSim {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub fury: f32,
    pub max_fury: f32,
    pub level: u32,
    pub xp: u32,
    pub xp_next: u32,
    pub kills: u32,
    pub state: AnimState,
    pub state_time: f32,
    pub cleave_alt: bool,
    pub attack_hit_done: bool,
    pub ww_tick: f32,
    pub dash_timer: f32,
    pub dash_cd: f32,
    pub dash_dir: [f32; 2],
    pub dash_hit_ids: Vec<u32>,
    pub potion_cd: f32,
    pub hit_flash: f32,
    pub invuln_timer: f32,
    pub damage_base: f32,
    pub armor: f32,
}

impl HeroSim {
    pub fn new(spawn: [f32; 3]) -> Self {
        Self {
            pos: spawn,
            yaw: 0.35,
            hp: 320.0,
            max_hp: 320.0,
            fury: 45.0,
            max_fury: 100.0,
            level: 1,
            xp: 0,
            xp_next: 140,
            kills: 0,
            state: AnimState::Idle,
            state_time: 0.0,
            cleave_alt: false,
            attack_hit_done: false,
            ww_tick: 0.0,
            dash_timer: 0.0,
            dash_cd: 0.0,
            dash_dir: [1.0, 0.0],
            dash_hit_ids: Vec::new(),
            potion_cd: 0.0,
            hit_flash: 0.0,
            invuln_timer: 0.0,
            damage_base: 34.0,
            armor: 4.0,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.hp > 0.0 && self.state != AnimState::Death
    }

    pub fn set_state(&mut self, next: AnimState) {
        if self.state != next {
            self.state = next;
            self.state_time = 0.0;
        }
    }

    pub fn full_heal(&mut self) {
        self.hp = self.max_hp;
        self.fury = self.max_fury.max(self.fury);
        self.hit_flash = 0.0;
        self.potion_cd = 0.0;
        self.dash_cd = 0.0;
        if self.state == AnimState::Death {
            self.state = AnimState::Idle;
            self.state_time = 0.0;
        }
    }

    pub fn respawn(&mut self, spawn: [f32; 3]) {
        self.pos = spawn;
        self.hp = self.max_hp;
        self.fury = self.max_fury * 0.5;
        self.state = AnimState::Idle;
        self.state_time = 0.0;
        self.dash_timer = 0.0;
        self.dash_cd = 0.0;
        self.potion_cd = 0.0;
        self.hit_flash = 0.0;
        self.invuln_timer = 1.0;
        self.dash_hit_ids.clear();
    }
}

#[derive(Clone, Debug)]
pub struct MonsterSim {
    pub id: u32,
    pub kind_idx: usize,
    pub is_elite: bool,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub home_pos: [f32; 3],
    pub hp: f32,
    pub max_hp: f32,
    pub radius: f32,
    pub aggro_range: f32,
    pub attack_range: f32,
    pub move_speed: f32,
    pub damage: f32,
    pub xp: u32,
    pub state: AnimState,
    pub state_time: f32,
    pub attack_cd: f32,
    pub attack_hit_done: bool,
    pub hit_flash: f32,
    pub death_timer: f32,
    pub anim_offset: f32,
}

impl MonsterSim {
    #[inline]
    pub fn is_alive(&self) -> bool {
        self.hp > 0.0 && self.state != AnimState::Death
    }

    #[inline]
    pub fn scale(&self) -> f32 {
        if self.is_elite {
            1.24
        } else {
            1.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Normal,
    Crit,
    HeroHit,
    Heal,
    LevelUp,
}

#[derive(Clone, Copy, Debug)]
pub struct DamagePopup {
    pub pos: [f32; 3],
    pub value: i32,
    pub kind: PopupKind,
    pub age: f32,
    pub max_age: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct FxRing {
    pub pos: [f32; 3],
    pub start_r: f32,
    pub end_r: f32,
    pub color: [f32; 4],
    pub age: f32,
    pub max_age: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CombatInput {
    /// World-space desired horizontal move direction (not required to be normalized).
    pub move_x: f32,
    pub move_y: f32,
    pub cleave_pressed: bool,
    pub cleave_held: bool,
    pub whirlwind_held: bool,
    pub dash_pressed: bool,
    pub potion_pressed: bool,
    pub dt: f32,
}

pub struct CombatWorld {
    pub nav: NavWorld,
    pub area_id: String,
    pub is_town: bool,
    pub wave: u32,
    pub hero: HeroSim,
    pub monsters: Vec<MonsterSim>,
    pub popups: Vec<DamagePopup>,
    pub rings: Vec<FxRing>,
    pub target_monster_id: Option<u32>,
    next_id: u32,
    rng: u64,
}

impl CombatWorld {
    pub fn new(
        nav: NavWorld,
        area_id: String,
        spawn: [f32; 3],
        existing_hero: Option<HeroSim>,
    ) -> Self {
        let is_town = matches!(area_id.as_str(), "tristram" | "cain" | "inn");
        let mut hero = existing_hero.unwrap_or_else(|| HeroSim::new(spawn));
        hero.pos = spawn;
        hero.state = AnimState::Idle;
        hero.state_time = 0.0;
        hero.dash_timer = 0.0;
        hero.dash_hit_ids.clear();
        if is_town {
            hero.full_heal();
        }
        Self {
            nav,
            area_id,
            is_town,
            wave: 0,
            hero,
            monsters: Vec::new(),
            popups: Vec::new(),
            rings: Vec::new(),
            target_monster_id: None,
            next_id: 1,
            rng: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn alive_monsters(&self) -> usize {
        self.monsters.iter().filter(|m| m.is_alive()).count()
    }

    fn next_u32(&mut self) -> u32 {
        self.rng = self
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.rng >> 32) as u32
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    /// Deterministically populate walkable monster spawns away from `hero.pos`.
    pub fn spawn_wave(&mut self, table: &[MonsterStats], count: usize) {
        if table.is_empty() || count == 0 {
            return;
        }
        self.wave += 1;
        self.monsters.clear();
        self.target_monster_id = None;
        self.rng ^= (self.wave as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);

        let mut candidates = Vec::new();
        for t in &self.nav.tiles {
            for gy in (1..t.squares_y.saturating_sub(1)).step_by(2) {
                for gx in (1..t.squares_x.saturating_sub(1)).step_by(2) {
                    let sq = t.squares[gy * t.squares_x + gx];
                    if !sq.is_walkable() {
                        continue;
                    }
                    let px = t.origin_x + (gx as f32 + 0.5) * NAV_CELL_SIZE;
                    let py = t.origin_y + (gy as f32 + 0.5) * NAV_CELL_SIZE;
                    let d2 = dist2_xy([px, py], [self.hero.pos[0], self.hero.pos[1]]);
                    if (23.0 * 23.0..=170.0 * 170.0).contains(&d2) {
                        candidates.push([px, py, sq.height]);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return;
        }
        // Sort near-to-far then shuffle within bands so 2-3 enemies are visible near the player
        // right away and the rest line the dungeon further down.
        let hx = self.hero.pos[0];
        let hy = self.hero.pos[1];
        candidates.sort_by(|a, b| {
            let da = dist2_xy([a[0], a[1]], [hx, hy]);
            let db = dist2_xy([b[0], b[1]], [hx, hy]);
            da.total_cmp(&db)
        });

        let near_band = (candidates.len() / 5).max(1);
        for i in (1..near_band).rev() {
            let j = (self.next_u32() as usize) % (i + 1);
            candidates.swap(i, j);
        }
        for i in (near_band..candidates.len()).rev() {
            let span = i - near_band + 1;
            let j = near_band + (self.next_u32() as usize) % span;
            candidates.swap(i, j);
        }

        let mut chosen: Vec<[f32; 3]> = Vec::with_capacity(count);
        for c in candidates {
            if chosen.len() >= count {
                break;
            }
            if chosen
                .iter()
                .all(|p| dist2_xy([p[0], p[1]], [c[0], c[1]]) >= 9.5 * 9.5)
            {
                chosen.push(c);
            }
        }

        let wave_scale = 1.0 + (self.wave.saturating_sub(1) as f32) * 0.22;
        for (idx, pos) in chosen.into_iter().enumerate() {
            let kind_idx = (self.next_u32() as usize) % table.len();
            let st = table[kind_idx];
            let is_elite = idx == count.min(4) || (idx > 0 && idx % 9 == 0);
            let hp_mul = wave_scale * if is_elite { 1.85 } else { 1.0 };
            let dmg_mul = (1.0 + (self.wave.saturating_sub(1) as f32) * 0.14)
                * if is_elite { 1.35 } else { 1.0 };
            let xp_mul = if is_elite { 2.5 } else { 1.0 };
            let yaw = (self.hero.pos[1] - pos[1]).atan2(self.hero.pos[0] - pos[0]);
            let id = self.next_id;
            self.next_id += 1;
            let anim_offset = self.next_f32() * 1.5;
            self.monsters.push(MonsterSim {
                id,
                kind_idx,
                is_elite,
                pos,
                yaw,
                home_pos: pos,
                hp: (st.max_hp * hp_mul).round(),
                max_hp: (st.max_hp * hp_mul).round(),
                radius: st.radius * if is_elite { 1.2 } else { 1.0 },
                aggro_range: st.aggro_range,
                attack_range: st.attack_range * if is_elite { 1.12 } else { 1.0 },
                move_speed: st.move_speed,
                damage: (st.damage * dmg_mul).round(),
                xp: ((st.xp as f32) * wave_scale * xp_mul).round() as u32,
                state: AnimState::Idle,
                state_time: anim_offset,
                attack_cd: 0.2 + anim_offset * 0.3,
                attack_hit_done: false,
                hit_flash: 0.0,
                death_timer: 0.0,
                anim_offset,
            });
        }
        if !self.monsters.is_empty() {
            self.rings.push(FxRing {
                pos: self.hero.pos,
                start_r: 2.0,
                end_r: 16.0,
                color: [0.45, 0.78, 1.0, 0.65],
                age: 0.0,
                max_age: 0.5,
            });
        }
    }

    pub fn spawn_ring(
        &mut self,
        pos: [f32; 3],
        start_r: f32,
        end_r: f32,
        color: [f32; 4],
        max_age: f32,
    ) {
        self.rings.push(FxRing {
            pos,
            start_r,
            end_r,
            color,
            age: 0.0,
            max_age,
        });
    }

    pub fn step(&mut self, input: CombatInput) {
        let dt = input.dt.clamp(0.0, 0.08);
        if dt <= 0.0 {
            return;
        }

        // Age popups & VFX rings
        for p in &mut self.popups {
            p.age += dt;
            p.pos[2] += dt
                * if p.kind == PopupKind::LevelUp {
                    8.5
                } else {
                    6.0
                };
        }
        self.popups.retain(|p| p.age < p.max_age);

        for r in &mut self.rings {
            r.age += dt;
        }
        self.rings.retain(|r| r.age < r.max_age);

        // Cooldowns & timers
        self.hero.dash_cd = (self.hero.dash_cd - dt).max(0.0);
        self.hero.potion_cd = (self.hero.potion_cd - dt).max(0.0);
        self.hero.hit_flash = (self.hero.hit_flash - dt).max(0.0);
        self.hero.invuln_timer = (self.hero.invuln_timer - dt).max(0.0);
        self.hero.state_time += dt;

        if self.hero.is_alive() {
            // Passive gentle fury decay out of combat / small regen in combat? Keep simple: slow regen in town.
            if self.is_town {
                self.hero.hp = (self.hero.hp + self.hero.max_hp * 0.25 * dt).min(self.hero.max_hp);
                self.hero.fury = (self.hero.fury + 20.0 * dt).min(self.hero.max_fury);
            } else {
                self.hero.fury = (self.hero.fury - 1.5 * dt).max(0.0);
            }
            self.step_hero(input, dt);
        }

        self.step_monsters(dt);
        self.resolve_separation();

        // Clear target if dead/gone
        if let Some(tid) = self.target_monster_id {
            if !self.monsters.iter().any(|m| m.id == tid && m.is_alive()) {
                self.target_monster_id = self
                    .nearest_alive_monster(self.hero.pos, 32.0)
                    .map(|i| self.monsters[i].id);
            }
        }
    }

    fn step_hero(&mut self, input: CombatInput, dt: f32) {
        // Potion (usable anytime while alive)
        if input.potion_pressed && self.hero.potion_cd <= 0.0 && self.hero.hp < self.hero.max_hp {
            let heal = (self.hero.max_hp * 0.55).round();
            self.hero.hp = (self.hero.hp + heal).min(self.hero.max_hp);
            self.hero.potion_cd = HERO_POTION_COOLDOWN;
            let p = self.hero.pos;
            self.popups.push(DamagePopup {
                pos: [p[0], p[1], p[2] + 8.5],
                value: heal as i32,
                kind: PopupKind::Heal,
                age: 0.0,
                max_age: 0.85,
            });
            self.spawn_ring(p, 1.5, 10.5, [0.25, 0.95, 0.42, 0.85], 0.36);
        }

        let mlen = (input.move_x * input.move_x + input.move_y * input.move_y).sqrt();
        let has_move = mlen > 0.08;
        let (mx, my) = if has_move {
            (input.move_x / mlen, input.move_y / mlen)
        } else {
            (0.0, 0.0)
        };

        // Start Dash / Furious Charge
        if input.dash_pressed && self.hero.dash_cd <= 0.0 {
            let dir = if has_move {
                [mx, my]
            } else {
                [self.hero.yaw.cos(), self.hero.yaw.sin()]
            };
            self.hero.dash_dir = dir;
            self.hero.yaw = dir[1].atan2(dir[0]);
            self.hero.dash_timer = HERO_DASH_DURATION;
            self.hero.dash_cd = HERO_DASH_COOLDOWN;
            self.hero.invuln_timer = HERO_DASH_DURATION + 0.08;
            self.hero.fury = (self.hero.fury + HERO_DASH_FURY).min(self.hero.max_fury);
            self.hero.dash_hit_ids.clear();
            self.hero.state = AnimState::Dash;
            self.hero.state_time = 0.0;
            self.spawn_ring(self.hero.pos, 1.5, 11.0, [1.0, 0.78, 0.25, 0.9], 0.28);
        }

        // Active Dash
        if self.hero.dash_timer > 0.0 {
            self.hero.dash_timer = (self.hero.dash_timer - dt).max(0.0);
            let dir = self.hero.dash_dir;
            let moved = slide_move(
                &self.nav,
                &mut self.hero.pos,
                dir[0],
                dir[1],
                HERO_DASH_SPEED,
                dt,
            );
            // Slam nearby monsters
            let hpos = self.hero.pos;
            let mut hits = Vec::new();
            for (i, m) in self.monsters.iter().enumerate() {
                if !m.is_alive() || self.hero.dash_hit_ids.contains(&m.id) {
                    continue;
                }
                let r = HERO_RADIUS + m.radius + 4.8;
                if dist2_xy([hpos[0], hpos[1]], [m.pos[0], m.pos[1]]) <= r * r {
                    hits.push((i, m.id));
                }
            }
            for (i, id) in hits {
                self.hero.dash_hit_ids.push(id);
                self.damage_monster(i, self.hero.damage_base * 1.15, dir, 5.5, false);
            }
            if self.hero.dash_timer <= 0.0 || !moved {
                self.hero.dash_timer = 0.0;
                self.hero.set_state(AnimState::Idle);
            }
            return;
        }

        // Whirlwind channel
        let already_ww = self.hero.state == AnimState::Whirlwind;
        let can_ww = input.whirlwind_held
            && self.hero.fury > if already_ww { 0.5 } else { HERO_WW_MIN_FURY };
        if can_ww {
            if !already_ww {
                self.hero.state = AnimState::Whirlwind;
                self.hero.state_time = 0.0;
                self.hero.ww_tick = 0.04; // quick first pulse
            }
            self.hero.fury = (self.hero.fury - HERO_WW_FURY_PER_SEC * dt).max(0.0);
            if has_move {
                slide_move(&self.nav, &mut self.hero.pos, mx, my, HERO_WW_SPEED, dt);
                self.hero.yaw = my.atan2(mx);
            }
            self.hero.ww_tick -= dt;
            if self.hero.ww_tick <= 0.0 {
                self.hero.ww_tick = HERO_WW_TICK;
                let hpos = self.hero.pos;
                self.spawn_ring(hpos, 4.0, HERO_WW_RANGE, [1.0, 0.58, 0.16, 0.72], 0.22);
                let targets = self.monsters_in_radius(hpos, HERO_WW_RANGE);
                for idx in targets {
                    let mp = self.monsters[idx].pos;
                    let (dx, dy) = norm_xy(mp[0] - hpos[0], mp[1] - hpos[1]);
                    self.damage_monster(idx, self.hero.damage_base * 0.74, [dx, dy], 1.4, false);
                }
            }
            return;
        } else if already_ww {
            self.hero.set_state(AnimState::Idle);
        }

        // Active Cleave swing
        let in_cleave = matches!(self.hero.state, AnimState::Attack1 | AnimState::Attack2);
        if in_cleave {
            if !self.hero.attack_hit_done && self.hero.state_time >= HERO_CLEAVE_HIT_TIME {
                self.hero.attack_hit_done = true;
                self.execute_cleave_hit();
            }
            if (input.cleave_pressed || input.cleave_held)
                && self.hero.state_time >= HERO_CLEAVE_CHAIN_TIME
            {
                self.start_cleave(has_move, mx, my);
                return;
            }
            if self.hero.state_time >= HERO_CLEAVE_DURATION {
                self.hero.set_state(AnimState::Idle);
            } else {
                // Allow slight forward lunge / step during recovery
                if has_move && self.hero.state_time > 0.24 {
                    slide_move(
                        &self.nav,
                        &mut self.hero.pos,
                        mx,
                        my,
                        HERO_BASE_SPEED * 0.35,
                        dt,
                    );
                }
                return;
            }
        }

        // Start Cleave
        if input.cleave_pressed || input.cleave_held {
            self.start_cleave(has_move, mx, my);
            return;
        }

        // Normal Run / Idle
        if has_move {
            let moved = slide_move(&self.nav, &mut self.hero.pos, mx, my, HERO_BASE_SPEED, dt);
            self.hero.yaw = my.atan2(mx);
            if moved {
                self.hero.set_state(AnimState::Run);
            } else {
                self.hero.set_state(AnimState::Idle);
            }
        } else {
            self.hero.set_state(AnimState::Idle);
        }
    }

    fn start_cleave(&mut self, has_move: bool, mx: f32, my: f32) {
        if has_move {
            self.hero.yaw = my.atan2(mx);
        }
        // Gentle handheld aim-assist toward nearest enemy in front within 19u
        if let Some(ti) = self.nearest_alive_monster(self.hero.pos, 19.0) {
            let mp = self.monsters[ti].pos;
            let (dx, dy) = norm_xy(mp[0] - self.hero.pos[0], mp[1] - self.hero.pos[1]);
            let dot = dx * self.hero.yaw.cos() + dy * self.hero.yaw.sin();
            if !has_move || dot >= -0.15 {
                self.hero.yaw = dy.atan2(dx);
            }
        }
        self.hero.cleave_alt = !self.hero.cleave_alt;
        self.hero.state = if self.hero.cleave_alt {
            AnimState::Attack1
        } else {
            AnimState::Attack2
        };
        self.hero.state_time = 0.0;
        self.hero.attack_hit_done = false;
    }

    fn execute_cleave_hit(&mut self) {
        let fx = self.hero.yaw.cos();
        let fy = self.hero.yaw.sin();
        let hpos = self.hero.pos;
        let ring_pos = [hpos[0] + fx * 6.0, hpos[1] + fy * 6.0, hpos[2]];
        self.spawn_ring(ring_pos, 2.0, 9.5, [1.0, 0.72, 0.28, 0.80], 0.20);

        let mut hit_any = false;
        let mut targets = Vec::new();
        for (i, m) in self.monsters.iter().enumerate() {
            if !m.is_alive() {
                continue;
            }
            let vx = m.pos[0] - hpos[0];
            let vy = m.pos[1] - hpos[1];
            let d = (vx * vx + vy * vy).sqrt();
            if d <= HERO_CLEAVE_RANGE + m.radius {
                let dot = if d < 0.01 {
                    1.0
                } else {
                    (vx * fx + vy * fy) / d
                };
                if dot >= 0.15 || d <= m.radius + 3.5 {
                    targets.push(i);
                }
            }
        }
        for i in targets {
            hit_any = true;
            let mp = self.monsters[i].pos;
            let (dx, dy) = norm_xy(mp[0] - hpos[0], mp[1] - hpos[1]);
            self.damage_monster(i, self.hero.damage_base, [dx, dy], 3.0, true);
        }
        if hit_any {
            self.hero.fury = (self.hero.fury + HERO_CLEAVE_FURY).min(self.hero.max_fury);
        } else {
            self.hero.fury = (self.hero.fury + HERO_CLEAVE_FURY * 0.35).min(self.hero.max_fury);
        }
    }

    fn damage_monster(
        &mut self,
        idx: usize,
        raw_dmg: f32,
        kb_dir: [f32; 2],
        kb_dist: f32,
        allow_stagger: bool,
    ) {
        let is_crit = self.next_f32() < 0.22;
        let jitter = 0.90 + self.next_f32() * 0.20;
        let dmg = (raw_dmg * jitter * if is_crit { 1.65 } else { 1.0 })
            .round()
            .max(1.0);

        let (mid, mpos, killed, xp) = {
            let m = &mut self.monsters[idx];
            if !m.is_alive() {
                return;
            }
            m.hp = (m.hp - dmg).max(0.0);
            m.hit_flash = 0.12;
            // Wake aggroed monster
            if m.state == AnimState::Idle {
                m.state = AnimState::Run;
                m.state_time = 0.0;
            }
            let kb = if m.is_elite { kb_dist * 0.45 } else { kb_dist };
            if kb > 0.05 {
                let mut p = m.pos;
                slide_move(&self.nav, &mut p, kb_dir[0], kb_dir[1], kb, 1.0);
                m.pos = p;
            }
            if m.hp <= 0.0 {
                m.state = AnimState::Death;
                m.state_time = 0.0;
                m.death_timer = MONSTER_CORPSE_TTL;
                (m.id, m.pos, true, m.xp)
            } else {
                if allow_stagger && !m.is_elite && m.state != AnimState::Attack1 {
                    m.state = AnimState::Hit;
                    m.state_time = 0.0;
                }
                (m.id, m.pos, false, 0)
            }
        };

        self.target_monster_id = Some(mid);
        let jx = (self.next_f32() - 0.5) * 2.4;
        let jy = (self.next_f32() - 0.5) * 2.4;
        self.popups.push(DamagePopup {
            pos: [mpos[0] + jx, mpos[1] + jy, mpos[2] + 7.5],
            value: dmg as i32,
            kind: if is_crit {
                PopupKind::Crit
            } else {
                PopupKind::Normal
            },
            age: 0.0,
            max_age: 0.72,
        });

        if killed {
            self.hero.kills += 1;
            self.hero.xp += xp;
            self.hero.fury = (self.hero.fury + 6.0).min(self.hero.max_fury);
            self.spawn_ring(mpos, 1.0, 7.5, [0.95, 0.25, 0.18, 0.70], 0.30);
            while self.hero.xp >= self.hero.xp_next {
                self.hero.xp -= self.hero.xp_next;
                self.hero.level += 1;
                self.hero.xp_next = ((self.hero.xp_next as f32) * 1.45).round() as u32;
                self.hero.max_hp += 28.0;
                self.hero.hp = self.hero.max_hp;
                self.hero.fury = self.hero.max_fury;
                self.hero.damage_base += 4.5;
                self.hero.armor += 1.5;
                let hp = self.hero.pos;
                self.popups.push(DamagePopup {
                    pos: [hp[0], hp[1], hp[2] + 10.0],
                    value: self.hero.level as i32,
                    kind: PopupKind::LevelUp,
                    age: 0.0,
                    max_age: 1.4,
                });
                self.spawn_ring(hp, 2.0, 22.0, [1.0, 0.90, 0.35, 0.95], 0.65);
            }
        }
    }

    fn step_monsters(&mut self, dt: f32) {
        let hpos = self.hero.pos;
        let hero_alive = self.hero.is_alive();
        let mut wake_points: Vec<[f32; 2]> = Vec::new();
        let mut hero_hits: Vec<f32> = Vec::new();

        for m in &mut self.monsters {
            m.state_time += dt;
            m.hit_flash = (m.hit_flash - dt).max(0.0);
            m.attack_cd = (m.attack_cd - dt).max(0.0);

            if m.state == AnimState::Death {
                m.death_timer -= dt;
                continue;
            }
            if !hero_alive {
                if m.state != AnimState::Idle {
                    m.state = AnimState::Idle;
                    m.state_time = 0.0;
                }
                continue;
            }

            let dx = hpos[0] - m.pos[0];
            let dy = hpos[1] - m.pos[1];
            let d = (dx * dx + dy * dy).sqrt();

            match m.state {
                AnimState::Idle => {
                    if d <= m.aggro_range {
                        m.state = AnimState::Run;
                        m.state_time = 0.0;
                        wake_points.push([m.pos[0], m.pos[1]]);
                    }
                }
                AnimState::Hit => {
                    if m.state_time >= MONSTER_HIT_STAGGER {
                        m.state = AnimState::Run;
                        m.state_time = 0.0;
                    }
                }
                AnimState::Attack1 | AnimState::Attack2 => {
                    if !m.attack_hit_done && m.state_time >= MONSTER_ATTACK_HIT_TIME {
                        m.attack_hit_done = true;
                        if d <= m.attack_range + 2.8 {
                            hero_hits.push(m.damage);
                        }
                    }
                    if m.state_time >= MONSTER_ATTACK_DURATION {
                        m.state = AnimState::Run;
                        m.state_time = 0.0;
                        m.attack_cd = MONSTER_ATTACK_COOLDOWN;
                    }
                }
                AnimState::Run | AnimState::Whirlwind | AnimState::Dash => {
                    if d > m.aggro_range * 1.9 {
                        m.state = AnimState::Idle;
                        m.state_time = 0.0;
                        continue;
                    }
                    if d > 0.05 {
                        m.yaw = dy.atan2(dx);
                    }
                    if d <= m.attack_range && m.attack_cd <= 0.0 {
                        m.state = if (m.id & 1) == 0 {
                            AnimState::Attack1
                        } else {
                            AnimState::Attack2
                        };
                        m.state_time = 0.0;
                        m.attack_hit_done = false;
                    } else if d > m.attack_range * 0.78 {
                        let (nx, ny) = norm_xy(dx, dy);
                        let moved = slide_move(&self.nav, &mut m.pos, nx, ny, m.move_speed, dt);
                        if !moved {
                            // Subtle perpendicular steer around blocked NavMesh corners
                            let sgn = if (m.id & 1) == 0 { 1.0 } else { -1.0 };
                            slide_move(
                                &self.nav,
                                &mut m.pos,
                                -ny * sgn,
                                nx * sgn,
                                m.move_speed * 0.7,
                                dt,
                            );
                        }
                    }
                }
                AnimState::Death => {}
            }
        }

        // Social aggro propagation within pack
        if !wake_points.is_empty() {
            for m in &mut self.monsters {
                if m.state == AnimState::Idle
                    && wake_points
                        .iter()
                        .any(|wp| dist2_xy([m.pos[0], m.pos[1]], *wp) <= 16.0 * 16.0)
                {
                    m.state = AnimState::Run;
                    m.state_time = 0.0;
                }
            }
        }

        // Apply damage to hero
        for raw in hero_hits {
            if !self.hero.is_alive() || self.hero.invuln_timer > 0.0 {
                break;
            }
            let dmg = (raw - self.hero.armor).max(2.0).round();
            self.hero.hp = (self.hero.hp - dmg).max(0.0);
            self.hero.hit_flash = 0.14;
            self.hero.invuln_timer = 0.25;
            let p = self.hero.pos;
            self.popups.push(DamagePopup {
                pos: [p[0], p[1], p[2] + 8.5],
                value: dmg as i32,
                kind: PopupKind::HeroHit,
                age: 0.0,
                max_age: 0.75,
            });
            if self.hero.hp <= 0.0 {
                self.hero.state = AnimState::Death;
                self.hero.state_time = 0.0;
                self.spawn_ring(p, 1.5, 14.0, [0.95, 0.12, 0.12, 0.90], 0.55);
            }
        }

        self.monsters
            .retain(|m| m.state != AnimState::Death || m.death_timer > 0.0);
    }

    fn resolve_separation(&mut self) {
        let n = self.monsters.len();
        for i in 0..n {
            if !self.monsters[i].is_alive() {
                continue;
            }
            for j in (i + 1)..n {
                if !self.monsters[j].is_alive() {
                    continue;
                }
                let dx = self.monsters[j].pos[0] - self.monsters[i].pos[0];
                let dy = self.monsters[j].pos[1] - self.monsters[i].pos[1];
                let min_d = self.monsters[i].radius + self.monsters[j].radius;
                let d2 = dx * dx + dy * dy;
                if d2 < min_d * min_d {
                    let d = d2.sqrt().max(0.01);
                    let push = (min_d - d) * 0.35;
                    let (nx, ny) = (dx / d, dy / d);
                    slide_move(&self.nav, &mut self.monsters[i].pos, -nx, -ny, push, 1.0);
                    slide_move(&self.nav, &mut self.monsters[j].pos, nx, ny, push, 1.0);
                }
            }
            if self.hero.is_alive() {
                let dx = self.monsters[i].pos[0] - self.hero.pos[0];
                let dy = self.monsters[i].pos[1] - self.hero.pos[1];
                let min_d = self.monsters[i].radius + HERO_RADIUS;
                let d2 = dx * dx + dy * dy;
                if d2 < min_d * min_d {
                    let d = d2.sqrt().max(0.01);
                    let push = (min_d - d) * 0.5;
                    slide_move(
                        &self.nav,
                        &mut self.monsters[i].pos,
                        dx / d,
                        dy / d,
                        push,
                        1.0,
                    );
                }
            }
        }
    }

    fn monsters_in_radius(&self, origin: [f32; 3], radius: f32) -> Vec<usize> {
        self.monsters
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.is_alive()
                    && dist2_xy([origin[0], origin[1]], [m.pos[0], m.pos[1]])
                        <= (radius + m.radius).powi(2)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn nearest_alive_monster(&self, origin: [f32; 3], max_dist: f32) -> Option<usize> {
        let mut best = None;
        let mut best_d2 = max_dist * max_dist;
        for (i, m) in self.monsters.iter().enumerate() {
            if !m.is_alive() {
                continue;
            }
            let d2 = dist2_xy([origin[0], origin[1]], [m.pos[0], m.pos[1]]);
            if d2 < best_d2 {
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    /// Headless combat smoke test: walk toward the closest enemy, dash, cleave, and whirl
    /// until at least one monster is damaged/killed while keeping all entities on walkable NavMesh.
    pub fn run_combat_smoke(
        &mut self,
        table: &[MonsterStats],
    ) -> Result<(usize, u32, f32), String> {
        if self.monsters.is_empty() {
            self.spawn_wave(table, 10);
        }
        let spawned = self.monsters.len();
        if spawned == 0 {
            return Err("combat smoke spawned 0 monsters".into());
        }
        let mut dashed = false;
        let mut max_dmg_dealt = 0.0f32;
        for tick in 0..360 {
            if let Some(ti) = self.nearest_alive_monster(self.hero.pos, 300.0) {
                let mp = self.monsters[ti].pos;
                let (dx, dy) = norm_xy(mp[0] - self.hero.pos[0], mp[1] - self.hero.pos[1]);
                let d = dist2_xy([mp[0], mp[1]], [self.hero.pos[0], self.hero.pos[1]]).sqrt();
                let inp = CombatInput {
                    move_x: dx,
                    move_y: dy,
                    cleave_pressed: d <= HERO_CLEAVE_RANGE && tick % 4 == 0,
                    cleave_held: d <= HERO_CLEAVE_RANGE,
                    whirlwind_held: d <= HERO_WW_RANGE && self.hero.fury >= 30.0,
                    dash_pressed: !dashed && d > 16.0,
                    potion_pressed: self.hero.hp < self.hero.max_hp * 0.6,
                    dt: 1.0 / 30.0,
                };
                if inp.dash_pressed {
                    dashed = true;
                }
                self.step(inp);
                if !self.nav.is_walkable(self.hero.pos[0], self.hero.pos[1]) {
                    return Err("hero escaped walkable NavMesh during combat smoke".into());
                }
                for m in &self.monsters {
                    max_dmg_dealt = max_dmg_dealt.max(m.max_hp - m.hp);
                }
                if self.hero.kills >= 1 && tick >= 90 {
                    break;
                }
            } else {
                break;
            }
        }
        if self.hero.kills == 0 && max_dmg_dealt <= 0.0 {
            return Err("combat smoke failed to damage any monster".into());
        }
        Ok((spawned, self.hero.kills, max_dmg_dealt))
    }
}

#[inline]
pub fn slide_move(
    nav: &NavWorld,
    pos: &mut [f32; 3],
    dx: f32,
    dy: f32,
    speed: f32,
    dt: f32,
) -> bool {
    let mut p = PlayerState {
        pos: *pos,
        yaw: 0.0,
        speed,
    };
    let moved = p.step_walk(nav, dx, dy, dt);
    *pos = p.pos;
    moved
}

#[inline]
fn dist2_xy(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

#[inline]
fn norm_xy(dx: f32, dy: f32) -> (f32, f32) {
    let l = (dx * dx + dy * dy).sqrt().max(1e-5);
    (dx / l, dy / l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NavTile;
    use opend3_formats::scene::{NavGridSquare, NAV_FLAG_ALLOW_WALK};

    fn flat_nav(w: usize, h: usize) -> NavWorld {
        let mut nav = NavWorld::default();
        nav.push_tile(NavTile {
            origin_x: 0.0,
            origin_y: 0.0,
            squares_x: w,
            squares_y: h,
            squares: vec![
                NavGridSquare {
                    height: 0.0,
                    flags: NAV_FLAG_ALLOW_WALK,
                };
                w * h
            ],
        });
        nav
    }

    #[test]
    fn combat_cleave_kills_and_grants_xp_and_potion_heals() {
        let nav = flat_nav(40, 40);
        let mut world = CombatWorld::new(nav, "cathedral".into(), [50.0, 50.0, 0.0], None);
        let table = [MonsterStats {
            max_hp: 60.0,
            damage: 10.0,
            move_speed: 10.0,
            radius: 2.0,
            aggro_range: 40.0,
            attack_range: 6.5,
            xp: 50,
        }];
        let (spawned, kills, dmg) = world.run_combat_smoke(&table).unwrap();
        assert!(spawned > 0);
        assert!(kills >= 1 || dmg > 0.0);
        assert!(world.hero.xp > 0 || world.hero.level > 1);

        // Potion heal test
        world.hero.hp = 100.0;
        world.hero.potion_cd = 0.0;
        world.step(CombatInput {
            potion_pressed: true,
            dt: 1.0 / 30.0,
            ..Default::default()
        });
        assert!(world.hero.hp > 200.0);
        assert!(world.hero.potion_cd > 7.0);
    }
}
