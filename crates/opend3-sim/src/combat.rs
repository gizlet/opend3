//! Deterministic, graphics-free ARPG combat simulation (hero skills, monster AI,
//! NavMesh-constrained knockback/separation, floating damage popups, and VFX rings).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use opend3_formats::NAV_CELL_SIZE;

use crate::formula::{eval_power_damage_mult, FormulaEnv};
use crate::items::{
    compare_equipment, default_drop_policy, try_roll_item_for_slot, BonusSource, DerivedStats,
    DropKind, DropPolicy, EquipSlot, GroundDrop, Inventory, ItemAffix, ItemCompareDelta,
    ItemInstance, ItemRarity, ItemTemplate, SetCatalog,
};
use crate::save::{SaveData, SAVE_FORMAT_VERSION};
use crate::skills::{
    rune_modifier, EliteAffix, HeroClass, PassiveSpec, PrimaryGain, SkillEffect, SkillSpec,
    ACTIVE_SKILL_SLOTS,
};
use crate::{NavWorld, PlayerState};

pub const HERO_BASE_SPEED: f32 = 27.0;
pub const HERO_WW_SPEED: f32 = 21.0;
pub const HERO_DASH_SPEED: f32 = 86.0;
pub const HERO_DASH_DURATION: f32 = 0.24;
pub const HERO_DASH_COOLDOWN: f32 = 2.8;
pub const HERO_DODGE_SPEED: f32 = 66.0;
pub const HERO_DODGE_DURATION: f32 = 0.34;
pub const HERO_DODGE_COOLDOWN: f32 = 1.05;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MonsterBehavior {
    #[default]
    Melee = 0,
    Ranged = 1,
    Summoner = 2,
    Charger = 3,
    Exploder = 4,
    Resurrector = 5,
    Burrower = 6,
    Shielded = 7,
    Goblin = 8,
    /// Damageable quest scenery with an idle and a destruction clip.
    Destructible = 9,
    /// Strikes from its placement and waits in idle between attacks.
    StationaryMelee = 10,
}

impl MonsterBehavior {
    pub const fn is_fixed(self) -> bool {
        matches!(self, Self::Destructible | Self::StationaryMelee)
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Ranged,
            2 => Self::Summoner,
            3 => Self::Charger,
            4 => Self::Exploder,
            5 => Self::Resurrector,
            6 => Self::Burrower,
            7 => Self::Shielded,
            8 => Self::Goblin,
            9 => Self::Destructible,
            10 => Self::StationaryMelee,
            _ => Self::Melee,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ShrineKind {
    Blessed = 0,
    Frenzied = 1,
    Enlightened = 2,
    Fortune = 3,
    Healing = 4,
}

impl ShrineKind {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Frenzied,
            2 => Self::Enlightened,
            3 => Self::Fortune,
            4 => Self::Healing,
            _ => Self::Blessed,
        }
    }

    pub const fn name_zh(self) -> &'static str {
        match self {
            Self::Blessed => "祝福圣坛",
            Self::Frenzied => "狂乱圣坛",
            Self::Enlightened => "启迪圣坛",
            Self::Fortune => "幸运圣坛",
            Self::Healing => "治疗之井",
        }
    }

    pub const fn buff_desc_zh(self) -> &'static str {
        match self {
            Self::Blessed => "护甲 +35%",
            Self::Frenzied => "伤害/移速 +25%",
            Self::Enlightened => "经验 +40%",
            Self::Fortune => "金币/掉率 +45%",
            Self::Healing => "生命与能量全满",
        }
    }

    pub const fn color_rgba(self) -> [f32; 4] {
        match self {
            Self::Blessed => [0.42, 0.86, 1.0, 0.95],
            Self::Frenzied => [1.0, 0.42, 0.18, 0.95],
            Self::Enlightened => [0.76, 0.52, 1.0, 0.95],
            Self::Fortune => [1.0, 0.86, 0.26, 0.95],
            Self::Healing => [0.32, 0.96, 0.48, 0.95],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldPropKind {
    Destructible { subtype: u8 },
    Chest { rare: bool },
    Shrine(ShrineKind),
}

#[derive(Clone, Debug)]
pub struct WorldPropSim {
    pub id: u32,
    /// Only named, authored objectives carry a persistent instance key.
    pub quest_marker: Option<String>,
    pub pos: [f32; 3],
    pub radius: f32,
    pub hp: f32,
    pub kind: WorldPropKind,
    pub opened: bool,
    pub label: String,
    pub app_sno: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MonsterStats {
    pub monster_type: Option<i32>,
    pub max_hp: f32,
    pub damage: f32,
    pub move_speed: f32,
    pub radius: f32,
    pub aggro_range: f32,
    pub attack_range: f32,
    pub xp: u32,
    pub behavior: MonsterBehavior,
    pub is_skeleton: bool,
}

/// Optional data from the hero row and its active power headers. Older
/// catalogs have no second pool and keep the previous one-pool behavior.
#[derive(Clone, Debug, PartialEq)]
pub struct Discipline {
    pub hatred_regen: f32,
    pub base_max: f32,
    pub regen: f32,
    pub powers: std::collections::BTreeSet<i32>,
}

#[derive(Clone, Debug)]
struct ActiveTargetedPassive {
    kind: crate::passives::Kind,
    value: f32,
    secondary: f32,
    extra: [f32; 2],
    targets: Vec<(u8, i32)>,
}

#[derive(Clone, Debug)]
pub struct HeroSim {
    pub class: HeroClass,
    pub skills: [SkillSpec; ACTIVE_SKILL_SLOTS],
    pub skill_runes: [u8; ACTIVE_SKILL_SLOTS],
    pub skill_pool: Vec<SkillSpec>,
    pub passive_pool: Vec<PassiveSpec>,
    pub equipped_passives: Vec<i32>,
    pub shrine_buff: Option<(ShrineKind, f32)>,
    pub skill_cds: [f32; ACTIVE_SKILL_SLOTS],
    pub skill_cd_max: [f32; ACTIVE_SKILL_SLOTS],
    pub pos: [f32; 3],
    pub yaw: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub shield_hp: f32,
    pub fury: f32,
    pub max_fury: f32,
    /// Base primary resource capacity in HeroClass::ALL order, before gear.
    resource_limits: [f32; 7],
    discipline_rules: Option<Discipline>,
    pub discipline: f32,
    pub level: u32,
    pub xp: u32,
    pub xp_next: u32,
    pub kills: u32,
    pub state: AnimState,
    pub state_time: f32,
    pub cleave_alt: bool,
    pub attack_hit_done: bool,
    pub pending_skill_slot: u8,
    /// Bind the delayed hit to the skill and rune paid for at the start of the swing.
    pending_primary: Option<(SkillSpec, u8)>,
    /// Rate captured with the paid primary. The renderer uses the same clock.
    primary_rate: f32,
    pub ww_tick: f32,
    pub dash_timer: f32,
    pub dash_cd: f32,
    pub dash_dir: [f32; 2],
    pub dash_speed: f32,
    pub dash_dmg_mult: f32,
    pub dash_crit_bonus: f32,
    pub dash_knockback: f32,
    pub dash_hit_ids: Vec<u32>,
    /// First-hit gain belongs to the active dash, independent of later skill changes.
    dash_first_hit: Option<f32>,
    dash_element: Option<usize>,
    dash_hatred_spender: bool,
    dash_power_sno: i32,
    /// Nintendo Switch right-stick dodge roll state (evasive roll with i-frames).
    pub dodge_timer: f32,
    pub dodge_cd: f32,
    pub dodge_dir: [f32; 2],
    pub buff_timer: f32,
    pub buff_dmg_bonus: f32,
    pub buff_armor_bonus: f32,
    pub buff_speed_bonus: f32,
    pub hit_speed_timer: f32,
    pub hit_speed_bonus: f32,
    pub cast_speed_timer: f32,
    pub cast_speed_bonus: f32,
    pub vision_quest_timer: f32,
    pub vision_quest_bonus: f32,
    pub no_damage_timer: f32,
    pub spirit_mana_bufs: Vec<(f32, f32)>,
    pub blood_loss_accum: f32,
    pub blood_cd_reduced: [bool; ACTIVE_SKILL_SLOTS],
    pub dynamo_stacks: u8,
    pub dynamo_armed: f32,
    pub rathma_shield_cd: f32,
    pub cheat_death_cd: f32,
    pub cheat_death_buff_timer: f32,
    pub cheat_death_dr: f32,
    pub cheat_death_dmg_bonus: f32,
    pub cheat_death_lok: f32,
    pub seize_as_timer: f32,
    pub seize_as_bonus: f32,
    pub rampage_stacks: u8,
    pub rampage_timer: f32,
    pub move_dist_accum: f32,
    pub momentum_timer: f32,
    pub momentum_bonus: f32,
    pub still_time: f32,
    pub move_since_still: f32,
    pub brooding_stacks: u8,
    pub pound_stacks: u8,
    pub pound_timer: f32,
    pub feast_stacks: u8,
    pub feast_timer: f32,
    pub potion_cd: f32,
    pub hit_flash: f32,
    pub invuln_timer: f32,
    pub root_timer: f32,
    pub damage_base: f32,
    pub armor: f32,
    pub crit_chance: f32,
    pub crit_damage: f32,
    pub life_on_hit: f32,
    pub move_speed_mult: f32,
    pub default_weapon_app_sno: i32,
    pub inventory: Inventory,
    /// Runtime data. Recompute stats after installing a catalog or changing gear.
    pub set_catalog: Arc<SetCatalog>,
    /// Cache only the power targets needed at cast time, independent of skill slots.
    set_powers: Vec<ItemAffix>,
    /// Active skill-targeted passives cached on loadout recompute.
    targeted_passives: Vec<ActiveTargetedPassive>,
    /// Optional 70-level `PowerFormulaTables` `"Healing"` curve from `HCUR`.
    healing_curve: Option<crate::passives::HealingCurve>,
    pub stats: DerivedStats,
}

impl HeroSim {
    pub fn new(spawn: [f32; 3]) -> Self {
        let class = HeroClass::Barbarian;
        let inventory = Inventory::new();
        let stats = DerivedStats::compute(1, &inventory, -1);
        let skills = class.build_six_skills(&HashMap::new());
        let skill_pool = skills.to_vec();
        Self {
            class,
            skills,
            skill_runes: [0; ACTIVE_SKILL_SLOTS],
            skill_pool,
            passive_pool: Vec::new(),
            equipped_passives: Vec::new(),
            shrine_buff: None,
            skill_cds: [0.0; ACTIVE_SKILL_SLOTS],
            skill_cd_max: [1.0; ACTIVE_SKILL_SLOTS],
            pos: spawn,
            yaw: 0.35,
            hp: stats.max_hp,
            max_hp: stats.max_hp,
            shield_hp: 0.0,
            fury: class.resource_start(),
            max_fury: class.resource_max(),
            resource_limits: HeroClass::ALL.map(HeroClass::resource_max),
            discipline_rules: None,
            discipline: 0.,
            level: 1,
            xp: 0,
            xp_next: 140,
            kills: 0,
            state: AnimState::Idle,
            state_time: 0.0,
            cleave_alt: false,
            attack_hit_done: false,
            pending_skill_slot: 0,
            pending_primary: None,
            primary_rate: 1.,
            ww_tick: 0.0,
            dash_timer: 0.0,
            dash_cd: 0.0,
            dash_dir: [1.0, 0.0],
            dash_speed: HERO_DASH_SPEED,
            dash_dmg_mult: 1.15,
            dash_crit_bonus: 0.,
            dash_knockback: 5.5,
            dash_hit_ids: Vec::new(),
            dash_first_hit: None,
            dash_element: None,
            dash_hatred_spender: false,
            dash_power_sno: 0,
            dodge_timer: 0.0,
            dodge_cd: 0.0,
            dodge_dir: [1.0, 0.0],
            buff_timer: 0.0,
            buff_dmg_bonus: 0.0,
            buff_armor_bonus: 0.0,
            buff_speed_bonus: 0.0,
            hit_speed_timer: 0.0,
            hit_speed_bonus: 0.0,
            cast_speed_timer: 0.0,
            cast_speed_bonus: 0.0,
            vision_quest_timer: 0.0,
            vision_quest_bonus: 0.0,
            no_damage_timer: 0.0,
            spirit_mana_bufs: Vec::new(),
            blood_loss_accum: 0.0,
            blood_cd_reduced: [false; ACTIVE_SKILL_SLOTS],
            dynamo_stacks: 0,
            dynamo_armed: 0.0,
            rathma_shield_cd: 0.0,
            cheat_death_cd: 0.0,
            cheat_death_buff_timer: 0.0,
            cheat_death_dr: 0.0,
            cheat_death_dmg_bonus: 0.0,
            cheat_death_lok: 0.0,
            seize_as_timer: 0.0,
            seize_as_bonus: 0.0,
            rampage_stacks: 0,
            rampage_timer: 0.0,
            move_dist_accum: 0.0,
            momentum_timer: 0.0,
            momentum_bonus: 0.0,
            still_time: 0.0,
            move_since_still: 0.0,
            brooding_stacks: 0,
            pound_stacks: 0,
            pound_timer: 0.0,
            feast_stacks: 0,
            feast_timer: 0.0,
            potion_cd: 0.0,
            hit_flash: 0.0,
            invuln_timer: 0.0,
            root_timer: 0.0,
            damage_base: (stats.damage_min + stats.damage_max) * 0.5,
            armor: stats.armor,
            crit_chance: stats.crit_chance,
            crit_damage: stats.crit_damage,
            life_on_hit: stats.life_on_hit,
            move_speed_mult: stats.move_speed_mult,
            default_weapon_app_sno: -1,
            inventory,
            set_catalog: Arc::default(),
            set_powers: Vec::new(),
            targeted_passives: Vec::new(),
            healing_curve: None,
            stats,
        }
    }

    pub fn set_class(
        &mut self,
        class: HeroClass,
        power_names: &HashMap<i32, String>,
        exp_table: &[u32],
    ) {
        self.class = class;
        self.pending_primary = None;
        self.skills = class.build_six_skills(power_names);
        self.skill_runes = [0; ACTIVE_SKILL_SLOTS];
        self.skill_pool = self.skills.to_vec();
        self.passive_pool.clear();
        self.equipped_passives.clear();
        self.skill_cds = [0.0; ACTIVE_SKILL_SLOTS];
        self.skill_cd_max = [1.0; ACTIVE_SKILL_SLOTS];
        self.dash_cd = 0.0;
        self.end_dash();
        self.buff_timer = 0.0;
        self.buff_dmg_bonus = 0.0;
        self.buff_armor_bonus = 0.0;
        self.buff_speed_bonus = 0.0;
        self.hit_speed_timer = 0.0;
        self.hit_speed_bonus = 0.0;
        self.cast_speed_timer = 0.0;
        self.cast_speed_bonus = 0.0;
        self.vision_quest_timer = 0.0;
        self.vision_quest_bonus = 0.0;
        self.no_damage_timer = 0.0;
        self.spirit_mana_bufs.clear();
        self.blood_loss_accum = 0.0;
        self.blood_cd_reduced = [false; ACTIVE_SKILL_SLOTS];
        self.dynamo_stacks = 0;
        self.dynamo_armed = 0.0;
        self.rathma_shield_cd = 0.0;
        self.cheat_death_cd = 0.0;
        self.cheat_death_buff_timer = 0.0;
        self.cheat_death_dr = 0.0;
        self.cheat_death_dmg_bonus = 0.0;
        self.cheat_death_lok = 0.0;
        self.seize_as_timer = 0.0;
        self.seize_as_bonus = 0.0;
        self.rampage_stacks = 0;
        self.rampage_timer = 0.0;
        self.move_dist_accum = 0.0;
        self.momentum_timer = 0.0;
        self.momentum_bonus = 0.0;
        self.still_time = 0.0;
        self.move_since_still = 0.0;
        self.brooding_stacks = 0;
        self.pound_stacks = 0;
        self.pound_timer = 0.0;
        self.feast_stacks = 0;
        self.feast_timer = 0.0;
        self.shield_hp = 0.0;
        self.state = AnimState::Idle;
        self.state_time = 0.0;
        self.recompute_stats(exp_table);
        self.fury = self.starting_resource();
        self.discipline = self.discipline_max();
    }

    pub fn set_discipline(&mut self, rules: Option<Discipline>) {
        let initial = self.discipline_rules.is_none();
        self.discipline_rules = rules;
        let limit = self.discipline_max();
        self.discipline = if initial {
            limit
        } else {
            self.discipline.min(limit)
        };
    }

    pub fn set_healing_curve(&mut self, curve: Option<crate::passives::HealingCurve>) {
        self.healing_curve = curve;
    }

    pub fn discipline_max(&self) -> f32 {
        if self.class != HeroClass::DemonHunter {
            return 0.;
        }
        self.discipline_rules
            .as_ref()
            .map_or(0., |d| d.base_max + self.stats.resources[6].max.max(0.))
    }

    pub fn uses_discipline(&self, skill: &SkillSpec) -> bool {
        self.class == HeroClass::DemonHunter
            && self
                .discipline_rules
                .as_ref()
                .is_some_and(|d| d.powers.contains(&skill.power_sno))
    }

    /// The class kit selects the power. Its explicit gain row determines
    /// eligibility regardless of the active slot or the fallback resource delta.
    pub fn primary_gain(&self, spec: &SkillSpec, rune: u8) -> Option<PrimaryGain> {
        let mut gain = spec.primary_gain(rune)?;
        gain.amount += match self.class {
            HeroClass::DemonHunter if !self.uses_discipline(spec) => {
                self.stats.passives.primary_hatred
            }
            HeroClass::Crusader => self.stats.passives.primary_wrath,
            _ => return None,
        };
        Some(gain)
    }

    /// Installing a new catalog can resize a full starting pool. Reinstalling
    /// the same limits during an area change must preserve spent resource.
    pub fn set_resource_limits(&mut self, limits: [f32; 7]) {
        let was_full = self.fury >= self.resource_limits[self.class as usize];
        self.resource_limits = HeroClass::ALL.map(|class| {
            let value = limits[class as usize];
            if value.is_finite() && value > 0. {
                value
            } else {
                class.resource_max()
            }
        });
        self.refresh_resource_limit();
        if was_full && self.class.resource_start() == self.class.resource_max() {
            self.fury = self.fury.max(self.starting_resource());
        }
    }

    fn starting_resource(&self) -> f32 {
        let start = self.class.resource_start();
        if start == self.class.resource_max() {
            self.resource_limits[self.class as usize]
        } else {
            start.min(self.max_fury)
        }
    }

    fn refresh_resource_limit(&mut self) {
        let base_max = self.resource_limits[self.class as usize]
            + self.stats.resource_bonus.max(0.)
            + self.stats.resource_for(self.class).max;
        self.max_fury = if self.class == HeroClass::WitchDoctor {
            base_max * (1. + self.stats.passives.mana_max_pct)
        } else {
            base_max
        };
        self.fury = self.fury.min(self.max_fury);
        self.discipline = self.discipline.min(self.discipline_max());
    }

    fn relentless_active(&self) -> Option<f32> {
        if self.class != HeroClass::Barbarian || self.max_hp <= 0. {
            return None;
        }
        let (thresh, red) = self.stats.passives.low_health_fury_guard?;
        (self.hp / self.max_hp < thresh).then_some(red)
    }

    fn effective_resource_cost(&self, spec: &SkillSpec, base: f32) -> f32 {
        let cost = self.stats.resource_cost(base);
        if self.uses_discipline(spec) {
            cost * (1. - self.stats.passives.discipline_cost_reduction * 0.01).max(0.)
        } else if self.class == HeroClass::WitchDoctor {
            cost * (1. + self.stats.passives.mana_cost_increase)
                * (1. - self.stats.passives.mana_from_hp).max(0.)
        } else if self.class == HeroClass::Monk && spec.category == 14 {
            if let Some((disc, _)) = self.stats.passives.mantra_resonance {
                cost * (1. - disc).max(0.)
            } else {
                cost
            }
        } else if let Some(red) = self.relentless_active() {
            cost * (1. - red).max(0.)
        } else {
            cost
        }
    }

    fn effective_hp_cost(&self, spec: &SkillSpec, base: f32) -> f32 {
        if self.class == HeroClass::WitchDoctor
            && !self.uses_discipline(spec)
            && self.stats.passives.mana_from_hp > 0.
        {
            self.stats.resource_cost(base)
                * (1. + self.stats.passives.mana_cost_increase)
                * self.stats.passives.mana_from_hp
        } else {
            0.
        }
    }

    pub fn refresh_skill_names(&mut self, power_names: &HashMap<i32, String>) {
        self.skills = self.class.build_six_skills(power_names);
        self.skill_pool = self.skills.to_vec();
    }

    /// Install the full catalog-backed active skill & passive pools for the current class.
    pub fn set_skill_pools(&mut self, actives: Vec<SkillSpec>, passives: Vec<PassiveSpec>) {
        if !actives.is_empty() {
            // Enrich currently equipped slots with formula/rune metadata when power_sno matches.
            for slot in &mut self.skills {
                if let Some(found) = actives.iter().find(|a| a.power_sno == slot.power_sno) {
                    *slot = found.clone();
                }
            }
            // If slots 4 or 5 didn't match a real catalog skill, pick thematic unused skills from `actives`.
            for si in 4..ACTIVE_SKILL_SLOTS {
                if !actives
                    .iter()
                    .any(|a| a.power_sno == self.skills[si].power_sno)
                {
                    let used: Vec<i32> = self.skills.iter().take(si).map(|s| s.power_sno).collect();
                    let pick = if si == 4 {
                        actives
                            .iter()
                            .find(|a| {
                                !used.contains(&a.power_sno)
                                    && matches!(a.effect, SkillEffect::Buff { .. })
                            })
                            .or_else(|| actives.iter().find(|a| !used.contains(&a.power_sno)))
                    } else {
                        actives
                            .iter()
                            .find(|a| {
                                !used.contains(&a.power_sno)
                                    && matches!(
                                        a.effect,
                                        SkillEffect::GroundDot { .. }
                                            | SkillEffect::CrowdControl { .. }
                                            | SkillEffect::Summon { .. }
                                    )
                            })
                            .or_else(|| actives.iter().find(|a| !used.contains(&a.power_sno)))
                    };
                    if let Some(found) = pick {
                        self.skills[si] = found.clone();
                    }
                }
            }
            self.skill_pool = actives;
        }
        self.passive_pool = passives;
        self.equipped_passives
            .retain(|sno| self.passive_pool.iter().any(|p| p.power_sno == *sno));
        if self.equipped_passives.is_empty() {
            if let Some(first) = self.passive_pool.first() {
                self.equipped_passives.push(first.power_sno);
            }
        }
    }

    pub fn equip_skill_from_pool(&mut self, slot: usize, pool_idx: usize) -> Option<String> {
        if slot >= ACTIVE_SKILL_SLOTS {
            return None;
        }
        let spec = self.skill_pool.get(pool_idx)?.clone();
        let name = spec.name.clone();
        self.skills[slot] = spec;
        self.skill_cds[slot] = 0.0;
        Some(name)
    }

    pub fn equip_skill_by_sno(&mut self, slot: usize, power_sno: i32) -> bool {
        if slot >= ACTIVE_SKILL_SLOTS {
            return false;
        }
        if let Some(spec) = self.skill_pool.iter().find(|s| s.power_sno == power_sno) {
            self.skills[slot] = spec.clone();
            return true;
        }
        false
    }

    pub fn cycle_skill_rune(&mut self, slot: usize) -> u8 {
        if slot >= ACTIVE_SKILL_SLOTS {
            return 0;
        }
        let next = (self.skill_runes[slot] + 1) % 6;
        self.skill_runes[slot] = next;
        next
    }

    /// Restore a whole manual selection only when the current kit recognizes
    /// it. Gear grants are recomputed separately and never use a slot.
    pub fn restore_passives(&mut self, ids: &[i32]) -> bool {
        if ids.len() > 4
            || ids.iter().enumerate().any(|(i, id)| {
                *id <= 0
                    || ids[..i].contains(id)
                    || !self.passive_pool.iter().any(|p| p.power_sno == *id)
            })
        {
            return false;
        }
        self.equipped_passives.clear();
        self.equipped_passives.extend_from_slice(ids);
        true
    }

    pub fn toggle_passive(&mut self, power_sno: i32) -> Option<bool> {
        if !self.passive_pool.iter().any(|p| p.power_sno == power_sno) {
            return None;
        }
        if let Some(pos) = self
            .equipped_passives
            .iter()
            .position(|&id| id == power_sno)
        {
            self.equipped_passives.remove(pos);
            return Some(false);
        }
        if self.equipped_passives.len() >= 4 {
            self.equipped_passives.remove(0);
        }
        self.equipped_passives.push(power_sno);
        Some(true)
    }

    pub fn formula_env(&self, spec: &SkillSpec, rune: u8) -> FormulaEnv {
        let primary_stat = match self.class.primary_attr_idx() {
            0 => self.stats.strength,
            1 => self.stats.dexterity,
            _ => self.stats.intelligence,
        };
        let mut env = FormulaEnv {
            level: self.level.max(1) as f32,
            weapon_dps: self.stats.dps.max(1.0),
            main_stat: primary_stat.max(10.0),
            rune: rune as f32,
            dmg_weapon_min: self.stats.damage_min.max(1.0),
            dmg_weapon_delta: (self.stats.damage_max - self.stats.damage_min).max(0.0),
            attack_speed: self.stats.aps.max(0.5),
            ..Default::default()
        };
        for (i, &v) in spec.sf_scalars.iter().enumerate() {
            env.sf[i] = v;
        }
        env
    }

    fn bonuses(&self, spec: &SkillSpec) -> crate::items::SkillBonuses {
        use crate::passives::Kind;
        let mut b =
            self.inventory
                .skill_bonuses_with_sets(self.level, spec.power_sno, &self.set_powers);
        let combine_pct = |cur: f32, frac: f32| cur + (100. - cur).max(0.) * frac;
        for tp in &self.targeted_passives {
            match tp.kind {
                Kind::SkillGroupDamage => {
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == spec.power_sno)
                    {
                        b.damage_pct += tp.value * 100.;
                    }
                }
                Kind::SkillGroupDamageAndCooldown => {
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == spec.power_sno)
                    {
                        b.damage_pct += tp.value * 100.;
                    }
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 1 && id == spec.power_sno)
                    {
                        b.cooldown_pct = combine_pct(b.cooldown_pct, tp.secondary);
                    }
                }
                Kind::SkillGroupCooldown => {
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == spec.power_sno)
                    {
                        b.cooldown_pct = combine_pct(b.cooldown_pct, tp.value);
                    }
                }
                Kind::SkillCostAndCooldown => {
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == spec.power_sno)
                    {
                        b.cost_pct = combine_pct(b.cost_pct, tp.value);
                    }
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 1 && id == spec.power_sno)
                    {
                        b.cooldown_pct = combine_pct(b.cooldown_pct, tp.value);
                    }
                }
                Kind::TripleSkillGroupBonus => {
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == spec.power_sno)
                    {
                        b.cooldown_pct = combine_pct(b.cooldown_pct, tp.value);
                    }
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 1 && id == spec.power_sno)
                    {
                        b.cooldown_pct = combine_pct(b.cooldown_pct, tp.secondary);
                    }
                    if tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 2 && id == spec.power_sno)
                    {
                        b.damage_pct += tp.extra[0] * 100.;
                    }
                }
                _ => {}
            }
        }
        b
    }

    fn targeted_attack_speed(&self, power_sno: i32) -> f32 {
        let mut mult = 1.0f32;
        for tp in &self.targeted_passives {
            if tp.kind == crate::passives::Kind::SkillGroupAttackSpeed
                && tp.targets.iter().any(|&(g, id)| g == 0 && id == power_sno)
            {
                mult *= 1. + tp.value;
            }
        }
        mult
    }

    fn targeted_distant_damage(&self, power_sno: i32, dist2: f32) -> f32 {
        let mut mult = 1.0f32;
        for tp in &self.targeted_passives {
            if tp.kind == crate::passives::Kind::DistantSkillDamage
                && dist2 > tp.secondary * tp.secondary
                && tp.targets.iter().any(|&(g, id)| g == 0 && id == power_sno)
            {
                mult *= 1. + tp.value;
            }
        }
        mult
    }

    fn targeted_pet_mods(&self, power_sno: i32) -> (f32, f32, usize) {
        use crate::passives::Kind;
        let mut hp_mult = 1.0f32;
        let mut dmg_mult = 1.0f32;
        let mut extra_cap = 0usize;
        for tp in &self.targeted_passives {
            match tp.kind {
                Kind::PetHealthAndCap => {
                    let g0 = tp.targets.iter().any(|&(g, id)| g == 0 && id == power_sno);
                    let g1 = tp.targets.iter().any(|&(g, id)| g == 1 && id == power_sno);
                    if g0 || g1 {
                        hp_mult *= 1. + tp.value;
                    }
                    if g0 {
                        extra_cap += tp.secondary.round().max(0.) as usize;
                    }
                }
                Kind::PetDamageAndCap => {
                    let g0 = tp.targets.iter().any(|&(g, id)| g == 0 && id == power_sno);
                    let g1 = tp.targets.iter().any(|&(g, id)| g == 1 && id == power_sno);
                    if g0 || g1 {
                        dmg_mult *= 1. + tp.value;
                    }
                    if g0 {
                        extra_cap += tp.secondary.round().max(0.) as usize;
                    }
                }
                _ => {}
            }
        }
        (hp_mult, dmg_mult, extra_cap)
    }

    fn discounted_base(&self, spec: &SkillSpec, base: f32) -> f32 {
        let b = self.bonuses(spec);
        (base - b.cost).max(0.) * (1. - b.cost_pct.clamp(0., 100.) * 0.01)
    }

    pub fn skill_damage_mult(&self, spec: &SkillSpec, rune: u8, fallback: f32) -> f32 {
        // A resolved per-variant percentage already includes the selected
        // rune. Do not blend it with a fallback or multiply it by a second tint.
        let base = if let Some(hit) = spec.weapon_hit(rune) {
            hit.coefficient
        } else {
            let env = self.formula_env(spec, rune);
            let f_mult = eval_power_damage_mult(&spec.dmg_formula, &env, fallback);
            (f_mult * rune_modifier(rune, spec.color).1).clamp(0.4, 6.)
        };
        // Resolve the element against this power and the paid rune, including
        // an explicit physical base. The target's elite multiplier applies later.
        let element = spec.element(rune);
        base * self.stats.damage_multiplier(false, element)
            * (1. + self.bonuses(spec).damage_pct * 0.01).max(0.)
            * (1. + self.dynamo_armed)
    }

    pub fn skill_color(&self, slot: usize) -> [f32; 4] {
        let Some(sk) = self.skills.get(slot) else {
            return self.class.accent_rgba();
        };
        sk.rune_style(self.skill_runes[slot]).0
    }

    /// Compute Switch-style green/red comparison percentages (`伤害 / 坚韧 / 恢复`) if `item`
    /// were equipped into its matching slot.
    pub fn compare_item(&self, item: &ItemInstance) -> ItemCompareDelta {
        compare_equipment(self.level, &self.inventory, item, |gear| {
            let bonuses = self.set_catalog.active_affixes(gear, self.level);
            self.equipment_stats(gear, &bonuses)
        })
    }

    fn equipment_stats(&self, gear: &Inventory, set_affixes: &[ItemAffix]) -> DerivedStats {
        let active_rule = |p: &PassiveSpec| {
            p.rule.filter(|rule| {
                rule.valid()
                    && rule.class == self.class
                    && (self.equipped_passives.contains(&p.power_sno)
                        || rule
                            .grant
                            .is_some_and(|id| gear.grants_passive(self.level, id)))
            })
        };
        let strength_per_gem = self
            .passive_pool
            .iter()
            .filter(|p| {
                p.rule
                    .is_some_and(|r| r.kind == crate::passives::Kind::GemStrength)
            })
            .find_map(active_rule)
            .map_or(0., |r| r.value);
        let mut s = DerivedStats::compute_with_sets(
            self.level,
            gear,
            self.default_weapon_app_sno,
            self.class.primary_attr_idx(),
            self.class.base_and_growth_stats(),
            set_affixes,
            strength_per_gem,
        );
        // Apply lightweight class passive stat bonuses.
        match self.class {
            HeroClass::Wizard => {
                s.damage_min *= 1.15;
                s.damage_max *= 1.15;
            }
            HeroClass::DemonHunter => {
                s.move_speed_mult += 0.05;
            }
            HeroClass::Monk => {
                s.crit_chance = (s.crit_chance + 0.04).clamp(0.05, 0.75);
            }
            HeroClass::Crusader => {
                s.armor *= 1.12;
            }
            _ => {}
        }
        // A passive is evaluated once even when both an item and a selected
        // skill grant it. Only the current hero kit can activate a grant.
        let healing = self
            .healing_curve
            .as_ref()
            .map(|c| crate::passives::healing_at(c, self.level));
        for p in &self.passive_pool {
            if let Some(rule) = active_rule(p) {
                rule.apply_full(&mut s, healing, p.extra);
            } else if p.rule.is_none() && self.equipped_passives.contains(&p.power_sno) {
                match p.kind {
                    1 => s.armor *= 1.10,
                    2 => {
                        s.crit_chance = (s.crit_chance + 0.04).clamp(0.05, 0.78);
                        s.crit_damage += 0.10;
                    }
                    3 => s.move_speed_mult += 0.06,
                    _ => {
                        s.damage_min *= 1.08;
                        s.damage_max *= 1.08;
                    }
                }
            }
        }
        let avg = (s.damage_min + s.damage_max) * 0.5;
        s.dps = avg * s.aps * (1.0 + s.crit_chance * s.crit_damage);
        s
    }

    pub fn recompute_stats(&mut self, exp_table: &[u32]) {
        self.inventory.ensure_slots();
        let prev_max = self.max_hp.max(1.0);
        let ratio = (self.hp / prev_max).clamp(0.0, 1.0);
        let mut bonuses = self.set_catalog.active_affixes(&self.inventory, self.level);
        let s = self.equipment_stats(&self.inventory, &bonuses);
        bonuses.retain(|af| af.kind.targets_power());
        self.set_powers = bonuses;
        self.stats = s;
        self.max_hp = s.max_hp;
        if self.hp > 0.0 {
            self.hp = (s.max_hp * ratio).clamp(1.0, s.max_hp);
        }
        self.damage_base = (s.damage_min + s.damage_max) * 0.5;
        self.armor = s.armor;
        self.crit_chance = s.crit_chance;
        self.crit_damage = s.crit_damage;
        self.life_on_hit = s.life_on_hit;
        self.move_speed_mult = s.move_speed_mult;
        if s.passives.hit_move_speed.is_none() {
            self.hit_speed_timer = 0.0;
            self.hit_speed_bonus = 0.0;
        }
        if s.passives.galvanizing_ward.is_none() {
            self.no_damage_timer = 0.0;
        }
        if s.passives.blood_is_power.is_none() {
            self.blood_loss_accum = 0.0;
            self.blood_cd_reduced = [false; ACTIVE_SKILL_SLOTS];
        }
        if s.passives.signature_empower.is_none() {
            self.dynamo_stacks = 0;
            self.dynamo_armed = 0.0;
        }
        if s.passives.healthy_hit_as.is_none() {
            self.seize_as_timer = 0.0;
            self.seize_as_bonus = 0.0;
        }
        if s.passives.kill_primary_stack.is_none() {
            self.rampage_stacks = 0;
            self.rampage_timer = 0.0;
        }
        if s.passives.move_dist_dmg.is_none() {
            self.move_dist_accum = 0.0;
            self.momentum_timer = 0.0;
            self.momentum_bonus = 0.0;
        }
        if s.passives.still_regen_stacks.is_none() {
            self.brooding_stacks = 0;
        }
        if s.passives.globe_regen_speed.is_none() {
            self.pound_stacks = 0;
            self.pound_timer = 0.0;
        }
        if s.passives.globe_mana_int.is_none() {
            self.feast_stacks = 0;
            self.feast_timer = 0.0;
        }
        self.targeted_passives.clear();
        for p in &self.passive_pool {
            if let Some(rule) = p.rule {
                if rule.valid()
                    && rule.kind.needs_targets()
                    && rule.class == self.class
                    && !p.targets.is_empty()
                    && (self.equipped_passives.contains(&p.power_sno)
                        || rule
                            .grant
                            .is_some_and(|id| self.inventory.grants_passive(self.level, id)))
                {
                    self.targeted_passives.push(ActiveTargetedPassive {
                        kind: rule.kind,
                        value: rule.value,
                        secondary: rule.secondary,
                        extra: p.extra,
                        targets: p.targets.clone(),
                    });
                }
            }
        }
        if !self
            .targeted_passives
            .iter()
            .any(|tp| tp.kind == crate::passives::Kind::SkillCastMoveSpeed)
        {
            self.cast_speed_timer = 0.0;
            self.cast_speed_bonus = 0.0;
        }
        if !self
            .targeted_passives
            .iter()
            .any(|tp| tp.kind == crate::passives::Kind::SkillHitManaRegen)
        {
            self.vision_quest_timer = 0.0;
            self.vision_quest_bonus = 0.0;
        }
        self.refresh_resource_limit();
        self.xp_next = xp_for_level(self.level, exp_table);
    }

    pub fn is_skill_ready(&self, slot: usize) -> bool {
        let Some(sk) = self.skills.get(slot) else {
            return false;
        };
        if matches!(sk.effect, SkillEffect::ChannelAoe { .. }) {
            return slot == 1
                && self.is_alive()
                && self.skill_cds[slot] <= 0.
                && (self.state == AnimState::Whirlwind
                    || self.fury
                        >= self.effective_resource_cost(
                            sk,
                            self.discounted_base(sk, HERO_WW_MIN_FURY),
                        ));
        }
        self.ready_cast(slot).is_some()
    }

    /// Return the base cost after flat discounts and the final cooldown. Both
    /// delayed and instant casts must pass these checks before changing state.
    fn ready_cast(&self, slot: usize) -> Option<(f32, f32)> {
        let spec = self.skills.get(slot)?;
        if !self.is_alive()
            || self.skill_cds[slot] > 0.
            || matches!(spec.effect, SkillEffect::ChannelAoe { .. })
        {
            return None;
        }
        let rune = self.skill_runes[slot];
        let cast = spec.cast(rune);
        let delta = spec.cast_delta(rune);
        let cooldown = cast.cooldown.unwrap_or(spec.cooldown);
        if !delta.is_finite()
            || (spec.primary_gain(rune).is_some() && self.primary_gain(spec, rune).is_none())
            || !cooldown.is_finite()
            || cooldown < 0.
            || cast.cost.is_some_and(|n| n < 0.)
            || cast.first_hit.is_some_and(|n| {
                !n.is_finite()
                    || n < 0.
                    || !matches!(
                        spec.effect,
                        SkillEffect::MeleeCone { .. }
                            | SkillEffect::CrowdControl { .. }
                            | SkillEffect::Dash { .. }
                    )
            })
        {
            return None;
        }
        let bonuses = if delta < 0. || cooldown > 0. {
            self.bonuses(spec)
        } else {
            Default::default()
        };
        let base = if delta < 0. {
            ((-delta - bonuses.cost).max(0.)) * (1. - bonuses.cost_pct.clamp(0., 100.) * 0.01)
        } else {
            0.
        };
        let available = if self.uses_discipline(spec) {
            self.discipline
        } else {
            self.fury
        };
        let hp_cost = self.effective_hp_cost(spec, base);
        if available < self.effective_resource_cost(spec, base)
            || (hp_cost > 0. && self.hp <= hp_cost)
        {
            return None;
        }
        // Source cooldowns already include the selected rune. The primary has
        // a separate swing animation, while held instant inputs need a floor.
        let scale = if cast.cooldown.is_some() {
            1.
        } else {
            rune_modifier(rune, spec.color).2
        };
        let cdr = self.stats.cooldown_reduction.clamp(0., 90.) * 0.01;
        let skill_cdr = bonuses.cooldown_pct.clamp(0., 90.) * 0.01;
        let seconds = (cooldown - bonuses.cooldown).max(0.) * scale * (1. - cdr) * (1. - skill_cdr);
        Some((
            base,
            if slot == 0 {
                seconds
            } else {
                seconds.max(0.28)
            },
        ))
    }

    fn spend(&mut self, base: f32) {
        let relentless = self.relentless_active();
        let raw = self.stats.resource_cost(base)
            * if self.class == HeroClass::WitchDoctor {
                (1. + self.stats.passives.mana_cost_increase)
                    * (1. - self.stats.passives.mana_from_hp).max(0.)
            } else if let Some(red) = relentless {
                (1. - red).max(0.)
            } else {
                1.
            };
        let cost = raw.clamp(0., self.fury.max(0.));
        self.fury -= cost;
        if self.is_alive() {
            if self.class == HeroClass::WitchDoctor && self.stats.passives.mana_from_hp > 0. {
                let hp_cost = self.stats.resource_cost(base)
                    * (1. + self.stats.passives.mana_cost_increase)
                    * self.stats.passives.mana_from_hp;
                self.hp = (self.hp - hp_cost).max(1.0);
            }
            let heal_mult = if relentless.is_some() { 2.0 } else { 1.0 };
            self.hp = (self.hp
                + cost * self.stats.resource_for(self.class).life_per_spent * heal_mult)
                .min(self.max_hp);
        }
    }

    pub fn weapon_app_sno(&self) -> i32 {
        self.stats.weapon_app_sno
    }

    pub fn is_alive(&self) -> bool {
        self.hp > 0.0 && self.state != AnimState::Death
    }

    fn end_dash(&mut self) {
        self.dash_timer = 0.;
        self.dash_first_hit = None;
        self.dash_element = None;
        self.dash_hatred_spender = false;
        self.dash_power_sno = 0;
        self.dash_hit_ids.clear();
    }

    pub fn set_state(&mut self, next: AnimState) {
        if self.state != next {
            if self.state == AnimState::Dash {
                self.end_dash();
            }
            self.state = next;
            self.state_time = 0.0;
        }
    }

    pub fn full_heal(&mut self) {
        self.hp = self.max_hp;
        self.fury = self.max_fury.max(self.fury);
        self.hit_flash = 0.0;
        self.root_timer = 0.0;
        self.potion_cd = 0.0;
        self.dash_cd = 0.0;
        self.skill_cds = [0.0; ACTIVE_SKILL_SLOTS];
        self.dash_first_hit = None;
        if self.state == AnimState::Death {
            self.state = AnimState::Idle;
            self.state_time = 0.0;
        }
    }

    pub fn respawn(&mut self, spawn: [f32; 3]) {
        self.pos = spawn;
        self.pending_primary = None;
        self.hp = self.max_hp;
        self.refresh_resource_limit();
        self.fury = self.starting_resource().max(self.max_fury * 0.5);
        self.discipline = self.discipline_max();
        self.shield_hp = 0.0;
        self.state = AnimState::Idle;
        self.state_time = 0.0;
        self.end_dash();
        self.dash_cd = 0.0;
        self.skill_cds = [0.0; ACTIVE_SKILL_SLOTS];
        self.potion_cd = 0.0;
        self.hit_flash = 0.0;
        self.root_timer = 0.0;
        self.invuln_timer = 1.0;
    }
}

/// Generic skill component a monster's data-classified power maps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillKind {
    /// Damage around the caster after a wind-up.
    Burst,
    /// Spawn minions around the caster.
    Summon,
    /// Teleport / leap to the target and slam.
    Movement,
    /// Lingering damage zone under the target.
    Hazard,
    /// Fan of projectiles toward the target.
    Volley,
    /// Temporary shield on the caster.
    Buff,
    /// Only fires at the owner's death, never on the normal cast timer.
    DeathBurst,
    /// Timing and damage for the existing basic attack state machine.
    Basic,
}

/// Optional parameters evaluated from the source power. Zero means the
/// component uses its original timing or damage coefficient.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PowerParams {
    pub rate: f32,
    pub damage: f32,
    pub tick: f32,
    pub distance: f32,
    pub element: Option<u8>,
}

impl PowerParams {
    fn scale(self, fallback: f32) -> f32 {
        if self.damage.is_finite() && self.damage > 0. {
            self.damage
        } else {
            fallback
        }
    }
    fn speed(self) -> f32 {
        if self.rate.is_finite() && self.rate > 0. {
            self.rate.clamp(0.1, 10.)
        } else {
            1.
        }
    }
}

/// One special skill a monster owns, parameterized by its power data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonsterSkill {
    pub kind: SkillKind,
    pub params: PowerParams,
    pub range: f32,
    pub cooldown: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct BossTelegraph {
    pub params: PowerParams,
    pub pos: [f32; 3],
    pub radius: f32,
    pub timer: f32,
    pub max_timer: f32,
    /// `0` = heavy cleave, `1` = summon, `2` = teleport slam, `3` = hazard zone,
    /// `4` = projectile volley, `5` = shield.
    pub kind: u8,
}

#[derive(Clone, Debug)]
pub struct MonsterSim {
    pub monster_type: Option<i32>,
    pub id: u32,
    pub kind_idx: usize,
    pub is_elite: bool,
    pub is_boss: bool,
    pub boss_id: Option<String>,
    pub boss_name: Option<String>,
    pub boss_phase: u8,
    pub boss_scale: f32,
    pub boss_special_cd: f32,
    pub boss_telegraph: Option<BossTelegraph>,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub home_pos: [f32; 3],
    /// Held by the original quest instance only. Never inherited by summons.
    site_key: Option<String>,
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
    pub affixes: Vec<EliteAffix>,
    pub affix_cd: f32,
    pub shield_timer: f32,
    pub stun_timer: f32,
    pub freeze_timer: f32,
    pub slow_timer: f32,
    pub slow_frac: f32,
    pub fear_timer: f32,
    pub blind_timer: f32,
    pub chill_timer: f32,
    pub immobilize_timer: f32,
    pub weaken_timer: f32,
    pub weaken_frac: f32,
    pub conflag_timer: f32,
    pub conflag_crit: f32,
    pub rigor_timer: f32,
    pub rigor_frac: f32,
    pub exposure_timers: [f32; 4],
    pub exposure_bonus: f32,
    pub behavior: MonsterBehavior,
    pub is_skeleton: bool,
    pub behavior_cd: f32,
    pub charge_timer: f32,
    pub charge_dir: [f32; 2],
    pub goblin_escape_timer: f32,
    pub goblin_coin_timer: f32,
    pub goblin_alerted: bool,
    /// Data-driven special skills (bosses rotate through them).
    pub skills: Vec<MonsterSkill>,
    pub skill_cds: Vec<f32>,
}

impl MonsterSim {
    #[inline]
    fn outgoing_damage(&self) -> f32 {
        if self.weaken_timer > 0. {
            self.damage * (1. - self.weaken_frac).clamp(0., 1.)
        } else {
            self.damage
        }
    }

    fn can_separate(&self) -> bool {
        self.immobilize_timer <= 0. && !self.behavior.is_fixed()
    }

    #[inline]
    pub fn is_alive(&self) -> bool {
        self.hp > 0.0 && self.state != AnimState::Death
    }

    #[inline]
    pub fn scale(&self) -> f32 {
        if self.is_boss {
            self.boss_scale.max(1.25)
        } else if self.is_elite {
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
    Gold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEvent {
    Cleave,
    Whirlwind,
    Charge,
    HeroHit,
    MonsterHit { is_skeleton: bool },
    MonsterDeath { is_skeleton: bool },
    GoldPickup,
    GlobePickup,
    ItemDrop(ItemRarity),
    ItemPickup,
    ItemEquip,
    LevelUp,
    Potion,
    UiOpen,
    UiClick,
    SkillCast,
    Summon,
    BossRoar,
    QuestUpdate,
    QuestComplete,
    Footstep,
    Swing,
    Dodge,
    GoblinGiggle,
    GoblinDeath,
}

#[derive(Clone, Copy, Debug)]
pub struct GroundDecal {
    pub pos: [f32; 3],
    pub radius: f32,
    pub color: [f32; 4],
    pub age: f32,
    pub max_age: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct HitBurst {
    pub pos: [f32; 3],
    pub color: [f32; 4],
    pub is_crit: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct DeathBurst {
    pub pos: [f32; 3],
    pub is_skeleton: bool,
    pub is_boss: bool,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub color: [f32; 4],
    pub age: f32,
    pub max_age: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct DamagePopup {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub value: i32,
    pub kind: PopupKind,
    pub color: Option<[u8; 4]>,
    pub age: f32,
    pub max_age: f32,
}

/// Non-blocking Switch-style NPC portrait voice banner displayed above the bottom HUD while
/// exploring or fighting without pausing combat.
#[derive(Clone, Debug)]
pub struct VoiceBanner {
    pub speaker: String,
    pub portrait_key: String,
    pub text: String,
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

// GameBalance indices used by DerivedStats.
const FIRE: usize = 1;
const COLD: usize = 3;
const ARCANE: usize = 5;

/// Delayed attacks can land after the attacking monster has been removed.
#[derive(Clone, Copy, Debug)]
pub struct MonsterSource {
    pub element: Option<usize>,
    pub id: u32,
    pub elite: bool,
}

impl MonsterSource {
    fn from_monster(m: &MonsterSim) -> Self {
        Self {
            id: m.id,
            element: None,
            elite: m.is_elite || m.is_boss,
        }
    }

    fn for_power(mut self, params: PowerParams) -> Self {
        self.element = params.element.map(usize::from);
        self
    }

    fn multiplier(self, stats: &DerivedStats) -> f32 {
        if self.elite {
            (1.0 - stats.elite_reduction * 0.01).max(0.0)
        } else {
            1.0
        }
    }
}

/// One token per cast. It disappears with the last projectile or queued
/// impact. Keeping it on the volley also handles overlapping casts of the
/// same skill without scanning the other projectiles or retaining a history.
#[derive(Debug)]
struct VolleyGain {
    class: HeroClass,
    amount: f32,
    spent: AtomicBool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HitMeta {
    crit_bonus: f32,
    element: Option<usize>,
    hatred_spender: bool,
    from_summon: bool,
    power_sno: i32,
}

fn cast_meta(hero: &HeroSim, spec: &SkillSpec, rune: u8, crit_bonus: f32) -> HitMeta {
    let hatred_spender = hero.class == HeroClass::DemonHunter
        && !hero.uses_discipline(spec)
        && (spec.cast_delta(rune) < 0. || spec.resource_per_sec > 0.);
    HitMeta {
        crit_bonus,
        element: spec.element(rune),
        hatred_spender,
        from_summon: false,
        power_sno: spec.power_sno,
    }
}

#[derive(Clone, Debug)]
pub struct ProjectileSim {
    first_hit: Option<Arc<VolleyGain>>,
    /// Non-zero for multi-projectile hero volleys so each cast hits a target at most once.
    volley_id: u32,
    /// Hero skill critical chance captured at cast time.
    pub crit_bonus: f32,
    pub element: Option<usize>,
    pub hatred_spender: bool,
    pub power_sno: i32,
    pub source: Option<MonsterSource>,
    pub id: u32,
    pub pos: [f32; 3],
    pub dir: [f32; 2],
    pub speed: f32,
    pub remaining_dist: f32,
    pub radius: f32,
    pub damage: f32,
    pub pierce: bool,
    pub homing: bool,
    pub color: [f32; 4],
    pub hit_ids: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
pub struct HazardZoneSim {
    /// Hero skill critical chance captured at cast time.
    pub crit_bonus: f32,
    pub element: Option<usize>,
    pub hatred_spender: bool,
    pub power_sno: i32,
    pub pos: [f32; 3],
    pub radius: f32,
    pub damage: f32,
    pub tick: f32,
    pub tick_timer: f32,
    pub age: f32,
    pub delay: f32,
    pub duration: f32,
    pub slow_frac: f32,
    pub from_enemy: bool,
    pub source: Option<MonsterSource>,
    pub affix: Option<EliteAffix>,
    pub color: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct SummonSim {
    /// Hero skill critical chance captured at cast time.
    pub crit_bonus: f32,
    pub element: Option<usize>,
    pub hatred_spender: bool,
    pub power_sno: i32,
    pub id: u32,
    pub owner_class: HeroClass,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub damage: f32,
    pub speed: f32,
    pub ttl: f32,
    pub attack_cd: f32,
    pub state: AnimState,
    pub state_time: f32,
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
    pub skill3_pressed: bool,
    pub skill4_pressed: bool,
    pub skill5_pressed: bool,
    /// World-space Switch right-stick dodge roll vector (`[0.0, 0.0]` when not triggered).
    pub dodge_dir: [f32; 2],
    pub potion_pressed: bool,
    pub pickup_pressed: bool,
    pub dt: f32,
}

struct Bleed {
    target_id: u32,
    total: f32,
    duration: f32,
    age: f64,
}

#[derive(Default)]
struct MonsterHit {
    kb_dir: [f32; 2],
    kb_dist: f32,
    allow_stagger: bool,
    is_crit: bool,
}

/// Emitted by a lethal damage event. The site key is private to the simulation.
#[derive(Clone, Debug)]
pub struct SiteDeath {
    pub monster_id: u32,
    pub kind_idx: usize,
    pub(crate) key: String,
}

pub struct CombatWorld {
    pub nav: NavWorld,
    pub area_id: String,
    pub is_town: bool,
    /// Open outdoor map (lighting / ambience); set from area data.
    pub area_outdoor: bool,
    pub wave: u32,
    pub hero: HeroSim,
    pub monsters: Vec<MonsterSim>,
    pub projectiles: Vec<ProjectileSim>,
    volley_hits: HashMap<u32, Vec<u32>>,
    pub enemy_projectiles: Vec<ProjectileSim>,
    pub hazards: Vec<HazardZoneSim>,
    pub summons: Vec<SummonSim>,
    pub interact_props: Vec<WorldPropSim>,
    pub props_broken: u32,
    pub destroyed_markers: Vec<String>,
    pub chests_opened: u32,
    pub shrines_used: u32,
    pub drops: Vec<GroundDrop>,
    pub popups: Vec<DamagePopup>,
    pub rings: Vec<FxRing>,
    pub decals: Vec<GroundDecal>,
    pub hit_bursts: Vec<HitBurst>,
    pub death_bursts: Vec<DeathBurst>,
    pub toasts: Vec<Toast>,
    pub sound_events: Vec<SoundEvent>,
    pub hitstop_timer: f32,
    pub shake_timer: f32,
    pub shake_duration: f32,
    pub shake_amp: f32,
    pub item_templates: Vec<ItemTemplate>,
    pub drop_policy: DropPolicy,
    /// Loadouts in the same order as the pack's monster archetypes.
    pub monster_loadouts: Vec<Vec<MonsterSkill>>,
    pub defeated_kinds: Vec<usize>,
    /// Kept separate so a site cannot pay for an ordinary kill objective.
    pub defeated_sites: Vec<SiteDeath>,
    minion: Option<(usize, MonsterStats)>,
    /// Affixes from data (`AffixList`).
    pub affix_defs: Vec<crate::items::AffixDef>,
    in_proc: bool,
    bleeds: Vec<Bleed>,
    /// Gems and jeweler combines from data.
    pub gem_defs: Vec<crate::items::GemDef>,
    pub gem_recipes: Vec<crate::items::GemRecipe>,
    /// Area damage activations (for smoke tests).
    pub procs_fired: u32,
    /// Gems picked up (for smoke tests).
    pub gems_found: u32,
    /// Artisan recipes from data.
    pub craft_recipes: Vec<crate::items::CraftRecipe>,
    pub exp_table: Vec<u32>,
    pub target_monster_id: Option<u32>,
    pub recent_kills: u32,
    /// Massacre / Kill Streak state (Console/Switch HUD `"22杀！"` banner).
    pub kill_streak: u32,
    pub streak_timer: f32,
    pub streak_banner_kills: u32,
    pub streak_banner_timer: f32,
    /// Red-X skill error notice (`"该技能尚未就绪。"` / `"怒气不足。"`).
    pub not_ready_msg: Option<(String, f32)>,
    /// Non-blocking NPC portrait voice subtitle banner (Switch-style bottom radio bar).
    pub voice_banner: Option<VoiceBanner>,
    /// Queued official voice audio key triggered alongside `voice_banner` (drained by app).
    pub pending_voice_key: Option<String>,
    pub boss_defeated_ids: Vec<String>,
    pub pending_boss_phase_event: Option<u8>,
    pub boss_phases_seen: u8,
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
        // Safety comes from area data (`set_safe`); a new world starts hostile.
        let is_town = false;
        let mut hero = existing_hero.unwrap_or_else(|| HeroSim::new(spawn));
        hero.pos = spawn;
        hero.pending_primary = None;
        hero.state = AnimState::Idle;
        hero.state_time = 0.0;
        hero.end_dash();
        hero.dodge_timer = 0.0;
        hero.dodge_cd = 0.0;
        hero.root_timer = 0.0;
        if is_town {
            hero.full_heal();
        }
        Self {
            nav,
            area_id,
            is_town,
            area_outdoor: false,
            wave: 0,
            hero,
            monsters: Vec::new(),
            projectiles: Vec::new(),
            volley_hits: HashMap::new(),
            enemy_projectiles: Vec::new(),
            hazards: Vec::new(),
            summons: Vec::new(),
            interact_props: Vec::new(),
            props_broken: 0,
            destroyed_markers: vec![],
            chests_opened: 0,
            shrines_used: 0,
            drops: Vec::new(),
            popups: Vec::new(),
            rings: Vec::new(),
            decals: Vec::new(),
            hit_bursts: Vec::new(),
            death_bursts: Vec::new(),
            toasts: Vec::new(),
            sound_events: Vec::new(),
            hitstop_timer: 0.0,
            shake_timer: 0.0,
            shake_duration: 0.0,
            shake_amp: 0.0,
            item_templates: Vec::new(),
            drop_policy: default_drop_policy().clone(),
            monster_loadouts: Vec::new(),
            defeated_kinds: Vec::new(),
            defeated_sites: Vec::new(),
            minion: None,
            affix_defs: Vec::new(),
            in_proc: false,
            bleeds: Vec::new(),
            gem_defs: Vec::new(),
            gem_recipes: Vec::new(),
            procs_fired: 0,
            gems_found: 0,
            craft_recipes: Vec::new(),
            exp_table: Vec::new(),
            target_monster_id: None,
            recent_kills: 0,
            kill_streak: 0,
            streak_timer: 0.0,
            streak_banner_kills: 0,
            streak_banner_timer: 0.0,
            not_ready_msg: None,
            voice_banner: None,
            pending_voice_key: None,
            boss_defeated_ids: Vec::new(),
            pending_boss_phase_event: None,
            boss_phases_seen: 0,
            next_id: 1,
            rng: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn trigger_shake(&mut self, amp: f32, duration: f32) {
        if amp >= self.shake_amp || self.shake_timer <= 0.01 {
            self.shake_amp = amp.clamp(0.0, 5.0);
            self.shake_duration = duration.max(0.05);
            self.shake_timer = self.shake_duration;
        }
    }

    /// Deterministic decaying camera-target XY shake offset in world units.
    pub fn shake_offset(&self, time_sec: f64) -> [f32; 2] {
        if self.shake_timer <= 0.0 || self.shake_duration <= 0.0 {
            return [0.0, 0.0];
        }
        let env = (self.shake_timer / self.shake_duration).clamp(0.0, 1.0);
        let mag = self.shake_amp * env * env;
        let t = time_sec as f32 * 52.0;
        [t.sin() * mag, (t * 1.37 + 1.1).cos() * mag]
    }

    pub fn spawn_decal(&mut self, pos: [f32; 3], radius: f32, color: [f32; 4], max_age: f32) {
        if self.decals.len() >= 36 {
            self.decals.remove(0);
        }
        self.decals.push(GroundDecal {
            pos,
            radius,
            color,
            age: 0.0,
            max_age: max_age.max(0.5),
        });
    }

    pub fn push_toast(&mut self, text: impl Into<String>, color: [f32; 4]) {
        self.toasts.push(Toast {
            text: text.into(),
            color,
            age: 0.0,
            max_age: 2.8,
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    pub fn drain_sound_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.sound_events)
    }

    pub fn nearest_item_drop(&self, origin: [f32; 3], max_dist: f32) -> Option<usize> {
        let mut best = None;
        let mut best_d2 = max_dist * max_dist;
        for (i, d) in self.drops.iter().enumerate() {
            if !matches!(d.kind, DropKind::Item(_)) {
                continue;
            }
            let d2 = dist2_xy([origin[0], origin[1]], [d.pos[0], d.pos[1]]);
            if d2 < best_d2 {
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    pub fn try_pickup_nearest_item(&mut self, max_dist: f32) -> bool {
        let Some(idx) = self.nearest_item_drop(self.hero.pos, max_dist) else {
            return false;
        };
        if self.hero.inventory.is_bag_full() {
            self.push_toast("背包已满！按 I 打开背包清理", [1.0, 0.38, 0.32, 1.0]);
            return false;
        }
        let drop = self.drops.remove(idx);
        if let DropKind::Item(item) = drop.kind {
            let label = item.display_name();
            let col = item.rarity.color_rgba();
            let uid = self.hero.inventory.alloc_uid();
            let mut owned = item;
            owned.uid = uid;
            self.hero.inventory.add_to_bag(owned);
            self.sound_events.push(SoundEvent::ItemPickup);
            self.push_toast(format!("拾取：{label}"), col);
            return true;
        }
        false
    }

    pub fn spawn_loot_burst(&mut self, pos: [f32; 3], is_elite: bool) {
        let lv = self.hero.level.max(1);
        let fortune = matches!(self.hero.shrine_buff, Some((ShrineKind::Fortune, t)) if t > 0.0);
        // Offline policy, using the same draw order as older packs.
        let gold = self.drop_policy.gold.amount(
            lv,
            is_elite,
            fortune,
            self.hero.stats.gold_find,
            self.next_f32(),
        );
        if gold > 0 {
            let gp = self.scatter_drop_pos(pos, 2.0, 4.5);
            let id = self.alloc_id();
            self.drops.push(GroundDrop {
                id,
                pos: gp,
                kind: DropKind::Gold(gold),
                age: 0.0,
            });
        }
        let globe = self.drop_policy.globe;
        let chance = globe.chance.rate(is_elite);
        // Guaranteed globes (including default elites) consume no chance draw.
        if chance == 1.
            || (chance > 0. && self.next_f32() < chance + self.hero.stats.globe_chance * 0.01)
        {
            let hp = self.scatter_drop_pos(pos, 2.5, 5.5);
            let id = self.alloc_id();
            self.drops.push(GroundDrop {
                id,
                pos: hp,
                kind: DropKind::HealthGlobe(f32::from(globe.heal_pct) / 100.),
                age: 0.0,
            });
        }
        let breath = self.drop_policy.deaths_breath;
        if is_elite
            && lv >= u32::from(breath.min_level)
            && self.next_f32() < f32::from(breath.chance_pct) / 100.
        {
            let count = &mut self.hero.inventory.materials.deaths_breath;
            *count = count.saturating_add(1);
        }
        if !self.gem_defs.is_empty() && self.next_f32() < self.drop_policy.gems.rate(is_elite) {
            // Keep the selection draw even below the first tier, but never
            // substitute a locked gem if the catalog has no eligible entry.
            let pick = self.next_u32() as usize;
            if let Some(best) = self
                .gem_defs
                .iter()
                .map(|g| g.item_level)
                .filter(|&level| u32::from(level) <= lv)
                .max()
            {
                let pool: Vec<_> = self
                    .gem_defs
                    .iter()
                    .filter(|g| g.item_level == best)
                    .collect();
                let gem = pool[pick % pool.len()];
                self.hero.inventory.add_gems(&gem.id, 1);
                self.gems_found = self.gems_found.saturating_add(1);
                self.push_toast(format!("获得宝石：{}", gem.name), [0.55, 0.9, 1.0, 1.0]);
            }
        }
        // Equipment drop(s)
        let n_items = if is_elite {
            self.drop_policy.elite_count
        } else if self.next_f32() < f32::from(self.drop_policy.normal_chance) * 0.01 {
            1
        } else {
            0
        };
        for _ in 0..n_items {
            let mut r = self.rng;
            let uid = self.hero.inventory.alloc_uid();
            let rarity =
                self.drop_policy
                    .rarity_with_find(&mut r, is_elite, self.hero.stats.magic_find);
            let rolled = self.drop_policy.roll_reward(
                &mut r,
                uid,
                lv,
                rarity,
                &self.item_templates,
                &self.affix_defs,
            );
            self.rng = r;
            let Some(item) = rolled else { continue };
            let ip = self.scatter_drop_pos(pos, 2.5, 6.5);
            let id = self.alloc_id();
            let col = item.rarity.color_rgba();
            self.sound_events.push(SoundEvent::ItemDrop(item.rarity));
            if item.rarity >= ItemRarity::Rare {
                self.spawn_ring(ip, 1.0, 11.0, col, 0.55);
            }
            self.drops.push(GroundDrop {
                id,
                pos: ip,
                kind: DropKind::Item(item),
                age: 0.0,
            });
        }
        if self.drops.len() > 64 {
            let excess = self.drops.len() - 64;
            self.drops.drain(0..excess);
        }
    }

    fn place_item(&mut self, pos: [f32; 3], item: ItemInstance) {
        let id = self.alloc_id();
        self.drops.push(GroundDrop {
            id,
            pos,
            kind: DropKind::Item(item),
            age: 0.0,
        });
    }

    fn catalog_reward(
        &mut self,
        slot: Option<EquipSlot>,
        rarity: ItemRarity,
    ) -> Option<ItemInstance> {
        let uid = self.hero.inventory.alloc_uid();
        let lv = self.hero.level.max(1);
        match slot {
            Some(slot) => try_roll_item_for_slot(
                &mut self.rng,
                uid,
                lv,
                slot,
                rarity,
                &self.item_templates,
                &self.affix_defs,
            ),
            None => self.drop_policy.roll_reward(
                &mut self.rng,
                uid,
                lv,
                rarity,
                &self.item_templates,
                &self.affix_defs,
            ),
        }
    }

    pub fn spawn_forced_item(
        &mut self,
        pos: [f32; 3],
        slot: EquipSlot,
        rarity: ItemRarity,
    ) -> Option<ItemInstance> {
        let item = self.catalog_reward(Some(slot), rarity)?;
        self.place_item(pos, item.clone());
        Some(item)
    }

    fn bonus_drops(&mut self, pos: [f32; 3], source: BonusSource) {
        for i in 0..self.drop_policy.bonuses.len() {
            let (kind, slot, rarity) = self.drop_policy.bonuses[i];
            if kind != source {
                continue;
            }
            if let Some(item) = self.catalog_reward(slot, rarity) {
                let at = self.scatter_drop_pos(pos, 2.0, 6.5);
                self.place_item(at, item);
            }
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn scatter_drop_pos(&mut self, origin: [f32; 3], r_min: f32, r_max: f32) -> [f32; 3] {
        let ang = self.next_f32() * std::f32::consts::TAU;
        let dist = r_min + self.next_f32() * (r_max - r_min);
        let nx = origin[0] + ang.cos() * dist;
        let ny = origin[1] + ang.sin() * dist;
        if let Some(sq) = self.nav.sample(nx, ny) {
            if sq.is_walkable() {
                return [nx, ny, sq.height];
            }
        }
        origin
    }

    pub fn alive_monsters(&self) -> usize {
        self.monsters.iter().filter(|m| m.is_alive()).count()
    }

    fn draw_u32(rng: &mut u64) -> u32 {
        *rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*rng >> 32) as u32
    }

    fn draw_f32(rng: &mut u64) -> f32 {
        (Self::draw_u32(rng) & 0x00FF_FFFF) as f32 / 16_777_216.0
    }

    fn next_u32(&mut self) -> u32 {
        Self::draw_u32(&mut self.rng)
    }

    fn next_f32(&mut self) -> f32 {
        Self::draw_f32(&mut self.rng)
    }

    /// Deterministically populate walkable monster spawns away from `hero.pos`.
    pub fn spawn_wave(&mut self, table: &[MonsterStats], count: usize) {
        self.spawn_wave_filtered(table, &[], count);
    }

    /// Populate walkable monster spawns restricted to `allowed_indices` (when non-empty)
    /// so each area uses its thematic 4–6 Act I archetypes while keeping VRAM compact.
    pub fn spawn_wave_filtered(
        &mut self,
        table: &[MonsterStats],
        allowed_indices: &[usize],
        count: usize,
    ) {
        if table.is_empty() || count == 0 {
            return;
        }
        // Fixed actors belong to explicit encounters only.
        let ambient: Vec<_>;
        let allowed_indices =
            if allowed_indices.is_empty() && table.iter().any(|m| m.behavior.is_fixed()) {
                ambient = table
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !m.behavior.is_fixed())
                    .map(|(i, _)| i)
                    .collect();
                if ambient.is_empty() {
                    return;
                }
                &ambient[..]
            } else {
                allowed_indices
            };
        self.wave += 1;
        self.set_minion_pool(table, allowed_indices);
        // Refreshing ambient enemies must not erase active quest instances.
        self.monsters.retain(|m| m.site_key.is_some());
        self.target_monster_id = None;
        self.rng ^= (self.wave as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);

        let Ok(component) = self.nav.component(self.hero.pos) else {
            return;
        };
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
                    if (23.0 * 23.0..=170.0 * 170.0).contains(&d2)
                        && component.contains([px, py, sq.height])
                    {
                        candidates.push([px, py, sq.height]);
                    }
                }
            }
        }
        if candidates.len() < count {
            // Small quest interiors may have no cells in the usual outdoor band.
            for t in &self.nav.tiles {
                for (idx, sq) in t.squares.iter().enumerate() {
                    if !sq.is_walkable() {
                        continue;
                    }
                    let px = t.origin_x + ((idx % t.squares_x) as f32 + 0.5) * NAV_CELL_SIZE;
                    let py = t.origin_y + ((idx / t.squares_x) as f32 + 0.5) * NAV_CELL_SIZE;
                    let d2 = dist2_xy([px, py], [self.hero.pos[0], self.hero.pos[1]]);
                    if (4.0 * 4.0..23.0 * 23.0).contains(&d2)
                        && component.contains([px, py, sq.height])
                    {
                        candidates.push([px, py, sq.height]);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return;
        }
        drop(component);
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

        let mut chosen: Vec<[f32; 3]> = Vec::with_capacity(count.min(candidates.len()));
        for &c in &candidates {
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

        // Relax spacing only if necessary. Never fall back to another island.
        if chosen.len() < count {
            for c in candidates {
                if chosen.len() >= count {
                    break;
                }
                if !chosen.contains(&c) {
                    chosen.push(c);
                }
            }
        }
        for (idx, pos) in chosen.into_iter().enumerate() {
            let kind_idx = if allowed_indices.is_empty() {
                (self.next_u32() as usize) % table.len()
            } else {
                let pick = allowed_indices[(self.next_u32() as usize) % allowed_indices.len()];
                if pick < table.len() {
                    pick
                } else {
                    0
                }
            };
            let st = table[kind_idx];
            let is_elite =
                !st.behavior.is_fixed() && (idx == count.min(4) || (idx > 0 && idx % 9 == 0));
            self.spawn_monster(st, kind_idx, pos, self.wave, is_elite, None);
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

    /// Validate the entire group before placing any member. These actors
    /// keep their own loadouts and AI but do not roll ambient elite affixes.
    pub fn add_quest_sites(
        &mut self,
        table: &[MonsterStats],
        sites: &[crate::story::KillSite],
        mut lookup: impl FnMut(&str) -> Option<usize>,
    ) -> Result<(), String> {
        if sites.is_empty() {
            return Ok(());
        }
        let component = self.nav.component(self.hero.pos)?;
        let mut kinds = Vec::with_capacity(sites.len());
        let mut seen = std::collections::HashSet::new();
        for site in sites {
            let [x, y, z] = site.pos;
            let kind = lookup(site.actor())
                .filter(|&i| i < table.len())
                .ok_or_else(|| format!("missing quest actor {}", site.actor()))?;
            if site.area != self.area_id
                || !component.contains(site.pos)
                || !self
                    .nav
                    .height_at(x, y)
                    .is_some_and(|h| (h - z).abs() <= 0.001)
                || !seen.insert(&site.key)
                || self
                    .monsters
                    .iter()
                    .any(|m| m.site_key.as_ref() == Some(&site.key))
            {
                return Err(format!(
                    "invalid or occupied quest site {} at {:?} in {}",
                    site.actor(),
                    site.pos,
                    self.area_id
                ));
            }
            kinds.push(kind);
        }
        for (site, kind) in sites.iter().zip(kinds) {
            self.spawn_monster(
                table[kind],
                kind,
                site.pos,
                self.wave.saturating_add(1),
                false,
                Some(site.key.clone()),
            );
        }
        Ok(())
    }

    fn spawn_monster(
        &mut self,
        st: MonsterStats,
        kind_idx: usize,
        pos: [f32; 3],
        wave: u32,
        is_elite: bool,
        site_key: Option<String>,
    ) {
        let wave_scale = 1.0 + (wave.saturating_sub(1) as f32) * 0.22;
        let hp_mul = wave_scale * if is_elite { 1.85 } else { 1.0 };
        let dmg_mul =
            (1.0 + (wave.saturating_sub(1) as f32) * 0.14) * if is_elite { 1.35 } else { 1.0 };
        let xp_mul = if is_elite { 2.5 } else { 1.0 };
        let yaw = (self.hero.pos[1] - pos[1]).atan2(self.hero.pos[0] - pos[0]);
        let id = self.next_id;
        self.next_id += 1;
        let anim_offset = self.next_f32() * 1.5;
        let mut affixes = Vec::new();
        if is_elite {
            let first = EliteAffix::ALL[(self.next_u32() as usize) % EliteAffix::ALL.len()];
            affixes.push(first);
            let second = EliteAffix::ALL[(self.next_u32() as usize + 3) % EliteAffix::ALL.len()];
            if second != first {
                affixes.push(second);
            }
        }
        let fast_mult = if affixes.contains(&EliteAffix::Fast) {
            1.38
        } else {
            1.0
        };
        let skills = self
            .monster_loadouts
            .get(kind_idx)
            .cloned()
            .unwrap_or_default();
        let skill_cds = skills.iter().map(|sk| sk.cooldown.min(3.0)).collect();
        self.monsters.push(MonsterSim {
            id,
            kind_idx,
            is_elite,
            is_boss: false,
            boss_id: None,
            boss_name: None,
            boss_phase: 1,
            boss_scale: 1.0,
            boss_special_cd: 0.0,
            boss_telegraph: None,
            pos,
            yaw,
            home_pos: pos,
            site_key,
            hp: (st.max_hp * hp_mul).round(),
            max_hp: (st.max_hp * hp_mul).round(),
            radius: st.radius * if is_elite { 1.2 } else { 1.0 },
            aggro_range: st.aggro_range,
            attack_range: st.attack_range * if is_elite { 1.12 } else { 1.0 },
            move_speed: st.move_speed * fast_mult,
            damage: (st.damage * dmg_mul).round(),
            xp: ((st.xp as f32) * wave_scale * xp_mul).round() as u32,
            state: AnimState::Idle,
            state_time: anim_offset,
            attack_cd: 0.2 + anim_offset * 0.3,
            attack_hit_done: false,
            hit_flash: 0.0,
            death_timer: 0.0,
            anim_offset,
            affixes,
            affix_cd: 1.8 + anim_offset,
            shield_timer: 0.0,
            stun_timer: 0.0,
            freeze_timer: 0.0,
            slow_timer: 0.0,
            slow_frac: 0.0,
            fear_timer: 0.0,
            blind_timer: 0.0,
            chill_timer: 0.0,
            immobilize_timer: 0.0,
            weaken_timer: 0.0,
            weaken_frac: 0.0,
            conflag_timer: 0.0,
            conflag_crit: 0.0,
            rigor_timer: 0.0,
            rigor_frac: 0.0,
            exposure_timers: [0.0; 4],
            exposure_bonus: 0.0,
            behavior: st.behavior,
            monster_type: st.monster_type,
            is_skeleton: st.is_skeleton,
            behavior_cd: 1.4 + anim_offset,
            charge_timer: 0.0,
            charge_dir: [1.0, 0.0],
            goblin_escape_timer: 18.0,
            goblin_coin_timer: 0.9,
            goblin_alerted: false,
            skills,
            skill_cds,
        });
    }

    pub fn set_minion_pool(&mut self, table: &[MonsterStats], allowed: &[usize]) {
        let candidates = table
            .iter()
            .enumerate()
            .filter(|(i, m)| !m.behavior.is_fixed() && (allowed.is_empty() || allowed.contains(i)));
        self.minion = candidates
            .min_by_key(|(_, m)| (!m.is_skeleton, m.behavior != MonsterBehavior::Melee))
            .map(|(index, m)| (index, *m));
    }

    /// A quest can require distinct actors and waves concurrently. Preserve the
    /// previous group, including partially damaged actors and active bosses.
    pub fn add_encounter(&mut self, table: &[MonsterStats], allowed: &[usize], count: usize) {
        if count == 0 || allowed.is_empty() {
            return;
        }
        let mut previous = std::mem::take(&mut self.monsters);
        let old_wave = self.wave;
        let target = self.target_monster_id;
        let previous_pool = self.minion;
        self.spawn_wave_filtered(table, allowed, count);
        self.minion = previous_pool.or(self.minion);
        self.wave = old_wave;
        self.target_monster_id = target;
        previous.append(&mut self.monsters);
        self.monsters = previous;
    }

    pub fn active_boss(&self) -> Option<&MonsterSim> {
        self.monsters.iter().find(|m| m.is_boss && m.is_alive())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_boss(
        &mut self,
        id: &str,
        name: &str,
        max_hp: f32,
        damage: f32,
        radius: f32,
        scale: f32,
        xp: u32,
        pos_hint: Option<[f32; 3]>,
    ) -> u32 {
        if let Some(existing) = self.monsters.iter().find(|m| m.is_boss && m.is_alive()) {
            return existing.id;
        }
        let hpos = self.hero.pos;
        let pos = self
            .nav
            .component(hpos)
            .ok()
            .and_then(|component| {
                if let Some(p) = pos_hint.filter(|&p| component.contains(p)) {
                    return Some(p);
                }
                for step in 0..16 {
                    let ang = (step as f32) * std::f32::consts::TAU / 16.0;
                    let tx = hpos[0] + ang.cos() * 24.0;
                    let ty = hpos[1] + ang.sin() * 24.0;
                    if let Some(sq) = self.nav.sample(tx, ty) {
                        let p = [tx, ty, sq.height];
                        if component.contains(p) {
                            return Some(p);
                        }
                    }
                }
                component.nearest([hpos[0] + 18., hpos[1] + 18.])
            })
            .unwrap_or(hpos);
        let mid = self.alloc_id();
        let yaw = (hpos[1] - pos[1]).atan2(hpos[0] - pos[0]);
        self.monsters.push(MonsterSim {
            id: mid,
            kind_idx: usize::MAX,
            is_elite: true,
            is_boss: true,
            boss_id: Some(id.to_string()),
            boss_name: Some(name.to_string()),
            boss_phase: 1,
            boss_scale: scale,
            boss_special_cd: 2.0,
            boss_telegraph: None,
            pos,
            yaw,
            home_pos: pos,
            site_key: None,
            hp: max_hp,
            max_hp,
            radius,
            aggro_range: 120.0,
            attack_range: 11.5,
            move_speed: 14.5,
            damage,
            xp,
            state: AnimState::Run,
            state_time: 0.0,
            attack_cd: 0.6,
            attack_hit_done: false,
            hit_flash: 0.0,
            death_timer: 0.0,
            anim_offset: 0.0,
            affixes: Vec::new(),
            affix_cd: 0.0,
            shield_timer: 0.0,
            stun_timer: 0.0,
            freeze_timer: 0.0,
            slow_timer: 0.0,
            slow_frac: 0.0,
            fear_timer: 0.0,
            blind_timer: 0.0,
            chill_timer: 0.0,
            immobilize_timer: 0.0,
            weaken_timer: 0.0,
            weaken_frac: 0.0,
            conflag_timer: 0.0,
            conflag_crit: 0.0,
            rigor_timer: 0.0,
            rigor_frac: 0.0,
            exposure_timers: [0.0; 4],
            exposure_bonus: 0.0,
            behavior: MonsterBehavior::Melee,
            monster_type: None,
            is_skeleton: id.contains("skeleton"),
            behavior_cd: 0.0,
            charge_timer: 0.0,
            charge_dir: [1.0, 0.0],
            goblin_escape_timer: 0.0,
            goblin_coin_timer: 0.0,
            goblin_alerted: false,
            skills: Vec::new(),
            skill_cds: Vec::new(),
        });
        self.boss_phases_seen |= 1;
        self.pending_boss_phase_event = Some(1);
        self.spawn_ring(pos, 2.0, 20.0, [0.95, 0.22, 0.22, 0.92], 0.65);
        self.sound_events.push(SoundEvent::BossRoar);
        self.push_toast(format!("首领现身：{name}！"), [1.0, 0.36, 0.28, 1.0]);
        mid
    }

    /// Give monster `id` its data-driven special skills.
    pub fn set_monster_skills(&mut self, id: u32, skills: &[MonsterSkill]) {
        if let Some(m) = self.monsters.iter_mut().find(|m| m.id == id) {
            m.skills = skills.to_vec();
            m.skill_cds = skills.iter().map(|s| s.cooldown.min(3.0)).collect();
        }
    }

    /// Mark the area safe (no combat, full heal) or hostile; set from area data.
    pub fn set_safe(&mut self, safe: bool) {
        self.is_town = safe;
        if safe {
            self.hero.full_heal();
        }
    }

    /// Spawn a single Treasure Goblin (`盗宝地精`) at `pos_hint` (or on walkable NavMesh ~28–44u
    /// away from the hero). Flees dropping gold coins on aggro and bursts into a loot fountain on kill.
    pub fn spawn_treasure_goblin(
        &mut self,
        kind_idx: usize,
        pos_hint: Option<[f32; 3]>,
    ) -> Option<u32> {
        if self
            .monsters
            .iter()
            .any(|m| m.behavior == MonsterBehavior::Goblin && m.is_alive())
        {
            return None;
        }
        let hpos = self.hero.pos;
        let pos = pos_hint.or_else(|| {
            for &dist in &[32.0f32, 42.0, 24.0, 56.0] {
                for step in 0..16 {
                    let ang = (step as f32) * std::f32::consts::TAU / 16.0 + 0.35;
                    let tx = hpos[0] + ang.cos() * dist;
                    let ty = hpos[1] + ang.sin() * dist;
                    if let Some(sq) = self.nav.sample(tx, ty) {
                        if sq.is_walkable() {
                            return Some([tx, ty, sq.height]);
                        }
                    }
                }
            }
            None
        })?;
        let mid = self.alloc_id();
        let yaw = (hpos[1] - pos[1]).atan2(hpos[0] - pos[0]);
        let scale = 1.0 + (self.hero.level.saturating_sub(1) as f32) * 0.18;
        let max_hp = (240.0 * scale).round();
        self.monsters.push(MonsterSim {
            id: mid,
            kind_idx,
            is_elite: false,
            is_boss: false,
            boss_id: None,
            boss_name: Some("盗宝地精".into()),
            boss_phase: 1,
            boss_scale: 1.08,
            boss_special_cd: 0.0,
            boss_telegraph: None,
            pos,
            yaw,
            home_pos: pos,
            site_key: None,
            hp: max_hp,
            max_hp,
            radius: 2.1,
            aggro_range: 38.0,
            attack_range: 4.0,
            move_speed: 23.5,
            damage: 0.0,
            xp: 180,
            state: AnimState::Idle,
            state_time: 0.0,
            attack_cd: 0.0,
            attack_hit_done: false,
            hit_flash: 0.0,
            death_timer: 0.0,
            anim_offset: 0.0,
            affixes: Vec::new(),
            affix_cd: 0.0,
            shield_timer: 0.0,
            stun_timer: 0.0,
            freeze_timer: 0.0,
            slow_timer: 0.0,
            slow_frac: 0.0,
            fear_timer: 0.0,
            blind_timer: 0.0,
            chill_timer: 0.0,
            immobilize_timer: 0.0,
            weaken_timer: 0.0,
            weaken_frac: 0.0,
            conflag_timer: 0.0,
            conflag_crit: 0.0,
            rigor_timer: 0.0,
            rigor_frac: 0.0,
            exposure_timers: [0.0; 4],
            exposure_bonus: 0.0,
            behavior: MonsterBehavior::Goblin,
            monster_type: None,
            is_skeleton: false,
            behavior_cd: 0.0,
            charge_timer: 0.0,
            charge_dir: [1.0, 0.0],
            goblin_escape_timer: 18.0,
            goblin_coin_timer: 0.85,
            goblin_alerted: false,
            skills: Vec::new(),
            skill_cds: Vec::new(),
        });
        Some(mid)
    }

    /// Scatter destructible barrels/urns, chests, and shrines on walkable NavMesh for the area.
    /// `templates`: `(kind, subtype, label, app_sno)`.
    pub fn spawn_interact_props(
        &mut self,
        templates: &[(u8, u8, String, i32)],
        seed: u64,
        is_outdoor: bool,
        is_crypt: bool,
    ) {
        self.interact_props.clear();
        if self.is_town || templates.is_empty() {
            return;
        }
        let mut r = seed ^ 0xA076_1D64_78BD_642F;
        let mut next_u = || -> u32 {
            r ^= r >> 12;
            r ^= r << 25;
            r ^= r >> 27;
            (r.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
        };
        let hx = self.hero.pos[0];
        let hy = self.hero.pos[1];
        let mut cands = Vec::new();
        for t in &self.nav.tiles {
            for gy in (2..t.squares_y.saturating_sub(2)).step_by(3) {
                for gx in (2..t.squares_x.saturating_sub(2)).step_by(3) {
                    let sq = t.squares[gy * t.squares_x + gx];
                    if !sq.is_walkable() {
                        continue;
                    }
                    let px = t.origin_x + (gx as f32 + 0.5) * NAV_CELL_SIZE;
                    let py = t.origin_y + (gy as f32 + 0.5) * NAV_CELL_SIZE;
                    let d2 = dist2_xy([px, py], [hx, hy]);
                    if (15.0 * 15.0..=155.0 * 15.0).contains(&d2) {
                        cands.push([px, py, sq.height]);
                    }
                }
            }
        }
        cands.sort_by(|a, b| {
            dist2_xy([a[0], a[1]], [hx, hy]).total_cmp(&dist2_xy([b[0], b[1]], [hx, hy]))
        });
        let band = (cands.len() / 4).max(1);
        for i in (1..band).rev() {
            let j = (next_u() as usize) % (i + 1);
            cands.swap(i, j);
        }
        for i in (band..cands.len()).rev() {
            let span = i - band + 1;
            let j = band + (next_u() as usize) % span;
            cands.swap(i, j);
        }
        let mut chosen: Vec<[f32; 3]> = Vec::new();
        for c in cands {
            if chosen.len() >= 14 {
                break;
            }
            if chosen
                .iter()
                .all(|p| dist2_xy([p[0], p[1]], [c[0], c[1]]) >= 10.5 * 10.5)
            {
                chosen.push(c);
            }
        }
        let find_tpl = |kind: u8, pref_sub: u8| -> Option<&(u8, u8, String, i32)> {
            templates
                .iter()
                .find(|t| t.0 == kind && t.1 == pref_sub)
                .or_else(|| templates.iter().find(|t| t.0 == kind))
        };
        for (i, pos) in chosen.into_iter().enumerate() {
            let (kind, sub, label, app_sno) = if i == 0 || i == 7 {
                // Shrine (near start and mid-dungeon)
                let sk = (next_u() as u8) % 5;
                if let Some(t) = find_tpl(2, sk) {
                    (
                        WorldPropKind::Shrine(ShrineKind::from_u8(t.1)),
                        t.1,
                        t.2.clone(),
                        t.3,
                    )
                } else {
                    continue;
                }
            } else if i == 1 || i == 9 {
                // Chest (1 normal, 1 rare)
                let rare = i == 9;
                if let Some(t) = find_tpl(1, u8::from(rare)) {
                    (WorldPropKind::Chest { rare }, t.1, t.2.clone(), t.3)
                } else {
                    continue;
                }
            } else {
                let pref = if is_crypt {
                    1
                } else if is_outdoor {
                    2
                } else {
                    0
                };
                if let Some(t) = find_tpl(0, pref) {
                    (
                        WorldPropKind::Destructible { subtype: t.1 },
                        t.1,
                        t.2.clone(),
                        t.3,
                    )
                } else {
                    continue;
                }
            };
            let _ = sub;
            let id = self.alloc_id();
            self.interact_props.push(WorldPropSim {
                quest_marker: None,
                id,
                pos,
                radius: match kind {
                    WorldPropKind::Shrine(_) => 2.8,
                    WorldPropKind::Chest { .. } => 2.5,
                    WorldPropKind::Destructible { .. } => 2.2,
                },
                hp: 1.0,
                kind,
                opened: false,
                label,
                app_sno,
            });
        }
    }

    pub fn add_quest_prop(&mut self, key: &str, pos: [f32; 3], app_sno: i32) -> bool {
        if key.is_empty()
            || app_sno <= 0
            || !pos.into_iter().all(f32::is_finite)
            || !self.nav.is_walkable(pos[0], pos[1])
            || self
                .interact_props
                .iter()
                .any(|p| p.quest_marker.as_deref() == Some(key))
        {
            return false;
        }
        let id = self.alloc_id();
        self.interact_props.push(WorldPropSim {
            id,
            pos,
            radius: 2.2,
            hp: 1.,
            opened: true,
            kind: WorldPropKind::Destructible { subtype: 0 },
            label: String::new(),
            app_sno,
            quest_marker: Some(key.to_owned()),
        });
        true
    }

    /// Quest state owns these objects. Ordinary chests and breakables keep
    /// their existing state when the hero leaves a step or loads a checkpoint.
    pub fn sync_quest_props(&mut self, log: &crate::story::QuestLog) {
        for prop in &mut self.interact_props {
            if let Some(id) = &prop.quest_marker {
                prop.opened = !log.wants_destruction(&self.area_id, id);
                prop.hp = if prop.opened { 0. } else { 1. };
            }
        }
    }

    pub fn damage_props_in_radius(&mut self, origin: [f32; 3], radius: f32) -> u32 {
        self.damage_props(origin, radius, false)
    }

    fn damage_props(&mut self, origin: [f32; 3], radius: f32, quest_only: bool) -> u32 {
        let mut broken = Vec::new();
        for p in &mut self.interact_props {
            if p.opened
                || (quest_only && p.quest_marker.is_none())
                || !matches!(p.kind, WorldPropKind::Destructible { .. })
            {
                continue;
            }
            let r = radius + p.radius;
            if dist2_xy([origin[0], origin[1]], [p.pos[0], p.pos[1]]) <= r * r {
                p.hp = 0.0;
                p.opened = true;
                if let Some(key) = &p.quest_marker {
                    self.destroyed_markers.push(key.clone());
                }
                broken.push((p.pos, p.quest_marker.is_some()));
            }
        }
        let n = broken.len() as u32;
        self.props_broken = self.props_broken.saturating_add(n);
        for (pos, quest) in broken {
            self.spawn_ring(pos, 0.8, 5.8, [0.76, 0.56, 0.30, 0.82], 0.24);
            self.hit_bursts.push(HitBurst {
                pos,
                color: [0.82, 0.62, 0.34, 0.92],
                is_crit: false,
            });
            self.spawn_decal(pos, 2.2, [0.22, 0.16, 0.10, 0.45], 12.0);
            if quest {
                continue;
            }
            let roll = self.next_f32();
            if roll < 0.72 {
                let gold = (8 + (self.next_u32() % 18)) * self.hero.level.max(1);
                let id = self.alloc_id();
                let dp = self.scatter_drop_pos(pos, 1.0, 3.0);
                self.drops.push(GroundDrop {
                    id,
                    pos: dp,
                    kind: DropKind::Gold(gold),
                    age: 0.0,
                });
            } else {
                let id = self.alloc_id();
                let dp = self.scatter_drop_pos(pos, 1.0, 3.0);
                self.drops.push(GroundDrop {
                    id,
                    pos: dp,
                    kind: DropKind::HealthGlobe(0.22),
                    age: 0.0,
                });
            }
        }
        n
    }

    pub fn nearest_interact_prop(&self, pos: [f32; 3], max_dist: f32) -> Option<usize> {
        let mut best = None;
        let mut best_d2 = max_dist * max_dist;
        for (i, p) in self.interact_props.iter().enumerate() {
            if p.opened || matches!(p.kind, WorldPropKind::Destructible { .. }) {
                continue;
            }
            let d2 = dist2_xy([pos[0], pos[1]], [p.pos[0], p.pos[1]]);
            if d2 <= best_d2 {
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    pub fn try_interact_nearest_prop(&mut self, max_dist: f32) -> bool {
        let Some(idx) = self.nearest_interact_prop(self.hero.pos, max_dist) else {
            return false;
        };
        let (kind, pos, label) = {
            let p = &mut self.interact_props[idx];
            p.opened = true;
            (p.kind, p.pos, p.label.clone())
        };
        match kind {
            WorldPropKind::Chest { rare } => {
                self.chests_opened = self.chests_opened.saturating_add(1);
                self.spawn_ring(
                    pos,
                    1.5,
                    if rare { 14.0 } else { 10.0 },
                    if rare {
                        [1.0, 0.84, 0.24, 0.95]
                    } else {
                        [0.86, 0.72, 0.36, 0.88]
                    },
                    0.48,
                );
                self.sound_events.push(SoundEvent::GoldPickup);
                self.spawn_loot_burst(pos, true);
                if rare {
                    self.bonus_drops(pos, BonusSource::Chest);
                }
                self.push_toast(format!("开启：{label}"), [1.0, 0.86, 0.32, 1.0]);
            }
            WorldPropKind::Shrine(sk) => {
                self.shrines_used = self.shrines_used.saturating_add(1);
                let col = sk.color_rgba();
                self.spawn_ring(pos, 1.5, 16.0, col, 0.55);
                self.sound_events.push(SoundEvent::LevelUp);
                if sk == ShrineKind::Healing {
                    self.hero.hp = self.hero.max_hp;
                    self.hero.fury = self.hero.max_fury;
                } else {
                    self.hero.shrine_buff = Some((sk, 30.0));
                }
                self.push_toast(format!("{}：{}", sk.name_zh(), sk.buff_desc_zh()), col);
            }
            WorldPropKind::Destructible { .. } => {}
        }
        true
    }

    pub fn grant_quest_reward(
        &mut self,
        xp: u32,
        gold: u32,
        rarity: ItemRarity,
    ) -> Option<ItemInstance> {
        self.hero.inventory.gold = self.hero.inventory.gold.saturating_add(gold);
        self.grant_hero_xp(xp);
        self.sound_events.push(SoundEvent::QuestComplete);
        let item = self.catalog_reward(None, rarity)?;
        if !self.hero.inventory.add_to_bag(item.clone()) {
            self.place_item(self.hero.pos, item.clone());
        }
        Some(item)
    }

    fn grant_hero_xp(&mut self, xp: u32) {
        let xp = xp
            .saturating_add((xp as f32 * self.hero.stats.exp_bonus.max(0.0) * 0.01).round() as u32);
        let boosted = if matches!(self.hero.shrine_buff, Some((ShrineKind::Enlightened, t)) if t > 0.0)
        {
            ((xp as f32) * 1.40).round() as u32
        } else {
            xp
        };
        self.hero.xp = self.hero.xp.saturating_add(boosted);
        while self.hero.xp >= self.hero.xp_next {
            self.hero.xp -= self.hero.xp_next;
            self.hero.level += 1;
            self.hero.recompute_stats(&self.exp_table);
            self.hero.hp = self.hero.max_hp;
            self.hero.fury = self.hero.max_fury;
            let hp = self.hero.pos;
            self.popups.push(DamagePopup {
                pos: [hp[0], hp[1], hp[2] + 10.0],
                vel: [0.0, 0.0, 8.5],
                value: self.hero.level as i32,
                kind: PopupKind::LevelUp,
                color: None,
                age: 0.0,
                max_age: 1.4,
            });
            self.spawn_ring(hp, 2.0, 22.0, [1.0, 0.90, 0.35, 0.95], 0.65);
            self.sound_events.push(SoundEvent::LevelUp);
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

    pub fn show_voice_banner(
        &mut self,
        speaker: impl Into<String>,
        portrait_key: impl Into<String>,
        text: impl Into<String>,
        duration: f32,
    ) {
        self.voice_banner = Some(VoiceBanner {
            speaker: speaker.into(),
            portrait_key: portrait_key.into(),
            text: text.into(),
            age: 0.0,
            max_age: duration.max(1.5),
        });
    }

    /// Show a Switch-style non-blocking NPC portrait voice banner AND queue the paired
    /// official `zhCN` voice audio key for immediate playback by the audio host.
    pub fn show_voice_banner_voiced(
        &mut self,
        speaker: impl Into<String>,
        portrait_key: impl Into<String>,
        text: impl Into<String>,
        voice_key: &str,
        duration: f32,
    ) {
        self.show_voice_banner(speaker, portrait_key, text, duration);
        if !voice_key.is_empty() {
            self.pending_voice_key = Some(voice_key.to_string());
        }
    }

    pub fn step(&mut self, input: CombatInput) {
        let dt = input.dt.clamp(0.0, 0.08);
        if dt <= 0.0 {
            return;
        }

        // Age popups (ballistic arc for combat damage, smooth float for heal/gold/level-up)
        for p in &mut self.popups {
            p.age += dt;
            p.pos[0] += p.vel[0] * dt;
            p.pos[1] += p.vel[1] * dt;
            p.pos[2] += p.vel[2] * dt;
            if matches!(
                p.kind,
                PopupKind::Normal | PopupKind::Crit | PopupKind::HeroHit
            ) {
                p.vel[2] -= 22.0 * dt;
            }
        }
        self.popups.retain(|p| p.age < p.max_age);

        if let Some(vb) = self.voice_banner.as_mut() {
            vb.age += dt;
            if vb.age >= vb.max_age {
                self.voice_banner = None;
            }
        }

        for r in &mut self.rings {
            r.age += dt;
        }
        self.rings.retain(|r| r.age < r.max_age);

        for t in &mut self.toasts {
            t.age += dt;
        }
        self.toasts.retain(|t| t.age < t.max_age);

        for d in &mut self.drops {
            d.age += dt;
        }
        for dc in &mut self.decals {
            dc.age += dt;
        }
        self.decals.retain(|dc| dc.age < dc.max_age);
        self.shake_timer = (self.shake_timer - dt).max(0.0);
        if self.hitstop_timer > 0.0 {
            self.hitstop_timer = (self.hitstop_timer - dt).max(0.0);
            for m in &mut self.monsters {
                m.hit_flash = (m.hit_flash - dt * 0.35).max(0.0);
            }
            return;
        }

        // Cooldowns & timers
        for cd in &mut self.hero.skill_cds {
            *cd = (*cd - dt).max(0.0);
        }
        self.hero.dash_cd = self.hero.skill_cds[2];
        self.hero.dodge_cd = (self.hero.dodge_cd - dt).max(0.0);
        self.hero.potion_cd = (self.hero.potion_cd - dt).max(0.0);
        self.hero.hit_flash = (self.hero.hit_flash - dt).max(0.0);
        self.hero.invuln_timer = (self.hero.invuln_timer - dt).max(0.0);
        self.hero.root_timer = (self.hero.root_timer - dt).max(0.0);
        if self.hero.buff_timer > 0.0 {
            self.hero.buff_timer = (self.hero.buff_timer - dt).max(0.0);
            if self.hero.buff_timer <= 0.0 {
                self.hero.buff_dmg_bonus = 0.0;
                self.hero.buff_armor_bonus = 0.0;
                self.hero.buff_speed_bonus = 0.0;
                self.hero.shield_hp = 0.0;
            }
        }
        if self.hero.hit_speed_timer > 0.0 {
            self.hero.hit_speed_timer = (self.hero.hit_speed_timer - dt).max(0.0);
            if self.hero.hit_speed_timer <= 0.0 {
                self.hero.hit_speed_bonus = 0.0;
            }
        }
        if self.hero.cast_speed_timer > 0.0 {
            self.hero.cast_speed_timer = (self.hero.cast_speed_timer - dt).max(0.0);
            if self.hero.cast_speed_timer <= 0.0 {
                self.hero.cast_speed_bonus = 0.0;
            }
        }
        if self.hero.vision_quest_timer > 0.0 {
            self.hero.vision_quest_timer = (self.hero.vision_quest_timer - dt).max(0.0);
            if self.hero.vision_quest_timer <= 0.0 {
                self.hero.vision_quest_bonus = 0.0;
            }
        }
        self.hero.rathma_shield_cd = (self.hero.rathma_shield_cd - dt).max(0.0);
        self.hero.cheat_death_cd = (self.hero.cheat_death_cd - dt).max(0.0);
        if self.hero.cheat_death_buff_timer > 0.0 {
            self.hero.cheat_death_buff_timer = (self.hero.cheat_death_buff_timer - dt).max(0.0);
            if self.hero.cheat_death_buff_timer <= 0.0 {
                self.hero.cheat_death_dr = 0.0;
                self.hero.cheat_death_dmg_bonus = 0.0;
                self.hero.cheat_death_lok = 0.0;
            }
        }
        if self.hero.seize_as_timer > 0.0 {
            self.hero.seize_as_timer = (self.hero.seize_as_timer - dt).max(0.0);
            if self.hero.seize_as_timer <= 0.0 {
                self.hero.seize_as_bonus = 0.0;
            }
        }
        if self.hero.rampage_timer > 0.0 {
            self.hero.rampage_timer = (self.hero.rampage_timer - dt).max(0.0);
            if self.hero.rampage_timer <= 0.0 {
                self.hero.rampage_stacks = 0;
            }
        }
        if self.hero.momentum_timer > 0.0 {
            self.hero.momentum_timer = (self.hero.momentum_timer - dt).max(0.0);
            if self.hero.momentum_timer <= 0.0 {
                self.hero.momentum_bonus = 0.0;
            }
        }
        if self.hero.pound_timer > 0.0 {
            self.hero.pound_timer = (self.hero.pound_timer - dt).max(0.0);
            if self.hero.pound_timer <= 0.0 {
                self.hero.pound_stacks = 0;
            }
        }
        if self.hero.feast_timer > 0.0 {
            self.hero.feast_timer = (self.hero.feast_timer - dt).max(0.0);
            if self.hero.feast_timer <= 0.0 {
                self.hero.feast_stacks = 0;
            }
        }
        if let Some((sk, rem)) = self.hero.shrine_buff {
            let next = rem - dt;
            self.hero.shrine_buff = if next > 0.0 { Some((sk, next)) } else { None };
        }
        if self.streak_timer > 0.0 {
            self.streak_timer = (self.streak_timer - dt).max(0.0);
            if self.streak_timer <= 0.0 {
                if self.kill_streak >= 5 {
                    let bonus = self.kill_streak.saturating_mul(12);
                    self.grant_hero_xp(bonus);
                    self.push_toast(
                        format!("大屠杀 {} 杀！经验 +{}", self.kill_streak, bonus),
                        [1.0, 0.84, 0.34, 1.0],
                    );
                }
                self.kill_streak = 0;
            }
        }
        if self.streak_banner_timer > 0.0 {
            self.streak_banner_timer = (self.streak_banner_timer - dt).max(0.0);
        }
        if let Some((_, rem)) = self.not_ready_msg.as_mut() {
            *rem -= dt;
            if *rem <= 0.0 {
                self.not_ready_msg = None;
            }
        }
        let rate = if matches!(self.hero.state, AnimState::Attack1 | AnimState::Attack2) {
            self.hero.primary_rate
        } else {
            1.
        };
        self.hero.state_time += dt * rate;
        self.step_bleeds(dt);

        if self.hero.is_alive() {
            if let Some((frac, delay)) = self.hero.stats.passives.galvanizing_ward {
                self.hero.no_damage_timer += dt;
                if self.hero.no_damage_timer >= delay {
                    self.hero.shield_hp =
                        self.hero.shield_hp.max((self.hero.max_hp * frac).round());
                }
            }
            let regen = self.life_per_second();
            self.hero.hp = (self.hero.hp + regen * dt).min(self.hero.max_hp);
            if self.is_town {
                self.hero.hp = (self.hero.hp + self.hero.max_hp * 0.25 * dt).min(self.hero.max_hp);
                self.hero.fury = (self.hero.fury + 30.0 * dt).min(self.hero.max_fury);
            } else {
                let base = match (&self.hero.discipline_rules, self.hero.class) {
                    (Some(d), HeroClass::DemonHunter) => d.hatred_regen,
                    _ => self
                        .hero
                        .stats
                        .passives
                        .fury_per_second
                        .unwrap_or_else(|| self.hero.class.resource_regen()),
                };
                let mut regen = base + self.hero.stats.resource_for(self.hero.class).regen;
                if self.hero.class == HeroClass::WitchDoctor {
                    regen += self.hero.max_fury * self.hero.stats.passives.mana_regen_pct;
                    if self.hero.vision_quest_timer > 0.0 {
                        regen *= 1. + self.hero.vision_quest_bonus;
                    }
                    let mut bonus = 0.0f32;
                    for (rem, rate) in &mut self.hero.spirit_mana_bufs {
                        let step = (*rem).min(dt);
                        bonus += *rate * step;
                        *rem -= dt;
                    }
                    self.hero.spirit_mana_bufs.retain(|(rem, _)| *rem > 0.0);
                    self.hero.fury = (self.hero.fury + bonus).clamp(0.0, self.hero.max_fury);
                } else if self.hero.class == HeroClass::Monk {
                    if let Some((_, spirit_ps)) = self.hero.stats.passives.mantra_resonance {
                        if self.hero.skills.iter().any(|sk| sk.category == 14) {
                            regen += spirit_ps;
                        }
                    }
                }
                self.hero.fury = (self.hero.fury + regen * dt).clamp(0.0, self.hero.max_fury);
            }
            if self.hero.class == HeroClass::DemonHunter {
                if let Some(d) = &self.hero.discipline_rules {
                    let regen = (d.regen + self.hero.stats.resources[6].regen).max(0.0);
                    self.hero.discipline =
                        (self.hero.discipline + regen * dt).clamp(0.0, self.hero.discipline_max());
                }
            }
            let prev_pos = self.hero.pos;
            self.step_hero(input, dt);
            let moved = ((self.hero.pos[0] - prev_pos[0]).powi(2)
                + (self.hero.pos[1] - prev_pos[1]).powi(2))
            .sqrt();
            if moved > 0.05 {
                self.hero.still_time = 0.0;
                self.hero.move_since_still += dt;
                if let Some((dmg, req, dur)) = self.hero.stats.passives.move_dist_dmg {
                    self.hero.move_dist_accum += moved;
                    if self.hero.move_dist_accum >= req {
                        self.hero.move_dist_accum -= req;
                        self.hero.momentum_bonus = dmg;
                        self.hero.momentum_timer = self.hero.momentum_timer.max(dur);
                    }
                }
                if let Some((_, _, reset_sec)) = self.hero.stats.passives.still_regen_stacks {
                    if self.hero.move_since_still >= reset_sec {
                        self.hero.brooding_stacks = 0;
                    }
                }
            } else {
                self.hero.still_time += dt;
                self.hero.move_since_still = 0.0;
                if let Some((_, max_stacks, _)) = self.hero.stats.passives.still_regen_stacks {
                    let stacks = (self.hero.still_time.floor() as u8).min(max_stacks);
                    self.hero.brooding_stacks = self.hero.brooding_stacks.max(stacks);
                }
            }
        }

        self.step_projectiles(dt);
        self.step_enemy_projectiles(dt);
        self.step_hazards(dt);
        self.step_summons(dt);
        self.step_monsters(dt);
        self.resolve_separation();
        self.step_drops(input.pickup_pressed);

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
                vel: [0.0, 0.0, 6.2],
                value: heal as i32,
                kind: PopupKind::Heal,
                color: None,
                age: 0.0,
                max_age: 0.85,
            });
            self.spawn_ring(p, 1.5, 10.5, [0.25, 0.95, 0.42, 0.85], 0.36);
            self.sound_events.push(SoundEvent::Potion);
        }

        let mlen = (input.move_x * input.move_x + input.move_y * input.move_y).sqrt();
        let has_move = mlen > 0.08;
        let can_walk = has_move && self.hero.root_timer <= 0.0;
        let (mx, my) = if has_move {
            (input.move_x / mlen, input.move_y / mlen)
        } else {
            (0.0, 0.0)
        };

        // Active Switch Right-Stick Dodge Roll (evasive tumble with i-frames).
        if self.hero.dodge_timer > 0.0 {
            self.hero.dodge_timer = (self.hero.dodge_timer - dt).max(0.0);
            let dir = self.hero.dodge_dir;
            let moved = slide_move(
                &self.nav,
                &mut self.hero.pos,
                dir[0],
                dir[1],
                HERO_DODGE_SPEED,
                dt,
            );
            if self.hero.dodge_timer <= 0.0 || !moved {
                self.hero.dodge_timer = 0.0;
                self.hero.set_state(AnimState::Idle);
            }
            return;
        }

        // Trigger Switch Right-Stick Dodge Roll (`dodge_dir` non-zero and off cooldown).
        let dlen = (input.dodge_dir[0] * input.dodge_dir[0]
            + input.dodge_dir[1] * input.dodge_dir[1])
            .sqrt();
        if dlen > 0.15 && self.hero.dodge_cd <= 0.0 && self.hero.dash_timer <= 0.0 {
            let dir = [input.dodge_dir[0] / dlen, input.dodge_dir[1] / dlen];
            self.hero.dodge_dir = dir;
            self.hero.dodge_timer = HERO_DODGE_DURATION;
            self.hero.dodge_cd = HERO_DODGE_COOLDOWN;
            self.hero.invuln_timer = self.hero.invuln_timer.max(HERO_DODGE_DURATION + 0.06);
            self.hero.yaw = dir[1].atan2(dir[0]);
            self.hero.set_state(AnimState::Dash);
            self.sound_events.push(SoundEvent::Dodge);
            let p = self.hero.pos;
            self.spawn_ring(p, 1.2, 6.2, [0.88, 0.82, 0.72, 0.52], 0.24);
            return;
        }

        // Active Dash (from any class's Dash skill)
        if self.hero.dash_timer > 0.0 {
            self.hero.dash_timer = (self.hero.dash_timer - dt).max(0.0);
            let dir = self.hero.dash_dir;
            let moved = slide_move(
                &self.nav,
                &mut self.hero.pos,
                dir[0],
                dir[1],
                self.hero.dash_speed,
                dt,
            );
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
            let dmg = self.hero_effective_damage() * self.hero.dash_dmg_mult;
            let kb = self.hero.dash_knockback;
            let dash_meta = HitMeta {
                crit_bonus: self.hero.dash_crit_bonus,
                element: self.hero.dash_element,
                hatred_spender: self.hero.dash_hatred_spender,
                from_summon: false,
                power_sno: self.hero.dash_power_sno,
            };
            for (i, id) in hits {
                self.hero.dash_hit_ids.push(id);
                self.damage_with_meta(i, dmg, dir, kb, false, dash_meta);
                if let Some(gain) = self.hero.dash_first_hit.take() {
                    let mult = if self.hero.class == HeroClass::Barbarian {
                        1. + self.hero.stats.passives.fury_gen_bonus
                    } else {
                        1.
                    };
                    self.hero.fury = (self.hero.fury + gain * mult).min(self.hero.max_fury);
                }
            }
            self.damage_props_in_radius(hpos, HERO_RADIUS + 4.5);
            if self.hero.dash_timer <= 0.0 || !moved {
                self.hero.set_state(AnimState::Idle);
            }
            return;
        }

        // Slot 2 (Mobility / Dash / Buff)
        if input.dash_pressed && self.try_cast_instant_skill(2, has_move, mx, my) {
            return;
        }

        // Slot 3 (Signature / CC / Summon / GroundDot)
        if input.skill3_pressed && self.try_cast_instant_skill(3, has_move, mx, my) {
            return;
        }

        // Slot 4 (Defensive / Buff — Switch ZL / L2)
        if input.skill4_pressed && self.try_cast_instant_skill(4, has_move, mx, my) {
            return;
        }

        // Slot 5 (Ultimate / AoE — Switch ZR / R2)
        if input.skill5_pressed && self.try_cast_instant_skill(5, has_move, mx, my) {
            return;
        }

        // Slot 1 (Secondary: ChannelAoe OR instant spender)
        let already_ch = self.hero.state == AnimState::Whirlwind;
        if let SkillEffect::ChannelAoe {
            range,
            dmg_mult,
            tick,
            move_speed_mult,
        } = self.hero.skills[1].effect
        {
            let channel = &self.hero.skills[1];
            let drain = self
                .hero
                .discounted_base(channel, channel.resource_per_sec.max(1.0));
            let minimum = if already_ch {
                (drain * dt).min(0.5)
            } else {
                self.hero.discounted_base(channel, HERO_WW_MIN_FURY)
            };
            let rune = self.hero.skill_runes[1];
            let (color, _, _, r_rad, _) = self.hero.skills[1].rune_style(rune);
            let can_ch = input.whirlwind_held
                && self.hero.fury >= self.hero.effective_resource_cost(channel, minimum);
            if can_ch {
                if !already_ch {
                    self.hero.state = AnimState::Whirlwind;
                    self.hero.state_time = 0.0;
                    self.hero.ww_tick = 0.04;
                    self.sound_events.push(SoundEvent::Whirlwind);
                }
                self.hero.spend(drain * dt);
                if can_walk {
                    let shrine_spd =
                        if matches!(self.hero.shrine_buff, Some((ShrineKind::Frenzied, _))) {
                            0.25
                        } else {
                            0.0
                        };
                    let hit_spd = if self.hero.hit_speed_timer > 0.0 {
                        self.hero.hit_speed_bonus
                    } else {
                        0.0
                    };
                    let cast_spd = if self.hero.cast_speed_timer > 0.0 {
                        self.hero.cast_speed_bonus
                    } else {
                        0.0
                    };
                    let pound_spd = self
                        .hero
                        .stats
                        .passives
                        .globe_regen_speed
                        .map_or(0.0, |(_, spd, _, _)| {
                            spd * f32::from(self.hero.pound_stacks)
                        });
                    let spd = HERO_BASE_SPEED
                        * (self.hero.move_speed_mult
                            + self.hero.buff_speed_bonus
                            + hit_spd
                            + cast_spd
                            + pound_spd
                            + shrine_spd)
                        * move_speed_mult;
                    slide_move(&self.nav, &mut self.hero.pos, mx, my, spd, dt);
                    self.hero.yaw = my.atan2(mx);
                }
                self.hero.ww_tick -= dt;
                if self.hero.ww_tick <= 0.0 {
                    let seize = if self.hero.seize_as_timer > 0.0 {
                        1. + self.hero.seize_as_bonus
                    } else {
                        1.
                    };
                    let as_mult = self
                        .hero
                        .targeted_attack_speed(self.hero.skills[1].power_sno)
                        * seize;
                    self.hero.ww_tick = (tick / as_mult).max(0.05);
                    let hpos = self.hero.pos;
                    let eff_range = range * r_rad;
                    self.spawn_ring(
                        hpos,
                        4.0,
                        eff_range,
                        [color[0], color[1], color[2], 0.72],
                        0.22,
                    );
                    let mult = self
                        .hero
                        .skill_damage_mult(&self.hero.skills[1], rune, dmg_mult);
                    let dmg = self.hero_effective_damage() * mult;
                    let targets = self.monsters_in_radius(hpos, eff_range);
                    let ch_meta = cast_meta(
                        &self.hero,
                        &self.hero.skills[1],
                        rune,
                        self.hero.bonuses(&self.hero.skills[1]).crit_pct * 0.01,
                    );
                    for idx in targets {
                        let mp = self.monsters[idx].pos;
                        let (dx, dy) = norm_xy(mp[0] - hpos[0], mp[1] - hpos[1]);
                        self.damage_with_meta(idx, dmg, [dx, dy], 1.4, false, ch_meta);
                    }
                    self.damage_props_in_radius(hpos, eff_range);
                }
                return;
            } else if already_ch {
                self.hero.set_state(AnimState::Idle);
            }
        } else {
            if already_ch {
                self.hero.set_state(AnimState::Idle);
            }
            if input.whirlwind_held && self.try_cast_instant_skill(1, has_move, mx, my) {
                return;
            }
        }

        // Active primary swing / cast
        let in_attack = matches!(self.hero.state, AnimState::Attack1 | AnimState::Attack2);
        if in_attack {
            if !self.hero.attack_hit_done && self.hero.state_time >= HERO_CLEAVE_HIT_TIME {
                self.hero.attack_hit_done = true;
                self.execute_primary_hit();
            }
            if self.hero.state_time >= HERO_CLEAVE_DURATION {
                self.hero.set_state(AnimState::Idle);
            } else {
                if (input.cleave_pressed || input.cleave_held)
                    && self.hero.state_time >= HERO_CLEAVE_CHAIN_TIME
                    && self.start_primary(has_move, mx, my)
                {
                    return;
                }
                if can_walk && self.hero.state_time > 0.24 {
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

        // Start primary skill (slot 0)
        if (input.cleave_pressed || input.cleave_held) && self.start_primary(has_move, mx, my) {
            return;
        }

        // Normal Run / Idle
        if can_walk {
            let shrine_spd = if matches!(self.hero.shrine_buff, Some((ShrineKind::Frenzied, _))) {
                0.25
            } else {
                0.0
            };
            let hit_spd = if self.hero.hit_speed_timer > 0.0 {
                self.hero.hit_speed_bonus
            } else {
                0.0
            };
            let cast_spd = if self.hero.cast_speed_timer > 0.0 {
                self.hero.cast_speed_bonus
            } else {
                0.0
            };
            let pound_spd = self
                .hero
                .stats
                .passives
                .globe_regen_speed
                .map_or(0.0, |(_, spd, _, _)| {
                    spd * f32::from(self.hero.pound_stacks)
                });
            let spd = HERO_BASE_SPEED
                * (self.hero.move_speed_mult
                    + self.hero.buff_speed_bonus
                    + hit_spd
                    + cast_spd
                    + pound_spd
                    + shrine_spd)
                    .clamp(0.8, 2.05);
            let moved = slide_move(&self.nav, &mut self.hero.pos, mx, my, spd, dt);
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

    #[inline]
    fn hero_effective_damage(&self) -> f32 {
        let shrine_dmg = if matches!(self.hero.shrine_buff, Some((ShrineKind::Frenzied, _))) {
            0.25
        } else {
            0.0
        };
        self.hero.damage_base * (1.0 + self.hero.buff_dmg_bonus + shrine_dmg)
    }

    fn nearby_quest_prop(&self, range: f32) -> Option<[f32; 3]> {
        let at = self.hero.pos;
        self.interact_props
            .iter()
            .filter(|p| p.quest_marker.is_some() && !p.opened)
            .map(|p| (dist2_xy([at[0], at[1]], [p.pos[0], p.pos[1]]), p.pos))
            .filter(|(d, _)| *d <= range * range)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }

    fn aim_toward_nearest(&mut self, max_range: f32, has_move: bool, mx: f32, my: f32) {
        if has_move {
            self.hero.yaw = my.atan2(mx);
        }
        if let Some(mp) = self
            .nearest_alive_monster(self.hero.pos, max_range)
            .map(|ti| self.monsters[ti].pos)
            .or_else(|| self.nearby_quest_prop(max_range))
        {
            let (dx, dy) = norm_xy(mp[0] - self.hero.pos[0], mp[1] - self.hero.pos[1]);
            let dot = dx * self.hero.yaw.cos() + dy * self.hero.yaw.sin();
            if !has_move || dot >= -0.25 {
                self.hero.yaw = dy.atan2(dx);
            }
        }
    }

    fn begin_cast(&mut self, slot: usize) -> Option<(SkillSpec, u8)> {
        let (base_cost, cooldown) = self.hero.ready_cast(slot)?;
        if self.hero.dash_timer > 0. {
            self.hero.end_dash();
        }
        if base_cost > 0. {
            if self.hero.uses_discipline(&self.hero.skills[slot]) {
                let paid = self
                    .hero
                    .effective_resource_cost(&self.hero.skills[slot], base_cost);
                self.hero.discipline = (self.hero.discipline - paid).max(0.);
            } else if self.hero.class == HeroClass::Monk && self.hero.skills[slot].category == 14 {
                let paid = self
                    .hero
                    .effective_resource_cost(&self.hero.skills[slot], base_cost);
                let cost = paid.clamp(0., self.hero.fury.max(0.));
                self.hero.fury -= cost;
                if self.hero.is_alive() {
                    self.hero.hp = (self.hero.hp
                        + cost * self.hero.stats.resource_for(self.hero.class).life_per_spent)
                        .min(self.hero.max_hp);
                }
            } else {
                self.hero.spend(base_cost);
            }
        }
        if self.hero.class == HeroClass::WitchDoctor && self.hero.skills[slot].category == 7 {
            if let Some((amount, dur)) = self.hero.stats.passives.spirit_mana_return {
                if self.hero.spirit_mana_bufs.len() >= 16 {
                    self.hero.spirit_mana_bufs.remove(0);
                }
                self.hero.spirit_mana_bufs.push((dur, amount / dur));
            }
        }
        let cast_sno = self.hero.skills[slot].power_sno;
        let mut cast_res_gain = 0.0f32;
        let mut cast_spd_buff: Option<(f32, f32)> = None;
        let mut cast_invuln: Option<(f32, f32)> = None;
        for tp in &self.hero.targeted_passives {
            if !tp.targets.iter().any(|&(g, id)| g == 0 && id == cast_sno) {
                continue;
            }
            match tp.kind {
                crate::passives::Kind::SkillCastResource => cast_res_gain += tp.value,
                crate::passives::Kind::SkillCastMoveSpeed => {
                    let (b, d) = cast_spd_buff.unwrap_or((0., 0.));
                    cast_spd_buff = Some((b.max(tp.value), d.max(tp.secondary)));
                }
                crate::passives::Kind::SkillCastInvuln if self.hero.rathma_shield_cd <= 0.0 => {
                    cast_invuln = Some((tp.value, tp.secondary));
                }
                _ => {}
            }
        }
        if cast_res_gain > 0. {
            let gen_mult = if self.hero.class == HeroClass::Barbarian {
                1. + self.hero.stats.passives.fury_gen_bonus
            } else {
                1.
            };
            self.hero.fury = (self.hero.fury + cast_res_gain * gen_mult).min(self.hero.max_fury);
        }
        if let Some((bonus, dur)) = cast_spd_buff {
            self.hero.cast_speed_bonus = self.hero.cast_speed_bonus.max(bonus);
            self.hero.cast_speed_timer = self.hero.cast_speed_timer.max(dur);
        }
        if let Some((dur, icd)) = cast_invuln {
            self.hero.invuln_timer = self.hero.invuln_timer.max(dur);
            self.hero.rathma_shield_cd = icd;
        }
        if self.hero.class == HeroClass::Wizard {
            if let Some((bonus, needed)) = self.hero.stats.passives.signature_empower {
                if self.hero.skills[slot].category == 3 {
                    self.hero.dynamo_stacks = (self.hero.dynamo_stacks + 1).min(needed);
                } else if self.hero.dynamo_stacks >= needed
                    && !matches!(self.hero.skills[slot].effect, SkillEffect::Buff { .. })
                {
                    self.hero.dynamo_armed = bonus;
                    self.hero.dynamo_stacks = 0;
                }
            }
        }
        self.hero.skill_cds[slot] = cooldown;
        self.hero.skill_cd_max[slot] = cooldown;
        self.hero.blood_cd_reduced[slot] = false;
        if slot == 2 {
            self.hero.dash_cd = cooldown;
        }
        Some((self.hero.skills[slot].clone(), self.hero.skill_runes[slot]))
    }

    fn start_primary(&mut self, has_move: bool, mx: f32, my: f32) -> bool {
        let Some(cast) = self.begin_cast(0) else {
            return false;
        };
        let aim_r = match cast.0.effect {
            SkillEffect::Projectile { range, .. } => range.min(48.0),
            _ => 19.0,
        };
        self.aim_toward_nearest(aim_r, has_move, mx, my);
        self.hero.cleave_alt = !self.hero.cleave_alt;
        self.hero.state = if self.hero.cleave_alt {
            AnimState::Attack1
        } else {
            AnimState::Attack2
        };
        self.hero.state_time = 0.0;
        self.hero.attack_hit_done = false;
        self.hero.pending_skill_slot = 0;
        self.hero.pending_primary = Some(cast);
        // Scale contact, recovery and the animation pose together. Cast
        // cooldowns and ongoing effects continue to use elapsed seconds.
        let mut rate = self.hero.stats.aps / crate::items::BASE_ATTACKS_PER_SECOND;
        if self.hero.class == HeroClass::Monk
            && self.hero.stats.passives.spirit_gen_speed > 0.
            && self
                .hero
                .pending_primary
                .as_ref()
                .is_some_and(|(sp, r)| sp.cast_delta(*r) > 0. || sp.resource_delta > 0.)
        {
            rate *= 1. + self.hero.stats.passives.spirit_gen_speed;
        }
        if let Some((sp, _)) = self.hero.pending_primary.as_ref() {
            rate *= self.hero.targeted_attack_speed(sp.power_sno);
        }
        if self.hero.seize_as_timer > 0.0 {
            rate *= 1. + self.hero.seize_as_bonus;
        }
        self.hero.primary_rate = if rate.is_finite() && rate > 0. {
            rate
        } else {
            1.
        };
        self.sound_events.push(SoundEvent::Cleave);
        true
    }

    fn execute_primary_hit(&mut self) {
        if let Some((spec, rune)) = self.hero.pending_primary.take() {
            self.resolve_cast(&spec, rune, true);
        }
    }

    fn resolve_cast(&mut self, spec: &SkillSpec, rune: u8, primary: bool) {
        let generator = self.hero.primary_gain(spec, rune);
        // Recheck the pool at release as well as during wind-up. An ineligible
        // typed gain must never fall through to the legacy positive delta.
        if generator.is_none() && spec.primary_gain(rune).is_some() {
            return;
        }
        let prodigy = (self.hero.class == HeroClass::Wizard
            && spec.category == 3
            && self.hero.stats.passives.signature_arcane > 0.)
            .then_some(self.hero.stats.passives.signature_arcane);
        let first_hit = generator.filter(|g| g.on_hit).map(|g| g.amount).or(prodigy);
        let hit = self.fire_skill_effect(spec, rune, first_hit);
        self.hero.dynamo_armed = 0.0;
        if let Some(gain) = prodigy {
            if hit && !matches!(spec.effect, SkillEffect::Projectile { .. }) {
                self.hero.fury = (self.hero.fury + gain).min(self.hero.max_fury);
            }
        }
        if let Some(gain) = generator {
            // Launching an arrow does not establish contact. Melee reports
            // a live direct hit synchronously, even against a group.
            if !gain.on_hit || (hit && matches!(spec.effect, SkillEffect::MeleeCone { .. })) {
                self.hero.fury = (self.hero.fury + gain.amount).min(self.hero.max_fury);
            }
            return;
        }
        let gain = spec.cast_delta(rune);
        if gain <= 0. || self.hero.uses_discipline(spec) {
            return;
        }
        // Melee and crowd control resolve at once. A dash reports launch here
        // and credits its first actual contact during movement.
        if spec.cast(rune).first_hit.is_some() {
            if matches!(spec.effect, SkillEffect::Dash { .. }) {
                self.hero.dash_first_hit = Some(gain);
                return;
            }
            if !hit {
                return;
            }
        }
        let scale = if primary && !hit { 0.45 } else { 1. };
        let gen_mult = if self.hero.class == HeroClass::Barbarian {
            1. + self.hero.stats.passives.fury_gen_bonus
        } else {
            1.
        };
        self.hero.fury = (self.hero.fury + gain * scale * gen_mult).min(self.hero.max_fury);
    }

    fn try_cast_instant_skill(&mut self, slot: usize, has_move: bool, mx: f32, my: f32) -> bool {
        if slot >= ACTIVE_SKILL_SLOTS {
            return false;
        }
        let Some((spec, rune)) = self.begin_cast(slot) else {
            let msg = if self.hero.skill_cds[slot] > 0.05 {
                "该技能尚未就绪。".to_string()
            } else {
                format!("{}不足。", self.hero.class.resource_name_zh())
            };
            self.not_ready_msg = Some((msg, 1.5));
            return false;
        };
        self.hero.pending_primary = None;
        self.hero.primary_rate = 1.;
        let aim_r = match spec.effect {
            SkillEffect::Projectile { range, .. } => range,
            SkillEffect::GroundDot { cast_range, .. } => cast_range + 8.0,
            SkillEffect::Dash { .. } => 0.0,
            _ => 24.0,
        };
        if aim_r > 0.0 {
            self.aim_toward_nearest(aim_r, has_move, mx, my);
        } else if has_move {
            self.hero.yaw = my.atan2(mx);
        }
        if !matches!(spec.effect, SkillEffect::Dash { .. }) {
            self.hero.state = spec.anim;
            self.hero.state_time = 0.0;
            self.hero.attack_hit_done = true;
        }
        self.resolve_cast(&spec, rune, false);
        true
    }

    fn fire_skill_effect(&mut self, spec: &SkillSpec, rune: u8, first_hit: Option<f32>) -> bool {
        let bonuses = self.hero.bonuses(spec);
        let crit_bonus = bonuses.crit_pct * 0.01;
        let meta = cast_meta(&self.hero, spec, rune, crit_bonus);
        let hpos = self.hero.pos;
        let fx = self.hero.yaw.cos();
        let fy = self.hero.yaw.sin();
        let (c, _, _, r_rad, _) = spec.rune_style(rune);
        match spec.effect {
            SkillEffect::MeleeCone {
                range,
                half_cos,
                dmg_mult,
                knockback,
            } => {
                let eff_range = range * r_rad;
                let ring_pos = [hpos[0] + fx * 6.0, hpos[1] + fy * 6.0, hpos[2]];
                self.spawn_ring(
                    ring_pos,
                    2.0,
                    eff_range * 0.62,
                    [c[0], c[1], c[2], 0.80],
                    0.20,
                );
                let mut targets = Vec::new();
                for (i, m) in self.monsters.iter().enumerate() {
                    if !m.is_alive() {
                        continue;
                    }
                    let vx = m.pos[0] - hpos[0];
                    let vy = m.pos[1] - hpos[1];
                    let d = (vx * vx + vy * vy).sqrt();
                    if d <= eff_range + m.radius {
                        let dot = if d < 0.01 {
                            1.0
                        } else {
                            (vx * fx + vy * fy) / d
                        };
                        if dot >= half_cos || d <= m.radius + 3.5 {
                            targets.push(i);
                        }
                    }
                }
                let mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                let dmg = self.hero_effective_damage() * mult;
                let mut hit_any = false;
                for i in targets {
                    let target = &self.monsters[i];
                    let mp = target.pos;
                    hit_any |= first_hit.is_none()
                        || (target.is_alive() && target.behavior != MonsterBehavior::Destructible);
                    let (dx, dy) = norm_xy(mp[0] - hpos[0], mp[1] - hpos[1]);
                    self.damage_with_meta(i, dmg, [dx, dy], knockback, true, meta);
                }
                self.damage_props_in_radius(ring_pos, eff_range * 0.72);
                hit_any
            }
            SkillEffect::Projectile {
                count,
                spread_rad,
                speed,
                range,
                dmg_mult,
                radius,
                pierce,
                homing,
            } => {
                let n = count.max(1) as usize;
                let passive = if self.hero.class == HeroClass::DemonHunter {
                    1.12
                } else {
                    1.0
                };
                let mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                let dmg = self.hero_effective_damage() * mult * passive;
                let volley = first_hit.map(|amount| {
                    Arc::new(VolleyGain {
                        class: self.hero.class,
                        amount,
                        spent: AtomicBool::new(false),
                    })
                });
                let volley_id = if n > 1 { self.alloc_id() } else { 0 };
                for i in 0..n {
                    let frac = if n == 1 {
                        0.0
                    } else {
                        (i as f32) / ((n - 1) as f32) - 0.5
                    };
                    let ang = self.hero.yaw + frac * spread_rad;
                    let dx = ang.cos();
                    let dy = ang.sin();
                    let id = self.alloc_id();
                    self.projectiles.push(ProjectileSim {
                        first_hit: volley.clone(),
                        volley_id,
                        crit_bonus,
                        element: meta.element,
                        hatred_spender: meta.hatred_spender,
                        power_sno: meta.power_sno,
                        source: None,
                        id,
                        pos: [hpos[0] + dx * 2.4, hpos[1] + dy * 2.4, hpos[2] + 3.8],
                        dir: [dx, dy],
                        speed,
                        remaining_dist: range,
                        radius,
                        damage: dmg,
                        pierce,
                        homing,
                        color: c,
                        hit_ids: Vec::new(),
                    });
                }
                self.spawn_ring(
                    [hpos[0] + fx * 2.8, hpos[1] + fy * 2.8, hpos[2]],
                    1.0,
                    4.2,
                    [c[0], c[1], c[2], 0.70],
                    0.16,
                );
                self.sound_events.push(SoundEvent::SkillCast);
                true
            }
            SkillEffect::GroundDot {
                cast_range,
                radius,
                dmg_mult,
                tick,
                duration,
                delay,
                slow_frac,
            } => {
                let target_pos =
                    if let Some(ti) = self.nearest_alive_monster(hpos, cast_range + 10.0) {
                        let mp = self.monsters[ti].pos;
                        let vx = mp[0] - hpos[0];
                        let vy = mp[1] - hpos[1];
                        let d = (vx * vx + vy * vy).sqrt();
                        if d <= cast_range {
                            mp
                        } else {
                            let (nx, ny) = norm_xy(vx, vy);
                            let tx = hpos[0] + nx * cast_range;
                            let ty = hpos[1] + ny * cast_range;
                            let tz = self.nav.sample(tx, ty).map_or(hpos[2], |s| s.height);
                            [tx, ty, tz]
                        }
                    } else if let Some(pos) = self.nearby_quest_prop(cast_range) {
                        pos
                    } else {
                        let tx = hpos[0] + fx * (cast_range * 0.65);
                        let ty = hpos[1] + fy * (cast_range * 0.65);
                        let tz = self.nav.sample(tx, ty).map_or(hpos[2], |s| s.height);
                        [tx, ty, tz]
                    };
                let mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                let eff_radius = radius * r_rad;
                self.hazards.push(HazardZoneSim {
                    crit_bonus,
                    element: meta.element,
                    hatred_spender: meta.hatred_spender,
                    power_sno: meta.power_sno,
                    pos: target_pos,
                    radius: eff_radius,
                    damage: self.hero_effective_damage() * mult,
                    tick: tick.max(0.12),
                    tick_timer: 0.0,
                    age: 0.0,
                    delay,
                    duration: (duration + bonuses.duration).max(0.),
                    slow_frac,
                    from_enemy: false,
                    source: None,
                    affix: None,
                    color: c,
                });
                self.spawn_ring(target_pos, 1.5, radius, [c[0], c[1], c[2], 0.85], 0.35);
                self.sound_events.push(SoundEvent::SkillCast);
                true
            }
            SkillEffect::Dash {
                speed,
                duration,
                dmg_mult,
                invuln,
                knockback,
            } => {
                self.hero.dash_dir = [fx, fy];
                self.hero.dash_speed = speed;
                self.hero.dash_timer = duration;
                self.hero.dash_dmg_mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                self.hero.dash_crit_bonus = crit_bonus;
                self.hero.dash_element = meta.element;
                self.hero.dash_hatred_spender = meta.hatred_spender;
                self.hero.dash_power_sno = meta.power_sno;
                self.hero.dash_knockback = knockback;
                if invuln {
                    self.hero.invuln_timer = self.hero.invuln_timer.max(duration + 0.12);
                }
                self.hero.dash_hit_ids.clear();
                self.hero.dash_first_hit = None;
                self.hero.state = AnimState::Dash;
                self.hero.state_time = 0.0;
                self.spawn_ring(hpos, 1.5, 11.0, [c[0], c[1], c[2], 0.90], 0.28);
                self.sound_events.push(SoundEvent::Charge);
                true
            }
            SkillEffect::Buff {
                duration,
                dmg_bonus,
                armor_bonus,
                speed_bonus,
                shield_frac,
            } => {
                self.hero.buff_timer = (duration + bonuses.duration).max(0.);
                self.hero.buff_dmg_bonus = dmg_bonus;
                self.hero.buff_armor_bonus = armor_bonus;
                self.hero.buff_speed_bonus = speed_bonus;
                self.hero.shield_hp = (self.hero.max_hp * shield_frac).round();
                self.hero.invuln_timer = self.hero.invuln_timer.max(0.45);
                self.spawn_ring(hpos, 1.5, 12.5, [c[0], c[1], c[2], 0.92], 0.42);
                self.sound_events.push(SoundEvent::SkillCast);
                true
            }
            SkillEffect::CrowdControl {
                range,
                dmg_mult,
                freeze_secs,
                stun_secs,
                slow_secs,
                pull,
            } => {
                let eff_range = range * r_rad;
                self.spawn_ring(hpos, 2.0, eff_range, [c[0], c[1], c[2], 0.92], 0.36);
                let targets = self.monsters_in_radius(hpos, eff_range);
                let mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                let dmg = self.hero_effective_damage() * mult;
                let hit_any = !targets.is_empty();
                for idx in targets {
                    {
                        let m = &mut self.monsters[idx];
                        let resist = if m.is_elite { 0.65 } else { 1.0 };
                        if freeze_secs > 0.0 {
                            m.freeze_timer = m.freeze_timer.max(freeze_secs * resist);
                        }
                        if stun_secs > 0.0 {
                            m.stun_timer = m.stun_timer.max(stun_secs * resist);
                        }
                        if slow_secs > 0.0 {
                            m.slow_timer = m.slow_timer.max(slow_secs * resist);
                            m.slow_frac = m.slow_frac.max(0.40);
                        }
                        if pull && !m.behavior.is_fixed() {
                            let (px, py) = norm_xy(hpos[0] - m.pos[0], hpos[1] - m.pos[1]);
                            let mut p = m.pos;
                            slide_move(&self.nav, &mut p, px, py, 6.5 * resist, 1.0);
                            m.pos = p;
                        }
                    }
                    let mp = self.monsters[idx].pos;
                    let (dx, dy) = norm_xy(mp[0] - hpos[0], mp[1] - hpos[1]);
                    self.damage_with_meta(
                        idx,
                        dmg,
                        [dx, dy],
                        if pull { 0.0 } else { 2.5 },
                        true,
                        meta,
                    );
                }
                self.damage_props_in_radius(hpos, eff_range);
                self.sound_events.push(SoundEvent::SkillCast);
                hit_any
            }
            SkillEffect::Summon {
                count,
                max_active,
                duration,
                hp_frac,
                dmg_mult,
                speed,
            } => {
                let (pet_hp_mult, pet_dmg_mult, extra_cap) =
                    self.hero.targeted_pet_mods(spec.power_sno);
                let cap = max_active.max(1) as usize + extra_cap;
                let passive_dmg = if self.hero.class == HeroClass::WitchDoctor {
                    1.20
                } else {
                    1.0
                } * pet_dmg_mult;
                let passive_hp = if self.hero.class == HeroClass::Necromancer {
                    1.25
                } else {
                    1.0
                } * pet_hp_mult;
                let hp = (self.hero.max_hp * hp_frac * passive_hp).round().max(60.0);
                let mult = self.hero.skill_damage_mult(spec, rune, dmg_mult);
                let dmg = self.hero_effective_damage() * mult * passive_dmg;
                for i in 0..count.max(1) {
                    if self.summons.len() >= cap {
                        self.summons.remove(0);
                    }
                    let ang = self.hero.yaw + (i as f32 - 0.5) * 1.1;
                    let sp = self.scatter_drop_pos(
                        [
                            hpos[0] + ang.cos() * 4.5,
                            hpos[1] + ang.sin() * 4.5,
                            hpos[2],
                        ],
                        0.5,
                        2.5,
                    );
                    let id = self.alloc_id();
                    self.summons.push(SummonSim {
                        crit_bonus,
                        element: meta.element,
                        hatred_spender: meta.hatred_spender,
                        power_sno: meta.power_sno,
                        id,
                        owner_class: self.hero.class,
                        pos: sp,
                        yaw: self.hero.yaw,
                        hp,
                        max_hp: hp,
                        damage: dmg,
                        speed,
                        ttl: (duration + bonuses.duration).max(0.),
                        attack_cd: 0.2,
                        state: AnimState::Idle,
                        state_time: 0.0,
                    });
                    self.spawn_ring(sp, 0.8, 5.5, [c[0], c[1], c[2], 0.88], 0.34);
                }
                self.sound_events.push(SoundEvent::Summon);
                true
            }
            SkillEffect::ChannelAoe { .. } => false,
        }
    }

    fn step_projectiles(&mut self, dt: f32) {
        let mut hits = Vec::new();
        let mut alive = Vec::with_capacity(self.projectiles.len());
        let mut projs = std::mem::take(&mut self.projectiles);
        for mut p in projs.drain(..) {
            if p.homing {
                if let Some(ti) = self.nearest_alive_monster(p.pos, 26.0) {
                    let mp = self.monsters[ti].pos;
                    let (tx, ty) = norm_xy(mp[0] - p.pos[0], mp[1] - p.pos[1]);
                    let blend = (6.5 * dt).clamp(0.0, 0.65);
                    let (nx, ny) = norm_xy(
                        p.dir[0] + (tx - p.dir[0]) * blend,
                        p.dir[1] + (ty - p.dir[1]) * blend,
                    );
                    p.dir = [nx, ny];
                }
            }
            let step = p.speed * dt;
            p.pos[0] += p.dir[0] * step;
            p.pos[1] += p.dir[1] * step;
            if let Some(sq) = self.nav.sample(p.pos[0], p.pos[1]) {
                p.pos[2] = sq.height + 3.6;
            }
            p.remaining_dist -= step;
            let mut keep = p.remaining_dist > 0.0;
            for (i, m) in self.monsters.iter().enumerate() {
                let volley_hit = p.volley_id != 0
                    && self
                        .volley_hits
                        .get(&p.volley_id)
                        .is_some_and(|ids| ids.contains(&m.id));
                if !m.is_alive() || p.hit_ids.contains(&m.id) || volley_hit {
                    continue;
                }
                let r = p.radius + m.radius + 0.8;
                if dist2_xy([p.pos[0], p.pos[1]], [m.pos[0], m.pos[1]]) <= r * r {
                    p.hit_ids.push(m.id);
                    if p.volley_id != 0 {
                        self.volley_hits.entry(p.volley_id).or_default().push(m.id);
                    }
                    hits.push((
                        i,
                        p.damage,
                        p.dir,
                        p.color,
                        m.pos,
                        HitMeta {
                            crit_bonus: p.crit_bonus,
                            element: p.element,
                            hatred_spender: p.hatred_spender,
                            from_summon: false,
                            power_sno: p.power_sno,
                        },
                        p.first_hit.clone(),
                    ));
                    if !p.pierce {
                        keep = false;
                        break;
                    }
                }
            }
            if keep {
                alive.push(p);
            }
        }
        let prop_hits: Vec<([f32; 3], f32)> = alive.iter().map(|p| (p.pos, p.radius)).collect();
        self.projectiles = alive;
        if !self.volley_hits.is_empty() {
            let live = &self.projectiles;
            self.volley_hits
                .retain(|&vid, _| live.iter().any(|p| p.volley_id == vid));
        }
        for (pos, rad) in prop_hits {
            self.damage_props_in_radius(pos, rad + 1.0);
        }
        for (idx, dmg, dir, col, pos, meta, first_hit) in hits {
            // A prior impact in this very batch (or its splash) can kill the
            // same target. Claim the credit only for a live monster at impact.
            let target = &self.monsters[idx];
            if let Some(gain) = first_hit {
                if target.is_alive()
                    && target.behavior != MonsterBehavior::Destructible
                    && !gain.spent.swap(true, Ordering::Relaxed)
                    && self.hero.is_alive()
                    && gain.class == self.hero.class
                {
                    self.hero.fury = (self.hero.fury + gain.amount).min(self.hero.max_fury);
                }
            }
            self.damage_with_meta(idx, dmg, dir, 1.8, false, meta);
            self.spawn_ring(pos, 0.8, 3.8, [col[0], col[1], col[2], 0.72], 0.16);
        }
    }

    fn step_enemy_projectiles(&mut self, dt: f32) {
        if self.enemy_projectiles.is_empty() {
            return;
        }
        let hpos = self.hero.pos;
        let hero_alive = self.hero.is_alive();
        let mut dmg_total = 0.0f32;
        let retaliation = self.hero.stats.retaliation_damage();
        let mut attackers = Vec::new();
        let mut alive = Vec::with_capacity(self.enemy_projectiles.len());
        let mut projs = std::mem::take(&mut self.enemy_projectiles);
        for mut p in projs.drain(..) {
            let step = p.speed * dt;
            p.pos[0] += p.dir[0] * step;
            p.pos[1] += p.dir[1] * step;
            if let Some(sq) = self.nav.sample(p.pos[0], p.pos[1]) {
                p.pos[2] = sq.height + 3.4;
                if !sq.is_walkable() {
                    continue;
                }
            } else {
                continue;
            }
            p.remaining_dist -= step;
            if hero_alive {
                let r = p.radius + HERO_RADIUS;
                if dist2_xy([p.pos[0], p.pos[1]], [hpos[0], hpos[1]]) <= r * r {
                    // Apply source-specific mitigation before combining simultaneous hits.
                    let contribution = p.damage
                        * p.source.map_or(1.0, |s| s.multiplier(&self.hero.stats))
                        * self
                            .hero
                            .stats
                            .resistance_multiplier(p.source.and_then(|s| s.element));
                    dmg_total += contribution;
                    if retaliation > 0. && contribution > 0. {
                        if let Some(source) = p.source {
                            attackers.push(source.id);
                        }
                    }
                    continue;
                }
            }
            if p.remaining_dist > 0.0 {
                alive.push(p);
            }
        }
        self.enemy_projectiles = alive;
        if dmg_total > 0.0 {
            let old_hp = self.hero.hp;
            self.apply_resisted_damage_to_hero(
                dmg_total * (1. - self.hero.stats.missile_reduction * 0.01).max(0.),
            );
            if self.hero.hp < old_hp {
                // Simultaneous missiles are a single combined hit per tick.
                // Retaliate once per distinct attacker that contributed damage.
                attackers.sort_unstable();
                attackers.dedup();
                for id in attackers {
                    self.retaliate(id, retaliation);
                }
            }
        }
    }

    fn retaliate(&mut self, source_id: u32, damage: f32) {
        if damage <= 0. || !damage.is_finite() || self.in_proc {
            return;
        }
        if let Some(i) = self
            .monsters
            .iter()
            .position(|m| m.id == source_id && m.is_alive())
        {
            self.in_proc = true;
            self.damage_monster(i, damage, [0.; 2], 0., false);
            self.in_proc = false;
        }
    }

    fn step_hazards(&mut self, dt: f32) {
        let mut monster_hits: Vec<(usize, f32, f32, HitMeta)> = Vec::new();
        let mut hero_dmg = 0.0f32;
        let mut rings = Vec::new();
        let hpos = self.hero.pos;
        let mut keep = Vec::with_capacity(self.hazards.len());
        let mut hazards = std::mem::take(&mut self.hazards);
        for mut hz in hazards.drain(..) {
            hz.age += dt;
            if hz.age < hz.delay {
                keep.push(hz);
                continue;
            }
            hz.tick_timer -= dt;
            if hz.tick_timer <= 0.0 {
                let first = hz.age - hz.delay < dt * 1.5;
                hz.tick_timer = hz.tick;
                rings.push((
                    hz.pos,
                    if first { 2.0 } else { hz.radius * 0.55 },
                    hz.radius,
                    [
                        hz.color[0],
                        hz.color[1],
                        hz.color[2],
                        if first { 0.90 } else { 0.52 },
                    ],
                    0.28,
                ));
                let dmg = if first && hz.delay >= 0.3 {
                    hz.damage * 1.35
                } else {
                    hz.damage
                };
                if hz.from_enemy {
                    if self.hero.is_alive()
                        && dist2_xy([hpos[0], hpos[1]], [hz.pos[0], hz.pos[1]])
                            <= (hz.radius + HERO_RADIUS).powi(2)
                    {
                        let element = match hz.affix {
                            Some(EliteAffix::Frozen) => Some(COLD),
                            Some(EliteAffix::Arcane) => Some(ARCANE),
                            Some(EliteAffix::Molten) => Some(FIRE),
                            _ => hz.source.and_then(|s| s.element),
                        };
                        // The two opening pulses share a movement lock, but roll
                        // resistance by source before applying duration reduction.
                        let resist = match hz.affix {
                            Some(EliteAffix::Frozen) => Some(self.hero.stats.freeze_resist),
                            Some(EliteAffix::Jailer) => Some(self.hero.stats.root_resist),
                            _ => None,
                        };
                        if let Some(chance) = resist {
                            if first
                                && self.hero.invuln_timer <= 0.
                                && (chance <= 0. || self.next_f32() >= chance.min(100.) * 0.01)
                            {
                                let reduction = self.hero.stats.cc_reduction.clamp(0., 100.);
                                let duration = hz.tick * (1. - reduction * 0.01);
                                self.hero.root_timer = self.hero.root_timer.max(duration);
                            }
                        }
                        let stats = &self.hero.stats;
                        hero_dmg += dmg
                            * hz.source.map_or(1.0, |s| s.multiplier(stats))
                            * stats.resistance_multiplier(element);
                    }
                } else {
                    if dmg > 0. {
                        self.damage_props(hz.pos, hz.radius, true);
                    }
                    for (i, m) in self.monsters.iter().enumerate() {
                        if m.is_alive()
                            && dist2_xy([m.pos[0], m.pos[1]], [hz.pos[0], hz.pos[1]])
                                <= (hz.radius + m.radius).powi(2)
                        {
                            monster_hits.push((
                                i,
                                dmg,
                                hz.slow_frac,
                                HitMeta {
                                    crit_bonus: hz.crit_bonus,
                                    element: hz.element,
                                    hatred_spender: hz.hatred_spender,
                                    from_summon: false,
                                    power_sno: hz.power_sno,
                                },
                            ));
                        }
                    }
                }
            }
            if hz.age < hz.delay + hz.duration {
                keep.push(hz);
            }
        }
        self.hazards = keep;
        for (pos, r0, r1, col, dur) in rings {
            self.spawn_ring(pos, r0, r1, col, dur);
        }
        for (idx, dmg, slow, meta) in monster_hits {
            if slow > 0.0 {
                if let Some(m) = self.monsters.get_mut(idx) {
                    m.slow_timer = m.slow_timer.max(0.6);
                    m.slow_frac = m.slow_frac.max(slow);
                }
            }
            self.damage_with_meta(idx, dmg, [0.0, 0.0], 0.0, false, meta);
        }
        if hero_dmg > 0.0 {
            self.apply_resisted_damage_to_hero(hero_dmg);
        }
    }

    fn step_summons(&mut self, dt: f32) {
        let mut hits: Vec<(usize, f32, [f32; 2], HitMeta)> = Vec::new();
        let hpos = self.hero.pos;
        let mut summons = std::mem::take(&mut self.summons);
        for s in &mut summons {
            s.ttl -= dt;
            s.state_time += dt;
            s.attack_cd = (s.attack_cd - dt).max(0.0);
            if s.ttl <= 0.0 || s.hp <= 0.0 {
                continue;
            }
            if let Some(ti) = self.nearest_alive_monster(s.pos, 48.0) {
                let mp = self.monsters[ti].pos;
                let dx = mp[0] - s.pos[0];
                let dy = mp[1] - s.pos[1];
                let d = (dx * dx + dy * dy).sqrt();
                s.yaw = dy.atan2(dx);
                if d <= 7.2 {
                    if s.attack_cd <= 0.0 {
                        s.attack_cd = 0.85;
                        s.state = AnimState::Attack1;
                        s.state_time = 0.0;
                        let (nx, ny) = norm_xy(dx, dy);
                        hits.push((
                            ti,
                            s.damage,
                            [nx, ny],
                            HitMeta {
                                crit_bonus: s.crit_bonus,
                                element: s.element,
                                hatred_spender: s.hatred_spender,
                                from_summon: true,
                                power_sno: s.power_sno,
                            },
                        ));
                    } else if s.state_time > 0.45 {
                        s.state = AnimState::Idle;
                    }
                } else {
                    let (nx, ny) = norm_xy(dx, dy);
                    slide_move(&self.nav, &mut s.pos, nx, ny, s.speed, dt);
                    s.state = AnimState::Run;
                }
            } else {
                // Follow hero loosely
                let dx = hpos[0] - s.pos[0];
                let dy = hpos[1] - s.pos[1];
                let d = (dx * dx + dy * dy).sqrt();
                if d > 10.5 {
                    let (nx, ny) = norm_xy(dx, dy);
                    slide_move(&self.nav, &mut s.pos, nx, ny, s.speed, dt);
                    s.yaw = ny.atan2(nx);
                    s.state = AnimState::Run;
                } else {
                    s.state = AnimState::Idle;
                }
            }
        }
        summons.retain(|s| s.ttl > 0.0 && s.hp > 0.0);
        self.summons = summons;
        for (idx, dmg, dir, meta) in hits {
            self.damage_with_meta(idx, dmg, dir, 1.0, false, meta);
        }
    }

    /// Apply the proximity rule only to regeneration, never to a globe,
    /// potion, hit, kill or the separate town recovery rate.
    fn life_per_second(&self) -> f32 {
        let brooding = self
            .hero
            .stats
            .passives
            .still_regen_stacks
            .map_or(0., |(per, _, _)| per * f32::from(self.hero.brooding_stacks));
        let pound = self
            .hero
            .stats
            .passives
            .globe_regen_speed
            .map_or(0., |(per, _, _, _)| per * f32::from(self.hero.pound_stacks));
        let pct_regen =
            self.hero.max_hp * (self.hero.stats.passives.max_hp_regen_pct + brooding + pound);
        let base = self.hero.stats.life_regen.max(0.);
        let Some((radius2, bonus)) = self.hero.stats.passives.nearby_regen.filter(|_| base > 0.)
        else {
            return base + pct_regen;
        };
        let pos = [self.hero.pos[0], self.hero.pos[1]];
        let enemies = self
            .monsters
            .iter()
            .filter(|m| {
                m.is_alive()
                    && m.behavior != MonsterBehavior::Destructible
                    && dist2_xy(pos, [m.pos[0], m.pos[1]]) <= radius2
            })
            .count();
        base * (1. + enemies as f32 * bonus) + pct_regen
    }

    fn control_multiplier(&self, idx: usize) -> f32 {
        let m = &self.monsters[idx];
        if m.behavior == MonsterBehavior::Destructible {
            return 1.;
        }
        self.hero.stats.passives.control(
            m.slow_timer > 0.,
            m.chill_timer > 0.,
            m.freeze_timer > 0.,
            m.blind_timer > 0.,
            m.stun_timer > 0.,
        )
    }

    fn damage_monster(
        &mut self,
        idx: usize,
        raw_dmg: f32,
        kb_dir: [f32; 2],
        kb_dist: f32,
        allow_stagger: bool,
    ) {
        self.damage_with_skill_crit(idx, raw_dmg, kb_dir, kb_dist, allow_stagger, 0.);
    }

    fn damage_with_skill_crit(
        &mut self,
        idx: usize,
        raw_dmg: f32,
        kb_dir: [f32; 2],
        kb_dist: f32,
        allow_stagger: bool,
        crit_bonus: f32,
    ) {
        self.damage_with_meta(
            idx,
            raw_dmg,
            kb_dir,
            kb_dist,
            allow_stagger,
            HitMeta {
                crit_bonus,
                ..HitMeta::default()
            },
        );
    }

    fn damage_with_meta(
        &mut self,
        idx: usize,
        raw_dmg: f32,
        kb_dir: [f32; 2],
        kb_dist: f32,
        allow_stagger: bool,
        meta: HitMeta,
    ) {
        let crit_bonus = meta.crit_bonus;
        let Some(target) = self.monsters.get(idx).filter(|m| m.is_alive()) else {
            return;
        };
        // Splash starts from raw_dmg so each target gets its own elite modifier once.
        let versus = target
            .monster_type
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| self.hero.stats.damage_vs_type.get(i))
            .copied()
            .unwrap_or_default();
        let type_multiplier = (1.0 + versus * 0.01).max(0.);
        let distance = dist2_xy(
            [self.hero.pos[0], self.hero.pos[1]],
            [target.pos[0], target.pos[1]],
        );
        let berserker = self
            .hero
            .stats
            .passives
            .high_resource_dmg
            .filter(|&(thresh, _)| {
                self.hero.class == HeroClass::Barbarian
                    && self.hero.max_fury > 0.
                    && self.hero.fury >= self.hero.max_fury * thresh
            })
            .map_or(1., |(_, bonus)| 1. + bonus);
        let exposure_stacks = target.exposure_timers.iter().filter(|&&t| t > 0.).count();
        let exposure = 1. + (exposure_stacks as f32) * target.exposure_bonus;
        let cheat_dmg = if self.hero.cheat_death_buff_timer > 0. {
            1. + self.hero.cheat_death_dmg_bonus
        } else {
            1.
        };
        let momentum = if self.hero.momentum_timer > 0. {
            1. + self.hero.momentum_bonus
        } else {
            1.
        };
        let unwav_dmg = self
            .hero
            .stats
            .passives
            .still_ward
            .filter(|&(delay, _, _)| self.hero.still_time >= delay)
            .map_or(1., |(_, _, d)| 1. + d);
        let rampage = self
            .hero
            .stats
            .passives
            .kill_primary_stack
            .map_or(1., |(per, _, _)| {
                1. + per * f32::from(self.hero.rampage_stacks)
            });
        let feast = self
            .hero
            .stats
            .passives
            .globe_mana_int
            .map_or(1., |(_, intel, _, _)| {
                1. + intel * f32::from(self.hero.feast_stacks)
            });
        let provocation =
            self.hero
                .stats
                .passives
                .nearby_enemy_dmg_cap
                .map_or(1., |(per, radius2, cap)| {
                    let hpos = [self.hero.pos[0], self.hero.pos[1]];
                    let cnt = self
                        .monsters
                        .iter()
                        .filter(|m| {
                            m.is_alive()
                                && m.behavior != MonsterBehavior::Destructible
                                && dist2_xy(hpos, [m.pos[0], m.pos[1]]) <= radius2
                        })
                        .count();
                    1. + (cnt as f32 * per).min(cap)
                });
        let passive = self
            .hero
            .stats
            .passives
            .damage(distance, target.hp, target.max_hp)
            * (1. + self.hero.stats.passives.all_damage)
            * berserker
            * exposure
            * cheat_dmg
            * momentum
            * unwav_dmg
            * rampage
            * feast
            * provocation
            * self.hero.targeted_distant_damage(meta.power_sno, distance);
        let steady_aim = self
            .hero
            .stats
            .passives
            .steady_aim
            .map_or(1., |(radius2, bonus)| {
                let hpos = [self.hero.pos[0], self.hero.pos[1]];
                if self.monsters.iter().any(|m| {
                    m.is_alive()
                        && m.behavior != MonsterBehavior::Destructible
                        && dist2_xy(hpos, [m.pos[0], m.pos[1]]) <= radius2
                }) {
                    1.
                } else {
                    1. + bonus
                }
            });
        let conflag = if target.conflag_timer > 0. {
            target.conflag_crit
        } else {
            0.
        };
        let elite_multiplier = self
            .hero
            .stats
            .damage_multiplier(target.is_elite || target.is_boss, None);
        // Only scan for neighbours when this specific rule is equipped.
        let isolated = self
            .hero
            .stats
            .passives
            .isolated_crit
            .map_or(0., |(radius2, bonus)| {
                let pos = [target.pos[0], target.pos[1]];
                if self.monsters.iter().enumerate().any(|(i, m)| {
                    i != idx && m.is_alive() && dist2_xy(pos, [m.pos[0], m.pos[1]]) <= radius2
                }) {
                    0.
                } else {
                    bonus
                }
            });
        let is_crit = self.next_f32()
            < (self.hero.crit_chance.clamp(0.05, 0.75) + crit_bonus + isolated + conflag)
                .clamp(0., 1.);
        let jitter = 0.90 + self.next_f32() * 0.20;
        let dmg = (raw_dmg
            * passive
            * steady_aim
            * self.control_multiplier(idx)
            * type_multiplier
            * elite_multiplier
            * jitter
            * if is_crit {
                1.0 + self.hero.crit_damage
            } else {
                1.0
            })
        .round()
        .max(1.0);
        if self.hero.is_alive() && !self.in_proc {
            let not_destructible = self.monsters[idx].behavior != MonsterBehavior::Destructible;
            if meta.from_summon {
                let minion_loh = self.hero.life_on_hit * self.hero.stats.passives.minion_loh_pct;
                if minion_loh > 0. && not_destructible {
                    self.hero.hp = (self.hero.hp + minion_loh).min(self.hero.max_hp);
                }
            } else {
                let resource = self.hero.stats.resource_for(self.hero.class);
                self.hero.fury = (self.hero.fury
                    + resource.on_hit
                    + if is_crit { resource.on_crit } else { 0. })
                .min(self.hero.max_fury);
                let steal = self.hero.stats.life_steal.clamp(0.0, 100.0) * 0.01 * dmg;
                let holy_heal = if meta.element == Some(6) && not_destructible {
                    self.hero.max_hp * self.hero.stats.passives.holy_heal_pct
                } else {
                    0.
                };
                self.hero.hp = (self.hero.hp + self.hero.life_on_hit + steal + holy_heal)
                    .min(self.hero.max_hp);
            }
        }
        let stats = self.hero.stats;
        let (kb_dir, kb_dist) = if self.in_proc {
            (kb_dir, kb_dist)
        } else {
            self.apply_passive_on_hit(idx, &stats, meta);
            self.apply_on_hit_control(idx, &stats, kb_dir, kb_dist)
        };
        // Splash is a separate stat. A Power SNO is never a generic damage proc.
        if stats.area_damage > 0. && !self.in_proc && self.next_f32() < 0.2 {
            self.in_proc = true;
            let center = self.monsters[idx].pos;
            for other in self.monsters_in_radius(center, 10.) {
                if other != idx {
                    self.damage_monster(
                        other,
                        raw_dmg * stats.area_damage * 0.01,
                        kb_dir,
                        0.,
                        false,
                    );
                }
            }
            self.procs_fired += 1;
            self.in_proc = false;
        }

        let hit = MonsterHit {
            kb_dir,
            kb_dist,
            allow_stagger,
            is_crit,
        };
        self.resolve_monster_damage(idx, dmg, Some(hit));
        if !self.in_proc && self.hero.is_alive() && self.monsters[idx].is_alive() && raw_dmg > 0. {
            self.roll_bleeds(
                self.monsters[idx].id,
                type_multiplier * elite_multiplier * passive,
            );
        }
    }

    fn roll_bleeds(&mut self, target_id: u32, target_multiplier: f32) {
        // AttributeDescriptions gives total damage over time. Weapon bleed
        // snapshots the weapon before the triggering skill's coefficient or crit.
        let sources = self
            .hero
            .inventory
            .bleed_sources(self.hero.level, self.hero_effective_damage());
        for source in sources {
            if Self::draw_f32(&mut self.rng) >= source.chance_pct * 0.01 {
                continue;
            }
            let mut total = source.min;
            if source.delta > 0. {
                total += Self::draw_f32(&mut self.rng) * source.delta;
            }
            total *= target_multiplier;
            if total.is_finite() && total > 0. {
                self.bleeds.push(Bleed {
                    target_id,
                    total,
                    duration: source.seconds,
                    age: 0.,
                });
            }
        }
    }

    // Offline cadence: each successful roll pays its own total in one-second
    // ticks, including any final partial second. Monster indices can change.
    fn step_bleeds(&mut self, dt: f32) {
        let mut bleeds = std::mem::take(&mut self.bleeds);
        bleeds.retain_mut(|bleed| {
            // Accumulate frame deltas in double precision before comparing
            // against the source's f32 duration at a tick boundary.
            let previous = (bleed.age as f32).floor();
            bleed.age += f64::from(dt);
            let age = bleed.age as f32;
            let done = age >= bleed.duration;
            let through = if done { bleed.duration } else { age.floor() };
            if through <= previous {
                return true;
            }
            let Some(idx) = self
                .monsters
                .iter()
                .position(|m| m.id == bleed.target_id && m.is_alive())
            else {
                return false;
            };
            let damage = bleed.total * ((through - previous) / bleed.duration);
            // A periodic tick observes current control, independently of the
            // weapon snapshot taken on the original direct hit.
            self.resolve_monster_damage(idx, damage * self.control_multiplier(idx), None);
            !done && self.monsters[idx].is_alive()
        });
        self.bleeds = bleeds;
    }

    /// Share shields, death events and rewards. Periodic damage bypasses
    /// attack rolls, on-hit effects, splash and target selection entirely.
    fn resolve_monster_damage(&mut self, idx: usize, dmg: f32, hit: Option<MonsterHit>) {
        let direct = hit.is_some();
        let MonsterHit {
            kb_dir,
            kb_dist,
            allow_stagger,
            is_crit,
        } = hit.unwrap_or_default();
        let stats = self.hero.stats;
        let (
            mid,
            mpos,
            killed,
            xp,
            is_elite,
            is_boss,
            boss_id,
            is_skeleton,
            is_exploder,
            is_goblin,
            m_dmg,
        ) = {
            let m = &mut self.monsters[idx];
            if !m.is_alive() {
                return;
            }
            let eff_dmg = if m.shield_timer > 0.0 {
                (dmg * 0.25).max(if direct { 1. } else { 0. })
            } else {
                dmg
            };
            m.hp = (m.hp - eff_dmg).max(0.0);
            m.hit_flash = 0.12;
            let fixed = m.behavior.is_fixed();
            if !fixed && m.state == AnimState::Idle {
                m.state = AnimState::Run;
                m.state_time = 0.0;
            }
            let kb = if fixed || m.is_boss {
                0.0
            } else if m.is_elite {
                kb_dist * if is_crit { 0.65 } else { 0.45 }
            } else {
                kb_dist * if is_crit { 1.45 } else { 1.0 }
            };
            if kb > 0.05 {
                let mut p = m.pos;
                slide_move(&self.nav, &mut p, kb_dir[0], kb_dir[1], kb, 1.0);
                m.pos = p;
            }
            let skel = m.is_skeleton;
            let expl = m.behavior == MonsterBehavior::Exploder;
            let gob = m.behavior == MonsterBehavior::Goblin;
            if m.hp <= 0.0 {
                m.state = AnimState::Death;
                m.state_time = 0.0;
                m.death_timer = MONSTER_CORPSE_TTL;
                m.boss_telegraph = None;
                (
                    m.id,
                    m.pos,
                    true,
                    m.xp,
                    m.is_elite,
                    m.is_boss,
                    m.boss_id.clone(),
                    skel,
                    expl,
                    gob,
                    m.outgoing_damage(),
                )
            } else {
                if allow_stagger && !fixed && !m.is_elite && !gob && m.state != AnimState::Attack1 {
                    m.state = AnimState::Hit;
                    m.state_time = 0.0;
                }
                (
                    m.id,
                    m.pos,
                    false,
                    0,
                    m.is_elite,
                    m.is_boss,
                    None,
                    skel,
                    expl,
                    gob,
                    m.outgoing_damage(),
                )
            }
        };

        if direct {
            self.target_monster_id = Some(mid);
        }
        let jx = (self.next_f32() - 0.5) * 2.6;
        let jy = (self.next_f32() - 0.5) * 2.6;
        let vx = (self.next_f32() - 0.5) * 11.5;
        let vy = (self.next_f32() - 0.5) * 11.5;
        let vz = if is_crit { 15.5 } else { 11.5 };
        let ac = self.hero.class.accent_rgba();
        let elem_col = if is_crit {
            None
        } else {
            // Subtle elemental class tint blended toward bright ivory so normal hits stay legible.
            Some([
                ((0.62 + ac[0] * 0.38).clamp(0.0, 1.0) * 255.0) as u8,
                ((0.62 + ac[1] * 0.38).clamp(0.0, 1.0) * 255.0) as u8,
                ((0.62 + ac[2] * 0.38).clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ])
        };
        self.popups.push(DamagePopup {
            pos: [mpos[0] + jx, mpos[1] + jy, mpos[2] + 7.5],
            vel: [vx, vy, vz],
            value: dmg.round().max(1.) as i32,
            kind: if is_crit {
                PopupKind::Crit
            } else {
                PopupKind::Normal
            },
            color: elem_col,
            age: 0.0,
            max_age: if is_crit { 0.88 } else { 0.72 },
        });
        self.hit_bursts.push(HitBurst {
            pos: mpos,
            color: ac,
            is_crit,
        });
        if is_crit {
            self.hitstop_timer = self.hitstop_timer.max(0.036);
            self.trigger_shake(1.15, 0.16);
        }
        if killed {
            let m = &self.monsters[idx];
            let prop = m.behavior == MonsterBehavior::Destructible;
            if let Some(key) = &m.site_key {
                self.defeated_sites.push(SiteDeath {
                    monster_id: m.id,
                    kind_idx: m.kind_idx,
                    key: key.clone(),
                });
            } else {
                self.recent_kills += 1;
                if prop || (!is_boss && !self.monster_loadouts.is_empty()) {
                    self.defeated_kinds.push(m.kind_idx);
                }
            }
            // Destruction never grants monster loot, combat XP or a streak.
            if prop {
                return;
            }
            self.hitstop_timer = self.hitstop_timer.max(if is_boss { 0.09 } else { 0.026 });
            self.trigger_shake(
                if is_boss { 3.2 } else { 0.85 },
                if is_boss { 0.45 } else { 0.14 },
            );
            self.death_bursts.push(DeathBurst {
                pos: mpos,
                is_skeleton,
                is_boss,
            });
            let decal_col = if is_boss {
                [0.24, 0.56, 0.72, 0.68]
            } else if is_skeleton {
                [0.32, 0.30, 0.24, 0.52]
            } else {
                [0.38, 0.04, 0.04, 0.66]
            };
            self.spawn_decal(mpos, if is_boss { 7.5 } else { 3.2 }, decal_col, 14.0);
            self.hero.kills += 1;
            self.kill_streak = self.kill_streak.saturating_add(1);
            self.streak_timer = 4.6;
            if self.kill_streak >= 3 {
                self.streak_banner_kills = self.kill_streak;
                self.streak_banner_timer = 2.8;
            }
            self.hero.fury = (self.hero.fury + 6.0).min(self.hero.max_fury);
            self.spawn_ring(
                mpos,
                1.0,
                if is_boss { 18.0 } else { 7.5 },
                [0.95, 0.25, 0.18, 0.78],
                0.36,
            );
            if is_goblin {
                self.sound_events.push(SoundEvent::GoblinDeath);
                self.spawn_ring(mpos, 1.5, 16.0, [1.0, 0.84, 0.24, 0.96], 0.55);
                self.bonus_drops(mpos, BonusSource::Goblin);
                for _ in 0..4 {
                    let sp = self.scatter_drop_pos(mpos, 2.5, 10.5);
                    let amt = 70 + (self.next_u32() % 80);
                    let id = self.alloc_id();
                    self.drops.push(GroundDrop {
                        id,
                        pos: sp,
                        kind: DropKind::Gold(amt),
                        age: 0.0,
                    });
                }
                self.push_toast("击杀盗宝地精！", [1.0, 0.78, 0.22, 1.0]);
            } else {
                self.sound_events
                    .push(SoundEvent::MonsterDeath { is_skeleton });
                self.spawn_loot_burst(mpos, is_elite);
            }
            let death = self.monsters[idx]
                .skills
                .iter()
                .find(|s| s.kind == SkillKind::DeathBurst)
                .copied();
            if death.is_some() || (is_exploder && !is_boss) {
                let radius = death.map_or(10.5, |s| s.range);
                self.hazards.push(HazardZoneSim {
                    crit_bonus: 0.,
                    element: None,
                    hatred_spender: false,
                    power_sno: 0,
                    pos: mpos,
                    radius,
                    damage: death
                        .map_or_else(|| (m_dmg * 1.35).max(16.0), |s| m_dmg * s.params.scale(1.)),
                    tick: 1.0,
                    tick_timer: 0.0,
                    age: 0.0,
                    delay: 0.65,
                    duration: 0.35,
                    slow_frac: 0.0,
                    from_enemy: true,
                    source: Some(MonsterSource {
                        id: mid,
                        element: death.and_then(|s| s.params.element).map(usize::from),
                        elite: is_elite || is_boss,
                    }),
                    affix: None,
                    color: [1.0, 0.42, 0.12, 0.92],
                });
                self.spawn_ring(mpos, 1.5, radius, [1.0, 0.44, 0.12, 0.95], 0.65);
            }
            if is_boss {
                self.bonus_drops(mpos, BonusSource::Boss);
                if let Some(bid) = boss_id {
                    self.boss_defeated_ids.push(bid);
                }
                self.push_toast("首领已被击败！", [1.0, 0.84, 0.32, 1.0]);
            }
            if self.hero.is_alive() {
                let bonus_lok = if self.hero.cheat_death_buff_timer > 0. {
                    self.hero.cheat_death_lok
                } else {
                    0.
                };
                self.hero.hp =
                    (self.hero.hp + stats.life_on_kill + bonus_lok).min(self.hero.max_hp);
                self.hero.fury = (self.hero.fury + stats.resource_for(self.hero.class).on_kill)
                    .min(self.hero.max_fury);
                if let Some((pct, base_r, cdr)) = stats.passives.nearby_death_restore {
                    let r = base_r + stats.pickup_radius.max(0.);
                    if dist2_xy([self.hero.pos[0], self.hero.pos[1]], [mpos[0], mpos[1]]) <= r * r {
                        self.hero.hp =
                            (self.hero.hp + self.hero.max_hp * pct).min(self.hero.max_hp);
                        self.hero.fury =
                            (self.hero.fury + self.hero.max_fury * pct).min(self.hero.max_fury);
                        for cd in &mut self.hero.skill_cds {
                            if *cd > 0. {
                                *cd = (*cd - cdr).max(0.);
                            }
                        }
                        self.hero.dash_cd = self.hero.skill_cds[2];
                    }
                }
                if let Some((_, dur, cap)) = stats.passives.kill_primary_stack {
                    self.hero.rampage_stacks = self.hero.rampage_stacks.saturating_add(1).min(cap);
                    self.hero.rampage_timer = self.hero.rampage_timer.max(dur);
                }
            }
            self.grant_hero_xp(xp.saturating_add(stats.exp_on_kill.max(0.) as u32));
        } else {
            self.sound_events
                .push(SoundEvent::MonsterHit { is_skeleton });
        }
    }

    fn step_drops(&mut self, pickup_pressed: bool) {
        if !self.hero.is_alive() {
            return;
        }
        let hpos = self.hero.pos;
        let auto_r2 = (10.5 + self.hero.stats.pickup_radius.max(0.0)).powi(2);
        let mut collected_gold = 0u32;
        let mut collected_globe = false;
        self.drops.retain(|d| {
            let d2 = dist2_xy([hpos[0], hpos[1]], [d.pos[0], d.pos[1]]);
            if d2 > auto_r2 {
                return true;
            }
            match d.kind {
                DropKind::Gold(amt) => {
                    collected_gold = collected_gold.saturating_add(amt);
                    false
                }
                DropKind::HealthGlobe(frac) => {
                    let heal =
                        (self.hero.max_hp * frac + self.hero.stats.health_globe_bonus).round();
                    self.hero.hp = (self.hero.hp + heal).min(self.hero.max_hp);
                    if let Some((_, _, dur, cap)) = self.hero.stats.passives.globe_regen_speed {
                        self.hero.pound_stacks = self.hero.pound_stacks.saturating_add(1).min(cap);
                        self.hero.pound_timer = self.hero.pound_timer.max(dur);
                    }
                    if let Some((mana_pct, _, dur, cap)) = self.hero.stats.passives.globe_mana_int {
                        self.hero.fury = (self.hero.fury + self.hero.max_fury * mana_pct)
                            .min(self.hero.max_fury);
                        self.hero.feast_stacks = self.hero.feast_stacks.saturating_add(1).min(cap);
                        self.hero.feast_timer = self.hero.feast_timer.max(dur);
                    }
                    collected_globe = true;
                    false
                }
                DropKind::Item(_) => true,
            }
        });
        if collected_gold > 0 {
            self.hero.inventory.gold = self.hero.inventory.gold.saturating_add(collected_gold);
            self.sound_events.push(SoundEvent::GoldPickup);
            self.popups.push(DamagePopup {
                pos: [hpos[0], hpos[1], hpos[2] + 7.5],
                vel: [0.0, 0.0, 6.2],
                value: collected_gold.min(i32::MAX as u32) as i32,
                kind: PopupKind::Gold,
                color: None,
                age: 0.0,
                max_age: 0.75,
            });
        }
        if collected_globe {
            self.sound_events.push(SoundEvent::GlobePickup);
            self.spawn_ring(hpos, 1.5, 8.5, [0.95, 0.22, 0.28, 0.85], 0.30);
        }
        if pickup_pressed {
            self.try_pickup_nearest_item(14.0);
        }
    }

    fn apply_passive_on_hit(&mut self, idx: usize, stats: &DerivedStats, meta: HitMeta) {
        if self.monsters[idx].behavior == MonsterBehavior::Destructible {
            return;
        }
        let passives = stats.passives;
        if self.hero.is_alive() {
            if let Some((bonus, dur)) = passives.hit_move_speed {
                self.hero.hit_speed_bonus = bonus;
                self.hero.hit_speed_timer = self.hero.hit_speed_timer.max(dur);
            }
            if let Some((as_bonus, thresh, dur)) = passives.healthy_hit_as {
                let t = &self.monsters[idx];
                if t.max_hp > 0. && t.hp / t.max_hp > thresh {
                    self.hero.seize_as_bonus = self.hero.seize_as_bonus.max(as_bonus);
                    self.hero.seize_as_timer = self.hero.seize_as_timer.max(dur);
                }
            }
            let mut vq: Option<(f32, f32)> = None;
            for tp in &self.hero.targeted_passives {
                if tp.kind == crate::passives::Kind::SkillHitManaRegen
                    && tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == meta.power_sno)
                {
                    let (b, d) = vq.unwrap_or((0., 0.));
                    vq = Some((b.max(tp.value), d.max(tp.secondary)));
                }
            }
            if let Some((bonus, dur)) = vq {
                self.hero.vision_quest_bonus = self.hero.vision_quest_bonus.max(bonus);
                self.hero.vision_quest_timer = self.hero.vision_quest_timer.max(dur);
            }
        }
        let stun_dur = passives
            .lightning_stun
            .filter(|&(chance, _)| meta.element == Some(2) && self.next_f32() < chance)
            .map(|(_, dur)| dur);
        let mut root_dur = 0.0f32;
        let root_rolls: Vec<(f32, f32)> = self
            .hero
            .targeted_passives
            .iter()
            .filter(|tp| {
                tp.kind == crate::passives::Kind::SkillHitRoot
                    && tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == meta.power_sno)
            })
            .map(|tp| (tp.value, tp.secondary))
            .collect();
        for (chance, dur) in root_rolls {
            if self.next_f32() < chance {
                root_dur = root_dur.max(dur);
            }
        }
        let m = &mut self.monsters[idx];
        if let Some(dur) = stun_dur {
            m.stun_timer = m.stun_timer.max(dur);
        }
        if root_dur > 0. {
            m.immobilize_timer = m.immobilize_timer.max(root_dur);
        }
        if meta.hatred_spender {
            if let Some((frac, dur)) = passives.hatred_spender_slow {
                m.slow_timer = m.slow_timer.max(dur);
                m.slow_frac = m.slow_frac.max(frac);
            }
        }
        if meta.element == Some(5) {
            if let Some((frac, dur)) = passives.arcane_slow {
                m.slow_timer = m.slow_timer.max(dur);
                m.slow_frac = m.slow_frac.max(frac);
            }
        }
        if meta.element == Some(4) {
            if let Some((frac, dur)) = passives.poison_weaken {
                m.weaken_timer = m.weaken_timer.max(dur);
                m.weaken_frac = m.weaken_frac.max(frac);
            }
            if let Some((frac, dur)) = passives.rigor_mortis {
                m.rigor_timer = m.rigor_timer.max(dur);
                m.rigor_frac = m.rigor_frac.max(frac);
            }
        }
        if meta.element == Some(1) {
            if let Some((crit, dur)) = passives.fire_conflag {
                m.conflag_timer = m.conflag_timer.max(dur);
                m.conflag_crit = m.conflag_crit.max(crit);
            }
        }
        if let Some((frac, dur)) = passives.damage_weaken {
            m.weaken_timer = m.weaken_timer.max(dur);
            m.weaken_frac = m.weaken_frac.max(frac);
        }
        if let Some((bonus, dur)) = passives.elemental_exposure {
            let slot = match meta.element {
                Some(1) => Some(0), // Fire
                Some(2) => Some(1), // Lightning
                Some(3) => Some(2), // Cold
                Some(5) => Some(3), // Arcane
                _ => None,
            };
            if let Some(s) = slot {
                m.exposure_timers[s] = m.exposure_timers[s].max(dur);
                m.exposure_bonus = m.exposure_bonus.max(bonus);
            }
        }
        for tp in &self.hero.targeted_passives {
            if tp.kind == crate::passives::Kind::SkillOrChillWeaken
                && (m.slow_timer > 0.
                    || m.chill_timer > 0.
                    || tp
                        .targets
                        .iter()
                        .any(|&(g, id)| g == 0 && id == meta.power_sno))
            {
                m.weaken_timer = m.weaken_timer.max(tp.secondary);
                m.weaken_frac = m.weaken_frac.max(tp.value);
            }
        }
    }

    /// GameBalance supplies the odds. Durations, boss resistance and extra push
    /// distance are offline tuning. Repeated rolls refresh rather than add time.
    fn apply_on_hit_control(
        &mut self,
        idx: usize,
        stats: &DerivedStats,
        dir: [f32; 2],
        distance: f32,
    ) -> ([f32; 2], f32) {
        let mut roll = |pct: f32| pct > 0. && self.next_f32() < pct.min(100.) * 0.01;
        let stun = roll(stats.hit_effect + stats.stun_on_hit);
        let freeze = roll(stats.freeze_on_hit);
        let slow = roll(stats.slow_on_hit);
        let fear = roll(stats.fear_on_hit);
        let blind = roll(stats.blind_on_hit);
        let chill = roll(stats.chill_on_hit);
        let immobilize = roll(stats.immobilize_on_hit);
        let knockback = roll(stats.knockback_on_hit);
        let m = &mut self.monsters[idx];
        let hard_cc = if m.is_boss { 0.15 } else { 0.75 };
        if stun {
            m.stun_timer = m.stun_timer.max(hard_cc);
        }
        if freeze {
            m.freeze_timer = m.freeze_timer.max(hard_cc);
        }
        if slow {
            m.slow_timer = m.slow_timer.max(1.);
            m.slow_frac = m.slow_frac.max(0.3);
        }
        if fear {
            m.fear_timer = m.fear_timer.max(hard_cc);
        }
        if blind {
            m.blind_timer = m.blind_timer.max(hard_cc);
        }
        if chill {
            m.chill_timer = m.chill_timer.max(if m.is_boss { 0.3 } else { 1. });
        }
        if immobilize {
            m.immobilize_timer = m.immobilize_timer.max(hard_cc);
        }
        if knockback && !m.is_boss {
            // Area hits can lack a travel direction. Reuse the ordinary hit's
            // navmesh displacement, elite resistance and critical scaling once.
            let dir = if dir == [0.; 2] {
                let (x, y) = norm_xy(m.pos[0] - self.hero.pos[0], m.pos[1] - self.hero.pos[1]);
                [x, y]
            } else {
                dir
            };
            (dir, distance + 3.)
        } else {
            (dir, distance)
        }
    }

    fn step_monsters(&mut self, dt: f32) {
        let hpos = self.hero.pos;
        let hero_alive = self.hero.is_alive();
        let mut wake_points: Vec<[f32; 2]> = Vec::new();
        let mut hero_hits: Vec<(f32, MonsterSource)> = Vec::new();
        let mut new_hazards: Vec<HazardZoneSim> = Vec::new();
        let mut new_rings = Vec::new();
        let mut boss_summon_origins: Vec<[f32; 3]> = Vec::new();
        let mut boss_phase_transitions: Vec<(u8, String)> = Vec::new();
        type PendingEnemyProj = ([f32; 3], [f32; 2], f32, [f32; 4], MonsterSource);
        let mut new_enemy_projs: Vec<PendingEnemyProj> = Vec::new();
        let mut resurrect_origins: Vec<[f32; 3]> = Vec::new();
        let mut goblin_gold_drops: Vec<([f32; 3], u32)> = Vec::new();
        let mut goblin_sounds: Vec<SoundEvent> = Vec::new();
        let mut goblin_toasts: Vec<(String, [f32; 4])> = Vec::new();

        for m in &mut self.monsters {
            // Offline chill slows movement and attacks by 30%. Rigor Mortis
            // scales both by its CASC fraction. Control timers and other
            // effect lifetimes always advance in real simulation time.
            let chill_scale = if m.chill_timer > 0. { 0.7f32 } else { 1.0 };
            let rigor_scale = if m.rigor_timer > 0. {
                (1.0 - m.rigor_frac).clamp(0.1, 1.0)
            } else {
                1.0
            };
            let action_dt = dt * chill_scale.min(rigor_scale);
            m.state_time += action_dt;
            m.hit_flash = (m.hit_flash - dt).max(0.0);
            m.attack_cd = (m.attack_cd - action_dt).max(0.0);
            m.behavior_cd = (m.behavior_cd - action_dt).max(0.0);
            m.fear_timer = (m.fear_timer - dt).max(0.);
            m.blind_timer = (m.blind_timer - dt).max(0.);
            m.chill_timer = (m.chill_timer - dt).max(0.);
            m.immobilize_timer = (m.immobilize_timer - dt).max(0.);
            m.shield_timer = (m.shield_timer - dt).max(0.0);
            m.stun_timer = (m.stun_timer - dt).max(0.0);
            m.freeze_timer = (m.freeze_timer - dt).max(0.0);
            m.slow_timer = (m.slow_timer - dt).max(0.0);
            if m.slow_timer <= 0.0 {
                m.slow_frac = 0.0;
            }
            m.weaken_timer = (m.weaken_timer - dt).max(0.0);
            if m.weaken_timer <= 0.0 {
                m.weaken_frac = 0.0;
            }
            m.conflag_timer = (m.conflag_timer - dt).max(0.0);
            if m.conflag_timer <= 0.0 {
                m.conflag_crit = 0.0;
            }
            m.rigor_timer = (m.rigor_timer - dt).max(0.0);
            if m.rigor_timer <= 0.0 {
                m.rigor_frac = 0.0;
            }
            for t in &mut m.exposure_timers {
                *t = (*t - dt).max(0.0);
            }
            if m.exposure_timers.iter().all(|&t| t <= 0.0) {
                m.exposure_bonus = 0.0;
            }
            if m.is_elite && !m.affixes.is_empty() {
                m.affix_cd = (m.affix_cd - dt).max(0.0);
            }

            if m.state == AnimState::Death {
                m.death_timer -= dt;
                continue;
            }
            if !hero_alive || m.behavior == MonsterBehavior::Destructible {
                if m.state != AnimState::Idle {
                    m.state = AnimState::Idle;
                    m.state_time = 0.0;
                }
                continue;
            }
            let stationary = m.behavior == MonsterBehavior::StationaryMelee;
            let rooted = stationary || m.immobilize_timer > 0.;
            let disabled = m.fear_timer > 0. || m.blind_timer > 0.;
            // Cancel committed movement as well as preventing new casts. Roots
            // leave stationary attacks available, including a pending volley.
            if rooted || disabled {
                m.charge_timer = 0.;
                if m.boss_telegraph.is_some_and(|tg| disabled || tg.kind == 2) {
                    m.boss_telegraph = None;
                    m.state = if stationary {
                        AnimState::Idle
                    } else {
                        AnimState::Run
                    };
                    m.state_time = 0.;
                }
            }
            if m.freeze_timer > 0.0 || m.stun_timer > 0.0 {
                continue;
            }

            let dx = hpos[0] - m.pos[0];
            let dy = hpos[1] - m.pos[1];
            let d = (dx * dx + dy * dy).sqrt();

            // Treasure Goblin fleeing AI: giggles, flees away from hero dropping gold coins,
            // and opens an escape portal after 18s unless slain first.
            if m.behavior == MonsterBehavior::Goblin {
                if !m.goblin_alerted {
                    if d <= m.aggro_range || m.hp < m.max_hp || m.state != AnimState::Idle {
                        m.goblin_alerted = true;
                        m.state = AnimState::Run;
                        m.state_time = 0.0;
                        m.behavior_cd = 4.2;
                        goblin_sounds.push(SoundEvent::GoblinGiggle);
                        new_rings.push((m.pos, 1.5, 11.0, [1.0, 0.84, 0.26, 0.95], 0.50));
                        goblin_toasts.push((
                            "发现了盗宝地精！趁它逃进传送门前击败它！".to_string(),
                            [1.0, 0.84, 0.26, 1.0],
                        ));
                    } else {
                        continue;
                    }
                }
                m.goblin_escape_timer -= dt;
                m.goblin_coin_timer -= dt;
                if m.behavior_cd <= 0.0 {
                    goblin_sounds.push(SoundEvent::GoblinGiggle);
                    m.behavior_cd = 4.4;
                }
                if m.goblin_coin_timer <= 0.0 {
                    m.goblin_coin_timer = 0.85;
                    goblin_gold_drops.push((m.pos, 22 + (m.id % 25)));
                    new_rings.push((m.pos, 0.8, 3.8, [1.0, 0.86, 0.28, 0.82], 0.28));
                }
                if m.goblin_escape_timer <= 0.0 {
                    m.hp = 0.0;
                    m.state = AnimState::Death;
                    m.state_time = 0.0;
                    m.death_timer = 0.01;
                    new_rings.push((m.pos, 1.5, 11.5, [0.22, 0.88, 1.0, 0.96], 0.55));
                    goblin_toasts.push((
                        "盗宝地精钻进传送门逃跑了！".to_string(),
                        [0.48, 0.86, 1.0, 1.0],
                    ));
                    continue;
                }
                if m.goblin_escape_timer <= 4.0 && m.goblin_coin_timer > 0.72 {
                    new_rings.push((m.pos, 1.2, 6.8, [0.22, 0.88, 1.0, 0.92], 0.40));
                }
                if rooted {
                    m.state = AnimState::Idle;
                    continue;
                }
                let (ax, ay) = norm_xy(-dx, -dy);
                let eff_spd = m.move_speed * (1.0 - m.slow_frac).clamp(0.45, 1.0);
                // Try direct flee vector first, then angular wall-slide evasions so it never stalls.
                const ANGLES: [f32; 5] = [0.0, 0.78, -0.78, 1.57, -1.57];
                let mut moved = false;
                for &ang in &ANGLES {
                    let (sa, ca) = ang.sin_cos();
                    let rx = ax * ca - ay * sa;
                    let ry = ax * sa + ay * ca;
                    if slide_move(&self.nav, &mut m.pos, rx, ry, eff_spd, action_dt) {
                        m.yaw = ry.atan2(rx);
                        moved = true;
                        break;
                    }
                }
                m.state = if moved {
                    AnimState::Run
                } else {
                    AnimState::Idle
                };
                continue;
            }

            // Fear makes the target flee (bosses resist forced movement).
            // Blinded monsters can close the gap but cannot aim or attack.
            let dt = action_dt;
            if disabled {
                let flee = m.fear_timer > 0.;
                let can_move = if flee {
                    !m.is_boss
                } else {
                    d > m.attack_range.max(m.radius + HERO_RADIUS)
                };
                m.state = AnimState::Idle;
                if !rooted && can_move {
                    let (nx, ny) = if flee {
                        norm_xy(-dx, -dy)
                    } else {
                        norm_xy(dx, dy)
                    };
                    m.yaw = ny.atan2(nx);
                    let speed = m.move_speed * (1.0 - m.slow_frac).clamp(0.35, 1.0);
                    if slide_move(&self.nav, &mut m.pos, nx, ny, speed, dt) {
                        m.state = AnimState::Run;
                    }
                }
                continue;
            }

            let source = MonsterSource::from_monster(m);
            let basic = m
                .skills
                .iter()
                .find(|s| s.kind == SkillKind::Basic)
                .map(|s| s.params)
                .unwrap_or_default();
            // Multi-phase Boss AI (100% -> 65% -> 30%)
            if m.is_boss {
                let frac = (m.hp / m.max_hp.max(1.0)).clamp(0.0, 1.0);
                if frac <= 0.65 && m.boss_phase < 2 {
                    m.boss_phase = 2;
                    boss_phase_transitions
                        .push((2, m.boss_name.clone().unwrap_or_else(|| "首领".into())));
                    boss_summon_origins.push(m.pos);
                    new_rings.push((m.pos, 2.0, 19.0, [0.32, 0.92, 0.84, 0.92], 0.65));
                    m.state = AnimState::Whirlwind;
                    m.state_time = 0.0;
                    m.boss_special_cd = 1.6;
                } else if frac <= 0.30 && m.boss_phase < 3 {
                    m.boss_phase = 3;
                    m.move_speed *= 1.22;
                    m.damage *= 1.20;
                    boss_phase_transitions
                        .push((3, m.boss_name.clone().unwrap_or_else(|| "首领".into())));
                    new_rings.push((m.pos, 2.0, 22.0, [1.0, 0.24, 0.18, 0.95], 0.72));
                    m.boss_special_cd = 1.0;
                }
            }
            // Shared power executor. Only bosses receive phase changes and the
            // legacy fallback rotation. Ordinary monsters use their own timers.
            if m.is_boss || !m.skills.is_empty() {
                if let Some(mut tg) = m.boss_telegraph {
                    tg.timer -= dt;
                    if tg.timer <= 0.0 {
                        m.boss_telegraph = None;
                        m.attack_hit_done = true;
                        let source = source.for_power(tg.params);
                        if tg.kind == 2 {
                            // Teleport slam
                            if let Some(sq) = self.nav.sample(tg.pos[0], tg.pos[1]) {
                                if sq.is_walkable() {
                                    m.pos = [tg.pos[0], tg.pos[1], sq.height];
                                }
                            }
                            new_rings.push((m.pos, 2.0, tg.radius, [1.0, 0.26, 0.18, 0.95], 0.45));
                            if dist2_xy([hpos[0], hpos[1]], [m.pos[0], m.pos[1]])
                                <= (tg.radius + HERO_RADIUS).powi(2)
                            {
                                hero_hits
                                    .push((m.outgoing_damage() * tg.params.scale(1.45), source));
                            }
                        } else if tg.kind == 1 {
                            boss_summon_origins.push(m.pos);
                            new_rings.push((m.pos, 1.5, 13.0, [0.32, 0.92, 0.84, 0.90], 0.45));
                        } else if tg.kind == 3 {
                            new_hazards.push(HazardZoneSim {
                                crit_bonus: 0.,
                                element: None,
                                hatred_spender: false,
                                power_sno: 0,
                                pos: tg.pos,
                                radius: tg.radius,
                                damage: m.outgoing_damage() * tg.params.scale(0.55),
                                tick: if tg.params.tick > 0. {
                                    tg.params.tick.max(0.033)
                                } else {
                                    0.5
                                },
                                tick_timer: 0.0,
                                age: 0.0,
                                delay: 0.0,
                                duration: 3.0,
                                slow_frac: 0.0,
                                from_enemy: true,
                                source: Some(source),
                                affix: None,
                                color: [1.0, 0.42, 0.12, 0.9],
                            });
                        } else if tg.kind == 4 {
                            let base = (tg.pos[1] - m.pos[1]).atan2(tg.pos[0] - m.pos[0]);
                            for k in -2i32..=2 {
                                let a = base + k as f32 * 0.22;
                                new_enemy_projs.push((
                                    [
                                        m.pos[0] + a.cos() * 2.0,
                                        m.pos[1] + a.sin() * 2.0,
                                        m.pos[2] + 3.4,
                                    ],
                                    [a.cos(), a.sin()],
                                    m.outgoing_damage() * tg.params.scale(0.8),
                                    [1.0, 0.34, 0.22, 0.95],
                                    source,
                                ));
                            }
                        } else if tg.kind == 5 {
                            m.shield_timer = 3.0;
                            new_rings.push((m.pos, 1.4, 7.5, [0.88, 0.82, 0.38, 0.85], 0.45));
                        } else {
                            // Heavy cleave
                            new_rings.push((tg.pos, 2.0, tg.radius, [1.0, 0.48, 0.18, 0.92], 0.36));
                            if dist2_xy([hpos[0], hpos[1]], [tg.pos[0], tg.pos[1]])
                                <= (tg.radius + HERO_RADIUS).powi(2)
                            {
                                hero_hits
                                    .push((m.outgoing_damage() * tg.params.scale(1.35), source));
                            }
                        }
                        m.boss_special_cd = if !m.is_boss {
                            0.0
                        } else if m.boss_phase >= 3 {
                            3.2
                        } else {
                            4.2
                        };
                    } else {
                        m.boss_telegraph = Some(tg);
                        continue;
                    }
                } else {
                    m.boss_special_cd = (m.boss_special_cd - dt).max(0.0);
                    for cd in m.skill_cds.iter_mut() {
                        *cd = (*cd - dt).max(0.0);
                    }
                    // Data-driven skills: the first ready skill whose range reaches the hero.
                    let ready = (0..m.skills.len()).find(|&i| {
                        !matches!(m.skills[i].kind, SkillKind::Basic | SkillKind::DeathBurst)
                            && !(rooted && m.skills[i].kind == SkillKind::Movement)
                            && m.skill_cds.get(i).copied().unwrap_or(0.0) <= 0.0
                            && d <= m.aggro_range
                            && d <= m.skills[i].range.max(1.0)
                    });
                    if !m.skills.is_empty() && m.boss_special_cd <= 0.0 {
                        if let Some(i) = ready {
                            let sk = m.skills[i];
                            if let Some(cd) = m.skill_cds.get_mut(i) {
                                *cd = sk.cooldown.max(2.0)
                                    / if m.boss_phase >= 3 { 1.4 } else { 1.0 };
                            }
                            m.yaw = dy.atan2(dx);
                            let (kind, pos, rad, windup) = match sk.kind {
                                SkillKind::Burst => (0, m.pos, sk.range.clamp(9.0, 16.0), 0.8),
                                SkillKind::Summon => (1, m.pos, 10.0, 0.8),
                                SkillKind::Movement => {
                                    let dest = if sk.params.distance > 0. && d > sk.params.distance
                                    {
                                        let k = sk.params.distance / d;
                                        [m.pos[0] + dx * k, m.pos[1] + dy * k, m.pos[2]]
                                    } else {
                                        hpos
                                    };
                                    (2, dest, 12.5, 0.85)
                                }
                                SkillKind::Hazard => (3, hpos, 8.5, 0.7),
                                SkillKind::Volley => (4, hpos, 6.0, 0.55),
                                SkillKind::Buff => (5, m.pos, 7.5, 0.4),
                                SkillKind::Basic | SkillKind::DeathBurst => unreachable!(),
                            };
                            let windup = windup / sk.params.speed();
                            m.boss_telegraph = Some(BossTelegraph {
                                params: sk.params,
                                pos,
                                radius: rad,
                                timer: windup,
                                max_timer: windup,
                                kind,
                            });
                            m.state = if kind == 1 || kind == 5 {
                                AnimState::Whirlwind
                            } else {
                                AnimState::Attack2
                            };
                            m.state_time = 0.0;
                            continue;
                        }
                    }
                    if m.is_boss && m.skills.is_empty() && m.boss_special_cd <= 0.0 && d <= 52.0 {
                        m.yaw = dy.atan2(dx);
                        let (kind, pos, rad, windup) = if !rooted && m.boss_phase >= 3 && d > 12.0 {
                            (2, hpos, 12.5, 0.85)
                        } else if m.boss_phase == 2 && (m.state_time as u32).is_multiple_of(2) {
                            (1, m.pos, 10.0, 0.80)
                        } else {
                            let (nx, ny) = norm_xy(dx, dy);
                            (
                                0,
                                [m.pos[0] + nx * 7.0, m.pos[1] + ny * 7.0, m.pos[2]],
                                12.0,
                                0.78,
                            )
                        };
                        m.boss_telegraph = Some(BossTelegraph {
                            params: PowerParams::default(),
                            pos,
                            radius: rad,
                            timer: windup,
                            max_timer: windup,
                            kind,
                        });
                        m.state = if kind == 1 {
                            AnimState::Whirlwind
                        } else {
                            AnimState::Attack2
                        };
                        m.state_time = 0.0;
                        continue;
                    }
                }
            }

            // Periodic elite affix trigger when engaged
            if m.is_elite && m.state != AnimState::Idle && m.affix_cd <= 0.0 && d <= m.aggro_range {
                m.affix_cd = 5.2;
                let pick_idx = ((m.id as usize) + (m.state_time as usize)) % m.affixes.len().max(1);
                if let Some(&aff) = m.affixes.get(pick_idx) {
                    let col = aff.color_rgba();
                    match aff {
                        EliteAffix::Frozen | EliteAffix::Arcane | EliteAffix::Jailer => {
                            new_hazards.push(HazardZoneSim {
                                crit_bonus: 0.,
                                element: None,
                                hatred_spender: false,
                                power_sno: 0,
                                pos: hpos,
                                radius: if aff == EliteAffix::Frozen { 7.5 } else { 6.2 },
                                damage: m.outgoing_damage() * 0.65,
                                tick: 0.75,
                                tick_timer: 0.0,
                                age: 0.0,
                                delay: 0.95,
                                duration: 1.4,
                                slow_frac: 0.0,
                                from_enemy: true,
                                source: Some(source),
                                affix: Some(aff),
                                color: col,
                            });
                            new_rings.push((hpos, 1.5, 7.5, col, 0.95));
                        }
                        EliteAffix::Molten => {
                            new_hazards.push(HazardZoneSim {
                                crit_bonus: 0.,
                                element: None,
                                hatred_spender: false,
                                power_sno: 0,
                                pos: m.pos,
                                radius: 6.0,
                                damage: m.outgoing_damage() * 0.45,
                                tick: 0.45,
                                tick_timer: 0.0,
                                age: 0.0,
                                delay: 0.25,
                                duration: 2.2,
                                slow_frac: 0.0,
                                from_enemy: true,
                                source: Some(source),
                                affix: Some(aff),
                                color: col,
                            });
                        }
                        EliteAffix::Shielding => {
                            m.shield_timer = 2.6;
                            new_rings.push((m.pos, 1.5, 6.5, col, 0.55));
                        }
                        EliteAffix::Teleporter if !rooted && d > 12.0 => {
                            let (nx, ny) = norm_xy(dx, dy);
                            let tx = hpos[0] - nx * 7.5;
                            let ty = hpos[1] - ny * 7.5;
                            if let Some(sq) = self.nav.sample(tx, ty) {
                                if sq.is_walkable() {
                                    new_rings.push((m.pos, 1.0, 5.5, col, 0.35));
                                    m.pos = [tx, ty, sq.height];
                                    new_rings.push((m.pos, 5.5, 1.0, col, 0.35));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Generalized M8 behavior-tag abilities (non-bosses)
            if !m.is_boss && m.state != AnimState::Idle && d <= m.aggro_range * 1.25 {
                if m.charge_timer > 0.0 {
                    m.charge_timer = (m.charge_timer - dt).max(0.0);
                    let moved = slide_move(
                        &self.nav,
                        &mut m.pos,
                        m.charge_dir[0],
                        m.charge_dir[1],
                        m.move_speed * 2.65,
                        dt,
                    );
                    if d <= m.radius + HERO_RADIUS + 2.2 {
                        hero_hits.push((m.outgoing_damage() * 1.28, source));
                        m.charge_timer = 0.0;
                    } else if !moved {
                        m.charge_timer = 0.0;
                    }
                    continue;
                }
                match m.behavior {
                    MonsterBehavior::Melee => {}
                    MonsterBehavior::Ranged => {
                        if d > 0.05 {
                            m.yaw = dy.atan2(dx);
                        }
                        if d <= m.attack_range.max(28.0) && m.behavior_cd <= 0.0 {
                            let (nx, ny) = norm_xy(dx, dy);
                            new_enemy_projs.push((
                                [m.pos[0] + nx * 2.0, m.pos[1] + ny * 2.0, m.pos[2] + 3.4],
                                [nx, ny],
                                m.outgoing_damage() * basic.scale(0.92),
                                [1.0, 0.34, 0.22, 0.95],
                                source.for_power(basic),
                            ));
                            m.behavior_cd = 2.05 / basic.speed();
                            m.state = AnimState::Attack1;
                            m.state_time = 0.0;
                            m.attack_hit_done = true;
                            continue;
                        } else if !rooted && d < 12.5 {
                            let (nx, ny) = norm_xy(-dx, -dy);
                            slide_move(&self.nav, &mut m.pos, nx, ny, m.move_speed * 0.72, dt);
                            m.state = AnimState::Run;
                            continue;
                        }
                    }
                    MonsterBehavior::Summoner if m.behavior_cd <= 0.0 && d <= 46.0 => {
                        boss_summon_origins.push(m.pos);
                        new_rings.push((m.pos, 1.5, 10.5, [0.44, 0.92, 0.72, 0.88], 0.45));
                        m.behavior_cd = 7.5;
                    }
                    MonsterBehavior::Charger
                        if !rooted && m.behavior_cd <= 0.0 && (11.0..=30.0).contains(&d) =>
                    {
                        let (nx, ny) = norm_xy(dx, dy);
                        m.charge_dir = [nx, ny];
                        m.charge_timer = 0.38;
                        m.yaw = dy.atan2(dx);
                        m.state = AnimState::Dash;
                        m.state_time = 0.0;
                        m.behavior_cd = 4.6;
                        new_rings.push((m.pos, 1.2, 6.8, [1.0, 0.62, 0.18, 0.88], 0.32));
                        continue;
                    }
                    MonsterBehavior::Exploder if d <= 6.2 && m.behavior_cd <= 0.0 => {
                        m.behavior_cd = 3.5;
                        m.hit_flash = 0.25;
                        new_rings.push((m.pos, 1.0, 9.5, [1.0, 0.40, 0.10, 0.95], 0.45));
                        new_hazards.push(HazardZoneSim {
                            crit_bonus: 0.,
                            element: None,
                            hatred_spender: false,
                            power_sno: 0,
                            pos: m.pos,
                            radius: 9.5,
                            damage: m.outgoing_damage() * 1.4,
                            tick: 1.0,
                            tick_timer: 0.0,
                            age: 0.0,
                            delay: 0.45,
                            duration: 0.25,
                            slow_frac: 0.0,
                            from_enemy: true,
                            source: Some(source),
                            affix: None,
                            color: [1.0, 0.40, 0.10, 0.95],
                        });
                    }
                    MonsterBehavior::Resurrector if m.behavior_cd <= 0.0 && d <= 48.0 => {
                        resurrect_origins.push(m.pos);
                        m.behavior_cd = 6.2;
                    }
                    MonsterBehavior::Burrower if !rooted && m.behavior_cd <= 0.0 && d > 13.0 => {
                        let (nx, ny) = norm_xy(dx, dy);
                        let tx = hpos[0] - nx * 7.2;
                        let ty = hpos[1] - ny * 7.2;
                        if let Some(sq) = self.nav.sample(tx, ty) {
                            if sq.is_walkable() {
                                new_rings.push((m.pos, 1.0, 5.2, [0.56, 0.68, 1.0, 0.85], 0.32));
                                m.pos = [tx, ty, sq.height];
                                new_rings.push((m.pos, 5.2, 1.0, [0.56, 0.68, 1.0, 0.85], 0.32));
                                m.behavior_cd = 4.8;
                            }
                        }
                    }
                    MonsterBehavior::Shielded if m.behavior_cd <= 0.0 && d <= 36.0 => {
                        m.shield_timer = 2.4;
                        new_rings.push((m.pos, 1.4, 5.8, [0.88, 0.82, 0.38, 0.85], 0.45));
                        m.behavior_cd = 6.0;
                    }
                    _ => {}
                }
            }

            match m.state {
                AnimState::Idle if stationary => {
                    if d <= m.aggro_range && d <= m.attack_range && m.attack_cd <= 0. {
                        if d > 0.05 {
                            m.yaw = dy.atan2(dx);
                        }
                        m.state = AnimState::Attack1;
                        m.state_time = 0.;
                        m.attack_hit_done = false;
                        wake_points.push([m.pos[0], m.pos[1]]);
                    }
                }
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
                    if !m.attack_hit_done && m.state_time >= MONSTER_ATTACK_HIT_TIME / basic.speed()
                    {
                        m.attack_hit_done = true;
                        // A fixed attacker cannot close a gap during the windup.
                        if d <= m.attack_range + if stationary { 0. } else { 2.8 } {
                            let vamp = m.affixes.contains(&EliteAffix::Vampiric);
                            let dealt = m.outgoing_damage();
                            hero_hits.push((dealt * basic.scale(1.), source.for_power(basic)));
                            if vamp {
                                m.hp = (m.hp + dealt * 0.6).min(m.max_hp);
                            }
                        }
                    }
                    if m.state_time >= MONSTER_ATTACK_DURATION / basic.speed() {
                        m.state = if stationary {
                            AnimState::Idle
                        } else {
                            AnimState::Run
                        };
                        m.state_time = 0.0;
                        m.attack_cd = MONSTER_ATTACK_COOLDOWN / basic.speed();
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
                    } else if !rooted && d > m.attack_range * 0.78 {
                        let (nx, ny) = norm_xy(dx, dy);
                        let eff_spd = m.move_speed * (1.0 - m.slow_frac).clamp(0.35, 1.0);
                        let moved = slide_move(&self.nav, &mut m.pos, nx, ny, eff_spd, dt);
                        if !moved {
                            // Subtle perpendicular steer around blocked NavMesh corners
                            let sgn = if (m.id & 1) == 0 { 1.0 } else { -1.0 };
                            slide_move(
                                &self.nav,
                                &mut m.pos,
                                -ny * sgn,
                                nx * sgn,
                                eff_spd * 0.7,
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
                    && !m.behavior.is_fixed()
                    && wake_points
                        .iter()
                        .any(|wp| dist2_xy([m.pos[0], m.pos[1]], *wp) <= 16.0 * 16.0)
                {
                    m.state = AnimState::Run;
                    m.state_time = 0.0;
                }
            }
        }

        self.hazards.extend(new_hazards);
        for (pos, r0, r1, col, dur) in new_rings {
            self.spawn_ring(pos, r0, r1, col, dur);
        }
        for (pos, dir, dmg, col, source) in new_enemy_projs {
            let id = self.alloc_id();
            self.enemy_projectiles.push(ProjectileSim {
                first_hit: None,
                volley_id: 0,
                crit_bonus: 0.,
                element: None,
                hatred_spender: false,
                power_sno: 0,
                source: Some(source),
                id,
                pos,
                dir,
                speed: 48.0,
                remaining_dist: 48.0,
                radius: 1.5,
                damage: dmg,
                pierce: false,
                homing: false,
                color: col,
                hit_ids: Vec::new(),
            });
        }
        for origin in resurrect_origins {
            let mut revived_pos = None;
            for m in &mut self.monsters {
                if !m.is_boss
                    && !m.behavior.is_fixed()
                    && m.site_key.is_none()
                    && m.state == AnimState::Death
                    && m.death_timer > 0.5
                    && dist2_xy([m.pos[0], m.pos[1]], [origin[0], origin[1]]) <= 30.0 * 30.0
                {
                    m.hp = (m.max_hp * 0.55).round().max(25.0);
                    m.state = AnimState::Run;
                    m.state_time = 0.0;
                    m.death_timer = 0.0;
                    revived_pos = Some(m.pos);
                    break;
                }
            }
            if let Some(rp) = revived_pos {
                self.spawn_ring(rp, 1.0, 7.5, [0.78, 0.32, 1.0, 0.92], 0.48);
            }
        }
        for (ph, bname) in boss_phase_transitions {
            self.boss_phases_seen |= 1 << (ph.saturating_sub(1).min(2));
            self.pending_boss_phase_event = Some(ph);
            self.sound_events.push(SoundEvent::BossRoar);
            let msg = if ph == 2 {
                format!("{bname}进入第二阶段：唤起增援！")
            } else {
                format!("{bname}狂暴（第三阶段）：瞬移重击！")
            };
            self.push_toast(msg, [1.0, 0.42, 0.24, 1.0]);
        }
        for origin in boss_summon_origins {
            let Some((kind_idx, stats)) = self.minion else {
                continue;
            };
            let cur_minions = self
                .monsters
                .iter()
                .filter(|m| !m.is_boss && m.is_alive())
                .count();
            if cur_minions >= 6 {
                continue;
            }
            for k in 0..2 {
                let sp = self.scatter_drop_pos(origin, 5.0, 9.0);
                let id = self.alloc_id();
                self.monsters.push(MonsterSim {
                    id,
                    kind_idx,
                    is_elite: false,
                    is_boss: false,
                    boss_id: None,
                    boss_name: None,
                    boss_phase: 1,
                    boss_scale: 0.92,
                    boss_special_cd: 0.0,
                    boss_telegraph: None,
                    pos: sp,
                    yaw: (k as f32) * std::f32::consts::PI,
                    home_pos: sp,
                    site_key: None,
                    hp: stats.max_hp,
                    max_hp: stats.max_hp,
                    radius: stats.radius,
                    aggro_range: stats.aggro_range,
                    attack_range: stats.attack_range,
                    move_speed: stats.move_speed,
                    damage: stats.damage,
                    xp: stats.xp,
                    state: AnimState::Run,
                    state_time: 0.0,
                    attack_cd: 0.4,
                    attack_hit_done: false,
                    hit_flash: 0.0,
                    death_timer: 0.0,
                    anim_offset: 0.0,
                    affixes: Vec::new(),
                    affix_cd: 0.0,
                    shield_timer: 0.0,
                    stun_timer: 0.0,
                    freeze_timer: 0.0,
                    slow_timer: 0.0,
                    slow_frac: 0.0,
                    fear_timer: 0.0,
                    blind_timer: 0.0,
                    chill_timer: 0.0,
                    immobilize_timer: 0.0,
                    weaken_timer: 0.0,
                    weaken_frac: 0.0,
                    conflag_timer: 0.0,
                    conflag_crit: 0.0,
                    rigor_timer: 0.0,
                    rigor_frac: 0.0,
                    exposure_timers: [0.0; 4],
                    exposure_bonus: 0.0,
                    behavior: MonsterBehavior::Melee,
                    monster_type: stats.monster_type,
                    is_skeleton: stats.is_skeleton,
                    behavior_cd: 0.0,
                    charge_timer: 0.0,
                    charge_dir: [1.0, 0.0],
                    goblin_escape_timer: 0.0,
                    goblin_coin_timer: 0.0,
                    goblin_alerted: false,
                    skills: Vec::new(),
                    skill_cds: Vec::new(),
                });
            }
        }

        for (pos, amt) in goblin_gold_drops {
            let id = self.alloc_id();
            self.drops.push(GroundDrop {
                id,
                pos,
                kind: DropKind::Gold(amt),
                age: 0.0,
            });
        }
        self.sound_events.extend(goblin_sounds);
        for (msg, col) in goblin_toasts {
            self.push_toast(msg, col);
        }

        // Apply damage to hero
        for (raw, source) in hero_hits {
            let stats = self.hero.stats;
            let melee = (1. - stats.melee_reduction * 0.01).max(0.);
            let old_hp = self.hero.hp;
            self.apply_resisted_damage_to_hero(
                raw * melee
                    * source.multiplier(&stats)
                    * stats.resistance_multiplier(source.element),
            );
            if self.hero.hp < old_hp {
                self.retaliate(source.id, stats.retaliation_damage());
            }
        }

        self.monsters
            .retain(|m| m.state != AnimState::Death || m.death_timer > 0.0);
    }

    #[cfg(test)]
    fn apply_damage_to_hero(&mut self, raw: f32) {
        self.apply_resisted_damage_to_hero(raw * self.hero.stats.resistance_multiplier(None));
    }

    fn apply_resisted_damage_to_hero(&mut self, raw: f32) {
        if raw <= 0.0 || !self.hero.is_alive() || self.hero.invuln_timer > 0.0 {
            return;
        }
        self.hero.no_damage_timer = 0.0;
        let barb_mit = if self.hero.class == HeroClass::Barbarian {
            0.85
        } else {
            1.0
        };
        let blessed = if matches!(self.hero.shrine_buff, Some((ShrineKind::Blessed, _))) {
            1.35
        } else {
            1.0
        };
        let stand_alone = self
            .hero
            .stats
            .passives
            .stand_alone
            .map_or(1.0, |(base, per_minion)| {
                1.0 + (base - per_minion * self.summons.len() as f32).max(0.0)
            });
        let unwav_def = self
            .hero
            .stats
            .passives
            .still_ward
            .filter(|&(delay, _, _)| self.hero.still_time >= delay)
            .map_or(1.0, |(_, def, _)| 1.0 + def);
        // Same armor curve as DerivedStats::toughness. Keep fractional HP damage.
        let armor =
            ((self.hero.armor + self.hero.buff_armor_bonus) * blessed * stand_alone * unwav_def)
                .max(0.0);
        let mut dmg = raw * barb_mit * (120.0 / (120.0 + armor));
        if unwav_def > 1.0 {
            dmg /= unwav_def;
        }
        dmg *= 1.0 - self.hero.stats.damage_reduction.clamp(0.0, 90.0) * 0.01;
        if let Some(red) = self.hero.relentless_active() {
            dmg *= (1.0 - red).max(0.0);
        }
        if self.hero.cheat_death_buff_timer > 0.0 && self.hero.cheat_death_dr > 0.0 {
            dmg *= (1.0 - self.hero.cheat_death_dr).max(0.0);
        }
        if self.hero.stats.block_chance > 0.0
            && self.next_f32() < self.hero.stats.block_chance * 0.01
        {
            let gain = self.hero.stats.passives.wrath_on_block;
            if gain > 0. {
                self.hero.fury = (self.hero.fury + gain).min(self.hero.max_fury);
            }
            let heal = self.hero.stats.passives.heal_on_block;
            if heal > 0. && self.hero.is_alive() {
                self.hero.hp = (self.hero.hp + heal).min(self.hero.max_hp);
            }
            if let Some(block) = self.hero.stats.shield_block {
                let amount = block.min + self.next_f32() * block.delta;
                dmg = (dmg - amount).max(0.);
            } else {
                // Legacy equipment only recorded a bonus chance.
                dmg *= 0.5;
            }
        }
        if self.hero.shield_hp > 0.0 {
            let absorbed = self.hero.shield_hp.min(dmg);
            self.hero.shield_hp -= absorbed;
            dmg -= absorbed;
        }
        if dmg <= 0.0 {
            return;
        }
        self.hero.hp = (self.hero.hp - dmg).max(0.0);
        if let Some((thresh, frac)) = self.hero.stats.passives.blood_is_power {
            if self.hero.max_hp > 0. && thresh > 0. {
                self.hero.blood_loss_accum += dmg / self.hero.max_hp;
                while self.hero.blood_loss_accum >= thresh {
                    self.hero.blood_loss_accum -= thresh;
                    for i in 0..ACTIVE_SKILL_SLOTS {
                        if self.hero.skill_cds[i] > 0. && !self.hero.blood_cd_reduced[i] {
                            self.hero.skill_cds[i] *= (1. - frac).max(0.);
                            self.hero.blood_cd_reduced[i] = true;
                        }
                    }
                }
            }
        }
        // Convert only damage actually taken after mitigation and shields.
        // A lethal hit cannot be undone by the heal.
        if self.hero.hp > 0. && self.hero.stats.damage_to_life > 0. {
            let heal = dmg * (self.hero.stats.damage_to_life.min(100.) * 0.01);
            self.hero.hp = (self.hero.hp + heal).min(self.hero.max_hp);
        }
        self.hero.hit_flash = 0.14;
        self.hero.invuln_timer = 0.25;
        self.trigger_shake(0.95, 0.15);
        self.sound_events.push(SoundEvent::HeroHit);
        let p = self.hero.pos;
        let hvx = (self.next_f32() - 0.5) * 6.0;
        let hvy = (self.next_f32() - 0.5) * 6.0;
        self.popups.push(DamagePopup {
            pos: [p[0], p[1], p[2] + 8.5],
            vel: [hvx, hvy, 11.0],
            value: dmg.round().max(1.0) as i32,
            kind: PopupKind::HeroHit,
            color: None,
            age: 0.0,
            max_age: 0.75,
        });
        if self.hero.hp <= 0.0 {
            if self.hero.cheat_death_cd <= 0.0 {
                if let Some(spec) = self.hero.stats.passives.cheat_death {
                    use crate::passives::CheatDeathSpec;
                    match spec {
                        CheatDeathSpec::NearDeath {
                            restore_frac,
                            invuln,
                            icd,
                        } => {
                            self.hero.hp = (self.hero.max_hp * restore_frac).max(1.0);
                            self.hero.fury = (self.hero.max_fury * restore_frac)
                                .max(self.hero.fury)
                                .min(self.hero.max_fury);
                            self.hero.invuln_timer = self.hero.invuln_timer.max(invuln);
                            self.hero.root_timer = 0.0;
                            self.hero.cheat_death_cd = icd;
                        }
                        CheatDeathSpec::NervesOfSteel {
                            hp_frac,
                            dr,
                            dur,
                            icd,
                        } => {
                            self.hero.hp = (self.hero.max_hp * hp_frac).max(1.0);
                            self.hero.cheat_death_dr = dr;
                            self.hero.cheat_death_buff_timer = dur;
                            self.hero.root_timer = 0.0;
                            self.hero.cheat_death_cd = icd;
                        }
                        CheatDeathSpec::RestoreInvuln {
                            hp_frac,
                            invuln,
                            icd,
                        } => {
                            self.hero.hp = (self.hero.max_hp * hp_frac).max(1.0);
                            self.hero.invuln_timer = self.hero.invuln_timer.max(invuln);
                            self.hero.cheat_death_cd = icd;
                        }
                        CheatDeathSpec::ShieldShock {
                            shield_frac,
                            dur,
                            stun,
                            icd,
                        } => {
                            self.hero.hp = 1.0;
                            self.hero.shield_hp =
                                self.hero.shield_hp.max(self.hero.max_hp * shield_frac);
                            self.hero.buff_timer = self.hero.buff_timer.max(dur);
                            for m in &mut self.monsters {
                                if m.is_alive()
                                    && m.behavior != MonsterBehavior::Destructible
                                    && dist2_xy([p[0], p[1]], [m.pos[0], m.pos[1]]) <= 20.0 * 20.0
                                {
                                    m.stun_timer = m.stun_timer.max(stun);
                                }
                            }
                            self.hero.cheat_death_cd = icd;
                        }
                        CheatDeathSpec::FinalService {
                            per_minion_frac,
                            invuln,
                            icd,
                        } => {
                            let frac = (per_minion_frac * self.summons.len() as f32).min(1.0);
                            self.hero.hp = (self.hero.max_hp * frac).max(1.0);
                            self.hero.invuln_timer = self.hero.invuln_timer.max(invuln);
                            self.hero.cheat_death_cd = icd;
                        }
                        CheatDeathSpec::Indestructible {
                            dmg_bonus,
                            lok,
                            dur,
                            icd,
                        } => {
                            self.hero.hp = 1.0;
                            self.hero.invuln_timer = self.hero.invuln_timer.max(dur);
                            self.hero.cheat_death_dmg_bonus = dmg_bonus;
                            self.hero.cheat_death_lok = lok;
                            self.hero.cheat_death_buff_timer = dur;
                            self.hero.cheat_death_cd = icd;
                        }
                    }
                    self.spawn_ring(p, 1.5, 14.0, [1.0, 0.90, 0.36, 0.95], 0.45);
                    return;
                }
            }
            self.hero.set_state(AnimState::Death);
            self.spawn_ring(p, 1.5, 14.0, [0.95, 0.12, 0.12, 0.90], 0.55);
        }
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
                    if self.monsters[i].can_separate() {
                        slide_move(&self.nav, &mut self.monsters[i].pos, -nx, -ny, push, 1.0);
                    }
                    if self.monsters[j].can_separate() {
                        slide_move(&self.nav, &mut self.monsters[j].pos, nx, ny, push, 1.0);
                    }
                }
            }
            if self.hero.is_alive() && self.monsters[i].can_separate() {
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
    /// Headless boss fight: the hero closes in and attacks while the boss uses its skills.
    /// Returns `(telegraph kinds seen as a bitmask, boss killed, ticks)`. The hero is healed
    /// between rounds so the fight measures the boss's behaviour, not hero survival.
    pub fn run_boss_smoke(&mut self, max_ticks: u32) -> Result<(u8, bool, u32), String> {
        let Some(bi) = self.monsters.iter().position(|m| m.is_boss) else {
            return Err("boss smoke: no boss spawned".into());
        };
        let boss_id = self.monsters[bi].id;
        let mut kinds = 0u8;
        for tick in 0..max_ticks {
            let Some(b) = self.monsters.iter().find(|m| m.id == boss_id) else {
                return Ok((kinds, true, tick));
            };
            if !b.is_alive() {
                return Ok((kinds, true, tick));
            }
            if let Some(tg) = b.boss_telegraph {
                kinds |= 1 << tg.kind.min(7);
            }
            let bp = b.pos;
            let (dx, dy) = norm_xy(bp[0] - self.hero.pos[0], bp[1] - self.hero.pos[1]);
            let d = dist2_xy([bp[0], bp[1]], [self.hero.pos[0], self.hero.pos[1]]).sqrt();
            if tick % 90 == 0 {
                self.hero.full_heal();
            }
            self.step(CombatInput {
                move_x: if d > HERO_CLEAVE_RANGE * 0.8 { dx } else { 0.0 },
                move_y: if d > HERO_CLEAVE_RANGE * 0.8 { dy } else { 0.0 },
                cleave_pressed: d <= HERO_CLEAVE_RANGE && tick % 4 == 0,
                cleave_held: d <= HERO_CLEAVE_RANGE,
                whirlwind_held: d <= HERO_WW_RANGE && self.hero.fury >= 30.0,
                dash_pressed: false,
                skill3_pressed: false,
                skill4_pressed: tick % 120 == 10,
                skill5_pressed: tick % 120 == 70,
                dodge_dir: [0.0, 0.0],
                potion_pressed: false,
                pickup_pressed: false,
                dt: 1.0 / 30.0,
            });
        }
        Ok((kinds, false, max_ticks))
    }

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
                    skill3_pressed: false,
                    skill4_pressed: tick == 10,
                    skill5_pressed: tick == 20,
                    dodge_dir: [0.0, 0.0],
                    potion_pressed: self.hero.hp < self.hero.max_hp * 0.6,
                    pickup_pressed: false,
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

    /// Headless end-to-end M2b loot/equipment/blacksmith/vendor/save-load smoke test.
    pub fn run_loot_smoke(&mut self, table: &[MonsterStats]) -> Result<LootSmokeReport, String> {
        let dps_before = self.hero.stats.dps;
        let gold_before = self.hero.inventory.gold;
        self.spawn_wave(table, 8);
        // Use an elite encounter to exercise real death-triggered catalog rolls.
        for m in &mut self.monsters {
            m.is_elite = true;
        }
        let (_, kills, _) = self.run_combat_smoke(table)?;
        if kills == 0 {
            return Err("loot smoke killed 0 monsters".into());
        }
        if self.drops.iter().any(|d| matches!(&d.kind, DropKind::Item(it) if !self.item_templates.iter().any(|t| t.usable && t.id == it.template_id && t.req_level <= self.hero.level as u16))) {
            return Err("combat produced an item outside the eligible catalog".into());
        }
        let drops_seen = self.drops.len();
        let mut picked = 0usize;
        while self.try_pickup_nearest_item(300.0) {
            picked += 1;
        }
        if picked == 0 {
            return Err("loot smoke picked up 0 items".into());
        }
        // Equip best weapon & best armor in bag.
        let mut equipped_count = 0usize;
        for _ in 0..self.hero.inventory.bag.len() {
            if let Some((bi, _)) = self
                .hero
                .inventory
                .bag
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.power_score().total_cmp(&b.1.power_score()))
            {
                let item = &self.hero.inventory.bag[bi];
                let better = self
                    .hero
                    .inventory
                    .equipped_at(item.slot)
                    .is_none_or(|cur| item.power_score() > cur.power_score() + 0.1);
                if better
                    && self
                        .hero
                        .inventory
                        .equip_from_bag_at_level(bi, self.hero.level)
                        .is_some()
                {
                    equipped_count += 1;
                } else {
                    break;
                }
            }
        }
        self.hero.recompute_stats(&self.exp_table);
        let dps_after = self.hero.stats.dps;
        // Armor-only rolls can leave DPS unchanged. Check the actual equipment
        // and recomputed attributes rather than fabricating a weapon upgrade.
        if equipped_count == 0
            || !dps_after.is_finite()
            || dps_after <= 0.0
            || self.hero.inventory.equipped.iter().flatten().any(|it| {
                !self
                    .item_templates
                    .iter()
                    .any(|t| t.id == it.template_id && t.usable)
            })
        {
            return Err("loot smoke did not equip valid catalog gear".into());
        }

        // Test vendor buy + sell + salvage + craft.
        let mut rng = 0xCAFE_BABEu64;
        let stock = self.drop_policy.roll_vendor_stock(
            &mut rng,
            self.hero.level,
            &self.item_templates,
            &self.affix_defs,
        );
        let offer = stock.first().ok_or("no unlocked merchant offer")?;
        let need_gold = offer.buy_value().saturating_add(300);
        self.hero.inventory.gold = self.hero.inventory.gold.saturating_add(need_gold);
        self.hero
            .inventory
            .buy_item(offer)
            .map_err(|e| format!("vendor buy failed: {e}"))?;
        let (salvaged, _) = self
            .hero
            .inventory
            .salvage_bulk_with_policy(&self.drop_policy);
        if !self.hero.inventory.bag.is_empty() {
            self.hero
                .inventory
                .salvage_with_policy(0, &self.drop_policy);
        }
        // Craft the first data recipe of the hero's level, granting its exact cost.
        let recipe = self
            .craft_recipes
            .iter()
            .filter(|r| {
                r.artisan == 0
                    && r.equipment_cost.is_empty()
                    && self
                        .item_templates
                        .iter()
                        .any(|t| t.id == r.result && t.usable)
            })
            .min_by_key(|r| (r.level, r.gold_cost))
            .cloned()
            .ok_or_else(|| "no artisan recipes from data".to_string())?;
        let m = &mut self.hero.inventory.materials;
        m.reusable_parts += recipe.parts_cost;
        m.arcane_dust += recipe.dust_cost;
        m.veiled_crystal += recipe.crystal_cost;
        m.forgotten_soul += recipe.soul_cost;
        m.deaths_breath += recipe.breath_cost;
        for (id, n) in &recipe.gem_cost {
            self.hero.inventory.add_gems(id, *n);
        }
        self.hero.inventory.gold = self.hero.inventory.gold.saturating_add(recipe.gold_cost);
        let crafted = self
            .hero
            .inventory
            .craft(
                &recipe,
                self.hero.level.max(u32::from(recipe.level)).max(
                    self.item_templates
                        .iter()
                        .find(|t| t.id == recipe.result)
                        .map_or(0, |t| u32::from(t.req_level)),
                ),
                &self.item_templates,
                &self.affix_defs,
                &mut rng,
            )
            .map_err(|e| format!("blacksmith craft `{}` failed: {e}", recipe.id))?;
        let _ = self
            .hero
            .inventory
            .sell_from_bag(self.hero.inventory.bag.len() - 1);

        // Data affixes: every rolled magic+ item carries affixes from the data table.
        if (recipe.random_affixes > 0 || !recipe.fixed_affixes.is_empty())
            && crafted.affixes.is_empty()
        {
            return Err("crafted item rolled no data affixes".into());
        }

        // Jeweler: combine gems by the first data recipe, then socket the result.
        let mut jeweler = String::new();
        if let Some(rc) = self.gem_recipes.first().cloned() {
            self.hero.inventory.add_gems(&rc.from, rc.count);
            self.hero.inventory.materials.deaths_breath += rc.breath_cost;
            self.hero.inventory.gold = self.hero.inventory.gold.saturating_add(rc.gold);
            self.hero
                .inventory
                .combine_gems_at_level(&rc, self.hero.level.max(u32::from(rc.level)), rc.level)
                .map_err(|e| format!("jeweler combine `{}` failed: {e}", rc.id))?;
            let slot = EquipSlot::ALL
                .into_iter()
                .find(|s| self.hero.inventory.equipped_at(*s).is_some())
                .ok_or_else(|| "nothing equipped to socket".to_string())?;
            if let Some(Some(it)) = self.hero.inventory.equipped.get_mut(slot as usize) {
                it.affixes.push(crate::items::ItemAffix {
                    power_sno: -1,
                    kind: crate::items::AffixKind::Sockets,
                    value: 1.0,
                });
            }

            let gem = self
                .hero
                .inventory
                .socket_best_gem(slot, &self.gem_defs, &self.item_templates)
                .map_err(|e| format!("jeweler socket failed: {e}"))?;
            jeweler = format!("{} → {gem}", rc.id);
        }

        // Save/load JSON roundtrip.
        let save = SaveData {
            version: SAVE_FORMAT_VERSION,
            hero_class: self.hero.class.id().into(),
            area_id: self.area_id.clone(),
            level: self.hero.level,
            xp: self.hero.xp,
            kills: self.hero.kills,
            muted: false,
            inventory: self.hero.inventory.clone(),
            completed_quests: Vec::new(),
            quest_checkpoint: None,
            skill_snos: Vec::new(),
            skill_runes: Vec::new(),
            passive_snos: Some(self.hero.equipped_passives.clone()),
        };
        let json = save.to_json();
        let loaded = SaveData::from_json(&json)?;
        if loaded != save || loaded.to_json() != json {
            return Err("save JSON canonical roundtrip mismatch".into());
        }
        let sound_events = self.drain_sound_events().len();
        Ok(LootSmokeReport {
            kills,
            drops_seen,
            picked,
            equipped_count,
            salvaged,
            crafted_name: format!(
                "{} [{}]",
                crafted.display_name(),
                crafted
                    .affixes
                    .iter()
                    .map(|a| a.kind.format_zh(a.value))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            crafted_recipe: recipe.id.clone(),
            jeweler,
            dps_before,
            dps_after,
            gold_gained: self.hero.inventory.gold.saturating_sub(gold_before),
            save_bytes: json.len(),
            sound_events,
        })
    }

    /// Headless M3 smoke test: cycle through all 7 hero classes, trigger every skill slot,
    /// and verify projectiles, ground hazards, summons, CC/buffs, elite affixes, and NavMesh bounds.
    pub fn run_skills_smoke(
        &mut self,
        table: &[MonsterStats],
        power_names: &HashMap<i32, String>,
    ) -> Result<Vec<ClassSmokeRow>, String> {
        let spawn = self.hero.pos;
        let mut rows = Vec::with_capacity(HeroClass::ALL.len());
        let mut total_proj = 0usize;
        let mut total_haz = 0usize;
        let mut total_sum = 0usize;
        let mut elites_with_affix = 0usize;

        for cls in HeroClass::ALL {
            self.hero.respawn(spawn);
            self.hero.kills = 0;
            self.hero
                .set_class(cls, power_names, &self.exp_table.clone());
            self.projectiles.clear();
            self.volley_hits.clear();
            self.hazards.clear();
            self.summons.clear();
            self.drops.clear();
            self.spawn_wave(table, 10);
            elites_with_affix += self
                .monsters
                .iter()
                .filter(|m| m.is_elite && !m.affixes.is_empty())
                .count();

            let pref = cls.preferred_combat_range();
            let mut max_dmg = 0.0f32;
            let mut peak_proj = 0usize;
            let mut peak_haz = 0usize;
            let mut peak_sum = 0usize;

            for tick in 0..180u32 {
                let inp = if let Some(ti) = self.nearest_alive_monster(self.hero.pos, 300.0) {
                    let mp = self.monsters[ti].pos;
                    let dx = mp[0] - self.hero.pos[0];
                    let dy = mp[1] - self.hero.pos[1];
                    let d = (dx * dx + dy * dy).sqrt();
                    CombatInput {
                        move_x: if d > pref * 0.72 { dx } else { 0.0 },
                        move_y: if d > pref * 0.72 { dy } else { 0.0 },
                        cleave_pressed: d <= pref + 6.0 && tick.is_multiple_of(5),
                        cleave_held: d <= pref + 6.0,
                        whirlwind_held: d <= pref + 4.0 && tick % 24 < 12,
                        dash_pressed: tick == 8 || tick == 96,
                        skill3_pressed: tick == 14 || tick == 110,
                        skill4_pressed: tick == 20,
                        skill5_pressed: tick == 26,
                        dodge_dir: [0.0, 0.0],
                        potion_pressed: self.hero.hp < self.hero.max_hp * 0.65,
                        pickup_pressed: false,
                        dt: 1.0 / 30.0,
                    }
                } else {
                    CombatInput {
                        dt: 1.0 / 30.0,
                        ..Default::default()
                    }
                };
                self.step(inp);
                if !self.nav.is_walkable(self.hero.pos[0], self.hero.pos[1]) {
                    return Err(format!("{} escaped NavMesh during skills smoke", cls.id()));
                }
                peak_proj = peak_proj.max(self.projectiles.len());
                peak_haz = peak_haz.max(self.hazards.len());
                peak_sum = peak_sum.max(self.summons.len());
                for m in &self.monsters {
                    max_dmg = max_dmg.max(m.max_hp - m.hp);
                }
            }
            if self.hero.kills == 0 && max_dmg <= 0.0 {
                return Err(format!("{} dealt 0 damage in skills smoke", cls.id()));
            }
            total_proj += peak_proj;
            total_haz += peak_haz;
            total_sum += peak_sum;
            rows.push(ClassSmokeRow {
                class: cls,
                kills: self.hero.kills,
                max_dmg,
                peak_proj,
                peak_haz,
                peak_sum,
            });
        }

        if total_proj == 0 || total_haz == 0 || total_sum == 0 {
            return Err(format!(
                "missing skill primitive coverage (proj={total_proj}, haz={total_haz}, sum={total_sum})"
            ));
        }
        if elites_with_affix == 0 {
            return Err("no elite monster rolled affixes".into());
        }
        Ok(rows)
    }

    /// Headless M8 smoke test: exercises every catalog active skill across all 7 classes,
    /// cycles all 5 runes (`0..=5`), verifies weapon-DPS damage scaling and zero panics/NaNs.
    pub fn run_all_skills_smoke(
        &mut self,
        pools: &[(HeroClass, Vec<SkillSpec>, Vec<PassiveSpec>)],
        table: &[MonsterStats],
    ) -> Result<(usize, usize, usize, f32), String> {
        let spawn = self.hero.pos;
        let exp_copy = self.exp_table.clone();
        let mut skills_tested = 0usize;
        let mut passives_seen = 0usize;
        let mut rune_swaps = 0usize;
        let mut max_dmg = 0.0f32;
        let empty = HashMap::new();

        for (cls, actives, passives) in pools {
            if actives.is_empty() {
                return Err(format!("empty skill pool for {}", cls.id()));
            }
            self.hero.respawn(spawn);
            self.hero.set_class(*cls, &empty, &exp_copy);
            self.hero.set_skill_pools(actives.clone(), passives.clone());
            passives_seen += passives.len();
            if let Some(p0) = passives.first() {
                let _ = self.hero.toggle_passive(p0.power_sno);
                self.hero.recompute_stats(&exp_copy);
            }
            // Verify damage scales upward when weapon DPS increases.
            let sample = &actives[0];
            let m0 = self
                .hero
                .skill_damage_mult(sample, 0, sample.effect.base_dmg_mult());
            let m5 = self
                .hero
                .skill_damage_mult(sample, 5, sample.effect.base_dmg_mult());
            // An explicit rune may change only the element, or trade damage
            // for another effect. Verify its actual coefficient separately.
            let legacy = sample.weapon_hit(0).is_none() && sample.weapon_hit(5).is_none();
            if !m0.is_finite() || !m5.is_finite() || m0 <= 0.0 || m5 <= 0. || (legacy && m5 <= m0) {
                return Err(format!(
                    "invalid rune multiplier scaling for {}: {m0} -> {m5}",
                    cls.id()
                ));
            }
            let d_low = self.hero_effective_damage() * m0;
            self.hero.damage_base *= 2.0;
            let d_high = self.hero_effective_damage() * m0;
            if d_high <= d_low * 1.5 {
                return Err(format!(
                    "damage did not scale with weapon DPS for {}",
                    cls.id()
                ));
            }
            self.hero.recompute_stats(&exp_copy);

            for (idx, spec) in actives.iter().enumerate() {
                for rune in 0..=5 {
                    if let Some(hit) = spec.weapon_hit(rune) {
                        let actual =
                            self.hero
                                .skill_damage_mult(spec, rune, spec.effect.base_dmg_mult());
                        let expected = hit.coefficient
                            * self.hero.stats.damage_multiplier(false, spec.element(rune))
                            * (1. + self.hero.bonuses(spec).damage_pct * 0.01).max(0.);
                        if !actual.is_finite() || (actual - expected).abs() > 1e-4 {
                            return Err(format!(
                                "wrong hit coefficient for {} rune {rune}",
                                spec.power_sno
                            ));
                        }
                    }
                }
                self.spawn_wave(table, 3);
                // Place the first target directly in front of the hero so every primitive lands.
                if let Some(m) = self.monsters.first_mut() {
                    m.pos = [spawn[0] + 6.0, spawn[1], spawn[2]];
                    m.hp = 5000.0;
                    m.max_hp = 5000.0;
                }
                self.hero.pos = spawn;
                self.hero.yaw = 0.0;
                self.hero.fury = self.hero.max_fury;
                self.hero.skill_cds = [0.0; ACTIVE_SKILL_SLOTS];
                self.hero.skills[1] = spec.clone();
                let rune = (idx % 6) as u8;
                self.hero.skill_runes[1] = rune;
                rune_swaps += 1;
                let _ = self.fire_skill_effect(spec, rune, None);
                for _ in 0..4 {
                    self.step(CombatInput {
                        dt: 1.0 / 20.0,
                        ..Default::default()
                    });
                }
                if let Some(m) = self.monsters.first() {
                    let dealt = (m.max_hp - m.hp).max(0.0);
                    if !dealt.is_finite() {
                        return Err(format!("NaN damage from {}", spec.name));
                    }
                    max_dmg = max_dmg.max(dealt);
                }
                if !self.hero.pos[0].is_finite() || !self.hero.pos[1].is_finite() {
                    return Err(format!("NaN hero pos after {}", spec.name));
                }
                skills_tested += 1;
            }
        }
        Ok((skills_tested, passives_seen, rune_swaps, max_dmg))
    }

    /// Headless M8 smoke test: smash destructible props, open a chest, activate a shrine,
    /// and exercise all 8 monster behaviors (including ranged projectiles, charger, exploder, shield).
    pub fn run_props_and_behaviors_smoke(
        &mut self,
        table: &[MonsterStats],
    ) -> Result<(u32, u32, u32, usize), String> {
        let spawn = self.hero.pos;
        self.hero.respawn(spawn);
        self.interact_props.clear();
        self.props_broken = 0;
        self.chests_opened = 0;
        self.shrines_used = 0;
        let tpls = vec![
            (0u8, 0u8, "木桶".to_string(), -1),
            (1u8, 1u8, "华丽宝箱".to_string(), -1),
            (2u8, 1u8, "狂乱圣坛".to_string(), -1),
        ];
        self.spawn_interact_props(&tpls, 42, false, false);
        // Move near each kind to deterministically trigger smash / chest / shrine.
        let coords: Vec<([f32; 3], u8)> = self
            .interact_props
            .iter()
            .map(|p| {
                let k = match p.kind {
                    WorldPropKind::Destructible { .. } => 0,
                    WorldPropKind::Chest { .. } => 1,
                    WorldPropKind::Shrine(_) => 2,
                };
                (p.pos, k)
            })
            .collect();
        for (pos, k) in coords {
            self.hero.pos = pos;
            if k == 0 {
                self.damage_props_in_radius(pos, 6.0);
            } else {
                self.try_interact_nearest_prop(8.0);
            }
        }
        if self.props_broken == 0 || self.chests_opened == 0 || self.shrines_used == 0 {
            return Err(format!(
                "interact prop smoke failed (broken={}, chests={}, shrines={})",
                self.props_broken, self.chests_opened, self.shrines_used
            ));
        }

        // Spawn 8 monsters covering every MonsterBehavior tag and step 60 ticks.
        self.hero.pos = spawn;
        self.hero.invuln_timer = 10.0;
        self.monsters.clear();
        self.enemy_projectiles.clear();
        let behaviors = [
            MonsterBehavior::Melee,
            MonsterBehavior::Ranged,
            MonsterBehavior::Summoner,
            MonsterBehavior::Charger,
            MonsterBehavior::Exploder,
            MonsterBehavior::Resurrector,
            MonsterBehavior::Burrower,
            MonsterBehavior::Shielded,
        ];
        let base_st = table.first().copied().unwrap_or(MonsterStats {
            max_hp: 100.0,
            damage: 12.0,
            move_speed: 14.0,
            radius: 2.0,
            aggro_range: 60.0,
            attack_range: 8.0,
            xp: 30,
            ..Default::default()
        });
        for (i, bh) in behaviors.into_iter().enumerate() {
            let ang = (i as f32) * std::f32::consts::TAU / 8.0;
            let dist = if bh == MonsterBehavior::Exploder {
                5.0
            } else {
                18.0
            };
            let px = spawn[0] + ang.cos() * dist;
            let py = spawn[1] + ang.sin() * dist;
            let pz = self.nav.sample(px, py).map_or(spawn[2], |s| s.height);
            let id = self.alloc_id();
            self.monsters.push(MonsterSim {
                id,
                kind_idx: i % table.len().max(1),
                is_elite: false,
                is_boss: false,
                boss_id: None,
                boss_name: None,
                boss_phase: 1,
                boss_scale: 1.0,
                boss_special_cd: 0.0,
                boss_telegraph: None,
                pos: [px, py, pz],
                yaw: ang + std::f32::consts::PI,
                home_pos: [px, py, pz],
                site_key: None,
                hp: base_st.max_hp,
                max_hp: base_st.max_hp,
                radius: 2.0,
                aggro_range: 60.0,
                attack_range: if bh == MonsterBehavior::Ranged {
                    32.0
                } else {
                    8.0
                },
                move_speed: 14.0,
                damage: 12.0,
                xp: 30,
                state: AnimState::Run,
                state_time: 0.0,
                attack_cd: 0.2,
                attack_hit_done: false,
                hit_flash: 0.0,
                death_timer: 0.0,
                anim_offset: 0.0,
                affixes: Vec::new(),
                affix_cd: 0.0,
                shield_timer: 0.0,
                stun_timer: 0.0,
                freeze_timer: 0.0,
                slow_timer: 0.0,
                slow_frac: 0.0,
                fear_timer: 0.0,
                blind_timer: 0.0,
                chill_timer: 0.0,
                immobilize_timer: 0.0,
                weaken_timer: 0.0,
                weaken_frac: 0.0,
                conflag_timer: 0.0,
                conflag_crit: 0.0,
                rigor_timer: 0.0,
                rigor_frac: 0.0,
                exposure_timers: [0.0; 4],
                exposure_bonus: 0.0,
                behavior: bh,
                monster_type: None,
                is_skeleton: false,
                behavior_cd: 0.05,
                charge_timer: 0.0,
                charge_dir: [1.0, 0.0],
                goblin_escape_timer: 18.0,
                goblin_coin_timer: 0.85,
                goblin_alerted: false,
                skills: Vec::new(),
                skill_cds: Vec::new(),
            });
        }
        let mut peak_eproj = 0usize;
        let mut saw_shield = false;
        for _ in 0..45 {
            self.hero.invuln_timer = 10.0;
            self.step(CombatInput {
                dt: 1.0 / 20.0,
                ..Default::default()
            });
            peak_eproj = peak_eproj.max(self.enemy_projectiles.len());
            saw_shield |= self.monsters.iter().any(|m| m.shield_timer > 0.0);
        }
        if peak_eproj == 0 || !saw_shield {
            return Err(format!(
                "monster behavior smoke missed ranged/shield (eproj={peak_eproj}, shield={saw_shield})"
            ));
        }
        Ok((
            self.props_broken,
            self.chests_opened,
            self.shrines_used,
            peak_eproj,
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ClassSmokeRow {
    pub class: HeroClass,
    pub kills: u32,
    pub max_dmg: f32,
    pub peak_proj: usize,
    pub peak_haz: usize,
    pub peak_sum: usize,
}

#[derive(Clone, Debug)]
pub struct LootSmokeReport {
    pub kills: u32,
    pub drops_seen: usize,
    pub picked: usize,
    pub equipped_count: usize,
    pub salvaged: usize,
    pub crafted_name: String,
    pub crafted_recipe: String,
    /// `<combine recipe> → <socketed gem>` (empty when the pack has no gems).
    pub jeweler: String,
    pub dps_before: f32,
    pub dps_after: f32,
    pub gold_gained: u32,
    pub save_bytes: usize,
    pub sound_events: usize,
}

/// Level-up XP threshold backed by `ExperienceTable` (with gentle early pacing for Lv.1-5).
pub fn xp_for_level(level: u32, exp_table: &[u32]) -> u32 {
    let idx = level.saturating_sub(1) as usize;
    if let Some(&raw) = exp_table.get(idx) {
        if raw > 0 {
            return raw.max(140);
        }
    }
    let mut need = 140.0f32;
    for _ in 1..level {
        need *= 1.45;
    }
    need.round() as u32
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
mod damage_tests {
    use super::*;
    use crate::skills::CastValues;
    use crate::NavTile;
    use opend3_formats::scene::{NavGridSquare, NAV_FLAG_ALLOW_WALK};

    fn encounter() -> CombatWorld {
        let mut nav = NavWorld::default();
        nav.push_tile(NavTile {
            origin_x: 0.0,
            origin_y: 0.0,
            squares_x: 48,
            squares_y: 48,
            squares: vec![
                NavGridSquare {
                    height: 0.0,
                    flags: NAV_FLAG_ALLOW_WALK
                };
                48 * 48
            ],
        });
        let mut w = CombatWorld::new(nav, "test".into(), [50., 50., 0.], None);
        w.hero.class = HeroClass::Wizard;
        w.hero.armor = 0.0;
        w.spawn_wave(
            &[MonsterStats {
                damage: 100.,
                max_hp: 1000.,
                radius: 1.,
                aggro_range: 50.,
                ..Default::default()
            }],
            1,
        );
        let m = &mut w.monsters[0];
        m.pos = [55., 50., 0.];
        m.state = AnimState::Run;
        m.behavior_cd = 0.;
        m.affix_cd = 0.;
        w
    }

    fn equip_effects(w: &mut CombatWorld, slot: EquipSlot, effects: &[(i32, f32)]) {
        use crate::items::{roll_item_for_slot, AffixModifier, ItemAffix};
        let mut item = roll_item_for_slot(
            &mut 1,
            1 + slot as u64,
            1,
            slot,
            ItemRarity::Common,
            &[],
            &[],
        );
        item.affixes = effects
            .iter()
            .map(|&(attr, value)| ItemAffix {
                kind: AffixModifier::kind_for(attr, -1).unwrap(),
                value,
                power_sno: -1,
            })
            .collect();
        w.hero.inventory.equipped[slot as usize] = Some(item);
    }

    #[test]
    fn catalog_limits_follow_the_class_and_do_not_refill_spent_resource() {
        let mut hero = HeroSim::new([0.; 3]);
        let limits = [180., f32::NAN, 0., 600., -5., f32::INFINITY, 80.];
        hero.set_resource_limits(limits);
        assert_eq!(
            (hero.max_fury, hero.fury),
            (180., HeroClass::Barbarian.resource_start())
        );
        let names = HashMap::new();
        for class in [
            HeroClass::DemonHunter,
            HeroClass::Wizard,
            HeroClass::Monk,
            HeroClass::Crusader,
        ] {
            hero.set_class(class, &names, &[]);
            assert_eq!(
                (hero.max_fury, hero.fury),
                (class.resource_max(), class.resource_start())
            );
        }
        hero.set_class(HeroClass::Necromancer, &names, &[]);
        assert_eq!((hero.max_fury, hero.fury), (80., 80.));
        hero.set_class(HeroClass::WitchDoctor, &names, &[]);
        assert_eq!((hero.max_fury, hero.fury), (600., 600.));
        hero.fury = 37.;
        hero.hp = 20.;
        hero.set_resource_limits(limits);
        hero.recompute_stats(&[]);
        assert_eq!((hero.fury, hero.hp), (37., 20.));
        hero.respawn([0.; 3]);
        assert_eq!((hero.max_fury, hero.fury), (600., 600.));
        hero.set_resource_limits([0.; 7]);
        assert_eq!(hero.fury, hero.class.resource_max());
        hero.set_resource_limits(limits);
        assert_eq!((hero.max_fury, hero.fury), (600., 600.));
        hero.stats.resources[0].max = 10.;
        hero.set_resource_limits(limits);
        assert_eq!((hero.max_fury, hero.fury), (610., 600.));
    }

    #[test]
    fn discipline_is_charged_instead_of_hatred_for_both_input_paths() {
        let mut w = encounter();
        w.monsters.clear();
        let class = HeroClass::DemonHunter;
        w.hero.set_class(class, &HashMap::new(), &[]);
        let skill = w.hero.skills[2].clone();
        let rules = Discipline {
            hatred_regen: 4.,
            base_max: 30.,
            regen: 1.,
            powers: [skill.power_sno].into_iter().collect(),
        };
        w.hero.set_discipline(Some(rules.clone()));
        assert_eq!(w.hero.discipline, 30.);
        let main = w.hero.max_fury;
        w.hero.stats.resources[6].max = 4.;
        w.hero.refresh_resource_limit();
        assert_eq!(w.hero.discipline_max(), 34.);
        assert_eq!(w.hero.max_fury, main);
        for slot in [0, 2] {
            w.hero.skills[slot] = skill.clone();
            w.hero.skills[slot].casts[4].cost = Some(8.);
            w.hero.skill_runes[slot] = 4;
            w.hero.stats.resource_cost_reduction = 25.;
            w.hero.fury = main;
            w.hero.discipline = 5.9;
            assert!(w.begin_cast(slot).is_none());
            assert_eq!(w.hero.discipline, 5.9);
            assert_eq!(w.hero.skill_cds[slot], 0.);
            w.hero.fury = 0.;
            w.hero.discipline = 7.;
            assert!(w.begin_cast(slot).is_some());
            assert_eq!((w.hero.fury, w.hero.discipline), (0., 1.));
            w.hero.set_discipline(Some(rules.clone()));
            assert_eq!(w.hero.discipline, 1.);
        }
        for _ in 0..30 {
            w.step(CombatInput {
                dt: 1. / 30.,
                ..Default::default()
            });
        }
        assert!((w.hero.discipline - 2.).abs() < 0.001);
        assert!((w.hero.fury - 4.).abs() < 0.001);
        w.hero.stats.resources[6].regen = 2.;
        for _ in 0..30 {
            w.step(CombatInput {
                dt: 1. / 30.,
                ..Default::default()
            });
        }
        assert!((w.hero.discipline - 5.).abs() < 0.001);
        w.hero.stats.resources[6].regen = 0.;
        w.hero.discipline = 34.;
        w.hero.stats.resources[6].max = 0.;
        w.hero.refresh_resource_limit();
        assert_eq!(w.hero.discipline, 30.);
        w.hero.set_class(HeroClass::Wizard, &HashMap::new(), &[]);
        assert_eq!(w.hero.discipline_max(), 0.);
        assert!(!w.hero.uses_discipline(&skill));
    }

    #[test]
    fn rune_cost_and_cooldown_use_the_same_discounts_for_primary_and_instant_casts() {
        use crate::items::AffixKind;
        for slot in [0, 2] {
            let mut w = encounter();
            equip_effects(&mut w, EquipSlot::Boots, &[(740, 25.), (210, 20.)]);
            let gear = w.hero.inventory.equipped[EquipSlot::Boots as usize]
                .as_mut()
                .unwrap();
            for (kind, value) in [
                (AffixKind::PowerResourceReduction, 4.),
                (AffixKind::PowerCooldownReduction, 2.),
            ] {
                gear.affixes.push(ItemAffix {
                    kind,
                    value,
                    power_sno: 42,
                });
            }
            w.hero.recompute_stats(&[]);
            let mut skill = w.hero.skills[0].clone();
            skill.power_sno = 42;
            skill.resource_delta = 30.;
            skill.cooldown = 50.;
            skill.casts[3] = CastValues {
                cost: Some(20.),
                cooldown: Some(12.),
                first_hit: None,
            };
            w.hero.skills[slot] = skill;
            w.hero.skill_runes[slot] = 3;
            let cast = |w: &mut CombatWorld| {
                if slot == 0 {
                    w.start_primary(false, 0., 0.)
                } else {
                    w.try_cast_instant_skill(slot, false, 0., 0.)
                }
            };
            // (20 - 4) * .75 resource and (12 - 2) * .8 seconds, with no second rune multiplier.
            w.hero.fury = 11.;
            assert!(!w.hero.is_skill_ready(slot));
            assert!(!cast(&mut w));
            assert_eq!((w.hero.fury, w.hero.skill_cds[slot]), (11., 0.));
            assert_eq!(w.hero.state, AnimState::Idle);
            w.hero.fury = 12.;
            assert!(w.hero.is_skill_ready(slot));
            assert!(cast(&mut w));
            assert_eq!(
                (
                    w.hero.fury,
                    w.hero.skill_cds[slot],
                    w.hero.skill_cd_max[slot]
                ),
                (0., 8., 8.)
            );
            if slot == 0 {
                w.execute_primary_hit();
            } else {
                assert_eq!(w.hero.dash_cd, 8.);
            }
            assert_eq!(w.hero.fury, 0.);
            w.hero.fury = 40.;
            assert!(!w.hero.is_skill_ready(slot));
            assert!(!cast(&mut w));
            assert_eq!(w.hero.fury, 40.);
        }
    }

    fn generator_world(class: HeroClass, projectile: bool, on_hit: bool) -> CombatWorld {
        let mut w = encounter();
        w.hero.set_class(class, &HashMap::new(), &[]);
        let mut s = w.hero.skills[0].clone();
        s.power_sno = 501;
        s.resource_delta = -50.;
        s.resource_per_sec = 0.;
        s.cooldown = 2.;
        s.effect = if projectile {
            SkillEffect::Projectile {
                count: 3,
                spread_rad: 0.,
                speed: 20.,
                range: 30.,
                dmg_mult: 1.,
                radius: 0.5,
                pierce: true,
                homing: false,
            }
        } else {
            SkillEffect::MeleeCone {
                range: 10.,
                half_cos: 0.,
                dmg_mult: 1.,
                knockback: 0.,
            }
        };
        assert_eq!(s.primary_gains, [None; 6]);
        s.primary_gains = std::array::from_fn(|i| {
            Some(PrimaryGain {
                amount: 6. + i as f32,
                on_hit,
            })
        });
        for i in [0, 3] {
            w.hero.skills[i] = s.clone();
        }
        w.hero.fury = 0.;
        w
    }

    fn cast_generator(w: &mut CombatWorld, slot: usize, rune: u8) {
        w.hero.skill_runes[slot] = rune;
        if slot == 0 {
            assert!(w.start_primary(false, 0., 0.));
            w.hero.skill_runes[slot] = 0;
            w.execute_primary_hit();
            w.execute_primary_hit();
        } else {
            assert!(w.try_cast_instant_skill(slot, false, 0., 0.));
        }
    }

    #[test]
    fn generators_use_the_cast_variant_and_pay_once_even_on_a_miss() {
        for slot in [0, 3] {
            for rune in 0..=5 {
                for (class, projectile) in [
                    (HeroClass::DemonHunter, true),
                    (HeroClass::Crusader, true),
                    (HeroClass::Crusader, false),
                ] {
                    let mut w = generator_world(class, projectile, false);
                    w.monsters.clear();
                    w.hero.stats.resource_cost_reduction = 75.;
                    w.hero.skills[slot].casts[rune as usize].cost = Some(0.);
                    cast_generator(&mut w, slot, rune);
                    assert_eq!(w.hero.fury, 6. + rune as f32);
                    assert!(w.begin_cast(slot).is_none());
                    w.step_projectiles(2.);
                    assert_eq!(w.hero.fury, 6. + rune as f32);
                }
            }
        }
    }

    #[test]
    fn primary_melee_credits_only_the_first_live_enemy() {
        for slot in [0, 3] {
            let mut w = generator_world(HeroClass::Crusader, false, true);
            let target = w.monsters[0].clone();
            w.monsters[0].behavior = MonsterBehavior::Destructible;
            let mut dead = target.clone();
            dead.id = w.alloc_id();
            dead.hp = 0.;
            w.monsters.push(dead);
            assert!(w.add_quest_prop("test", [55., 50., 0.], 99));
            cast_generator(&mut w, slot, 1);
            assert_eq!(w.hero.fury, 0.);
            for _ in 0..3 {
                let mut m = target.clone();
                m.id = w.alloc_id();
                w.monsters.push(m);
            }
            w.hero.skill_cds[slot] = 0.;
            cast_generator(&mut w, slot, 2);
            assert_eq!(w.hero.fury, 8.);
            assert!(w.monsters[2..].iter().all(|m| m.hp < m.max_hp));
        }
    }

    #[test]
    fn penetrating_volleys_share_contact_but_independent_casts_do_not() {
        let mut w = generator_world(HeroClass::Crusader, true, true);
        let mut far = w.monsters[0].clone();
        far.id = w.alloc_id();
        far.pos[0] = 65.;
        w.monsters.push(far);
        cast_generator(&mut w, 0, 1);
        cast_generator(&mut w, 3, 5);
        assert_eq!(w.hero.fury, 0.);
        assert_eq!(w.projectiles.len(), 6);
        w.hero.skills[0].primary_gains = [None; 6];
        w.hero.skills[3].primary_gains = [None; 6];
        w.step_projectiles(0.1);
        assert!(w.monsters[0].hp < w.monsters[0].max_hp);
        assert_eq!(w.hero.fury, 7. + 11.);
        w.step_projectiles(0.5);
        assert!(w.monsters[1].hp < w.monsters[1].max_hp);
        assert_eq!(w.hero.fury, 7. + 11.);
    }

    #[test]
    fn projectile_gain_snapshots_the_cast_bonus_and_requires_the_same_pool() {
        let mut w = generator_world(HeroClass::Crusader, true, true);
        w.hero.stats.passives.primary_wrath = 2.;
        cast_generator(&mut w, 3, 0);
        w.hero.stats.passives.primary_wrath = 7.;
        w.step_projectiles(0.1);
        assert_eq!(w.hero.fury, 8.);
        cast_generator(&mut w, 0, 1);
        w.hero
            .set_class(HeroClass::DemonHunter, &HashMap::new(), &[]);
        w.hero.fury = 0.;
        w.step_projectiles(0.1);
        assert_eq!(w.hero.fury, 0.);
    }

    #[test]
    fn pending_missile_credit_expires_and_rechecks_life_at_impact() {
        let mut w = generator_world(HeroClass::Crusader, true, true);
        w.monsters[0].pos[0] = 113.;
        cast_generator(&mut w, 3, 0);
        for _ in 0..20 {
            w.step_projectiles(0.1);
        }
        assert!(w.projectiles.is_empty());
        assert_eq!(w.hero.fury, 0.);
        w.monsters[0].pos[0] = 55.;
        w.monsters[0].behavior = MonsterBehavior::Destructible;
        cast_generator(&mut w, 0, 3);
        w.step_projectiles(0.1);
        assert_eq!(w.hero.fury, 0.);
        w.monsters[0].behavior = MonsterBehavior::Melee;
        w.monsters[0].hp = 1.;
        w.hero.skill_cds = [0.; ACTIVE_SKILL_SLOTS];
        cast_generator(&mut w, 0, 2);
        cast_generator(&mut w, 3, 5);
        w.step_projectiles(0.1);
        assert!(!w.monsters[0].is_alive());
        // Only the first cast landed. The ordinary kill reward is separate.
        assert_eq!(w.hero.fury, 8. + 6.);
    }

    #[test]
    fn full_resource_consumes_the_volley_and_enemy_shots_never_pay() {
        let mut w = generator_world(HeroClass::Crusader, true, true);
        let mut far = w.monsters[0].clone();
        far.id = w.alloc_id();
        far.pos[0] = 65.;
        w.monsters.push(far);
        w.hero.fury = w.hero.max_fury;
        cast_generator(&mut w, 0, 1);
        w.step_projectiles(0.1);
        w.hero.fury = 0.;
        w.step_projectiles(0.5);
        assert!(w.monsters[1].hp < w.monsters[1].max_hp);
        assert_eq!(w.hero.fury, 0.);
        w.monsters[0].behavior = MonsterBehavior::Ranged;
        w.step_monsters(0.01);
        assert!(!w.enemy_projectiles.is_empty());
        assert!(w.enemy_projectiles.iter().all(|p| p.first_hit.is_none()));
        w.step_enemy_projectiles(0.01);
        assert_eq!(w.hero.fury, 0.);
    }

    #[test]
    fn primary_passives_require_a_gain_and_rebuild_once_from_items_and_save() {
        use crate::items::{roll_item_for_slot, AffixKind};
        use crate::passives::{Kind, Rule};
        for (class, kind, bonus, extra) in [
            (HeroClass::DemonHunter, Kind::PrimaryHatred, 2., 0.),
            (HeroClass::Crusader, Kind::PrimaryWrath, 5., 20.),
        ] {
            let mut w = generator_world(class, true, false);
            let skill = w.hero.skills[3].clone();
            let mut p = PassiveSpec::from_catalog(81, "", "synthetic", 1);
            p.rule = Some(Rule {
                class,
                kind,
                value: bonus,
                secondary: extra,
                grant: Some(82),
            });
            w.hero.set_skill_pools(vec![skill.clone()], vec![p.clone()]);
            let mut item = roll_item_for_slot(
                &mut 3,
                1,
                1,
                EquipSlot::Amulet,
                ItemRarity::Common,
                &[],
                &[],
            );
            item.rarity = ItemRarity::Legendary;
            item.affixes = vec![ItemAffix {
                kind: AffixKind::PassiveGrant,
                power_sno: 82,
                value: 1.,
            }];
            w.hero.inventory.equipped[EquipSlot::Amulet as usize] = Some(item);
            w.hero.recompute_stats(&[]);
            assert_eq!(w.hero.max_fury, class.resource_max() + extra);
            assert_eq!(w.hero.stats.resources[7].max, extra);
            let amount = 11. + bonus;
            assert_eq!(w.hero.primary_gain(&skill, 5).unwrap().amount, amount);
            let mut fallback = skill.clone();
            fallback.primary_gains = [None; 6];
            fallback.resource_delta = 12.;
            assert!(w.hero.primary_gain(&fallback, 5).is_none());
            w.resolve_cast(&fallback, 5, false);
            assert_eq!(w.hero.fury, 12.);
            w.hero.fury = 0.;
            cast_generator(&mut w, 3, 5);
            assert_eq!(w.hero.fury, amount);
            w.hero.fury = w.hero.max_fury - 1.;
            cast_generator(&mut w, 0, 1);
            assert_eq!(w.hero.fury, w.hero.max_fury);
            let mut save = SaveData::from_json("{}").unwrap();
            save.inventory = w.hero.inventory.clone();
            save.passive_snos = Some(w.hero.equipped_passives.clone());
            save.skill_snos = vec![skill.power_sno as u32];
            save.skill_runes = vec![5];
            let restored = SaveData::from_json(&save.to_json()).unwrap();
            let mut h = HeroSim::new([0.; 3]);
            h.set_class(class, &HashMap::new(), &[]);
            h.set_skill_pools(vec![skill], vec![p]);
            h.inventory = restored.inventory;
            assert!(h.restore_passives(&restored.passive_snos.unwrap()));
            assert!(h.equip_skill_by_sno(0, restored.skill_snos[0] as i32));
            h.skill_runes[0] = restored.skill_runes[0];
            h.recompute_stats(&[]);
            assert_eq!(
                h.primary_gain(&h.skills[0], h.skill_runes[0])
                    .unwrap()
                    .amount,
                amount
            );
            assert_eq!(h.max_fury, w.hero.max_fury);
            assert!(h.restore_passives(&[]));
            h.recompute_stats(&[]);
            assert_eq!(h.primary_gain(&h.skills[0], 5).unwrap().amount, amount);
            h.fury = h.max_fury;
            h.inventory.equipped[EquipSlot::Amulet as usize] = None;
            h.recompute_stats(&[]);
            assert_eq!(
                (h.max_fury, h.fury),
                (class.resource_max(), class.resource_max())
            );
            assert_eq!(h.primary_gain(&h.skills[0], 5).unwrap().amount, 11.);
        }
    }

    #[test]
    fn invalid_primary_and_legacy_cast_rows_cannot_double_credit() {
        let mut w = generator_world(HeroClass::Crusader, false, true);
        let mut s = w.hero.skills[0].clone();
        for amount in [0., -1., f32::NAN, f32::INFINITY, 101.] {
            let invalid = PrimaryGain {
                amount,
                on_hit: true,
            };
            assert!(!invalid.valid());
            s.primary_gains[0] = Some(invalid);
            assert_eq!(w.hero.primary_gain(&s, 0), None);
            assert_eq!(s.cast_delta(0), -50.);
        }
        assert!(PrimaryGain {
            amount: 100.,
            on_hit: false
        }
        .valid());
        assert_eq!(w.hero.primary_gain(&s, 6), None);
        s.casts[1].cost = Some(8.);
        s.casts[2].first_hit = Some(3.);
        assert_eq!(s.cast_delta(1), -8.);
        assert_eq!(s.cast_delta(2), 3.);
        w.hero.fury = 20.;
        w.hero.skills[0] = s.clone();
        w.hero.skills[3] = s.clone();
        cast_generator(&mut w, 0, 1);
        assert_eq!(w.hero.fury, 12.);
        cast_generator(&mut w, 3, 2);
        assert_eq!(w.hero.fury, 15.);
        w.hero.set_class(HeroClass::Wizard, &HashMap::new(), &[]);
        assert!(w.hero.primary_gain(&s, 3).is_none());
        w.hero.fury = 0.;
        w.resolve_cast(&s, 3, true);
        assert_eq!(w.hero.fury, 0.);
        let mut w = generator_world(HeroClass::DemonHunter, true, false);
        w.hero.set_discipline(Some(Discipline {
            hatred_regen: 0.,
            base_max: 30.,
            regen: 0.,
            powers: [w.hero.skills[3].power_sno].into_iter().collect(),
        }));
        assert!(w.hero.primary_gain(&w.hero.skills[3], 0).is_none());
        assert!(w.begin_cast(3).is_none());
        assert_eq!((w.hero.fury, w.hero.discipline), (0., 30.));
    }

    #[test]
    fn first_hit_requires_contact_and_credits_one_gain_per_cast() {
        for slot in [0, 3] {
            let mut w = encounter();
            let mut skill = w.hero.skills[0].clone();
            skill.resource_delta = -50.;
            skill.casts[2].first_hit = Some(9.);
            if slot == 3 {
                skill.effect = SkillEffect::CrowdControl {
                    range: 10.,
                    dmg_mult: 1.,
                    freeze_secs: 0.,
                    stun_secs: 1.,
                    slow_secs: 0.,
                    pull: false,
                };
            }
            w.hero.skills[slot] = skill;
            w.hero.fury = 0.;
            let cast = |w: &mut CombatWorld| {
                w.hero.skill_cds[slot] = 0.;
                w.hero.skill_runes[slot] = 2;
                assert!(w.hero.is_skill_ready(slot));
                if slot == 0 {
                    assert!(w.start_primary(false, 0., 0.));
                    // A change during wind-up cannot substitute a different rune at impact.
                    w.hero.skill_runes[slot] = 0;
                    w.execute_primary_hit();
                    w.execute_primary_hit();
                } else {
                    assert!(w.try_cast_instant_skill(slot, false, 0., 0.));
                }
            };
            w.monsters[0].pos[0] = 95.;
            cast(&mut w);
            assert_eq!(w.hero.fury, 0.);
            w.monsters[0].pos[0] = 55.;
            let mut second = w.monsters[0].clone();
            second.id += 1;
            second.pos[1] += 1.;
            w.monsters.push(second);
            cast(&mut w);
            assert!(w.monsters.iter().all(|m| m.hp < m.max_hp));
            assert_eq!(w.hero.fury, 9.);
        }
    }

    fn dash_encounter() -> CombatWorld {
        let mut w = encounter();
        w.hero.fury = 0.;
        let dash = &mut w.hero.skills[2];
        dash.resource_delta = -50.;
        dash.effect = SkillEffect::Dash {
            speed: 40.,
            duration: 0.5,
            dmg_mult: 1.,
            invuln: false,
            knockback: 0.,
        };
        dash.casts[3].first_hit = Some(12.);
        w.hero.skill_runes[2] = 3;
        assert!(w.try_cast_instant_skill(2, false, 0., 0.));
        assert_eq!(w.hero.fury, 0.);
        w
    }

    #[test]
    fn dash_first_hit_waits_for_live_contact_and_pays_once_across_frames() {
        let mut w = dash_encounter();
        w.hero.skill_runes[2] = 0;
        let mut dead = w.monsters[0].clone();
        dead.id += 1;
        dead.hp = 0.;
        w.monsters[0].pos[0] = 65.;
        w.monsters.push(dead);
        w.step_hero(CombatInput::default(), 0.05);
        assert_eq!(w.hero.fury, 0.);
        let mut second = w.monsters[0].clone();
        second.id += 2;
        w.monsters.push(second.clone());
        for _ in 0..4 {
            w.step_hero(CombatInput::default(), 0.05);
        }
        assert!(w.monsters[0].hp < w.monsters[0].max_hp);
        assert!(w.monsters[2].hp < w.monsters[2].max_hp);
        assert_eq!(w.hero.fury, 12.);
        second.id += 1;
        w.monsters.push(second);
        w.step_hero(CombatInput::default(), 0.05);
        assert!(w.monsters[3].hp < w.monsters[3].max_hp);
        assert_eq!(w.hero.fury, 12.);
    }

    #[test]
    fn missed_or_interrupted_dash_drops_the_pending_gain() {
        let mut w = dash_encounter();
        w.monsters[0].pos[0] = 100.;
        for _ in 0..10 {
            w.step_hero(CombatInput::default(), 0.06);
        }
        assert_eq!(
            (w.hero.fury, w.hero.dash_timer, w.hero.dash_first_hit),
            (0., 0., None)
        );
        let mut w = dash_encounter();
        w.hero.skill_cds[2] = 0.;
        w.hero.skill_runes[2] = 0;
        w.hero.skills[2].casts[0].cost = Some(0.);
        assert!(w.try_cast_instant_skill(2, false, 0., 0.));
        w.step_hero(CombatInput::default(), 0.05);
        assert!(w.monsters[0].hp < w.monsters[0].max_hp);
        assert_eq!(w.hero.fury, 0.);

        let mut hero = dash_encounter().hero;
        hero.set_state(AnimState::Hit);
        assert_eq!((hero.dash_timer, hero.dash_first_hit), (0., None));
        let mut hero = dash_encounter().hero;
        hero.respawn([0.; 3]);
        assert_eq!(hero.dash_first_hit, None);
        let mut hero = dash_encounter().hero;
        hero.set_class(HeroClass::Monk, &HashMap::new(), &[]);
        assert_eq!(hero.dash_first_hit, None);
        let hero = dash_encounter().hero;
        let next = CombatWorld::new(NavWorld::default(), "next".into(), [0.; 3], Some(hero));
        assert_eq!((next.hero.dash_timer, next.hero.dash_first_hit), (0., None));
    }

    #[test]
    fn attack_speed_moves_contact_and_recovery_but_not_cooldowns() {
        for (scale, ticks) in [(1., 14), (1.5, 9), (0.5, 27)] {
            let mut w = encounter();
            w.monsters.clear();
            w.hero.stats.aps = crate::items::BASE_ATTACKS_PER_SECOND * scale;
            w.hero.skills[0].casts[0].cooldown = Some(3.);
            assert!(w.start_primary(false, 0., 0.));
            // An equipment change affects the next swing only.
            w.hero.stats.aps = crate::items::BASE_ATTACKS_PER_SECOND;
            for i in 1..=ticks {
                w.step(CombatInput {
                    dt: 0.013,
                    ..Default::default()
                });
                assert_eq!(
                    w.hero.attack_hit_done,
                    i == ticks,
                    "scale {scale} frame {i}"
                );
                assert!((w.hero.skill_cds[0] - (3. - 0.013 * i as f32)).abs() < 0.0001);
                assert!((w.hero.state_time - 0.013 * i as f32 * scale).abs() < 0.0001);
            }
            let mut frames = ticks;
            while matches!(w.hero.state, AnimState::Attack1 | AnimState::Attack2) && frames < 100 {
                w.step(CombatInput {
                    dt: 0.013,
                    ..Default::default()
                });
                frames += 1;
            }
            assert!((frames as f32 * 0.013 - HERO_CLEAVE_DURATION / scale).abs() <= 0.0131);
            assert!(w.hero.skill_cds[0] > 2.);
            w.hero.skills[3].anim = AnimState::Attack2;
            w.hero.skills[3].casts[0].cost = Some(0.);
            assert!(w.try_cast_instant_skill(3, false, 0., 0.));
            w.step(CombatInput {
                dt: 0.013,
                ..Default::default()
            });
            assert_eq!(w.hero.state_time, 0.013);
        }
    }

    #[test]
    fn held_primary_chains_only_when_ready_and_keeps_the_paid_skill() {
        let mut w = encounter();
        let held = CombatInput {
            cleave_held: true,
            ..Default::default()
        };
        w.hero.skills[0].casts[0] = CastValues {
            cost: Some(10.),
            cooldown: Some(0.),
            first_hit: None,
        };
        w.hero.skills[0].cooldown = 5.;
        w.hero.fury = 20.;
        w.step_hero(held, 0.01);
        assert_eq!((w.hero.fury, w.hero.skill_cds[0]), (10., 0.));
        assert_eq!(w.hero.state, AnimState::Attack1);
        w.hero.state_time = HERO_CLEAVE_CHAIN_TIME;
        w.step_hero(held, 0.01);
        assert_eq!((w.hero.fury, w.hero.state), (0., AnimState::Attack2));
        let hp = w.monsters[0].hp;
        w.hero.skills[0].effect = SkillEffect::Buff {
            duration: 5.,
            dmg_bonus: 1.,
            armor_bonus: 0.,
            speed_bonus: 0.,
            shield_frac: 0.,
        };
        w.hero.state_time = HERO_CLEAVE_CHAIN_TIME;
        w.step_hero(held, 0.01);
        assert!(w.monsters[0].hp < hp);
        assert_eq!(w.hero.buff_timer, 0.);
        assert_eq!(w.hero.state, AnimState::Attack2);
        w.hero.state_time = HERO_CLEAVE_DURATION;
        w.step_hero(held, 0.01);
        assert_eq!(w.hero.state, AnimState::Idle);
        assert_eq!(w.hero.fury, 0.);
    }

    #[test]
    fn explicit_zero_overrides_legacy_generation_and_absent_fields_keep_old_timing() {
        let mut w = encounter();
        w.monsters.clear();
        w.hero.fury = 0.;
        let mut skill = w.hero.skills[0].clone();
        skill.resource_delta = 10.;
        skill.cooldown = 10.;
        skill.casts[1] = CastValues {
            cost: Some(0.),
            cooldown: Some(0.),
            first_hit: None,
        };
        w.hero.skills[0] = skill.clone();
        w.hero.skills[3] = skill;
        w.hero.skill_runes[3] = 1;
        assert!(w.try_cast_instant_skill(3, false, 0., 0.));
        assert_eq!((w.hero.fury, w.hero.skill_cds[3]), (0., 0.28));
        assert!(!w.try_cast_instant_skill(3, false, 0., 0.));
        w.hero.skill_runes[0] = 2;
        assert!(w.start_primary(false, 0., 0.));
        w.execute_primary_hit();
        assert_eq!(w.hero.fury, 4.5);
        assert!((w.hero.skill_cds[0] - 9.4).abs() < 1e-5);
        w.hero.skill_cds[3] = 0.;
        w.hero.skill_runes[3] = 0;
        assert!(w.try_cast_instant_skill(3, false, 0., 0.));
        assert_eq!((w.hero.fury, w.hero.skill_cds[3]), (14.5, 10.));
    }

    #[test]
    fn invalid_cast_inputs_never_spend_or_start_cooldowns() {
        let mut w = encounter();
        w.hero.fury = 20.;
        w.hero.skills[3] = w.hero.skills[0].clone();
        for cast in [
            CastValues {
                cost: Some(-1.),
                ..Default::default()
            },
            CastValues {
                first_hit: Some(f32::INFINITY),
                ..Default::default()
            },
            CastValues {
                cost: Some(5.),
                cooldown: Some(f32::NAN),
                first_hit: None,
            },
        ] {
            w.hero.skills[3].casts[0] = cast;
            assert!(!w.hero.is_skill_ready(3));
            assert!(!w.try_cast_instant_skill(3, false, 0., 0.));
            assert_eq!((w.hero.fury, w.hero.skill_cds[3]), (20., 0.));
        }
        assert!(!w.try_cast_instant_skill(ACTIVE_SKILL_SLOTS, false, 0., 0.));
        assert!(!w.try_cast_instant_skill(1, false, 0., 0.));
        assert_eq!(w.hero.fury, 20.);
    }

    #[test]
    fn bleed_rolls_each_source_and_snapshots_its_own_total() {
        let mut w = encounter();
        equip_effects(
            &mut w,
            EquipSlot::Weapon,
            &[(1148, 30.), (1149, 10.), (1150, 5.)],
        );
        equip_effects(
            &mut w,
            EquipSlot::Ring1,
            &[(1151, 35.), (1152, 350.), (1153, 5.)],
        );
        w.hero.damage_base = 20.;
        // First roll misses (57%), second succeeds (3%). A pooled roll would
        // incorrectly include the flat damage in the weapon bleed.
        w.rng = 42;
        w.damage_with_skill_crit(0, 100., [0.; 2], 0., false, 1.);
        let initial = w.monsters[0].hp;
        assert_eq!(w.bleeds.len(), 1);
        assert_eq!(w.bleeds[0].total, 70.);
        w.hero.damage_base = 400.;
        w.hero.inventory.equipped.fill(None);
        w.step_bleeds(0.75);
        assert_eq!(w.monsters[0].hp, initial);
        for tick in 1..=5 {
            w.step_bleeds(if tick == 1 { 0.25 } else { 1. });
            assert_eq!(w.monsters[0].hp, initial - 14. * tick as f32);
        }
        assert!(w.bleeds.is_empty());

        equip_effects(
            &mut w,
            EquipSlot::Weapon,
            &[(1148, 100.), (1149, 10.), (1150, 5.)],
        );
        w.rng = 1;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        let total = w.bleeds[0].total;
        assert!((10.0..15.0).contains(&total));
        let hp = w.monsters[0].hp;
        w.step_bleeds(5.);
        assert!((hp - w.monsters[0].hp - total).abs() < 0.001);
    }

    #[test]
    fn quest_scenery_breaks_once_without_rewards_or_an_interaction() {
        let mut w = encounter();
        w.monsters.clear();
        let pos = [55., 50., 0.];
        assert!(w.add_quest_prop("debris", pos, 1));
        assert!(!w.add_quest_prop("debris", pos, 1));
        assert!(!w.add_quest_prop("bad", [-5., 50., 0.], 1));
        assert!(!w.add_quest_prop("no model", pos, -1));
        assert_eq!(w.damage_props_in_radius(pos, 8.), 0);
        w.interact_props[0].opened = false;
        assert_eq!(w.nearby_quest_prop(7.), Some(pos));
        assert_eq!(w.nearest_interact_prop(pos, 10.), None);
        assert_eq!(w.damage_props_in_radius(pos, 8.), 1);
        assert_eq!(w.damage_props_in_radius(pos, 8.), 0);
        assert_eq!(w.destroyed_markers, ["debris"]);
        assert_eq!(w.nearby_quest_prop(7.), None);
        assert!(w.drops.is_empty() && w.defeated_kinds.is_empty());
        assert_eq!(w.hero.kills, 0);
        assert_eq!(w.recent_kills, 0);
    }

    #[test]
    fn fixed_actors_require_an_explicit_encounter() {
        for behavior in [
            MonsterBehavior::StationaryMelee,
            MonsterBehavior::Destructible,
        ] {
            let mut w = encounter();
            w.monsters.clear();
            let fixed = MonsterStats {
                behavior,
                max_hp: 10.,
                ..Default::default()
            };
            w.set_minion_pool(&[fixed], &[]);
            w.spawn_wave(&[fixed], 1);
            assert!(w.monsters.is_empty());
            w.add_encounter(&[fixed], &[0], 1);
            assert_eq!(w.monsters.len(), 1);
            assert!(w.minion.is_none());
            assert_eq!(w.monsters[0].behavior, behavior);
            let mobile = MonsterStats {
                behavior: MonsterBehavior::Melee,
                ..fixed
            };
            w.spawn_wave_filtered(&[fixed, mobile], &[], 8);
            assert_eq!(w.monsters.len(), 8);
            assert!(w.monsters.iter().all(|m| m.kind_idx == 1));
        }
    }

    #[test]
    fn stationary_melee_uses_only_its_reach_and_never_leaves_its_anchor() {
        let mut w = encounter();
        // Packed rosters have a loadout entry even for actors without special powers.
        w.monster_loadouts = vec![Vec::new()];
        let m = &mut w.monsters[0];
        m.behavior = MonsterBehavior::from_u8(10);
        assert_eq!(m.behavior, MonsterBehavior::StationaryMelee);
        m.state = AnimState::Idle;
        m.attack_range = 6.;
        m.move_speed = 10.;
        m.attack_cd = 0.;
        let anchor = m.pos;
        let hp = w.hero.hp;
        w.hero.pos[0] = 48.;
        w.step_monsters(0.2);
        assert_eq!(w.monsters[0].state, AnimState::Idle);
        w.hero.pos[0] = 50.;
        w.step_monsters(0.01);
        assert_eq!(w.monsters[0].state, AnimState::Attack1);
        w.hero.pos[0] = 48.;
        w.step_monsters(MONSTER_ATTACK_DURATION);
        assert_eq!(w.hero.hp, hp);
        assert_eq!(w.monsters[0].state, AnimState::Idle);
        w.hero.pos[0] = 54.;
        w.resolve_separation();
        w.damage_monster(0, 1., [1., 0.], 10., true);
        w.monsters[0].fear_timer = 0.5;
        w.step_monsters(0.1);
        assert_eq!(w.monsters[0].state, AnimState::Idle);
        assert_eq!(w.monsters[0].pos, anchor);
        w.step_monsters(MONSTER_ATTACK_COOLDOWN + 0.5);
        assert_eq!(w.monsters[0].state, AnimState::Attack1);
        w.step_monsters(MONSTER_ATTACK_HIT_TIME);
        assert!(w.hero.hp < hp);
        let after_hit = w.hero.hp;
        w.step_monsters(MONSTER_ATTACK_DURATION);
        assert_eq!(w.hero.hp, after_hit);
        assert_eq!(w.monsters[0].state, AnimState::Idle);
        assert!(w.enemy_projectiles.is_empty());
        w.damage_monster(0, 100_000., [1., 0.], 10., true);
        assert_eq!(w.monsters[0].pos, anchor);
        assert_eq!(w.monsters[0].state, AnimState::Death);
        assert_eq!(w.defeated_kinds, [0]);
        assert_eq!(w.hero.kills, 1);
    }

    #[test]
    fn static_target_stays_fixed_and_reports_one_death_without_combat_rewards() {
        let mut w = encounter();
        let m = &mut w.monsters[0];
        m.behavior = MonsterBehavior::from_u8(9);
        m.pos = [50.1, 50., 0.];
        let start = m.pos;
        let hp = w.hero.hp;
        let xp = w.hero.xp;
        for _ in 0..120 {
            w.step(CombatInput {
                dt: 1. / 30.,
                ..Default::default()
            });
        }
        w.damage_monster(0, 1., [1., 0.], 10., true);
        assert_eq!(w.hero.hp, hp);
        assert_eq!(w.monsters[0].pos, start);
        assert_eq!(w.monsters[0].state, AnimState::Idle);
        for _ in 0..2 {
            w.damage_monster(0, 100_000., [1., 0.], 10., true);
        }
        assert_eq!(w.monsters[0].state, AnimState::Death);
        assert_eq!(w.defeated_kinds, [0]);
        assert_eq!(w.recent_kills, 1);
        assert_eq!((w.hero.xp, w.hero.kills), (xp, 0));
        assert!(w.drops.is_empty());
    }

    #[test]
    fn bleed_world_steps_keep_fractional_damage_and_apply_target_bonuses_once() {
        let mut w = encounter();
        equip_effects(
            &mut w,
            EquipSlot::Weapon,
            &[(1148, 100.), (1149, 1.), (1150, 0.)],
        );
        w.monsters[0].is_elite = true;
        w.monsters[0].stun_timer = 10.;
        w.hero.stats.elite_damage = 100.;
        w.damage_with_skill_crit(0, 1., [0.; 2], 0., false, -1.);
        let hp = w.monsters[0].hp;
        w.hero.stats.elite_damage = 0.;
        for _ in 0..250 {
            w.step(CombatInput {
                dt: 0.02,
                ..Default::default()
            });
        }
        assert!(w.bleeds.is_empty());
        assert!((hp - w.monsters[0].hp - 2.).abs() < 0.001);
    }

    #[test]
    fn bleed_ticks_credit_the_original_target_once_without_on_hit_effects() {
        let mut w = encounter();
        equip_effects(
            &mut w,
            EquipSlot::Weapon,
            &[(1148, 100.), (1149, 50.), (1150, 0.)],
        );
        w.monsters[0].xp = 11;
        w.monster_loadouts.push(vec![]);
        let mut other = w.monsters[0].clone();
        other.id = w.alloc_id();
        w.monsters.push(other);
        w.hero.stats.area_damage = 100.;
        w.rng = 3;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        assert_eq!(w.procs_fired, 1);
        assert_eq!(w.bleeds.len(), 1); // no bleed from splash
        w.monsters[0].hp = 15.;
        w.monsters.swap(0, 1);
        let neighbor = w.monsters[0].hp;
        w.target_monster_id = Some(w.monsters[0].id);
        w.hero.hp = 100.;
        w.hero.fury = 0.;
        w.hero.stats.life_on_kill = 4.;
        w.hero.life_on_hit = 20.;
        w.hero.stats.life_steal = 100.;
        w.hero.stats.resources[1].on_hit = 7.;
        all_control(&mut w);
        w.step_bleeds(1.);
        assert_eq!(w.monsters[1].hp, 5.);
        assert_eq!(control_times(&w.monsters[1]), [0.; 7]);
        assert_eq!(w.target_monster_id, Some(w.monsters[0].id));
        assert_eq!((w.hero.hp, w.hero.fury, w.hero.kills), (100., 0., 0));
        w.step_bleeds(1.);
        w.step_bleeds(5.);
        assert!(w.bleeds.is_empty());
        assert_eq!(w.monsters[0].hp, neighbor);
        assert_eq!(w.procs_fired, 1);
        assert_eq!((w.hero.hp, w.hero.fury, w.hero.xp), (104., 6., 11));
        assert_eq!((w.hero.kills, w.recent_kills, w.kill_streak), (1, 1, 1));
        assert_eq!(w.defeated_kinds, [w.monsters[1].kind_idx]);
        assert_eq!(w.death_bursts.len(), 1);
    }

    #[test]
    fn bleed_rejects_split_rows_secondary_hits_and_replaced_targets() {
        let mut w = encounter();
        equip_effects(&mut w, EquipSlot::Weapon, &[(1148, 100.), (1149, 10.)]);
        equip_effects(&mut w, EquipSlot::Ring1, &[(1150, 2.)]);
        w.damage_monster(0, 1., [0.; 2], 0., false);
        assert!(w.bleeds.is_empty());
        equip_effects(
            &mut w,
            EquipSlot::Weapon,
            &[(1148, 100.), (1149, 10.), (1150, 2.)],
        );
        w.hero.stats.thorns = 10.;
        w.monsters[0].attack_range = 8.;
        w.monsters[0].state = AnimState::Attack1;
        w.monsters[0].state_time = MONSTER_ATTACK_HIT_TIME;
        let hp = w.monsters[0].hp;
        w.step_monsters(0.01);
        assert!(w.monsters[0].hp < hp && w.bleeds.is_empty());
        w.damage_monster(0, 1., [0.; 2], 0., false);
        assert_eq!(w.bleeds.len(), 1);
        w.monsters[0].id = w.alloc_id();
        let hp = w.monsters[0].hp;
        w.step_bleeds(1.);
        assert_eq!(w.monsters[0].hp, hp);
        assert!(w.bleeds.is_empty());
    }

    #[test]
    fn item_and_skill_passives_share_one_stat_and_require_current_class_and_level() {
        use crate::{
            items::{roll_item_for_slot, AffixKind},
            passives::{Kind, Rule},
        };
        let mut hero = HeroSim::new([0.; 3]);
        hero.set_class(HeroClass::Necromancer, &HashMap::new(), &[]);
        let mut p = PassiveSpec::from_catalog(67, "", "test", 1);
        p.rule = Some(Rule {
            class: hero.class,
            kind: Kind::MaxEssence,
            value: 40.,
            secondary: 0.,
            grant: Some(405),
        });
        let base = hero.max_fury;
        hero.passive_pool = vec![p.clone()];
        let mut item = roll_item_for_slot(
            &mut 3,
            1,
            1,
            EquipSlot::Amulet,
            ItemRarity::Common,
            &[],
            &[],
        );
        item.rarity = ItemRarity::Legendary;
        item.req_level = 2;
        item.affixes = vec![ItemAffix {
            kind: AffixKind::PassiveGrant,
            power_sno: 405,
            value: 1.,
        }];
        hero.inventory.equipped[EquipSlot::Amulet as usize] = Some(item);
        hero.recompute_stats(&[]);
        assert_eq!(hero.max_fury, base);
        hero.level = 2;
        hero.recompute_stats(&[]);
        assert_eq!(hero.max_fury, base + 40.);
        assert!(hero.equipped_passives.is_empty());
        assert!(hero.restore_passives(&[67]));
        assert!(!hero.restore_passives(&[67, 68]));
        assert_eq!(hero.equipped_passives, [67]);
        assert!(hero.restore_passives(&[]));
        assert_eq!(hero.toggle_passive(67), Some(true));
        hero.recompute_stats(&[]);
        assert_eq!(hero.max_fury, base + 40.);
        hero.fury = base + 40.;
        hero.inventory.equipped[EquipSlot::Amulet as usize] = None;
        hero.recompute_stats(&[]);
        assert_eq!(hero.max_fury, base + 40.);
        assert_eq!(hero.toggle_passive(67), Some(false));
        hero.recompute_stats(&[]);
        assert_eq!((hero.max_fury, hero.fury), (base, base));
        hero.set_class(HeroClass::Monk, &HashMap::new(), &[]);
        hero.set_skill_pools(vec![], vec![p]);
        hero.recompute_stats(&[]);
        assert_eq!(hero.stats.resources[8].max, 0.);
    }

    #[test]
    fn isolation_depends_on_living_neighbours_of_the_victim() {
        for (distance, alive, crit) in [(20., true, false), (20.1, true, true), (5., false, true)] {
            let mut w = encounter();
            w.hero.stats.passives.isolated_crit = Some((400., 1.));
            w.hero.crit_chance = 0.05;
            w.hero.crit_damage = 1.;
            let mut neighbour = w.monsters[0].clone();
            neighbour.id += 1;
            neighbour.pos[0] += distance;
            if !alive {
                neighbour.hp = 0.;
            }
            w.monsters.push(neighbour);
            w.damage_with_skill_crit(0, 100., [0.; 2], 0., false, -0.05);
            assert_eq!(1000. - w.monsters[0].hp > 150., crit);
        }
    }

    #[test]
    fn occupied_sockets_modify_primary_damage_and_armor_together() {
        use crate::passives::{Kind, Rule};
        let mut w = encounter();
        w.hero.set_class(HeroClass::Crusader, &HashMap::new(), &[]);
        let mut p = PassiveSpec::from_catalog(21, "", "gem", 1);
        p.rule = Some(Rule {
            class: HeroClass::Crusader,
            kind: Kind::GemStrength,
            value: 0.015,
            secondary: 0.,
            grant: None,
        });
        w.hero.set_skill_pools(vec![], vec![p]);
        equip_effects(&mut w, EquipSlot::Weapon, &[(391, 2.)]);
        w.hero.recompute_stats(&[]);
        let plain = w.hero.stats;
        let test = |w: &mut CombatWorld, gems: &[&str]| {
            w.hero.inventory.equipped[EquipSlot::Weapon as usize]
                .as_mut()
                .unwrap()
                .gems = gems.iter().map(|s| s.to_string()).collect();
            w.hero.recompute_stats(&[]);
            w.hero.stats
        };
        assert_eq!(test(&mut w, &["one", "two", "three"]), plain);
        assert_eq!(test(&mut w, &[""]), plain);
        let one = test(&mut w, &["one"]);
        assert_eq!(one.strength, plain.strength * 1.015);
        let two = test(&mut w, &["one", "one"]);
        assert_eq!(two.strength, plain.strength * 1.03);
        assert!(
            two.dps > one.dps
                && one.dps > plain.dps
                && two.armor > one.armor
                && one.armor > plain.armor
        );
        assert_eq!(test(&mut w, &[]), plain);
    }

    #[test]
    fn shield_passive_uses_the_equipped_offhand_and_discounted_cost() {
        use crate::passives::{Kind, Rule};
        let mut w = encounter();
        w.hero.set_class(HeroClass::Barbarian, &HashMap::new(), &[]);
        let mut p = PassiveSpec::from_catalog(20, "", "guard", 1);
        p.rule = Some(Rule {
            class: HeroClass::Barbarian,
            kind: Kind::ShieldGuard,
            value: 0.30,
            secondary: 0.20,
            grant: None,
        });
        w.hero.set_skill_pools(vec![], vec![p]);
        let stats = |world: &mut CombatWorld| {
            world.hero.recompute_stats(&[]);
            let s = world.hero.stats;
            (s.damage_reduction, s.resource_cost(50.))
        };
        assert_eq!(stats(&mut w), (0., 50.));
        equip_effects(&mut w, EquipSlot::Offhand, &[(268, 25.)]);
        assert_eq!(stats(&mut w), (0., 50.));
        equip_effects(
            &mut w,
            EquipSlot::Offhand,
            &[(269, 20.), (277, 7.), (278, 4.)],
        );
        let (dr, cost) = stats(&mut w);
        assert!((dr - 30.).abs() < 0.0001 && (cost - 40.).abs() < 0.0001);
        w.hero.inventory.equipped[EquipSlot::Offhand as usize]
            .as_mut()
            .unwrap()
            .req_level = 2;
        assert_eq!(stats(&mut w), (0., 50.));
        w.hero.level = 2;
        assert_eq!(stats(&mut w).1, 40.);
        assert!(w.hero.inventory.unequip_slot(EquipSlot::Offhand));
        assert_eq!(stats(&mut w), (0., 50.));
    }

    #[test]
    fn control_bonus_is_once_per_target_and_rechecked_at_each_bleed_tick() {
        use crate::passives::{Kind, Rule};
        for (kind, class, value) in [
            (Kind::DisabledTarget, HeroClass::Monk, 0.20),
            (Kind::ColdTarget, HeroClass::Wizard, 0.10),
        ] {
            for flags in 0..16 {
                let mut w = encounter();
                let rule = Rule {
                    kind,
                    class,
                    value,
                    secondary: 0.,
                    grant: None,
                };
                rule.apply(&mut w.hero.stats);
                let m = &mut w.monsters[0];
                m.chill_timer = f32::from(flags & 1 != 0);
                m.freeze_timer = f32::from(flags & 2 != 0);
                m.blind_timer = f32::from(flags & 4 != 0);
                m.stun_timer = f32::from(flags & 8 != 0);
                m.slow_timer = 1.;
                m.fear_timer = 1.;
                let active = if kind == Kind::ColdTarget {
                    flags & 3 != 0
                } else {
                    flags & 14 != 0
                };
                let mult = if active { 1. + value } else { 1. };
                assert_eq!(w.control_multiplier(0), mult);
                w.bleeds.push(Bleed {
                    target_id: w.monsters[0].id,
                    total: 200.,
                    duration: 2.,
                    age: 0.,
                });
                w.step_bleeds(1.);
                assert_eq!(w.monsters[0].hp, 1000. - 100. * mult);
                let m = &mut w.monsters[0];
                m.chill_timer = 0.;
                m.freeze_timer = 0.;
                m.blind_timer = 0.;
                m.stun_timer = 0.;
                w.step_bleeds(1.);
                assert_eq!(w.monsters[0].hp, 900. - 100. * mult);
            }
        }
    }

    #[test]
    fn control_damage_observes_status_before_the_hit_and_never_multiplies_it_twice() {
        use crate::passives::{Kind, Rule};
        let amount = |already_chilled: bool, also_frozen: bool, apply_chill: bool| {
            let mut w = encounter();
            w.hero.crit_damage = 0.;
            Rule {
                kind: Kind::ColdTarget,
                class: HeroClass::Wizard,
                value: 0.1,
                secondary: 0.,
                grant: None,
            }
            .apply(&mut w.hero.stats);
            w.monsters[0].chill_timer = f32::from(already_chilled);
            w.monsters[0].freeze_timer = f32::from(also_frozen);
            if apply_chill {
                w.hero.stats.chill_on_hit = 100.;
            }
            let before = w.monsters[0].hp;
            w.damage_monster(0, 400., [0.; 2], 0., false);
            if apply_chill {
                assert!(w.monsters[0].chill_timer > 0.);
            }
            before - w.monsters[0].hp
        };
        let plain = amount(false, false, false);
        assert_eq!(amount(false, false, true), plain);
        let boosted = amount(true, false, false);
        assert!((boosted - plain * 1.10).abs() <= 1.);
        assert_eq!(boosted, amount(false, true, false));
        assert_eq!(boosted, amount(true, true, false));
    }

    #[test]
    fn regen_counts_living_enemies_at_the_boundary_excluding_props() {
        use crate::passives::{Kind, Rule};
        let mut w = encounter();
        Rule {
            class: HeroClass::Necromancer,
            kind: Kind::NearbyRegen,
            value: 0.1,
            secondary: 20.,
            grant: None,
        }
        .apply(&mut w.hero.stats);
        assert_eq!(w.life_per_second(), 0.);
        w.hero.stats.life_regen = 10.;
        w.monsters[0].pos = [62., 66., 20.];
        assert_eq!(w.life_per_second(), 11.);
        let mut second = w.monsters[0].clone();
        second.id += 1;
        second.pos[0] += 0.01;
        w.monsters.push(second);
        assert_eq!(w.life_per_second(), 11.);
        w.monsters[1].pos[0] = 51.;
        assert_eq!(w.life_per_second(), 12.);
        w.monsters[1].behavior = MonsterBehavior::Destructible;
        assert_eq!(w.life_per_second(), 11.);
        w.monsters[0].hp = 0.;
        assert_eq!(w.life_per_second(), 10.);
    }

    #[test]
    fn passive_events_use_actual_blocks_rate_and_impact_distance() {
        use crate::passives::{Kind, Rule};
        let mut w = encounter();
        let install = |w: &mut CombatWorld, class, kind, value, secondary| {
            w.hero.set_class(class, &HashMap::new(), &[]);
            let mut p = PassiveSpec::from_catalog(20, "", "test", 1);
            p.rule = Some(Rule {
                class,
                kind,
                value,
                secondary,
                grant: None,
            });
            w.hero.set_skill_pools(vec![], vec![p]);
            w.hero.recompute_stats(&[]);
        };
        install(&mut w, HeroClass::Crusader, Kind::WrathOnBlock, 6., 0.);
        w.hero.fury = 0.;
        w.hero.stats.block_chance = 100.;
        w.hero.shield_hp = 100.;
        w.hero.invuln_timer = 1.;
        w.apply_damage_to_hero(8.);
        assert_eq!(w.hero.fury, 0.);
        w.hero.invuln_timer = 0.;
        w.apply_damage_to_hero(8.);
        assert_eq!(w.hero.fury, 6.);
        w.hero.stats.block_chance = 0.;
        w.apply_damage_to_hero(8.);
        assert_eq!(w.hero.fury, 6.);
        install(&mut w, HeroClass::Barbarian, Kind::FuryRegen, 2., 1.);
        w.hero.fury = 10.;
        w.step(CombatInput {
            dt: 0.05,
            ..Default::default()
        });
        assert!((w.hero.fury - 10.1).abs() < 0.001);
        install(&mut w, HeroClass::Wizard, Kind::Close, 0.5, 8.);
        w.monsters[0].pos = [55., 50., 0.];
        w.hero.crit_damage = 0.;
        w.damage_monster(0, 100., [0.; 2], 0., false);
        assert!((135.0..=165.).contains(&(1000. - w.monsters[0].hp)));
        let hp = w.monsters[0].hp;
        w.monsters[0].pos[0] = 61.;
        w.damage_monster(0, 100., [0.; 2], 0., false);
        assert!((90.0..=110.).contains(&(hp - w.monsters[0].hp)));
    }

    #[test]
    fn shield_blocks_after_armor_and_before_barriers_and_health() {
        let mut w = encounter();
        w.hero.armor = 120.;
        w.hero.stats.block_chance = 100.;
        w.hero.stats.shield_block = Some(crate::items::ShieldBlock {
            chance_pct: 100.,
            min: 7.,
            delta: 5.,
        });
        w.hero.shield_hp = 8.;
        let hp = w.hero.hp;
        w.apply_damage_to_hero(12.);
        assert_eq!(
            (w.hero.hp, w.hero.shield_hp, w.hero.invuln_timer),
            (hp, 8., 0.)
        );
        w.apply_damage_to_hero(80.);
        assert_eq!(w.hero.shield_hp, 0.);
        assert!((20.0..=25.0).contains(&(hp - w.hero.hp)));
        w.hero.invuln_timer = 0.;
        w.hero.stats.shield_block = None;
        let hp = w.hero.hp;
        w.apply_damage_to_hero(80.);
        assert_eq!(hp - w.hero.hp, 20.);
    }

    #[test]
    fn damage_to_life_uses_only_surviving_unshielded_damage() {
        let mut w = encounter();
        w.hero.hp = 150.;
        w.hero.stats.damage_to_life = 10.;
        w.hero.armor = 120.;
        w.hero.shield_hp = 60.;
        w.apply_damage_to_hero(100.);
        assert_eq!((w.hero.hp, w.hero.shield_hp), (150., 10.));
        w.apply_damage_to_hero(100.);
        assert_eq!(w.hero.hp, 114.); // 40 damage taken, 4 restored
        w.apply_damage_to_hero(100.);
        assert_eq!(w.hero.hp, 114.); // invulnerable
        w.hero.invuln_timer = 0.;
        w.apply_damage_to_hero(230.);
        assert!(!w.hero.is_alive());
    }

    #[test]
    fn status_resistance_rolls_by_source_and_never_cancels_damage() {
        for (affix, root, freeze, resisted) in [
            (EliteAffix::Jailer, 100., 0., true),
            (EliteAffix::Frozen, 100., 0., false),
            (EliteAffix::Frozen, 0., 100., true),
            (EliteAffix::Jailer, 0., 100., false),
        ] {
            let mut w = encounter();
            w.monsters[0].is_elite = true;
            w.monsters[0].affixes.push(affix);
            w.step_monsters(0.01);
            w.hero.stats.root_resist = root;
            w.hero.stats.freeze_resist = freeze;
            w.hero.stats.cc_reduction = 50.;
            let hz = w.hazards[0];
            let hp = w.hero.hp;
            w.step_hazards(hz.delay);
            assert_eq!(w.hero.root_timer, if resisted { 0. } else { hz.tick * 0.5 });
            assert!(w.hero.hp < hp);
        }
    }

    #[test]
    fn on_hit_control_fear_blind_and_chill_change_different_actions() {
        let mut w = encounter();
        w.monsters[0].behavior = MonsterBehavior::Ranged;
        w.monsters[0].move_speed = 10.;
        w.monsters[0].attack_range = 8.;
        w.hero.stats.fear_on_hit = 100.;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        w.step_monsters(0.1);
        assert!(w.monsters[0].pos[0] > 55.);
        assert!(w.enemy_projectiles.is_empty());
        w.hero.stats.fear_on_hit = 0.;
        w.hero.stats.blind_on_hit = 100.;
        w.monsters[0].fear_timer = 0.;
        w.monsters[0].pos[0] = 70.;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        w.step_monsters(0.1);
        assert!(w.monsters[0].pos[0] < 70.);
        assert!(w.enemy_projectiles.is_empty());
        w.step_monsters(0.75);
        assert_eq!(w.enemy_projectiles.len(), 1);

        let mut w = encounter();
        w.monsters[0].move_speed = 10.;
        w.monsters[0].attack_cd = 1.;
        w.hero.stats.chill_on_hit = 100.;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        w.step_monsters(0.1);
        let m = &w.monsters[0];
        assert!((m.pos[0] - 54.3).abs() < 1e-4);
        assert!((m.attack_cd - 0.93).abs() < 1e-4);
        assert_eq!(m.chill_timer, 0.9);
        assert_eq!(m.slow_timer, 0.);
    }

    #[test]
    fn on_hit_control_root_stops_movement_but_allows_attacks() {
        for behavior in [
            MonsterBehavior::Melee,
            MonsterBehavior::Charger,
            MonsterBehavior::Burrower,
            MonsterBehavior::Ranged,
            MonsterBehavior::Goblin,
        ] {
            let mut w = encounter();
            let m = &mut w.monsters[0];
            m.move_speed = 10.;
            m.behavior = behavior;
            m.goblin_escape_timer = 10.;
            m.pos[0] = if behavior == MonsterBehavior::Ranged {
                55.
            } else {
                70.
            };
            if behavior == MonsterBehavior::Charger {
                m.charge_timer = 0.3;
                m.charge_dir = [-1., 0.];
            }
            if behavior == MonsterBehavior::Melee {
                m.is_elite = true;
                m.affixes.push(EliteAffix::Teleporter);
            }
            let pos = m.pos;
            w.hero.stats.immobilize_on_hit = 100.;
            w.damage_monster(0, 1., [0.; 2], 0., false);
            w.step_monsters(0.05);
            w.step_monsters(0.05);
            assert_eq!(w.monsters[0].pos, pos, "{behavior:?}");
            assert_eq!(w.monsters[0].charge_timer, 0.);
            if behavior == MonsterBehavior::Ranged {
                assert_eq!(w.enemy_projectiles.len(), 1);
            }
        }
        let mut w = encounter();
        let m = &mut w.monsters[0];
        m.is_boss = true;
        m.boss_special_cd = 1.;
        m.boss_telegraph = Some(BossTelegraph {
            params: PowerParams::default(),
            pos: w.hero.pos,
            radius: 10.,
            timer: 0.01,
            max_timer: 1.,
            kind: 2,
        });
        let pos = m.pos;
        w.hero.stats.immobilize_on_hit = 100.;
        w.damage_monster(0, 1., [0.; 2], 0., false);
        w.step_monsters(0.05);
        assert_eq!(w.monsters[0].pos, pos);
        assert!(w.monsters[0].boss_telegraph.is_none());
        assert_eq!(w.hero.hp, w.hero.max_hp);
    }

    fn all_control(w: &mut CombatWorld) {
        let s = &mut w.hero.stats;
        s.stun_on_hit = 100.;
        s.freeze_on_hit = 100.;
        s.slow_on_hit = 100.;
        s.fear_on_hit = 100.;
        s.blind_on_hit = 100.;
        s.chill_on_hit = 100.;
        s.immobilize_on_hit = 100.;
        s.knockback_on_hit = 100.;
    }

    fn control_times(m: &MonsterSim) -> [f32; 7] {
        [
            m.stun_timer,
            m.freeze_timer,
            m.slow_timer,
            m.fear_timer,
            m.blind_timer,
            m.chill_timer,
            m.immobilize_timer,
        ]
    }

    #[test]
    fn on_hit_control_refreshes_expires_and_respects_boss_resistance() {
        for boss in [false, true] {
            let mut w = encounter();
            w.monsters[0].is_boss = boss;
            w.monsters[0].boss_special_cd = 5.;
            all_control(&mut w);
            for _ in 0..2 {
                w.damage_monster(0, 1., [0.; 2], 0., false);
            }
            let m = &w.monsters[0];
            let hard = if boss { 0.15 } else { 0.75 };
            let chill = if boss { 0.3 } else { 1. };
            assert_eq!(control_times(m), [hard, hard, 1., hard, hard, chill, hard]);
            assert_eq!(m.pos[0] == 55., boss);
            w.step_monsters(1.1);
            assert_eq!(control_times(&w.monsters[0]), [0.; 7]);
        }
    }

    #[test]
    fn on_hit_control_never_chains_from_splash_or_thorns() {
        let mut w = encounter();
        let mut other = w.monsters[0].clone();
        other.id = w.alloc_id();
        w.monsters.push(other);
        all_control(&mut w);
        w.hero.stats.area_damage = 100.;
        w.rng = 5; // Splash after the critical, jitter and eight control rolls.
        w.damage_monster(0, 10., [0.; 2], 0., false);
        assert!(w.monsters[1].hp < 1000.);
        assert_eq!(control_times(&w.monsters[1]), [0.; 7]);
        assert_eq!(w.monsters[1].pos[0], 55.);

        let mut w = encounter();
        all_control(&mut w);
        w.hero.stats.thorns = 10.;
        let m = &mut w.monsters[0];
        m.attack_range = 8.;
        m.state = AnimState::Attack1;
        m.state_time = MONSTER_ATTACK_HIT_TIME;
        w.step_monsters(0.01);
        assert!(w.monsters[0].hp < 1000.);
        assert_eq!(control_times(&w.monsters[0]), [0.; 7]);
        assert_eq!(w.monsters[0].pos[0], 55.);
    }

    #[test]
    fn armor_and_all_resist_scale_hits_before_shields() {
        let mut w = encounter();
        w.hero.armor = 100.;
        w.hero.buff_armor_bonus = 20.;
        w.hero.stats.all_resist = 120.;
        w.hero.stats.resist = [120.; 7];
        w.hero.shield_hp = 5.;
        w.apply_damage_to_hero(80.);
        assert_eq!(w.hero.shield_hp, 0.);
        assert_eq!(w.hero.max_hp - w.hero.hp, 15.);
        w.hero.invuln_timer = 0.;
        w.apply_damage_to_hero(2.);
        assert_eq!(w.hero.max_hp - w.hero.hp, 15.5);
    }

    #[test]
    fn melee_boss_mitigation_can_fully_prevent_a_hit() {
        let mut w = encounter();
        let m = &mut w.monsters[0];
        m.is_boss = true;
        m.boss_special_cd = 1.;
        m.attack_range = 8.;
        m.state = AnimState::Attack1;
        m.state_time = MONSTER_ATTACK_HIT_TIME;
        w.hero.stats.elite_reduction = 100.;
        w.step_monsters(0.01);
        assert!(w.monsters[0].attack_hit_done);
        assert_eq!(w.hero.hp, w.hero.max_hp);
        assert_eq!(w.hero.invuln_timer, 0.);
    }

    #[test]
    fn typed_thorns_only_reach_live_attackers_after_actual_damage() {
        let mut w = encounter();
        w.monsters[0].behavior = MonsterBehavior::Ranged;
        w.step_monsters(0.01);
        let shot = w.enemy_projectiles[0].clone();
        let mut other = w.monsters[0].clone();
        other.id = w.alloc_id();
        w.monsters.push(other);
        w.hero.stats.fire_thorns = 40.;
        w.hero.stats.holy_thorns = 20.;
        w.hero.stats.element_damage[1] = 50.;
        w.hero.stats.element_damage[6] = 100.;
        w.hero.stats.element_damage[3] = 90.;
        assert_eq!(w.hero.stats.retaliation_damage(), 100.);
        w.hero.crit_damage = 0.;
        w.hero.stats.stun_on_hit = 100.;
        w.hero.shield_hp = 300.;
        w.step_enemy_projectiles(0.01);
        assert_eq!(w.monsters[0].hp, 1000.);
        w.hero.shield_hp = 0.;
        let mut blocked = shot.clone();
        blocked.source = Some(MonsterSource {
            id: w.monsters[1].id,
            element: Some(COLD),
            elite: false,
        });
        w.hero.stats.element_reduction[COLD] = 100.;
        w.enemy_projectiles = vec![shot.clone(), shot.clone(), blocked];
        w.step_enemy_projectiles(0.01);
        assert!((890.0..=910.0).contains(&w.monsters[0].hp));
        assert_eq!(control_times(&w.monsters[0]), [0.; 7]);
        assert_eq!(w.monsters[1].hp, 1000.);
        w.monsters.remove(0);
        w.hero.invuln_timer = 0.;
        w.enemy_projectiles.push(shot);
        w.step_enemy_projectiles(0.01);
        assert_eq!(w.monsters[0].hp, 1000.);
    }

    #[test]
    fn mixed_missiles_keep_sources_and_use_defenses_at_impact() {
        let mut w = encounter();
        w.monsters[0].behavior = MonsterBehavior::Ranged;
        let mut elite = w.monsters[0].clone();
        elite.id = w.alloc_id();
        elite.is_elite = true;
        w.monsters.push(elite);
        w.step_monsters(0.01);
        assert_eq!(w.enemy_projectiles.len(), 2);
        for (p, m) in w.enemy_projectiles.iter().zip(&w.monsters) {
            assert_eq!(p.source.unwrap().id, m.id);
        }
        w.monsters.clear();
        w.hero.stats.elite_reduction = 50.;
        w.hero.stats.missile_reduction = 50.;
        w.hero.stats.melee_reduction = 100.;
        w.hero.stats.all_resist = 120.;
        w.hero.stats.element_reduction = [100.; 7];
        w.step_enemy_projectiles(0.01);
        assert_eq!(w.hero.max_hp - w.hero.hp, (92. + 46.) * 0.25);
    }

    #[test]
    fn affix_resistance_and_control_are_independent() {
        for (affix, element, root) in [
            (EliteAffix::Frozen, Some(3), true),
            (EliteAffix::Arcane, Some(5), false),
            (EliteAffix::Molten, Some(1), false),
            (EliteAffix::Jailer, None, true),
        ] {
            let mut w = encounter();
            w.monsters[0].is_elite = true;
            w.monsters[0].affixes.push(affix);
            w.step_monsters(0.01);
            let hz = w.hazards[0];
            assert_eq!(hz.source.unwrap().id, w.monsters[0].id);
            w.monsters.clear();
            w.hero.stats.all_resist = 120.;
            w.hero.stats.elite_reduction = 50.;
            w.hero.stats.cc_reduction = 50.;
            w.hero.stats.element_reduction = [100.; 7];
            if let Some(i) = element {
                w.hero.stats.element_reduction[i] = 50.;
            }
            w.step_hazards(hz.delay);
            let raw = hz.damage * if hz.delay >= 0.3 { 1.35 } else { 1. };
            let expected = raw * if element.is_some() { 0.125 } else { 0.25 };
            assert!(
                (w.hero.max_hp - w.hero.hp - expected).abs() < 0.001,
                "{affix:?}"
            );
            assert_eq!(w.hero.root_timer, if root { hz.tick * 0.5 } else { 0. });
            let walk = CombatInput {
                move_x: 1.,
                dt: 0.05,
                ..Default::default()
            };
            w.step(walk);
            assert_eq!(w.hero.pos[0] == 50., root);
            for _ in 0..8 {
                w.step(walk);
            }
            assert!(w.hero.pos[0] > 50.);
        }
    }

    #[test]
    fn explosion_keeps_its_dead_source_without_guessing_fire() {
        let mut w = encounter();
        w.monsters[0].is_elite = true;
        w.monsters[0].behavior = MonsterBehavior::Exploder;
        w.damage_monster(0, 2000., [0.; 2], 0., false);
        let hz = w.hazards[0];
        assert_eq!(hz.source.unwrap().id, w.monsters[0].id);
        w.monsters.clear();
        w.hero.stats.elite_reduction = 50.;
        w.hero.stats.element_reduction = [100.; 7];
        w.step_hazards(hz.delay);
        assert!((w.hero.max_hp - w.hero.hp - 135. * 1.35 * 0.5).abs() < 0.001);
    }

    #[test]
    fn splash_uses_each_targets_elite_status_once() {
        let mut w = encounter();
        let mut other = w.monsters[0].clone();
        other.id = w.alloc_id();
        w.monsters.push(other);
        w.monsters[0].is_elite = true;
        w.hero.stats.elite_damage = 100.;
        w.hero.stats.area_damage = 100.;
        w.rng = 3; // A splash roll with two noncritical hits.
        w.damage_monster(0, 100., [0.; 2], 0., false);
        assert_eq!(w.procs_fired, 1);
        assert!((180.0..=220.0).contains(&(1000. - w.monsters[0].hp)));
        assert!((90.0..=110.0).contains(&(1000. - w.monsters[1].hp)));
    }

    #[test]
    fn direct_hit_replaces_only_the_selected_rune_and_keeps_equipment_scaling() {
        use crate::skills::WeaponHit;
        let mut hero = HeroSim::new([0.; 3]);
        let mut skill = hero.skills[0].clone();
        skill.elements = Some([2, 0, 4, 1, 5, 3]);
        skill.dmg_formula = "2.0".into();
        let old = hero.skill_damage_mult(&skill, 0, 1.);
        skill.hits[4] = Some(WeaponHit {
            formula: 7,
            coefficient: 9.5,
        });
        hero.stats.element_damage[5] = 50.;
        assert_eq!(hero.skill_damage_mult(&skill, 0, 1.), old);
        assert_eq!(hero.skill_damage_mult(&skill, 4, 1.), 14.25);
        assert_eq!(skill.weapon_hit(9), None);
        skill.effect = SkillEffect::Projectile {
            count: 2,
            spread_rad: 0.,
            speed: 1.,
            range: 1.,
            dmg_mult: 1.,
            radius: 1.,
            pierce: false,
            homing: false,
        };
        assert!(skill.weapon_hit(4).is_some());
        skill.effect = SkillEffect::GroundDot {
            cast_range: 10.,
            radius: 5.,
            dmg_mult: 1.,
            tick: 0.5,
            duration: 3.,
            delay: 0.,
            slow_frac: 0.,
        };
        assert!(skill.weapon_hit(4).is_none());
    }

    #[test]
    fn direct_contacts_use_the_paid_coefficient_once_per_target() {
        use crate::skills::WeaponHit;
        for effect in [
            encounter().hero.skills[0].effect,
            SkillEffect::CrowdControl {
                range: 15.,
                dmg_mult: 1.,
                freeze_secs: 0.,
                stun_secs: 1.,
                slow_secs: 0.,
                pull: false,
            },
            SkillEffect::Projectile {
                count: 1,
                spread_rad: 0.,
                speed: 30.,
                range: 40.,
                dmg_mult: 1.,
                radius: 2.,
                pierce: true,
                homing: false,
            },
            SkillEffect::Dash {
                speed: 30.,
                duration: 0.5,
                dmg_mult: 1.,
                invuln: false,
                knockback: 0.,
            },
        ] {
            let mut w = encounter();
            w.hero.yaw = 0.;
            w.hero.damage_base = 20.;
            w.hero.crit_damage = 0.;
            w.hero.stats.element_damage[4] = 25.;
            let mut skill = w.hero.skills[0].clone();
            skill.effect = effect;
            skill.elements = Some([0, 0, 0, 0, 0, 4]);
            skill.hits[5] = Some(WeaponHit {
                formula: 12,
                coefficient: 10.,
            });
            let mut other = w.monsters[0].clone();
            other.id += 1;
            w.monsters.push(other);
            w.resolve_cast(&skill, 5, true);
            skill.hits[5] = None;
            w.hero.skill_runes[0] = 0;
            for _ in 0..10 {
                w.step_projectiles(0.025);
                w.step_hero(CombatInput::default(), 0.025);
            }
            for m in &w.monsters {
                // 20 * 10 * 1.25 with the ordinary +/-10% damage variation.
                assert!(
                    (225.0..=275.).contains(&(m.max_hp - m.hp)),
                    "{effect:?} {}",
                    m.hp
                );
            }
        }
    }

    #[test]
    fn elemental_gear_tracks_the_source_variant_even_for_base_and_late_runes() {
        let mut hero = HeroSim::new([0.; 3]);
        let mut skill = hero.skills[0].clone();
        skill.elements = Some([0, 4, 1, 5, 6, 2]);
        let labels = ["物理", "毒素", "火焰", "奥术", "神圣", "闪电"];
        for (rune, expected) in [0, 4, 1, 5, 6, 2].into_iter().enumerate() {
            assert_eq!(skill.rune_style(rune as u8).4, labels[rune]);
            for i in 0..7 {
                hero.stats.element_damage = [0.; 7];
                hero.stats.element_damage[i] = 50.;
                let scale = rune_modifier(rune as u8, skill.color).1;
                let actual = hero.skill_damage_mult(&skill, rune as u8, 1.);
                assert!((actual - scale * if i == expected { 1.5 } else { 1. }).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn only_single_element_runes_receive_matching_bonuses() {
        let mut hero = HeroSim::new([0.; 3]);
        let spec = &hero.skills[0];
        hero.stats.element_damage = [90., 10., 20., 30., 40., 50., 60.];
        hero.stats.elite_damage = 100.;
        for (rune, bonus) in [1., 1.1, 1.3, 1.2, 1., 1.].into_iter().enumerate() {
            let base = rune_modifier(rune as u8, spec.color).1;
            assert!((hero.skill_damage_mult(spec, rune as u8, 1.) - base * bonus).abs() < 1e-5);
        }
    }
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

    fn loot_world(rows: &str) -> CombatWorld {
        let mut w = CombatWorld::new(NavWorld::default(), "test".into(), [0.; 3], None);
        w.drop_policy = DropPolicy::parse(&format!(
            "slots 1 0 0 0 0 0 0 0 0 0 0 0 0\nnormal 1 0 0 0 0\nelite 1 0 0 0 0\nequipment 0 0\n{rows}"
        )).unwrap();
        w.gem_defs = [9, 5]
            .into_iter()
            .map(|item_level| crate::items::GemDef {
                id: format!("gem-{item_level}"),
                name: format!("Gem {item_level}"),
                item_level,
                effects: vec![],
            })
            .collect();
        w
    }

    #[test]
    fn legacy_burst_rows_keep_seeded_rewards_and_draw_order() {
        // Equipment disabled in this old policy. Seed 5 drops a globe and
        // a gem for both sources, plus a reagent for the elite.
        for (elite, gold, draws) in [(false, 531, 9), (true, 1485, 8)] {
            let mut w = loot_world("");
            w.hero.level = 61;
            w.rng = 5;
            let mut expected_rng = w.rng;
            for _ in 0..draws {
                CombatWorld::draw_u32(&mut expected_rng);
            }
            w.spawn_loot_burst(w.hero.pos, elite);
            assert!(matches!(w.drops[0].kind, DropKind::Gold(n) if n == gold));
            assert!(matches!(w.drops[1].kind, DropKind::HealthGlobe(0.28)));
            assert_eq!(w.hero.inventory.materials.deaths_breath, u32::from(elite));
            assert_eq!(w.hero.inventory.gem_count("gem-9"), 1);
            assert_eq!(w.rng, expected_rng);
        }
    }

    #[test]
    fn custom_bursts_apply_gold_globes_and_only_unlocked_rewards() {
        let mut w = loot_world(
            "gold 10 2 200 150 100 100\nglobe 100 0 25\ndeaths_breath 5 100\ngems 0 100",
        );
        w.hero.level = 4;
        w.hero.shrine_buff = Some((ShrineKind::Fortune, 1.));
        w.hero.stats.gold_find = 50.;
        w.hero.stats.globe_chance = 100.;
        w.spawn_loot_burst(w.hero.pos, true);
        assert_eq!(w.drops.len(), 1);
        assert!(matches!(w.drops[0].kind, DropKind::Gold(81)));
        assert_eq!(w.hero.inventory.materials.deaths_breath, 0);
        assert_eq!(w.gems_found, 0);
        assert!(w.hero.inventory.gems.is_empty());

        w.drops.clear();
        w.hero.level = 5;
        w.hero.hp = 10.;
        w.hero.max_hp = 100.;
        w.hero.stats.globe_chance = 0.;
        w.hero.stats.health_globe_bonus = 5.;
        w.spawn_loot_burst(w.hero.pos, false);
        assert!(matches!(w.drops[0].kind, DropKind::Gold(45)));
        assert!(matches!(w.drops[1].kind, DropKind::HealthGlobe(0.25)));
        w.step_drops(false);
        assert_eq!(w.hero.hp, 40.);
        assert_eq!(w.hero.inventory.materials.deaths_breath, 0);
        assert_eq!(w.gems_found, 0);

        w.spawn_loot_burst(w.hero.pos, true);
        assert_eq!(w.hero.inventory.materials.deaths_breath, 1);
        assert_eq!(w.hero.inventory.gem_count("gem-5"), 1);
        w.hero.level = 9;
        w.spawn_loot_burst(w.hero.pos, true);
        assert_eq!(w.hero.inventory.gem_count("gem-9"), 1);
        assert_eq!(w.gems_found, 2);
    }

    #[test]
    fn zero_and_full_burst_rates_override_elite_defaults() {
        let mut w =
            loot_world("gold 0 0 100 100 100 100\nglobe 0 100 100\ndeaths_breath 1 0\ngems 100 0");
        w.hero.level = 8;
        w.spawn_loot_burst(w.hero.pos, false);
        assert!(w.drops.is_empty());
        assert_eq!(w.hero.inventory.gem_count("gem-5"), 1);
        w.spawn_loot_burst(w.hero.pos, true);
        assert_eq!(w.drops.len(), 1);
        assert!(matches!(w.drops[0].kind, DropKind::HealthGlobe(1.)));
        assert_eq!(w.hero.inventory.materials.deaths_breath, 0);
        assert_eq!(w.gems_found, 1);
    }

    #[test]
    fn large_burst_rewards_saturate_in_inventory_and_popup() {
        let mut w = loot_world("gold 4294967295 4294967295 65535 65535 65535 65535\nglobe 0 0 0\ndeaths_breath 65535 100\ngems 100 100");
        w.hero.level = u32::MAX;
        w.hero.inventory.materials.deaths_breath = u32::MAX;
        w.hero.inventory.add_gems("gem-9", u32::MAX);
        w.gems_found = u32::MAX;
        for _ in 0..2 {
            w.spawn_loot_burst(w.hero.pos, true);
        }
        assert!(matches!(w.drops[0].kind, DropKind::Gold(u32::MAX)));
        w.step_drops(false);
        assert_eq!(w.hero.inventory.gold, u32::MAX);
        assert_eq!(w.popups[0].value, i32::MAX);
        assert_eq!(w.hero.inventory.materials.deaths_breath, u32::MAX);
        assert_eq!(w.hero.inventory.gem_count("gem-9"), u32::MAX);
        assert_eq!(w.gems_found, u32::MAX);
    }

    #[test]
    fn ordinary_monsters_cast_loaded_skills_and_report_their_own_death() {
        let mut world = CombatWorld::new(flat_nav(48, 48), "map".into(), [55., 55., 0.], None);
        let table = [MonsterStats {
            max_hp: 20.,
            aggro_range: 100.,
            radius: 1.,
            ..Default::default()
        }];
        world.monster_loadouts = vec![vec![MonsterSkill {
            kind: SkillKind::Buff,
            params: PowerParams::default(),
            range: 100.,
            cooldown: 0.1,
        }]];
        world.spawn_wave_filtered(&table, &[0], 1);
        let id = world.monsters[0].id;
        world.add_encounter(&table, &[0], 1);
        assert_eq!(world.monsters[0].id, id);
        assert_eq!(world.monsters.len(), 2);
        for _ in 0..24 {
            world.step_monsters(1.0 / 30.0);
        }
        let m = &world.monsters[0];
        assert!(!m.is_boss && m.shield_timer > 0.0);
        assert_eq!(world.boss_phases_seen, 0);
        world.damage_monster(0, 1000., [0., 0.], 0., false);
        assert_eq!(world.defeated_kinds, vec![0]);
    }

    #[test]
    fn encounters_and_boss_stay_on_the_arrival_island() {
        let mut nav = flat_nav(8, 8);
        let mut separated = flat_nav(25, 25).tiles.remove(0);
        separated.origin_x = 35.;
        nav.push_tile(separated);
        let mut w = CombatWorld::new(nav, "room".into(), [8., 8., 0.], None);
        let table = [MonsterStats {
            max_hp: 20.,
            radius: 1.,
            ..Default::default()
        }];
        w.add_encounter(&table, &[0], 6);
        w.spawn_boss("test", "Test", 10., 2., 1., 1., 2, Some([40., 8., 0.]));
        let c = w.nav.component(w.hero.pos).unwrap();
        assert_eq!(w.monsters.len(), 7);
        assert!(w.monsters.iter().all(|m| c.contains(m.pos)));
    }

    #[test]
    fn death_burst_waits_for_death_and_uses_the_loaded_coefficient() {
        let mut w = CombatWorld::new(flat_nav(48, 48), "test".into(), [55., 55., 0.], None);
        let stats = [MonsterStats {
            max_hp: 10.,
            damage: 8.,
            aggro_range: 100.,
            radius: 1.,
            ..Default::default()
        }];
        w.monster_loadouts = vec![vec![MonsterSkill {
            kind: SkillKind::DeathBurst,
            range: 12.,
            cooldown: 0.,
            params: PowerParams {
                damage: 1.5,
                element: Some(4),
                ..Default::default()
            },
        }]];
        w.spawn_wave_filtered(&stats, &[0], 1);
        for _ in 0..45 {
            w.step_monsters(1. / 30.);
        }
        assert!(w.monsters[0].boss_telegraph.is_none());
        let expected = w.monsters[0].damage * 1.5;
        w.damage_monster(0, 1000., [0., 0.], 0., false);
        assert_eq!(w.hazards.len(), 1);
        let hz = &w.hazards[0];
        assert_eq!(
            (hz.damage, hz.radius, hz.source.unwrap().element),
            (expected, 12., Some(4))
        );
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
            ..Default::default()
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

    #[test]
    fn shake_hitstop_and_decal_cap() {
        let nav = flat_nav(20, 20);
        let mut world = CombatWorld::new(nav, "cathedral".into(), [25.0, 25.0, 0.0], None);

        // Decal ring buffer caps at 36 entries.
        for i in 0..50 {
            world.spawn_decal([i as f32, 0.0, 0.0], 2.5, [0.4, 0.05, 0.05, 0.6], 10.0);
        }
        assert_eq!(world.decals.len(), 36);
        assert!((world.decals[0].pos[0] - 14.0).abs() < 1e-4);

        // Shake triggers non-zero offset and decays cleanly to zero.
        world.trigger_shake(1.5, 0.12);
        let s0 = world.shake_offset(0.05);
        assert!(s0[0].abs() > 1e-4 || s0[1].abs() > 1e-4);

        // Hitstop freezes hero cooldown ticks while still decaying timers.
        world.hero.potion_cd = 3.0;
        world.hitstop_timer = 0.06;
        world.step(CombatInput {
            dt: 0.03,
            ..Default::default()
        });
        assert!((world.hero.potion_cd - 3.0).abs() < 1e-5);
        assert!(world.hitstop_timer > 0.0);

        // Step past hitstop & shake duration.
        for _ in 0..6 {
            world.step(CombatInput {
                dt: 0.03,
                ..Default::default()
            });
        }
        assert_eq!(world.shake_timer, 0.0);
        assert_eq!(world.shake_offset(0.5), [0.0, 0.0]);
        assert!(world.hero.potion_cd < 3.0);
    }

    #[test]
    fn dodge_roll_grants_iframes_and_moves_hero() {
        let nav = flat_nav(30, 30);
        let mut world = CombatWorld::new(nav, "cathedral".into(), [35.0, 35.0, 0.0], None);
        let start_x = world.hero.pos[0];
        let start_hp = world.hero.hp;

        // Flick right stick +X to initiate Switch dodge roll
        world.step(CombatInput {
            dodge_dir: [1.0, 0.0],
            dt: 1.0 / 30.0,
            ..Default::default()
        });
        assert!(world.hero.dodge_timer > 0.0);
        assert!(world.hero.dodge_cd > 0.5);
        assert!(world.hero.invuln_timer >= HERO_DODGE_DURATION);

        // Incoming monster hit during dodge roll is completely negated by i-frames
        world.apply_damage_to_hero(80.0);
        assert_eq!(world.hero.hp, start_hp);

        // Step through the roll and confirm forward displacement
        for _ in 0..12 {
            world.step(CombatInput {
                dt: 1.0 / 30.0,
                ..Default::default()
            });
        }
        assert!(
            world.hero.pos[0] > start_x + 12.0,
            "dodge roll should propel hero forward, moved {}",
            world.hero.pos[0] - start_x
        );
        assert_eq!(world.hero.dodge_timer, 0.0);
    }

    fn test_gear(slot: EquipSlot) -> ItemTemplate {
        ItemTemplate {
            slot,
            id: format!("fixture-{}", slot as u8),
            name: "Test".into(),
            rarity_hint: ItemRarity::Common,
            item_level: 1,
            req_level: 1,
            base_gold: 5,
            app_sno: -1,
            dmg_min: 1.,
            dmg_max: 2.,
            aps: 1.1,
            armor: 3.,
            armor_delta: 0.625,
            affix_slots: vec![],
            intrinsic: vec![],
            type_hashes: vec![],
            usable: true,
        }
    }

    #[test]
    fn damage_bonus_checks_the_type_of_each_target() {
        let hit = |ty| {
            let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [45., 45., 0.], None);
            let table = [MonsterStats {
                monster_type: ty,
                max_hp: 10000.,
                radius: 1.,
                ..Default::default()
            }];
            w.add_encounter(&table, &[0], 1);
            w.hero.stats.damage_vs_type[0] = 100.;
            w.damage_monster(0, 100., [0., 0.], 0., false);
            w.monsters[0].max_hp - w.monsters[0].hp
        };
        let ordinary = hit(None);
        assert_eq!(ordinary, hit(Some(2)));
        assert_eq!(ordinary, hit(Some(-1)));
        assert!((hit(Some(0)) - 2. * ordinary).abs() <= 1.);
    }

    fn hero_with_ring_set(mods: &[(i32, i32, f32)]) -> HeroSim {
        use crate::items::{AffixModifier, SetTier};
        let mut hero = HeroSim::new([0.; 3]);
        let mut catalog = SetCatalog::default();
        for id in ["left", "right"] {
            let t = ItemTemplate {
                id: id.into(),
                rarity_hint: ItemRarity::Legendary,
                dmg_min: 0.,
                dmg_max: 0.,
                armor: 0.,
                armor_delta: 0.,
                ..test_gear(EquipSlot::Ring1)
            };
            catalog.members.insert(t.id.clone(), (7, t.slot));
            let ring =
                try_roll_item_for_slot(&mut 1, 0, 1, t.slot, ItemRarity::Legendary, &[t], &[])
                    .unwrap();
            hero.inventory.add_to_bag(ring);
        }
        let modifiers = mods
            .iter()
            .map(|&(attribute, param, value)| AffixModifier {
                attribute,
                param,
                kind: AffixModifier::kind_for(attribute, param).unwrap(),
                min: value,
                max: value,
            })
            .collect();
        catalog.tiers.insert(
            7,
            vec![SetTier {
                pieces: 2,
                modifiers,
            }],
        );
        hero.set_catalog = Arc::new(catalog);
        hero
    }

    #[test]
    fn legendary_save_uses_current_set_catalog_without_persisting_bonuses() {
        let mut hero = hero_with_ring_set(&[(1208, -1, 12.), (1198, 42, 3.)]);
        for _ in 0..2 {
            hero.inventory
                .equip_from_bag_at_level(0, hero.level)
                .unwrap();
        }
        hero.recompute_stats(&[]);
        let mut save = SaveData::from_json("{}").unwrap();
        save.inventory = hero.inventory.clone();
        let mut loaded = HeroSim::new([0.; 3]);
        loaded.inventory = SaveData::from_json(&save.to_json()).unwrap().inventory;
        assert!(loaded
            .inventory
            .equipped
            .iter()
            .flatten()
            .all(|it| { it.rarity == ItemRarity::Legendary && it.affixes.is_empty() }));
        loaded.recompute_stats(&[]);
        assert_eq!(loaded.stats.strength + 12., hero.stats.strength);
        assert!(loaded.set_powers.is_empty());
        loaded.set_catalog = Arc::clone(&hero.set_catalog);
        loaded.recompute_stats(&[]);
        assert_eq!(loaded.stats, hero.stats);
        assert_eq!(loaded.set_powers, hero.set_powers);
        assert_eq!(loaded.inventory, save.inventory);
    }

    #[test]
    fn fury_and_typed_thorns_from_a_set_follow_equipped_pieces() {
        let mut w = CombatWorld::new(flat_nav(20, 20), "test".into(), [10., 10., 0.], None);
        w.hero = hero_with_ring_set(&[(158, 2, 2.), (339, 1, 10.), (339, 6, 20.)]);
        w.hero.class = HeroClass::Barbarian;
        for _ in 0..2 {
            w.hero
                .inventory
                .equip_from_bag_at_level(0, w.hero.level)
                .unwrap();
        }
        w.hero.recompute_stats(&[]);
        assert_eq!(w.hero.stats.resource_for(HeroClass::Barbarian).regen, 2.);
        assert_eq!(w.hero.stats.resource_for(HeroClass::Monk).regen, 0.);
        assert_eq!(w.hero.stats.retaliation_damage(), 30.);
        w.hero.fury = 10.;
        w.step(CombatInput {
            dt: 0.02,
            ..Default::default()
        });
        assert!((w.hero.fury - 10.01).abs() < 1e-5);
        assert!(w.hero.inventory.unequip_slot(EquipSlot::Ring1));
        w.hero.recompute_stats(&[]);
        assert_eq!(w.hero.stats.retaliation_damage(), 0.);
        w.step(CombatInput {
            dt: 0.02,
            ..Default::default()
        });
        assert!((w.hero.fury - 9.98).abs() < 1e-5);
    }

    #[test]
    fn set_comparison_matches_equipping_and_removing_the_second_ring() {
        let mut hero = hero_with_ring_set(&[
            (1208, -1, 10.),
            (135, -1, 25.),
            (126, -1, 4.),
            (152, 7, 5.),
            (244, 1, 18.),
        ]);
        hero.class = HeroClass::Crusader;
        hero.inventory
            .equip_from_bag_at_level(0, hero.level)
            .unwrap();
        hero.recompute_stats(&[]);
        let before = hero.stats;
        let mut locked = hero.inventory.bag[0].clone();
        locked.req_level = 2;
        let delta = hero.compare_item(&locked);
        assert_eq!(
            (delta.dmg_pct, delta.tough_pct, delta.recov_pct),
            (0., 0., 0.)
        );
        let up = hero.compare_item(&hero.inventory.bag[0]);
        assert!(up.dmg_pct > 0. && up.tough_pct > 0. && up.recov_pct > 0.);
        assert_eq!(hero.stats, before);
        hero.inventory
            .equip_from_bag_at_level(0, hero.level)
            .unwrap();
        let inventory = hero.inventory.clone();
        hero.recompute_stats(&[]);
        let after = hero.stats;
        assert_eq!(after.strength, before.strength + 10.);
        assert_eq!(after.max_hp, before.max_hp * 1.25);
        assert_eq!(after.element_damage[1], 18.);
        assert_eq!(hero.max_fury, hero.class.resource_max() + 5.);
        for (a, b, delta) in [
            (before.dps, after.dps, up.dmg_pct),
            (before.toughness(), after.toughness(), up.tough_pct),
            (before.recovery(), after.recovery(), up.recov_pct),
        ] {
            assert!((delta - (b - a) / a * 100.).abs() < 1e-4);
        }
        let mut replacement = inventory.equipped_at(EquipSlot::Ring1).unwrap().clone();
        replacement.template_id = "ordinary".into();
        replacement.rarity = ItemRarity::Set;
        let down = hero.compare_item(&replacement);
        assert!(down.dmg_pct < 0. && down.tough_pct < 0. && down.recov_pct < 0.);
        hero.recompute_stats(&[]);
        assert_eq!(hero.stats, after);
        assert_eq!(hero.inventory, inventory);
        assert!(hero.inventory.unequip_slot(EquipSlot::Ring2));
        hero.recompute_stats(&[]);
        assert_eq!(hero.stats, before);
    }

    #[test]
    fn set_power_cost_stacks_with_item_and_global_discounts_once_for_the_matching_cast() {
        let mut w = CombatWorld::new(flat_nav(20, 20), "test".into(), [0.; 3], None);
        w.hero = hero_with_ring_set(&[(1198, 42, 3.), (740, -1, 25.), (1200, 42, 2.)]);
        w.hero.inventory.bag[0].affixes.push(ItemAffix {
            kind: crate::items::AffixKind::PowerResourceReduction,
            power_sno: 42,
            value: 1.,
        });
        for _ in 0..2 {
            w.hero
                .inventory
                .equip_from_bag_at_level(0, w.hero.level)
                .unwrap();
            w.hero.recompute_stats(&[]);
        }
        let mut spec = w.hero.skills[0].clone();
        spec.power_sno = 42;
        spec.cooldown = 8.;
        spec.resource_delta = -20.;
        spec.effect = SkillEffect::Buff {
            duration: 1.,
            dmg_bonus: 0.,
            armor_bonus: 0.,
            speed_bonus: 0.,
            shield_frac: 0.,
        };
        w.hero.skills[3] = spec.clone();
        w.hero.skills[4] = spec.clone();
        w.hero.skills[4].power_sno = 43;
        w.hero.recompute_stats(&[]);
        // Flat reductions first, then the hero-wide percentage: (20 - 1 - 3) * 0.75.
        w.hero.fury = 12.;
        assert!(w.hero.is_skill_ready(3));
        assert!(!w.hero.is_skill_ready(4));
        w.hero.skills.swap(3, 4);
        assert!(!w.hero.is_skill_ready(3));
        assert!(w.try_cast_instant_skill(4, false, 0., 0.));
        assert_eq!((w.hero.fury, w.hero.skill_cds[4]), (0., 6.));
        assert!(w.hero.inventory.unequip_slot(EquipSlot::Ring2));
        w.hero.recompute_stats(&[]);
        assert_eq!(w.hero.bonuses(&spec).cost, 1.);
        assert_eq!(w.hero.bonuses(&spec).cooldown, 0.);
        assert_eq!(w.hero.stats.resource_cost_reduction, 0.);
    }

    #[test]
    fn modifiers_match_the_actual_cast_and_survive_delayed_damage() {
        use crate::items::{AffixKind as K, ItemAffix};
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        let mut spec = w.hero.skills[0].clone();
        spec.power_sno = 4444;
        spec.cooldown = 8.;
        spec.resource_delta = -12.;
        spec.effect = SkillEffect::GroundDot {
            cast_range: 12.,
            radius: 7.,
            dmg_mult: 1.,
            tick: 0.5,
            duration: 3.,
            delay: 0.,
            slow_frac: 0.,
        };
        let mut other = spec.clone();
        other.power_sno = 4445;
        w.hero.skills[3] = spec.clone();
        w.hero.skills[4] = other.clone();
        w.item_templates.push(test_gear(EquipSlot::Chest));
        let mut gear = w.catalog_reward(None, ItemRarity::Common).unwrap();
        let original = w.hero.skill_damage_mult(&spec, 0, 1.);
        for (kind, value) in [
            (K::PowerDamagePct, 25.),
            (K::PowerResourceReduction, 3.),
            (K::PowerCooldownReduction, 2.),
            (K::PowerDurationIncrease, 1.),
            (K::PowerCritPct, 7.),
        ] {
            gear.affixes.push(ItemAffix {
                kind,
                value,
                power_sno: spec.power_sno,
            });
        }
        w.hero.inventory.equipped[EquipSlot::Chest as usize] = Some(gear);
        w.hero.fury = 9.;
        assert!(w.hero.is_skill_ready(3));
        assert!(!w.hero.is_skill_ready(4));
        assert_eq!(w.hero.skill_damage_mult(&spec, 0, 1.), original * 1.25);
        assert_eq!(w.hero.skill_damage_mult(&other, 0, 1.), original);
        assert!(w.try_cast_instant_skill(3, false, 0., 0.));
        assert_eq!((w.hero.fury, w.hero.skill_cds[3]), (0., 6.));
        w.hero.skills[3] = other;
        w.hero.inventory.equipped[EquipSlot::Chest as usize] = None;
        assert_eq!(w.hero.skill_damage_mult(&spec, 0, 1.), original);
        assert_eq!(w.hazards[0].duration, 4.);
        assert!((w.hazards[0].crit_bonus - 0.07).abs() < 1e-6);
    }

    #[test]
    fn full_bag_preserves_quest_reward_and_missing_gear_is_not_invented() {
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [45., 45., 0.], None);
        let initial = w.hero.inventory.gold;
        assert!(w.grant_quest_reward(1, 5, ItemRarity::Rare).is_none());
        assert_eq!((w.hero.xp, w.hero.inventory.gold), (1, initial + 5));
        w.item_templates.push(test_gear(EquipSlot::Chest));
        let gear = w.catalog_reward(None, ItemRarity::Rare).unwrap();
        while !w.hero.inventory.is_bag_full() {
            w.hero.inventory.add_to_bag(gear.clone());
        }
        let item = w.grant_quest_reward(1, 5, ItemRarity::Rare).unwrap();
        assert_eq!(w.drops.len(), 1);
        assert!(matches!(&w.drops[0].kind, DropKind::Item(it) if it == &item));
    }

    #[test]
    fn treasure_goblin_flees_and_drops_loot_fountain() {
        let nav = flat_nav(40, 40);
        let mut world = CombatWorld::new(nav, "weeping_hollow".into(), [45.0, 45.0, 0.0], None);
        world.item_templates = EquipSlot::ALL.into_iter().map(test_gear).collect();
        for (slot, rarity) in [
            (EquipSlot::Weapon, ItemRarity::Legendary),
            (EquipSlot::Chest, ItemRarity::Set),
        ] {
            world.item_templates.push(ItemTemplate {
                id: format!("bonus-{slot:?}"),
                rarity_hint: rarity,
                ..test_gear(slot)
            });
        }
        let gid = world
            .spawn_treasure_goblin(0, Some([57.0, 45.0, 0.0]))
            .expect("goblin should spawn on walkable nav");
        let start_dist = (world.monsters[0].pos[0] - world.hero.pos[0])
            .hypot(world.monsters[0].pos[1] - world.hero.pos[1]);
        // Step 1.5s -> goblin alerts, giggles, flees further away, and drops trail gold
        for _ in 0..45 {
            world.step(CombatInput {
                dt: 1.0 / 30.0,
                ..Default::default()
            });
        }
        let g = world.monsters.iter().find(|m| m.id == gid).unwrap();
        assert!(g.goblin_alerted);
        let fled_dist = (g.pos[0] - world.hero.pos[0]).hypot(g.pos[1] - world.hero.pos[1]);
        assert!(
            fled_dist > start_dist + 12.0,
            "goblin should flee from hero (start={start_dist:.1}, fled={fled_dist:.1})"
        );
        assert!(
            world
                .drops
                .iter()
                .any(|d| matches!(d.kind, DropKind::Gold(_))),
            "fleeing goblin should drop gold trail"
        );
        assert!(world.sound_events.contains(&SoundEvent::GoblinGiggle));

        // Slay the goblin -> huge loot fountain with guaranteed Legendary + Set + Rare + Gold!
        let idx = world.monsters.iter().position(|m| m.id == gid).unwrap();
        world.drops.clear();
        world.damage_monster(idx, 9999.0, [1.0, 0.0], 0.0, false);
        let leg_cnt = world
            .drops
            .iter()
            .filter(|d| matches!(&d.kind, DropKind::Item(it) if it.rarity == ItemRarity::Legendary))
            .count();
        let item_cnt = world
            .drops
            .iter()
            .filter(|d| matches!(&d.kind, DropKind::Item(_)))
            .count();
        let gold_cnt = world
            .drops
            .iter()
            .filter(|d| matches!(&d.kind, DropKind::Gold(_)))
            .count();
        assert!(leg_cnt >= 1, "goblin must drop at least 1 Legendary item");
        assert!(item_cnt >= 4, "goblin loot fountain must drop >= 4 items");
        assert!(
            gold_cnt >= 4,
            "goblin loot fountain must drop >= 4 gold piles"
        );
        assert!(world.sound_events.contains(&SoundEvent::GoblinDeath));
    }

    #[test]
    fn on_hit_passives_slow_stun_weaken_and_boost_speed_cleanly() {
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [45., 45., 0.], None);
        w.spawn_monster(MonsterStats::default(), 0, [50., 45., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.monsters[0].damage = 100.;
        w.monsters[0].behavior = MonsterBehavior::Melee;
        // 1. DemonHunter Thrill of the Hunt + Hot Pursuit + Cull the Weak
        w.hero.class = HeroClass::DemonHunter;
        w.hero.stats.passives.hatred_spender_slow = Some((0.8, 2.0));
        w.hero.stats.passives.hit_move_speed = Some((0.2, 4.0));
        w.damage_with_meta(
            0,
            100.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(0),
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(w.monsters[0].slow_timer, 0.);
        assert_eq!((w.hero.hit_speed_timer, w.hero.hit_speed_bonus), (4.0, 0.2));
        w.damage_with_meta(
            0,
            100.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(0),
                hatred_spender: true,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(
            (w.monsters[0].slow_timer, w.monsters[0].slow_frac),
            (2.0, 0.8)
        );

        // 2. Wizard Arcane Slow & Lightning Stun respect exact element
        w.monsters[0].slow_timer = 0.;
        w.monsters[0].slow_frac = 0.;
        w.monsters[0].stun_timer = 0.;
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.arcane_slow = Some((0.8, 2.0));
        w.hero.stats.passives.lightning_stun = Some((1.0, 1.5));
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(1), // Fire: neither Arcane nor Lightning
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(w.monsters[0].slow_timer, 0.);
        assert_eq!(w.monsters[0].stun_timer, 0.);
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(5), // Arcane
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(
            (w.monsters[0].slow_timer, w.monsters[0].slow_frac),
            (2.0, 0.8)
        );
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(2), // Lightning
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(w.monsters[0].stun_timer, 1.5);

        // 3. WitchDoctor Bad Medicine (Poison) & Monk Resolve weaken outgoing damage
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.poison_weaken = Some((0.25, 5.0));
        assert_eq!(w.monsters[0].outgoing_damage(), 100.);
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(0),
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(w.monsters[0].weaken_timer, 0.);
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(4), // Poison
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(
            (w.monsters[0].weaken_timer, w.monsters[0].weaken_frac),
            (5.0, 0.25)
        );
        assert_eq!(w.monsters[0].outgoing_damage(), 75.);

        w.monsters[0].weaken_timer = 0.;
        w.monsters[0].weaken_frac = 0.;
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.damage_weaken = Some((0.2, 4.0));
        w.damage_with_meta(
            0,
            10.,
            [0.; 2],
            0.,
            false,
            HitMeta {
                crit_bonus: 0.,
                element: Some(0),
                hatred_spender: false,
                from_summon: false,
                power_sno: 0,
            },
        );
        assert_eq!(
            (w.monsters[0].weaken_timer, w.monsters[0].weaken_frac),
            (4.0, 0.2)
        );
        assert_eq!(w.monsters[0].outgoing_damage(), 80.);

        // Destructibles never trigger Hot Pursuit or debuffs.
        w.monsters[0].behavior = MonsterBehavior::Destructible;
        w.monsters[0].weaken_timer = 0.;
        w.monsters[0].weaken_frac = 0.;
        w.hero.hit_speed_timer = 0.;
        w.hero.hit_speed_bonus = 0.;
        w.hero.stats.passives.hit_move_speed = Some((0.2, 4.0));
        w.damage_with_meta(0, 10., [0.; 2], 0., false, HitMeta::default());
        assert_eq!(w.hero.hit_speed_timer, 0.);
        assert_eq!(w.monsters[0].weaken_timer, 0.);
    }

    #[test]
    fn multi_projectile_volley_hits_each_monster_at_most_once() {
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [45., 45., 0.], None);
        w.spawn_monster(MonsterStats::default(), 0, [49., 45., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.hero.yaw = 0.;
        let mut spec = HeroClass::DemonHunter.build_six_skills(&Default::default())[1].clone();
        spec.effect = SkillEffect::Projectile {
            count: 5,
            spread_rad: 0.05,
            speed: 45.,
            range: 40.,
            dmg_mult: 3.6,
            radius: 3.5,
            pierce: false,
            homing: false,
        };
        w.hero.skills[1] = spec.clone();
        w.hero.crit_chance = 0.;
        let hp_before = w.monsters[0].hp;
        w.fire_skill_effect(&spec, 0, None);
        assert_eq!(w.projectiles.len(), 5);
        for _ in 0..10 {
            w.step_projectiles(0.05);
        }
        let dealt = hp_before - w.monsters[0].hp;
        let single_max = (w.hero_effective_damage() * 3.6 * 1.12 * 1.15).ceil() + 2.;
        assert!(
            dealt > 0. && dealt <= single_max,
            "volley should hit monster once, dealt={dealt} single_max={single_max}"
        );
    }

    #[test]
    fn stat_resource_proximity_conflag_and_standalone_passives_behave_accurately() {
        use crate::passives::{Kind, Rule};
        // 1. Steady Aim: active when no enemy within 10 yards, disabled when enemy closes in.
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [10., 10., 0.], None);
        w.spawn_monster(MonsterStats::default(), 0, [30., 10., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.hero.crit_chance = 0.;
        w.rng = 12345;
        w.damage_monster(0, 100., [1., 0.], 0., false);
        let base_dealt = 10_000. - w.monsters[0].hp;

        w.monsters[0].hp = 10_000.;
        w.hero.stats.passives.steady_aim = Some((100., 0.2));
        w.rng = 12345;
        w.damage_monster(0, 100., [1., 0.], 0., false);
        let far_dealt = 10_000. - w.monsters[0].hp;
        assert!(
            far_dealt > base_dealt * 1.15,
            "far={far_dealt} base={base_dealt}"
        );

        // Move enemy within 10 yards -> Steady Aim turns off.
        w.monsters[0].pos = [15., 10., 0.];
        w.monsters[0].hp = 10_000.;
        w.rng = 12345;
        w.damage_monster(0, 100., [1., 0.], 0., false);
        let close_dealt = 10_000. - w.monsters[0].hp;
        assert_eq!(close_dealt, base_dealt);

        // 2. Fire Conflagration applies only on Fire (element=1) and boosts crit.
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.fire_conflag = Some((0.06, 3.0));
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                element: Some(3),
                ..HitMeta::default()
            },
        );
        assert_eq!(w.monsters[0].conflag_timer, 0.);
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                element: Some(1),
                ..HitMeta::default()
            },
        );
        assert_eq!(
            (w.monsters[0].conflag_timer, w.monsters[0].conflag_crit),
            (3.0, 0.06)
        );

        // 3. Harmony converts 40% of single-element resist into every OTHER element only.
        let mut s = DerivedStats::default();
        s.resist[1] = 100.; // Fire resist
        Rule {
            class: HeroClass::Monk,
            kind: Kind::Harmony,
            value: 0.4,
            secondary: 0.,
            grant: None,
        }
        .apply(&mut s);
        assert!((s.resist[1] - 100.).abs() < 1e-4);
        assert!((s.resist[0] - 40.).abs() < 1e-4);
        assert!((s.resist[2] - 40.).abs() < 1e-4);
        assert!((s.resist[5] - 40.).abs() < 1e-4);

        // 4. Stand Alone doubles armor with 0 summons and drops by 10% per summon.
        let mut nw = CombatWorld::new(flat_nav(40, 40), "test".into(), [10., 10., 0.], None);
        nw.hero.class = HeroClass::Necromancer;
        nw.hero.armor = 120.;
        nw.hero.hp = 1000.;
        nw.hero.max_hp = 1000.;
        nw.hero.stats.passives.stand_alone = Some((1.0, 0.1));
        nw.apply_resisted_damage_to_hero(360.);
        // Effective armor = 120 * 2.0 = 240 => 360 * 120/(120+240) = 120 dmg
        assert!((1000. - nw.hero.hp - 120.).abs() < 0.01);
    }

    #[test]
    fn batch2_passives_exercise_shield_holy_blood_mantra_minion_and_rigor_mechanics() {
        use crate::items::ShieldBlock;
        use crate::passives::{Kind, Rule};

        // 1. Hold Your Ground adds +30% block only with a shield and sets no_dodge.
        let mut s = DerivedStats::default();
        Rule {
            class: HeroClass::Crusader,
            kind: Kind::HoldYourGround,
            value: 0.3,
            secondary: 0.,
            grant: None,
        }
        .apply(&mut s);
        assert!(s.passives.no_dodge);
        assert_eq!(s.block_chance, 0.);
        s.shield_block = Some(ShieldBlock {
            chance_pct: 20.,
            min: 100.,
            delta: 50.,
        });
        s.block_chance = 20.;
        Rule {
            class: HeroClass::Crusader,
            kind: Kind::HoldYourGround,
            value: 0.3,
            secondary: 0.,
            grant: None,
        }
        .apply(&mut s);
        assert_eq!(s.block_chance, 50.);

        // 2. Galvanizing Ward grants 60% max HP shield after 5s undamaged and resets on hit.
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [10., 10., 0.], None);
        w.hero.class = HeroClass::Wizard;
        w.hero.hp = 1000.;
        w.hero.max_hp = 1000.;
        w.hero.stats.passives.galvanizing_ward = Some((0.6, 5.0));
        for _ in 0..98 {
            w.step(CombatInput {
                dt: 0.05,
                ..Default::default()
            });
        }
        assert_eq!(w.hero.shield_hp, 0.);
        for _ in 0..4 {
            w.step(CombatInput {
                dt: 0.05,
                ..Default::default()
            });
        }
        assert_eq!(w.hero.shield_hp, 600.);
        w.apply_resisted_damage_to_hero(50.);
        assert_eq!(w.hero.no_damage_timer, 0.);

        // 3. Holy Cause heals 1% max HP on Holy (element=6) hit only.
        w.spawn_monster(MonsterStats::default(), 0, [15., 10., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.hero.class = HeroClass::Crusader;
        w.hero.hp = 500.;
        w.hero.max_hp = 1000.;
        w.hero.life_on_hit = 0.;
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.holy_heal_pct = 0.01;
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                element: Some(0),
                ..HitMeta::default()
            },
        );
        assert_eq!(w.hero.hp, 500.);
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                element: Some(6),
                ..HitMeta::default()
            },
        );
        assert_eq!(w.hero.hp, 510.);

        // 4. Blood Ritual splits 20% mana cost into HP and adds 1% max HP/sec regen.
        w.hero.class = HeroClass::WitchDoctor;
        w.hero.hp = 500.;
        w.hero.max_hp = 1000.;
        w.hero.fury = 100.;
        w.hero.stats.life_regen = 0.;
        w.hero.stats.passives = Default::default();
        w.hero.stats.passives.mana_from_hp = 0.2;
        w.hero.stats.passives.max_hp_regen_pct = 0.01;
        assert!((w.life_per_second() - 10.).abs() < 1e-4);
        w.hero.spend(50.);
        assert!((w.hero.fury - 60.).abs() < 1e-4);
        assert!((w.hero.hp - 490.).abs() < 1e-4);

        // 5. Blood is Power reduces active cooldowns by 20% once after losing 100% max HP.
        w.hero.class = HeroClass::Necromancer;
        w.hero.armor = 0.;
        w.hero.hp = 1000.;
        w.hero.max_hp = 1000.;
        w.hero.shield_hp = 0.;
        w.hero.stats = DerivedStats::default();
        w.hero.stats.passives.blood_is_power = Some((1.0, 0.2));
        w.hero.skill_cds[1] = 10.;
        w.hero.blood_cd_reduced = [false; ACTIVE_SKILL_SLOTS];
        w.apply_resisted_damage_to_hero(600.);
        assert_eq!(w.hero.skill_cds[1], 10.);
        w.hero.invuln_timer = 0.;
        w.hero.hp = 1000.;
        w.apply_resisted_damage_to_hero(600.);
        assert!((w.hero.skill_cds[1] - 8.).abs() < 1e-4);
        // Triggering again before recasting does not reduce slot 1 a second time.
        w.hero.invuln_timer = 0.;
        w.hero.hp = 1000.;
        w.apply_resisted_damage_to_hero(999.);
        assert!((w.hero.skill_cds[1] - 8.).abs() < 1e-4);

        // 6. Grisly Tribute heals 10% of life_on_hit on summon hits; Rigor Mortis slows on Poison.
        w.hero.hp = 500.;
        w.hero.max_hp = 1000.;
        w.hero.life_on_hit = 200.;
        w.hero.stats.passives.minion_loh_pct = 0.1;
        w.hero.stats.passives.rigor_mortis = Some((0.3, 5.0));
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                element: Some(4),
                from_summon: true,
                ..HitMeta::default()
            },
        );
        assert_eq!(w.hero.hp, 520.);
        assert_eq!(
            (w.monsters[0].rigor_timer, w.monsters[0].rigor_frac),
            (5.0, 0.3)
        );
        w.monsters[0].attack_cd = 1.0;
        w.step_monsters(0.1);
        assert!((w.monsters[0].attack_cd - 0.93).abs() < 1e-4);
    }

    #[test]
    fn power_cooldown_pct_and_resource_pct_scale_target_skill_only() {
        use crate::items::{AffixKind as K, ItemAffix};
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        let mut spec = w.hero.skills[3].clone();
        spec.power_sno = 7777;
        spec.cooldown = 20.;
        spec.resource_delta = -40.;
        let mut other = spec.clone();
        other.power_sno = 7778;
        w.hero.skills[3] = spec.clone();
        w.hero.skills[4] = other.clone();
        w.item_templates.push(test_gear(EquipSlot::Chest));
        let mut gear = w.catalog_reward(None, ItemRarity::Common).unwrap();
        gear.affixes.push(ItemAffix {
            kind: K::PowerCooldownPct,
            value: 50.,
            power_sno: 7777,
        });
        gear.affixes.push(ItemAffix {
            kind: K::PowerResourcePct,
            value: 50.,
            power_sno: 7777,
        });
        w.hero.inventory.equipped[EquipSlot::Chest as usize] = Some(gear);
        w.hero.recompute_stats(&[]);
        w.hero.fury = 20.;
        assert!(w.hero.is_skill_ready(3));
        assert!(!w.hero.is_skill_ready(4));
        assert!(w.try_cast_instant_skill(3, false, 0., 0.));
        assert!((w.hero.fury - 0.).abs() < 1e-4);
        assert!((w.hero.skill_cds[3] - 10.).abs() < 1e-4);
        assert!((w.hero.discounted_base(&spec, 20.) - 10.).abs() < 1e-4);
        assert!((w.hero.discounted_base(&other, 20.) - 20.).abs() < 1e-4);
    }

    #[test]
    fn targeted_passives_scope_bonuses_and_triggers_to_exact_casc_skills() {
        use crate::passives::{Kind, Rule};

        let mk_passive = |sno: i32, class, kind, value, secondary, targets: Vec<(u8, i32)>| {
            let mut p = PassiveSpec::from_catalog(sno, "p", "p", 1);
            p.rule = Some(Rule {
                class,
                kind,
                value,
                secondary,
                grant: None,
            });
            p.targets = targets;
            p
        };

        // 1. Crusader: Blunt (dmg), ToweringShield (group 0 dmg, group 1 CDR), Fanaticism (AS)
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        w.hero
            .set_class(HeroClass::Crusader, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_passive(
                348773,
                HeroClass::Crusader,
                Kind::SkillGroupDamage,
                0.2,
                0.,
                vec![(0, 325216), (0, 266766)],
            ),
            mk_passive(
                356052,
                HeroClass::Crusader,
                Kind::SkillGroupDamageAndCooldown,
                0.2,
                0.3,
                vec![(0, 285903), (1, 268530)],
            ),
            mk_passive(
                357269,
                HeroClass::Crusader,
                Kind::SkillGroupAttackSpeed,
                0.15,
                0.,
                vec![(0, 285903)],
            ),
        ];
        w.hero.equipped_passives = vec![348773, 356052, 357269];
        w.hero.recompute_stats(&[]);
        let mut punish = w.hero.skills[0].clone();
        punish.power_sno = 285903;
        let mut glare = w.hero.skills[3].clone();
        glare.power_sno = 268530;
        let mut other = w.hero.skills[3].clone();
        other.power_sno = 999999;
        assert!((w.hero.bonuses(&punish).damage_pct - 20.).abs() < 1e-4);
        assert_eq!(w.hero.bonuses(&punish).cooldown_pct, 0.);
        assert!((w.hero.bonuses(&glare).cooldown_pct - 30.).abs() < 1e-4);
        assert_eq!(w.hero.bonuses(&glare).damage_pct, 0.);
        assert_eq!(w.hero.bonuses(&other).damage_pct, 0.);
        assert!((w.hero.targeted_attack_speed(285903) - 1.15).abs() < 1e-4);
        assert_eq!(w.hero.targeted_attack_speed(999999), 1.0);

        // 2. Barbarian: NoEscape (>15 yd dmg on target skill only) + EarthenMight (+30 Fury on cast)
        w.hero
            .set_class(HeroClass::Barbarian, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_passive(
                204725,
                HeroClass::Barbarian,
                Kind::DistantSkillDamage,
                0.3,
                15.,
                vec![(0, 353447)],
            ),
            mk_passive(
                361661,
                HeroClass::Barbarian,
                Kind::SkillCastResource,
                30.,
                0.,
                vec![(0, 353447)],
            ),
        ];
        w.hero.equipped_passives = vec![204725, 361661];
        w.hero.recompute_stats(&[]);
        assert_eq!(w.hero.targeted_distant_damage(353447, 15. * 15.), 1.0);
        assert!((w.hero.targeted_distant_damage(353447, 16. * 16.) - 1.3).abs() < 1e-4);
        assert_eq!(w.hero.targeted_distant_damage(999999, 25. * 25.), 1.0);
        w.hero.skills[3].power_sno = 353447;
        w.hero.skills[3].resource_delta = 0.;
        w.hero.skills[3].cooldown = 2.;
        w.hero.fury = 10.;
        assert!(w.try_cast_instant_skill(3, false, 0., 0.));
        assert!((w.hero.fury - 40.).abs() < 1e-4);

        // 3. WitchDoctor: TribalRites (25% CDR) + VisionQuest (+40% mana regen on hit)
        w.hero
            .set_class(HeroClass::WitchDoctor, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_passive(
                208601,
                HeroClass::WitchDoctor,
                Kind::SkillGroupCooldown,
                0.25,
                0.,
                vec![(0, 102573)],
            ),
            mk_passive(
                209041,
                HeroClass::WitchDoctor,
                Kind::SkillHitManaRegen,
                0.4,
                5.,
                vec![(0, 103181)],
            ),
        ];
        w.hero.equipped_passives = vec![208601, 209041];
        w.hero.recompute_stats(&[]);
        let mut dogs = w.hero.skills[3].clone();
        dogs.power_sno = 102573;
        assert!((w.hero.bonuses(&dogs).cooldown_pct - 25.).abs() < 1e-4);
        w.spawn_monster(MonsterStats::default(), 0, [50., 42., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                power_sno: 103181,
                ..HitMeta::default()
            },
        );
        assert_eq!(
            (w.hero.vision_quest_timer, w.hero.vision_quest_bonus),
            (5.0, 0.4)
        );

        // 4. Necromancer: CommanderOfTheDead (group 0 cost, group 1 CDR) + BonePrison (root on hit)
        w.hero
            .set_class(HeroClass::Necromancer, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_passive(
                472962,
                HeroClass::Necromancer,
                Kind::SkillCostAndCooldown,
                0.3,
                0.,
                vec![(0, 453801), (1, 451537)],
            ),
            mk_passive(
                472965,
                HeroClass::Necromancer,
                Kind::SkillHitRoot,
                1.0,
                3.,
                vec![(0, 451490)],
            ),
        ];
        w.hero.equipped_passives = vec![472962, 472965];
        w.hero.recompute_stats(&[]);
        let mut skel = w.hero.skills[3].clone();
        skel.power_sno = 453801;
        let mut golem = w.hero.skills[3].clone();
        golem.power_sno = 451537;
        assert!((w.hero.bonuses(&skel).cost_pct - 30.).abs() < 1e-4);
        assert_eq!(w.hero.bonuses(&skel).cooldown_pct, 0.);
        assert!((w.hero.bonuses(&golem).cooldown_pct - 30.).abs() < 1e-4);
        assert_eq!(w.hero.bonuses(&golem).cost_pct, 0.);
        w.monsters[0].immobilize_timer = 0.;
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                power_sno: 451490,
                ..HitMeta::default()
            },
        );
        assert_eq!(w.monsters[0].immobilize_timer, 3.0);

        // 5. DemonHunter: TacticalAdvantage (+60% move speed for 2s on Vault cast)
        w.hero
            .set_class(HeroClass::DemonHunter, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_passive(
            218385,
            HeroClass::DemonHunter,
            Kind::SkillCastMoveSpeed,
            0.6,
            2.,
            vec![(0, 111215)],
        )];
        w.hero.equipped_passives = vec![218385];
        w.hero.recompute_stats(&[]);
        w.hero.skills[2].power_sno = 111215;
        w.hero.skills[2].resource_delta = 0.;
        w.hero.skills[2].cooldown = 1.;
        assert!(w.try_cast_instant_skill(2, false, 0., 0.));
        assert_eq!(
            (w.hero.cast_speed_timer, w.hero.cast_speed_bonus),
            (2.0, 0.6)
        );
    }

    #[test]
    fn healing_curve_passives_scale_by_hero_level_and_trigger_on_block() {
        use crate::items::{AffixKind as K, ItemAffix};
        use crate::passives::{HealingCurve, Kind, Rule};

        let mut curve: HealingCurve = [0.; 70];
        for (i, slot) in curve.iter_mut().enumerate() {
            *slot = ((i + 1) * 1000) as f32;
        }
        let mk_passive = |sno: i32, class, kind, value, secondary| {
            let mut p = PassiveSpec::from_catalog(sno, "p", "p", 1);
            p.rule = Some(Rule {
                class,
                kind,
                value,
                secondary,
                grant: None,
            });
            p
        };

        // 1. Bloodthirst (Barbarian): 0.0018 * Healing(level) + 1% health_globe_bonus
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        w.hero.set_healing_curve(Some(curve));
        w.hero.level = 70;
        w.item_templates.push(test_gear(EquipSlot::Chest));
        let mut gear = w.catalog_reward(None, ItemRarity::Common).unwrap();
        gear.affixes.push(ItemAffix {
            kind: K::HealthGlobeBonus,
            value: 10_000.,
            power_sno: 0,
        });
        gear.affixes.push(ItemAffix {
            kind: K::LifeOnKill,
            value: 200.,
            power_sno: 0,
        });
        w.hero.inventory.equipped[EquipSlot::Chest as usize] = Some(gear);
        w.hero.passive_pool = vec![mk_passive(
            205217,
            HeroClass::Barbarian,
            Kind::ResourceSpentHeal,
            0.0018,
            0.01,
        )];
        w.hero.equipped_passives = vec![205217];
        w.hero.recompute_stats(&[]);
        // 0.0018 * 70_000 + 0.01 * 10_000 = 126 + 100 = 226
        assert!((w.hero.stats.resources[2].life_per_spent - 226.).abs() < 1e-3);

        // 2. Crusader: Vigilant (regen + 20% non-phys DR) + Renewal (heal on block)
        w.hero
            .set_class(HeroClass::Crusader, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_passive(310626, HeroClass::Crusader, Kind::VigilantRegen, 0.005, 0.2),
            mk_passive(356173, HeroClass::Crusader, Kind::BlockHeal, 0.03, 0.),
        ];
        w.hero.equipped_passives = vec![310626, 356173];
        w.hero.recompute_stats(&[]);
        assert!((w.hero.stats.life_regen - 350.).abs() < 1e-3);
        assert!((w.hero.stats.element_reduction[1] - 20.).abs() < 1e-3);
        assert!((w.hero.stats.passives.heal_on_block - 2100.).abs() < 1e-3);
        w.hero.stats.block_chance = 100.;
        w.hero.max_hp = 10_000.;
        w.hero.hp = 5_000.;
        w.hero.shield_hp = 0.;
        w.hero.armor = 0.;
        w.apply_resisted_damage_to_hero(100.);
        // Block halves 100 -> 50 dmg, Renewal heals +2100 -> 7050
        assert!((w.hero.hp - 7050.).abs() < 1e-2);

        // 3. DemonHunter: Leech (0.0345 * Healing(70) + 75% life_on_kill)
        w.hero
            .set_class(HeroClass::DemonHunter, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_passive(
            439525,
            HeroClass::DemonHunter,
            Kind::LeechLifeOnHit,
            0.0345,
            0.75,
        )];
        w.hero.equipped_passives = vec![439525];
        w.hero.recompute_stats(&[]);
        // 0.0345 * 70_000 + 0.75 * 200 = 2415 + 150 = 2565
        assert!((w.hero.life_on_hit - 2565.).abs() < 1e-3);
    }

    #[test]
    fn combat_and_pet_passives_apply_thresholds_stacks_and_invuln_icd() {
        use crate::passives::{Kind, Rule};

        let mk_p = |sno: i32, class, kind, value, secondary, targets: Vec<(u8, i32)>| {
            let mut p = PassiveSpec::from_catalog(sno, "p", "p", 1);
            p.rule = Some(Rule {
                class,
                kind,
                value,
                secondary,
                grant: None,
            });
            p.targets = targets;
            p
        };

        // 1. Barbarian BerserkerRage (>=95% fury) & Relentless (<35% HP)
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        w.hero.passive_pool = vec![
            mk_p(
                205187,
                HeroClass::Barbarian,
                Kind::HighResourceDamage,
                0.25,
                0.95,
                vec![],
            ),
            mk_p(
                205398,
                HeroClass::Barbarian,
                Kind::LowHealthFuryGuard,
                0.35,
                0.50,
                vec![],
            ),
        ];
        w.hero.equipped_passives = vec![205187, 205398];
        w.hero.recompute_stats(&[]);
        w.spawn_monster(MonsterStats::default(), 0, [48., 42., 0.], 1, false, None);
        w.monsters[0].hp = 10_000.;
        w.monsters[0].max_hp = 10_000.;
        w.hero.crit_chance = 0.;
        w.hero.fury = 50.;
        w.rng = 42;
        w.damage_monster(0, 100., [1., 0.], 0., false);
        let low_fury_dmg = 10_000. - w.monsters[0].hp;
        w.monsters[0].hp = 10_000.;
        w.hero.fury = w.hero.max_fury;
        w.rng = 42;
        w.damage_monster(0, 100., [1., 0.], 0., false);
        let full_fury_dmg = 10_000. - w.monsters[0].hp;
        assert!(full_fury_dmg > low_fury_dmg * 1.2);

        w.hero.max_hp = 1000.;
        w.hero.hp = 300.; // < 35%
        w.hero.fury = 100.;
        w.hero.stats.resources[2].life_per_spent = 10.;
        w.hero.spend(40.); // 50% cost -> spends 20, heals 20 * 10 * 2 = 400
        assert!((w.hero.fury - 80.).abs() < 1e-4);
        assert!((w.hero.hp - 700.).abs() < 1e-4);

        // 2. WitchDoctor ZombieHandler (+20% HP, +1 dog) & MidnightFeast (+50% dmg, +1 dog)
        w.hero
            .set_class(HeroClass::WitchDoctor, &Default::default(), &[]);
        w.hero.recompute_stats(&[]);
        let base_hp = w.hero.max_hp;
        w.hero.passive_pool = vec![
            mk_p(
                208563,
                HeroClass::WitchDoctor,
                Kind::PetHealthAndCap,
                0.20,
                1.0,
                vec![(0, 102573), (1, 30624)],
            ),
            mk_p(
                340909,
                HeroClass::WitchDoctor,
                Kind::PetDamageAndCap,
                0.50,
                1.0,
                vec![(0, 102573), (1, 30624)],
            ),
        ];
        w.hero.equipped_passives = vec![208563, 340909];
        w.hero.recompute_stats(&[]);
        assert!((w.hero.max_hp - base_hp * 1.20).abs() < 1.0);
        assert_eq!(w.hero.targeted_pet_mods(102573), (1.20, 1.50, 2));
        assert_eq!(w.hero.targeted_pet_mods(30624), (1.20, 1.50, 0));

        // 3. Wizard ArcaneDynamo (5 signature casts -> +60% next cast) & ElementalExposure (4 elements)
        w.hero
            .set_class(HeroClass::Wizard, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_p(
                208823,
                HeroClass::Wizard,
                Kind::SignatureEmpower,
                0.60,
                5.0,
                vec![],
            ),
            mk_p(
                342326,
                HeroClass::Wizard,
                Kind::ElementalExposure,
                0.05,
                5.0,
                vec![],
            ),
        ];
        w.hero.equipped_passives = vec![208823, 342326];
        w.hero.recompute_stats(&[]);
        w.hero.skills[0].category = 3;
        w.hero.skills[0].cooldown = 0.;
        w.hero.skills[3].category = 4;
        w.hero.skills[3].resource_delta = 0.;
        w.hero.skills[3].cooldown = 0.5;
        for _ in 0..5 {
            w.hero.skill_cds[0] = 0.;
            assert!(w.begin_cast(0).is_some());
        }
        assert_eq!(w.hero.dynamo_stacks, 5);
        assert!(w.begin_cast(3).is_some());
        assert_eq!(w.hero.dynamo_stacks, 0);
        assert!((w.hero.dynamo_armed - 0.60).abs() < 1e-4);
        for elem in [1, 2, 3, 5] {
            w.damage_with_meta(
                0,
                10.,
                [1., 0.],
                0.,
                false,
                HitMeta {
                    element: Some(elem),
                    ..HitMeta::default()
                },
            );
        }
        assert_eq!(
            w.monsters[0]
                .exposure_timers
                .iter()
                .filter(|&&t| t > 0.)
                .count(),
            4
        );

        // 4. DemonHunter NumbingTraps weakens on target skill or chilled target
        w.hero
            .set_class(HeroClass::DemonHunter, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_p(
            218398,
            HeroClass::DemonHunter,
            Kind::SkillOrChillWeaken,
            0.25,
            5.0,
            vec![(0, 77546)],
        )];
        w.hero.equipped_passives = vec![218398];
        w.hero.recompute_stats(&[]);
        w.monsters[0].weaken_timer = 0.;
        w.monsters[0].weaken_frac = 0.;
        w.damage_with_meta(
            0,
            10.,
            [1., 0.],
            0.,
            false,
            HitMeta {
                power_sno: 77546,
                ..HitMeta::default()
            },
        );
        assert_eq!(
            (w.monsters[0].weaken_timer, w.monsters[0].weaken_frac),
            (5.0, 0.25)
        );

        // 5. Necromancer Rathma's Shield grants 4s invuln with 60s ICD
        w.hero
            .set_class(HeroClass::Necromancer, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_p(
            472910,
            HeroClass::Necromancer,
            Kind::SkillCastInvuln,
            4.0,
            60.0,
            vec![(0, 465839)],
        )];
        w.hero.equipped_passives = vec![472910];
        w.hero.recompute_stats(&[]);
        w.hero.skills[3].power_sno = 465839;
        w.hero.skills[3].resource_delta = 0.;
        w.hero.skills[3].cooldown = 0.5;
        w.hero.invuln_timer = 0.;
        assert!(w.begin_cast(3).is_some());
        assert!((w.hero.invuln_timer - 4.0).abs() < 1e-4);
        assert!((w.hero.rathma_shield_cd - 60.0).abs() < 1e-4);
        w.hero.invuln_timer = 0.;
        w.hero.skill_cds[3] = 0.;
        assert!(w.begin_cast(3).is_some());
        assert_eq!(w.hero.invuln_timer, 0.);
    }

    #[test]
    fn multi_param_cheat_death_globe_kill_still_and_lord_commander_work() {
        use crate::passives::{Kind, Rule};

        let mk_p =
            |sno: i32, class, kind, value, secondary, extra: [f32; 2], targets: Vec<(u8, i32)>| {
                let mut p = PassiveSpec::from_catalog(sno, "p", "p", 1);
                p.rule = Some(Rule {
                    class,
                    kind,
                    value,
                    secondary,
                    grant: None,
                });
                p.extra = extra;
                p.targets = targets;
                p
            };

        // 1. Cheat-death: Monk NearDeathExperience triggers once, respects 60s ICD
        let mut w = CombatWorld::new(flat_nav(40, 40), "test".into(), [42., 42., 0.], None);
        w.hero.set_class(HeroClass::Monk, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_p(
            156484,
            HeroClass::Monk,
            Kind::CheatDeathNearDeath,
            0.35,
            2.0,
            [60.0, 0.0],
            vec![],
        )];
        w.hero.equipped_passives = vec![156484];
        w.hero.recompute_stats(&[]);
        w.hero.max_hp = 1000.;
        w.hero.hp = 100.;
        w.hero.armor = 0.;
        w.apply_resisted_damage_to_hero(500.);
        assert!(w.hero.is_alive());
        assert!((w.hero.hp - 350.).abs() < 1e-2);
        assert!((w.hero.invuln_timer - 2.0).abs() < 1e-2);
        assert!((w.hero.cheat_death_cd - 60.0).abs() < 1e-2);
        // Second lethal hit while on ICD kills the hero
        w.hero.invuln_timer = 0.;
        w.apply_resisted_damage_to_hero(1000.);
        assert!(!w.hero.is_alive());

        // 2. Crusader Lord Commander (3 target groups)
        w.hero
            .set_class(HeroClass::Crusader, &Default::default(), &[]);
        w.hero.passive_pool = vec![mk_p(
            348741,
            HeroClass::Crusader,
            Kind::TripleSkillGroupBonus,
            0.25,
            0.35,
            [0.20, 0.0],
            vec![(0, 243853), (1, 284876), (2, 330729)],
        )];
        w.hero.equipped_passives = vec![348741];
        w.hero.recompute_stats(&[]);
        let mut s0 = w.hero.skills[2].clone();
        s0.power_sno = 243853;
        let mut s1 = w.hero.skills[3].clone();
        s1.power_sno = 284876;
        let mut s2 = w.hero.skills[3].clone();
        s2.power_sno = 330729;
        assert!((w.hero.bonuses(&s0).cooldown_pct - 25.).abs() < 1e-3);
        assert!((w.hero.bonuses(&s1).cooldown_pct - 35.).abs() < 1e-3);
        assert!((w.hero.bonuses(&s2).damage_pct - 20.).abs() < 1e-3);

        // 3. WitchDoctor GraveInjustice (nearby kill restores HP/Mana and cuts CDs) + GruesomeFeast (globe)
        w.hero
            .set_class(HeroClass::WitchDoctor, &Default::default(), &[]);
        w.hero.passive_pool = vec![
            mk_p(
                218191,
                HeroClass::WitchDoctor,
                Kind::NearbyDeathRestore,
                0.01,
                20.0,
                [1.0, 0.0],
                vec![],
            ),
            mk_p(
                208594,
                HeroClass::WitchDoctor,
                Kind::GlobeManaIntStacks,
                0.10,
                0.10,
                [15.0, 5.0],
                vec![],
            ),
        ];
        w.hero.equipped_passives = vec![218191, 208594];
        w.hero.recompute_stats(&[]);
        w.hero.max_hp = 1000.;
        w.hero.hp = 500.;
        w.hero.fury = 100.;
        w.hero.skill_cds[3] = 5.0;
        w.spawn_monster(MonsterStats::default(), 0, [46., 42., 0.], 1, false, None);
        w.monsters[0].hp = 10.;
        w.resolve_monster_damage(0, 50., None);
        assert!((w.hero.hp - 510.).abs() < 1e-2);
        assert!((w.hero.skill_cds[3] - 4.0).abs() < 1e-2);
        w.drops.push(GroundDrop {
            id: 999,
            pos: w.hero.pos,
            kind: DropKind::HealthGlobe(0.1),
            age: 0.0,
        });
        w.step_drops(false);
        assert_eq!(w.hero.feast_stacks, 1);
        assert!((w.hero.feast_timer - 15.0).abs() < 1e-2);
    }
}
