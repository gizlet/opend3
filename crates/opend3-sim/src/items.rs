//! Deterministic, graphics-free loot drops, equipment, inventory, derived stats,
//! blacksmith salvaging/crafting, and merchant trading shared by offline play and `opend3-server`.

pub const BACKPACK_CAPACITY: usize = 24;
pub const EQUIP_SLOT_COUNT: usize = 13;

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
}

impl AffixKind {
    pub const ALL: [Self; 44] = [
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
    ];

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Strength),
            1 => Some(Self::Dexterity),
            2 => Some(Self::Intelligence),
            3 => Some(Self::Vitality),
            4 => Some(Self::BonusDamage),
            5 => Some(Self::BonusArmor),
            6 => Some(Self::CritChancePct),
            7 => Some(Self::CritDamagePct),
            8 => Some(Self::LifeOnHit),
            9 => Some(Self::MoveSpeedPct),
            10 => Some(Self::MaxLifePct),
            11 => Some(Self::AllResist),
            12 => Some(Self::AllStats),
            13 => Some(Self::MinDamage),
            14 => Some(Self::MaxDamage),
            15 => Some(Self::DamagePct),
            16 => Some(Self::ElementalDamage),
            17 => Some(Self::AttackSpeedPct),
            18 => Some(Self::LifeRegen),
            19 => Some(Self::LifeStealPct),
            20 => Some(Self::LifeOnKill),
            21 => Some(Self::Thorns),
            22 => Some(Self::SingleResist),
            23 => Some(Self::BlockChancePct),
            24 => Some(Self::DamageReductionPct),
            25 => Some(Self::GoldFindPct),
            26 => Some(Self::MagicFindPct),
            27 => Some(Self::ExperiencePct),
            28 => Some(Self::HealthGlobeBonus),
            29 => Some(Self::PickupRadius),
            30 => Some(Self::Sockets),
            31 => Some(Self::CcReductionPct),
            32 => Some(Self::ResourceMax),
            33 => Some(Self::ResourceRegen),
            34 => Some(Self::ResourceOnHit),
            35 => Some(Self::CooldownReductionPct),
            36 => Some(Self::AreaDamagePct),
            37 => Some(Self::ResourceCostReductionPct),
            38 => Some(Self::SkillDamagePct),
            39 => Some(Self::ElementalDamagePct),
            40 => Some(Self::HitEffectPct),
            41 => Some(Self::LevelReqReduce),
            42 => Some(Self::Indestructible),
            43 => Some(Self::ProcPower),
            _ => None,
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
            Self::SingleResist => format!("+{:.0} 元素抗性", value),
            Self::BlockChancePct => format!("+{:.0}% 格挡几率", value),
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
            Self::ProcPower => "传奇特效：击中时有几率释放强力冲击".to_string(),
        }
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
        )
    }
}

/// An affix as defined in data (`AffixList`): what it modifies, its value range, the
/// item levels and item types it rolls on, and its exclusivity group.
#[derive(Clone, Debug, PartialEq)]
pub struct AffixDef {
    pub id: String,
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
    pub kind: AffixKind,
    pub value: f32,
}

#[derive(Clone, Debug)]
pub struct ItemTemplate {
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
    /// Item type GBID and its ancestors (matches affix item types).
    pub type_hashes: Vec<i32>,
    /// The hero rigs can wield / wear it (weapons: one-handed melee).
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

impl ItemInstance {
    /// Coarse item power score used for quick upgrade hints and headless smoke tests.
    pub fn power_score(&self) -> f32 {
        let base_dps = (self.dmg_min + self.dmg_max) * 0.5 * self.aps.max(1.0);
        let affix_sum: f32 = self
            .affixes
            .iter()
            .map(|a| match a.kind {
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
                | AffixKind::ElementalDamagePct => a.value * 2.0,
                AffixKind::AttackSpeedPct => a.value * 3.0,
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
    /// Artisan that offers it (`0` blacksmith, `1` jeweler, `2` mystic).
    pub artisan: u8,
    /// Recipe level (hero level it unlocks at).
    pub level: u16,
    /// Item template the recipe makes (empty: any item of `slot`).
    pub result: String,
    /// Affix ids the recipe always puts on its item.
    pub fixed_affixes: Vec<String>,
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

/// A jeweler combine recipe from data: `count` of gem `from` + gold → one gem `to`.
#[derive(Clone, Debug, PartialEq)]
pub struct GemRecipe {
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

impl Inventory {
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

    pub fn equip_from_bag(&mut self, bag_idx: usize) -> Option<String> {
        self.ensure_slots();
        if bag_idx >= self.bag.len() {
            return None;
        }
        let item = self.bag.remove(bag_idx);
        let mut target_slot = item.slot;
        if target_slot == EquipSlot::Ring1
            && self.equipped[EquipSlot::Ring1 as usize].is_some()
            && self.equipped[EquipSlot::Ring2 as usize].is_none()
        {
            target_slot = EquipSlot::Ring2;
        }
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
        if bag_idx >= self.bag.len() {
            return None;
        }
        let item = self.bag.remove(bag_idx);
        let gain = salvage_yield(item.rarity);
        self.materials.reusable_parts = self
            .materials
            .reusable_parts
            .saturating_add(gain.reusable_parts);
        self.materials.arcane_dust = self.materials.arcane_dust.saturating_add(gain.arcane_dust);
        self.materials.veiled_crystal = self
            .materials
            .veiled_crystal
            .saturating_add(gain.veiled_crystal);
        self.materials.forgotten_soul = self
            .materials
            .forgotten_soul
            .saturating_add(gain.forgotten_soul);
        Some((item.display_name(), gain))
    }

    pub fn salvage_all_common_magic(&mut self) -> (usize, CraftingMaterials) {
        let mut count = 0usize;
        let mut total = CraftingMaterials::default();
        let mut kept = Vec::with_capacity(self.bag.len());
        for item in self.bag.drain(..) {
            if matches!(item.rarity, ItemRarity::Common | ItemRarity::Magic) {
                let g = salvage_yield(item.rarity);
                total.reusable_parts += g.reusable_parts;
                total.arcane_dust += g.arcane_dust;
                count += 1;
            } else {
                kept.push(item);
            }
        }
        self.bag = kept;
        self.materials.reusable_parts = self
            .materials
            .reusable_parts
            .saturating_add(total.reusable_parts);
        self.materials.arcane_dust = self.materials.arcane_dust.saturating_add(total.arcane_dust);
        (count, total)
    }

    pub fn gem_count(&self, id: &str) -> u32 {
        self.gems
            .iter()
            .find(|(g, _)| g == id)
            .map_or(0, |(_, n)| *n)
    }

    pub fn add_gems(&mut self, id: &str, n: u32) {
        match self.gems.iter_mut().find(|(g, _)| g == id) {
            Some((_, c)) => *c += n,
            None => self.gems.push((id.to_string(), n)),
        }
        self.gems.retain(|(_, c)| *c > 0);
    }

    fn take_gems(&mut self, id: &str, n: u32) -> bool {
        if self.gem_count(id) < n {
            return false;
        }
        self.add_gems(id, 0);
        if let Some((_, c)) = self.gems.iter_mut().find(|(g, _)| g == id) {
            *c -= n;
        }
        self.gems.retain(|(_, c)| *c > 0);
        true
    }

    /// Jeweler: combine gems by a data recipe.
    pub fn combine_gems(&mut self, recipe: &GemRecipe) -> Result<(), &'static str> {
        if self.gold < recipe.gold {
            return Err("金币不足");
        }
        if self.materials.deaths_breath < recipe.breath_cost {
            return Err("材料不足");
        }
        if !self.take_gems(&recipe.from, recipe.count) {
            return Err("宝石不足");
        }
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
        let types: Vec<i32> = templates
            .iter()
            .find(|t| t.id == item.template_id)
            .map(|t| t.type_hashes.clone())
            .unwrap_or_default();
        let best = gems
            .iter()
            .filter(|g| self.gem_count(&g.id) > 0)
            .filter_map(|g| {
                let e = g.effects.iter().find(|(t, _, _)| types.contains(t))?;
                Some((g, *e))
            })
            .max_by_key(|(g, _)| g.item_level);
        let Some((gem, (_, kind, value))) = best else {
            return Err("没有适合的宝石");
        };
        let (id, name) = (gem.id.clone(), gem.name.clone());
        self.take_gems(&id, 1);
        if let Some(Some(it)) = self.equipped.get_mut(slot as usize) {
            it.gems.push(id);
            it.affixes.push(ItemAffix { kind, value });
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
        if recipe.gem_cost.iter().any(|(g, n)| self.gem_count(g) < *n) {
            return Err("宝石不足");
        }
        if self.is_bag_full() {
            return Err("背包已满");
        }
        self.gold -= recipe.gold_cost;
        self.materials.reusable_parts -= recipe.parts_cost;
        self.materials.arcane_dust -= recipe.dust_cost;
        self.materials.veiled_crystal -= recipe.crystal_cost;
        self.materials.forgotten_soul -= recipe.soul_cost;
        self.materials.deaths_breath -= recipe.breath_cost;
        for (g, n) in &recipe.gem_cost {
            self.take_gems(g, *n);
        }
        let uid = self.alloc_uid();
        // The recipe's own item when packed, else any item of its slot.
        let own: Vec<ItemTemplate> = templates
            .iter()
            .filter(|t| t.id == recipe.result)
            .cloned()
            .collect();
        let pool = if own.is_empty() { templates } else { &own[..] };
        let mut item = roll_item_for_slot(
            rng,
            uid,
            hero_level.max(recipe.level as u32),
            recipe.slot,
            recipe.rarity,
            pool,
            affixes,
        );
        for id in recipe.fixed_affixes.iter().rev() {
            if let Some(a) = affixes.iter().find(|a| &a.id == id) {
                item.affixes.retain(|x| x.kind != a.kind);
                let v = a.min + (a.max - a.min) * next_rand_f32(rng);
                item.affixes.insert(
                    0,
                    ItemAffix {
                        kind: a.kind,
                        value: if a.kind.is_percent() {
                            v
                        } else {
                            v.round().max(1.0)
                        },
                    },
                );
            }
        }
        self.bag.push(item.clone());
        Ok(item)
    }
}

pub const fn salvage_yield(rarity: ItemRarity) -> CraftingMaterials {
    match rarity {
        ItemRarity::Common => CraftingMaterials {
            reusable_parts: 2,
            arcane_dust: 0,
            veiled_crystal: 0,
            forgotten_soul: 0,
            deaths_breath: 0,
        },
        ItemRarity::Magic => CraftingMaterials {
            reusable_parts: 1,
            arcane_dust: 1,
            veiled_crystal: 0,
            forgotten_soul: 0,
            deaths_breath: 0,
        },
        ItemRarity::Rare => CraftingMaterials {
            reusable_parts: 1,
            arcane_dust: 1,
            veiled_crystal: 1,
            forgotten_soul: 0,
            deaths_breath: 0,
        },
        ItemRarity::Set | ItemRarity::Legendary => CraftingMaterials {
            reusable_parts: 0,
            arcane_dust: 0,
            veiled_crystal: 1,
            forgotten_soul: 1,
            deaths_breath: 0,
        },
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DerivedStats {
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
    pub block_chance: f32,
    pub damage_reduction: f32,
    pub cooldown_reduction: f32,
    pub pickup_radius: f32,
    pub resource_bonus: f32,
    /// Percent chance on hit to stun / slow the target.
    pub hit_effect: f32,
    /// Chance (0..1) per hit to unleash a legendary power burst.
    pub proc_chance: f32,
}

impl DerivedStats {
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
            aps: 1.3,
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
        let mut bonus_dmg = 0.0f32;

        for item in inv.equipped.iter().flatten() {
            if item.slot == EquipSlot::Weapon {
                if item.dmg_max > 0.0 {
                    // Blend real weapon damage smoothly over the hero's base combat curve.
                    s.damage_min = (18.0 + (lv - 1.0) * 3.0 + item.dmg_min * 1.8).max(s.damage_min);
                    s.damage_max = (26.0 + (lv - 1.0) * 4.0 + item.dmg_max * 1.9).max(s.damage_max);
                }
                if item.aps > 0.5 {
                    s.aps = item.aps.clamp(0.8, 2.2);
                }
                if item.app_sno > 0 {
                    s.weapon_app_sno = item.app_sno;
                }
            }
            s.armor += item.armor * 0.18;
            for af in &item.affixes {
                match af.kind {
                    AffixKind::Strength => s.strength += af.value,
                    AffixKind::Dexterity => s.dexterity += af.value,
                    AffixKind::Intelligence => s.intelligence += af.value,
                    AffixKind::Vitality => s.vitality += af.value,
                    AffixKind::BonusDamage => bonus_dmg += af.value,
                    AffixKind::BonusArmor => s.armor += af.value * 0.25,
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
                    AffixKind::MinDamage => s.damage_min += af.value,
                    AffixKind::MaxDamage => s.damage_max += af.value,
                    AffixKind::ElementalDamage => bonus_dmg += af.value,
                    AffixKind::DamagePct
                    | AffixKind::SkillDamagePct
                    | AffixKind::ElementalDamagePct
                    | AffixKind::AreaDamagePct => dmg_pct += af.value,
                    AffixKind::AttackSpeedPct => aps_pct += af.value,
                    AffixKind::LifeRegen => s.life_regen += af.value,
                    AffixKind::LifeStealPct => s.life_steal += af.value,
                    AffixKind::LifeOnKill => s.life_on_hit += af.value * 0.3,
                    AffixKind::Thorns => s.thorns += af.value,
                    AffixKind::SingleResist => s.all_resist += af.value * 0.25,
                    AffixKind::BlockChancePct => s.block_chance += af.value,
                    AffixKind::DamageReductionPct | AffixKind::CcReductionPct => {
                        s.damage_reduction += af.value
                    }
                    AffixKind::GoldFindPct => s.gold_find += af.value,
                    AffixKind::MagicFindPct => s.magic_find += af.value,
                    AffixKind::ExperiencePct => s.exp_bonus += af.value,
                    AffixKind::HealthGlobeBonus => s.life_regen += af.value * 0.05,
                    AffixKind::PickupRadius => s.pickup_radius += af.value,
                    AffixKind::Sockets => {}
                    AffixKind::CooldownReductionPct => s.cooldown_reduction += af.value,
                    AffixKind::ResourceMax
                    | AffixKind::ResourceRegen
                    | AffixKind::ResourceOnHit
                    | AffixKind::ResourceCostReductionPct => s.resource_bonus += af.value,
                    AffixKind::HitEffectPct => s.hit_effect += af.value,
                    AffixKind::LevelReqReduce | AffixKind::Indestructible => {}
                    AffixKind::ProcPower => s.proc_chance += 0.05,
                }
            }
        }

        s.armor += (s.strength - base[0]).max(0.0) * 0.15 + (s.dexterity - base[1]).max(0.0) * 0.10;
        let primary_val = match primary_attr_idx {
            0 => (s.strength - base[0]).max(0.0),
            1 => (s.dexterity - base[1]).max(0.0),
            _ => (s.intelligence - base[2]).max(0.0),
        };
        let primary_mult = 1.0 + primary_val * 0.015;
        let pct_mult = 1.0 + dmg_pct.clamp(0.0, 300.0) * 0.01;
        s.damage_min = (s.damage_min + bonus_dmg) * primary_mult * pct_mult;
        s.damage_max = (s.damage_max + bonus_dmg).max(s.damage_min) * primary_mult * pct_mult;
        s.aps *= 1.0 + aps_pct.clamp(0.0, 60.0) * 0.01;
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
        let block = (self.block_chance * 0.01).clamp(0.0, 0.75) * 0.5;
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
    let cur = DerivedStats::compute_for_class(
        level,
        inv,
        default_weapon_app_sno,
        primary_attr_idx,
        base,
        growth,
    );
    let mut sim = inv.clone();
    sim.equipped[candidate.slot as usize] = Some(candidate.clone());
    let next = DerivedStats::compute_for_class(
        level,
        &sim,
        default_weapon_app_sno,
        primary_attr_idx,
        base,
        growth,
    );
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

pub fn roll_vendor_stock(
    rng: &mut u64,
    hero_level: u32,
    templates: &[ItemTemplate],
    affixes: &[AffixDef],
) -> Vec<ItemInstance> {
    let slots = [
        EquipSlot::Weapon,
        EquipSlot::Weapon,
        EquipSlot::Helm,
        EquipSlot::Chest,
        EquipSlot::Gloves,
        EquipSlot::Boots,
        EquipSlot::Belt,
        EquipSlot::Ring1,
    ];
    slots
        .iter()
        .enumerate()
        .map(|(i, &slot)| {
            let r = next_rand_f32(rng);
            let rarity = if (i == 1 && r > 0.45) || r > 0.78 {
                ItemRarity::Rare
            } else {
                ItemRarity::Magic
            };
            roll_item_for_slot(
                rng,
                10_000 + i as u64,
                hero_level,
                slot,
                rarity,
                templates,
                affixes,
            )
        })
        .collect()
}

pub fn roll_rarity(rng: &mut u64, is_elite: bool) -> ItemRarity {
    let r = next_rand_f32(rng);
    if is_elite {
        if r < 0.22 {
            ItemRarity::Legendary
        } else if r < 0.30 {
            ItemRarity::Set
        } else if r < 0.72 {
            ItemRarity::Rare
        } else {
            ItemRarity::Magic
        }
    } else if r < 0.05 {
        ItemRarity::Legendary
    } else if r < 0.07 {
        ItemRarity::Set
    } else if r < 0.28 {
        ItemRarity::Rare
    } else if r < 0.68 {
        ItemRarity::Magic
    } else {
        ItemRarity::Common
    }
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

/// Roll `count` data affixes that fit item level `ilvl` and the item's types, one per group.
pub fn roll_data_affixes(
    rng: &mut u64,
    rarity: ItemRarity,
    ilvl: u16,
    type_hashes: &[i32],
    pool: &[AffixDef],
    count: usize,
    out: &mut Vec<ItemAffix>,
) {
    let legendary = matches!(rarity, ItemRarity::Legendary | ItemRarity::Set);
    let pool: Vec<AffixDef> = pool
        .iter()
        .filter(|a| legendary || !a.legendary_only)
        .cloned()
        .collect();
    let pool = &pool[..];
    let fits = |a: &AffixDef| {
        a.ilvl_min <= ilvl
            && ilvl <= a.ilvl_max.max(a.ilvl_min)
            && (a.item_types.is_empty()
                || type_hashes.is_empty()
                || a.item_types.iter().any(|t| type_hashes.contains(t)))
    };
    let mut candidates: Vec<&AffixDef> = pool.iter().filter(|a| fits(a)).collect();
    if candidates.is_empty() {
        // Nothing at this exact level: the closest level band below.
        let best = pool
            .iter()
            .filter(|a| a.ilvl_min <= ilvl)
            .map(|a| a.ilvl_min)
            .max();
        candidates = pool
            .iter()
            .filter(|a| Some(a.ilvl_min) == best)
            .filter(|a| {
                a.item_types.is_empty()
                    || type_hashes.is_empty()
                    || a.item_types.iter().any(|t| type_hashes.contains(t))
            })
            .collect();
    }
    let mut groups: Vec<i32> = Vec::new();
    for _ in 0..count {
        let open: Vec<&&AffixDef> = candidates
            .iter()
            .filter(|a| !groups.contains(&a.group))
            .collect();
        if open.is_empty() {
            break;
        }
        let a = open[(next_rand_u64(rng) as usize) % open.len()];
        groups.push(a.group);
        let v = a.min + (a.max - a.min) * next_rand_f32(rng);
        let value = if a.kind.is_percent() { v } else { v.round() };
        out.push(ItemAffix {
            kind: a.kind,
            value: value.max(if a.kind.is_percent() { 0.1 } else { 1.0 }),
        });
    }
}

pub fn roll_item_for_slot(
    rng: &mut u64,
    uid: u64,
    hero_level: u32,
    slot: EquipSlot,
    rarity: ItemRarity,
    templates: &[ItemTemplate],
    affix_pool: &[AffixDef],
) -> ItemInstance {
    let mut candidates: Vec<&ItemTemplate> = templates
        .iter()
        .filter(|t| t.slot == slot || (slot == EquipSlot::Ring2 && t.slot == EquipSlot::Ring1))
        .collect();
    if candidates.iter().any(|t| t.usable) {
        candidates.retain(|t| t.usable);
    }
    let lv = hero_level.clamp(1, 70) as i32;
    let chosen = if !candidates.is_empty() {
        // Prefer templates near hero level, biased toward matching rarity hint for legendaries.
        // Items of the hero's level band (never far above it); the rarity's own
        // templates (legendary / set) first when any fit.
        let near: Vec<&ItemTemplate> = candidates
            .iter()
            .copied()
            .filter(|t| t.item_level as i32 <= lv + 3 && t.item_level as i32 >= lv - 14)
            .collect();
        let near = if near.is_empty() {
            let lowest = candidates.iter().map(|t| t.item_level).min().unwrap_or(1);
            candidates
                .iter()
                .copied()
                .filter(|t| t.item_level == lowest)
                .collect()
        } else {
            near
        };
        let own: Vec<&ItemTemplate> = near
            .iter()
            .copied()
            .filter(|t| t.rarity_hint == rarity)
            .collect();
        let generic: Vec<&ItemTemplate> = near
            .iter()
            .copied()
            .filter(|t| (t.rarity_hint as u8) < (ItemRarity::Set as u8))
            .collect();
        let pool = if matches!(rarity, ItemRarity::Legendary | ItemRarity::Set) && !own.is_empty() {
            &own
        } else if !generic.is_empty() {
            &generic
        } else {
            &near
        };
        let idx = (next_rand_u64(rng) as usize) % pool.len();
        Some(pool[idx])
    } else {
        None
    };

    let mult = rarity.stat_mult() * (0.9 + next_rand_f32(rng) * 0.22);
    let (template_id, name, app_sno, mut dmg_min, mut dmg_max, aps, mut armor, base_gold) =
        if let Some(t) = chosen {
            (
                t.id.clone(),
                t.name.clone(),
                t.app_sno,
                t.dmg_min,
                t.dmg_max.max(t.dmg_min),
                if t.aps > 0.0 { t.aps } else { 1.3 },
                t.armor,
                t.base_gold.clamp(25, 220 + (lv as u32) * 80),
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

    // Scale gently toward hero level when a template's natural ilvl is much lower.
    if slot == EquipSlot::Weapon {
        let floor_min = (4.0 + (lv - 1) as f32 * 2.4) * mult;
        dmg_min = (dmg_min * mult).max(floor_min);
        dmg_max = (dmg_max * mult).max(dmg_min * 1.35 + 2.0);
    } else if !matches!(
        slot,
        EquipSlot::Ring1 | EquipSlot::Ring2 | EquipSlot::Amulet
    ) {
        let floor_arm = (14.0 + (lv - 1) as f32 * 5.0) * mult;
        armor = (armor * mult).max(floor_arm);
    }

    let n_affixes = rarity.affix_count();
    let mut affixes = Vec::with_capacity(n_affixes);
    let type_hashes: &[i32] = chosen.map_or(&[], |t| t.type_hashes.as_slice());
    if !affix_pool.is_empty() {
        roll_data_affixes(
            rng,
            rarity,
            lv as u16,
            type_hashes,
            affix_pool,
            n_affixes,
            &mut affixes,
        );
    }
    let mut used_mask = 0u64;
    for _ in 0..n_affixes.saturating_sub(affixes.len()) * usize::from(affix_pool.is_empty()) {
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
        affixes.push(ItemAffix { kind, value: val });
    }

    let sell_value = ((base_gold as f32) * (0.25 + (rarity as u8 as f32) * 0.35)).round() as u32;
    ItemInstance {
        uid,
        template_id,
        name,
        slot,
        rarity,
        item_level: lv as u16,
        req_level: 1,
        app_sno,
        dmg_min: round2(dmg_min),
        dmg_max: round2(dmg_max),
        aps: round2(aps),
        armor: round2(armor),
        affixes: affixes
            .into_iter()
            .map(|a| ItemAffix {
                kind: a.kind,
                value: round2(a.value),
            })
            .collect(),
        sell_value: sell_value.max(8),
        gems: Vec::new(),
    }
}

#[inline]
fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

pub fn roll_random_drop_slot(rng: &mut u64) -> EquipSlot {
    // Bias slightly toward visible weapons & primary armor in the early loop.
    let pool = [
        EquipSlot::Weapon,
        EquipSlot::Weapon,
        EquipSlot::Weapon,
        EquipSlot::Helm,
        EquipSlot::Chest,
        EquipSlot::Shoulders,
        EquipSlot::Gloves,
        EquipSlot::Bracers,
        EquipSlot::Belt,
        EquipSlot::Boots,
        EquipSlot::Legs,
        EquipSlot::Ring1,
        EquipSlot::Amulet,
    ];
    pool[(next_rand_u64(rng) as usize) % pool.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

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
            type_hashes: Vec::new(),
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
            min: 5.0,
            max: 7.0,
            ilvl_min: 1,
            ilvl_max: 10,
            group: 1,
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
            artisan: 0,
            level: 1,
            result: "Sword_1H_001".into(),
            fixed_affixes: vec!["Str 1".into()],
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
                    kind: AffixKind::Strength,
                    value: 22.0,
                },
                ItemAffix {
                    kind: AffixKind::Vitality,
                    value: 18.0,
                },
                ItemAffix {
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
}
