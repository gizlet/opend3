//! Deterministic, graphics-free loot drops, equipment, inventory, derived stats,
//! blacksmith salvaging/crafting, and merchant trading shared by offline play and `opend3-server`.

use crate::skills::HeroClass;
use opend3_formats::gamebalance::gbid_hash;
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const BACKPACK_CAPACITY: usize = 24;
pub const EQUIP_SLOT_COUNT: usize = 13;
/// Reference rate for an unarmed hero and the original primary animations.
pub const BASE_ATTACKS_PER_SECOND: f32 = 1.3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EquipSlot {
    Weapon = 0,
    Offhand = 1,
    Helm = 2,
    Chest = 3,
    Shoulders = 4,
    Gloves = 5,
    Bracers = 6,
    Belt = 7,
    Boots = 8,
    Ring1 = 9,
    Ring2 = 10,
    Amulet = 11,
    Legs = 12,
}

impl EquipSlot {
    pub const ALL: [Self; EQUIP_SLOT_COUNT] = [
        Self::Weapon,
        Self::Offhand,
        Self::Helm,
        Self::Chest,
        Self::Shoulders,
        Self::Gloves,
        Self::Bracers,
        Self::Belt,
        Self::Boots,
        Self::Ring1,
        Self::Ring2,
        Self::Amulet,
        Self::Legs,
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Weapon),
            1 => Some(Self::Offhand),
            2 => Some(Self::Helm),
            3 => Some(Self::Chest),
            4 => Some(Self::Shoulders),
            5 => Some(Self::Gloves),
            6 => Some(Self::Bracers),
            7 => Some(Self::Belt),
            8 => Some(Self::Boots),
            9 => Some(Self::Ring1),
            10 => Some(Self::Ring2),
            11 => Some(Self::Amulet),
            12 => Some(Self::Legs),
            _ => None,
        }
    }

    fn matches(self, other: Self) -> bool {
        self == other
            || matches!(
                (self, other),
                (Self::Ring1, Self::Ring2) | (Self::Ring2, Self::Ring1)
            )
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Weapon => "主手",
            Self::Offhand => "副手",
            Self::Helm => "头盔",
            Self::Chest => "胸甲",
            Self::Shoulders => "护肩",
            Self::Gloves => "手套",
            Self::Bracers => "护腕",
            Self::Belt => "腰带",
            Self::Boots => "靴子",
            Self::Ring1 => "戒指",
            Self::Ring2 => "戒指",
            Self::Amulet => "项链",
            Self::Legs => "护腿",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ItemRarity {
    Common = 0,
    Magic = 1,
    Rare = 2,
    Set = 3,
    Legendary = 4,
}

impl ItemRarity {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Magic,
            2 => Self::Rare,
            3 => Self::Set,
            4 => Self::Legendary,
            _ => Self::Common,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Common => "普通",
            Self::Magic => "魔法",
            Self::Rare => "稀有",
            Self::Set => "套装",
            Self::Legendary => "传奇",
        }
    }

    /// RGBA display color for loot beams, ground labels, and HUD borders.
    pub const fn color_rgba(self) -> [f32; 4] {
        match self {
            Self::Common => [0.86, 0.86, 0.86, 1.0],
            Self::Magic => [0.42, 0.62, 1.00, 1.0],
            Self::Rare => [1.00, 0.90, 0.22, 1.0],
            Self::Set => [0.22, 0.96, 0.34, 1.0],
            Self::Legendary => [1.00, 0.52, 0.10, 1.0],
        }
    }

    /// Vertical light beam height (world units); `0.0` disables the pillar.
    pub const fn beam_height(self) -> f32 {
        match self {
            Self::Common => 0.0,
            Self::Magic => 14.0,
            Self::Rare => 28.0,
            Self::Set => 48.0,
            Self::Legendary => 54.0,
        }
    }

    pub const fn affix_count(self) -> usize {
        match self {
            Self::Common => 0,
            Self::Magic => 1,
            Self::Rare => 3,
            Self::Set => 4,
            Self::Legendary => 4,
        }
    }

    pub const fn stat_mult(self) -> f32 {
        match self {
            Self::Common => 1.0,
            Self::Magic => 1.18,
            Self::Rare => 1.38,
            Self::Set => 1.62,
            Self::Legendary => 1.72,
        }
    }
}

/// Item stat effects the engine applies. Affixes from data map their attribute onto one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AffixKind {
    Strength = 0,
    Dexterity = 1,
    Intelligence = 2,
    Vitality = 3,
    BonusDamage = 4,
    BonusArmor = 5,
    CritChancePct = 6,
    CritDamagePct = 7,
    LifeOnHit = 8,
    MoveSpeedPct = 9,
    MaxLifePct = 10,
    AllResist = 11,
    AllStats = 12,
    MinDamage = 13,
    MaxDamage = 14,
    DamagePct = 15,
    ElementalDamage = 16,
    AttackSpeedPct = 17,
    LifeRegen = 18,
    LifeStealPct = 19,
    LifeOnKill = 20,
    Thorns = 21,
    SingleResist = 22,
    BlockChancePct = 23,
    DamageReductionPct = 24,
    GoldFindPct = 25,
    MagicFindPct = 26,
    ExperiencePct = 27,
    HealthGlobeBonus = 28,
    PickupRadius = 29,
    Sockets = 30,
    CcReductionPct = 31,
    ResourceMax = 32,
    ResourceRegen = 33,
    ResourceOnHit = 34,
    CooldownReductionPct = 35,
    AreaDamagePct = 36,
    ResourceCostReductionPct = 37,
    SkillDamagePct = 38,
    ElementalDamagePct = 39,
    /// Chance on hit to apply a crowd-control effect.
    HitEffectPct = 40,
    /// Lowers the item's level requirement.
    LevelReqReduce = 41,
    /// Item never loses durability.
    Indestructible = 42,
    /// Chance on hit to unleash the item's legendary power (value: power SNO).
    ProcPower = 43,
    // Parameter-specific tags preserve identity through the existing (u8, f32) save pair.
    WeaponDamagePct = 44,
    ArmorPct = 45,
    EliteDamagePct = 46,
    ExperienceOnKill = 47,
    EliteReductionPct = 48,
    MissileReductionPct = 49,
    MeleeReductionPct = 50,
    StunOnHitPct = 51,
    FreezeOnHitPct = 52,
    SlowOnHitPct = 53,
    GlobeChancePct = 54,
    WeaponSpeedPct = 55,
    ManaMax = 56,
    ArcanePowerMax = 57,
    FuryMax = 58,
    SpiritMax = 59,
    WrathMax = 60,
    EssenceMax = 61,
    ManaRegen = 62,
    ArcanePowerRegen = 63,
    SpiritRegen = 64,
    HatredRegen = 65,
    WrathRegen = 66,
    ManaOnHit = 67,
    ManaOnKill = 68,
    ManaOnCrit = 69,
    ArcanePowerOnCrit = 70,
    SpiritOnCrit = 71,
    FuryHeal = 72,
    SpiritHeal = 73,
    WrathHeal = 74,
    FireBase = 75,
    LightningBase = 76,
    ColdBase = 77,
    PoisonBase = 78,
    ArcaneBase = 79,
    HolyBase = 80,
    FireDelta = 81,
    LightningDelta = 82,
    ColdDelta = 83,
    PoisonDelta = 84,
    ArcaneDelta = 85,
    HolyDelta = 86,
    PhysicalResist = 87,
    FireResist = 88,
    LightningResist = 89,
    ColdResist = 90,
    PoisonResist = 91,
    ArcaneResist = 92,
    FireReductionPct = 93,
    LightningReductionPct = 94,
    ColdReductionPct = 95,
    PoisonReductionPct = 96,
    ArcaneReductionPct = 97,
    HolyReductionPct = 98,
    PhysicalDamagePct = 99,
    FireDamagePct = 100,
    LightningDamagePct = 101,
    ColdDamagePct = 102,
    PoisonDamagePct = 103,
    ArcaneDamagePct = 104,
    HolyDamagePct = 105,
    FearOnHitPct = 106,
    BlindOnHitPct = 107,
    ChillOnHitPct = 108,
    ImmobilizeOnHitPct = 109,
    KnockbackOnHitPct = 110,
    PowerDamagePct = 111,
    PowerResourceReduction = 112,
    PowerCooldownReduction = 113,
    PowerDurationIncrease = 114,
    PowerCritPct = 115,
    DamageUndeadPct = 116,
    DamageDemonPct = 117,
    DamageBeastPct = 118,
    DamageHumanPct = 119,
    BleedChancePct = 120,
    BleedMin = 121,
    BleedDelta = 122,
    WeaponBleedChancePct = 123,
    WeaponBleedDamagePct = 124,
    WeaponBleedSeconds = 125,
    DamageToLifePct = 126,
    RootResistPct = 127,
    FreezeResistPct = 128,
    StunRootFreezeResistPct = 129,
    ShieldBlockChancePct = 130,
    ShieldBlockMin = 131,
    ShieldBlockDelta = 132,
    FuryRegen = 133,
    FireThorns = 134,
    HolyThorns = 135,
    DisciplineMax = 136,
    /// A validated, group-only ItemPassive Power reference.
    PassiveGrant = 137,
    DisciplineRegen = 138,
    FireBonusPct = 139,
    LightningBonusPct = 140,
    ColdBonusPct = 141,
    PoisonBonusPct = 142,
    ArcaneBonusPct = 143,
    HolyBonusPct = 144,
    WeaponApsBonus = 145,
    PowerCooldownPct = 146,
    PowerResourcePct = 147,
}

impl AffixKind {
    pub const ALL: [Self; 148] = [
        Self::Strength,
        Self::Dexterity,
        Self::Intelligence,
        Self::Vitality,
        Self::BonusDamage,
        Self::BonusArmor,
        Self::CritChancePct,
        Self::CritDamagePct,
        Self::LifeOnHit,
        Self::MoveSpeedPct,
        Self::MaxLifePct,
        Self::AllResist,
        Self::AllStats,
        Self::MinDamage,
        Self::MaxDamage,
        Self::DamagePct,
        Self::ElementalDamage,
        Self::AttackSpeedPct,
        Self::LifeRegen,
        Self::LifeStealPct,
        Self::LifeOnKill,
        Self::Thorns,
        Self::SingleResist,
        Self::BlockChancePct,
        Self::DamageReductionPct,
        Self::GoldFindPct,
        Self::MagicFindPct,
        Self::ExperiencePct,
        Self::HealthGlobeBonus,
        Self::PickupRadius,
        Self::Sockets,
        Self::CcReductionPct,
        Self::ResourceMax,
        Self::ResourceRegen,
        Self::ResourceOnHit,
        Self::CooldownReductionPct,
        Self::AreaDamagePct,
        Self::ResourceCostReductionPct,
        Self::SkillDamagePct,
        Self::ElementalDamagePct,
        Self::HitEffectPct,
        Self::LevelReqReduce,
        Self::Indestructible,
        Self::ProcPower,
        Self::WeaponDamagePct,
        Self::ArmorPct,
        Self::EliteDamagePct,
        Self::ExperienceOnKill,
        Self::EliteReductionPct,
        Self::MissileReductionPct,
        Self::MeleeReductionPct,
        Self::StunOnHitPct,
        Self::FreezeOnHitPct,
        Self::SlowOnHitPct,
        Self::GlobeChancePct,
        Self::WeaponSpeedPct,
        Self::ManaMax,
        Self::ArcanePowerMax,
        Self::FuryMax,
        Self::SpiritMax,
        Self::WrathMax,
        Self::EssenceMax,
        Self::ManaRegen,
        Self::ArcanePowerRegen,
        Self::SpiritRegen,
        Self::HatredRegen,
        Self::WrathRegen,
        Self::ManaOnHit,
        Self::ManaOnKill,
        Self::ManaOnCrit,
        Self::ArcanePowerOnCrit,
        Self::SpiritOnCrit,
        Self::FuryHeal,
        Self::SpiritHeal,
        Self::WrathHeal,
        Self::FireBase,
        Self::LightningBase,
        Self::ColdBase,
        Self::PoisonBase,
        Self::ArcaneBase,
        Self::HolyBase,
        Self::FireDelta,
        Self::LightningDelta,
        Self::ColdDelta,
        Self::PoisonDelta,
        Self::ArcaneDelta,
        Self::HolyDelta,
        Self::PhysicalResist,
        Self::FireResist,
        Self::LightningResist,
        Self::ColdResist,
        Self::PoisonResist,
        Self::ArcaneResist,
        Self::FireReductionPct,
        Self::LightningReductionPct,
        Self::ColdReductionPct,
        Self::PoisonReductionPct,
        Self::ArcaneReductionPct,
        Self::HolyReductionPct,
        Self::PhysicalDamagePct,
        Self::FireDamagePct,
        Self::LightningDamagePct,
        Self::ColdDamagePct,
        Self::PoisonDamagePct,
        Self::ArcaneDamagePct,
        Self::HolyDamagePct,
        Self::FearOnHitPct,
        Self::BlindOnHitPct,
        Self::ChillOnHitPct,
        Self::ImmobilizeOnHitPct,
        Self::KnockbackOnHitPct,
        Self::PowerDamagePct,
        Self::PowerResourceReduction,
        Self::PowerCooldownReduction,
        Self::PowerDurationIncrease,
        Self::PowerCritPct,
        Self::DamageUndeadPct,
        Self::DamageDemonPct,
        Self::DamageBeastPct,
        Self::DamageHumanPct,
        Self::BleedChancePct,
        Self::BleedMin,
        Self::BleedDelta,
        Self::WeaponBleedChancePct,
        Self::WeaponBleedDamagePct,
        Self::WeaponBleedSeconds,
        Self::DamageToLifePct,
        Self::RootResistPct,
        Self::FreezeResistPct,
        Self::StunRootFreezeResistPct,
        Self::ShieldBlockChancePct,
        Self::ShieldBlockMin,
        Self::ShieldBlockDelta,
        Self::FuryRegen,
        Self::FireThorns,
        Self::HolyThorns,
        Self::DisciplineMax,
        Self::PassiveGrant,
        Self::DisciplineRegen,
        Self::FireBonusPct,
        Self::LightningBonusPct,
        Self::ColdBonusPct,
        Self::PoisonBonusPct,
        Self::ArcaneBonusPct,
        Self::HolyBonusPct,
        Self::WeaponApsBonus,
        Self::PowerCooldownPct,
        Self::PowerResourcePct,
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        if (v as usize) < Self::ALL.len() {
            Some(Self::ALL[v as usize])
        } else {
            None
        }
    }

    pub fn format_zh(self, value: f32) -> String {
        match self {
            Self::Strength => format!("+{:.0} 力量", value),
            Self::Dexterity => format!("+{:.0} 敏捷", value),
            Self::Intelligence => format!("+{:.0} 智力", value),
            Self::Vitality => format!("+{:.0} 体能", value),
            Self::BonusDamage => format!("+{:.0} 伤害", value),
            Self::BonusArmor => format!("+{:.0} 护甲", value),
            Self::CritChancePct => format!("+{:.1}% 暴击几率", value),
            Self::CritDamagePct => format!("+{:.0}% 暴击伤害", value),
            Self::LifeOnHit => format!("+{:.0} 击中回血", value),
            Self::MoveSpeedPct => format!("+{:.0}% 移动速度", value),
            Self::MaxLifePct => format!("+{:.0}% 生命值", value),
            Self::AllResist => format!("+{:.0} 全元素抗性", value),
            Self::AllStats => format!("+{:.0} 全属性", value),
            Self::MinDamage => format!("+{:.0} 最小伤害", value),
            Self::MaxDamage => format!("+{:.0} 最大伤害", value),
            Self::DamagePct => format!("+{:.0}% 伤害", value),
            Self::ElementalDamage => format!("+{:.0} 元素伤害", value),
            Self::AttackSpeedPct => format!("+{:.0}% 攻击速度", value),
            Self::LifeRegen => format!("每秒回复 {:.0} 生命", value),
            Self::LifeStealPct => format!("{:.1}% 生命窃取", value),
            Self::LifeOnKill => format!("+{:.0} 消灭回血", value),
            Self::Thorns => format!("+{:.0} 荆棘伤害", value),
            Self::FireThorns => format!("{value:+.0} 火焰荆棘伤害"),
            Self::HolyThorns => format!("{value:+.0} 神圣荆棘伤害"),
            Self::FuryRegen => format!("{value:+.1} 怒气每秒回复"),
            Self::SingleResist => format!("+{:.0} 元素抗性", value),
            Self::BlockChancePct => format!("+{:.0}% 格挡几率", value),
            Self::ShieldBlockChancePct => format!("{value:.1}% 格挡几率"),
            Self::ShieldBlockMin => format!("最低格挡值 {value:.0}"),
            Self::ShieldBlockDelta => format!("格挡值浮动 0–{value:.0}"),
            Self::DamageReductionPct => format!("受到伤害降低 {:.0}%", value),
            Self::GoldFindPct => format!("+{:.0}% 金币获取", value),
            Self::MagicFindPct => format!("+{:.0}% 寻宝几率", value),
            Self::ExperiencePct => format!("+{:.0}% 经验", value),
            Self::HealthGlobeBonus => format!("生命球回复 +{:.0}", value),
            Self::PickupRadius => format!("拾取半径 +{:.0} 码", value),
            Self::Sockets => format!("{:.0} 个镶孔", value),
            Self::CcReductionPct => format!("控制时间缩短 {:.0}%", value),
            Self::ResourceMax => format!("+{:.0} 最大能量", value),
            Self::ResourceRegen => format!("每秒能量回复 +{:.1}", value),
            Self::ResourceOnHit => format!("击中回复 {:.0} 能量", value),
            Self::CooldownReductionPct => format!("冷却时间缩短 {:.0}%", value),
            Self::AreaDamagePct => format!("+{:.0}% 范围伤害", value),
            Self::ResourceCostReductionPct => format!("能量消耗降低 {:.0}%", value),
            Self::SkillDamagePct => format!("+{:.0}% 技能伤害", value),
            Self::ElementalDamagePct => format!("+{:.0}% 元素技能伤害", value),
            Self::HitEffectPct => format!("击中时 {:.1}% 几率施加控制效果", value),
            Self::LevelReqReduce => format!("等级需求 -{:.0}", value),
            Self::Indestructible => "无法破坏".to_string(),
            Self::ProcPower => format!("传奇特效编号 {:.0}", value),
            Self::PassiveGrant => "装备被动".into(),
            Self::WeaponDamagePct => format!("{value:+.1}% 武器伤害"),
            Self::ArmorPct => format!("{value:+.1}% 物品护甲"),
            Self::EliteDamagePct => format!("{value:+.1}% 对精英伤害"),
            Self::ExperienceOnKill => format!("{value:+.1} 消灭经验"),
            Self::EliteReductionPct => format!("{value:+.1}% 精英伤害减免"),
            Self::MissileReductionPct => format!("{value:+.1}% 远程伤害减免"),
            Self::MeleeReductionPct => format!("{value:+.1}% 近战伤害减免"),
            Self::StunOnHitPct => format!("{value:+.1}% 击昏几率"),
            Self::FreezeOnHitPct => format!("{value:+.1}% 冻结几率"),
            Self::SlowOnHitPct => format!("{value:+.1}% 减速几率"),
            Self::GlobeChancePct => format!("{value:+.1}% 生命球掉率"),
            Self::WeaponSpeedPct => format!("{value:+.1}% 武器攻击速度"),
            Self::WeaponApsBonus => format!("{value:+.2} 每秒攻击次数"),
            Self::ManaMax => format!("{value:+.1} 法力上限"),
            Self::ArcanePowerMax => format!("{value:+.1} 奥能上限"),
            Self::FuryMax => format!("{value:+.1} 怒气上限"),
            Self::SpiritMax => format!("{value:+.1} 内力上限"),
            Self::WrathMax => format!("{value:+.1} 圣怒上限"),
            Self::EssenceMax => format!("{value:+.1} 精华上限"),
            Self::DisciplineMax => format!("{value:+.1} 戒律上限"),
            Self::ManaRegen => format!("{value:+.1} 法力每秒回复"),
            Self::ArcanePowerRegen => format!("{value:+.1} 奥能每秒回复"),
            Self::SpiritRegen => format!("{value:+.1} 内力每秒回复"),
            Self::HatredRegen => format!("{value:+.1} 憎恨每秒回复"),
            Self::DisciplineRegen => format!("{value:+.1} 戒律每秒回复"),
            Self::WrathRegen => format!("{value:+.1} 圣怒每秒回复"),
            Self::ManaOnHit => format!("{value:+.1} 法力击中回复"),
            Self::ManaOnKill => format!("{value:+.1} 法力消灭回复"),
            Self::ManaOnCrit => format!("{value:+.1} 法力暴击回复"),
            Self::ArcanePowerOnCrit => format!("{value:+.1} 奥能暴击回复"),
            Self::SpiritOnCrit => format!("{value:+.1} 内力暴击回复"),
            Self::FuryHeal => format!("{value:+.1} 怒气每点消耗回血"),
            Self::SpiritHeal => format!("{value:+.1} 内力每点消耗回血"),
            Self::WrathHeal => format!("{value:+.1} 圣怒每点消耗回血"),
            Self::FireBase => format!("{value:+.1} 火焰基础伤害"),
            Self::LightningBase => format!("{value:+.1} 闪电基础伤害"),
            Self::ColdBase => format!("{value:+.1} 冰霜基础伤害"),
            Self::PoisonBase => format!("{value:+.1} 毒素基础伤害"),
            Self::ArcaneBase => format!("{value:+.1} 奥术基础伤害"),
            Self::HolyBase => format!("{value:+.1} 神圣基础伤害"),
            Self::FireDelta => format!("{value:+.1} 火焰额外最大伤害"),
            Self::LightningDelta => format!("{value:+.1} 闪电额外最大伤害"),
            Self::ColdDelta => format!("{value:+.1} 冰霜额外最大伤害"),
            Self::PoisonDelta => format!("{value:+.1} 毒素额外最大伤害"),
            Self::ArcaneDelta => format!("{value:+.1} 奥术额外最大伤害"),
            Self::HolyDelta => format!("{value:+.1} 神圣额外最大伤害"),
            Self::PhysicalResist => format!("{value:+.1} 物理抗性"),
            Self::FireResist => format!("{value:+.1} 火焰抗性"),
            Self::LightningResist => format!("{value:+.1} 闪电抗性"),
            Self::ColdResist => format!("{value:+.1} 冰霜抗性"),
            Self::PoisonResist => format!("{value:+.1} 毒素抗性"),
            Self::ArcaneResist => format!("{value:+.1} 奥术抗性"),
            Self::FireReductionPct => format!("{value:+.1}% 火焰伤害减免"),
            Self::LightningReductionPct => format!("{value:+.1}% 闪电伤害减免"),
            Self::ColdReductionPct => format!("{value:+.1}% 冰霜伤害减免"),
            Self::PoisonReductionPct => format!("{value:+.1}% 毒素伤害减免"),
            Self::ArcaneReductionPct => format!("{value:+.1}% 奥术伤害减免"),
            Self::HolyReductionPct => format!("{value:+.1}% 神圣伤害减免"),
            Self::PhysicalDamagePct => format!("{value:+.1}% 物理技能伤害"),
            Self::FireDamagePct => format!("{value:+.1}% 火焰技能伤害"),
            Self::LightningDamagePct => format!("{value:+.1}% 闪电技能伤害"),
            Self::ColdDamagePct => format!("{value:+.1}% 冰霜技能伤害"),
            Self::PoisonDamagePct => format!("{value:+.1}% 毒素技能伤害"),
            Self::ArcaneDamagePct => format!("{value:+.1}% 奥术技能伤害"),
            Self::HolyDamagePct => format!("{value:+.1}% 神圣技能伤害"),
            Self::FireBonusPct => format!("{value:+.1}% 火焰伤害"),
            Self::LightningBonusPct => format!("{value:+.1}% 闪电伤害"),
            Self::ColdBonusPct => format!("{value:+.1}% 冰霜伤害"),
            Self::PoisonBonusPct => format!("{value:+.1}% 毒性伤害"),
            Self::ArcaneBonusPct => format!("{value:+.1}% 奥术伤害"),
            Self::HolyBonusPct => format!("{value:+.1}% 神圣伤害"),
            Self::FearOnHitPct => format!("{value:+.1}% 恐惧几率"),
            Self::BlindOnHitPct => format!("{value:+.1}% 致盲几率"),
            Self::ChillOnHitPct => format!("{value:+.1}% 冰冷几率"),
            Self::ImmobilizeOnHitPct => format!("{value:+.1}% 定身几率"),
            Self::PowerDamagePct => format!("伤害 {value:+.1}%"),
            Self::PowerResourceReduction => format!("消耗降低 {value:.1}"),
            Self::PowerCooldownReduction => format!("冷却缩短 {value:.1} 秒"),
            Self::PowerCooldownPct => format!("冷却缩短 {value:.1}%"),
            Self::PowerResourcePct => format!("消耗降低 {value:.1}%"),
            Self::PowerDurationIncrease => format!("持续时间 {value:+.1} 秒"),
            Self::DamageUndeadPct => format!("对亡灵伤害 {value:+.1}%"),
            Self::DamageDemonPct => format!("对恶魔伤害 {value:+.1}%"),
            Self::DamageBeastPct => format!("对野兽伤害 {value:+.1}%"),
            Self::DamageHumanPct => format!("对人类伤害 {value:+.1}%"),
            Self::PowerCritPct => format!("暴击几率 {value:+.1}%"),
            Self::KnockbackOnHitPct => format!("{value:+.1}% 击退几率"),
            Self::BleedChancePct => format!("{value:.1}% 几率造成 5 秒流血"),
            Self::BleedMin => format!("流血最低伤害 {value:.0}"),
            Self::BleedDelta => format!("流血伤害浮动 0–{value:.0}"),
            Self::WeaponBleedChancePct => format!("{value:.1}% 几率造成武器流血"),
            Self::WeaponBleedDamagePct => format!("流血造成 {value:.1}% 武器伤害"),
            Self::WeaponBleedSeconds => format!("流血持续 {value:.1} 秒"),
            Self::DamageToLifePct => format!("所受伤害的 {value:.1}% 转为生命值"),
            Self::RootResistPct => format!("{value:+.1}% 定身抵抗几率"),
            Self::FreezeResistPct => format!("{value:+.1}% 冰冻抵抗几率"),
            Self::StunRootFreezeResistPct => format!("{value:+.1}% 昏迷、定身和冰冻抵抗几率"),
        }
    }

    pub fn targets_power(self) -> bool {
        matches!(
            self,
            Self::PassiveGrant
                | Self::PowerDamagePct
                | Self::PowerResourceReduction
                | Self::PowerCooldownReduction
                | Self::PowerCooldownPct
                | Self::PowerResourcePct
                | Self::PowerDurationIncrease
                | Self::PowerCritPct
        )
    }

    /// Percentage kinds: data stores them as fractions (`0.05` = 5%).
    pub const fn is_percent(self) -> bool {
        matches!(
            self,
            Self::CritChancePct
                | Self::CritDamagePct
                | Self::MoveSpeedPct
                | Self::MaxLifePct
                | Self::DamagePct
                | Self::AttackSpeedPct
                | Self::LifeStealPct
                | Self::BlockChancePct
                | Self::ShieldBlockChancePct
                | Self::DamageReductionPct
                | Self::GoldFindPct
                | Self::MagicFindPct
                | Self::ExperiencePct
                | Self::CcReductionPct
                | Self::CooldownReductionPct
                | Self::AreaDamagePct
                | Self::ResourceCostReductionPct
                | Self::SkillDamagePct
                | Self::ElementalDamagePct
                | Self::HitEffectPct
                | Self::WeaponDamagePct
                | Self::ArmorPct
                | Self::DamageUndeadPct
                | Self::DamageDemonPct
                | Self::DamageBeastPct
                | Self::DamageHumanPct
                | Self::EliteDamagePct
                | Self::EliteReductionPct
                | Self::MissileReductionPct
                | Self::MeleeReductionPct
                | Self::StunOnHitPct
                | Self::FreezeOnHitPct
                | Self::SlowOnHitPct
                | Self::GlobeChancePct
                | Self::WeaponSpeedPct
                | Self::FireReductionPct
                | Self::LightningReductionPct
                | Self::ColdReductionPct
                | Self::PoisonReductionPct
                | Self::ArcaneReductionPct
                | Self::HolyReductionPct
                | Self::PhysicalDamagePct
                | Self::FireDamagePct
                | Self::LightningDamagePct
                | Self::ColdDamagePct
                | Self::PoisonDamagePct
                | Self::ArcaneDamagePct
                | Self::HolyDamagePct
                | Self::FireBonusPct
                | Self::LightningBonusPct
                | Self::ColdBonusPct
                | Self::PoisonBonusPct
                | Self::ArcaneBonusPct
                | Self::HolyBonusPct
                | Self::FearOnHitPct
                | Self::BlindOnHitPct
                | Self::ChillOnHitPct
                | Self::ImmobilizeOnHitPct
                | Self::PowerDamagePct
                | Self::PowerCooldownPct
                | Self::PowerResourcePct
                | Self::PowerCritPct
                | Self::KnockbackOnHitPct
                | Self::BleedChancePct
                | Self::WeaponBleedChancePct
                | Self::WeaponBleedDamagePct
                | Self::DamageToLifePct
                | Self::RootResistPct
                | Self::FreezeResistPct
                | Self::StunRootFreezeResistPct
        )
    }

    const SHIELD: [Self; 3] = [
        Self::ShieldBlockChancePct,
        Self::ShieldBlockMin,
        Self::ShieldBlockDelta,
    ];

    pub fn is_shield(self) -> bool {
        Self::SHIELD.contains(&self)
    }

    const FLAT_BLEED: [Self; 3] = [Self::BleedChancePct, Self::BleedMin, Self::BleedDelta];
    const WEAPON_BLEED: [Self; 3] = [
        Self::WeaponBleedChancePct,
        Self::WeaponBleedDamagePct,
        Self::WeaponBleedSeconds,
    ];

    fn is_bleed(self) -> bool {
        Self::FLAT_BLEED.contains(&self) || Self::WEAPON_BLEED.contains(&self)
    }

    fn valid_values(self, min: f32, max: f32) -> bool {
        valid_range(min, max)
            && match self {
                Self::BleedChancePct
                | Self::ShieldBlockChancePct
                | Self::WeaponBleedChancePct
                | Self::DamageToLifePct
                | Self::RootResistPct
                | Self::FreezeResistPct
                | Self::StunRootFreezeResistPct => min > 0. && max <= 100.,
                Self::PowerCooldownPct | Self::PowerResourcePct => min > 0. && max < 100.,
                Self::BleedMin
                | Self::ShieldBlockMin
                | Self::WeaponBleedDamagePct
                | Self::WeaponBleedSeconds
                | Self::WeaponApsBonus => min > 0.,
                Self::BleedDelta | Self::ShieldBlockDelta => min >= 0.,
                _ => true,
            }
    }
}

/// All modifiers of a row roll together as one choice. Ranges are in display
/// units (percentage points), with the original identifiers retained for validation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AffixModifier {
    pub attribute: i32,
    pub param: i32,
    pub kind: AffixKind,
    pub min: f32,
    pub max: f32,
}

impl AffixModifier {
    /// Only parameter pairs which have an unambiguous save representation.
    pub fn kind_for(attribute: i32, param: i32) -> Option<AffixKind> {
        use AffixKind as K;
        Some(match (attribute, param) {
            (34, -1) => K::BonusArmor,
            (35, -1) => K::ArmorPct,
            (50, -1) => K::GoldFindPct,
            (60, -1) => K::MagicFindPct,
            (77, -1) => K::ExperienceOnKill,
            (78, -1) => K::ExperiencePct,
            (82, -1) => K::GlobeChancePct,
            (86, -1) => K::HealthGlobeBonus,
            (96, -1) => K::AllResist,
            (126, -1) => K::LifeRegen,
            (135, -1) => K::MaxLifePct,
            (171, -1) => K::MoveSpeedPct,
            (195, -1) => K::WeaponSpeedPct,
            (197, -1) => K::WeaponApsBonus,
            (203, -1) => K::AttackSpeedPct,
            (210, -1) => K::CooldownReductionPct,
            (212 | 229 | 230, 0) => K::MaxDamage,
            (215 | 237, 0) => K::MinDamage,
            // A base plus delta pair contributes [base, base + delta].
            (214 | 238 | 239, 0) => K::BonusDamage,
            (240, 0) => K::WeaponDamagePct,
            (241, -1) => K::DamagePct,
            (253, -1) => K::CritChancePct,
            (258, -1) => K::CritDamagePct,
            (268, -1) => K::BlockChancePct,
            (269, -1) => K::ShieldBlockChancePct,
            (277, -1) => K::ShieldBlockMin,
            (278, -1) => K::ShieldBlockDelta,
            (339, 0) => K::Thorns,
            (339, 1) => K::FireThorns,
            (339, 6) => K::HolyThorns,
            (345, -1) => K::LifeStealPct,
            (352, -1) => K::LifeOnHit,
            (353, -1) => K::LifeOnKill,
            (391, -1) => K::Sockets,
            // Only Jailer and Frozen currently apply control to the hero.
            (702, -1) => K::RootResistPct,
            (704, -1) => K::FreezeResistPct,
            (706, -1) => K::StunRootFreezeResistPct,
            (707, -1) => K::CcReductionPct,
            (740, -1) => K::ResourceCostReductionPct,
            (1076, -1) => K::PickupRadius,
            (1117 | 1140, -1) => K::FearOnHitPct,
            (1118 | 1141, -1) => K::StunOnHitPct,
            (1119 | 1142, -1) => K::BlindOnHitPct,
            (1120 | 1143, -1) => K::FreezeOnHitPct,
            (1121 | 1144, -1) => K::ChillOnHitPct,
            (1122 | 1145, -1) => K::SlowOnHitPct,
            (1123 | 1146, -1) => K::ImmobilizeOnHitPct,
            (1124 | 1147, -1) => K::KnockbackOnHitPct,
            (1128, -1) => K::MissileReductionPct,
            (1129, -1) => K::MeleeReductionPct,
            (1130, -1) => K::DamageToLifePct,
            (1131, -1) => K::EliteReductionPct,
            (1133, 0) => K::DamageUndeadPct,
            (1133, 1) => K::DamageDemonPct,
            (1133, 2) => K::DamageBeastPct,
            (1133, 3) => K::DamageHumanPct,
            (1134, -1) => K::EliteDamagePct,
            (1148, -1) => K::BleedChancePct,
            (1149, -1) => K::BleedMin,
            (1150, -1) => K::BleedDelta,
            (1151, -1) => K::WeaponBleedChancePct,
            (1152, -1) => K::WeaponBleedDamagePct,
            (1153, -1) => K::WeaponBleedSeconds,
            (1196, 1..) => K::PowerDamagePct,
            (1198, 1..) => K::PowerResourceReduction,
            (1199, 1..) => K::PowerResourcePct,
            (1200, 1..) => K::PowerCooldownReduction,
            (1201, 1..) => K::PowerCooldownPct,
            (1202, 1..) => K::PowerDurationIncrease,
            (1203, 1..) => K::PowerCritPct,
            (1208, -1) => K::Strength,
            (1209, -1) => K::Dexterity,
            (1210, -1) => K::Intelligence,
            (1211, -1) => K::Vitality,
            (1212, -1) => K::LevelReqReduce,
            (1355, -1) => K::AreaDamagePct,
            (152, 0) => K::ManaMax,
            (152, 1) => K::ArcanePowerMax,
            (152, 2) => K::FuryMax,
            (152, 3) => K::SpiritMax,
            (152, 6) => K::DisciplineMax,
            (152, 7) => K::WrathMax,
            (152, 8) => K::EssenceMax,
            (158, 0) => K::ManaRegen,
            (158, 1) => K::ArcanePowerRegen,
            (158, 2) => K::FuryRegen,
            (158, 3) => K::SpiritRegen,
            (158, 5) => K::HatredRegen,
            (158, 6) => K::DisciplineRegen,
            (158, 7) => K::WrathRegen,
            (347, 0) => K::ManaOnHit,
            (350, 0) => K::ManaOnKill,
            (351, 0) => K::ManaOnCrit,
            (351, 1) => K::ArcanePowerOnCrit,
            (351, 3) => K::SpiritOnCrit,
            (73, 2) => K::FuryHeal,
            (73, 3) => K::SpiritHeal,
            (73, 7) => K::WrathHeal,
            (231, 1) => K::FireBase,
            (231, 2) => K::LightningBase,
            (231, 3) => K::ColdBase,
            (231, 4) => K::PoisonBase,
            (231, 5) => K::ArcaneBase,
            (231, 6) => K::HolyBase,
            (222, 1) => K::FireDelta,
            (222, 2) => K::LightningDelta,
            (222, 3) => K::ColdDelta,
            (222, 4) => K::PoisonDelta,
            (222, 5) => K::ArcaneDelta,
            (222, 6) => K::HolyDelta,
            (93, 0) => K::PhysicalResist,
            (93, 1) => K::FireResist,
            (93, 2) => K::LightningResist,
            (93, 3) => K::ColdResist,
            (93, 4) => K::PoisonResist,
            (93, 5) => K::ArcaneResist,
            (1132, 1) => K::FireReductionPct,
            (1132, 2) => K::LightningReductionPct,
            (1132, 3) => K::ColdReductionPct,
            (1132, 4) => K::PoisonReductionPct,
            (1132, 5) => K::ArcaneReductionPct,
            (1132, 6) => K::HolyReductionPct,
            (243, 1) => K::FireBonusPct,
            (243, 2) => K::LightningBonusPct,
            (243, 3) => K::ColdBonusPct,
            (243, 4) => K::PoisonBonusPct,
            (243, 5) => K::ArcaneBonusPct,
            (243, 6) => K::HolyBonusPct,
            (244, 0) => K::PhysicalDamagePct,
            (244, 1) => K::FireDamagePct,
            (244, 2) => K::LightningDamagePct,
            (244, 3) => K::ColdDamagePct,
            (244, 4) => K::PoisonDamagePct,
            (244, 5) => K::ArcaneDamagePct,
            (244, 6) => K::HolyDamagePct,
            _ => return None,
        })
    }

    fn supports_set_bonus(&self) -> bool {
        use AffixKind as K;
        // The weapon-specific on-hit variants share tags with hero-wide ones.
        if matches!(self.attribute, 1140..=1147) {
            return false;
        }
        self.kind.targets_power()
            || matches!(
                self.kind,
                K::Strength
                    | K::Dexterity
                    | K::Intelligence
                    | K::Vitality
                    | K::CritChancePct
                    | K::CritDamagePct
                    | K::LifeOnHit
                    | K::MoveSpeedPct
                    | K::MaxLifePct
                    | K::AllResist
                    | K::DamagePct
                    | K::AttackSpeedPct
                    | K::LifeRegen
                    | K::LifeStealPct
                    | K::LifeOnKill
                    | K::Thorns
                    | K::FireThorns
                    | K::HolyThorns
                    | K::FuryRegen
                    | K::BlockChancePct
                    | K::DamageReductionPct
                    | K::GoldFindPct
                    | K::MagicFindPct
                    | K::ExperiencePct
                    | K::ExperienceOnKill
                    | K::HealthGlobeBonus
                    | K::GlobeChancePct
                    | K::PickupRadius
                    | K::CcReductionPct
                    | K::CooldownReductionPct
                    | K::AreaDamagePct
                    | K::ResourceCostReductionPct
                    | K::EliteDamagePct
                    | K::EliteReductionPct
                    | K::MissileReductionPct
                    | K::MeleeReductionPct
                    | K::StunOnHitPct
                    | K::FreezeOnHitPct
                    | K::SlowOnHitPct
                    | K::FearOnHitPct
                    | K::BlindOnHitPct
                    | K::ChillOnHitPct
                    | K::ImmobilizeOnHitPct
                    | K::KnockbackOnHitPct
                    | K::ManaMax
                    | K::ArcanePowerMax
                    | K::FuryMax
                    | K::SpiritMax
                    | K::DisciplineMax
                    | K::WrathMax
                    | K::EssenceMax
                    | K::ManaRegen
                    | K::ArcanePowerRegen
                    | K::SpiritRegen
                    | K::HatredRegen
                    | K::DisciplineRegen
                    | K::WrathRegen
                    | K::ManaOnHit
                    | K::ManaOnKill
                    | K::ManaOnCrit
                    | K::ArcanePowerOnCrit
                    | K::SpiritOnCrit
                    | K::FuryHeal
                    | K::SpiritHeal
                    | K::WrathHeal
                    | K::PhysicalResist
                    | K::FireResist
                    | K::LightningResist
                    | K::ColdResist
                    | K::PoisonResist
                    | K::ArcaneResist
                    | K::FireReductionPct
                    | K::LightningReductionPct
                    | K::ColdReductionPct
                    | K::PoisonReductionPct
                    | K::ArcaneReductionPct
                    | K::HolyReductionPct
                    | K::PhysicalDamagePct
                    | K::FireDamagePct
                    | K::LightningDamagePct
                    | K::ColdDamagePct
                    | K::PoisonDamagePct
                    | K::ArcaneDamagePct
                    | K::HolyDamagePct
                    | K::FireBonusPct
                    | K::LightningBonusPct
                    | K::ColdBonusPct
                    | K::PoisonBonusPct
                    | K::ArcaneBonusPct
                    | K::HolyBonusPct
                    | K::DamageUndeadPct
                    | K::DamageDemonPct
                    | K::DamageBeastPct
                    | K::DamageHumanPct
                    | K::DamageToLifePct
                    | K::RootResistPct
                    | K::FreezeResistPct
                    | K::StunRootFreezeResistPct
            )
    }

    pub fn is_valid(&self) -> bool {
        if self.kind == AffixKind::PassiveGrant {
            return self.attribute == 1293 && self.param > 0 && self.min == 1. && self.max == 1.;
        }
        if self.kind == AffixKind::DamageReductionPct && self.attribute == 1293 {
            return self.param > 0
                && valid_range(self.min, self.max)
                && self.min > 0.
                && self.max < 100.;
        }
        Self::kind_for(self.attribute, self.param) == Some(self.kind)
            && self.kind.valid_values(self.min, self.max)
    }

    /// Rolled items retain ordered tags but no row boundaries. Require a
    /// complete shield prefix or a complete bleed row before flattening.
    pub fn is_valid_row(row: &[Self]) -> bool {
        if row.is_empty() || !row.iter().all(Self::is_valid) {
            return false;
        }
        if row.iter().any(|m| m.kind == AffixKind::PassiveGrant) {
            return row.len() == 1;
        }
        if row.iter().any(|m| m.kind.is_shield()) {
            let [chance, min, delta, rest @ ..] = row else {
                return false;
            };
            if [chance.kind, min.kind, delta.kind] != AffixKind::SHIELD
                || !(min.max + delta.max).is_finite()
                || rest.iter().any(|m| m.kind.is_shield())
            {
                return false;
            }
        }
        if !row.iter().any(|m| m.kind.is_bleed()) {
            return true;
        }
        let [chance, amount, third] = row else {
            return false;
        };
        match [chance.kind, amount.kind, third.kind] {
            AffixKind::FLAT_BLEED => (amount.max + third.max).is_finite(),
            AffixKind::WEAPON_BLEED => true,
            _ => false,
        }
    }
}

/// An affix as defined in data (`AffixList`): what it modifies, its value range, the
/// item levels and item types it rolls on, and its exclusivity group.
#[derive(Clone, Debug, PartialEq)]
pub struct AffixDef {
    /// Secondary source selector, independent of primary group exclusivity.
    pub family: i32,
    pub id: String,
    /// Complete list, including the first. Empty only for legacy scalar definitions.
    pub modifiers: Vec<AffixModifier>,
    pub kind: AffixKind,
    pub min: f32,
    pub max: f32,
    pub ilvl_min: u16,
    pub ilvl_max: u16,
    pub group: i32,
    /// Item type GBIDs it applies to (empty: any).
    pub item_types: Vec<i32>,
    /// Rolls only on legendary and set items.
    pub legendary_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemAffix {
    /// Positive only for modifiers tied to one active skill. Older saves omit it.
    pub power_sno: i32,
    pub kind: AffixKind,
    pub value: f32,
}

/// Set membership comes from the current catalog, including for older saved gear.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetCatalog {
    pub members: BTreeMap<String, (i32, EquipSlot)>,
    pub tiers: BTreeMap<i32, Vec<SetTier>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetTier {
    pub pieces: u8,
    pub modifiers: Vec<AffixModifier>,
}

impl SetTier {
    /// Older type-33 tiers use base stats where later item-style rows use
    /// 1210/1211. This interpretation is limited to unparameterized set
    /// constants. Keep the original attribute in the packed row.
    pub fn kind_for(attribute: i32, param: i32) -> Option<AffixKind> {
        match (attribute, param) {
            (12, -1) => Some(AffixKind::Intelligence),
            (13, -1) => Some(AffixKind::Vitality),
            _ => AffixModifier::kind_for(attribute, param),
        }
    }

    /// Each bonus is one complete, constant row. A set has no individual item
    /// on which to apply local weapon, armor, socket or level modifiers.
    pub fn valid(&self) -> bool {
        (2..=EQUIP_SLOT_COUNT).contains(&usize::from(self.pieces))
            && (1..=8).contains(&self.modifiers.len())
            && self.modifiers.iter().all(|m| {
                m.min > 0.
                    && m.min == m.max
                    && ((Self::kind_for(m.attribute, m.param) == Some(m.kind)
                        && m.kind.valid_values(m.min, m.max))
                        || (m.kind == AffixKind::DamageReductionPct && m.is_valid()))
                    && m.supports_set_bonus()
            })
    }
}

impl SetCatalog {
    fn equipped_sets<'a>(
        &'a self,
        inv: &'a Inventory,
        level: u32,
    ) -> impl Iterator<Item = i32> + 'a {
        // Only rings can occupy two valid slots with the same template.
        let mut ring = None;
        inv.active_items(level).filter_map(move |item| {
            let id = item.template_id.as_str();
            let &(set_id, slot) = self.members.get(id)?;
            if id.is_empty() || set_id == -1 || !slot.matches(item.slot) {
                return None;
            }
            if matches!(slot, EquipSlot::Ring1 | EquipSlot::Ring2) && ring.replace(id) == Some(id) {
                return None;
            }
            Some(set_id)
        })
    }

    pub fn count(&self, inv: &Inventory, level: u32, set_id: i32) -> usize {
        self.equipped_sets(inv, level)
            .filter(|&id| id == set_id)
            .count()
    }

    pub fn active_affixes(&self, inv: &Inventory, level: u32) -> Vec<ItemAffix> {
        let mut bonuses = Vec::new();
        if self.tiers.is_empty() {
            return bonuses;
        }
        let mut counts = BTreeMap::new();
        for id in self.equipped_sets(inv, level) {
            *counts.entry(id).or_insert(0usize) += 1;
        }
        for (id, count) in counts {
            let Some(tiers) = self.tiers.get(&id) else {
                continue;
            };
            // Apply every unambiguous threshold in order, independent of row order.
            for pieces in 2..=count {
                let mut rows = tiers.iter().filter(|t| usize::from(t.pieces) == pieces);
                let Some(tier) = rows.next() else { continue };
                if rows.next().is_some() || !tier.valid() {
                    continue;
                }
                bonuses.extend(tier.modifiers.iter().map(|m| ItemAffix {
                    power_sno: m.power_sno(),
                    kind: m.kind,
                    value: m.min,
                }));
            }
        }
        bonuses
    }
}

/// Ranged equipment identified by its primary ItemType, never by a display
/// string, a parent type or an item's filename. The fixed flags in some
/// source rows redundantly encode the same class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangedKind {
    Bow,
    Crossbow,
    HandCrossbow,
    Quiver,
}

impl RangedKind {
    pub fn from_item_type(hash: i32, slot: EquipSlot) -> Option<Self> {
        match slot {
            EquipSlot::Weapon if hash == gbid_hash("Bow") => Some(Self::Bow),
            EquipSlot::Weapon if hash == gbid_hash("Crossbow") => Some(Self::Crossbow),
            EquipSlot::Weapon if hash == gbid_hash("HandXbow") => Some(Self::HandCrossbow),
            EquipSlot::Offhand if hash == gbid_hash("Quiver") => Some(Self::Quiver),
            _ => None,
        }
    }

    pub const fn marker(self) -> i32 {
        match self {
            Self::Bow => 502,
            Self::Crossbow | Self::HandCrossbow => 503,
            Self::Quiver => 527,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Bow => "弓",
            Self::Crossbow => "弩",
            Self::HandCrossbow => "手弩",
            Self::Quiver => "箭袋",
        }
    }
}

/// Authored slot index and signed selector. A zero level has no explicit
/// override and uses the template's own level in the offline policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AffixSlot {
    pub index: u8,
    pub group: i32,
    pub level: u16,
}

impl AffixSlot {
    pub fn matches(self, a: &AffixDef) -> bool {
        !matches!(self.group, 0 | -1) && (a.group == self.group || a.family == self.group)
    }

    pub fn accepts(
        self,
        a: &AffixDef,
        slots: &[Self],
        rarity: ItemRarity,
        ilvl: u16,
        types: &[i32],
        intrinsic: &[AffixModifier],
    ) -> bool {
        self.matches(a)
            && (self.group == a.group || !slots.iter().any(|s| s.group == a.group))
            && (a.kind != AffixKind::PassiveGrant
                || (self.group == a.group && rarity == ItemRarity::Legendary))
            && a.in_band(rarity, self.level_for(ilvl), types)
            && !a.overlaps(intrinsic)
    }

    pub fn level_for(self, template_level: u16) -> u16 {
        if self.level == 0 {
            template_level
        } else {
            self.level
        }
    }
}

#[derive(Clone, Debug)]
pub struct ItemTemplate {
    /// Empty in older catalogs. Separate from unconditional intrinsic stats.
    pub affix_slots: Vec<AffixSlot>,
    pub id: String,
    pub name: String,
    pub slot: EquipSlot,
    pub rarity_hint: ItemRarity,
    pub item_level: u16,
    pub req_level: u16,
    pub base_gold: u32,
    pub app_sno: i32,
    pub dmg_min: f32,
    pub dmg_max: f32,
    pub aps: f32,
    pub armor: f32,
    pub armor_delta: f32,
    /// Item type GBID and its ancestors (matches affix item types).
    pub type_hashes: Vec<i32>,
    /// Ordered attributes supplied by the item row itself.
    pub intrinsic: Vec<AffixModifier>,
    /// Eligible for stat rolls, independent of model availability.
    pub usable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemInstance {
    pub uid: u64,
    pub template_id: String,
    pub name: String,
    pub slot: EquipSlot,
    pub rarity: ItemRarity,
    pub item_level: u16,
    pub req_level: u16,
    pub app_sno: i32,
    pub dmg_min: f32,
    pub dmg_max: f32,
    pub aps: f32,
    pub armor: f32,
    pub affixes: Vec<ItemAffix>,
    pub sell_value: u32,
    /// Gems socketed into the item (gem ids; their effects are in `affixes`).
    pub gems: Vec<String>,
}

/// Values rolled once on the item. Only the absorption amount is sampled per hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShieldBlock {
    pub chance_pct: f32,
    pub min: f32,
    pub delta: f32,
}

impl ShieldBlock {
    /// Expected fraction of a hit absorbed, including the cap at its damage.
    fn expected_fraction(self, hit: f32) -> f32 {
        if hit <= self.min {
            1.
        } else if hit >= self.min + self.delta || self.delta == 0. {
            (self.min + self.delta * 0.5) / hit
        } else {
            let excess = hit - self.min;
            1. - 0.5 * (excess / self.delta) * (excess / hit)
        }
    }
}

impl ItemInstance {
    /// Intrinsics precede recipe, random and socket effects. Reject partial,
    /// repeated or misplaced shield fields, including in imported saves.
    pub fn shield_block(&self) -> Option<ShieldBlock> {
        if self.slot != EquipSlot::Offhand {
            return None;
        }
        let [chance, min, delta, rest @ ..] = self.affixes.as_slice() else {
            return None;
        };
        if [chance.kind, min.kind, delta.kind] != AffixKind::SHIELD
            || rest.iter().any(|m| m.kind.is_shield())
            || !(min.value + delta.value).is_finite()
            || [chance, min, delta]
                .iter()
                .any(|m| m.power_sno != -1 || !m.kind.valid_values(m.value, m.value))
        {
            return None;
        }
        Some(ShieldBlock {
            chance_pct: chance.value,
            min: min.value,
            delta: delta.value,
        })
    }

    /// Coarse item power score used for quick upgrade hints and headless smoke tests.
    pub fn power_score(&self) -> f32 {
        let base_dps = (self.dmg_min + self.dmg_max) * 0.5 * self.aps.max(1.0);
        let affix_sum: f32 = self
            .affixes
            .iter()
            .map(|a| match a.kind {
                AffixKind::PassiveGrant
                | AffixKind::ProcPower
                | AffixKind::ShieldBlockMin
                | AffixKind::ShieldBlockDelta => 0.0,
                AffixKind::BonusDamage => a.value * 2.4,
                AffixKind::Strength | AffixKind::Dexterity | AffixKind::Intelligence => {
                    a.value * 1.2
                }
                AffixKind::Vitality => a.value * 0.9,
                AffixKind::CritChancePct => a.value * 4.5,
                AffixKind::CritDamagePct => a.value * 0.6,
                AffixKind::BonusArmor => a.value * 0.35,
                AffixKind::LifeOnHit => a.value * 0.5,
                AffixKind::MoveSpeedPct => a.value * 1.5,
                AffixKind::MaxLifePct => a.value * 1.8,
                AffixKind::AllResist => a.value * 1.4,
                AffixKind::AllStats => a.value * 3.0,
                AffixKind::MinDamage | AffixKind::MaxDamage | AffixKind::ElementalDamage => {
                    a.value * 1.2
                }
                AffixKind::DamagePct
                | AffixKind::SkillDamagePct
                | AffixKind::ElementalDamagePct
                | AffixKind::FireBonusPct
                | AffixKind::LightningBonusPct
                | AffixKind::ColdBonusPct
                | AffixKind::PoisonBonusPct
                | AffixKind::ArcaneBonusPct
                | AffixKind::HolyBonusPct => a.value * 2.0,
                AffixKind::AttackSpeedPct => a.value * 3.0,
                AffixKind::WeaponApsBonus => a.value * 40.0,
                AffixKind::AreaDamagePct | AffixKind::CooldownReductionPct => a.value * 1.5,
                _ => a.value * 0.5,
            })
            .sum();
        base_dps * 2.0 + self.armor * 0.35 + affix_sum + (self.rarity as u8 as f32) * 8.0
    }

    pub fn buy_value(&self) -> u32 {
        self.sell_value.saturating_mul(4).max(20)
    }

    pub fn display_name(&self) -> String {
        if self.rarity == ItemRarity::Common {
            self.name.clone()
        } else {
            format!("{} {}", self.rarity.label_zh(), self.name)
        }
    }
}

#[derive(Clone, Debug)]
pub enum DropKind {
    Gold(u32),
    HealthGlobe(f32),
    Item(ItemInstance),
}

#[derive(Clone, Debug)]
pub struct GroundDrop {
    pub id: u32,
    pub pos: [f32; 3],
    pub kind: DropKind,
    pub age: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CraftingMaterials {
    pub reusable_parts: u32,
    pub arcane_dust: u32,
    pub veiled_crystal: u32,
    pub forgotten_soul: u32,
    /// Rare elite reagent (`Crafting_Looted_Reagent`).
    pub deaths_breath: u32,
}

#[derive(Clone, Debug)]
pub struct CraftRecipe {
    pub id: String,
    pub name: String,
    pub slot: EquipSlot,
    pub rarity: ItemRarity,
    pub gold_cost: u32,
    pub parts_cost: u32,
    pub dust_cost: u32,
    pub crystal_cost: u32,
    pub soul_cost: u32,
    pub breath_cost: u32,
    /// Gems the recipe consumes: `(gem id, count)`.
    pub gem_cost: Vec<(String, u32)>,
    /// Exact equipment template IDs and counts required from the backpack.
    pub equipment_cost: Vec<(String, u32)>,
    /// Artisan that offers it (`0` blacksmith, `1` jeweler, `2` mystic).
    pub artisan: u8,
    /// Recipe level (hero level it unlocks at).
    pub level: u16,
    /// Exact output template ID. An unresolved result invalidates the recipe.
    pub result: String,
    /// Affix ids the recipe always puts on its item.
    pub fixed_affixes: Vec<String>,
    /// Additional choices, independent of fixed rows and their modifier counts.
    pub random_affixes: u32,
}

/// A gem from data: its level and what it grants per item type when socketed.
#[derive(Clone, Debug, PartialEq)]
pub struct GemDef {
    pub id: String,
    pub name: String,
    pub item_level: u16,
    /// `(item type GBID, effect, value)`.
    pub effects: Vec<(i32, AffixKind, f32)>,
}

impl GemDef {
    /// A more specific effect shadows its ancestors. All is the default
    /// socket category for non-helm, non-weapon equipment only.
    pub fn effects_for(&self, slot: EquipSlot, types: &[i32]) -> Option<Vec<ItemAffix>> {
        let all = gbid_hash("All");
        let category = match slot {
            EquipSlot::Weapon => gbid_hash("Weapon"),
            EquipSlot::Helm => gbid_hash("Helm"),
            _ => all,
        };
        let selected = types
            .iter()
            .copied()
            .filter(|&ty| ty != all)
            .chain([category])
            .find(|&ty| self.effects.iter().any(|e| e.0 == ty))?;
        self.effects
            .iter()
            .filter(|e| e.0 == selected)
            .map(|&(_, kind, value)| {
                value.is_finite().then_some(ItemAffix {
                    power_sno: -1,
                    kind,
                    value,
                })
            })
            .collect()
    }
}

/// A jeweler combine recipe from data: `count` of gem `from` + gold → one gem `to`.
#[derive(Clone, Debug, PartialEq)]
pub struct GemRecipe {
    pub level: u16,
    pub id: String,
    pub from: String,
    pub count: u32,
    pub gold: u32,
    pub to: String,
    /// Extra reagents: death's breath.
    pub breath_cost: u32,
}

/// Open sockets of an item (its `Sockets` affixes minus gems already in).
pub fn open_sockets(item: &ItemInstance) -> usize {
    let total: f32 = item
        .affixes
        .iter()
        .filter(|a| a.kind == AffixKind::Sockets)
        .map(|a| a.value)
        .sum();
    (total.round().max(0.0) as usize).saturating_sub(item.gems.len())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub equipped: Vec<Option<ItemInstance>>,
    pub bag: Vec<ItemInstance>,
    pub gold: u32,
    pub materials: CraftingMaterials,
    pub next_uid: u64,
    /// Gem stacks: `(gem id, count)`.
    pub gems: Vec<(String, u32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkillBonuses {
    pub damage_pct: f32,
    pub cost: f32,
    pub cost_pct: f32,
    pub cooldown: f32,
    pub cooldown_pct: f32,
    pub duration: f32,
    pub crit_pct: f32,
}

/// One equipped row, in display units, evaluated against the weapon at hit time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BleedSource {
    pub chance_pct: f32,
    pub min: f32,
    pub delta: f32,
    pub seconds: f32,
}

impl Inventory {
    pub fn grants_passive(&self, level: u32, source: i32) -> bool {
        source > 0
            && self.active_items(level).any(|it| {
                it.rarity == ItemRarity::Legendary
                    && it.affixes.iter().any(|a| {
                        a.kind == AffixKind::PassiveGrant && a.value == 1. && a.power_sno == source
                    })
            })
    }

    fn active_items(&self, level: u32) -> impl Iterator<Item = &ItemInstance> {
        self.equipped
            .iter()
            .zip(EquipSlot::ALL)
            .filter_map(move |(item, slot)| {
                item.as_ref()
                    .filter(|it| it.slot.matches(slot) && u32::from(it.req_level) <= level)
            })
    }

    pub(crate) fn bleed_sources(
        &self,
        level: u32,
        weapon_damage: f32,
    ) -> impl Iterator<Item = BleedSource> + '_ {
        // Never pool chances or complete a partial triplet with another item's stats.
        self.active_items(level).flat_map(move |it| {
            it.affixes.windows(3).filter_map(move |row| {
                let [chance, amount, third] = row else {
                    return None;
                };
                let (min, delta, seconds) = match [chance.kind, amount.kind, third.kind] {
                    AffixKind::FLAT_BLEED => (amount.value, third.value, 5.),
                    AffixKind::WEAPON_BLEED => {
                        (weapon_damage * (amount.value * 0.01), 0., third.value)
                    }
                    _ => return None,
                };
                if min <= 0.
                    || !(min + delta).is_finite()
                    || row
                        .iter()
                        .any(|a| a.power_sno != -1 || !a.kind.valid_values(a.value, a.value))
                {
                    return None;
                }
                Some(BleedSource {
                    chance_pct: chance.value,
                    min,
                    delta,
                    seconds,
                })
            })
        })
    }

    pub fn skill_bonuses(&self, hero_level: u32, power: i32) -> SkillBonuses {
        self.skill_bonuses_with_sets(hero_level, power, &[])
    }

    pub(crate) fn skill_bonuses_with_sets(
        &self,
        hero_level: u32,
        power: i32,
        set_affixes: &[ItemAffix],
    ) -> SkillBonuses {
        let mut b = SkillBonuses::default();
        if power <= 0 {
            return b;
        }
        for a in self
            .active_items(hero_level)
            .flat_map(|it| &it.affixes)
            .chain(set_affixes)
            .filter(|a| a.power_sno == power && a.value.is_finite())
        {
            match a.kind {
                AffixKind::PowerDamagePct => b.damage_pct += a.value,
                AffixKind::PowerResourceReduction => b.cost += a.value,
                AffixKind::PowerResourcePct => {
                    b.cost_pct += (100. - b.cost_pct).max(0.) * a.value.clamp(0., 100.) * 0.01;
                }
                AffixKind::PowerCooldownReduction => b.cooldown += a.value,
                AffixKind::PowerCooldownPct => {
                    b.cooldown_pct +=
                        (100. - b.cooldown_pct).max(0.) * a.value.clamp(0., 100.) * 0.01;
                }
                AffixKind::PowerDurationIncrease => b.duration += a.value,
                AffixKind::PowerCritPct => b.crit_pct += a.value,
                _ => {}
            }
        }
        b
    }

    pub fn new() -> Self {
        Self {
            equipped: vec![None; EQUIP_SLOT_COUNT],
            bag: Vec::new(),
            gold: 150,
            materials: CraftingMaterials {
                reusable_parts: 2,
                arcane_dust: 1,
                veiled_crystal: 0,
                forgotten_soul: 0,
                deaths_breath: 0,
            },
            next_uid: 1,
            gems: Vec::new(),
        }
    }

    pub fn ensure_slots(&mut self) {
        if self.equipped.len() < EQUIP_SLOT_COUNT {
            self.equipped.resize(EQUIP_SLOT_COUNT, None);
        }
        if self.next_uid == 0 {
            self.next_uid = 1;
        }
    }

    pub fn alloc_uid(&mut self) -> u64 {
        let id = self.next_uid.max(1);
        self.next_uid = id.saturating_add(1);
        id
    }

    pub fn is_bag_full(&self) -> bool {
        self.bag.len() >= BACKPACK_CAPACITY
    }

    pub fn add_to_bag(&mut self, mut item: ItemInstance) -> bool {
        if self.is_bag_full() {
            return false;
        }
        if item.uid == 0 {
            item.uid = self.alloc_uid();
        }
        self.bag.push(item);
        true
    }

    pub fn equipped_at(&self, slot: EquipSlot) -> Option<&ItemInstance> {
        self.equipped.get(slot as usize).and_then(|o| o.as_ref())
    }

    fn target_slot(&self, slot: EquipSlot) -> EquipSlot {
        let other = match slot {
            EquipSlot::Ring1 => EquipSlot::Ring2,
            EquipSlot::Ring2 => EquipSlot::Ring1,
            _ => return slot,
        };
        if self.equipped_at(slot).is_some() && self.equipped_at(other).is_none() {
            other
        } else {
            slot
        }
    }

    /// Compatibility entry point for callers that have already checked the level.
    pub fn equip_from_bag(&mut self, bag_idx: usize) -> Option<String> {
        self.equip_from_bag_at_level(bag_idx, u32::MAX)
    }

    pub fn equip_from_bag_at_level(&mut self, bag_idx: usize, hero_level: u32) -> Option<String> {
        let item = self.bag.get(bag_idx)?;
        if u32::from(item.req_level) > hero_level {
            return None;
        }
        let target_slot = self.target_slot(item.slot);
        self.ensure_slots();
        let item = self.bag.remove(bag_idx);
        let label = item.display_name();
        if let Some(prev) = self.equipped[target_slot as usize].replace(item) {
            self.bag.insert(bag_idx.min(self.bag.len()), prev);
        }
        Some(label)
    }

    pub fn unequip_slot(&mut self, slot: EquipSlot) -> bool {
        self.ensure_slots();
        if self.is_bag_full() {
            return false;
        }
        if let Some(item) = self.equipped[slot as usize].take() {
            self.bag.push(item);
            true
        } else {
            false
        }
    }

    pub fn sell_from_bag(&mut self, bag_idx: usize) -> Option<(String, u32)> {
        if bag_idx >= self.bag.len() {
            return None;
        }
        let item = self.bag.remove(bag_idx);
        let val = item.sell_value.max(1);
        self.gold = self.gold.saturating_add(val);
        Some((item.display_name(), val))
    }

    pub fn buy_item(&mut self, item: &ItemInstance) -> Result<String, &'static str> {
        let cost = item.buy_value();
        if self.gold < cost {
            return Err("金币不足");
        }
        if self.is_bag_full() {
            return Err("背包已满");
        }
        self.gold -= cost;
        let mut owned = item.clone();
        owned.uid = self.alloc_uid();
        let name = owned.display_name();
        self.bag.push(owned);
        Ok(name)
    }

    pub fn salvage_from_bag(&mut self, bag_idx: usize) -> Option<(String, CraftingMaterials)> {
        self.salvage_with_policy(bag_idx, default_drop_policy())
    }

    pub fn salvage_with_policy(
        &mut self,
        bag_idx: usize,
        policy: &DropPolicy,
    ) -> Option<(String, CraftingMaterials)> {
        let gain = policy.salvage_yield(self.bag.get(bag_idx)?.rarity);
        let item = self.bag.remove(bag_idx);
        self.materials.add(gain);
        for gem in &item.gems {
            self.add_gems(gem, 1);
        }
        Some((item.display_name(), gain))
    }

    pub fn salvage_all_common_magic(&mut self) -> (usize, CraftingMaterials) {
        self.salvage_bulk_with_policy(default_drop_policy())
    }

    pub fn salvage_bulk_with_policy(&mut self, policy: &DropPolicy) -> (usize, CraftingMaterials) {
        let mut total = CraftingMaterials::default();
        let mut count = 0;
        for index in (0..self.bag.len()).rev() {
            if matches!(
                self.bag[index].rarity,
                ItemRarity::Common | ItemRarity::Magic
            ) {
                if let Some((_, gain)) = self.salvage_with_policy(index, policy) {
                    total.add(gain);
                    count += 1;
                }
            }
        }
        (count, total)
    }

    pub fn gem_count(&self, id: &str) -> u32 {
        self.gems
            .iter()
            .filter(|(g, _)| g == id)
            .fold(0u32, |total, (_, n)| total.saturating_add(*n))
    }

    pub fn add_gems(&mut self, id: &str, n: u32) {
        if id.is_empty() || n == 0 {
            return;
        }
        match self.gems.iter_mut().find(|(g, _)| g == id) {
            Some((_, c)) => *c = c.saturating_add(n),
            None => self.gems.push((id.to_string(), n)),
        }
    }

    // Preflight every debit together. Older saves can contain several stacks of the same gem.
    fn gem_payment<'a>(
        &self,
        costs: impl IntoIterator<Item = (&'a str, u32)>,
    ) -> Result<Vec<(usize, u32)>, &'static str> {
        let mut needed = BTreeMap::<&str, u32>::new();
        for (id, n) in costs {
            if id.is_empty() || n == 0 {
                return Err("无效配方");
            }
            let total = needed.entry(id).or_default();
            *total = total.checked_add(n).ok_or("无效配方")?;
        }
        let mut debits = Vec::new();
        for (i, (id, count)) in self.gems.iter().enumerate() {
            if let Some(n) = needed.get_mut(id.as_str()) {
                let take = (*n).min(*count);
                if take > 0 {
                    debits.push((i, take));
                    *n -= take;
                }
            }
        }
        if needed.values().any(|&n| n != 0) {
            return Err("宝石不足");
        }
        Ok(debits)
    }

    fn pay_gems(&mut self, debits: Vec<(usize, u32)>) {
        if debits.is_empty() {
            return;
        }
        for (idx, n) in debits {
            self.gems[idx].1 -= n;
        }
        self.gems.retain(|(_, n)| *n != 0);
    }

    /// Jeweler: combine gems by a data recipe.
    pub fn combine_gems(&mut self, recipe: &GemRecipe) -> Result<(), &'static str> {
        self.combine_gems_at_level(recipe, 1, 1)
    }

    /// An additional gate may tighten, but never lower, the authored requirement.
    pub fn combine_gems_at_level(
        &mut self,
        recipe: &GemRecipe,
        hero_level: u32,
        unlock_level: u16,
    ) -> Result<(), &'static str> {
        if hero_level < u32::from(recipe.level.max(unlock_level)) {
            return Err("等级不足");
        }
        if recipe.id.is_empty() || recipe.to.is_empty() || recipe.from == recipe.to {
            return Err("无效配方");
        }
        if self.gem_count(&recipe.to) == u32::MAX {
            return Err("宝石数量已满");
        }
        if self.gold < recipe.gold {
            return Err("金币不足");
        }
        if self.materials.deaths_breath < recipe.breath_cost {
            return Err("材料不足");
        }
        let debits = self.gem_payment([(recipe.from.as_str(), recipe.count)])?;
        self.pay_gems(debits);
        self.materials.deaths_breath -= recipe.breath_cost;
        self.gold -= recipe.gold;
        self.add_gems(&recipe.to, 1);
        Ok(())
    }

    /// Jeweler: socket the highest-level owned gem into the equipped item in `slot`;
    /// returns the gem's name.
    pub fn socket_best_gem(
        &mut self,
        slot: EquipSlot,
        gems: &[GemDef],
        templates: &[ItemTemplate],
    ) -> Result<String, &'static str> {
        let Some(item) = self.equipped.get(slot as usize).and_then(|o| o.as_ref()) else {
            return Err("该部位没有装备");
        };
        if open_sockets(item) == 0 {
            return Err("没有空镶孔");
        }
        let template = exact_template(templates, &item.template_id, slot).ok_or("无效装备")?;
        let best = gems
            .iter()
            .filter(|g| self.gem_count(&g.id) > 0)
            .filter_map(|g| Some((g, g.effects_for(slot, &template.type_hashes)?)))
            .max_by_key(|(g, _)| g.item_level);
        let Some((gem, effects)) = best else {
            return Err("没有适合的宝石");
        };
        let (id, name) = (gem.id.clone(), gem.name.clone());
        let debits = self.gem_payment([(id.as_str(), 1)])?;
        self.pay_gems(debits);
        if let Some(Some(it)) = self.equipped.get_mut(slot as usize) {
            it.gems.push(id);
            it.affixes.extend(effects);
        }
        Ok(name)
    }

    pub fn craft(
        &mut self,
        recipe: &CraftRecipe,
        hero_level: u32,
        templates: &[ItemTemplate],
        affixes: &[AffixDef],
        rng: &mut u64,
    ) -> Result<ItemInstance, &'static str> {
        if recipe.id.is_empty() {
            return Err("无效配方");
        }
        let template =
            exact_template(templates, &recipe.result, recipe.slot).ok_or("无效配方产物")?;
        if hero_level < u32::from(recipe.level.max(template.req_level)) {
            return Err("等级不足");
        }
        if !template.usable
            || (template.rarity_hint >= ItemRarity::Set && template.rarity_hint != recipe.rarity)
        {
            return Err("无法制作该装备");
        }
        if self.next_uid == u64::MAX {
            return Err("装备编号已用尽");
        }
        if self.gold < recipe.gold_cost {
            return Err("金币不足");
        }
        if self.materials.reusable_parts < recipe.parts_cost
            || self.materials.arcane_dust < recipe.dust_cost
            || self.materials.veiled_crystal < recipe.crystal_cost
            || self.materials.forgotten_soul < recipe.soul_cost
            || self.materials.deaths_breath < recipe.breath_cost
        {
            return Err("材料不足");
        }
        // Reserve distinct bag positions. Without an explicit item selection every
        // eligible copy must be required, or we could destroy the wrong roll.
        let mut needed = BTreeMap::<&str, u32>::new();
        for (id, n) in &recipe.equipment_cost {
            if id.is_empty() || *n == 0 {
                return Err("无效配方");
            }
            let total = needed.entry(id).or_default();
            *total = total.checked_add(*n).ok_or("无效配方")?;
        }
        let mut consumed = Vec::new();
        for (index, gear) in self.bag.iter().enumerate() {
            let Some(count) = needed.get_mut(gear.template_id.as_str()) else {
                continue;
            };
            if !gear.gems.is_empty() {
                continue;
            }
            let input = exact_template(templates, &gear.template_id, gear.slot)
                .filter(|t| t.usable)
                .ok_or("无效装备材料")?;
            if input.rarity_hint >= ItemRarity::Set && input.rarity_hint != gear.rarity {
                return Err("无效装备材料");
            }
            *count = count
                .checked_sub(1)
                .ok_or("背包中有多件可用装备，请移走多余装备")?;
            consumed.push(index);
        }
        if needed.values().any(|&n| n != 0) {
            return Err("背包中缺少未镶嵌的装备材料");
        }
        if self.bag.len() - consumed.len() >= BACKPACK_CAPACITY {
            return Err("背包已满");
        }
        let debits = self.gem_payment(recipe.gem_cost.iter().map(|(id, n)| (id.as_str(), *n)))?;
        let mut fixed: Vec<&AffixDef> = Vec::with_capacity(recipe.fixed_affixes.len());
        for id in &recipe.fixed_affixes {
            let mut matches = affixes.iter().filter(|a| a.id == *id);
            let a = matches.next().ok_or("缺少配方词缀")?;
            if id.is_empty()
                || matches.next().is_some()
                || !a.valid_range()
                || fixed.iter().any(|f| f.id == *id || f.same_group(a))
            {
                return Err("无效配方词缀");
            }
            fixed.push(a);
        }
        // A row may emit multiple stats. Count selections, never output entries.
        // Stage RNG and UID so even an exhausted group pool is atomic.
        let mut staged_rng = *rng;
        let mut item = instantiate_item(
            &mut staged_rng,
            0,
            hero_level,
            recipe.slot,
            recipe.rarity,
            Some(template),
            affixes,
            &fixed,
            Some(recipe.random_affixes),
        )
        .ok_or("可用词缀不足")?;
        item.uid = self.alloc_uid();
        *rng = staged_rng;
        self.gold -= recipe.gold_cost;
        self.materials.reusable_parts -= recipe.parts_cost;
        self.materials.arcane_dust -= recipe.dust_cost;
        self.materials.veiled_crystal -= recipe.crystal_cost;
        self.materials.forgotten_soul -= recipe.soul_cost;
        self.materials.deaths_breath -= recipe.breath_cost;
        self.pay_gems(debits);
        for index in consumed.into_iter().rev() {
            self.bag.remove(index);
        }
        self.bag.push(item.clone());
        Ok(item)
    }
}

impl CraftingMaterials {
    fn add(&mut self, other: Self) {
        self.reusable_parts = self.reusable_parts.saturating_add(other.reusable_parts);
        self.arcane_dust = self.arcane_dust.saturating_add(other.arcane_dust);
        self.veiled_crystal = self.veiled_crystal.saturating_add(other.veiled_crystal);
        self.forgotten_soul = self.forgotten_soul.saturating_add(other.forgotten_soul);
        self.deaths_breath = self.deaths_breath.saturating_add(other.deaths_breath);
    }
}

pub fn salvage_yield(rarity: ItemRarity) -> CraftingMaterials {
    default_drop_policy().salvage_yield(rarity)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResourceStats {
    pub max: f32,
    pub regen: f32,
    pub on_hit: f32,
    pub on_crit: f32,
    pub on_kill: f32,
    pub life_per_spent: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DerivedStats {
    pub passives: crate::passives::Bonuses,
    pub strength: f32,
    pub dexterity: f32,
    pub intelligence: f32,
    pub vitality: f32,
    pub max_hp: f32,
    pub armor: f32,
    pub damage_min: f32,
    pub damage_max: f32,
    pub aps: f32,
    pub dps: f32,
    pub crit_chance: f32,
    pub crit_damage: f32,
    pub life_on_hit: f32,
    pub move_speed_mult: f32,
    pub all_resist: f32,
    pub weapon_app_sno: i32,
    /// Utility stats (percent points / per-second amounts) summed from affixes.
    pub gold_find: f32,
    pub magic_find: f32,
    pub exp_bonus: f32,
    pub life_regen: f32,
    pub life_steal: f32,
    pub thorns: f32,
    pub fire_thorns: f32,
    pub holy_thorns: f32,
    /// Total percentage including the equipped shield and bonus affixes.
    pub block_chance: f32,
    pub shield_block: Option<ShieldBlock>,
    pub damage_reduction: f32,
    pub cooldown_reduction: f32,
    pub pickup_radius: f32,
    pub resource_bonus: f32,
    pub resource_cost_reduction: f32,
    pub elite_damage: f32,
    pub damage_vs_type: [f32; 4],
    pub elite_reduction: f32,
    pub melee_reduction: f32,
    pub missile_reduction: f32,
    pub life_on_kill: f32,
    pub exp_on_kill: f32,
    pub health_globe_bonus: f32,
    pub globe_chance: f32,
    pub cc_reduction: f32,
    pub root_resist: f32,
    pub freeze_resist: f32,
    pub damage_to_life: f32,
    pub area_damage: f32,
    pub stun_on_hit: f32,
    pub freeze_on_hit: f32,
    pub slow_on_hit: f32,
    pub fear_on_hit: f32,
    pub blind_on_hit: f32,
    pub chill_on_hit: f32,
    pub immobilize_on_hit: f32,
    pub knockback_on_hit: f32,
    /// Indexed by GameBalance element (physical, fire, lightning, cold, poison, arcane, holy).
    pub resist: [f32; 7],
    pub element_reduction: [f32; 7],
    pub element_damage: [f32; 7],
    /// Legacy Damage_Type_Percent_Bonus (attr 243, params 1..=6): adds % of
    /// physical weapon/flat damage as bonus elemental damage.
    pub element_type_bonus: [f32; 7],
    pub resources: [ResourceStats; 9],
    /// Percent chance on hit to stun / slow the target.
    pub hit_effect: f32,
    /// Chance (0..1) per hit to unleash a legendary power burst.
    pub proc_chance: f32,
}

impl DerivedStats {
    pub fn resource_for(&self, class: HeroClass) -> ResourceStats {
        self.resources[match class {
            HeroClass::WitchDoctor => 0,
            HeroClass::Wizard => 1,
            HeroClass::Barbarian => 2,
            HeroClass::Monk => 3,
            HeroClass::DemonHunter => 5,
            HeroClass::Crusader => 7,
            HeroClass::Necromancer => 8,
        }]
    }

    /// Resolve each typed component using its own elemental multiplier.
    /// Elite and monster-type modifiers are applied once to the combined hit.
    pub fn retaliation_damage(&self) -> f32 {
        self.thorns.max(0.)
            + self.fire_thorns.max(0.) * self.damage_multiplier(false, Some(1)).max(0.)
            + self.holy_thorns.max(0.) * self.damage_multiplier(false, Some(6)).max(0.)
    }

    pub fn resource_cost(&self, cost: f32) -> f32 {
        cost * (1.0 - self.resource_cost_reduction * 0.01).max(0.0)
    }

    /// Reduction from typed gear, before armor and block. Unknown elements
    /// receive only the all-resistance term, never an arbitrary single resist.
    pub fn resistance_multiplier(&self, element: Option<usize>) -> f32 {
        let specific = element
            .and_then(|i| self.resist.get(i))
            .copied()
            .unwrap_or_default();
        let reduction = element
            .and_then(|i| self.element_reduction.get(i))
            .copied()
            .unwrap_or_default();
        (1.0 - reduction * 0.01).max(0.0) * 120.0 / (120.0 + (self.all_resist + specific).max(0.0))
    }

    pub fn damage_multiplier(&self, elite: bool, element: Option<usize>) -> f32 {
        let bonus = element
            .and_then(|i| self.element_damage.get(i))
            .copied()
            .unwrap_or_default();
        (1.0 + bonus * 0.01)
            * if elite {
                1.0 + self.elite_damage * 0.01
            } else {
                1.0
            }
    }

    pub fn compute(level: u32, inv: &Inventory, default_weapon_app_sno: i32) -> Self {
        Self::compute_for_class(
            level,
            inv,
            default_weapon_app_sno,
            0,
            [10.0, 8.0, 8.0, 9.0],
            [3.0, 1.0, 1.0, 2.0],
        )
    }

    pub fn compute_for_class(
        level: u32,
        inv: &Inventory,
        default_weapon_app_sno: i32,
        primary_attr_idx: u8,
        base: [f32; 4],
        growth: [f32; 4],
    ) -> Self {
        Self::compute_with_sets(
            level,
            inv,
            default_weapon_app_sno,
            primary_attr_idx,
            (base, growth),
            &[],
            0.,
        )
    }

    pub(crate) fn compute_with_sets(
        level: u32,
        inv: &Inventory,
        default_weapon_app_sno: i32,
        primary_attr_idx: u8,
        (base, growth): ([f32; 4], [f32; 4]),
        set_affixes: &[ItemAffix],
        strength_per_gem: f32,
    ) -> Self {
        let lv = level.max(1) as f32;
        let mut s = Self {
            strength: base[0] + (lv - 1.0) * growth[0],
            dexterity: base[1] + (lv - 1.0) * growth[1],
            intelligence: base[2] + (lv - 1.0) * growth[2],
            vitality: base[3] + (lv - 1.0) * growth[3],
            max_hp: 320.0 + (lv - 1.0) * 24.0,
            armor: 4.0 + (lv - 1.0) * 1.5,
            damage_min: 28.0 + (lv - 1.0) * 4.0,
            damage_max: 40.0 + (lv - 1.0) * 5.0,
            aps: BASE_ATTACKS_PER_SECOND,
            dps: 0.0,
            crit_chance: 0.14,
            crit_damage: 0.65,
            life_on_hit: 0.0,
            move_speed_mult: 1.0,
            all_resist: 0.0,
            weapon_app_sno: default_weapon_app_sno,
            ..Self::default()
        };
        let mut dmg_pct = 0.0f32;
        let mut aps_pct = 0.0f32;
        let mut life_pct = 0.0f32;
        let mut ms_pct = 0.0f32;
        let mut phys_min = 0.0f32;
        let mut phys_max = 0.0f32;

        // Set affixes use the same stat arithmetic, with no item-local base or multiplier.
        let gear = inv
            .active_items(level)
            .map(|it| (Some(it), it.affixes.as_slice()));
        for (item, affixes) in gear.chain([(None, set_affixes)]) {
            if let Some(block) = item.and_then(ItemInstance::shield_block) {
                s.block_chance += block.chance_pct;
                s.shield_block = Some(block);
            }
            let mut armor_pct = 0.0f32;
            let mut armor = item.map_or(0., |it| it.armor);
            let mut weapon_pct = 0.0f32;
            let mut weapon_aps_bonus = 0.0f32;
            let mut weapon_speed_pct = 0.0f32;
            let mut bonus_dmg = 0.0f32;
            let mut element_min = [0.0; 7];
            let mut element_delta = [0.0; 7];
            let (mut lo, mut hi) = item.map_or((0., 0.), |it| (it.dmg_min, it.dmg_max));
            if let Some(weapon) = item.filter(|it| it.slot == EquipSlot::Weapon) {
                if weapon.aps > 0.0 {
                    s.aps = weapon.aps;
                }
                if weapon.app_sno > 0 {
                    s.weapon_app_sno = weapon.app_sno;
                }
            }
            for af in affixes {
                match af.kind {
                    AffixKind::DamageUndeadPct => s.damage_vs_type[0] += af.value,
                    AffixKind::DamageDemonPct => s.damage_vs_type[1] += af.value,
                    AffixKind::DamageBeastPct => s.damage_vs_type[2] += af.value,
                    AffixKind::DamageHumanPct => s.damage_vs_type[3] += af.value,
                    AffixKind::Strength => s.strength += af.value,
                    AffixKind::Dexterity => s.dexterity += af.value,
                    AffixKind::Intelligence => s.intelligence += af.value,
                    AffixKind::Vitality => s.vitality += af.value,
                    AffixKind::BonusDamage => bonus_dmg += af.value,
                    AffixKind::BonusArmor => armor += af.value,
                    AffixKind::CritChancePct => s.crit_chance += af.value * 0.01,
                    AffixKind::CritDamagePct => s.crit_damage += af.value * 0.01,
                    AffixKind::LifeOnHit => s.life_on_hit += af.value,
                    AffixKind::MoveSpeedPct => ms_pct += af.value,
                    AffixKind::MaxLifePct => life_pct += af.value,
                    AffixKind::AllResist => s.all_resist += af.value,
                    AffixKind::AllStats => {
                        s.strength += af.value;
                        s.dexterity += af.value;
                        s.intelligence += af.value;
                        s.vitality += af.value;
                    }
                    AffixKind::MinDamage => lo += af.value,
                    AffixKind::MaxDamage => hi += af.value,
                    AffixKind::DamagePct => dmg_pct += af.value,
                    AffixKind::AttackSpeedPct => aps_pct += af.value,
                    AffixKind::LifeRegen => s.life_regen += af.value,
                    AffixKind::LifeStealPct => s.life_steal += af.value,
                    AffixKind::Thorns => s.thorns += af.value,
                    AffixKind::FireThorns => s.fire_thorns += af.value,
                    AffixKind::HolyThorns => s.holy_thorns += af.value,
                    AffixKind::FuryRegen => s.resources[2].regen += af.value,
                    AffixKind::BlockChancePct => s.block_chance += af.value,
                    // Evaluated together by ItemInstance::shield_block above.
                    AffixKind::ShieldBlockChancePct
                    | AffixKind::ShieldBlockMin
                    | AffixKind::ShieldBlockDelta => {}
                    AffixKind::DamageReductionPct => s.damage_reduction += af.value,
                    AffixKind::GoldFindPct => s.gold_find += af.value,
                    AffixKind::MagicFindPct => s.magic_find += af.value,
                    AffixKind::ExperiencePct => s.exp_bonus += af.value,
                    AffixKind::PickupRadius => s.pickup_radius += af.value,
                    AffixKind::Sockets => {}
                    AffixKind::CooldownReductionPct => s.cooldown_reduction += af.value,
                    AffixKind::ResourceMax => s.resource_bonus += af.value,
                    AffixKind::ArmorPct => armor_pct += af.value,
                    AffixKind::WeaponDamagePct => weapon_pct += af.value,
                    AffixKind::WeaponSpeedPct => weapon_speed_pct += af.value,
                    AffixKind::WeaponApsBonus => weapon_aps_bonus += af.value,
                    AffixKind::EliteDamagePct => s.elite_damage += af.value,
                    AffixKind::EliteReductionPct => s.elite_reduction += af.value,
                    AffixKind::MeleeReductionPct => s.melee_reduction += af.value,
                    AffixKind::MissileReductionPct => s.missile_reduction += af.value,
                    AffixKind::LifeOnKill => s.life_on_kill += af.value,
                    AffixKind::ExperienceOnKill => s.exp_on_kill += af.value,
                    AffixKind::HealthGlobeBonus => s.health_globe_bonus += af.value,
                    AffixKind::GlobeChancePct => s.globe_chance += af.value,
                    AffixKind::CcReductionPct => s.cc_reduction += af.value,
                    AffixKind::DamageToLifePct => s.damage_to_life += af.value,
                    AffixKind::RootResistPct => s.root_resist += af.value,
                    AffixKind::FreezeResistPct => s.freeze_resist += af.value,
                    AffixKind::StunRootFreezeResistPct => {
                        s.root_resist += af.value;
                        s.freeze_resist += af.value;
                    }
                    // Inventory::bleed_sources reads each triplet together at impact.
                    AffixKind::BleedChancePct
                    | AffixKind::BleedMin
                    | AffixKind::BleedDelta
                    | AffixKind::WeaponBleedChancePct
                    | AffixKind::WeaponBleedDamagePct
                    | AffixKind::WeaponBleedSeconds => {}
                    AffixKind::AreaDamagePct => s.area_damage += af.value,
                    AffixKind::StunOnHitPct => s.stun_on_hit += af.value,
                    AffixKind::FreezeOnHitPct => s.freeze_on_hit += af.value,
                    AffixKind::SlowOnHitPct => s.slow_on_hit += af.value,
                    AffixKind::FearOnHitPct => s.fear_on_hit += af.value,
                    AffixKind::BlindOnHitPct => s.blind_on_hit += af.value,
                    AffixKind::ChillOnHitPct => s.chill_on_hit += af.value,
                    AffixKind::ImmobilizeOnHitPct => s.immobilize_on_hit += af.value,
                    AffixKind::KnockbackOnHitPct => s.knockback_on_hit += af.value,
                    AffixKind::ResourceCostReductionPct => {
                        s.resource_cost_reduction +=
                            (100.0 - s.resource_cost_reduction) * af.value * 0.01;
                    }
                    AffixKind::ManaMax => s.resources[0].max += af.value,
                    AffixKind::ArcanePowerMax => s.resources[1].max += af.value,
                    AffixKind::FuryMax => s.resources[2].max += af.value,
                    AffixKind::SpiritMax => s.resources[3].max += af.value,
                    AffixKind::DisciplineMax => s.resources[6].max += af.value,
                    AffixKind::WrathMax => s.resources[7].max += af.value,
                    AffixKind::EssenceMax => s.resources[8].max += af.value,
                    AffixKind::ManaRegen => s.resources[0].regen += af.value,
                    AffixKind::ArcanePowerRegen => s.resources[1].regen += af.value,
                    AffixKind::SpiritRegen => s.resources[3].regen += af.value,
                    AffixKind::HatredRegen => s.resources[5].regen += af.value,
                    AffixKind::DisciplineRegen => s.resources[6].regen += af.value,
                    AffixKind::WrathRegen => s.resources[7].regen += af.value,
                    AffixKind::ManaOnHit => s.resources[0].on_hit += af.value,
                    AffixKind::ManaOnKill => s.resources[0].on_kill += af.value,
                    AffixKind::ManaOnCrit => s.resources[0].on_crit += af.value,
                    AffixKind::ArcanePowerOnCrit => s.resources[1].on_crit += af.value,
                    AffixKind::SpiritOnCrit => s.resources[3].on_crit += af.value,
                    AffixKind::FuryHeal => s.resources[2].life_per_spent += af.value,
                    AffixKind::SpiritHeal => s.resources[3].life_per_spent += af.value,
                    AffixKind::WrathHeal => s.resources[7].life_per_spent += af.value,
                    AffixKind::FireBase => element_min[1] += af.value,
                    AffixKind::LightningBase => element_min[2] += af.value,
                    AffixKind::ColdBase => element_min[3] += af.value,
                    AffixKind::PoisonBase => element_min[4] += af.value,
                    AffixKind::ArcaneBase => element_min[5] += af.value,
                    AffixKind::HolyBase => element_min[6] += af.value,
                    AffixKind::FireDelta => element_delta[1] += af.value,
                    AffixKind::LightningDelta => element_delta[2] += af.value,
                    AffixKind::ColdDelta => element_delta[3] += af.value,
                    AffixKind::PoisonDelta => element_delta[4] += af.value,
                    AffixKind::ArcaneDelta => element_delta[5] += af.value,
                    AffixKind::HolyDelta => element_delta[6] += af.value,
                    AffixKind::PhysicalResist => s.resist[0] += af.value,
                    AffixKind::FireResist => s.resist[1] += af.value,
                    AffixKind::LightningResist => s.resist[2] += af.value,
                    AffixKind::ColdResist => s.resist[3] += af.value,
                    AffixKind::PoisonResist => s.resist[4] += af.value,
                    AffixKind::ArcaneResist => s.resist[5] += af.value,
                    AffixKind::FireReductionPct => s.element_reduction[1] += af.value,
                    AffixKind::LightningReductionPct => s.element_reduction[2] += af.value,
                    AffixKind::ColdReductionPct => s.element_reduction[3] += af.value,
                    AffixKind::PoisonReductionPct => s.element_reduction[4] += af.value,
                    AffixKind::ArcaneReductionPct => s.element_reduction[5] += af.value,
                    AffixKind::HolyReductionPct => s.element_reduction[6] += af.value,
                    AffixKind::PhysicalDamagePct => s.element_damage[0] += af.value,
                    AffixKind::FireDamagePct => s.element_damage[1] += af.value,
                    AffixKind::LightningDamagePct => s.element_damage[2] += af.value,
                    AffixKind::ColdDamagePct => s.element_damage[3] += af.value,
                    AffixKind::PoisonDamagePct => s.element_damage[4] += af.value,
                    AffixKind::ArcaneDamagePct => s.element_damage[5] += af.value,
                    AffixKind::HolyDamagePct => s.element_damage[6] += af.value,
                    AffixKind::FireBonusPct => s.element_type_bonus[1] += af.value,
                    AffixKind::LightningBonusPct => s.element_type_bonus[2] += af.value,
                    AffixKind::ColdBonusPct => s.element_type_bonus[3] += af.value,
                    AffixKind::PoisonBonusPct => s.element_type_bonus[4] += af.value,
                    AffixKind::ArcaneBonusPct => s.element_type_bonus[5] += af.value,
                    AffixKind::HolyBonusPct => s.element_type_bonus[6] += af.value,
                    // Read the target at cast time, so changing one skill cannot
                    // grant the same modifier to another skill in its slot.
                    AffixKind::PowerDamagePct
                    | AffixKind::PowerResourceReduction
                    | AffixKind::PowerResourcePct
                    | AffixKind::PowerCooldownReduction
                    | AffixKind::PowerCooldownPct
                    | AffixKind::PowerDurationIncrease
                    | AffixKind::PowerCritPct => {}
                    // Legacy unparameterized kinds cannot identify a target.
                    AffixKind::SingleResist
                    | AffixKind::ResourceRegen
                    | AffixKind::ResourceOnHit
                    | AffixKind::HitEffectPct
                    | AffixKind::ElementalDamage
                    | AffixKind::SkillDamagePct
                    | AffixKind::ElementalDamagePct
                    | AffixKind::LevelReqReduce
                    | AffixKind::Indestructible
                    | AffixKind::PassiveGrant
                    | AffixKind::ProcPower => {}
                }
            }
            if weapon_aps_bonus != 0.0 || weapon_speed_pct != 0.0 {
                s.aps =
                    (s.aps + weapon_aps_bonus).max(0.1) * (1.0 + weapon_speed_pct * 0.01).max(0.0);
            }
            let Some(item) = item else { continue };
            // Item percentages apply to that item's own range, including socket
            // bonuses. The hero curve and unrelated gear stay outside the factor.
            s.armor += armor * (1.0 + armor_pct * 0.01).max(0.0);
            let factor = if item.slot == EquipSlot::Weapon {
                (1.0 + weapon_pct * 0.01).max(0.0)
            } else {
                1.0
            };
            phys_min += (lo + bonus_dmg) * factor;
            phys_max += (hi + bonus_dmg) * factor;
            bonus_dmg += element_min.iter().sum::<f32>();
            s.damage_min += (lo + bonus_dmg) * factor;
            s.damage_max += (hi + bonus_dmg + element_delta.iter().sum::<f32>()) * factor;
        }
        let elem_bonus = s.element_type_bonus.iter().sum::<f32>().max(0.0) * 0.01;
        if elem_bonus > 0.0 {
            s.damage_min += phys_min * elem_bonus;
            s.damage_max += phys_max.max(phys_min) * elem_bonus;
        }
        if strength_per_gem > 0. {
            // Effects are stored with the item. Only an occupied socket on
            // active gear counts. Reject overfilled or incomplete save rows.
            let gems: usize = inv
                .active_items(level)
                .filter_map(|it| {
                    let slots = it
                        .affixes
                        .iter()
                        .filter(|a| a.kind == AffixKind::Sockets)
                        .try_fold(0usize, |n, a| {
                            let v = a.value;
                            if !v.is_finite() || v.fract() != 0. || v <= 0. || a.power_sno != -1 {
                                return None;
                            }
                            n.checked_add(v as usize)
                        })?;
                    (it.gems.len() <= slots && it.gems.iter().all(|id| !id.trim().is_empty()))
                        .then_some(it.gems.len())
                })
                .sum();
            s.strength *= 1. + strength_per_gem * gems as f32;
        }
        s.armor += (s.strength - base[0]).max(0.0) * 0.15 + (s.dexterity - base[1]).max(0.0) * 0.10;
        let primary_val = match primary_attr_idx {
            0 => (s.strength - base[0]).max(0.0),
            1 => (s.dexterity - base[1]).max(0.0),
            _ => (s.intelligence - base[2]).max(0.0),
        };
        let primary_mult = 1.0 + primary_val * 0.015;
        let pct_mult = 1.0 + dmg_pct.max(-100.0) * 0.01;
        let mult = primary_mult * pct_mult;
        s.damage_max = s.damage_max.max(s.damage_min) * mult;
        s.damage_min *= mult;
        s.aps *= 1.0 + aps_pct.max(-100.0) * 0.01;
        s.max_hp = (s.max_hp + (s.vitality - base[3]).max(0.0) * 8.0) * (1.0 + life_pct * 0.01);
        s.crit_chance = s.crit_chance.clamp(0.05, 0.75);
        s.move_speed_mult = 1.0 + ms_pct.clamp(0.0, 40.0) * 0.01;
        let avg = (s.damage_min + s.damage_max) * 0.5;
        s.dps = avg * s.aps * (1.0 + s.crit_chance * s.crit_damage);
        s
    }

    /// Diablo III sheet Toughness (Effective HP taking Armor + All Resist into account).
    pub fn toughness(&self) -> f32 {
        let armor_dr = self.armor / (self.armor + 120.0);
        let res_dr = self.all_resist / (self.all_resist + 120.0);
        // Flat mitigation is hit-size dependent. Compare against one health
        // pool of post-mitigation damage. Legacy chance-only rolls halve hits.
        let block = match self.shield_block {
            Some(shield) => {
                (self.block_chance * 0.01).clamp(0., 1.) * shield.expected_fraction(self.max_hp)
            }
            None => (self.block_chance * 0.01).clamp(0.0, 0.75) * 0.5,
        };
        let dr = (self.damage_reduction * 0.01).clamp(0.0, 0.5);
        let mitig = ((1.0 - armor_dr) * (1.0 - res_dr) * (1.0 - block) * (1.0 - dr)).max(0.10);
        self.max_hp / mitig
    }

    /// Diablo III sheet Recovery (effective healing per second from Life on Hit + base regen).
    pub fn recovery(&self) -> f32 {
        let base_regen = self.max_hp * 0.015;
        let loh_hps = self.life_on_hit * self.aps * 1.4
            + self.life_regen
            + self.dps * (self.life_steal * 0.01).min(0.05);
        let armor_dr = self.armor / (self.armor + 120.0);
        (base_regen + loh_hps) / (1.0 - armor_dr).max(0.15)
    }
}

/// Percentage stat changes shown by Nintendo Switch's green/red comparison arrows
/// (`▲伤害` / `▼坚韧` / `▲恢复`) when previewing a candidate item in a slot.
#[derive(Clone, Copy, Debug, Default)]
pub struct ItemCompareDelta {
    pub dmg_pct: f32,
    pub tough_pct: f32,
    pub recov_pct: f32,
}

impl ItemCompareDelta {
    pub fn is_net_upgrade(self) -> bool {
        self.dmg_pct + self.tough_pct * 0.55 + self.recov_pct * 0.25 > 0.5
    }
}

pub fn compare_item_deltas(
    level: u32,
    inv: &Inventory,
    default_weapon_app_sno: i32,
    primary_attr_idx: u8,
    base: [f32; 4],
    growth: [f32; 4],
    candidate: &ItemInstance,
) -> ItemCompareDelta {
    compare_equipment(level, inv, candidate, |gear| {
        DerivedStats::compute_for_class(
            level,
            gear,
            default_weapon_app_sno,
            primary_attr_idx,
            base,
            growth,
        )
    })
}

pub(crate) fn compare_equipment(
    level: u32,
    inv: &Inventory,
    candidate: &ItemInstance,
    stats: impl Fn(&Inventory) -> DerivedStats,
) -> ItemCompareDelta {
    if u32::from(candidate.req_level) > level {
        return ItemCompareDelta::default();
    }
    let cur = stats(inv);
    let mut sim = Inventory {
        equipped: inv.equipped.clone(),
        ..Default::default()
    };
    sim.ensure_slots();
    let target = sim.target_slot(candidate.slot);
    sim.equipped[target as usize] = Some(candidate.clone());
    let next = stats(&sim);
    let pct = |a: f32, b: f32| -> f32 {
        if a.abs() < 1e-3 {
            0.0
        } else {
            ((b - a) / a) * 100.0
        }
    };
    ItemCompareDelta {
        dmg_pct: pct(cur.dps, next.dps),
        tough_pct: pct(cur.toughness(), next.toughness()),
        recov_pct: pct(cur.recovery(), next.recovery()),
    }
}

pub fn next_rand_u64(state: &mut u64) -> u64 {
    let mut x = if *state == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        *state
    };
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

pub fn next_rand_f32(state: &mut u64) -> f32 {
    ((next_rand_u64(state) >> 40) as f32) / ((1u32 << 24) as f32)
}

#[derive(Clone, Copy, Debug)]
pub struct QuestRewards {
    pub xp_per_step: u32,
    pub gold_per_step: u32,
    pub quest: ItemRarity,
    pub end_of_act: ItemRarity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BonusSource {
    Chest,
    Boss,
    Goblin,
}

/// Offline gold tuning. Multipliers and the random range are whole percentages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GoldDrop {
    base: u32,
    per_level: u32,
    elite_pct: u16,
    fortune_pct: u16,
    low_pct: u16,
    high_pct: u16,
}

impl GoldDrop {
    pub(crate) fn amount(
        self,
        level: u32,
        elite: bool,
        fortune: bool,
        find: f32,
        roll: f32,
    ) -> u32 {
        let factor = |pct| f32::from(pct) / 100.;
        let random = factor(self.low_pct) + roll * factor(self.high_pct - self.low_pct);
        // Preserve the original f32 rounding and multiply before converting to
        // the inventory unit. The float-to-u32 cast saturates large payouts.
        ((self.base as f32 + level as f32 * self.per_level as f32)
            * if elite { factor(self.elite_pct) } else { 1. }
            * (1. + find.max(0.) * 0.01)
            * if fortune {
                factor(self.fortune_pct)
            } else {
                1.
            }
            * random)
            .round() as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DropChance {
    normal: u8,
    elite: u8,
}

impl DropChance {
    pub(crate) fn rate(self, elite: bool) -> f32 {
        f32::from(if elite { self.elite } else { self.normal }) / 100.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GlobeDrop {
    pub chance: DropChance,
    pub heal_pct: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BreathDrop {
    pub min_level: u16,
    pub chance_pct: u8,
}

/// Offline rewards with weights indexed by the stable slot and rarity codes used in packs.
#[derive(Clone, Debug)]
pub struct DropPolicy {
    slots: [u32; EQUIP_SLOT_COUNT],
    normal: [u32; 5],
    elite: [u32; 5],
    vendor: Vec<(EquipSlot, [u32; 5])>,
    pub quest_rewards: QuestRewards,
    pub normal_chance: u8,
    pub elite_count: u8,
    pub(crate) gold: GoldDrop,
    pub(crate) globe: GlobeDrop,
    pub(crate) deaths_breath: BreathDrop,
    pub(crate) gems: DropChance,
    salvage: [CraftingMaterials; 5],
    pub bonuses: Vec<(BonusSource, Option<EquipSlot>, ItemRarity)>,
}

fn weighted_index(rng: &mut u64, weights: &[u32]) -> Option<usize> {
    let total: u64 = weights.iter().map(|&w| u64::from(w)).sum();
    if total == 0 {
        return None;
    }
    let mut pick = next_rand_u64(rng) % total;
    weights.iter().position(|&w| {
        if pick < u64::from(w) {
            return true;
        }
        pick -= u64::from(w);
        false
    })
}

impl DropPolicy {
    /// Parse the same editable format used for the built-in offline policy.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_with_defaults(text, Some(default_drop_policy()))
    }

    fn parse_with_defaults(text: &str, defaults: Option<&Self>) -> Result<Self, String> {
        fn weights<const N: usize>(values: &[&str]) -> Option<[u32; N]> {
            if values.len() != N {
                return None;
            }
            let mut row = [0; N];
            for (w, value) in row.iter_mut().zip(values) {
                *w = value.parse().ok()?;
            }
            row.iter().any(|&w| w != 0).then_some(row)
        }
        let (mut slots, mut normal, mut elite) = (None, None, None);
        let mut vendor = Vec::new();
        let mut quest = None;
        let mut rates = None;
        let mut gold = None;
        let mut globe = None;
        let mut deaths_breath = None;
        let mut gems = None;
        let mut salvage = [None; 5];
        let mut bonuses = Vec::new();
        let rarity = |s: &str| {
            s.parse::<u8>()
                .ok()
                .filter(|&n| n <= 4)
                .map(ItemRarity::from_u8)
        };
        for (i, line) in text.lines().enumerate() {
            let fields: Vec<_> = line
                .split('#')
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            let invalid = || format!("invalid loot policy on line {}", i + 1);
            let percent = |s: &str| {
                s.parse::<u8>()
                    .ok()
                    .filter(|&v| v <= 100)
                    .ok_or_else(invalid)
            };
            match fields.as_slice() {
                [] => (),
                ["slots", w @ ..] if slots.is_none() => {
                    slots = Some(weights(w).ok_or_else(invalid)?)
                }
                ["normal", w @ ..] if normal.is_none() => {
                    normal = Some(weights(w).ok_or_else(invalid)?)
                }
                ["elite", w @ ..] if elite.is_none() => {
                    elite = Some(weights(w).ok_or_else(invalid)?)
                }
                ["quest", xp, gold, regular, last] if quest.is_none() => {
                    quest = Some(QuestRewards {
                        xp_per_step: xp.parse().map_err(|_| invalid())?,
                        gold_per_step: gold.parse().map_err(|_| invalid())?,
                        quest: rarity(regular).ok_or_else(invalid)?,
                        end_of_act: rarity(last).ok_or_else(invalid)?,
                    });
                }
                ["equipment", pct, n] if rates.is_none() => {
                    let chance = percent(pct)?;
                    let count = n
                        .parse::<u8>()
                        .ok()
                        .filter(|&v| v <= 64)
                        .ok_or_else(invalid)?;
                    rates = Some((chance, count));
                }
                ["gold", base, step, elite, fortune, low, high] if gold.is_none() => {
                    let row = GoldDrop {
                        base: base.parse().map_err(|_| invalid())?,
                        per_level: step.parse().map_err(|_| invalid())?,
                        elite_pct: elite.parse().map_err(|_| invalid())?,
                        fortune_pct: fortune.parse().map_err(|_| invalid())?,
                        low_pct: low.parse().map_err(|_| invalid())?,
                        high_pct: high.parse().map_err(|_| invalid())?,
                    };
                    if row.low_pct > row.high_pct {
                        return Err(invalid());
                    }
                    gold = Some(row);
                }
                ["globe", normal, elite, heal] if globe.is_none() => {
                    globe = Some(GlobeDrop {
                        chance: DropChance {
                            normal: percent(normal)?,
                            elite: percent(elite)?,
                        },
                        heal_pct: percent(heal)?,
                    });
                }
                ["deaths_breath", level, chance] if deaths_breath.is_none() => {
                    deaths_breath = Some(BreathDrop {
                        min_level: level
                            .parse::<u16>()
                            .ok()
                            .filter(|&n| n > 0)
                            .ok_or_else(invalid)?,
                        chance_pct: percent(chance)?,
                    });
                }
                ["gems", normal, elite] if gems.is_none() => {
                    gems = Some(DropChance {
                        normal: percent(normal)?,
                        elite: percent(elite)?,
                    });
                }
                ["salvage", tier, parts, dust, crystal, soul, breath] => {
                    let index = rarity(tier).ok_or_else(invalid)? as usize;
                    let counts = CraftingMaterials {
                        reusable_parts: parts.parse().map_err(|_| invalid())?,
                        arcane_dust: dust.parse().map_err(|_| invalid())?,
                        veiled_crystal: crystal.parse().map_err(|_| invalid())?,
                        forgotten_soul: soul.parse().map_err(|_| invalid())?,
                        deaths_breath: breath.parse().map_err(|_| invalid())?,
                    };
                    if counts == CraftingMaterials::default()
                        || salvage[index].replace(counts).is_some()
                    {
                        return Err(invalid());
                    }
                }
                ["bonus", source, slot, tier] if bonuses.len() < 64 => {
                    let source = match *source {
                        "chest" => BonusSource::Chest,
                        "boss" => BonusSource::Boss,
                        "goblin" => BonusSource::Goblin,
                        _ => return Err(invalid()),
                    };
                    let slot = if *slot == "any" {
                        None
                    } else {
                        Some(
                            slot.parse()
                                .ok()
                                .and_then(EquipSlot::from_u8)
                                .ok_or_else(invalid)?,
                        )
                    };
                    bonuses.push((source, slot, rarity(tier).ok_or_else(invalid)?));
                }
                ["vendor", code, w @ ..] => {
                    let slot = code
                        .parse()
                        .ok()
                        .and_then(EquipSlot::from_u8)
                        .ok_or_else(invalid)?;
                    vendor.push((slot, weights(w).ok_or_else(invalid)?));
                }
                _ => return Err(invalid()),
            }
        }
        // Earlier policies contained only weights. Use the bundled rates for
        // omitted rows without inheriting extra bonus drops in a custom policy.
        let (normal_chance, elite_count) = rates
            .or_else(|| defaults.map(|d| (d.normal_chance, d.elite_count)))
            .ok_or("missing equipment rates")?;
        let mut yields = defaults.map(|p| p.salvage).unwrap_or_default();
        for (i, row) in salvage.into_iter().enumerate() {
            if let Some(value) = row {
                yields[i] = value;
            } else if defaults.is_none() {
                return Err(format!("missing salvage tier {i}"));
            }
        }
        Ok(Self {
            salvage: yields,
            quest_rewards: quest
                .or_else(|| defaults.map(|d| d.quest_rewards))
                .ok_or("missing quest rewards")?,
            normal_chance,
            elite_count,
            gold: gold
                .or_else(|| defaults.map(|d| d.gold))
                .ok_or("missing gold")?,
            globe: globe
                .or_else(|| defaults.map(|d| d.globe))
                .ok_or("missing globe")?,
            deaths_breath: deaths_breath
                .or_else(|| defaults.map(|d| d.deaths_breath))
                .ok_or("missing deaths_breath")?,
            gems: gems
                .or_else(|| defaults.map(|d| d.gems))
                .ok_or("missing gems")?,
            bonuses,
            slots: slots.ok_or("missing slots")?,
            normal: normal.ok_or("missing normal")?,
            elite: elite.ok_or("missing elite")?,
            vendor,
        })
    }

    pub fn salvage_yield(&self, rarity: ItemRarity) -> CraftingMaterials {
        self.salvage[rarity as usize]
    }

    pub fn roll_slot(&self, rng: &mut u64) -> EquipSlot {
        EquipSlot::ALL[weighted_index(rng, &self.slots).expect("validated slot weights")]
    }

    pub fn roll_rarity(&self, rng: &mut u64, is_elite: bool) -> ItemRarity {
        let w = if is_elite { &self.elite } else { &self.normal };
        ItemRarity::from_u8(weighted_index(rng, w).expect("validated rarity weights") as u8)
    }

    /// Offline magic find grants a chance at one extra roll from the same
    /// configured distribution. Zero-weight tiers remain unavailable.
    pub fn rarity_with_find(&self, rng: &mut u64, elite: bool, bonus: f32) -> ItemRarity {
        let base = self.roll_rarity(rng, elite);
        if bonus.is_finite() && bonus > 0. && next_rand_f32(rng) < bonus / (100. + bonus) {
            base.max(self.roll_rarity(rng, elite))
        } else {
            base
        }
    }

    /// Restrict slot selection to usable, unlocked templates when the catalog is available.
    pub fn roll_drop(
        &self,
        rng: &mut u64,
        uid: u64,
        hero_level: u32,
        is_elite: bool,
        templates: &[ItemTemplate],
        affixes: &[AffixDef],
    ) -> Option<ItemInstance> {
        let rarity = self.roll_rarity(rng, is_elite);
        self.roll_reward(rng, uid, hero_level, rarity, templates, affixes)
    }

    pub fn roll_reward(
        &self,
        rng: &mut u64,
        uid: u64,
        hero_level: u32,
        rarity: ItemRarity,
        templates: &[ItemTemplate],
        affixes: &[AffixDef],
    ) -> Option<ItemInstance> {
        let mut slots = [0; EQUIP_SLOT_COUNT];
        for t in templates.iter().filter(|t| t.available(hero_level, rarity)) {
            let idx = t.slot as usize;
            slots[idx] = self.slots[idx];
            if t.slot.matches(EquipSlot::Ring1) {
                for ring in [EquipSlot::Ring1, EquipSlot::Ring2] {
                    slots[ring as usize] = self.slots[ring as usize];
                }
            }
        }
        let slot = EquipSlot::ALL[weighted_index(rng, &slots)?];
        try_roll_item_for_slot(rng, uid, hero_level, slot, rarity, templates, affixes)
    }

    pub fn roll_vendor_stock(
        &self,
        rng: &mut u64,
        hero_level: u32,
        templates: &[ItemTemplate],
        affixes: &[AffixDef],
    ) -> Vec<ItemInstance> {
        self.vendor
            .iter()
            .enumerate()
            .filter_map(|(i, (slot, w))| {
                let rarity = ItemRarity::from_u8(weighted_index(rng, w)? as u8);
                try_roll_item_for_slot(
                    rng,
                    10_000 + i as u64,
                    hero_level,
                    *slot,
                    rarity,
                    templates,
                    affixes,
                )
            })
            .collect()
    }
}

pub fn default_drop_policy() -> &'static DropPolicy {
    static DEFAULT: OnceLock<DropPolicy> = OnceLock::new();
    DEFAULT.get_or_init(|| {
        DropPolicy::parse_with_defaults(include_str!("../rules/loot.policy"), None)
            .expect("bundled loot policy")
    })
}

pub fn roll_vendor_stock(
    rng: &mut u64,
    hero_level: u32,
    templates: &[ItemTemplate],
    affixes: &[AffixDef],
) -> Vec<ItemInstance> {
    default_drop_policy().roll_vendor_stock(rng, hero_level, templates, affixes)
}

pub fn roll_rarity(rng: &mut u64, is_elite: bool) -> ItemRarity {
    default_drop_policy().roll_rarity(rng, is_elite)
}

pub fn roll_random_drop_slot(rng: &mut u64) -> EquipSlot {
    default_drop_policy().roll_slot(rng)
}

/// Affix kinds used when a pack ships no affix data (unit tests, old packs).
const LEGACY_KINDS: [AffixKind; 12] = [
    AffixKind::Strength,
    AffixKind::Dexterity,
    AffixKind::Intelligence,
    AffixKind::Vitality,
    AffixKind::BonusDamage,
    AffixKind::BonusArmor,
    AffixKind::CritChancePct,
    AffixKind::CritDamagePct,
    AffixKind::LifeOnHit,
    AffixKind::MoveSpeedPct,
    AffixKind::MaxLifePct,
    AffixKind::AllResist,
];

fn valid_range(min: f32, max: f32) -> bool {
    min <= max && (max - min).is_finite()
}

impl AffixDef {
    fn valid_range(&self) -> bool {
        !self.id.is_empty()
            && !self.kind.is_shield()
            && match self.modifiers.first() {
                None => {
                    self.kind != AffixKind::PassiveGrant
                        && !self.kind.is_bleed()
                        && self.kind.valid_values(self.min, self.max)
                }
                Some(m) => {
                    (m.kind, m.min, m.max) == (self.kind, self.min, self.max)
                        && AffixModifier::is_valid_row(&self.modifiers)
                }
            }
    }

    fn same_group(&self, other: &Self) -> bool {
        self.group != -1 && self.group != 0 && self.group == other.group
    }

    pub fn eligible(&self, rarity: ItemRarity, ilvl: u16, types: &[i32]) -> bool {
        self.kind != AffixKind::PassiveGrant && self.in_band(rarity, ilvl, types)
    }

    fn in_band(&self, rarity: ItemRarity, ilvl: u16, types: &[i32]) -> bool {
        (self.ilvl_min..=self.ilvl_max).contains(&ilvl)
            && (!self.legendary_only || rarity >= ItemRarity::Set)
            && (self.item_types.is_empty() || self.item_types.iter().any(|t| types.contains(t)))
            && self.valid_range()
    }

    /// Exclude random effects already supplied by the item, retaining
    /// distinct elemental and per-power targets of the same attribute.
    pub fn overlaps(&self, intrinsic: &[AffixModifier]) -> bool {
        intrinsic.iter().any(|m| {
            if self.modifiers.is_empty() {
                self.kind == m.kind
            } else {
                self.modifiers
                    .iter()
                    .any(|a| (a.attribute, a.param) == (m.attribute, m.param))
            }
        })
    }

    fn roll_into(&self, rng: &mut u64, out: &mut Vec<ItemAffix>) {
        if self.modifiers.is_empty() {
            out.push(roll_modifier(rng, self.kind, self.min, self.max, -1));
        }
        out.extend(self.modifiers.iter().map(|m| m.roll(rng)));
    }
}

impl AffixModifier {
    fn power_sno(&self) -> i32 {
        if self.kind.targets_power() {
            self.param
        } else {
            -1
        }
    }

    fn roll(&self, rng: &mut u64) -> ItemAffix {
        roll_modifier(rng, self.kind, self.min, self.max, self.power_sno())
    }
}

fn roll_modifier(rng: &mut u64, kind: AffixKind, min: f32, max: f32, power_sno: i32) -> ItemAffix {
    let u = next_rand_f32(rng);
    let value = if !kind.is_percent() && min.fract() == 0.0 && max.fract() == 0.0 {
        min + ((max - min + 1.0) * u).floor()
    } else {
        min + (max - min) * u
    };
    ItemAffix {
        power_sno,
        kind,
        value: value.clamp(min, max),
    }
}

/// Roll only within declared level and type bands. Borrow candidates once and
/// eliminate a selected group in place, independent of the catalog's string sizes.
pub fn roll_data_affixes(
    rng: &mut u64,
    rarity: ItemRarity,
    ilvl: u16,
    type_hashes: &[i32],
    pool: &[AffixDef],
    count: usize,
    out: &mut Vec<ItemAffix>,
) {
    roll_affixes(
        rng,
        rarity,
        ilvl,
        type_hashes,
        pool,
        count,
        &[],
        &[],
        &[],
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn roll_affixes(
    rng: &mut u64,
    rarity: ItemRarity,
    ilvl: u16,
    type_hashes: &[i32],
    pool: &[AffixDef],
    count: usize,
    fixed: &[&AffixDef],
    intrinsic: &[AffixModifier],
    slots: &[AffixSlot],
    out: &mut Vec<ItemAffix>,
) -> usize {
    if count == 0 {
        return 0;
    }
    // Only random loot and stock supply slots. A recipe has its own exact
    // fixed IDs and random count. Never replace an unsupported declared slot
    // with an unrelated affix, or consume an explicit primary via a family.
    let mut authored: Vec<&AffixDef> = Vec::new();
    for slot in slots {
        let choices: Vec<_> = pool
            .iter()
            .filter(|a| {
                slot.accepts(a, slots, rarity, ilvl, type_hashes, intrinsic)
                    && !authored.iter().any(|b| b.id == a.id || b.same_group(a))
            })
            .collect();
        if !choices.is_empty() {
            let a = choices[(next_rand_u64(rng) % choices.len() as u64) as usize];
            a.roll_into(rng, out);
            authored.push(a);
        }
    }
    let count = count.saturating_sub(slots.len());
    if count == 0 {
        return authored.len();
    }
    let mut candidates: Vec<_> = pool
        .iter()
        .filter(|a| {
            a.eligible(rarity, ilvl, type_hashes)
                && !slots.iter().any(|s| s.matches(a))
                && !authored.iter().any(|f| f.id == a.id || f.same_group(a))
                && !a.overlaps(intrinsic)
                && !fixed.iter().any(|f| f.id == a.id || f.same_group(a))
        })
        .collect();
    let mut selected = authored.len();
    for _ in 0..count {
        if candidates.is_empty() {
            break;
        }
        let idx = (next_rand_u64(rng) % candidates.len() as u64) as usize;
        let a = candidates.swap_remove(idx);
        a.roll_into(rng, out);
        selected += 1;
        candidates.retain(|other| !a.same_group(other) && a.id != other.id);
    }
    selected
}

fn exact_template<'a>(
    templates: &'a [ItemTemplate],
    id: &str,
    slot: EquipSlot,
) -> Option<&'a ItemTemplate> {
    let mut found = templates.iter().filter(|t| t.id == id);
    let t = found.next()?;
    (!id.is_empty() && found.next().is_none() && slot.matches(t.slot)).then_some(t)
}

impl ItemTemplate {
    pub fn ranged_kind(&self) -> Option<RangedKind> {
        RangedKind::from_item_type(*self.type_hashes.first()?, self.slot)
    }

    fn valid_intrinsic(&self) -> bool {
        self.intrinsic.is_empty()
            || (AffixModifier::is_valid_row(&self.intrinsic)
                && (self.slot == EquipSlot::Offhand || !self.intrinsic[0].kind.is_shield()))
    }

    /// Normal templates can roll common, magic or rare. Set and legendary
    /// rewards require that exact kind of template before weighting slots.
    pub fn supports_rarity(&self, rarity: ItemRarity) -> bool {
        (self.rarity_hint < ItemRarity::Set && rarity < ItemRarity::Set)
            || self.rarity_hint == rarity
    }

    fn available(&self, level: u32, rarity: ItemRarity) -> bool {
        self.usable
            && self.supports_rarity(rarity)
            && !self.id.is_empty()
            && self.valid_intrinsic()
            && u32::from(self.req_level) <= level
            && u32::from(self.item_level) <= level.saturating_add(3)
    }
}

/// Fallible catalog-only roll for callers that can skip unavailable slots.
pub fn try_roll_item_for_slot(
    rng: &mut u64,
    uid: u64,
    hero_level: u32,
    slot: EquipSlot,
    rarity: ItemRarity,
    templates: &[ItemTemplate],
    affix_pool: &[AffixDef],
) -> Option<ItemInstance> {
    let mut candidates = Vec::new();
    let mut best = None;
    for t in templates
        .iter()
        .filter(|t| t.slot.matches(slot) && t.available(hero_level, rarity))
    {
        // Prefer the current level band within the eligible family.
        let rank = hero_level.saturating_sub(u32::from(t.item_level) + 14);
        if best.is_none_or(|old| rank < old) {
            best = Some(rank);
            candidates.clear();
        }
        if best == Some(rank) {
            candidates.push(t);
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let chosen = candidates[(next_rand_u64(rng) % candidates.len() as u64) as usize];
    instantiate_item(
        rng,
        uid,
        hero_level,
        slot,
        rarity,
        Some(chosen),
        affix_pool,
        &[],
        None,
    )
}

/// Infallible compatibility API for forced drops and legacy catalogs.
pub fn roll_item_for_slot(
    rng: &mut u64,
    uid: u64,
    hero_level: u32,
    slot: EquipSlot,
    rarity: ItemRarity,
    templates: &[ItemTemplate],
    affix_pool: &[AffixDef],
) -> ItemInstance {
    try_roll_item_for_slot(rng, uid, hero_level, slot, rarity, templates, affix_pool)
        .unwrap_or_else(|| {
            // An unlinked legacy placeholder cannot claim a special identity.
            instantiate_item(
                rng,
                uid,
                hero_level,
                slot,
                rarity.min(ItemRarity::Rare),
                None,
                &[],
                &[],
                None,
            )
            .expect("legacy fallback has no required rolls")
        })
}

#[allow(clippy::too_many_arguments)]
fn instantiate_item(
    rng: &mut u64,
    uid: u64,
    hero_level: u32,
    slot: EquipSlot,
    rarity: ItemRarity,
    chosen: Option<&ItemTemplate>,
    affix_pool: &[AffixDef],
    fixed: &[&AffixDef],
    random_affixes: Option<u32>,
) -> Option<ItemInstance> {
    let ilvl = chosen.map_or(hero_level.clamp(1, u16::MAX as u32) as u16, |t| {
        t.item_level.max(1)
    });
    let lv = i32::from(ilvl);
    let (template_id, name, app_sno, dmg_min, dmg_max, aps, armor, base_gold) =
        if let Some(t) = chosen {
            (
                t.id.clone(),
                t.name.clone(),
                t.app_sno,
                t.dmg_min,
                t.dmg_max.max(t.dmg_min),
                t.aps,
                if t.armor_delta > 0.0 {
                    t.armor + next_rand_f32(rng) * t.armor_delta
                } else {
                    t.armor
                },
                t.base_gold,
            )
        } else {
            (
                format!("fallback_{}", slot as u8),
                format!("铁制{}", slot.label_zh()),
                -1,
                if slot == EquipSlot::Weapon {
                    4.0 + lv as f32 * 2.0
                } else {
                    0.0
                },
                if slot == EquipSlot::Weapon {
                    8.0 + lv as f32 * 2.8
                } else {
                    0.0
                },
                1.3,
                if slot == EquipSlot::Weapon {
                    0.0
                } else {
                    12.0 + lv as f32 * 4.0
                },
                30 + (lv as u32) * 12,
            )
        };

    let count = random_affixes.map_or_else(
        || rarity.affix_count().saturating_sub(fixed.len()),
        |n| n as usize,
    );
    let mut affixes = Vec::new();
    if let Some(t) = chosen {
        if !t.valid_intrinsic() {
            return None;
        }
        affixes.extend(t.intrinsic.iter().map(|m| m.roll(rng)));
    }
    for a in fixed {
        a.roll_into(rng, &mut affixes);
    }
    if let Some(template) = chosen {
        let selected = roll_affixes(
            rng,
            rarity,
            ilvl,
            &template.type_hashes,
            affix_pool,
            count,
            fixed,
            &template.intrinsic,
            if random_affixes.is_some() {
                &[]
            } else {
                &template.affix_slots
            },
            &mut affixes,
        );
        if random_affixes.is_some() && selected != count {
            return None;
        }
    }
    let mut used_mask = 0u64;
    for _ in 0..count * usize::from(chosen.is_none()) {
        let mut kind = LEGACY_KINDS[(next_rand_u64(rng) as usize) % LEGACY_KINDS.len()];
        for _ in 0..12 {
            if (used_mask & (1u64 << (kind as u8))) == 0 {
                break;
            }
            kind = LEGACY_KINDS[((kind as usize) + 1) % LEGACY_KINDS.len()];
        }
        used_mask |= 1u64 << (kind as u8);
        let scale = (1.0 + (lv - 1) as f32 * 0.25) * rarity.stat_mult();
        let val = match kind {
            AffixKind::Strength
            | AffixKind::Dexterity
            | AffixKind::Intelligence
            | AffixKind::Vitality => (3.0 * scale * (0.7 + next_rand_f32(rng) * 0.6)).round(),
            AffixKind::BonusDamage => (2.0 * scale * (0.8 + next_rand_f32(rng) * 0.6)).round(),
            AffixKind::BonusArmor => (10.0 * scale * (0.7 + next_rand_f32(rng) * 0.6)).round(),
            AffixKind::CritChancePct => {
                (1.5 + next_rand_f32(rng) * 2.5 * rarity.stat_mult()).min(8.0)
            }
            AffixKind::CritDamagePct => {
                (12.0 + next_rand_f32(rng) * 18.0 * rarity.stat_mult()).round()
            }
            AffixKind::LifeOnHit => (4.0 * scale * (0.7 + next_rand_f32(rng) * 0.6)).round(),
            AffixKind::MoveSpeedPct => (4.0 + next_rand_f32(rng) * 6.0).round().min(12.0),
            AffixKind::MaxLifePct => (4.0 + next_rand_f32(rng) * 6.0).round().min(15.0),
            AffixKind::AllResist => (3.0 * scale * (0.7 + next_rand_f32(rng) * 0.5)).round(),
            _ => 1.0,
        }
        .max(1.0);
        affixes.push(ItemAffix {
            power_sno: -1,
            kind,
            value: val,
        });
    }

    let reduction = affixes
        .iter()
        .filter(|a| a.kind == AffixKind::LevelReqReduce)
        .fold(0u16, |n, a| n.saturating_add(a.value as u16));
    let req_level = chosen.map_or(1, |t| t.req_level.saturating_sub(reduction).max(1));
    let sell_value = ((base_gold as f32) * (0.25 + (rarity as u8 as f32) * 0.35)).round() as u32;
    Some(ItemInstance {
        uid,
        template_id,
        name,
        slot,
        rarity,
        item_level: ilvl,
        req_level,
        app_sno,
        dmg_min,
        dmg_max,
        aps,
        armor,
        affixes,
        sell_value: sell_value.max(8),
        gems: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template() -> ItemTemplate {
        ItemTemplate {
            id: "t1".into(),
            name: "Shared label".into(),
            slot: EquipSlot::Boots,
            item_level: 8,
            req_level: 5,
            rarity_hint: ItemRarity::Common,
            base_gold: 50,
            app_sno: -1,
            dmg_min: 0.0,
            dmg_max: 0.0,
            armor: 15.0,
            armor_delta: 0.0,
            aps: 0.0,
            type_hashes: vec![3, 7],
            affix_slots: vec![],
            intrinsic: vec![],
            usable: true,
        }
    }

    fn recipe() -> CraftRecipe {
        CraftRecipe {
            id: "r1".into(),
            name: "Output".into(),
            slot: EquipSlot::Boots,
            rarity: ItemRarity::Magic,
            gold_cost: 75,
            parts_cost: 1,
            dust_cost: 1,
            crystal_cost: 0,
            soul_cost: 0,
            breath_cost: 0,
            gem_cost: vec![("a".into(), 1), ("a".into(), 2)],
            equipment_cost: Vec::new(),
            artisan: 0,
            level: 6,
            result: "t1".into(),
            fixed_affixes: Vec::new(),
            random_affixes: 1,
        }
    }

    fn affix() -> AffixDef {
        AffixDef {
            id: "f".into(),
            kind: AffixKind::Strength,
            modifiers: Vec::new(),
            min: 5.0,
            max: 5.0,
            ilvl_min: 8,
            ilvl_max: 8,
            group: 5,
            family: -1,
            item_types: vec![7],
            legendary_only: false,
        }
    }

    fn bleed_row(first: i32, values: [f32; 3]) -> AffixDef {
        let modifiers: Vec<_> = (first..)
            .zip(values)
            .map(|(attribute, value)| AffixModifier {
                attribute,
                param: -1,
                kind: AffixModifier::kind_for(attribute, -1).unwrap(),
                min: value,
                max: value,
            })
            .collect();
        AffixDef {
            kind: modifiers[0].kind,
            min: values[0],
            max: values[0],
            modifiers,
            ..affix()
        }
    }

    fn constant(attribute: i32, param: i32, value: f32) -> AffixModifier {
        AffixModifier {
            attribute,
            param,
            kind: AffixModifier::kind_for(attribute, param).unwrap(),
            min: value,
            max: value,
        }
    }

    #[test]
    fn set_tiers_require_complete_constant_hero_effects() {
        let stat = constant(1208, -1, 4.);
        let tier = |pieces, modifiers| SetTier { pieces, modifiers };
        assert!(tier(
            2,
            vec![stat, constant(1117, -1, 5.), constant(1198, 42, 1.)]
        )
        .valid());
        assert!(tier(EQUIP_SLOT_COUNT as u8, vec![stat; 8]).valid());
        for pieces in [0, 1, EQUIP_SLOT_COUNT as u8 + 1] {
            assert!(!tier(pieces, vec![stat]).valid());
        }
        for modifiers in [
            vec![],
            vec![stat; 9],
            bleed_row(1148, [2., 3., 4.]).modifiers,
            bleed_row(1151, [2., 3., 4.]).modifiers,
            [269, 277, 278].map(|a| constant(a, -1, 3.)).into(),
        ] {
            assert!(!tier(2, modifiers).valid());
        }
        for value in [0., -1., f32::INFINITY, f32::NAN] {
            assert!(!tier(2, vec![stat, constant(1209, -1, value)]).valid());
        }
        for bad in [
            AffixModifier { max: 5., ..stat },
            AffixModifier { param: 0, ..stat },
            AffixModifier {
                kind: AffixKind::ProcPower,
                ..stat
            },
            AffixModifier {
                kind: AffixKind::HitEffectPct,
                ..stat
            },
        ] {
            assert!(!tier(2, vec![stat, bad]).valid());
        }
        for (a, p) in [
            (34, -1),
            (35, -1),
            (195, -1),
            (214, 0),
            (231, 1),
            (240, 0),
            (391, -1),
            (1140, -1),
            (1212, -1),
        ] {
            assert!(!tier(2, vec![stat, constant(a, p, 1.)]).valid());
        }
    }

    #[test]
    fn sets_count_distinct_equipped_templates_and_stack_unique_thresholds_in_order() {
        use EquipSlot::*;
        let member = |id: &str, slot| {
            let t = ItemTemplate {
                id: id.into(),
                slot,
                rarity_hint: ItemRarity::Legendary,
                ..template()
            };
            try_roll_item_for_slot(&mut 1, 0, 8, slot, ItemRarity::Legendary, &[t], &[]).unwrap()
        };
        let two = SetTier {
            pieces: 2,
            modifiers: vec![constant(152, 2, 6.), constant(1198, 42, 3.)],
        };
        let three = SetTier {
            pieces: 3,
            modifiers: vec![constant(1208, -1, 8.)],
        };
        let mut sets = SetCatalog {
            members: [
                ("a".into(), (9, Ring1)),
                ("b".into(), (9, Ring1)),
                ("c".into(), (9, Boots)),
                ("d".into(), (-5, Helm)),
                ("e".into(), (-5, Chest)),
            ]
            .into(),
            tiers: [
                (9, vec![three.clone(), two.clone()]),
                (
                    -5,
                    vec![SetTier {
                        pieces: 2,
                        modifiers: vec![constant(171, -1, 2.)],
                    }],
                ),
            ]
            .into(),
        };
        let mut inv = Inventory::new();
        inv.add_to_bag(member("a", Ring1));
        inv.add_to_bag(member("a", Ring1));
        inv.add_to_bag(member("b", Ring1));
        for _ in 0..2 {
            inv.equip_from_bag_at_level(0, 5).unwrap();
        }
        assert_eq!(sets.count(&inv, 5, 9), 1);
        assert!(sets.active_affixes(&inv, 5).is_empty());
        inv.equip_from_bag_at_level(0, 5).unwrap();
        assert_eq!(sets.count(&inv, 5, 9), 2);
        assert_eq!(sets.count(&inv, 4, 9), 0);
        assert!(sets.active_affixes(&inv, 4).is_empty());
        // A set-colored unrelated template, a misplaced item and a forged slot.
        inv.equipped[Boots as usize] = Some(roll_item_for_slot(
            &mut 3,
            7,
            5,
            Boots,
            ItemRarity::Set,
            &[],
            &[],
        ));
        inv.equipped[Boots as usize].as_mut().unwrap().rarity = ItemRarity::Set;
        inv.equipped[Gloves as usize] = Some(member("c", Boots));
        inv.equipped[Legs as usize] = Some(member("c", Legs));
        assert_eq!(sets.count(&inv, 5, 9), 2);
        inv.equipped[Boots as usize] = Some(member("c", Boots));
        inv.equipped[Helm as usize] = Some(member("d", Helm));
        inv.equipped[Chest as usize] = Some(member("e", Chest));
        let effects = |sets: &SetCatalog| {
            sets.active_affixes(&inv, 5)
                .into_iter()
                .map(|a| (a.value, a.power_sno))
                .collect::<Vec<_>>()
        };
        assert_eq!(effects(&sets), [(2., -1), (6., -1), (3., 42), (8., -1)]);
        sets.tiers.insert(9, vec![two.clone(), three, two]);
        assert_eq!(effects(&sets), [(2., -1), (8., -1)]);
        sets.tiers.get_mut(&9).unwrap()[1]
            .modifiers
            .push(constant(391, -1, 1.));
        assert_eq!(effects(&sets), [(2., -1)]);
    }

    #[test]
    fn shield_prefix_is_atomic_and_bonus_chance_is_distinct() {
        let mut t = template();
        t.slot = EquipSlot::Offhand;
        let modifier = |attribute, value| AffixModifier {
            attribute,
            param: -1,
            kind: AffixModifier::kind_for(attribute, -1).unwrap(),
            min: value,
            max: value,
        };
        let row = vec![
            modifier(269, 20.),
            modifier(277, 7.),
            modifier(278, 5.),
            modifier(268, 2.),
        ];
        t.intrinsic = row.clone();
        let mut item = try_roll_item_for_slot(
            &mut 1,
            3,
            8,
            t.slot,
            t.rarity_hint,
            std::slice::from_ref(&t),
            &[],
        )
        .unwrap();
        let block = item.shield_block().unwrap();
        assert_eq!((block.chance_pct, block.min, block.delta), (20., 7., 5.));
        assert_eq!(block.expected_fraction(6.), 1.);
        assert!((block.expected_fraction(10.) - 0.91).abs() < 1e-6);
        assert_eq!(block.expected_fraction(19.), 0.5);
        let mut inv = Inventory::new();
        assert!(inv.add_to_bag(item.clone()));
        inv.equip_from_bag_at_level(0, 8).unwrap();
        let stats = DerivedStats::compute(8, &inv, -1);
        assert_eq!(stats.block_chance, 22.);
        assert_eq!(stats.shield_block, Some(block));
        assert_eq!(DerivedStats::compute(4, &inv, -1).shield_block, None);
        let mut other = stats;
        other.shield_block.as_mut().unwrap().min *= 2.;
        assert!(other.toughness() > stats.toughness());
        item.affixes[1].power_sno = 7;
        assert_eq!(item.shield_block(), None);
        item.affixes[1].power_sno = -1;
        item.affixes.push(item.affixes[0]);
        assert_eq!(item.shield_block(), None);
        t.slot = EquipSlot::Boots;
        assert!(!t.valid_intrinsic());
        assert!(!AffixModifier::is_valid_row(&row[..2]));
        assert!(!AffixModifier::is_valid_row(&row[1..]));
        for (i, bad) in [(0, 0.), (0, 101.), (1, 0.), (2, -1.), (2, f32::INFINITY)] {
            let mut malformed = row.clone();
            malformed[i] = modifier(row[i].attribute, bad);
            assert!(!AffixModifier::is_valid_row(&malformed));
        }
        let mut repeated = row.clone();
        repeated.push(row[0]);
        assert!(!AffixModifier::is_valid_row(&repeated));
        let mut overflow = row;
        overflow[1].max = f32::MAX;
        overflow[2].max = f32::MAX;
        assert!(!AffixModifier::is_valid_row(&overflow));
    }

    #[test]
    fn bleed_rows_reject_incomplete_mixed_and_invalid_rolls_atomically() {
        let flat = bleed_row(1148, [15., 12., 3.]);
        let weapon = bleed_row(1151, [25., 350., 5.]);
        let reject = |row: AffixDef| {
            assert!(!row.eligible(ItemRarity::Magic, 8, &[7]));
            let mut out = Vec::new();
            let mut rng = 42;
            roll_data_affixes(&mut rng, ItemRarity::Magic, 8, &[7], &[row], 1, &mut out);
            assert!(out.is_empty());
            assert_eq!(rng, 42);
        };
        for n in 0..3 {
            let mut short = flat.clone();
            short.modifiers.truncate(n);
            reject(short);
            let mut mixed = weapon.clone();
            mixed.modifiers[n] = flat.modifiers[n];
            assert!(!AffixModifier::is_valid_row(&mixed.modifiers));
            reject(mixed);
        }
        let mut reversed = flat.clone();
        reversed.modifiers.swap(1, 2);
        reject(reversed);
        let mut extra = flat.clone();
        extra.modifiers.push(flat.modifiers[1]);
        reject(extra);
        reject(bleed_row(1148, [101., 5., 1.]));
        reject(bleed_row(1148, [10., 5., -1.]));
        reject(bleed_row(1151, [10., f32::INFINITY, 5.]));
        reject(bleed_row(1151, [10., 300., 0.]));
        let mut inv = Inventory::new();
        inv.add_gems("a", 2);
        let before = inv.clone();
        let mut fixed = recipe();
        fixed.fixed_affixes.push(flat.id.clone());
        let mut bad = flat;
        bad.modifiers.pop();
        let mut rng = 9;
        assert!(inv
            .craft(&fixed, 8, &[template()], &[bad], &mut rng)
            .is_err());
        assert_eq!((inv, rng), (before, 9));
    }

    #[test]
    fn bleed_and_defense_tags_preserve_units_targets_and_sources_in_saves() {
        use crate::save::SaveData;
        assert_eq!(AffixKind::from_u8(119), Some(AffixKind::DamageHumanPct));
        for (attribute, param) in [(700, -1), (243, 0), (243, 7), (1293, 42)] {
            assert_eq!(AffixModifier::kind_for(attribute, param), None);
        }
        let mut save = SaveData::from_json("{}").unwrap();
        let mut gear = try_roll_item_for_slot(
            &mut 1,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Common,
            &[template()],
            &[],
        )
        .unwrap();
        for row in [
            bleed_row(1148, [15., 12., 3.]),
            bleed_row(1151, [25., 350., 5.]),
        ] {
            roll_data_affixes(
                &mut 1,
                ItemRarity::Magic,
                8,
                &[7],
                &[row],
                1,
                &mut gear.affixes,
            );
        }
        for (attribute, value) in [(1130, 6.), (702, 7.), (704, 8.), (706, 10.)] {
            gear.affixes.push(ItemAffix {
                kind: AffixModifier::kind_for(attribute, -1).unwrap(),
                power_sno: -1,
                value,
            });
        }
        for (i, attribute) in [1148, 1149, 1150, 1151, 1152, 1153, 1130, 702, 704, 706]
            .into_iter()
            .enumerate()
        {
            let kind = gear.affixes[i].kind;
            assert_eq!(kind as usize, 120 + i);
            assert_eq!(kind.is_percent(), !matches!(attribute, 1149 | 1150 | 1153));
            assert_eq!(AffixModifier::kind_for(attribute, 0), None);
        }
        save.inventory.equipped[EquipSlot::Boots as usize] = Some(gear);
        let loaded = SaveData::from_json(&save.to_json()).unwrap();
        assert_eq!(loaded, save);
        let inv = &loaded.inventory;
        assert_eq!(inv.bleed_sources(4, 20.).count(), 0);
        let sources: Vec<_> = inv.bleed_sources(8, 20.).collect();
        assert_eq!(
            sources,
            [
                BleedSource {
                    chance_pct: 15.,
                    min: 12.,
                    delta: 3.,
                    seconds: 5.
                },
                BleedSource {
                    chance_pct: 25.,
                    min: 70.,
                    delta: 0.,
                    seconds: 5.
                },
            ]
        );
        let s = DerivedStats::compute(8, inv, -1);
        assert_eq!(
            (s.damage_to_life, s.root_resist, s.freeze_resist),
            (6., 17., 18.)
        );
        assert_eq!((s.cc_reduction, s.life_steal), (0., 0.));
    }

    #[test]
    fn intrinsic_effects_are_atomic_and_remove_only_matching_random_modifiers() {
        let mut base = template();
        let targeted = AffixModifier {
            attribute: 1196,
            param: 501,
            kind: AffixKind::PowerDamagePct,
            min: 10.,
            max: 20.,
        };
        base.intrinsic = vec![targeted];
        let other = AffixModifier {
            param: 502,
            ..targeted
        };
        let effect = |m: AffixModifier| AffixDef {
            id: format!("key-{}", m.param),
            modifiers: vec![m],
            kind: m.kind,
            min: m.min,
            max: m.max,
            group: -1,
            ..affix()
        };
        let pool = [effect(targeted), effect(other)];
        assert!(pool[0].overlaps(&base.intrinsic));
        assert!(!pool[1].overlaps(&base.intrinsic));
        let mut rng = 123;
        let mut roll = |t: &ItemTemplate, rarity| {
            try_roll_item_for_slot(
                &mut rng,
                1,
                8,
                t.slot,
                rarity,
                std::slice::from_ref(t),
                &pool,
            )
        };
        let plain = roll(&base, ItemRarity::Common).unwrap();
        assert_eq!(plain.affixes.len(), 1);
        for _ in 0..8 {
            let item = roll(&base, ItemRarity::Rare).unwrap();
            assert_eq!(
                item.affixes.iter().map(|m| m.power_sno).collect::<Vec<_>>(),
                [501, 502]
            );
            assert!(item.affixes.iter().all(|m| (10.0..=20.).contains(&m.value)));
        }
        base.intrinsic.push(AffixModifier {
            attribute: 1148,
            param: -1,
            kind: AffixKind::BleedChancePct,
            min: 50.,
            max: 50.,
        });
        assert!(roll(&base, ItemRarity::Rare).is_none());
    }

    #[test]
    fn targeted_affix_roll_keeps_the_power_instead_of_a_global_bonus() {
        let mut a = affix();
        a.kind = AffixKind::PowerDamagePct;
        a.modifiers = vec![AffixModifier {
            attribute: 1196,
            param: 4200,
            kind: a.kind,
            min: a.min,
            max: a.max,
        }];
        assert!(a.valid_range());
        let mut effects = Vec::new();
        a.roll_into(&mut 33, &mut effects);
        assert_eq!(effects[0].power_sno, 4200);
        assert_eq!(AffixModifier::kind_for(1196, -1), None);
        assert_eq!(AffixModifier::kind_for(1293, 4200), None);
    }

    #[test]
    fn granted_passive_is_an_authored_group_only_and_cannot_be_a_general_proc() {
        let m = AffixModifier {
            kind: AffixKind::PassiveGrant,
            attribute: 1293,
            param: 207,
            min: 1.,
            max: 1.,
        };
        assert_eq!(AffixModifier::kind_for(1293, 207), None);
        assert!(m.is_valid());
        assert!(!AffixModifier::is_valid_row(&[m, m]));
        assert!(!AffixModifier { max: 2., ..m }.is_valid());
        let a = AffixDef {
            kind: m.kind,
            min: 1.,
            max: 1.,
            modifiers: vec![m],
            family: 8,
            ..affix()
        };
        let mut t = template();
        t.rarity_hint = ItemRarity::Legendary;
        let draw = |t: &ItemTemplate| {
            try_roll_item_for_slot(
                &mut 9,
                1,
                10,
                t.slot,
                t.rarity_hint,
                std::slice::from_ref(t),
                std::slice::from_ref(&a),
            )
            .unwrap()
        };
        assert!(draw(&t).affixes.is_empty());
        t.affix_slots.push(AffixSlot {
            index: 0,
            group: 8,
            level: 0,
        });
        assert!(draw(&t).affixes.is_empty());
        t.affix_slots[0].group = 5;
        assert_eq!(
            draw(&t).affixes,
            [ItemAffix {
                kind: m.kind,
                power_sno: 207,
                value: 1.
            }]
        );
        t.rarity_hint = ItemRarity::Set;
        assert!(draw(&t).affixes.is_empty());
    }

    #[test]
    fn declared_rolls_reserve_primary_groups_and_keep_missing_slots_empty() {
        let primary = affix();
        let family = AffixDef {
            id: "family".into(),
            group: 84,
            family: -42,
            min: 9.,
            max: 9.,
            ilvl_min: 3,
            ilvl_max: 3,
            ..affix()
        };
        let also_primary = AffixDef {
            id: "conflict".into(),
            family: -42,
            ilvl_min: 3,
            ilvl_max: 3,
            ..affix()
        };
        let unrelated = AffixDef {
            id: "ordinary".into(),
            group: 7,
            min: 27.,
            max: 27.,
            ..affix()
        };
        let pool = [primary, family, also_primary, unrelated];
        let mut base = template();
        base.rarity_hint = ItemRarity::Legendary;
        base.affix_slots = vec![
            AffixSlot {
                index: 0,
                group: -42,
                level: 3,
            },
            AffixSlot {
                index: 1,
                group: 5,
                level: 0,
            },
            AffixSlot {
                index: 3,
                group: 63,
                level: 0,
            },
            AffixSlot {
                index: 4,
                group: -85,
                level: 1,
            },
        ];
        for seed in 1..=32 {
            let mut rng = seed;
            let rolled = try_roll_item_for_slot(
                &mut rng,
                1,
                8,
                base.slot,
                base.rarity_hint,
                std::slice::from_ref(&base),
                &pool,
            )
            .unwrap();
            assert_eq!(
                rolled.affixes.iter().map(|v| v.value).collect::<Vec<_>>(),
                [9., 5.]
            );
        }
        // An explicit recipe count supersedes template slots.
        let craft = instantiate_item(
            &mut 1,
            1,
            8,
            base.slot,
            base.rarity_hint,
            Some(&base),
            &pool,
            &[&pool[3]],
            Some(0),
        )
        .unwrap();
        assert_eq!(craft.affixes.len(), 1);
        assert_eq!(craft.affixes[0].value, 27.);
    }

    #[test]
    fn authored_rows_never_repeat_a_primary_group_or_intrinsic_stat() {
        let slot = |index, group| AffixSlot {
            index,
            group,
            level: 0,
        };
        let extra = AffixDef {
            id: "family".into(),
            family: 10,
            ..affix()
        };
        let alternate = AffixDef {
            id: "alternate".into(),
            family: 11,
            ..affix()
        };
        let mut out = vec![];
        let n = roll_affixes(
            &mut 3,
            ItemRarity::Set,
            8,
            &[7],
            &[extra, alternate],
            4,
            &[],
            &[],
            &[slot(1, 10), slot(2, 11)],
            &mut out,
        );
        assert_eq!((n, out.len()), (1, 1));
        let m = constant(1208, -1, 5.);
        let targeted = AffixDef {
            modifiers: vec![m],
            ..affix()
        };
        assert!(!slot(1, 5).accepts(&targeted, &[], ItemRarity::Set, 8, &[7], &[m]));
        assert!(!slot(1, 5).accepts(&targeted, &[], ItemRarity::Set, 8, &[9], &[]));
        assert!(!slot(1, 5).accepts(&targeted, &[], ItemRarity::Set, 7, &[7], &[]));
    }

    #[test]
    fn grouped_rolls_are_atomic_and_count_choices_not_stats() {
        let mut inv = Inventory::new();
        inv.add_gems("a", 3);
        let mut rng = 1234;
        let mut fixed = affix();
        fixed.modifiers = vec![
            AffixModifier {
                attribute: 1208,
                param: -1,
                kind: AffixKind::Strength,
                min: 5.,
                max: 5.,
            },
            AffixModifier {
                attribute: 1211,
                param: -1,
                kind: AffixKind::Vitality,
                min: 7.,
                max: 9.,
            },
        ];
        let mut random = fixed.clone();
        random.id = "random".into();
        random.group = 10;
        let pool = [fixed, random];
        let mut r = recipe();
        r.fixed_affixes.push("f".into());
        r.random_affixes = 2;
        let before = inv.clone();
        assert!(inv.craft(&r, 8, &[template()], &pool, &mut rng).is_err());
        assert_eq!(inv, before);
        assert_eq!(rng, 1234);
        r.random_affixes = 1;
        let item = inv.craft(&r, 8, &[template()], &pool, &mut rng).unwrap();
        assert_eq!(item.affixes.len(), 4);
        for pair in item.affixes.as_chunks::<2>().0 {
            assert_eq!(
                pair[0],
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::Strength,
                    value: 5.
                }
            );
            assert_eq!(pair[1].kind, AffixKind::Vitality);
            assert!((7.0..=9.0).contains(&pair[1].value));
        }
        let mut inv = before;
        r.random_affixes = 0;
        assert_eq!(
            inv.craft(&r, 8, &[template()], &pool, &mut rng)
                .unwrap()
                .affixes
                .len(),
            2
        );
    }

    #[test]
    fn socket_categories_choose_exact_type_or_non_weapon_default() {
        let all = gbid_hash("All");
        assert_eq!(all, 109305);
        let gem = GemDef {
            id: "ruby".into(),
            name: "gem".into(),
            item_level: 1,
            effects: vec![
                (all, AffixKind::Strength, 10.),
                (gbid_hash("Weapon"), AffixKind::BonusDamage, 9.),
                (gbid_hash("Helm"), AffixKind::ExperiencePct, 10.),
            ],
        };
        assert_eq!(
            gem.effects_for(EquipSlot::Weapon, &[all]).unwrap()[0].kind,
            AffixKind::BonusDamage
        );
        assert_eq!(
            gem.effects_for(EquipSlot::Helm, &[]).unwrap()[0].kind,
            AffixKind::ExperiencePct
        );
        let mut inv = Inventory::new();
        inv.add_gems("ruby", 1);
        let mut item = try_roll_item_for_slot(
            &mut 7,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Common,
            &[template()],
            &[],
        )
        .unwrap();
        item.affixes.push(ItemAffix {
            power_sno: -1,
            kind: AffixKind::Sockets,
            value: 1.,
        });
        inv.equipped[EquipSlot::Boots as usize] = Some(item);
        inv.socket_best_gem(EquipSlot::Boots, &[gem], &[template()])
            .unwrap();
        let item = inv.equipped_at(EquipSlot::Boots).unwrap();
        assert_eq!(open_sockets(item), 0);
        assert_eq!(item.affixes[1].kind, AffixKind::Strength);
        assert_eq!(inv.gem_count("ruby"), 0);
    }

    #[test]
    fn weapon_percent_scales_own_endpoints_and_socket_but_not_hero_or_jewelry() {
        let mut inv = Inventory::new();
        let t = ItemTemplate {
            slot: EquipSlot::Weapon,
            dmg_min: 10.,
            dmg_max: 12.,
            aps: 1.1,
            armor: 0.,
            ..template()
        };
        let mut item =
            try_roll_item_for_slot(&mut 2, 1, 8, EquipSlot::Weapon, ItemRarity::Rare, &[t], &[])
                .unwrap();
        assert_eq!((item.dmg_min, item.dmg_max, item.aps), (10., 12., 1.1));
        assert!(item.affixes.is_empty());
        item.affixes = vec![
            ItemAffix {
                power_sno: -1,
                kind: AffixKind::WeaponDamagePct,
                value: 50.,
            },
            ItemAffix {
                power_sno: -1,
                kind: AffixKind::BonusDamage,
                value: 2.,
            },
            ItemAffix {
                power_sno: -1,
                kind: AffixKind::FireBase,
                value: 2.,
            },
            ItemAffix {
                power_sno: -1,
                kind: AffixKind::FireDelta,
                value: 4.,
            },
        ];
        let mut ring = item.clone();
        ring.slot = EquipSlot::Ring1;
        ring.dmg_min = 0.;
        ring.dmg_max = 0.;
        ring.affixes = vec![ItemAffix {
            power_sno: -1,
            kind: AffixKind::BonusDamage,
            value: 4.,
        }];
        inv.equipped[EquipSlot::Ring1 as usize] = Some(ring);
        inv.equipped[EquipSlot::Weapon as usize] = Some(item);
        let stats = DerivedStats::compute_for_class(8, &inv, -1, 0, [0.; 4], [0.; 4]);
        assert_eq!(stats.damage_min, 56. + 14. * 1.5 + 4.);
        assert_eq!(stats.damage_max, 75. + 20. * 1.5 + 4.);
    }

    #[test]
    fn on_hit_control_pairs_require_untargeted_percentages() {
        use AffixKind as K;
        let mut inv = Inventory::new();
        let mut item = try_roll_item_for_slot(
            &mut 1,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Common,
            &[template()],
            &[],
        )
        .unwrap();
        for (a, weapon, kind, value) in [
            (1117, 1140, K::FearOnHitPct, 1.),
            (1119, 1142, K::BlindOnHitPct, 2.),
            (1121, 1144, K::ChillOnHitPct, 3.),
            (1123, 1146, K::ImmobilizeOnHitPct, 4.),
            (1124, 1147, K::KnockbackOnHitPct, 5.),
        ] {
            assert!(kind.is_percent());
            assert!(kind.format_zh(value).contains('%'));
            for attr in [a, weapon] {
                assert_eq!(AffixModifier::kind_for(attr, -1), Some(kind));
                assert_eq!(AffixModifier::kind_for(attr, 0), None);
                item.affixes.push(ItemAffix {
                    power_sno: -1,
                    kind,
                    value,
                });
            }
        }
        inv.equipped[EquipSlot::Boots as usize] = Some(item);
        let s = DerivedStats::compute(8, &inv, -1);
        assert_eq!(
            [
                s.fear_on_hit,
                s.blind_on_hit,
                s.chill_on_hit,
                s.immobilize_on_hit,
                s.knockback_on_hit
            ],
            [2., 4., 6., 8., 10.]
        );
    }

    #[test]
    fn type_markers_are_not_item_bonuses_or_inherited_from_an_ancestor() {
        let mut t = template();
        for (name, slot, expected) in [
            ("Bow", EquipSlot::Weapon, RangedKind::Bow),
            ("Crossbow", EquipSlot::Weapon, RangedKind::Crossbow),
            ("HandXbow", EquipSlot::Weapon, RangedKind::HandCrossbow),
            ("Quiver", EquipSlot::Offhand, RangedKind::Quiver),
        ] {
            t.slot = slot;
            t.type_hashes = vec![gbid_hash(name)];
            assert_eq!(t.ranged_kind(), Some(expected));
            assert!(AffixModifier::kind_for(expected.marker(), -1).is_none());
            t.type_hashes.insert(0, gbid_hash("Other"));
            assert_eq!(t.ranged_kind(), None);
            assert!(RangedKind::from_item_type(gbid_hash(name), EquipSlot::Helm).is_none());
        }
    }

    #[test]
    fn base_stat_aliases_are_exclusive_to_scalar_set_rows() {
        for (id, kind) in [(12, AffixKind::Intelligence), (13, AffixKind::Vitality)] {
            let mut tier = SetTier {
                pieces: 2,
                modifiers: vec![AffixModifier {
                    attribute: id,
                    param: -1,
                    kind,
                    min: 110.,
                    max: 110.,
                }],
            };
            assert!(tier.valid());
            assert!(!AffixModifier::is_valid_row(&tier.modifiers));
            tier.modifiers[0].param = 0;
            assert!(!tier.valid());
            tier.modifiers[0].param = -1;
            tier.modifiers[0].kind = AffixKind::Strength;
            assert!(!tier.valid());
            tier.modifiers[0].kind = kind;
            tier.modifiers[0].max = 120.;
            assert!(!tier.valid());
            tier.modifiers[0].max = 110.;
            tier.modifiers.push(constant(277, -1, 5.));
            assert!(!tier.valid());
        }
    }

    #[test]
    fn conditional_stats_keep_save_tags_and_targets() {
        for (i, k) in AffixKind::ALL.iter().enumerate() {
            assert_eq!(*k as usize, i);
            assert_eq!(AffixKind::from_u8(i as u8), Some(*k));
        }
        let mut inv = Inventory::new();
        let mut item = try_roll_item_for_slot(
            &mut 1,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Common,
            &[template()],
            &[],
        )
        .unwrap();
        item.affixes = [
            (152, 2, 5.),
            (158, 3, 1.25),
            (93, 1, 10.),
            (1134, -1, 20.),
            (740, -1, 25.),
            (244, 3, 10.),
        ]
        .into_iter()
        .map(|(a, p, value)| ItemAffix {
            power_sno: -1,
            kind: AffixModifier::kind_for(a, p).unwrap(),
            value,
        })
        .collect();
        inv.equipped[EquipSlot::Boots as usize] = Some(item);
        let s = DerivedStats::compute(8, &inv, -1);
        assert_eq!(s.resource_for(HeroClass::Barbarian).max, 5.);
        assert_eq!(s.resource_for(HeroClass::Monk).regen, 1.25);
        assert_eq!(s.resource_for(HeroClass::Wizard), ResourceStats::default());
        assert_eq!(s.resource_cost(20.), 15.);
        assert_eq!((s.resist[1], s.all_resist), (10., 0.));
        assert_eq!(s.damage_multiplier(false, None), 1.0);
        assert!((s.damage_multiplier(true, Some(3)) - 1.32).abs() < 1e-5);
    }

    fn upgrade_fixture() -> (Inventory, CraftRecipe, [ItemTemplate; 2], ItemInstance) {
        let mut inv = Inventory::new();
        inv.add_gems("a", 3);
        let mut r = recipe();
        r.equipment_cost.push(("base".into(), 1));
        let base = ItemTemplate {
            id: "base".into(),
            ..template()
        };
        let gear = try_roll_item_for_slot(
            &mut 42,
            0,
            8,
            base.slot,
            base.rarity_hint,
            std::slice::from_ref(&base),
            &[],
        )
        .unwrap();
        (inv, r, [base, template()], gear)
    }

    #[test]
    fn craft_upgrade_reuses_space_in_a_full_bag_and_protects_other_gear() {
        let (mut inv, r, templates, mut gear) = upgrade_fixture();
        let mut rng = 53;
        inv.add_to_bag(gear.clone());
        inv.equip_from_bag_at_level(0, 8).unwrap();
        let equipped = inv.equipped.clone();
        let mut socketed = gear.clone();
        socketed.gems.push("a".into());
        inv.add_to_bag(socketed);
        inv.add_to_bag(gear.clone());
        gear.template_id = "t1".into(); // Same display name and slot.
        while !inv.is_bag_full() {
            inv.add_to_bag(gear.clone());
        }
        let mut before = inv.clone();
        assert!(inv
            .craft(&recipe(), 8, &templates, &[affix()], &mut rng)
            .is_err());
        assert_eq!(inv, before);
        assert_eq!(rng, 53);
        let out = inv.craft(&r, 8, &templates, &[affix()], &mut rng).unwrap();
        assert_eq!(out.uid, before.next_uid);
        assert_eq!(out.template_id, r.result);
        before.bag.remove(1);
        before.bag.push(out);
        assert_eq!(inv.bag, before.bag);
        assert_eq!(inv.equipped, equipped);
        assert_eq!(inv.gold, 75);
        assert!(inv.gems.is_empty());
        assert_eq!(inv.materials.reusable_parts, 1);
        assert_eq!(inv.materials.arcane_dust, 0);
    }

    #[test]
    fn craft_upgrade_requires_an_unambiguous_payment_and_rolls_back_failures() {
        let (mut inv, mut r, mut templates, gear) = upgrade_fixture();
        let reject = |inv: &mut Inventory, r: &CraftRecipe, ts: &[ItemTemplate]| {
            let before = inv.clone();
            let mut rng = 89;
            assert!(inv.craft(r, 8, ts, &[affix()], &mut rng).is_err());
            assert_eq!(*inv, before);
            assert_eq!(rng, 89);
        };
        reject(&mut inv, &r, &templates);
        inv.add_to_bag(gear.clone());
        inv.equip_from_bag_at_level(0, 8).unwrap();
        inv.add_to_bag(gear.clone());
        inv.bag[0].gems.push("a".into());
        reject(&mut inv, &r, &templates);
        inv.bag[0].gems.clear();
        reject(&mut inv, &r, &templates[1..]);
        templates[0].usable = false;
        reject(&mut inv, &r, &templates);
        templates[0].usable = true;
        r.random_affixes = 2;
        reject(&mut inv, &r, &templates);
        r.random_affixes = 1;
        for count in [0, u32::MAX, 1] {
            r.equipment_cost.push(("base".into(), count));
            reject(&mut inv, &r, &templates);
            r.equipment_cost.pop();
        }
        inv.add_to_bag(gear);
        reject(&mut inv, &r, &templates);
        r.equipment_cost.push(("base".into(), 1));
        let out = inv.craft(&r, 8, &templates, &[affix()], &mut 89).unwrap();
        assert_eq!(inv.bag, vec![out]);
        assert!(inv.equipped_at(EquipSlot::Boots).is_some());
    }

    #[test]
    fn craft_preflights_identity_levels_and_the_entire_payment() {
        let mut inv = Inventory::new();
        let mut rng = 21;
        inv.gems = vec![("a".into(), 2), ("a".into(), 1)];
        let original = inv.clone();
        let t = template();
        let r = recipe();
        for bad in [
            CraftRecipe {
                result: "missing".into(),
                ..recipe()
            },
            CraftRecipe {
                result: String::new(),
                ..recipe()
            },
            CraftRecipe {
                slot: EquipSlot::Legs,
                ..recipe()
            },
            CraftRecipe {
                level: 7,
                ..recipe()
            },
            CraftRecipe {
                fixed_affixes: vec!["unknown".into()],
                ..recipe()
            },
            CraftRecipe {
                gem_cost: vec![("a".into(), 2), ("a".into(), 2)],
                ..recipe()
            },
            CraftRecipe {
                gem_cost: vec![("a".into(), 1), ("a".into(), u32::MAX)],
                ..recipe()
            },
            CraftRecipe {
                gem_cost: vec![("a".into(), 1), ("b".into(), 1)],
                ..recipe()
            },
        ] {
            assert!(inv
                .craft(&bad, 6, std::slice::from_ref(&t), &[], &mut rng)
                .is_err());
            assert_eq!(inv, original);
            assert_eq!(rng, 21);
        }
        for bad in [
            vec![t.clone(), t.clone()],
            vec![ItemTemplate {
                usable: false,
                ..template()
            }],
            vec![ItemTemplate {
                req_level: 7,
                ..template()
            }],
        ] {
            assert!(inv.craft(&r, 6, &bad, &[], &mut rng).is_err());
            assert_eq!(inv, original);
            assert_eq!(rng, 21);
        }
        let other = ItemTemplate {
            id: "other".into(),
            ..template()
        };
        let out = inv.craft(&r, 6, &[other, t], &[affix()], &mut rng).unwrap();
        assert_eq!(
            (out.template_id.as_str(), out.item_level, out.req_level),
            ("t1", 8, 5)
        );
        assert_eq!(out.affixes[0].kind, AffixKind::Strength);
        assert_eq!(inv.gems.len(), 0);
        assert_eq!(inv.gold, 75);
        assert_eq!(inv.materials.reusable_parts, 1);
        assert_eq!(inv.materials.arcane_dust, 0);
        assert_eq!(inv.bag, vec![out]);
        assert_eq!(inv.next_uid, 2);
    }

    #[test]
    fn gem_combine_rejects_bad_counts_and_full_destination_atomically() {
        let mut inv = Inventory::new();
        inv.add_gems("a", 3);
        inv.add_gems("b", u32::MAX);
        let original = inv.clone();
        let mut r = GemRecipe {
            level: 1,
            id: "g".into(),
            from: "a".into(),
            count: 3,
            to: "b".into(),
            gold: 30,
            breath_cost: 0,
        };
        assert!(inv.combine_gems(&r).is_err());
        r.to = "c".into();
        r.count = 0;
        assert!(inv.combine_gems(&r).is_err());
        assert_eq!(inv, original);
        r.count = 3;
        assert!(inv.combine_gems_at_level(&r, 2, 3).is_err());
        assert_eq!(inv, original);
        r.level = 3;
        assert!(inv.combine_gems(&r).is_err());
        assert!(inv.combine_gems_at_level(&r, 2, 1).is_err());
        assert_eq!(inv, original);
        inv.combine_gems_at_level(&r, 3, 1).unwrap();
        assert_eq!(
            (inv.gold, inv.gem_count("a"), inv.gem_count("c")),
            (120, 0, 1)
        );
    }

    #[test]
    fn affixes_respect_level_type_rarity_and_exclusivity() {
        let mut pool = vec![
            AffixDef {
                ilvl_max: 7,
                ..affix()
            };
            6500
        ];
        pool.push(AffixDef {
            id: "legendary".into(),
            legendary_only: true,
            group: 6,
            ..affix()
        });
        pool.push(AffixDef {
            item_types: vec![5],
            group: 7,
            ..affix()
        });
        pool.push(affix());
        pool.push(AffixDef {
            id: "g".into(),
            ..affix()
        });
        let mut out = Vec::new();
        roll_data_affixes(&mut 3, ItemRarity::Rare, 8, &[], &pool, 3, &mut out);
        assert!(out.is_empty());
        roll_data_affixes(&mut 3, ItemRarity::Rare, 8, &[7], &pool, 3, &mut out);
        assert_eq!(out.len(), 1);
        out.clear();
        roll_data_affixes(&mut 3, ItemRarity::Set, 8, &[7], &pool, 4, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn find_bonus_keeps_policy_support_and_does_not_affect_zero_bonus_rng() {
        let policy = default_drop_policy();
        let mut improved = false;
        for seed in 1..128 {
            let (mut old, mut same, mut boosted) = (seed, seed, seed);
            let base = policy.roll_rarity(&mut old, true);
            assert_eq!(policy.rarity_with_find(&mut same, true, 0.), base);
            assert_eq!(same, old);
            let better = policy.rarity_with_find(&mut boosted, true, 150.);
            assert!(better >= base && policy.elite[better as usize] > 0);
            improved |= better > base;
        }
        assert!(improved);
    }

    const OLD_WEIGHTS: &str = "slots 1 0 0 0 0 0 0 0 0 0 0 0 0\nnormal 1 0 0 0 0\nelite 1 0 0 0 0";

    #[test]
    fn older_policies_inherit_each_missing_burst_row() {
        let old = DropPolicy::parse(OLD_WEIGHTS).unwrap();
        assert_eq!(old.gold.amount(1, false, false, 0., 0.), 15);
        assert_eq!(old.gold.amount(11, true, true, 0., 0.5), 406);
        assert_eq!(old.globe.chance.rate(false), 0.30);
        assert_eq!(old.globe.chance.rate(true), 1.);
        assert_eq!(old.globe.heal_pct, 28);
        assert_eq!(old.deaths_breath.min_level, 61);
        assert_eq!(old.deaths_breath.chance_pct, 50);
        assert_eq!(old.gems.rate(false), 0.05);
        assert_eq!(old.gems.rate(true), 0.35);
        assert!(old.bonuses.is_empty());

        let partial =
            DropPolicy::parse(&format!("{OLD_WEIGHTS}\ngold 20 0 100 100 50 200")).unwrap();
        assert_eq!(partial.gold.amount(2, true, false, 0., 0.5), 25);
        assert_eq!(partial.globe, old.globe);
        assert_eq!(partial.deaths_breath, old.deaths_breath);
        assert_eq!(partial.gems, old.gems);
    }

    #[test]
    fn burst_policy_rejects_invalid_or_repeated_rows() {
        for bad in [
            "gold 4294967296 0 100 100 50 100",
            "gold 1 -1 100 100 50 100",
            "gold 1 2 65536 100 50 100",
            "gold 1 2 100 100 101 100",
            "gold 1 2 100 100 50",
            "globe 101 100 25",
            "globe 0 101 25",
            "globe 0 100 101",
            "deaths_breath 0 100",
            "deaths_breath 65536 100",
            "deaths_breath 1 101",
            "gems 101 0",
            "gems 0 101",
            "gems 2.5 50",
        ] {
            let err = DropPolicy::parse(&format!("{OLD_WEIGHTS}\n{bad}")).unwrap_err();
            assert!(err.contains("line 4"), "{bad}: {err}");
        }
        for row in [
            "gold 1 2 3 4 5 6",
            "globe 0 100 50",
            "deaths_breath 1 0",
            "gems 0 100",
        ] {
            let err = DropPolicy::parse(&format!("{OLD_WEIGHTS}\n{row}\n{row}")).unwrap_err();
            assert!(err.contains("line 5"), "{row}: {err}");
        }
    }

    #[test]
    fn salvage_rules_share_single_and_bulk_credits_and_return_gems() {
        for bad in [
            "salvage 5 1 1 1 1 1",
            "salvage 1 0 0 0 0 0",
            "salvage 0 1 -2 3 4 5",
            "salvage 3 1 2 3 4",
            "salvage 1 1 1 1 1 1\nsalvage 1 1 2 3 4 5",
        ] {
            assert!(DropPolicy::parse(&format!("{OLD_WEIGHTS}\n{bad}")).is_err());
        }
        let p = DropPolicy::parse(&format!("{OLD_WEIGHTS}\nsalvage 1 1 2 3 4 5")).unwrap();
        assert_eq!(
            p.salvage_yield(ItemRarity::Legendary),
            salvage_yield(ItemRarity::Legendary)
        );
        let mut inv = Inventory::new();
        let mut item = try_roll_item_for_slot(
            &mut 1,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Magic,
            &[template()],
            &[],
        )
        .unwrap();
        item.gems.push("ruby".into());
        inv.add_to_bag(item.clone());
        inv.add_to_bag(item);
        let mut individual = inv.clone();
        for _ in 0..2 {
            individual.salvage_with_policy(0, &p).unwrap();
        }
        let (n, total) = inv.salvage_bulk_with_policy(&p);
        assert_eq!(n, 2);
        assert_eq!(inv, individual);
        assert_eq!(inv.gem_count("ruby"), 2);
        assert_eq!(
            total,
            CraftingMaterials {
                reusable_parts: 2,
                arcane_dust: 4,
                veiled_crystal: 6,
                forgotten_soul: 8,
                deaths_breath: 10
            }
        );
    }

    #[test]
    fn special_rolls_need_matching_unlocked_templates_before_slot_selection() {
        let policy = DropPolicy::parse("slots 0 0 1 0 0 0 0 0 1 0 0 0 0\nnormal 0 0 0 1 0\nelite 0 0 0 0 1\nvendor 8 0 0 0 1 0\nvendor 2 0 0 0 0 1").unwrap();
        let base = template();
        let set = ItemTemplate {
            id: "pair".into(),
            slot: EquipSlot::Helm,
            rarity_hint: ItemRarity::Set,
            req_level: 7,
            ..template()
        };
        let leg = ItemTemplate {
            id: "unique".into(),
            rarity_hint: ItemRarity::Legendary,
            ..template()
        };
        let pool = [base, set, leg];
        assert!(policy.roll_drop(&mut 1, 1, 5, false, &pool, &[]).is_none());
        assert!(policy.roll_vendor_stock(&mut 1, 8, &pool, &[]).is_empty());
        for seed in 1u64..=16 {
            let roll = |elite| {
                let mut rng = seed;
                policy.roll_drop(&mut rng, 1, 8, elite, &pool, &[]).unwrap()
            };
            assert_eq!(roll(false).template_id, "pair");
            assert_eq!(roll(true).template_id, "unique");
        }
        for rarity in [ItemRarity::Legendary, ItemRarity::Set] {
            assert!(try_roll_item_for_slot(
                &mut 3,
                1,
                8,
                EquipSlot::Boots,
                rarity,
                &pool[..1],
                &[]
            )
            .is_none());
            assert_eq!(
                roll_item_for_slot(&mut 4, 1, 8, EquipSlot::Boots, rarity, &[], &[]).rarity,
                ItemRarity::Rare
            );
        }
    }

    #[test]
    fn policy_selects_only_configured_and_eligible_stock() {
        let text = "slots 0 0 0 0 0 0 0 0 1 0 0 0 0\nnormal 1 0 0 0 0\nelite 0 0 1 0 0\nvendor 8 0 1 0 0 0\nvendor 2 0 0 1 0 0";
        let policy = DropPolicy::parse(text).unwrap();
        assert!(DropPolicy::parse(&text.replace("vendor 8", "vendor 14")).is_err());
        assert!(DropPolicy::parse(&text.replace("normal 1", "normal 0")).is_err());
        let custom = DropPolicy::parse(&format!(
            "{text}\nquest 2 3 1 3\nequipment 0 1\nbonus boss any 2"
        ))
        .unwrap();
        assert_eq!(custom.quest_rewards.gold_per_step, 3);
        assert_eq!(custom.quest_rewards.end_of_act, ItemRarity::Set);
        assert_eq!((custom.normal_chance, custom.elite_count), (0, 1));
        assert_eq!(
            custom.bonuses,
            [(BonusSource::Boss, None, ItemRarity::Rare)]
        );
        for bad in [
            "quest 1 2 0 5",
            "equipment 101 2",
            "bonus boss 13 3",
            "bonus bad 1 2",
        ] {
            assert!(DropPolicy::parse(&format!("{text}\n{bad}")).is_err());
        }
        assert_eq!(policy.roll_slot(&mut 1), EquipSlot::Boots);
        assert_eq!(policy.roll_rarity(&mut 1, false), ItemRarity::Common);
        assert!(policy
            .roll_vendor_stock(&mut 1, 4, &[template()], &[])
            .is_empty());
        let stock = policy.roll_vendor_stock(&mut 1, 5, &[template()], &[]);
        assert_eq!(stock.len(), 1);
        assert_eq!(stock[0].rarity, ItemRarity::Magic);
        assert_eq!(
            policy
                .roll_drop(&mut 1, 42, 6, true, &[template()], &[])
                .unwrap()
                .rarity,
            ItemRarity::Rare
        );
        assert!(default_drop_policy()
            .roll_drop(&mut 1, 42, 1, false, &[], &[])
            .is_none());
    }

    #[test]
    fn damage_endpoints_scale_once_and_conditional_effects_stay_conditional() {
        let mut inv = Inventory::new();
        let mut item = roll_item_for_slot(
            &mut 1,
            1,
            8,
            EquipSlot::Boots,
            ItemRarity::Common,
            &[template()],
            &[],
        );
        item.affixes = [
            AffixKind::Strength,
            AffixKind::DamagePct,
            AffixKind::LifeOnKill,
            AffixKind::SingleResist,
            AffixKind::AreaDamagePct,
            AffixKind::ResourceRegen,
            AffixKind::ProcPower,
            AffixKind::CcReductionPct,
        ]
        .into_iter()
        .map(|kind| ItemAffix {
            power_sno: -1,
            kind,
            value: 100.0,
        })
        .collect();
        inv.add_to_bag(item);
        assert!(inv.equip_from_bag_at_level(0, 4).is_none());
        assert!(inv.equip_from_bag_at_level(0, 5).is_some());
        let stats = DerivedStats::compute_for_class(5, &inv, -1, 0, [0.0; 4], [0.0; 4]);
        assert_eq!(
            (stats.damage_min, stats.damage_max),
            (44.0 * 5.0, 60.0 * 5.0)
        );
        assert_eq!(
            [
                stats.life_on_hit,
                stats.all_resist,
                stats.resource_bonus,
                stats.proc_chance,
                stats.damage_reduction
            ],
            [0.0; 5]
        );
    }

    #[test]
    fn equip_salvage_craft_and_vendor_flow() {
        let mut inv = Inventory::new();
        let mut rng = 42u64;
        let templates = vec![ItemTemplate {
            id: "Sword_1H_001".into(),
            name: "短剑".into(),
            slot: EquipSlot::Weapon,
            rarity_hint: ItemRarity::Common,
            item_level: 1,
            req_level: 1,
            base_gold: 60,
            app_sno: 15464,
            dmg_min: 10.0,
            dmg_max: 16.0,
            aps: 1.4,
            armor: 0.0,
            armor_delta: 0.0,
            type_hashes: Vec::new(),
            affix_slots: vec![],
            intrinsic: vec![],
            usable: true,
        }];
        let before = DerivedStats::compute(1, &inv, 12704);
        let item = roll_item_for_slot(
            &mut rng,
            0,
            1,
            EquipSlot::Weapon,
            ItemRarity::Rare,
            &templates,
            &[],
        );
        assert!(inv.add_to_bag(item));
        assert!(inv.equip_from_bag(0).is_some());
        let after = DerivedStats::compute(1, &inv, 12704);
        assert_eq!(after.weapon_app_sno, 15464);
        assert!(after.dps > before.dps);

        // Salvage a magic item and craft a rare weapon
        let trash = roll_item_for_slot(
            &mut rng,
            0,
            1,
            EquipSlot::Boots,
            ItemRarity::Magic,
            &templates,
            &[],
        );
        inv.add_to_bag(trash);
        let (n, gain) = inv.salvage_all_common_magic();
        assert_eq!(n, 1);
        assert_eq!(gain.arcane_dust, 1);

        inv.gold = 300;
        inv.materials.reusable_parts += 2;
        inv.materials.arcane_dust += 2;
        let affixes = vec![AffixDef {
            id: "Str 1".into(),
            kind: AffixKind::Strength,
            modifiers: Vec::new(),
            min: 5.0,
            max: 7.0,
            ilvl_min: 1,
            ilvl_max: 10,
            group: 1,
            family: -1,
            item_types: Vec::new(),
            legendary_only: false,
        }];
        let recipe = CraftRecipe {
            id: "T01_Weapon_Sword_1H".into(),
            name: "短剑".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Rare,
            gold_cost: 180,
            parts_cost: 2,
            dust_cost: 2,
            crystal_cost: 0,
            soul_cost: 0,
            breath_cost: 0,
            gem_cost: Vec::new(),
            equipment_cost: Vec::new(),
            artisan: 0,
            level: 1,
            result: "Sword_1H_001".into(),
            fixed_affixes: vec!["Str 1".into()],
            random_affixes: 0,
        };
        let crafted = inv
            .craft(&recipe, 2, &templates, &affixes, &mut rng)
            .unwrap();
        assert_eq!(crafted.rarity, ItemRarity::Rare);
        assert_eq!(crafted.template_id, "Sword_1H_001");
        assert_eq!(crafted.affixes[0].kind, AffixKind::Strength);
    }

    #[test]
    fn compare_item_deltas_computes_upgrade_and_downgrade() {
        let mut inv = Inventory::new();
        let weak = ItemInstance {
            uid: 1,
            template_id: "sword_1".into(),
            name: "生锈短剑".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Common,
            item_level: 1,
            req_level: 1,
            app_sno: -1,
            dmg_min: 10.0,
            dmg_max: 14.0,
            aps: 1.2,
            armor: 0.0,
            affixes: Vec::new(),
            sell_value: 10,
            gems: Vec::new(),
        };
        let strong = ItemInstance {
            uid: 2,
            template_id: "sword_2".into(),
            name: "传奇巨刃".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Legendary,
            item_level: 8,
            req_level: 1,
            app_sno: -1,
            dmg_min: 38.0,
            dmg_max: 56.0,
            aps: 1.4,
            armor: 12.0,
            affixes: vec![
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::Strength,
                    value: 22.0,
                },
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::Vitality,
                    value: 18.0,
                },
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::LifeOnHit,
                    value: 14.0,
                },
            ],
            sell_value: 200,
            gems: Vec::new(),
        };
        inv.equipped[EquipSlot::Weapon as usize] = Some(weak.clone());
        let up = compare_item_deltas(
            5,
            &inv,
            -1,
            0,
            [10.0, 8.0, 8.0, 9.0],
            [3.0, 1.0, 1.0, 2.0],
            &strong,
        );
        assert!(
            up.dmg_pct > 25.0,
            "expected big DPS upgrade, got {}",
            up.dmg_pct
        );
        assert!(up.tough_pct > 5.0);
        assert!(up.recov_pct > 20.0);
        assert!(up.is_net_upgrade());

        inv.equipped[EquipSlot::Weapon as usize] = Some(strong);
        let down = compare_item_deltas(
            5,
            &inv,
            -1,
            0,
            [10.0, 8.0, 8.0, 9.0],
            [3.0, 1.0, 1.0, 2.0],
            &weak,
        );
        assert!(down.dmg_pct < -20.0);
        assert!(!down.is_net_upgrade());
    }

    #[test]
    fn discipline_regen_and_element_type_bonus_preserve_units_and_black_weapon_scaling() {
        use crate::save::SaveData;
        assert_eq!(
            AffixModifier::kind_for(158, 6),
            Some(AffixKind::DisciplineRegen)
        );
        let elem_pairs = [
            (1, AffixKind::FireBonusPct),
            (2, AffixKind::LightningBonusPct),
            (3, AffixKind::ColdBonusPct),
            (4, AffixKind::PoisonBonusPct),
            (5, AffixKind::ArcaneBonusPct),
            (6, AffixKind::HolyBonusPct),
        ];
        for (param, kind) in elem_pairs {
            assert_eq!(AffixModifier::kind_for(243, param), Some(kind));
            assert!(kind.is_percent());
            assert_eq!(AffixKind::from_u8(kind as u8), Some(kind));
            let m = AffixModifier {
                attribute: 243,
                param,
                kind,
                min: 3.,
                max: 6.,
            };
            assert!(m.is_valid());
            assert!(m.supports_set_bonus());
        }
        assert!(AffixModifier {
            attribute: 158,
            param: 6,
            kind: AffixKind::DisciplineRegen,
            min: 2.,
            max: 2.,
        }
        .supports_set_bonus());
        assert_eq!(AffixModifier::kind_for(243, 0), None);
        assert_eq!(AffixModifier::kind_for(243, 7), None);

        // Compare pure physical ("black") weapon vs weapon with flat elemental damage:
        // attr 243 must scale only the physical base, never double-dipping flat elemental.
        let mut inv = Inventory::new();
        let weapon = ItemInstance {
            uid: 1,
            template_id: "black_sword".into(),
            name: "物理剑".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Rare,
            item_level: 10,
            req_level: 1,
            app_sno: -1,
            armor: 0.,
            dmg_min: 100.,
            dmg_max: 200.,
            aps: 1.4,
            affixes: vec![
                ItemAffix {
                    kind: AffixKind::FireBase,
                    value: 50.,
                    power_sno: -1,
                },
                ItemAffix {
                    kind: AffixKind::FireDelta,
                    value: 50.,
                    power_sno: -1,
                },
            ],
            sell_value: 50,
            gems: vec![],
        };
        inv.equipped[EquipSlot::Weapon as usize] = Some(weapon);
        let base_stats = DerivedStats::compute(1, &inv, -1);
        let set_bonuses = [
            ItemAffix {
                kind: AffixKind::DisciplineRegen,
                value: 2.,
                power_sno: -1,
            },
            ItemAffix {
                kind: AffixKind::FireBonusPct,
                value: 3.,
                power_sno: -1,
            },
            ItemAffix {
                kind: AffixKind::ColdBonusPct,
                value: 3.,
                power_sno: -1,
            },
            ItemAffix {
                kind: AffixKind::LightningBonusPct,
                value: 4.,
                power_sno: -1,
            },
        ];
        let boosted = DerivedStats::compute_with_sets(
            1,
            &inv,
            -1,
            0,
            ([10., 8., 8., 9.], [3., 1., 1., 2.]),
            &set_bonuses,
            0.,
        );
        // 10% total attr 243 applies to physical (100..200) -> (+10..+20), NOT to FireBase/Delta (50..100).
        assert!((boosted.damage_min - (base_stats.damage_min + 10.)).abs() < 1e-4);
        assert!((boosted.damage_max - (base_stats.damage_max + 20.)).abs() < 1e-4);
        // Distinct from attr 244 element_damage skill multipliers (which stay 0).
        assert_eq!(boosted.element_damage, [0.; 7]);
        assert_eq!(boosted.element_type_bonus[1], 3.);
        assert_eq!(boosted.element_type_bonus[2], 4.);
        assert_eq!(boosted.element_type_bonus[3], 3.);
        assert_eq!(boosted.resources[6].regen, 2.);

        // SaveData roundtrip preserves DisciplineRegen and all 6 attr 243 kinds.
        let mut gear = inv.equipped[EquipSlot::Weapon as usize].clone().unwrap();
        gear.affixes = set_bonuses.to_vec();
        let mut save = SaveData::from_json("{}").unwrap();
        save.inventory.bag.push(gear.clone());
        let rt = SaveData::from_json(&save.to_json()).unwrap();
        assert_eq!(rt.inventory.bag[0].affixes, gear.affixes);
    }

    #[test]
    fn weapon_aps_bonus_adds_before_weapon_and_gear_attack_speed_pct() {
        use crate::save::SaveData;
        assert_eq!(
            AffixModifier::kind_for(197, -1),
            Some(AffixKind::WeaponApsBonus)
        );
        assert!(!AffixKind::WeaponApsBonus.is_percent());
        assert_eq!(
            AffixKind::from_u8(AffixKind::WeaponApsBonus as u8),
            Some(AffixKind::WeaponApsBonus)
        );
        assert!(AffixModifier {
            attribute: 197,
            param: -1,
            kind: AffixKind::WeaponApsBonus,
            min: 0.21,
            max: 0.25,
        }
        .is_valid());
        assert!(!AffixModifier {
            attribute: 197,
            param: -1,
            kind: AffixKind::WeaponApsBonus,
            min: -0.15,
            max: -0.04,
        }
        .is_valid());

        let mut inv = Inventory::new();
        inv.equipped[EquipSlot::Weapon as usize] = Some(ItemInstance {
            uid: 2,
            template_id: "echoing_mace".into(),
            name: "回音狂怒".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Legendary,
            item_level: 60,
            req_level: 1,
            app_sno: -1,
            armor: 0.,
            dmg_min: 100.,
            dmg_max: 200.,
            aps: 1.2,
            affixes: vec![
                ItemAffix {
                    kind: AffixKind::WeaponSpeedPct,
                    value: 10.,
                    power_sno: -1,
                },
                ItemAffix {
                    kind: AffixKind::WeaponApsBonus,
                    value: 0.25,
                    power_sno: -1,
                },
                ItemAffix {
                    kind: AffixKind::AttackSpeedPct,
                    value: 20.,
                    power_sno: -1,
                },
            ],
            sell_value: 100,
            gems: vec![],
        });
        let s = DerivedStats::compute(1, &inv, -1);
        // (1.2 + 0.25) * 1.10 * 1.20 = 1.914
        assert!((s.aps - 1.914).abs() < 1e-4, "got aps={}", s.aps);

        let mut save = SaveData::from_json("{}").unwrap();
        save.inventory
            .bag
            .push(inv.equipped[EquipSlot::Weapon as usize].clone().unwrap());
        let rt = SaveData::from_json(&save.to_json()).unwrap();
        assert_eq!(
            rt.inventory.bag[0].affixes[1].kind,
            AffixKind::WeaponApsBonus
        );
    }
}
