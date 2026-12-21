//! All 7 playable hero classes, generic `SkillEffect` execution primitives backed by
//! real `Power` SNO IDs, and elite monster affixes backed by `GameBalance::MonsterAffixes`.

use std::collections::HashMap;

use crate::combat::AnimState;

/// Total active skill slots on the Switch/Console action bar (`A / X / B / R1 / L2 / R2`).
pub const ACTIVE_SKILL_SLOTS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HeroClass {
    Barbarian = 0,
    DemonHunter = 1,
    Wizard = 2,
    WitchDoctor = 3,
    Monk = 4,
    Crusader = 5,
    Necromancer = 6,
}

impl HeroClass {
    pub const ALL: [Self; 7] = [
        Self::Barbarian,
        Self::DemonHunter,
        Self::Wizard,
        Self::WitchDoctor,
        Self::Monk,
        Self::Crusader,
        Self::Necromancer,
    ];

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::DemonHunter,
            2 => Self::Wizard,
            3 => Self::WitchDoctor,
            4 => Self::Monk,
            5 => Self::Crusader,
            6 => Self::Necromancer,
            _ => Self::Barbarian,
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "barb" | "barbarian" | "野蛮人" => Some(Self::Barbarian),
            "dh" | "demonhunter" | "demon_hunter" | "demon-hunter" | "猎魔人" => {
                Some(Self::DemonHunter)
            }
            "wiz" | "wizard" | "魔法师" | "法师" => Some(Self::Wizard),
            "wd" | "witchdoctor" | "witch_doctor" | "witch-doctor" | "巫医" => {
                Some(Self::WitchDoctor)
            }
            "monk" | "武僧" => Some(Self::Monk),
            "cru" | "crusader" | "x1_crusader" | "圣教军" => Some(Self::Crusader),
            "necro" | "necromancer" | "p6_necro" | "死灵法师" | "死灵" => {
                Some(Self::Necromancer)
            }
            _ => None,
        }
    }

    /// Canonical `GameBalance::Heroes` identifier.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Barbarian => "Barbarian",
            Self::DemonHunter => "DemonHunter",
            Self::Wizard => "Wizard",
            Self::WitchDoctor => "WitchDoctor",
            Self::Monk => "Monk",
            Self::Crusader => "Crusader",
            Self::Necromancer => "Necromancer",
        }
    }

    pub const fn name_zh(self) -> &'static str {
        match self {
            Self::Barbarian => "野蛮人",
            Self::DemonHunter => "猎魔人",
            Self::Wizard => "魔法师",
            Self::WitchDoctor => "巫医",
            Self::Monk => "武僧",
            Self::Crusader => "圣教军",
            Self::Necromancer => "死灵法师",
        }
    }

    /// Primary attribute index: `0 = Strength`, `1 = Dexterity`, `2 = Intelligence`.
    pub const fn primary_attr_idx(self) -> u8 {
        match self {
            Self::Barbarian | Self::Crusader => 0,
            Self::DemonHunter | Self::Monk => 1,
            Self::Wizard | Self::WitchDoctor | Self::Necromancer => 2,
        }
    }

    pub const fn primary_attr_zh(self) -> &'static str {
        match self.primary_attr_idx() {
            0 => "力量",
            1 => "敏捷",
            _ => "智力",
        }
    }

    /// Base `[str, dex, int, vit]` and per-level `[str, dex, int, vit]`.
    pub const fn base_and_growth_stats(self) -> ([f32; 4], [f32; 4]) {
        match self {
            Self::Barbarian => ([10.0, 8.0, 8.0, 9.0], [3.0, 1.0, 1.0, 2.0]),
            Self::DemonHunter => ([8.0, 10.0, 8.0, 9.0], [1.0, 3.0, 1.0, 2.0]),
            Self::Wizard => ([8.0, 8.0, 10.0, 9.0], [1.0, 1.0, 3.0, 2.0]),
            Self::WitchDoctor => ([8.0, 8.0, 10.0, 9.0], [1.0, 1.0, 3.0, 2.0]),
            Self::Monk => ([8.0, 10.0, 8.0, 9.0], [1.0, 3.0, 1.0, 2.0]),
            Self::Crusader => ([10.0, 8.0, 8.0, 10.0], [3.0, 1.0, 1.0, 2.5]),
            Self::Necromancer => ([8.0, 8.0, 10.0, 9.0], [1.0, 1.0, 3.0, 2.0]),
        }
    }

    pub const fn resource_name_zh(self) -> &'static str {
        match self {
            Self::Barbarian => "怒气",
            Self::DemonHunter => "憎恨",
            Self::Wizard => "奥能",
            Self::WitchDoctor => "法力",
            Self::Monk => "内力",
            Self::Crusader => "圣怒",
            Self::Necromancer => "精华",
        }
    }

    pub const fn resource_max(self) -> f32 {
        match self {
            Self::Barbarian => 100.0,
            Self::DemonHunter => 125.0,
            Self::Wizard => 100.0,
            Self::WitchDoctor => 250.0,
            Self::Monk => 250.0,
            Self::Crusader => 100.0,
            Self::Necromancer => 200.0,
        }
    }

    pub const fn resource_start(self) -> f32 {
        match self {
            Self::Barbarian => 45.0,
            Self::DemonHunter => 125.0,
            Self::Wizard => 100.0,
            Self::WitchDoctor => 250.0,
            Self::Monk => 120.0,
            Self::Crusader => 100.0,
            Self::Necromancer => 120.0,
        }
    }

    pub const fn resource_regen(self) -> f32 {
        match self {
            Self::Barbarian => -1.5,
            Self::DemonHunter => 6.0,
            Self::Wizard => 11.0,
            Self::WitchDoctor => 28.0,
            Self::Monk => 2.5,
            Self::Crusader => 4.0,
            Self::Necromancer => 3.5,
        }
    }

    /// `(dark_rgba, bright_rgba)` for the bottom-right resource globe.
    pub const fn resource_colors(self) -> ([u8; 4], [u8; 4]) {
        match self {
            Self::Barbarian => ([152, 62, 10, 245], [248, 162, 34, 245]),
            Self::DemonHunter => ([142, 22, 42, 245], [244, 68, 92, 245]),
            Self::Wizard => ([88, 28, 168, 245], [188, 96, 255, 245]),
            Self::WitchDoctor => ([24, 62, 168, 245], [68, 148, 255, 245]),
            Self::Monk => ([148, 128, 52, 245], [252, 232, 142, 245]),
            Self::Crusader => ([168, 118, 20, 245], [255, 214, 78, 245]),
            Self::Necromancer => ([18, 118, 116, 245], [76, 232, 218, 245]),
        }
    }

    pub const fn accent_rgba(self) -> [f32; 4] {
        match self {
            Self::Barbarian => [1.0, 0.58, 0.18, 1.0],
            Self::DemonHunter => [0.96, 0.28, 0.36, 1.0],
            Self::Wizard => [0.74, 0.40, 1.0, 1.0],
            Self::WitchDoctor => [0.34, 0.92, 0.44, 1.0],
            Self::Monk => [1.0, 0.90, 0.52, 1.0],
            Self::Crusader => [1.0, 0.82, 0.28, 1.0],
            Self::Necromancer => [0.32, 0.92, 0.86, 1.0],
        }
    }

    pub const fn passive_zh(self) -> (&'static str, &'static str) {
        match self {
            Self::Barbarian => ("无情暴虐", "近战减伤 15%，击杀额外回复 6 怒气"),
            Self::DemonHunter => ("稳固瞄准", "远程投射物伤害提高 12%，移速 +5%"),
            Self::Wizard => ("玻璃大炮", "所有技能伤害提高 15%，奥能回复加快"),
            Self::WitchDoctor => ("午夜盛宴", "召唤物伤害提高 20%，法力充沛"),
            Self::Monk => ("融会贯通", "暴击几率 +4%，近战攻速更快"),
            Self::Crusader => ("坚守阵地", "基础护甲 +12%，体能成长更高"),
            Self::Necromancer => ("精魂魄力", "精华上限 200，号令骸骨额外耐久"),
        }
    }

    pub const fn preferred_combat_range(self) -> f32 {
        match self {
            Self::DemonHunter | Self::Wizard | Self::WitchDoctor => 34.0,
            _ => 14.5,
        }
    }

    /// Build the class's 4 active skills, preferring official `zhCN` titles from `catalog.od3cat`.
    pub fn build_skills(self, power_names: &HashMap<i32, String>) -> [SkillSpec; 4] {
        let mk = |sno: i32,
                  fallback: &str,
                  short: &str,
                  res_delta: f32,
                  res_ps: f32,
                  cd: f32,
                  color: [f32; 4],
                  anim: AnimState,
                  effect: SkillEffect,
                  desc: &'static str| {
            let name = power_names
                .get(&sno)
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| fallback.to_string());
            let short_name = if name.chars().count() <= 3 {
                name.clone()
            } else {
                short.to_string()
            };
            SkillSpec {
                power_sno: sno,
                casts: Default::default(),
                primary_gains: [None; 6],
                elements: None,
                hits: [None; 6],
                name,
                short_name,
                resource_delta: res_delta,
                resource_per_sec: res_ps,
                cooldown: cd,
                color,
                anim,
                effect,
                desc: desc.to_string(),
                dmg_formula: String::new(),
                sf_scalars: [0.0; 8],
                rune_names: default_rune_names(),
                unlock_level: 1,
                category: 0,
            }
        };

        match self {
            Self::Barbarian => [
                mk(
                    80263,
                    "顺劈斩",
                    "顺劈",
                    12.0,
                    0.0,
                    0.0,
                    [1.0, 0.56, 0.20, 1.0],
                    AnimState::Attack1,
                    SkillEffect::MeleeCone {
                        range: 15.5,
                        half_cos: 0.15,
                        dmg_mult: 1.05,
                        knockback: 3.0,
                    },
                    "横扫前方扇形区域内的敌人",
                ),
                mk(
                    96296,
                    "旋风斩",
                    "旋风",
                    0.0,
                    18.0,
                    0.0,
                    [1.0, 0.64, 0.16, 1.0],
                    AnimState::Whirlwind,
                    SkillEffect::ChannelAoe {
                        range: 14.0,
                        dmg_mult: 0.78,
                        tick: 0.20,
                        move_speed_mult: 0.78,
                    },
                    "按住引导高速旋转，持续劈砍周围敌人",
                ),
                mk(
                    97435,
                    "狂暴冲撞",
                    "冲撞",
                    15.0,
                    0.0,
                    2.8,
                    [1.0, 0.80, 0.24, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 86.0,
                        duration: 0.24,
                        dmg_mult: 1.25,
                        invuln: true,
                        knockback: 5.5,
                    },
                    "猛烈突进并撞飞沿途敌人",
                ),
                mk(
                    79446,
                    "大地践踏",
                    "践踏",
                    15.0,
                    0.0,
                    5.5,
                    [0.95, 0.48, 0.18, 1.0],
                    AnimState::Attack2,
                    SkillEffect::CrowdControl {
                        range: 18.0,
                        dmg_mult: 1.15,
                        freeze_secs: 0.0,
                        stun_secs: 2.2,
                        slow_secs: 0.0,
                        pull: true,
                    },
                    "猛踏地面震晕并拉近周围敌人 2.2 秒",
                ),
            ],
            Self::DemonHunter => [
                mk(
                    129215,
                    "追踪箭",
                    "追踪箭",
                    6.0,
                    0.0,
                    0.0,
                    [0.98, 0.36, 0.42, 1.0],
                    AnimState::Attack1,
                    SkillEffect::Projectile {
                        count: 1,
                        spread_rad: 0.0,
                        speed: 78.0,
                        range: 52.0,
                        dmg_mult: 1.05,
                        radius: 1.9,
                        pierce: false,
                        homing: true,
                    },
                    "射出自动追踪敌人的箭矢，回复 6 憎恨",
                ),
                mk(
                    77649,
                    "多重射击",
                    "多重",
                    -22.0,
                    0.0,
                    0.42,
                    [1.0, 0.28, 0.32, 1.0],
                    AnimState::Attack2,
                    SkillEffect::Projectile {
                        count: 5,
                        spread_rad: 0.56,
                        speed: 82.0,
                        range: 46.0,
                        dmg_mult: 0.92,
                        radius: 1.8,
                        pierce: false,
                        homing: false,
                    },
                    "向前方齐射 5 支扇形箭矢",
                ),
                mk(
                    111215,
                    "影轮翻",
                    "翻滚",
                    -10.0,
                    0.0,
                    2.2,
                    [0.86, 0.32, 0.58, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 96.0,
                        duration: 0.22,
                        dmg_mult: 0.65,
                        invuln: true,
                        knockback: 2.0,
                    },
                    "灵巧翻滚位移并在翻滚期间免疫伤害",
                ),
                mk(
                    130831,
                    "复仇之雨",
                    "箭雨",
                    0.0,
                    0.0,
                    6.0,
                    [1.0, 0.32, 0.22, 1.0],
                    AnimState::Attack2,
                    SkillEffect::GroundDot {
                        cast_range: 28.0,
                        radius: 13.5,
                        dmg_mult: 0.72,
                        tick: 0.32,
                        duration: 2.8,
                        delay: 0.20,
                        slow_frac: 0.25,
                    },
                    "在目标区域降下密集箭雨，持续造成伤害",
                ),
            ],
            Self::Wizard => [
                mk(
                    30744,
                    "魔法飞弹",
                    "飞弹",
                    0.0,
                    0.0,
                    0.0,
                    [0.72, 0.44, 1.0, 1.0],
                    AnimState::Attack1,
                    SkillEffect::Projectile {
                        count: 1,
                        spread_rad: 0.0,
                        speed: 74.0,
                        range: 54.0,
                        dmg_mult: 1.05,
                        radius: 2.1,
                        pierce: false,
                        homing: true,
                    },
                    "发射奥术飞弹追踪打击单个目标",
                ),
                mk(
                    69190,
                    "陨石术",
                    "陨石",
                    -32.0,
                    0.0,
                    1.1,
                    [1.0, 0.46, 0.16, 1.0],
                    AnimState::Attack2,
                    SkillEffect::GroundDot {
                        cast_range: 30.0,
                        radius: 13.0,
                        dmg_mult: 1.55,
                        tick: 0.45,
                        duration: 2.4,
                        delay: 0.42,
                        slow_frac: 0.0,
                    },
                    "召唤灼热陨石砸落并留下持续燃烧区域",
                ),
                mk(
                    168344,
                    "传送",
                    "传送",
                    0.0,
                    0.0,
                    3.2,
                    [0.58, 0.48, 1.0, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 135.0,
                        duration: 0.16,
                        dmg_mult: 0.80,
                        invuln: true,
                        knockback: 3.0,
                    },
                    "穿过虚空瞬移一段距离并短暂无敌",
                ),
                mk(
                    30718,
                    "冰霜新星",
                    "冰环",
                    0.0,
                    0.0,
                    5.0,
                    [0.42, 0.82, 1.0, 1.0],
                    AnimState::Attack2,
                    SkillEffect::CrowdControl {
                        range: 19.0,
                        dmg_mult: 1.10,
                        freeze_secs: 2.6,
                        stun_secs: 0.0,
                        slow_secs: 2.0,
                        pull: false,
                    },
                    "释放寒冰冲击波，冻结周围敌人 2.6 秒",
                ),
            ],
            Self::WitchDoctor => [
                mk(
                    103181,
                    "剧毒飞镖",
                    "毒镖",
                    0.0,
                    0.0,
                    0.0,
                    [0.36, 0.94, 0.42, 1.0],
                    AnimState::Attack1,
                    SkillEffect::Projectile {
                        count: 1,
                        spread_rad: 0.0,
                        speed: 74.0,
                        range: 50.0,
                        dmg_mult: 1.05,
                        radius: 1.9,
                        pierce: false,
                        homing: true,
                    },
                    "吹射剧毒飞镖穿透打击目标",
                ),
                mk(
                    70455,
                    "酸蚀之云",
                    "酸云",
                    -58.0,
                    0.0,
                    0.75,
                    [0.48, 0.98, 0.28, 1.0],
                    AnimState::Attack2,
                    SkillEffect::GroundDot {
                        cast_range: 28.0,
                        radius: 13.5,
                        dmg_mult: 0.88,
                        tick: 0.35,
                        duration: 3.2,
                        delay: 0.12,
                        slow_frac: 0.35,
                    },
                    "降下腐蚀酸雨，持续伤害并减速敌人",
                ),
                mk(
                    106237,
                    "灵魂行走",
                    "灵行",
                    0.0,
                    0.0,
                    5.0,
                    [0.36, 0.86, 0.96, 1.0],
                    AnimState::Dash,
                    SkillEffect::Buff {
                        duration: 3.0,
                        dmg_bonus: 0.20,
                        armor_bonus: 18.0,
                        speed_bonus: 0.45,
                        shield_frac: 0.35,
                    },
                    "进入灵魂界，获得护盾与 45% 移速加成",
                ),
                mk(
                    102573,
                    "召唤僵尸犬",
                    "尸犬",
                    -30.0,
                    0.0,
                    6.0,
                    [0.34, 0.88, 0.56, 1.0],
                    AnimState::Attack2,
                    SkillEffect::Summon {
                        count: 2,
                        max_active: 3,
                        duration: 24.0,
                        hp_frac: 0.55,
                        dmg_mult: 0.58,
                        speed: 24.0,
                    },
                    "召唤 2 只僵尸犬协同作战（最多 3 只）",
                ),
            ],
            Self::Monk => [
                mk(
                    95940,
                    "雷光拳",
                    "雷光拳",
                    18.0,
                    0.0,
                    0.0,
                    [0.62, 0.88, 1.0, 1.0],
                    AnimState::Attack1,
                    SkillEffect::MeleeCone {
                        range: 15.0,
                        half_cos: 0.20,
                        dmg_mult: 1.08,
                        knockback: 2.2,
                    },
                    "以雷霆拳风连击前方敌人并产生 18 内力",
                ),
                mk(
                    96033,
                    "金钟破",
                    "金钟破",
                    -45.0,
                    0.0,
                    0.65,
                    [1.0, 0.88, 0.36, 1.0],
                    AnimState::Attack2,
                    SkillEffect::CrowdControl {
                        range: 19.0,
                        dmg_mult: 1.85,
                        freeze_secs: 0.0,
                        stun_secs: 1.1,
                        slow_secs: 0.0,
                        pull: false,
                    },
                    "轰下圣光金钟，重创并震晕敌人",
                ),
                mk(
                    312736,
                    "疾风击",
                    "疾风击",
                    0.0,
                    0.0,
                    2.6,
                    [0.86, 0.96, 1.0, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 105.0,
                        duration: 0.20,
                        dmg_mult: 1.35,
                        invuln: true,
                        knockback: 3.0,
                    },
                    "如疾风般瞬间突进斩击沿途敌人",
                ),
                mk(
                    362102,
                    "幻身诀",
                    "幻身诀",
                    0.0,
                    0.0,
                    7.0,
                    [1.0, 0.92, 0.56, 1.0],
                    AnimState::Attack2,
                    SkillEffect::Summon {
                        count: 1,
                        max_active: 2,
                        duration: 24.0,
                        hp_frac: 0.70,
                        dmg_mult: 0.78,
                        speed: 25.0,
                    },
                    "召唤金色幻身协助战斗（最多 2 名）",
                ),
            ],
            Self::Crusader => [
                mk(
                    285903,
                    "惩罚",
                    "惩罚",
                    10.0,
                    0.0,
                    0.0,
                    [1.0, 0.82, 0.32, 1.0],
                    AnimState::Attack1,
                    SkillEffect::MeleeCone {
                        range: 15.5,
                        half_cos: 0.15,
                        dmg_mult: 1.06,
                        knockback: 3.2,
                    },
                    "挥舞连枷惩戒前方敌人并回复 10 圣怒",
                ),
                mk(
                    266766,
                    "祝福之锤",
                    "祝锤",
                    0.0,
                    16.0,
                    0.0,
                    [1.0, 0.90, 0.38, 1.0],
                    AnimState::Whirlwind,
                    SkillEffect::ChannelAoe {
                        range: 16.5,
                        dmg_mult: 0.86,
                        tick: 0.24,
                        move_speed_mult: 0.76,
                    },
                    "按住持续召唤盘旋圣锤打击四周敌人",
                ),
                mk(
                    243853,
                    "战马冲锋",
                    "战马",
                    0.0,
                    0.0,
                    3.0,
                    [1.0, 0.86, 0.42, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 98.0,
                        duration: 0.26,
                        dmg_mult: 1.15,
                        invuln: true,
                        knockback: 5.0,
                    },
                    "召唤圣光战马冲散敌阵并回复移动优势",
                ),
                mk(
                    273941,
                    "奉献",
                    "奉献",
                    0.0,
                    0.0,
                    6.0,
                    [1.0, 0.92, 0.48, 1.0],
                    AnimState::Attack2,
                    SkillEffect::GroundDot {
                        cast_range: 10.0,
                        radius: 15.0,
                        dmg_mult: 0.82,
                        tick: 0.36,
                        duration: 3.4,
                        delay: 0.05,
                        slow_frac: 0.20,
                    },
                    "净化脚下大地，持续灼烧踏入圣域的敌人",
                ),
            ],
            Self::Necromancer => [
                mk(
                    462198,
                    "恐镰",
                    "恐镰",
                    16.0,
                    0.0,
                    0.0,
                    [0.34, 0.94, 0.86, 1.0],
                    AnimState::Attack1,
                    SkillEffect::MeleeCone {
                        range: 17.0,
                        half_cos: 0.05,
                        dmg_mult: 1.10,
                        knockback: 2.5,
                    },
                    "大范围挥舞骸骨镰刀，回复 16 精华",
                ),
                mk(
                    451490,
                    "骨矛",
                    "骨矛",
                    -22.0,
                    0.0,
                    0.38,
                    [0.72, 0.98, 0.94, 1.0],
                    AnimState::Attack2,
                    SkillEffect::Projectile {
                        count: 1,
                        spread_rad: 0.0,
                        speed: 92.0,
                        range: 56.0,
                        dmg_mult: 1.75,
                        radius: 2.4,
                        pierce: true,
                        homing: false,
                    },
                    "投掷能穿透敌人的锐利骨矛",
                ),
                mk(
                    454090,
                    "鲜血奔行",
                    "血步",
                    0.0,
                    0.0,
                    2.8,
                    [0.92, 0.20, 0.28, 1.0],
                    AnimState::Dash,
                    SkillEffect::Dash {
                        speed: 125.0,
                        duration: 0.17,
                        dmg_mult: 0.90,
                        invuln: true,
                        knockback: 2.5,
                    },
                    "化作血雾瞬间闪现并短暂无敌",
                ),
                mk(
                    453801,
                    "号令骸骨",
                    "骸骨",
                    -30.0,
                    0.0,
                    5.5,
                    [0.28, 0.92, 0.78, 1.0],
                    AnimState::Attack2,
                    SkillEffect::Summon {
                        count: 2,
                        max_active: 4,
                        duration: 26.0,
                        hp_frac: 0.65,
                        dmg_mult: 0.62,
                        speed: 24.0,
                    },
                    "唤起 2 名骸骨战士协同作战（最多 4 名）",
                ),
            ],
        }
    }

    /// Build all 6 active skill slots for the Switch/Console HUD (`A / X / B / R1 / L2 / R2`),
    /// extending the 4 core starters with a defensive Buff (slot 4) and signature Ultimate/AoE (slot 5).
    /// When `HeroSim::set_skill_pools` runs with the packed catalog, slots 4–5 are also enriched or
    /// filled directly from the class's real `SkillKit`.
    pub fn build_six_skills(
        self,
        power_names: &HashMap<i32, String>,
    ) -> [SkillSpec; ACTIVE_SKILL_SLOTS] {
        let [s0, s1, s2, s3] = self.build_skills(power_names);
        let mk_extra = |sno: i32,
                        fallback: &str,
                        short: &str,
                        res_delta: f32,
                        cd: f32,
                        color: [f32; 4],
                        effect: SkillEffect,
                        desc: &'static str| {
            let name = power_names
                .get(&sno)
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| fallback.to_string());
            let short_name = if name.chars().count() <= 3 {
                name.clone()
            } else {
                short.to_string()
            };
            SkillSpec {
                power_sno: sno,
                casts: Default::default(),
                primary_gains: [None; 6],
                elements: None,
                hits: [None; 6],
                name,
                short_name,
                resource_delta: res_delta,
                resource_per_sec: 0.0,
                cooldown: cd,
                color,
                anim: AnimState::Attack2,
                effect,
                desc: desc.to_string(),
                dmg_formula: String::new(),
                sf_scalars: [0.0; 8],
                rune_names: default_rune_names(),
                unlock_level: 1,
                category: 4,
            }
        };
        let (s4, s5) = match self {
            Self::Barbarian => (
                mk_extra(
                    375483,
                    "战吼",
                    "战吼",
                    20.0,
                    8.0,
                    [1.0, 0.78, 0.28, 1.0],
                    SkillEffect::Buff {
                        duration: 9.0,
                        dmg_bonus: 0.22,
                        armor_bonus: 0.30,
                        speed_bonus: 0.14,
                        shield_frac: 0.24,
                    },
                    "发出震天战吼，提升护甲与伤害并回复 20 怒气",
                ),
                mk_extra(
                    79607,
                    "狂战之怒",
                    "狂战",
                    0.0,
                    14.0,
                    [1.0, 0.36, 0.16, 1.0],
                    SkillEffect::Buff {
                        duration: 10.0,
                        dmg_bonus: 0.42,
                        armor_bonus: 0.20,
                        speed_bonus: 0.22,
                        shield_frac: 0.32,
                    },
                    "化身狂战士，短时间内大幅提高伤害、攻速与移速",
                ),
            ),
            Self::DemonHunter => (
                mk_extra(
                    302846,
                    "复仇",
                    "复仇",
                    15.0,
                    12.0,
                    [0.98, 0.28, 0.36, 1.0],
                    SkillEffect::Buff {
                        duration: 9.0,
                        dmg_bonus: 0.36,
                        armor_bonus: 0.22,
                        speed_bonus: 0.16,
                        shield_frac: 0.22,
                    },
                    "化身复仇之影，强化远程伤害并恢复憎恨",
                ),
                mk_extra(
                    130831,
                    "复仇之雨",
                    "箭雨",
                    0.0,
                    9.5,
                    [1.0, 0.48, 0.24, 1.0],
                    SkillEffect::GroundDot {
                        cast_range: 34.0,
                        radius: 15.0,
                        dmg_mult: 1.25,
                        tick: 0.32,
                        duration: 3.0,
                        delay: 0.25,
                        slow_frac: 0.20,
                    },
                    "在目标区域降下密集箭雨持续打击敌人",
                ),
            ),
            Self::Wizard => (
                mk_extra(
                    73223,
                    "寒冰护甲",
                    "冰甲",
                    -18.0,
                    8.0,
                    [0.44, 0.86, 1.0, 1.0],
                    SkillEffect::Buff {
                        duration: 10.0,
                        dmg_bonus: 0.18,
                        armor_bonus: 0.35,
                        speed_bonus: 0.12,
                        shield_frac: 0.30,
                    },
                    "凝聚寒冰屏障保护自身并增强法术威力",
                ),
                mk_extra(
                    134872,
                    "御法者",
                    "御法者",
                    0.0,
                    14.0,
                    [0.74, 0.42, 1.0, 1.0],
                    SkillEffect::Buff {
                        duration: 10.0,
                        dmg_bonus: 0.45,
                        armor_bonus: 0.28,
                        speed_bonus: 0.18,
                        shield_frac: 0.35,
                    },
                    "释放纯净秘法形态，全面强化输出与护盾",
                ),
            ),
            Self::WitchDoctor => (
                mk_extra(
                    106237,
                    "灵行术",
                    "灵行",
                    15.0,
                    7.5,
                    [0.36, 0.94, 0.72, 1.0],
                    SkillEffect::Buff {
                        duration: 6.5,
                        dmg_bonus: 0.18,
                        armor_bonus: 0.32,
                        speed_bonus: 0.28,
                        shield_frac: 0.28,
                    },
                    "进入灵界短时间大幅提升移速并获得护盾",
                ),
                mk_extra(
                    30624,
                    "巨尸",
                    "巨尸",
                    -30.0,
                    11.0,
                    [0.46, 0.92, 0.36, 1.0],
                    SkillEffect::Summon {
                        count: 1,
                        max_active: 3,
                        duration: 28.0,
                        hp_frac: 1.25,
                        dmg_mult: 1.05,
                        speed: 23.0,
                    },
                    "召唤巨型僵尸战士在前线粉碎敌人",
                ),
            ),
            Self::Monk => (
                mk_extra(
                    375049,
                    "救赎真言",
                    "真言",
                    -18.0,
                    8.0,
                    [1.0, 0.90, 0.48, 1.0],
                    SkillEffect::Buff {
                        duration: 9.0,
                        dmg_bonus: 0.20,
                        armor_bonus: 0.38,
                        speed_bonus: 0.14,
                        shield_frac: 0.30,
                    },
                    "吟诵神圣真言，大幅提升全抗与护盾",
                ),
                mk_extra(
                    312307,
                    "灵光悟",
                    "灵光悟",
                    25.0,
                    13.0,
                    [1.0, 0.84, 0.32, 1.0],
                    SkillEffect::Buff {
                        duration: 10.0,
                        dmg_bonus: 0.38,
                        armor_bonus: 0.28,
                        speed_bonus: 0.22,
                        shield_frac: 0.30,
                    },
                    "进入灵光悟境界，回复内力并强化攻防",
                ),
            ),
            Self::Crusader => (
                mk_extra(
                    291804,
                    "钢铁之肤",
                    "铁肤",
                    0.0,
                    8.5,
                    [0.92, 0.86, 0.56, 1.0],
                    SkillEffect::Buff {
                        duration: 7.0,
                        dmg_bonus: 0.16,
                        armor_bonus: 0.45,
                        speed_bonus: 0.12,
                        shield_frac: 0.40,
                    },
                    "皮肤硬化如精钢，吸收大量伤害",
                ),
                mk_extra(
                    269032,
                    "阿卡拉特勇士",
                    "勇士",
                    20.0,
                    14.0,
                    [1.0, 0.86, 0.28, 1.0],
                    SkillEffect::Buff {
                        duration: 10.0,
                        dmg_bonus: 0.40,
                        armor_bonus: 0.36,
                        speed_bonus: 0.18,
                        shield_frac: 0.34,
                    },
                    "圣光降临，全面增强伤害、护甲与圣怒回复",
                ),
            ),
            Self::Necromancer => (
                mk_extra(
                    466857,
                    "白骨护甲",
                    "骨甲",
                    15.0,
                    7.5,
                    [0.34, 0.94, 0.88, 1.0],
                    SkillEffect::Buff {
                        duration: 9.0,
                        dmg_bonus: 0.22,
                        armor_bonus: 0.36,
                        speed_bonus: 0.14,
                        shield_frac: 0.32,
                    },
                    "撕裂敌人骸骨环绕自身形成强力护盾",
                ),
                mk_extra(
                    465839,
                    "亡者领域",
                    "亡域",
                    0.0,
                    14.0,
                    [0.28, 0.86, 0.82, 1.0],
                    SkillEffect::CrowdControl {
                        range: 24.0,
                        dmg_mult: 1.45,
                        freeze_secs: 2.6,
                        stun_secs: 0.0,
                        slow_secs: 3.5,
                        pull: false,
                    },
                    "展开冰寒亡者领域，冻结周围全部敌人",
                ),
            ),
        };
        [s0, s1, s2, s3, s4, s5]
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SkillEffect {
    MeleeCone {
        range: f32,
        half_cos: f32,
        dmg_mult: f32,
        knockback: f32,
    },
    Projectile {
        count: u8,
        spread_rad: f32,
        speed: f32,
        range: f32,
        dmg_mult: f32,
        radius: f32,
        pierce: bool,
        homing: bool,
    },
    ChannelAoe {
        range: f32,
        dmg_mult: f32,
        tick: f32,
        move_speed_mult: f32,
    },
    GroundDot {
        cast_range: f32,
        radius: f32,
        dmg_mult: f32,
        tick: f32,
        duration: f32,
        delay: f32,
        slow_frac: f32,
    },
    Dash {
        speed: f32,
        duration: f32,
        dmg_mult: f32,
        invuln: bool,
        knockback: f32,
    },
    Buff {
        duration: f32,
        dmg_bonus: f32,
        armor_bonus: f32,
        speed_bonus: f32,
        shield_frac: f32,
    },
    CrowdControl {
        range: f32,
        dmg_mult: f32,
        freeze_secs: f32,
        stun_secs: f32,
        slow_secs: f32,
        pull: bool,
    },
    Summon {
        count: u8,
        max_active: u8,
        duration: f32,
        hp_frac: f32,
        dmg_mult: f32,
        speed: f32,
    },
}

impl SkillEffect {
    pub fn single_hit(self) -> bool {
        matches!(
            self,
            Self::MeleeCone { .. }
                | Self::Dash { .. }
                | Self::CrowdControl { .. }
                | Self::Projectile { .. }
        )
    }

    pub const fn kind_label_zh(self) -> &'static str {
        match self {
            Self::MeleeCone { .. } => "近战扇形",
            Self::Projectile { .. } => "远程投射",
            Self::ChannelAoe { .. } => "引导范围",
            Self::GroundDot { .. } => "地面区域",
            Self::Dash { .. } => "位移突进",
            Self::Buff { .. } => "增益护盾",
            Self::CrowdControl { .. } => "群体控制",
            Self::Summon { .. } => "召唤协同",
        }
    }

    pub const fn base_dmg_mult(self) -> f32 {
        match self {
            Self::MeleeCone { dmg_mult, .. }
            | Self::Projectile { dmg_mult, .. }
            | Self::ChannelAoe { dmg_mult, .. }
            | Self::GroundDot { dmg_mult, .. }
            | Self::Dash { dmg_mult, .. }
            | Self::CrowdControl { dmg_mult, .. }
            | Self::Summon { dmg_mult, .. } => dmg_mult,
            Self::Buff { dmg_bonus, .. } => 1.0 + dmg_bonus,
        }
    }
}

pub fn default_rune_names() -> [String; 5] {
    [
        "符文 A".to_string(),
        "符文 B".to_string(),
        "符文 C".to_string(),
        "符文 D".to_string(),
        "符文 E".to_string(),
    ]
}

/// Verified cast inputs for one rune. Missing fields retain the older
/// simulation settings. An explicit zero is a valid free cast or no cooldown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CastValues {
    pub cost: Option<f32>,
    pub first_hit: Option<f32>,
    pub cooldown: Option<f32>,
}

/// Primary resource generated by one action, before class passives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimaryGain {
    pub amount: f32,
    pub on_hit: bool,
}

impl PrimaryGain {
    pub fn valid(self) -> bool {
        self.amount.is_finite() && self.amount > 0. && self.amount <= 100.
    }
}

/// Coefficient of one direct weapon hit. Do not apply this to a tick or
/// individual members of a volley. Keep the original formula index for audit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeaponHit {
    pub formula: u8,
    pub coefficient: f32,
}

impl WeaponHit {
    pub fn valid(self) -> bool {
        self.formula < 64 && (0.25..=150.).contains(&self.coefficient)
    }
}

#[derive(Clone, Debug)]
pub struct SkillSpec {
    pub power_sno: i32,
    /// Base skill followed by rune variants A through E.
    pub casts: [CastValues; 6],
    pub primary_gains: [Option<PrimaryGain>; 6],
    /// Physical, fire, lightning, cold, poison, arcane or holy, by variant.
    pub elements: Option<[u8; 6]>,
    pub hits: [Option<WeaponHit>; 6],
    pub name: String,
    pub short_name: String,
    /// Positive generates resource on cast/hit; negative consumes resource on cast.
    pub resource_delta: f32,
    /// Resource drained per second for `ChannelAoe`.
    pub resource_per_sec: f32,
    pub cooldown: f32,
    pub color: [f32; 4],
    pub anim: AnimState,
    pub effect: SkillEffect,
    pub desc: String,
    /// Optional inline D3 `Power` formula string (e.g. `SF_4 + 0.5`) evaluated via `formula.rs`.
    pub dmg_formula: String,
    /// Extracted numeric `SF_*` scalar floats from the `Power` `TagMap`.
    pub sf_scalars: [f32; 8],
    /// Localized rune names for Runes A..E (`rune` index `1..=5`).
    pub rune_names: [String; 5],
    pub unlock_level: u8,
    pub category: i32,
}

impl SkillSpec {
    pub fn weapon_hit(&self, rune: u8) -> Option<WeaponHit> {
        if !self.effect.single_hit() {
            return None;
        }
        self.hits
            .get(usize::from(rune))
            .copied()
            .flatten()
            .filter(|v| v.valid())
    }

    pub fn element(&self, rune: u8) -> Option<usize> {
        if let Some(row) = self.elements {
            let code = usize::from(*row.get(usize::from(rune)).unwrap_or(&row[0]));
            return (code < 7).then_some(code);
        }
        // Old catalogs have only the three unambiguous global rune tints.
        match rune {
            1 => Some(1),
            2 => Some(3),
            3 => Some(2),
            _ => None,
        }
    }

    /// Keep offline scalar tuning separate from the source damage type.
    pub fn rune_style(&self, rune: u8) -> ([f32; 4], f32, f32, f32, &'static str) {
        let mut style = rune_modifier(rune, self.color);
        if self.elements.is_some() {
            if let Some(i) = self.element(rune) {
                let (rgb, label) = [
                    ([0.85, 0.82, 0.76], "物理"),
                    ([1., 0.36, 0.12], "火焰"),
                    ([0.62, 0.68, 1.], "闪电"),
                    ([0.36, 0.84, 1.], "冰霜"),
                    ([0.52, 0.96, 0.40], "毒素"),
                    ([0.84, 0.42, 1.], "奥术"),
                    ([1., 0.88, 0.42], "神圣"),
                ][i];
                if rune != 0 {
                    for (channel, (value, color)) in style.0.iter_mut().zip(rgb).enumerate() {
                        *value = (self.color[channel] * 0.42 + color * 0.58).clamp(0., 1.);
                    }
                }
                style.4 = label;
            }
        }
        style
    }

    pub fn cast(&self, rune: u8) -> CastValues {
        self.casts
            .get(usize::from(rune))
            .copied()
            .unwrap_or(self.casts[0])
    }

    /// A zero cost may explicitly clear an inferred cost. Keep existing
    /// charges and legacy hit grants authoritative on conflicting rows.
    pub(crate) fn primary_gain(&self, rune: u8) -> Option<PrimaryGain> {
        let gain = self
            .primary_gains
            .get(usize::from(rune))
            .copied()
            .flatten()?;
        let input = self.cast(rune);
        (gain.valid()
            && input.cost.unwrap_or_default() == 0.
            && input.first_hit.is_none()
            && self.resource_per_sec == 0.
            && matches!(
                self.effect,
                SkillEffect::MeleeCone { .. } | SkillEffect::Projectile { .. }
            ))
        .then_some(gain)
    }

    pub fn cast_delta(&self, rune: u8) -> f32 {
        if let Some(gain) = self.primary_gain(rune) {
            return gain.amount;
        }
        let input = self.cast(rune);
        input
            .cost
            .map(|cost| -cost)
            .or(input.first_hit)
            .unwrap_or(self.resource_delta)
    }
}

#[derive(Clone, Debug)]
pub struct PassiveSpec {
    pub power_sno: i32,
    pub rule: Option<crate::passives::Rule>,
    /// Optional `(group, active_skill_sno)` bindings from `PSKT` for skill-targeted passives.
    pub targets: Vec<(u8, i32)>,
    /// Optional extra parameters from `PSKE` for 3- and 4-parameter passives.
    pub extra: [f32; 2],
    pub name: String,
    pub unlock_level: u8,
    /// `0 = +8% dmg`, `1 = +10% armor`, `2 = +4% crit`, `3 = +6% move/regen`.
    pub kind: u8,
}

impl PassiveSpec {
    pub fn from_catalog(
        power_sno: i32,
        internal_name: &str,
        display_name: &str,
        unlock_level: u8,
    ) -> Self {
        let low = internal_name.to_ascii_lowercase();
        let kind = if low.contains("armor")
            || low.contains("tough")
            || low.contains("nerve")
            || low.contains("blur")
            || low.contains("harmony")
            || low.contains("resolve")
            || low.contains("shield")
            || low.contains("iron")
            || low.contains("def")
            || low.contains("vital")
            || low.contains("jungle")
            || low.contains("indestructible")
        {
            1
        } else if low.contains("crit")
            || low.contains("sharpshooter")
            || low.contains("ruthless")
            || low.contains("weaponsmaster")
            || low.contains("archery")
            || low.contains("serrated")
            || low.contains("prec")
            || low.contains("seize")
        {
            2
        } else if low.contains("speed")
            || low.contains("fleet")
            || low.contains("tactical")
            || low.contains("evocation")
            || low.contains("astral")
            || low.contains("blood")
            || low.contains("spirit")
            || low.contains("exalted")
            || low.contains("boon")
            || low.contains("pound")
            || low.contains("unforgiving")
        {
            3
        } else {
            (power_sno.unsigned_abs() % 4) as u8
        };
        let name = if display_name.trim().is_empty() {
            internal_name.to_string()
        } else {
            display_name.to_string()
        };
        Self {
            power_sno,
            name,
            unlock_level: unlock_level.max(1),
            rule: None,
            targets: Vec::new(),
            extra: [0.0; 2],
            kind,
        }
    }

    pub fn desc_zh(&self) -> String {
        if let Some(rule) = self.rule {
            return format!("公式 · {}", rule.description());
        }
        match self.kind {
            1 => "估算 · 护甲 +10%",
            2 => "估算 · 暴击几率 +4%，暴击伤害 +10%",
            3 => "估算 · 移动速度 +6%",
            _ => "估算 · 基础伤害 +8%",
        }
        .into()
    }
}

/// Returns `(tinted_rgba, dmg_scale, cd_scale, radius_scale, element_label_zh)` for rune `0..=5`.
pub fn rune_modifier(rune: u8, base: [f32; 4]) -> ([f32; 4], f32, f32, f32, &'static str) {
    let blend = |tint: [f32; 3]| -> [f32; 4] {
        [
            (base[0] * 0.42 + tint[0] * 0.58).clamp(0.0, 1.0),
            (base[1] * 0.42 + tint[1] * 0.58).clamp(0.0, 1.0),
            (base[2] * 0.42 + tint[2] * 0.58).clamp(0.0, 1.0),
            base[3],
        ]
    };
    match rune {
        1 => (blend([1.0, 0.36, 0.12]), 1.18, 1.05, 1.08, "烈焰"),
        2 => (blend([0.36, 0.84, 1.0]), 1.08, 0.94, 1.12, "寒冰"),
        3 => (blend([0.62, 0.68, 1.0]), 1.12, 0.88, 1.05, "闪电"),
        4 => (blend([0.52, 0.96, 0.40]), 1.15, 0.96, 1.15, "剧毒/秘法"),
        5 => (blend([1.0, 0.88, 0.42]), 1.24, 1.00, 1.00, "神圣/强击"),
        _ => (base, 1.0, 1.0, 1.0, "无符文"),
    }
}

/// Build a playable `SkillSpec` for any active skill in a hero's `SkillKit`, reusing the
/// hand-tuned starter spec when `power_sno` matches one of the 28 defaults and otherwise
/// classifying cleanly into the 8 generic `SkillEffect` primitives from `Power` metadata.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_skill_spec(
    class: HeroClass,
    starters: &[SkillSpec; 4],
    power_sno: i32,
    category: i32,
    unlock_level: u8,
    internal_name: &str,
    display_name: &str,
    rune_names: [String; 5],
    dmg_formula: String,
    sf_scalars: [f32; 8],
) -> SkillSpec {
    if let Some(base) = starters.iter().find(|s| s.power_sno == power_sno) {
        let mut s = base.clone();
        if !display_name.trim().is_empty() {
            s.name = display_name.to_string();
        }
        s.rune_names = rune_names;
        s.dmg_formula = dmg_formula;
        s.sf_scalars = sf_scalars;
        s.unlock_level = unlock_level.max(1);
        s.category = category;
        return s;
    }

    let name = if display_name.trim().is_empty() {
        internal_name.to_string()
    } else {
        display_name.to_string()
    };
    let short_name: String = name.chars().take(3).collect();
    // Power names can contain a possessive apostrophe where the identifier
    // uses plain letters. Normalize both spellings before matching a role.
    let low = internal_name.to_ascii_lowercase().replace(['\'', '’'], "");
    let ranged_cls = matches!(
        class,
        HeroClass::DemonHunter | HeroClass::Wizard | HeroClass::WitchDoctor
    );
    let h = power_sno.unsigned_abs();
    let tier_mult = 1.0 + ((unlock_level.clamp(1, 61) as f32) / 61.0) * 0.55;
    let accent = class.accent_rgba();
    let color = if low.contains("fire")
        || low.contains("flame")
        || low.contains("meteor")
        || low.contains("burn")
        || low.contains("inferno")
    {
        [1.0, 0.44, 0.16, 1.0]
    } else if low.contains("frost")
        || low.contains("ice")
        || low.contains("cold")
        || low.contains("blizzard")
        || low.contains("frozen")
    {
        [0.42, 0.86, 1.0, 1.0]
    } else if low.contains("lightn")
        || low.contains("shock")
        || low.contains("storm")
        || low.contains("thunder")
        || low.contains("static")
    {
        [0.64, 0.72, 1.0, 1.0]
    } else if low.contains("poison")
        || low.contains("acid")
        || low.contains("plague")
        || low.contains("locust")
        || low.contains("blight")
    {
        [0.42, 0.94, 0.36, 1.0]
    } else if low.contains("blood") || low.contains("siphon") || low.contains("crimson") {
        [0.92, 0.20, 0.28, 1.0]
    } else if low.contains("holy") || low.contains("heaven") || low.contains("sanct") {
        [1.0, 0.90, 0.46, 1.0]
    } else {
        accent
    };

    let (res_delta, res_ps, cd, anim, effect, desc) = if low.contains("whirlwind")
        || low.contains("disintegrate")
        || low.contains("rayoffrost")
        || low.contains("arcanetorrent")
        || low.contains("rapidfire")
        || low.contains("strafe")
        || low.contains("tempestrush")
        || low.contains("firebats")
        || low.contains("siphonblood")
    {
        (
            0.0,
            16.0 + (h % 6) as f32,
            0.0,
            AnimState::Whirlwind,
            SkillEffect::ChannelAoe {
                range: if ranged_cls { 22.0 } else { 15.0 },
                dmg_mult: 0.76 * tier_mult,
                tick: 0.20,
                move_speed_mult: if ranged_cls { 0.35 } else { 0.80 },
            },
            "持续引导能量冲击周围目标",
        )
    } else if low.contains("dash")
        || low.contains("charge")
        || low.contains("vault")
        || low.contains("teleport")
        || low.contains("leap")
        || low.contains("steed")
        || low.contains("bloodrush")
        || low.contains("spiritwalk")
        || low.contains("falling_sword")
        || low.contains("fallingsword")
    {
        (
            if matches!(class, HeroClass::Barbarian) {
                12.0
            } else {
                0.0
            },
            0.0,
            2.6 + (h % 4) as f32 * 0.45,
            AnimState::Dash,
            SkillEffect::Dash {
                speed: 94.0 + (h % 3) as f32 * 14.0,
                duration: 0.22,
                dmg_mult: 1.15 * tier_mult,
                invuln: true,
                knockback: 4.5,
            },
            "高速突进或闪现位移，规避伤害并冲击沿途敌人",
        )
    } else if low.contains("summon")
        || low.contains("dog")
        || low.contains("gargantuan")
        || low.contains("fetish")
        || low.contains("companion")
        || low.contains("sentry")
        || low.contains("hydra")
        || low.contains("skeleton")
        || low.contains("golem")
        || low.contains("revive")
        || low.contains("mystically")
        || low.contains("phalanx")
        || low.contains("calloftheancients")
    {
        let cnt = if low.contains("gargantuan") || low.contains("golem") || low.contains("hydra") {
            1
        } else {
            2
        };
        (
            -24.0,
            0.0,
            5.5,
            AnimState::Attack2,
            SkillEffect::Summon {
                count: cnt,
                max_active: (cnt + 2).min(4),
                duration: 24.0,
                hp_frac: if cnt == 1 { 1.1 } else { 0.65 },
                dmg_mult: (if cnt == 1 { 0.92 } else { 0.58 }) * tier_mult,
                speed: 24.0,
            },
            "召唤盟友或炮台协同作战",
        )
    } else if low.contains("armor")
        || low.contains("skin")
        || low.contains("shield") && !low.contains("bash") && !low.contains("throw")
        || low.contains("shout")
        || low.contains("warcry")
        || low.contains("mantra")
        || low.contains("laws")
        || low.contains("serenity")
        || low.contains("vengeance")
        || low.contains("shadowpower")
        || low.contains("smokescreen")
        || low.contains("preparation")
        || low.contains("wrathoftheberserker")
        || low.contains("archon")
        || low.contains("akarats")
        || low.contains("ignorepain")
        || low.contains("battlerage")
        || low.contains("epiphany")
        || low.contains("familiar")
        || low.contains("magicweapon")
        || low.contains("breathofheaven")
        || low.contains("inner_sanctuary")
        || low.contains("innersanctuary")
        || low.contains("bigbadvoodoo")
        || low.contains("simulacrum")
        || low.contains("landofthedead")
    {
        (
            if matches!(class, HeroClass::Barbarian) {
                18.0
            } else {
                -15.0
            },
            0.0,
            7.0 + (h % 5) as f32 * 0.8,
            AnimState::Attack2,
            SkillEffect::Buff {
                duration: 7.5,
                dmg_bonus: 0.22 + (h % 4) as f32 * 0.06,
                armor_bonus: 0.28,
                speed_bonus: 0.14,
                shield_frac: 0.26,
            },
            "激发强力护盾与战斗增益，全面提升攻防",
        )
    } else if low.contains("nova")
        || low.contains("stomp")
        || low.contains("cyclone")
        || low.contains("blinding")
        || low.contains("condemn")
        || low.contains("glare")
        || low.contains("provoke")
        || low.contains("blackhole")
        || low.contains("waveofforce")
        || low.contains("horrify")
        || low.contains("massconfusion")
        || low.contains("hex")
        || low.contains("threatening")
        || low.contains("decrepify")
        || low.contains("frailty")
        || low.contains("leech")
        || low.contains("fanofknives")
        || low.contains("slowtime")
        || low.contains("judgment")
    {
        (
            -12.0,
            0.0,
            4.8 + (h % 4) as f32 * 0.6,
            AnimState::Attack2,
            SkillEffect::CrowdControl {
                range: 19.0 + (h % 5) as f32,
                dmg_mult: 1.05 * tier_mult,
                freeze_secs: if low.contains("frost") || low.contains("ice") {
                    2.4
                } else {
                    0.0
                },
                stun_secs: if low.contains("frost") || low.contains("slow") {
                    0.0
                } else {
                    1.8
                },
                slow_secs: 2.5,
                pull: low.contains("cyclone") || low.contains("stomp") || low.contains("blackhole"),
            },
            "释放范围控制波动，震晕、冻结或减速附近敌人",
        )
    } else if low.contains("blizzard")
        || low.contains("meteor")
        || low.contains("earthquake")
        || low.contains("avalanche")
        || low.contains("rainofvengeance")
        || low.contains("caltrops")
        || low.contains("spiketrap")
        || low.contains("grasp")
        || low.contains("acid")
        || low.contains("wallofdeath")
        || low.contains("piranhas")
        || low.contains("locust")
        || low.contains("haunt")
        || low.contains("consecration")
        || low.contains("fistoftheheavens")
        || low.contains("heavensfury")
        || low.contains("bombardment")
        || low.contains("corpseexplosion")
        || low.contains("deathsnova")
        || low.contains("explosiveblast")
        || low.contains("energytwister")
        || low.contains("armyofthedead")
    {
        (
            -22.0,
            0.0,
            1.4 + (h % 4) as f32 * 0.8,
            AnimState::Attack2,
            SkillEffect::GroundDot {
                cast_range: if ranged_cls { 30.0 } else { 14.0 },
                radius: 13.0 + (h % 4) as f32 * 1.5,
                dmg_mult: 0.96 * tier_mult,
                tick: 0.34,
                duration: 2.8,
                delay: if low.contains("meteor") || low.contains("bombard") {
                    0.45
                } else {
                    0.05
                },
                slow_frac: if low.contains("blizzard") || low.contains("grasp") {
                    0.35
                } else {
                    0.12
                },
            },
            "在目标区域降下持续伤害领域",
        )
    } else if ranged_cls
        || low.contains("arrow")
        || low.contains("shot")
        || low.contains("bolt")
        || low.contains("missile")
        || low.contains("orb")
        || low.contains("spear")
        || low.contains("lance")
        || low.contains("dart")
        || low.contains("spider")
        || low.contains("toad")
        || low.contains("bomb")
        || low.contains("grenade")
        || low.contains("chakram")
        || low.contains("impale")
        || low.contains("throw")
        || low.contains("hammer")
        || low.contains("spikes")
        || low.contains("barrage")
        || low.contains("waveoflight")
        || low.contains("smite")
        || low.contains("justice")
        || low.contains("electrocute")
        || low.contains("shockpulse")
        || low.contains("spectral")
        || low.contains("lashingtail")
        || low.contains("seismicslam")
    {
        let is_primary = category <= 0 || unlock_level <= 3;
        let multi = low.contains("multi")
            || low.contains("split")
            || low.contains("cluster")
            || low.contains("grenade")
            || low.contains("toad")
            || low.contains("shockpulse")
            || low.contains("fan");
        (
            if is_primary { 8.0 } else { -18.0 },
            0.0,
            if is_primary { 0.0 } else { 0.36 },
            if is_primary {
                AnimState::Attack1
            } else {
                AnimState::Attack2
            },
            SkillEffect::Projectile {
                count: if multi { 3 } else { 1 },
                spread_rad: if multi { 0.24 } else { 0.0 },
                speed: 74.0 + (h % 5) as f32 * 5.0,
                range: 48.0,
                dmg_mult: (if is_primary { 1.02 } else { 1.48 }) * tier_mult,
                radius: if multi { 1.8 } else { 2.2 },
                pierce: low.contains("spear") || low.contains("lance") || low.contains("impale"),
                homing: low.contains("hungering")
                    || low.contains("missile")
                    || low.contains("barrage"),
            },
            "发射远程能量投射物打击前方敌人",
        )
    } else {
        let is_primary = category <= 0 || unlock_level <= 3;
        (
            if is_primary { 12.0 } else { -18.0 },
            0.0,
            if is_primary { 0.0 } else { 0.38 },
            if is_primary {
                AnimState::Attack1
            } else {
                AnimState::Attack2
            },
            SkillEffect::MeleeCone {
                range: 15.0 + (h % 4) as f32 * 1.2,
                half_cos: if low.contains("sweep") || low.contains("rend") {
                    -0.1
                } else {
                    0.18
                },
                dmg_mult: (if is_primary { 1.08 } else { 1.56 }) * tier_mult,
                knockback: if low.contains("bash") || low.contains("revenge") {
                    5.0
                } else {
                    2.6
                },
            },
            "挥动武器重击前方扇形范围内的敌人",
        )
    };

    SkillSpec {
        power_sno,
        casts: Default::default(),
        primary_gains: [None; 6],
        elements: None,
        hits: [None; 6],
        name,
        short_name,
        resource_delta: res_delta,
        resource_per_sec: res_ps,
        cooldown: cd,
        color,
        anim,
        effect,
        desc: desc.to_string(),
        dmg_formula,
        sf_scalars,
        rune_names,
        unlock_level: unlock_level.max(1),
        category,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EliteAffix {
    Frozen = 0,
    Arcane = 1,
    Molten = 2,
    Jailer = 3,
    Fast = 4,
    Vampiric = 5,
    Teleporter = 6,
    Shielding = 7,
}

impl EliteAffix {
    pub const ALL: [Self; 8] = [
        Self::Frozen,
        Self::Arcane,
        Self::Molten,
        Self::Jailer,
        Self::Fast,
        Self::Vampiric,
        Self::Teleporter,
        Self::Shielding,
    ];

    pub const fn name_zh(self) -> &'static str {
        match self {
            Self::Frozen => "冰冻",
            Self::Arcane => "强奥",
            Self::Molten => "熔火",
            Self::Jailer => "监禁",
            Self::Fast => "迅捷",
            Self::Vampiric => "吸血",
            Self::Teleporter => "瞬移",
            Self::Shielding => "护盾",
        }
    }

    pub const fn color_rgba(self) -> [f32; 4] {
        match self {
            Self::Frozen => [0.38, 0.84, 1.0, 0.90],
            Self::Arcane => [0.84, 0.34, 1.0, 0.92],
            Self::Molten => [1.0, 0.38, 0.14, 0.90],
            Self::Jailer => [0.92, 0.42, 0.82, 0.90],
            Self::Fast => [1.0, 0.92, 0.32, 0.85],
            Self::Vampiric => [0.88, 0.18, 0.28, 0.85],
            Self::Teleporter => [0.58, 0.62, 1.0, 0.85],
            Self::Shielding => [1.0, 0.90, 0.48, 0.92],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn possessive_names_keep_the_identifier_role() {
        let class = HeroClass::Crusader;
        let starters = class.build_skills(&HashMap::new());
        for name in ["Akarats", "Akarat's", "Akarat’s"] {
            let spec = synthesize_skill_spec(
                class,
                &starters,
                1,
                30,
                16,
                name,
                "",
                Default::default(),
                String::new(),
                [0.; 8],
            );
            assert!(matches!(spec.effect, SkillEffect::Buff { .. }));
        }
    }

    #[test]
    fn all_seven_classes_have_distinct_power_snos_and_cover_primitives() {
        let empty = HashMap::new();
        let mut mask = 0u8;
        let mut snos = std::collections::HashSet::new();
        for cls in HeroClass::ALL {
            assert_eq!(HeroClass::from_str_loose(cls.id()), Some(cls));
            let skills = cls.build_skills(&empty);
            for s in skills {
                assert!(s.power_sno > 0);
                assert!(snos.insert(s.power_sno), "duplicate power {}", s.power_sno);
                mask |= match s.effect {
                    SkillEffect::MeleeCone { .. } => 1 << 0,
                    SkillEffect::Projectile { .. } => 1 << 1,
                    SkillEffect::ChannelAoe { .. } => 1 << 2,
                    SkillEffect::GroundDot { .. } => 1 << 3,
                    SkillEffect::Dash { .. } => 1 << 4,
                    SkillEffect::Buff { .. } => 1 << 5,
                    SkillEffect::CrowdControl { .. } => 1 << 6,
                    SkillEffect::Summon { .. } => 1 << 7,
                };
            }
        }
        assert_eq!(snos.len(), 28);
        assert_eq!(mask, 0xFF, "all 8 SkillEffect primitives must be used");
    }
}
