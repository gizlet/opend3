//! Build the supported subset of the client economy. Coverage records missing
//! references, unrepresentable effects and campaign exclusions separately.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use opend3_formats::casc::CascArchive;
use opend3_formats::gamebalance::{
    gbid_hash, AffixRow, AffixSpec, GameBalance, GameBalanceTable, ItemRow, ItemTypeRow,
    RecipeRecord, RecipeRow, SetBonusRow, SocketedEffectRow,
};
use opend3_formats::skillkit::SkillKit;
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;
use opend3_sim::items::{
    AffixKind, AffixModifier, EquipSlot, ItemRarity, RangedKind, SetCatalog, SetTier,
};
use opend3_sim::skills::{synthesize_skill_spec, HeroClass, SkillEffect, SkillSpec};

use super::coverage::Category;
use super::graph::AreaGraph;
use super::story::{actor_id, StoryActor};
use super::{AreaLayoutKind, DataModel};
use crate::catalog::npc_role;

/// `StringList` with localized item names keyed by lower-case item name.
pub const ITEMS_STRINGLIST_SNO: i32 = 52008;

/// Artisans whose recipes the data ships.
pub mod artisan {
    pub const BLACKSMITH: u8 = 0;
    pub const JEWELER: u8 = 1;
    pub const MYSTIC: u8 = 2;
}

/// Compatibility lookup for scalar and physical effects. Use `kind_for`
/// with the actual parameter when decoding a record.
pub fn attribute_kind(attr: i32) -> Option<AffixKind> {
    match attr {
        212 | 214 | 215 | 229 | 230 | 237..=240 | 339 => AffixModifier::kind_for(attr, 0),
        _ => AffixModifier::kind_for(attr, -1),
    }
}

#[derive(Clone, Debug)]
pub struct ItemData {
    pub id: String,
    pub name: String,
    pub actor_sno: i32,
    /// Equip slot code (`opend3_sim::items::EquipSlot`).
    pub slot: u8,
    /// `0` common, `3` set, `4` legendary.
    pub rarity_hint: u8,
    pub item_level: u16,
    pub req_level: u16,
    pub base_gold: u32,
    pub dmg_min: f32,
    pub dmg_max: f32,
    pub aps: f32,
    pub armor: f32,
    pub armor_delta: f32,
    /// Item type GBID and its ancestors.
    pub type_hashes: Vec<i32>,
    /// Complete supported attribute block embedded in the item itself.
    pub intrinsic: Vec<AffixModifier>,
    /// Whether the current hero stance supports this weapon appearance.
    pub weapon_visual: bool,
    /// Equipment stats can be used independently of the appearance.
    pub usable: bool,
}

pub type AffixData = opend3_sim::items::AffixDef;

#[derive(Clone, Debug)]
pub struct RecipeData {
    pub id: String,
    pub name: String,
    pub artisan: u8,
    pub slot: u8,
    pub rarity: u8,
    pub level: u16,
    pub gold: u32,
    /// Reusable parts, arcane dust, veiled crystal, forgotten soul, death's breath.
    pub materials: [u32; 5],
    /// Gems consumed: `(gem id, count)`.
    pub gems: Vec<(String, u32)>,
    /// Equipment consumed by exact template ID and count.
    pub equipment: Vec<(String, u32)>,
    pub result: String,
    pub fixed_affixes: Vec<String>,
    pub random_affixes: u32,
}

#[derive(Clone, Debug)]
pub struct GemData {
    pub id: String,
    pub name: String,
    pub item_level: u16,
    /// `(item type GBID, effect, value)`.
    pub effects: Vec<(i32, AffixKind, f32)>,
}

#[derive(Clone, Debug)]
pub struct GemRecipeData {
    pub level: u16,
    pub id: String,
    pub from: String,
    pub count: u32,
    pub gold: u32,
    pub to: String,
    /// Death's breath consumed.
    pub breath: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Economy {
    pub items: Vec<ItemData>,
    pub sets: SetCatalog,
    /// Identical cast inputs are used for modifier eligibility and gameplay.
    pub cast_inputs: super::casts::CastTable,
    pub runes: super::runes::RuneData,
    pub hits: super::hits::HitTable,
    pub primary: super::primary::Table,
    pub groups: super::affix_groups::GroupData,
    pub passives: super::passives::Rules,
    pub passive_targets: super::passives::Targets,
    pub passive_extras: super::passives::Extras,
    pub healing_curve: Option<opend3_sim::passives::HealingCurve>,
    pub discipline: Option<opend3_sim::combat::Discipline>,
    pub affixes: Vec<AffixData>,
    pub recipes: Vec<RecipeData>,
    pub gems: Vec<GemData>,
    pub gem_recipes: Vec<GemRecipeData>,
    pub coverage: Vec<Category>,
}

/// Prefix of coverage categories that list data outside the story campaign (followers,
/// adventure-mode reagents, secret levels); reported, not counted.
pub const EXCLUDED_PREFIX: &str = "excluded_";

pub(super) fn is_junk(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [
        "test",
        "pvp",
        "bad data",
        "debug",
        "placeholder",
        "promo",
        "console",
        "beta",
        "arttest",
    ]
    .iter()
    .any(|w| low.contains(w))
}

// Some numbered equipment rows have a localized test label and a test actor.
// An actor can be shared, so its name alone cannot invalidate the item.
fn test_equipment_label(actor: Option<&str>, label: &str) -> bool {
    actor.is_some_and(|name| name.split('_').any(|s| s.eq_ignore_ascii_case("test")))
        && (label.contains("测试") || label.to_ascii_lowercase().contains("test"))
}

/// The client slot codes differ from the simulation's stable save codes.
/// Both one- and two-handed weapons list main hand (4), often after offhand (3).
fn equip_slot(types: &HashMap<i32, ItemTypeRow>, hash: i32) -> Option<u8> {
    use EquipSlot as S;
    for hash in type_chain(types, hash) {
        let row = types.get(&hash)?;
        if row.equip_slots.contains(&4) {
            return Some(S::Weapon as u8);
        }
        for code in row.equip_slots {
            let slot = match code {
                1 => S::Helm,
                2 => S::Chest,
                3 => S::Offhand,
                5 => S::Gloves,
                6 => S::Belt,
                7 => S::Boots,
                8 => S::Shoulders,
                9 => S::Legs,
                10 => S::Bracers,
                11 | 12 => S::Ring1,
                13 => S::Amulet,
                _ => continue,
            };
            return Some(slot as u8);
        }
    }
    None
}

fn type_chain(types: &HashMap<i32, ItemTypeRow>, mut hash: i32) -> Vec<i32> {
    let mut out = Vec::new();
    while hash != -1 && !out.contains(&hash) {
        out.push(hash);
        let Some(row) = types.get(&hash) else { break };
        hash = row.parent_hash;
    }
    out
}

fn one_hand_melee(types: &HashMap<i32, ItemTypeRow>, hash: i32) -> bool {
    type_chain(types, hash)
        .into_iter()
        .filter_map(|h| types.get(&h))
        .any(|r| {
            matches!(
                r.name.as_str(),
                "Axe"
                    | "Sword"
                    | "Mace"
                    | "Dagger"
                    | "MightyWeapon1H"
                    | "Flail1H"
                    | "Spear"
                    | "CeremonialDagger"
                    | "FistWeapon"
                    | "Scythe1H"
            )
        })
}

/// Exact inventory currency IDs. Other reagents must never be silently substituted.
fn material_slot(name: &str) -> Option<usize> {
    [
        "Crafting_AssortedParts_01",
        "Crafting_Magic_01",
        "Crafting_Rare_01",
        "Crafting_Legendary_01",
        "Crafting_Looted_Reagent_01",
    ]
    .iter()
    .position(|id| name.eq_ignore_ascii_case(id))
}

fn outside_campaign(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("p2_actbountyreagent_")
        || name.starts_with("demonorgan_")
        || name.starts_with("cow_")
        || matches!(name.as_str(), "cowbell" | "a1_blackmushroom")
}

/// Pure, unconditional `attr 1293` ItemPassive multipliers whose exact target
/// skill(s) or element and percentage range are explicitly given by client text
/// (`ItemPassivePowerDescriptions`) and GameBalance `range`.
#[derive(Default)]
struct PurePowerTable {
    power_descs: HashMap<i32, String>,
    skills: HashMap<String, Option<i32>>,
}

impl PurePowerTable {
    fn load(
        arc: &CascArchive,
        active_skills: &HashMap<i32, SkillSpec>,
        power_strings: &HashMap<String, String>,
        zh_cn: bool,
    ) -> Self {
        if !zh_cn {
            return Self::default();
        }
        let descs: HashMap<String, String> = arc
            .find_sno(SnoGroup::StringList as i32, "ItemPassivePowerDescriptions")
            .and_then(|sno| arc.read_sno(sno).ok())
            .and_then(|b| StringList::parse(&b).ok())
            .map(|sl| {
                sl.entries
                    .into_iter()
                    .map(|e| (e.key.to_ascii_lowercase(), e.value))
                    .collect()
            })
            .unwrap_or_default();
        let mut power_descs = HashMap::new();
        for e in arc.all_in_group(SnoGroup::Power as i32) {
            if let Some(text) = descs.get(&e.name.to_ascii_lowercase()) {
                power_descs.insert(e.sno_id, text.clone());
            }
        }
        let mut skills: HashMap<String, Option<i32>> = HashMap::new();
        for (&sno, s) in active_skills {
            let name = arc
                .sno_name(sno)
                .and_then(|en| power_strings.get(&format!("{}_name", en.to_ascii_lowercase())))
                .map(String::as_str)
                .unwrap_or(s.name.as_str())
                .trim();
            if name.is_empty() {
                continue;
            }
            skills
                .entry(name.to_owned())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(sno));
        }
        Self {
            power_descs,
            skills,
        }
    }

    fn resolve_skill_list(
        &self,
        subject: &str,
        attribute: i32,
        kind: AffixKind,
        lo: f32,
        hi: f32,
        active_skills: &HashMap<i32, SkillSpec>,
    ) -> Option<Vec<AffixModifier>> {
        if subject.is_empty()
            || [
                "{",
                "}",
                "，",
                "；",
                "。",
                "并且",
                "同时",
                "而且",
                "但",
                "当",
                "每",
                "在",
                "对",
                "如果",
                "后",
                "分身",
                "武器伤害",
                "额外",
            ]
            .iter()
            .any(|bad| subject.contains(bad))
        {
            return None;
        }
        let mut names = Vec::new();
        for part in subject.split('、') {
            for sub in part.split("以及") {
                for item in sub.split('和') {
                    if item.is_empty() {
                        return None;
                    }
                    names.push(item);
                }
            }
        }
        let mut mods = Vec::with_capacity(names.len());
        let mut seen = HashSet::new();
        for name in names {
            let sno = (*self.skills.get(name)?)?;
            if !seen.insert(sno) {
                return None;
            }
            let m = AffixModifier {
                attribute,
                param: sno,
                kind,
                min: lo,
                max: hi,
            };
            if !m.is_valid() || !supports_modifier(&m, active_skills) {
                return None;
            }
            mods.push(m);
        }
        (!mods.is_empty()).then_some(mods)
    }

    fn resolve_text(
        &self,
        text: &str,
        power_sno: i32,
        min: f32,
        max: f32,
        active_skills: &HashMap<i32, SkillSpec>,
    ) -> Option<Vec<AffixModifier>> {
        if !min.is_finite() || !max.is_finite() || min <= 0. || min > max {
            return None;
        }
        let clean = text
            .replace("{c_magic}", "")
            .replace("{/c_magic}", "")
            .replace("{c_green}", "")
            .replace("{/c_green}", "")
            .replace("{c_gold}", "")
            .replace("{/c_gold}", "")
            .replace("{/c}", "")
            .replace([' ', '\t', '\r', '\n'], "");
        let body = clean.strip_suffix('。').unwrap_or(&clean);
        let lo = min * 100.;
        let hi = max * 100.;
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        // Global unconditional single-clause stat powers.
        match body {
            "造成的伤害提高[{VALUE1}*100]%" => {
                let m = AffixModifier {
                    attribute: 241,
                    param: -1,
                    kind: AffixKind::DamagePct,
                    min: lo,
                    max: hi,
                };
                return m.is_valid().then(|| vec![m]);
            }
            "受到的伤害降低[{VALUE1}*100]%" => {
                let m = AffixModifier {
                    attribute: 1293,
                    param: power_sno,
                    kind: AffixKind::DamageReductionPct,
                    min: lo,
                    max: hi,
                };
                return m.is_valid().then(|| vec![m]);
            }
            "对精英敌人造成的伤害提高[{VALUE1}*100]%" => {
                let m = AffixModifier {
                    attribute: 1134,
                    param: -1,
                    kind: AffixKind::EliteDamagePct,
                    min: lo,
                    max: hi,
                };
                return m.is_valid().then(|| vec![m]);
            }
            "受到的近战伤害降低[{VALUE1}*100]%" => {
                let m = AffixModifier {
                    attribute: 1129,
                    param: -1,
                    kind: AffixKind::MeleeReductionPct,
                    min: lo,
                    max: hi,
                };
                return m.is_valid().then(|| vec![m]);
            }
            "+{VALUE1}点全属性" => {
                let mods: Vec<AffixModifier> = [
                    (1208, AffixKind::Strength),
                    (1209, AffixKind::Dexterity),
                    (1210, AffixKind::Intelligence),
                    (1211, AffixKind::Vitality),
                ]
                .into_iter()
                .map(|(attribute, kind)| AffixModifier {
                    attribute,
                    param: -1,
                    kind,
                    min,
                    max,
                })
                .collect();
                return mods.iter().all(AffixModifier::is_valid).then_some(mods);
            }
            _ => {}
        }
        // Per-skill flat cooldown reduction in seconds (attr 1200).
        if let Some(rest) = body.strip_suffix("的冷却时间缩短{VALUE1}秒") {
            let subject = rest.strip_prefix("使").unwrap_or(rest);
            return self.resolve_skill_list(
                subject,
                1200,
                AffixKind::PowerCooldownReduction,
                min,
                max,
                active_skills,
            );
        }
        // Per-skill percentage cooldown reduction (attr 1201).
        if let Some(rest) = body
            .strip_suffix("的冷却时间缩短[{VALUE1}*100]%")
            .or_else(|| body.strip_suffix("的冷却时间减少[{VALUE1}*100]%"))
        {
            let subject = rest.strip_prefix("使").unwrap_or(rest);
            return self.resolve_skill_list(
                subject,
                1201,
                AffixKind::PowerCooldownPct,
                lo,
                hi,
                active_skills,
            );
        }
        // Per-skill percentage resource cost reduction (attr 1199).
        if let Some(rest) = body
            .strip_suffix("降低[{VALUE1}*100]%")
            .or_else(|| body.strip_suffix("减少[{VALUE1}*100]%"))
        {
            let res_suffixes = [
                "消耗的愤怒值",
                "消耗的怒气",
                "消耗的憎恨值",
                "消耗的法力值",
                "消耗的法力",
                "消耗的内力",
                "消耗的奥能",
                "消耗的精魂",
                "的愤怒值消耗",
                "的怒气消耗",
                "的憎恨值消耗",
                "的法力值消耗",
                "的法力消耗",
                "的内力消耗",
                "的奥能消耗",
                "的精魂消耗",
            ];
            for suf in res_suffixes {
                if let Some(subj) = rest.strip_suffix(suf) {
                    let subject = subj.strip_prefix("使").unwrap_or(subj);
                    return self.resolve_skill_list(
                        subject,
                        1199,
                        AffixKind::PowerResourcePct,
                        lo,
                        hi,
                        active_skills,
                    );
                }
            }
        }
        let subject = body
            .strip_suffix("造成的伤害提高[{VALUE1}*100]%")
            .or_else(|| body.strip_suffix("的伤害提高[{VALUE1}*100]%"))?;
        let subject = subject.strip_prefix("使").unwrap_or(subject);
        if let Some(elem) = subject.strip_suffix("技能") {
            let (param, kind) = match elem {
                "物理" => (0, AffixKind::PhysicalDamagePct),
                "火焰" => (1, AffixKind::FireDamagePct),
                "闪电" => (2, AffixKind::LightningDamagePct),
                "冰霜" => (3, AffixKind::ColdDamagePct),
                "毒性" => (4, AffixKind::PoisonDamagePct),
                "奥术" => (5, AffixKind::ArcaneDamagePct),
                "神圣" => (6, AffixKind::HolyDamagePct),
                _ => return None,
            };
            let m = AffixModifier {
                attribute: 244,
                param,
                kind,
                min: lo,
                max: hi,
            };
            return m.is_valid().then(|| vec![m]);
        }
        self.resolve_skill_list(
            subject,
            1196,
            AffixKind::PowerDamagePct,
            lo,
            hi,
            active_skills,
        )
    }

    fn expand(
        &self,
        spec: &AffixSpec,
        active_skills: &HashMap<i32, SkillSpec>,
    ) -> Option<Vec<AffixModifier>> {
        if spec.attribute != 1293 || spec.param <= 0 {
            return None;
        }
        let (min, max) = spec.range?;
        let text = self.power_descs.get(&spec.param)?;
        self.resolve_text(text, spec.param, min, max, active_skills)
    }
}

fn effect(spec: &AffixSpec) -> Option<AffixModifier> {
    let kind = AffixModifier::kind_for(spec.attribute, spec.param)?;
    modifier(spec, kind).filter(AffixModifier::is_valid)
}

fn set_effect(spec: &AffixSpec) -> Option<AffixModifier> {
    let kind = SetTier::kind_for(spec.attribute, spec.param)?;
    modifier(spec, kind)
}

fn modifier(spec: &AffixSpec, kind: AffixKind) -> Option<AffixModifier> {
    let (min, max) = spec.range?;
    let scale = if kind.is_percent() { 100.0 } else { 1.0 };
    let m = AffixModifier {
        attribute: spec.attribute,
        param: spec.param,
        kind,
        min: min * scale,
        max: max * scale,
    };
    Some(m)
}

// A single boolean that agrees with both the exact ItemType and its slot
// describes equipment identity. The type chain already carries this fact.
// Never drop an unrecognized or ambiguous input to rescue a partial row.
fn kind_marker(specs: &[AffixSpec], hash: i32, slot: u8) -> Result<Option<usize>, ()> {
    let mut found = None;
    for (i, s) in specs
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.attribute, 502 | 503 | 527))
    {
        let kind =
            RangedKind::from_item_type(hash, EquipSlot::from_u8(slot).ok_or(())?).ok_or(())?;
        if found.is_some()
            || s.attribute != kind.marker()
            || s.param != -1
            || s.range != Some((1., 1.))
        {
            return Err(());
        }
        found = Some(i);
    }
    Ok(found)
}

fn intrinsic_row(
    specs: &[AffixSpec],
    marker: Result<Option<usize>, ()>,
    slot: u8,
    skills: &HashMap<i32, SkillSpec>,
    pure: &PurePowerTable,
) -> Option<Vec<AffixModifier>> {
    let skip = marker.ok()?;
    let mut mods = Vec::new();
    for (i, s) in specs.iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        if let Some(m) = effect(s) {
            mods.push(m);
        } else {
            mods.extend(pure.expand(s, skills)?);
        }
    }
    (AffixModifier::is_valid_row(&mods)
        && (!mods[0].kind.is_shield() || slot == EquipSlot::Offhand as u8)
        && mods.iter().all(|m| supports_modifier(m, skills)))
    .then_some(mods)
}

#[cfg(test)]
fn affix_data(row: &AffixRow, legendary_hash: i32) -> Option<AffixData> {
    affix_data_with_pure(
        row,
        legendary_hash,
        &HashMap::new(),
        &PurePowerTable::default(),
    )
}

fn affix_data_with_pure(
    row: &AffixRow,
    legendary_hash: i32,
    skills: &HashMap<i32, SkillSpec>,
    pure: &PurePowerTable,
) -> Option<AffixData> {
    let mut modifiers = Vec::new();
    for spec in &row.specs {
        if let Some(m) = effect(spec) {
            modifiers.push(m);
        } else {
            modifiers.extend(pure.expand(spec, skills)?);
        }
    }
    with_modifiers(row, legendary_hash, modifiers)
}

fn with_modifiers(
    row: &AffixRow,
    legendary_hash: i32,
    modifiers: Vec<AffixModifier>,
) -> Option<AffixData> {
    if !AffixModifier::is_valid_row(&modifiers) || modifiers[0].kind.is_shield() {
        return None;
    }
    let AffixModifier { kind, min, max, .. } = *modifiers.first()?;
    let ilvl_min = u16::try_from(row.ilvl_min.max(0)).ok()?;
    let ilvl_max = u16::try_from(row.ilvl_max).ok()?;
    if ilvl_min > ilvl_max {
        return None;
    }
    Some(AffixData {
        id: row.name.clone(),
        modifiers,
        kind,
        min,
        max,
        ilvl_min,
        ilvl_max,
        group: row.group,
        family: row.family,
        item_types: row
            .item_types
            .iter()
            .copied()
            .filter(|&t| t != legendary_hash)
            .collect(),
        legendary_only: row.item_types.contains(&legendary_hash),
    })
}

#[derive(Default, Debug, PartialEq)]
struct Costs {
    materials: [u32; 5],
    gems: BTreeMap<String, u32>,
    equipment: BTreeMap<String, u32>,
}

fn recipe_costs<'a>(
    ingredients: &[(i32, u32)],
    names: &HashMap<i32, String>,
    gems: &HashMap<i32, String>,
    equipment_id: impl Fn(i32) -> Option<&'a str>,
) -> Option<Costs> {
    let mut costs = Costs::default();
    for &(hash, n) in ingredients {
        if n == 0 {
            return None;
        }
        let total = if let Some(id) = gems.get(&hash) {
            costs.gems.entry(id.clone()).or_default()
        } else if let Some(slot) = material_slot(names.get(&hash)?) {
            &mut costs.materials[slot]
        } else {
            let id = equipment_id(hash).filter(|id| !id.is_empty())?;
            costs.equipment.entry(id.to_owned()).or_default()
        };
        *total = total.checked_add(n)?;
    }
    Some(costs)
}

fn duplicate_ids(ids: impl Iterator<Item = i32>) -> HashSet<i32> {
    let mut seen = HashSet::new();
    ids.filter(|&id| !seen.insert(id)).collect()
}

// A target must be an active skill and its simulated component must consume
// this particular modifier. Keep unsupported targets out of item rolls.
fn supports_modifier(m: &AffixModifier, skills: &HashMap<i32, SkillSpec>) -> bool {
    if !m.kind.targets_power() {
        return true;
    }
    let Some(s) = skills.get(&m.param) else {
        return false;
    };
    match m.kind {
        AffixKind::PowerDamagePct | AffixKind::PowerCritPct => {
            !matches!(s.effect, SkillEffect::Buff { .. })
        }
        AffixKind::PowerResourceReduction | AffixKind::PowerResourcePct => {
            s.resource_per_sec > 0. || (0..=5).any(|r| s.cast_delta(r) < 0.)
        }
        AffixKind::PowerCooldownReduction | AffixKind::PowerCooldownPct => {
            !matches!(s.effect, SkillEffect::ChannelAoe { .. })
                && s.casts
                    .iter()
                    .any(|c| c.cooldown.unwrap_or(s.cooldown) > 0.28)
        }
        AffixKind::PowerDurationIncrease => matches!(
            s.effect,
            SkillEffect::GroundDot { .. } | SkillEffect::Summon { .. } | SkillEffect::Buff { .. }
        ),
        _ => false,
    }
}

/// Distinct members can occupy both ring slots, but there is only one
/// main hand. Duplicate weapon templates cannot make a dual-wield tier live.
pub(crate) fn piece_capacity(sets: &SetCatalog, id: i32) -> usize {
    let mut mask = 0u16;
    let mut rings = 0;
    for &(group, slot) in sets.members.values() {
        if group == id {
            if matches!(slot, EquipSlot::Ring1 | EquipSlot::Ring2) {
                rings += 1;
            } else {
                mask |= 1 << (slot as u8);
            }
        }
    }
    mask.count_ones() as usize + rings.min(2)
}

/// Resolve signed parent references after the complete item roster is known.
/// A set can have working lower tiers and a scripted higher tier.
fn compile_sets(
    rows: &[SetBonusRow],
    items: &mut [ItemData],
    set_for: impl Fn(&str) -> Option<i32>,
    skills: &HashMap<i32, SkillSpec>,
    pure: &PurePowerTable,
) -> (SetCatalog, [Category; 4]) {
    let mut sets = SetCatalog::default();
    let mut headers = HashSet::new();
    let mut header_cov = Category::new("set_headers");
    let mut member_cov = Category::new("set_item_links");
    let mut bonus_cov = Category::new("set_bonus_tiers");
    let mut inactive = Category::new("excluded_set_slots");
    let duplicates = duplicate_ids(rows.iter().map(|r| r.hash));
    let mut thresholds = HashMap::new();
    for r in rows {
        if r.parent == -1 {
            let valid = r.hash != -1
                && !r.name.is_empty()
                && !duplicates.contains(&r.hash)
                && r.pieces == 0
                && r.specs.is_empty();
            header_cov.add(valid, || format!("{} (invalid set header)", r.name));
            if valid {
                headers.insert(r.hash);
            }
        } else if r.pieces == 0 {
            inactive.add(false, || format!("{} (inactive threshold)", r.name));
        } else {
            *thresholds.entry((r.parent, r.pieces)).or_insert(0usize) += 1;
        }
    }
    for item in items {
        let Some(set_id) = set_for(&item.id).filter(|&id| id != -1) else {
            continue;
        };
        let slot = EquipSlot::from_u8(item.slot).filter(|_| headers.contains(&set_id));
        member_cov.add(slot.is_some(), || {
            format!("{} (unresolved set {set_id})", item.id)
        });
        if let Some(slot) = slot {
            sets.members.insert(item.id.clone(), (set_id, slot));
            item.rarity_hint = ItemRarity::Set as u8;
        }
    }
    for r in rows.iter().filter(|r| r.parent != -1 && r.pieces != 0) {
        let reason = if !headers.contains(&r.parent)
            || r.name.is_empty()
            || duplicates.contains(&r.hash)
        {
            "unresolved set reference"
        } else if thresholds[&(r.parent, r.pieces)] != 1 {
            "duplicate threshold"
        } else if !(2..=piece_capacity(&sets, r.parent) as i32).contains(&r.pieces) {
            "unavailable equipment slots"
        } else {
            let mut modifiers = Vec::new();
            let mut ok = true;
            for spec in &r.specs {
                if let Some(m) = set_effect(spec) {
                    modifiers.push(m);
                } else if let Some(expanded) = pure.expand(spec, skills) {
                    modifiers.extend(expanded);
                } else {
                    ok = false;
                    break;
                }
            }
            let tier = ok
                .then_some(SetTier {
                    pieces: r.pieces as u8,
                    modifiers,
                })
                .filter(|t| t.valid() && t.modifiers.iter().all(|m| supports_modifier(m, skills)));
            if let Some(tier) = tier {
                sets.tiers.entry(r.parent).or_default().push(tier);
                bonus_cov.add(true, String::new);
                continue;
            }
            "incomplete set effects"
        };
        bonus_cov.add(false, || format!("{} ({reason})", r.name));
    }
    for tiers in sets.tiers.values_mut() {
        tiers.sort_by_key(|t| t.pieces);
    }
    (sets, [header_cov, member_cov, bonus_cov, inactive])
}

/// Read the whole economy from data.
pub fn build_economy(arc: &CascArchive) -> Economy {
    build_economy_with_recipe_rules(arc, |_, _, _| {})
}

/// Optional observer of the exact rules emitted for each supported recipe.
/// The callback receives the exact recipe ID, level and additional random affix count.
pub fn build_economy_with_recipe_rules(
    arc: &CascArchive,
    mut record: impl FnMut(&str, u16, u32),
) -> Economy {
    let names = arc
        .read_sno(ITEMS_STRINGLIST_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default();
    let mut types: HashMap<i32, ItemTypeRow> = HashMap::new();
    let mut item_rows: Vec<(ItemRow, u8)> = Vec::new();
    let mut affix_rows: Vec<AffixRow> = Vec::new();
    let mut active_skills = HashMap::new();
    let mut generators = super::primary::Candidates::default();
    let mut discipline: Option<opend3_sim::combat::Discipline> = None;
    let mut seen_hunter = false;
    let mut active_refs = BTreeSet::new();
    let mut active_owners = BTreeMap::new();
    let mut passive_refs = BTreeMap::new();
    let mut runes = super::runes::RuneData::default();
    let rune_text = super::runes::attributes(arc);
    let power_strings = super::runes::texts(arc, crate::catalog::POWERS_STRINGLIST_SNO);
    let zh_cn = arc
        .active_locale()
        .is_some_and(|v| v.eq_ignore_ascii_case("zhCN"));
    let mut recipe_rows: Vec<(RecipeRow, u8)> = Vec::new();
    let mut socket_rows: Vec<SocketedEffectRow> = Vec::new();
    let mut excluded = Category::new("excluded_recipes");
    let mut excluded_items = Category::new("excluded_items");
    let mut excluded_affixes = Category::new("excluded_affixes");
    let mut tables = Category::new("balance_table_reads");
    let mut formula_tables = Vec::new();
    let mut set_rows = Vec::new();
    let mut entries = arc.all_in_group(SnoGroup::GameBalance as i32);
    entries.sort_by_key(|e| e.sno_id);
    for e in entries {
        let lower = e.name.to_ascii_lowercase();
        let gb = arc
            .read_sno_base(e.sno_id)
            .ok()
            .and_then(|buf| GameBalance::parse(&buf).ok());
        tables.add(gb.is_some(), || e.name.clone());
        let Some(gb) = gb else {
            continue;
        };
        match gb.table {
            GameBalanceTable::ItemTypes(rows) => {
                for r in rows {
                    types.insert(r.hash, r);
                }
            }
            GameBalanceTable::Items(rows) if is_junk(&lower) => {
                for row in rows {
                    excluded_items.add(false, || format!("{} (test table)", row.name));
                }
            }
            GameBalanceTable::Items(rows) => {
                let hint = if lower.contains("legendary") { 4 } else { 0 };
                item_rows.extend(rows.into_iter().map(|r| (r, hint)));
            }
            GameBalanceTable::Heroes(rows) => {
                for hero in rows {
                    let Some(cls) = HeroClass::from_str_loose(&hero.name) else {
                        continue;
                    };
                    let Ok(kit) = arc
                        .read_sno_base(hero.skillkit_sno)
                        .and_then(|raw| SkillKit::parse(&raw))
                    else {
                        continue;
                    };
                    if cls == HeroClass::DemonHunter {
                        if seen_hunter {
                            // Remove previous selectors together with their costs if
                            // a duplicate class row makes the resource limits ambiguous.
                            if let Some(old) = discipline.take() {
                                for id in old.powers {
                                    active_skills.remove(&id);
                                }
                            }
                        } else {
                            discipline =
                                hero.hunter_resources
                                    .map(|rules| opend3_sim::combat::Discipline {
                                        hatred_regen: rules.hatred_regen,
                                        base_max: rules.discipline_max,
                                        regen: rules.discipline_regen,
                                        powers: BTreeSet::new(),
                                    });
                        }
                        seen_hunter = true;
                    }
                    let valid_kit = kit.version
                        == opend3_formats::skillkit::EXPECTED_SKILLKIT_VERSION
                        && kit.sno_id == hero.skillkit_sno;
                    for passive in &kit.passives {
                        let owner = valid_kit.then_some(cls);
                        passive_refs
                            .entry(passive.power_sno)
                            .and_modify(|slot| *slot = None)
                            .or_insert(owner);
                    }
                    generators.observe(cls, &kit, hero.skillkit_sno);
                    let starters = cls.build_skills(&HashMap::new());
                    for a in kit.actives {
                        let owner = valid_kit.then_some(cls);
                        active_owners
                            .entry(a.power_sno)
                            .and_modify(|slot| *slot = None)
                            .or_insert(owner);
                        if !active_refs.insert(a.power_sno) {
                            // Conflicting class or category references cannot be
                            // represented by a single row keyed by Power SNO.
                            active_skills.remove(&a.power_sno);
                            runes.elements.remove(&a.power_sno);
                            runes.names.remove(&a.power_sno);
                            continue;
                        }
                        let Some(e) = arc
                            .toc_entry(a.power_sno)
                            .filter(|e| e.group == SnoGroup::Power as i32)
                        else {
                            continue;
                        };
                        let Ok(power) = arc
                            .read_sno_base(a.power_sno)
                            .and_then(|raw| opend3_formats::power::Power::parse(&raw))
                        else {
                            continue;
                        };
                        runes.add(&power, a.power_sno, &e.name, &rune_text);
                        let name = if power.name.is_empty() {
                            &e.name
                        } else {
                            &power.name
                        };
                        let mut spec = synthesize_skill_spec(
                            cls,
                            &starters,
                            a.power_sno,
                            a.category,
                            a.unlock_level.clamp(1, 70) as u8,
                            name,
                            "",
                            Default::default(),
                            String::new(),
                            Default::default(),
                        );
                        let key = format!("{}_desc", e.name.to_ascii_lowercase());
                        if power.sno_id == a.power_sno
                            && power.version == opend3_formats::power::EXPECTED_POWER_VERSION
                            && cls == HeroClass::DemonHunter
                            && a.category == 11
                            && power.secondary_resource == Some(true)
                            && !matches!(spec.effect, SkillEffect::ChannelAoe { .. })
                        {
                            if let Some(d) = &mut discipline {
                                d.powers.insert(a.power_sno);
                            }
                        }
                        if power.secondary_resource == Some(true)
                            && cls == HeroClass::DemonHunter
                            && discipline.is_none()
                        {
                            continue;
                        }
                        let description = power_strings.get(&key).map_or("", String::as_str);
                        spec.casts = super::casts::compile(&power, cls, &spec, description);
                        if zh_cn {
                            spec.hits = super::hits::compile(
                                &power,
                                &spec,
                                &e.name,
                                description,
                                &rune_text,
                            );
                        }
                        active_skills.insert(a.power_sno, spec);
                    }
                }
            }
            GameBalanceTable::PowerFormulaTables(rows) => formula_tables.push(rows),
            GameBalanceTable::SetItemBonuses(rows) => set_rows.extend(rows),
            GameBalanceTable::Affixes(rows) => affix_rows.extend(rows),
            GameBalanceTable::SocketedEffects(rows) => socket_rows.extend(rows),
            GameBalanceTable::Recipes(rows) => {
                let a = if lower.contains("jeweler") {
                    artisan::JEWELER
                } else if lower.contains("mystic") {
                    artisan::MYSTIC
                } else if lower.contains("blacksmith") {
                    artisan::BLACKSMITH
                } else {
                    for row in rows {
                        excluded.add(false, || format!("{} (other artisan)", row.name));
                    }
                    continue;
                };
                recipe_rows.extend(rows.into_iter().map(|r| (r, a)));
            }
            _ => {}
        }
    }

    // A second source would make the association ambiguous. Keep the
    // affected specs unresolved instead of choosing by file order.
    let healing_curve = if let [curves] = formula_tables.as_slice() {
        for (row, _) in &mut item_rows {
            row.resolve_curves(curves);
        }
        super::passives::extract_healing_curve(Some(curves))
    } else {
        None
    };
    // Items.
    let mut items_cov = Category::new("items");
    let mut items: Vec<ItemData> = Vec::new();
    let mut by_hash: HashMap<i32, usize> = HashMap::new();
    let mut item_names: HashMap<i32, String> = HashMap::new();
    // Localization is display-only. Distinct GBIDs may share the same label.
    let ambiguous_items = duplicate_ids(item_rows.iter().map(|(r, _)| r.hash));
    let base_rows: HashMap<i32, &ItemRow> = item_rows
        .iter()
        .filter(|(r, _)| !ambiguous_items.contains(&r.hash))
        .map(|(r, _)| (r.hash, r))
        .collect();
    let type_named = |hash: i32, word: &str| {
        type_chain(&types, hash)
            .iter()
            .any(|t| types.get(t).is_some_and(|r| r.name == word))
    };
    let mut item_types: HashMap<i32, i32> = HashMap::new();
    // Gems.
    let mut gems: Vec<GemData> = Vec::new();
    let mut gem_by_hash: HashMap<i32, String> = HashMap::new();
    let mut gem_cov = Category::new("gems");
    let mut socket_cov = Category::new("socket_effects");
    let all = gbid_hash("All");
    for (row, _) in &item_rows {
        if is_junk(&row.name) || !type_named(row.item_type_hash, "Gem") {
            continue;
        }
        let loc = names
            .get(&row.name.to_ascii_lowercase())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.contains('{'));
        let Some(loc) = loc.filter(|_| !ambiguous_items.contains(&row.hash)) else {
            gem_cov.add(false, || format!("{} (identity or localization)", row.name));
            continue;
        };
        let mut effects = Vec::new();
        let mut complete = true;
        let mut seen = HashSet::new();
        for e in socket_rows
            .iter()
            .filter(|e| e.gem == row.hash && e.spec.attribute >= 0)
        {
            let parsed = effect(&e.spec).filter(|m| {
                !m.kind.targets_power()
                    && AffixModifier::is_valid_row(std::slice::from_ref(m))
                    && m.min == m.max
                    && (e.item_type == all || types.contains_key(&e.item_type))
                    && seen.insert((e.item_type, m.kind))
            });
            socket_cov.add(parsed.is_some(), || {
                format!("{} (attr {})", row.name, e.spec.attribute)
            });
            if let Some(m) = parsed {
                effects.push((e.item_type, m.kind, m.min));
            } else {
                complete = false;
            }
        }
        gem_cov.add(complete && !effects.is_empty(), || row.name.clone());
        if !complete || effects.is_empty() {
            continue;
        }
        gem_by_hash.insert(row.hash, row.name.clone());
        gems.push(GemData {
            id: row.name.clone(),
            name: loc.to_string(),
            item_level: row.item_level.clamp(1, u16::MAX as i32) as u16,
            effects,
        });
    }
    let pure_powers = PurePowerTable::load(arc, &active_skills, &power_strings, zh_cn);
    let mut intrinsic_cov = Category::new("item_intrinsic_rows");
    let mut marker_cov = Category::new("item_type_markers");
    let mut stat_cov = Category::new("item_stat_blocks");
    let mut bounds_cov = Category::new("item_formula_bounds");
    let mut literal_cov = Category::new("item_curve_literal");
    let mut inferred_cov = Category::new("item_curve_inferred_level");
    let mut links_cov = Category::new("item_material_links");
    for (row, hint) in &item_rows {
        if is_junk(&row.name) {
            excluded_items.add(false, || format!("{} (non-production)", row.name));
            continue;
        }
        if ambiguous_items.contains(&row.hash) {
            items_cov.add(false, || format!("{} (ambiguous GBID)", row.name));
            continue;
        }
        item_names.insert(row.hash, row.name.clone());
        item_types.insert(row.hash, row.item_type_hash);
        let Some(slot) = equip_slot(&types, row.item_type_hash) else {
            if !types.contains_key(&row.item_type_hash)
                || type_named(row.item_type_hash, "Weapon")
                || type_named(row.item_type_hash, "Armor")
            {
                items_cov.add(false, || format!("{} (unresolved slot)", row.name));
            } else if !type_named(row.item_type_hash, "Gem") {
                excluded_items.add(false, || format!("{} (non-equipment)", row.name));
            }
            continue;
        };
        // Legendary and set rows inherit base stats from their base item.
        let mut row = row.clone();
        if let Some(b) = base_rows
            .get(&row.base_item)
            .filter(|_| row.base_item != -1)
        {
            if row.weapon_dmg_min <= 0.0 {
                row.weapon_dmg_min = b.weapon_dmg_min;
                row.weapon_dmg_delta = b.weapon_dmg_delta;
            }
            if row.attacks_per_sec <= 0.0 {
                row.attacks_per_sec = b.attacks_per_sec;
            }
            if row.armor_min <= 0.0 {
                row.armor_min = b.armor_min;
                row.armor_delta = b.armor_delta;
            }
        }
        let Some(loc) = names
            .get(&row.name.to_ascii_lowercase())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.contains('{'))
        else {
            items_cov.add(false, || {
                let ty = &types[&row.item_type_hash].name;
                format!(
                    "{} (localization, {ty}, level {}/{}, actor {})",
                    row.name, row.item_level, row.required_level, row.actor_sno
                )
            });
            continue;
        };
        if test_equipment_label(arc.sno_name(row.actor_sno), loc) {
            items_cov.add(false, || {
                format!("{} (test label and actor {})", row.name, row.actor_sno)
            });
            continue;
        }
        let stats_ok = match slot {
            0 => row.weapon_dmg_min > 0.0 && row.attacks_per_sec > 0.0,
            2..=8 | 12 => row.armor_min > 0.0,
            _ => true,
        };
        items_cov.add(stats_ok, || format!("{} (missing stats)", row.name));
        if !stats_ok {
            continue;
        }
        // The set header link, resolved below, determines set membership.
        let rarity_hint = *hint;
        for spec in &row.inline_specs {
            bounds_cov.add(spec.range.is_some(), || {
                format!("{} (attribute {})", row.name, spec.attribute)
            });
        }
        for roll in &row.curve_rolls {
            let category = if roll.literal_level.is_some() {
                &mut literal_cov
            } else {
                &mut inferred_cov
            };
            let spec = &row.inline_specs[roll.slot];
            category.add(spec.range.is_some(), || {
                format!("{} (attribute {})", row.name, spec.attribute)
            });
        }
        // Keep partial attribute blocks out of combat. A usable base item and
        // a complete embedded modifier row are separate coverage claims.
        let marker = kind_marker(&row.inline_specs, row.item_type_hash, slot);
        if marker != Ok(None) {
            marker_cov.add(marker.is_ok(), || {
                format!("{} (invalid type marker)", row.name)
            });
        }
        let intrinsic = intrinsic_row(
            &row.inline_specs,
            marker,
            slot,
            &active_skills,
            &pure_powers,
        )
        .unwrap_or_default();
        if !row.inline_specs.is_empty() {
            let only_type = matches!(marker, Ok(Some(_))) && row.inline_specs.len() == 1;
            let missing = || format!("{} (incomplete item attributes)", row.name);
            if !only_type {
                stat_cov.add(!intrinsic.is_empty(), missing);
            }
            // Retain the original denominator, including marker-only rows.
            intrinsic_cov.add(!intrinsic.is_empty(), || {
                if only_type {
                    format!("{} (type marker only)", row.name)
                } else {
                    missing()
                }
            });
        }
        // The two quantity lists establish material identity, not whether the
        // transfer is a debit or a credit. Never grant them as salvage here.
        for list in &row.material_lists {
            match list {
                Some(entries) => {
                    for &(id, _) in entries {
                        let linked = !ambiguous_items.contains(&id)
                            && (base_rows
                                .get(&id)
                                .is_some_and(|t| material_slot(&t.name).is_some())
                                || gem_by_hash.contains_key(&id));
                        links_cov.add(linked, || format!("{} (material {id})", row.name));
                    }
                }
                None => links_cov.add(false, || format!("{} (invalid material list)", row.name)),
            }
        }
        let idx = items.len();
        by_hash.insert(row.hash, idx);
        items.push(ItemData {
            id: row.name.clone(),
            name: loc.to_owned(),
            actor_sno: row.actor_sno,
            slot,
            rarity_hint,
            item_level: row.item_level.clamp(1, u16::MAX as i32) as u16,
            req_level: row.required_level.clamp(1, u16::MAX as i32) as u16,
            base_gold: row.base_gold,
            dmg_min: row.weapon_dmg_min,
            dmg_max: row.weapon_dmg_min + row.weapon_dmg_delta,
            aps: row.attacks_per_sec,
            armor: row.armor_min,
            armor_delta: row.armor_delta,
            weapon_visual: slot == EquipSlot::Weapon as u8
                && one_hand_melee(&types, row.item_type_hash),
            type_hashes: type_chain(&types, row.item_type_hash),
            intrinsic,
            usable: true,
        });
    }

    let (sets, [set_headers, set_links, set_tiers, excluded_sets]) = compile_sets(
        &set_rows,
        &mut items,
        |id| base_rows.get(&gbid_hash(id)).map(|r| r.set_id),
        &active_skills,
        &pure_powers,
    );

    // Affixes.
    let legendary_hash = gbid_hash("LegendaryOnly");
    let mut affix_cov = Category::new("affixes");
    let mut affixes = Vec::new();
    let mut affix_by_hash: HashMap<i32, usize> = HashMap::new();
    let ambiguous_affixes = duplicate_ids(affix_rows.iter().map(|r| r.hash));
    let (primary, [primary_kits, primary_headers], available) =
        generators.compile(arc, &active_skills, &power_strings);
    active_owners.retain(|id, _| active_skills.contains_key(id));
    let (passives, [passive_inputs, grant_links]) = super::passives::compile(
        arc,
        &passive_refs,
        &active_owners,
        &power_strings,
        &affix_rows,
        &available,
        healing_curve,
    );
    for row in &affix_rows {
        if is_junk(&row.name) {
            excluded_affixes.add(false, || row.name.clone());
            continue;
        }
        let a = if ambiguous_affixes.contains(&row.hash) {
            None
        } else if let Some(&grant) = passives.affixes.get(&row.hash) {
            let m = AffixModifier {
                attribute: 1293,
                param: grant,
                kind: AffixKind::PassiveGrant,
                min: 1.,
                max: 1.,
            };
            with_modifiers(row, legendary_hash, vec![m]).filter(|a| !a.item_types.is_empty())
        } else {
            affix_data_with_pure(row, legendary_hash, &active_skills, &pure_powers).filter(|a| {
                a.modifiers
                    .iter()
                    .all(|m| supports_modifier(m, &active_skills))
            })
        };
        affix_cov.add(a.is_some(), || {
            format!(
                "{} (attr {})",
                row.name,
                row.specs
                    .iter()
                    .find(|s| effect(s).is_none_or(|m| !supports_modifier(&m, &active_skills)))
                    .or_else(|| row.specs.first())
                    .map_or(-1, |s| s.attribute)
            )
        });
        if let Some(a) = a {
            affix_by_hash.insert(row.hash, affixes.len());
            affixes.push(a);
        }
    }

    let (groups, [slot_refs, slot_choices, inherited_slots]) =
        super::affix_groups::compile(&items, &base_rows, &affix_rows, &affixes);

    // Recipes.
    let mut smith_cov = Category::new("recipes_blacksmith");
    let mut jeweler_cov = Category::new("recipes_jeweler");
    let mut mystic_cov = Category::new("recipes_mystic");
    let mut roll_cov = Category::new("recipe_random_counts");
    let mut gate_cov = Category::new("gem_recipe_levels");
    let mut recipes = Vec::new();
    let mut gem_recipes = Vec::new();
    let usable_item = |hash: i32| {
        by_hash
            .get(&hash)
            .map(|&idx| &items[idx])
            .filter(|it| it.usable)
    };
    let ambiguous_recipes = duplicate_ids(recipe_rows.iter().map(|(r, _)| r.hash));
    for (row, art) in &recipe_rows {
        if is_junk(&row.name)
            || (row.recipe_sno <= 0 && row.name.to_ascii_lowercase().contains("train"))
        {
            excluded.add(false, || {
                format!("{} (training or non-production)", row.name)
            });
            continue;
        }
        let cov = match *art {
            artisan::JEWELER => &mut jeweler_cov,
            artisan::MYSTIC => &mut mystic_cov,
            _ => &mut smith_cov,
        };
        if row.recipe_sno <= 0
            || ambiguous_recipes.contains(&row.hash)
            || row.ingredients.is_empty()
        {
            cov.add(false, || {
                format!("{} (invalid recipe or ingredients)", row.name)
            });
            continue;
        }
        let sno = row.recipe_sno;
        if arc
            .toc_entry(sno)
            .is_some_and(|e| e.group != SnoGroup::Recipe as i32)
        {
            cov.add(false, || {
                format!("{} (SNO {sno} is not a recipe)", row.name)
            });
            continue;
        }
        let rec = match arc.read_sno(sno).and_then(|b| RecipeRecord::parse(&b)) {
            Ok(rec) if rec.sno_id == sno => rec,
            Ok(rec) => {
                cov.add(false, || {
                    format!("{} (recipe SNO {sno} points to {})", row.name, rec.sno_id)
                });
                continue;
            }
            Err(err) => {
                cov.add(false, || format!("{} (recipe SNO {sno}: {err})", row.name));
                continue;
            }
        };
        // Unknown ingredients are gaps. Only positively identified out-of-scope
        // records belong in the exclusion category.
        let follower = item_types.get(&rec.item).is_some_and(|&t| {
            type_chain(&types, t)
                .iter()
                .filter_map(|h| types.get(h))
                .any(|r| {
                    r.equip_slots.contains(&23) || r.name.to_ascii_lowercase().contains("follower")
                })
        });
        if follower
            || row
                .ingredients
                .iter()
                .any(|(g, _)| item_names.get(g).is_some_and(|id| outside_campaign(id)))
        {
            excluded.add(false, || {
                format!(
                    "{} ({})",
                    row.name,
                    if follower {
                        "follower"
                    } else {
                        "non-campaign reagent"
                    }
                )
            });
            continue;
        }
        let Some(Costs {
            materials,
            gems: gem_cost,
            equipment,
        }) = recipe_costs(&row.ingredients, &item_names, &gem_by_hash, |hash| {
            usable_item(hash).map(|it| it.id.as_str())
        })
        else {
            cov.add(false, || {
                format!("{} (unresolved or overflowing cost)", row.name)
            });
            continue;
        };
        let Ok(level) = u16::try_from(row.level.max(1)) else {
            cov.add(false, || format!("{} (level)", row.name));
            continue;
        };
        if let Some(to) = gem_by_hash.get(&rec.item) {
            if *art != artisan::JEWELER
                || gem_cost.len() != 1
                || gem_cost.contains_key(to)
                || !equipment.is_empty()
                || materials[..4] != [0; 4]
                || !rec.fixed_affixes.is_empty()
                || rec.random_affixes != 0
            {
                cov.add(false, || format!("{} (unsupported gem recipe)", row.name));
                continue;
            }
            let (from, count) = gem_cost.into_iter().next().expect("one gem type");
            gate_cov.add(true, || row.name.clone());
            cov.add(true, || row.name.clone());
            record(&row.name, level, 0);
            gem_recipes.push(GemRecipeData {
                level,
                id: row.name.clone(),
                from,
                count,
                gold: row.gold,
                to: to.clone(),
                breath: materials[4],
            });
            continue;
        }
        let Some(item) = usable_item(rec.item) else {
            cov.add(false, || format!("{} (unavailable result)", row.name));
            continue;
        };
        let mut groups = HashSet::new();
        let fixed_affixes = match rec
            .fixed_affixes
            .iter()
            .map(|h| {
                let Some(&idx) = affix_by_hash.get(h) else {
                    return Err(format!("unresolved fixed affix {h}"));
                };
                let a = &affixes[idx];
                if !matches!(a.group, -1 | 0) && !groups.insert(a.group) {
                    return Err(format!("conflicting fixed affix group {} at {h}", a.group));
                }
                Ok(a.id.clone())
            })
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(ids) => ids,
            Err(reason) => {
                cov.add(false, || format!("{} ({reason})", row.name));
                continue;
            }
        };
        let rarity = if item.rarity_hint >= 3 {
            item.rarity_hint
        } else if materials[3] > 0 {
            4
        } else if materials[2] > 0 {
            2
        } else {
            1
        };
        // Fixed IDs are authored overrides, often outside random level/type
        // bands. Only the additional choices use those bands. Distinct groups
        // bound how many can actually be selected without a substitution.
        let random_affixes = rec.random_affixes as u32;
        let eligible = affixes
            .iter()
            .filter(|a| {
                a.eligible(
                    ItemRarity::from_u8(rarity),
                    item.item_level,
                    &item.type_hashes,
                ) && !a.overlaps(&item.intrinsic)
                    && !fixed_affixes.contains(&a.id)
                    && (matches!(a.group, 0 | -1) || groups.insert(a.group))
            })
            .take(random_affixes as usize)
            .count();
        let enough = eligible == random_affixes as usize;
        roll_cov.add(enough, || {
            format!("{} ({eligible}/{random_affixes} groups)", row.name)
        });
        if !enough {
            cov.add(false, || {
                format!("{} (insufficient random groups)", row.name)
            });
            continue;
        }
        cov.add(true, || row.name.clone());
        record(&row.name, level, rec.random_affixes as u32);
        recipes.push(RecipeData {
            id: row.name.clone(),
            name: item.name.clone(),
            artisan: *art,
            slot: item.slot,
            rarity,
            level: level.max(item.req_level),
            gold: row.gold,
            materials,
            gems: gem_cost.into_iter().collect(),
            equipment: equipment.into_iter().collect(),
            result: item.id.clone(),
            fixed_affixes,
            random_affixes,
        });
    }
    let mut base_stats = Category::new("set_base_stat_tiers");
    for row in set_rows.iter().filter(|r| {
        r.parent != -1 && r.pieces > 0 && r.specs.iter().any(|s| matches!(s.attribute, 12 | 13))
    }) {
        let complete = sets
            .tiers
            .get(&row.parent)
            .is_some_and(|v| v.iter().any(|t| i32::from(t.pieces) == row.pieces));
        base_stats.add(complete, || row.name.clone());
    }
    if let Some(d) = &mut discipline {
        d.powers.retain(|id| active_skills.contains_key(id));
    }
    let discipline = discipline.filter(|d| !d.powers.is_empty());
    let [casts, costs, gains, cooldowns] = super::casts::coverage(&active_refs, &active_skills);
    let [elements, names] = runes.coverage(&active_refs);
    let (hits, hit_coverage) = super::hits::coverage(&active_refs, &active_skills);
    let cast_inputs = active_skills
        .iter()
        .filter(|(_, s)| s.casts[0] != Default::default())
        .map(|(&id, s)| (id, s.casts))
        .collect();
    Economy {
        items,
        sets,
        cast_inputs,
        runes,
        hits,
        primary,
        groups,
        passives: passives.rules,
        passive_targets: passives.targets,
        passive_extras: passives.extras,
        healing_curve: passives.healing_curve,
        discipline,
        affixes,
        recipes,
        gems,
        gem_recipes,
        coverage: vec![
            items_cov,
            intrinsic_cov,
            marker_cov,
            stat_cov,
            base_stats,
            set_headers,
            set_links,
            set_tiers,
            bounds_cov,
            literal_cov,
            inferred_cov,
            links_cov,
            affix_cov,
            slot_refs,
            slot_choices,
            inherited_slots,
            gem_cov,
            smith_cov,
            jeweler_cov,
            mystic_cov,
            socket_cov,
            roll_cov,
            gate_cov,
            tables,
            casts,
            costs,
            gains,
            cooldowns,
            elements,
            names,
            hit_coverage,
            primary_kits,
            primary_headers,
            passive_inputs,
            grant_links,
            excluded_sets,
            excluded_items,
            excluded_affixes,
            excluded,
        ],
    }
}

/// Town service an actor offers, from the minimap marker its record references
/// (`Marker_Vendor`, `Marker_Artisan_Blacksmith`, ...).
fn service_role(arc: &CascArchive, model: &DataModel, actor: i32) -> u8 {
    let Ok(raw) = arc.read_sno(actor) else {
        return 0;
    };
    for off in (0x10..raw.len().saturating_sub(3)).step_by(4) {
        let v = i32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
        if v <= 0 {
            continue;
        }
        let role = match model.name(v) {
            Some("Marker_Vendor") => npc_role::MERCHANT,
            Some("Marker_Artisan_Blacksmith") => npc_role::BLACKSMITH,
            Some("Marker_Artisan_Jeweler") => npc_role::JEWELER,
            Some("Marker_Artisan_Mystic") => npc_role::MYSTIC,
            _ => continue,
        };
        return role;
    }
    0
}

/// Vendors and artisans standing in the safe areas of the graph, where the scene markers
/// put them.
pub fn town_services(arc: &CascArchive, model: &DataModel, graph: &AreaGraph) -> Vec<StoryActor> {
    let mut roles: HashMap<i32, u8> = HashMap::new();
    let mut out: Vec<StoryActor> = Vec::new();
    for n in &graph.nodes {
        if !n.plan.is_safe || matches!(n.plan.kind, AreaLayoutKind::Stitched { .. }) {
            continue;
        }
        for t in &n.plan.tiles {
            let Some(s) = model.scenes.get(t.scene_sno) else {
                continue;
            };
            for p in s.placements.iter().filter(|p| !p.is_encounter) {
                let role = *roles
                    .entry(p.sno)
                    .or_insert_with(|| service_role(arc, model, p.sno));
                if role == 0 {
                    continue;
                }
                let id = actor_id(model, p.sno);
                if out.iter().any(|o| o.id == id && o.area_id == n.plan.id) {
                    continue;
                }
                out.push(StoryActor {
                    id,
                    actor_sno: p.sno,
                    area_id: n.plan.id.clone(),
                    pos: Some([p.pos[0] + t.origin[0], p.pos[1] + t.origin[1], p.pos[2]]),
                    label: String::new(),
                    role,
                });
            }
        }
    }
    out
}

/// Merge town services into the story's NPC list: a story NPC that is also a vendor keeps
/// its quest talk and gains the service.
pub fn merge_services(npcs: &mut Vec<StoryActor>, services: Vec<StoryActor>) {
    for s in services {
        if let Some(n) = npcs
            .iter_mut()
            .find(|n| n.id == s.id && n.area_id == s.area_id)
        {
            n.role = s.role;
            if n.pos.is_none() {
                n.pos = s.pos;
            }
        } else {
            npcs.push(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn type_markers_require_exact_class_slot_and_value_before_rolling_stats() {
        let flag = AffixSpec {
            attribute: 527,
            param: -1,
            range: Some((1., 1.)),
        };
        let speed = AffixSpec {
            attribute: 203,
            param: -1,
            range: Some((0.1, 0.15)),
        };
        let offhand = EquipSlot::Offhand as u8;
        let quiver = |specs: &[AffixSpec]| kind_marker(specs, gbid_hash("Quiver"), offhand);
        let skills = HashMap::new();
        let pure = PurePowerTable::default();
        for pair in [[flag, speed], [speed, flag]] {
            let actual = intrinsic_row(&pair, quiver(&pair), offhand, &skills, &pure).unwrap();
            assert_eq!(actual, [effect(&speed).unwrap()]);
        }
        assert!(intrinsic_row(&[flag], quiver(&[flag]), offhand, &skills, &pure).is_none());
        assert!(quiver(&[flag, flag]).is_err());
        assert!(quiver(&[AffixSpec {
            range: Some((0., 1.)),
            ..flag
        }])
        .is_err());
        assert!(quiver(&[AffixSpec { param: 0, ..flag }]).is_err());
        assert!(kind_marker(&[flag], gbid_hash("Quiver"), EquipSlot::Weapon as u8).is_err());
        assert!(kind_marker(&[flag], gbid_hash("Shield"), offhand).is_err());
        assert!(kind_marker(&[flag], gbid_hash("Quiver"), 255).is_err());
        let mixed = [
            flag,
            speed,
            AffixSpec {
                attribute: 1293,
                ..speed
            },
        ];
        assert!(intrinsic_row(&mixed, quiver(&mixed), offhand, &skills, &pure).is_none());
        assert!(effect(&flag).is_none());
    }

    #[test]
    fn only_unique_reachable_tiers_apply_independently_of_item_names() {
        let item = |id: &str, slot: EquipSlot| ItemData {
            id: id.into(),
            name: "same".into(),
            actor_sno: -1,
            slot: slot as u8,
            rarity_hint: 4,
            item_level: 1,
            req_level: 1,
            base_gold: 1,
            dmg_min: 0.,
            dmg_max: 0.,
            aps: 0.,
            armor: 0.,
            armor_delta: 0.,
            type_hashes: vec![],
            intrinsic: vec![],
            weapon_visual: false,
            usable: true,
        };
        let mut items = [
            item("a", EquipSlot::Weapon),
            item("b", EquipSlot::Weapon),
            item("c", EquipSlot::Ring1),
            item("d", EquipSlot::Ring1),
            item("Set_Unlinked", EquipSlot::Helm),
            item("orphan", EquipSlot::Gloves),
        ];
        let r = |hash, parent, pieces| SetBonusRow {
            name: format!("t{hash}"),
            hash,
            parent,
            pieces,
            specs: if parent == -1 {
                vec![]
            } else {
                vec![AffixSpec {
                    attribute: 203,
                    param: -1,
                    range: Some((0.1, 0.1)),
                }]
            },
        };
        let mut rows = vec![
            r(10, -9, 2),
            r(11, -9, 3),
            r(12, -9, 4),
            r(13, -9, 0),
            r(-9, -1, 0),
        ];
        let run = |rows: &[SetBonusRow], items: &mut [ItemData]| {
            compile_sets(
                rows,
                items,
                |id| match id {
                    "Set_Unlinked" => None,
                    "orphan" => Some(7),
                    _ => Some(-9),
                },
                &HashMap::new(),
                &PurePowerTable::default(),
            )
        };
        let (sets, [headers, links, tiers, inactive]) = run(&rows, &mut items);
        assert_eq!(
            (
                headers.supported,
                links.supported,
                links.total,
                tiers.supported,
                tiers.total,
                inactive.total
            ),
            (1, 4, 5, 2, 3, 1)
        );
        assert_eq!(piece_capacity(&sets, -9), 3);
        assert_eq!(sets.tiers[&-9][0].modifiers[0].min, 10.);
        assert_eq!(items.map(|x| x.rarity_hint), [3, 3, 3, 3, 4, 4]);
        let mut copies = [
            item("a", EquipSlot::Helm),
            item("b", EquipSlot::Chest),
            item("c", EquipSlot::Belt),
        ];
        rows[1].specs.push(AffixSpec {
            attribute: 1293,
            param: 39,
            range: Some((1., 1.)),
        });
        assert_eq!(run(&rows, &mut copies).0.tiers[&-9].len(), 1);
        rows.push(r(15, -9, 2));
        assert!(run(&rows, &mut copies).0.tiers.is_empty());
        rows.push(r(-9, -1, 0));
        assert!(run(&rows, &mut copies).0.members.is_empty());
    }

    #[test]
    fn test_equipment_needs_both_label_and_actor_evidence() {
        let actor = Some("sample_Test_variant");
        assert!(test_equipment_label(actor, "Sample TEST 123"));
        assert!(test_equipment_label(actor, "测试 123"));
        assert!(!test_equipment_label(actor, "Silver band"));
        assert!(!test_equipment_label(Some("contest_prize"), "Test 123"));
        assert!(!test_equipment_label(None, "Test 123"));
    }

    #[test]
    fn slot_codes_inherit_without_using_display_names() {
        let row = |hash, parent_hash, equip_slots| ItemTypeRow {
            name: "same".into(),
            hash,
            parent_hash,
            flags: 0,
            equip_slots,
        };
        let types = HashMap::from([
            (1, row(1, -1, [3, 4, 21, 22])),
            (2, row(2, -1, [3, -1, 21, -1])),
            (3, row(3, 2, [-1; 4])),
            (4, row(4, -1, [9, 33, -1, -1])),
            (5, row(5, 6, [-1; 4])),
            (6, row(6, 5, [-1; 4])),
        ]);
        assert_eq!(equip_slot(&types, 1), Some(EquipSlot::Weapon as u8));
        assert_eq!(equip_slot(&types, 3), Some(EquipSlot::Offhand as u8));
        assert_eq!(equip_slot(&types, 4), Some(EquipSlot::Legs as u8));
        assert_eq!(equip_slot(&types, 5), None);
        assert_eq!(duplicate_ids([1, 2, 1, 3].into_iter()), HashSet::from([1]));
    }

    #[test]
    fn costs_merge_duplicate_rows_and_reject_unknown_or_overflowing_ingredients() {
        let names = HashMap::from([
            (1, "Crafting_Magic_01".into()),
            (2, "Crafting_Magic_unrelated".into()),
            (4, "base".into()),
        ]);
        let gems = HashMap::from([(3, "g".into())]);
        let resolve =
            |rows: &[(i32, u32)]| recipe_costs(rows, &names, &gems, |h| (h == 4).then_some("base"));
        let costs = resolve(&[(1, 4), (3, 2), (4, 1), (1, 3), (3, 4), (4, 2)]).unwrap();
        assert_eq!(costs.materials, [0, 7, 0, 0, 0]);
        assert_eq!(costs.gems["g"], 6);
        assert_eq!(costs.equipment["base"], 3);
        for id in [1, 3, 4] {
            assert!(resolve(&[(id, u32::MAX), (id, 1)]).is_none());
            assert!(resolve(&[(id, 0)]).is_none());
        }
        assert!(resolve(&[(2, 1)]).is_none());
        assert!(recipe_costs(&[(4, 1)], &names, &gems, |_| None).is_none());
        assert!(!outside_campaign(&names[&2]));
        assert!(outside_campaign("p2_ActBountyReagent_01"));
    }

    #[test]
    fn exact_parameters_and_units_are_required() {
        let parse = |attribute, param| {
            effect(&AffixSpec {
                attribute,
                param,
                range: Some((0.05, 0.15)),
            })
        };
        for (a, p, k) in [
            (240, 0, AffixKind::WeaponDamagePct),
            (740, -1, AffixKind::ResourceCostReductionPct),
            (1134, -1, AffixKind::EliteDamagePct),
            (78, -1, AffixKind::ExperiencePct),
        ] {
            let m = parse(a, p).unwrap();
            assert_eq!(m.kind, k);
            assert!((m.max - 15.).abs() < 1e-4);
            assert!(parse(a, p + 1).is_none());
        }
        assert_eq!(parse(239, 0).unwrap().kind, AffixKind::BonusDamage);
        assert_eq!(parse(339, 0).unwrap().max, 0.15);
        assert!(parse(1293, 247585).is_none());
        assert!(parse(231, 7).is_none());
        assert!(parse(1208, 0).is_none());
        let discipline = parse(152, 6).unwrap();
        assert_eq!(
            (discipline.kind, discipline.min, discipline.max),
            (AffixKind::DisciplineMax, 0.05, 0.15)
        );
        assert!(parse(152, 5).is_none());
    }

    #[test]
    fn bleed_requires_ordered_triplets_and_only_scales_fractions() {
        let spec = |attribute, value| AffixSpec {
            attribute,
            param: -1,
            range: Some((value, value)),
        };
        let mut row = AffixRow {
            name: "bleed".into(),
            hash: 1,
            affix_type: 1,
            affix_level: 1,
            ilvl_min: 1,
            ilvl_max: 70,
            group: 2,
            family: -1,
            item_types: vec![1],
            specs: vec![spec(1151, 0.25), spec(1152, 3.5), spec(1153, 5.)],
        };
        let values = |r: &AffixRow| {
            affix_data(r, 3)
                .unwrap()
                .modifiers
                .into_iter()
                .map(|m| m.max)
                .collect::<Vec<_>>()
        };
        assert_eq!(values(&row), [25., 350., 5.]);
        row.specs.swap(1, 2);
        assert!(affix_data(&row, 3).is_none());
        row.specs = vec![spec(1148, 0.5), spec(1149, 10.), spec(1150, 2.)];
        assert_eq!(values(&row), [50., 10., 2.]);
        row.specs.pop();
        assert!(affix_data(&row, 3).is_none());
        row.specs.push(spec(1153, 5.));
        assert!(affix_data(&row, 3).is_none());
    }

    #[test]
    fn coverage_requires_every_effect_and_preserves_percent_units() {
        let spec = |attribute| AffixSpec {
            attribute,
            param: -1,
            range: Some((1.0, 2.0)),
        };
        let mut row = AffixRow {
            name: "sample".into(),
            hash: 9,
            affix_type: 1,
            affix_level: 1,
            ilvl_min: 1,
            ilvl_max: 6,
            group: 42,
            family: -1,
            item_types: vec![1, 3],
            specs: vec![spec(1208)],
        };
        row.specs.push(spec(1209));
        row.specs.push(spec(1210));
        let pure = PurePowerTable::default();
        let no_skills = HashMap::new();
        assert_eq!(
            affix_data_with_pure(&row, 3, &no_skills, &pure)
                .unwrap()
                .modifiers
                .len(),
            3
        );
        row.specs.push(spec(1211));
        let a = affix_data_with_pure(&row, 3, &no_skills, &pure).unwrap();
        assert_eq!(a.modifiers.len(), 4);
        assert_eq!(a.modifiers[3].kind, AffixKind::Vitality);
        assert!(a.legendary_only);
        assert_eq!(a.item_types, vec![1]);
        row.specs[2].range = None;
        assert!(affix_data_with_pure(&row, 3, &no_skills, &pure).is_none());
        let crit = effect(&spec(258)).unwrap();
        assert_eq!(
            (crit.kind, crit.min, crit.max),
            (AffixKind::CritDamagePct, 100.0, 200.0)
        );
        assert_eq!(attribute_kind(197), Some(AffixKind::WeaponApsBonus));
        for id in [71, 73, 350, 351, 1133, 1293, 1321, 1356] {
            assert_eq!(attribute_kind(id), None);
        }
    }

    #[test]
    fn pure_1293_compiler_accepts_unconditional_multipliers_and_rejects_conditions() {
        use opend3_sim::skills::{HeroClass, SkillEffect};
        let template = HeroClass::Barbarian.build_skills(&HashMap::new())[0].clone();
        let mut skills = HashMap::new();
        let make_skill = |sno: i32, name: &str, effect: SkillEffect| SkillSpec {
            power_sno: sno,
            name: name.into(),
            effect,
            ..template.clone()
        };
        skills.insert(101, make_skill(101, "旋风斩", template.effect));
        skills.insert(102, make_skill(102, "盾牌猛击", template.effect));
        skills.insert(103, make_skill(103, "横扫", template.effect));
        skills.insert(
            104,
            make_skill(
                104,
                "战吼",
                SkillEffect::Buff {
                    armor_bonus: 0.2,
                    dmg_bonus: 0.,
                    speed_bonus: 0.,
                    shield_frac: 0.,
                    duration: 10.,
                },
            ),
        );
        let mut pure = PurePowerTable::default();
        for s in skills.values() {
            pure.skills.insert(s.name.clone(), Some(s.power_sno));
        }

        // Single skill multiplier
        let ww = pure
            .resolve_text(
                "旋风斩的伤害提高 {c_magic}[{VALUE1}*100]%{/c}",
                999,
                2.5,
                3.0,
                &skills,
            )
            .unwrap();
        assert_eq!(ww.len(), 1);
        assert_eq!(
            (ww[0].kind, ww[0].param, ww[0].min, ww[0].max),
            (AffixKind::PowerDamagePct, 101, 250., 300.)
        );

        // Dual skill multiplier
        let roland = pure
            .resolve_text(
                "盾牌猛击和横扫的伤害提高 [{VALUE1}*100]%。",
                999,
                400.,
                400.,
                &skills,
            )
            .unwrap();
        assert_eq!(roland.len(), 2);
        assert_eq!(roland[0].param, 102);
        assert_eq!(roland[1].param, 103);

        // Multi-skill list, global elite/melee/damage/DR, per-skill CDR% and RCR%
        let multi = pure
            .resolve_text(
                "旋风斩、盾牌猛击以及横扫的伤害提高 [{VALUE1}*100]%。",
                999,
                10.,
                10.,
                &skills,
            )
            .unwrap();
        assert_eq!(multi.len(), 3);
        let furnace = pure
            .resolve_text(
                "对精英敌人造成的伤害提高 {c_magic}[{VALUE1}*100]%{/c_magic}。",
                318753,
                0.4,
                0.5,
                &skills,
            )
            .unwrap();
        assert_eq!(
            (furnace[0].kind, furnace[0].min, furnace[0].max),
            (AffixKind::EliteDamagePct, 40., 50.)
        );
        let aughild_dr = pure
            .resolve_text(
                "受到的伤害降低 [{VALUE1}*100]%。",
                483572,
                0.15,
                0.15,
                &skills,
            )
            .unwrap();
        assert_eq!(
            (
                aughild_dr[0].kind,
                aughild_dr[0].attribute,
                aughild_dr[0].param
            ),
            (AffixKind::DamageReductionPct, 1293, 483572)
        );

        // Pure elemental skill multiplier
        let fire = pure
            .resolve_text(
                "火焰技能造成的伤害提高 {c_magic}[{VALUE1}*100]%{/c}。",
                999,
                0.15,
                0.2,
                &skills,
            )
            .unwrap();
        assert_eq!(fire.len(), 1);
        assert_eq!((fire[0].kind, fire[0].param), (AffixKind::FireDamagePct, 1));
        assert!((fire[0].min - 15.).abs() < 1e-4);
        assert!((fire[0].max - 20.).abs() < 1e-4);

        // Reject buff skill, conditional/secondary clauses, additive weapon dmg, and clones
        for bad in [
            "战吼的伤害提高 [{VALUE1}*100]%。",
            "旋风斩的伤害提高 [{VALUE1}*100]% 并且爆炸还会额外触发一次。",
            "使旋风斩的伤害提高 [{VALUE1}*100]% 的武器伤害。",
            "分身施放的旋风斩造成的伤害提高 [{VALUE1}*100]%。",
            "当生命高于 50% 时，旋风斩的伤害提高 [{VALUE1}*100]%。",
        ] {
            assert!(
                pure.resolve_text(bad, 999, 1., 1., &skills).is_none(),
                "should reject {bad}"
            );
        }
    }
}
