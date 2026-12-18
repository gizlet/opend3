//! All 7 playable hero classes, generic `SkillEffect` execution primitives backed by
//! real `Power` SNO IDs, and elite monster affixes backed by `GameBalance::MonsterAffixes`.

use std::collections::HashMap;

use crate::combat::AnimState;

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
                name,
                short_name,
                resource_delta: res_delta,
                resource_per_sec: res_ps,
                cooldown: cd,
                color,
                anim,
                effect,
                desc,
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
                    "横扫前方扇形敌人并产生 12 怒气",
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
                    "猛烈突进并撞飞沿途敌人，回复 15 怒气",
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
                    "消耗 22 憎恨向前方齐射 5 支扇形箭矢",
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
                    "消耗 45 内力轰下圣光金钟，重创并震晕",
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
                    "消耗 22 精华投掷穿透一切敌人的锐利骨矛",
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
}

#[derive(Clone, Debug)]
pub struct SkillSpec {
    pub power_sno: i32,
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
    pub desc: &'static str,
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
