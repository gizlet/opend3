//! Deterministic, graphics-free loot drops, equipment, inventory, derived stats,
//! blacksmith salvaging/crafting, and merchant trading shared by offline play and `opend3-server`.

pub const BACKPACK_CAPACITY: usize = 24;
pub const EQUIP_SLOT_COUNT: usize = 12;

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
}

impl AffixKind {
    pub const ALL: [Self; 12] = [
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
        }
    }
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
}

pub fn default_craft_recipes() -> Vec<CraftRecipe> {
    vec![
        CraftRecipe {
            id: "craft_magic_weapon".into(),
            name: "精钢战斧 (魔法)".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Magic,
            gold_cost: 60,
            parts_cost: 2,
            dust_cost: 0,
            crystal_cost: 0,
        },
        CraftRecipe {
            id: "craft_rare_weapon".into(),
            name: "战神利斧 (稀有)".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Rare,
            gold_cost: 180,
            parts_cost: 2,
            dust_cost: 2,
            crystal_cost: 0,
        },
        CraftRecipe {
            id: "craft_rare_chest".into(),
            name: "铁卫胸甲 (稀有)".into(),
            slot: EquipSlot::Chest,
            rarity: ItemRarity::Rare,
            gold_cost: 150,
            parts_cost: 2,
            dust_cost: 2,
            crystal_cost: 0,
        },
        CraftRecipe {
            id: "craft_rare_helm".into(),
            name: "铁卫头盔 (稀有)".into(),
            slot: EquipSlot::Helm,
            rarity: ItemRarity::Rare,
            gold_cost: 120,
            parts_cost: 2,
            dust_cost: 1,
            crystal_cost: 0,
        },
        CraftRecipe {
            id: "craft_legendary_weapon".into(),
            name: "远古秘铸战斧 (传奇)".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Legendary,
            gold_cost: 500,
            parts_cost: 4,
            dust_cost: 3,
            crystal_cost: 2,
        },
    ]
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub equipped: Vec<Option<ItemInstance>>,
    pub bag: Vec<ItemInstance>,
    pub gold: u32,
    pub materials: CraftingMaterials,
    pub next_uid: u64,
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
            },
            next_uid: 1,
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

    pub fn craft(
        &mut self,
        recipe: &CraftRecipe,
        hero_level: u32,
        templates: &[ItemTemplate],
        rng: &mut u64,
    ) -> Result<ItemInstance, &'static str> {
        if self.gold < recipe.gold_cost {
            return Err("金币不足");
        }
        if self.materials.reusable_parts < recipe.parts_cost
            || self.materials.arcane_dust < recipe.dust_cost
            || self.materials.veiled_crystal < recipe.crystal_cost
        {
            return Err("材料不足");
        }
        if self.is_bag_full() {
            return Err("背包已满");
        }
        self.gold -= recipe.gold_cost;
        self.materials.reusable_parts -= recipe.parts_cost;
        self.materials.arcane_dust -= recipe.dust_cost;
        self.materials.veiled_crystal -= recipe.crystal_cost;
        let uid = self.alloc_uid();
        let item = roll_item_for_slot(rng, uid, hero_level, recipe.slot, recipe.rarity, templates);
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
        },
        ItemRarity::Magic => CraftingMaterials {
            reusable_parts: 1,
            arcane_dust: 1,
            veiled_crystal: 0,
            forgotten_soul: 0,
        },
        ItemRarity::Rare => CraftingMaterials {
            reusable_parts: 1,
            arcane_dust: 1,
            veiled_crystal: 1,
            forgotten_soul: 0,
        },
        ItemRarity::Set | ItemRarity::Legendary => CraftingMaterials {
            reusable_parts: 0,
            arcane_dust: 0,
            veiled_crystal: 1,
            forgotten_soul: 1,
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
        };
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
        s.damage_min = (s.damage_min + bonus_dmg) * primary_mult;
        s.damage_max = (s.damage_max + bonus_dmg) * primary_mult;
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
        let mitig = ((1.0 - armor_dr) * (1.0 - res_dr)).max(0.10);
        self.max_hp / mitig
    }

    /// Diablo III sheet Recovery (effective healing per second from Life on Hit + base regen).
    pub fn recovery(&self) -> f32 {
        let base_regen = self.max_hp * 0.015;
        let loh_hps = self.life_on_hit * self.aps * 1.4;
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
            roll_item_for_slot(rng, 10_000 + i as u64, hero_level, slot, rarity, templates)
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

pub fn roll_item_for_slot(
    rng: &mut u64,
    uid: u64,
    hero_level: u32,
    slot: EquipSlot,
    rarity: ItemRarity,
    templates: &[ItemTemplate],
) -> ItemInstance {
    let candidates: Vec<&ItemTemplate> = templates
        .iter()
        .filter(|t| t.slot == slot || (slot == EquipSlot::Ring2 && t.slot == EquipSlot::Ring1))
        .collect();
    let lv = hero_level.clamp(1, 70) as i32;
    let chosen = if !candidates.is_empty() {
        // Prefer templates near hero level, biased toward matching rarity hint for legendaries.
        let near: Vec<&ItemTemplate> = candidates
            .iter()
            .copied()
            .filter(|t| (t.item_level as i32 - lv).abs() <= 14 || t.rarity_hint == rarity)
            .collect();
        let pool = if near.is_empty() { &candidates } else { &near };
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
    let mut used_mask = 0u16;
    for _ in 0..n_affixes {
        let mut kind = AffixKind::ALL[(next_rand_u64(rng) as usize) % AffixKind::ALL.len()];
        for _ in 0..12 {
            if (used_mask & (1u16 << (kind as u8))) == 0 {
                break;
            }
            kind = AffixKind::ALL[((kind as usize) + 1) % AffixKind::ALL.len()];
        }
        used_mask |= 1u16 << (kind as u8);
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
        }];
        let before = DerivedStats::compute(1, &inv, 12704);
        let item = roll_item_for_slot(
            &mut rng,
            0,
            1,
            EquipSlot::Weapon,
            ItemRarity::Rare,
            &templates,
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
        );
        inv.add_to_bag(trash);
        let (n, gain) = inv.salvage_all_common_magic();
        assert_eq!(n, 1);
        assert_eq!(gain.arcane_dust, 1);

        inv.gold = 300;
        let recipes = default_craft_recipes();
        let crafted = inv.craft(&recipes[1], 2, &templates, &mut rng).unwrap();
        assert_eq!(crafted.rarity, ItemRarity::Rare);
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
