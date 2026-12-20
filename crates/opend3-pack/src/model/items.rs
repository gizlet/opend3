//! Items and economy from `GameBalance` data: every equippable item, every affix (value
//! ranges from its compiled formula, item levels, item types, exclusivity group) and every
//! artisan recipe (ingredients, gold, result item, fixed affixes).
//!
//! Affixes name an engine attribute id; [`attribute_kind`] maps those ids onto the stat
//! effects the simulation applies, the same way a power's tags map onto its archetype.

use std::collections::{BTreeMap, HashMap};

use opend3_formats::casc::CascArchive;
use opend3_formats::gamebalance::{
    gbid_hash, AffixRow, GameBalance, GameBalanceTable, ItemRow, ItemTypeRow, RecipeRecord,
    RecipeRow, SocketedEffectRow,
};
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;
use opend3_sim::items::AffixKind;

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

/// Engine attribute id → stat effect.
pub fn attribute_kind(attr: i32) -> Option<AffixKind> {
    use AffixKind as K;
    Some(match attr {
        34 | 1128 | 1129 | 1131 | 1132 => K::DamageReductionPct,
        35 => K::BonusArmor,
        50 | 197 => K::GoldFindPct,
        60 => K::MagicFindPct,
        71 | 73 | 347 | 350 | 351 => K::ResourceOnHit,
        77 => K::ExperiencePct,
        82 | 86 => K::HealthGlobeBonus,
        93 => K::SingleResist,
        96 => K::AllResist,
        126 => K::LifeRegen,
        135 => K::MaxLifePct,
        152 => K::ResourceMax,
        158 => K::ResourceRegen,
        171 => K::MoveSpeedPct,
        195 | 203 => K::AttackSpeedPct,
        210 => K::CooldownReductionPct,
        212 | 229 | 230 => K::MaxDamage,
        214 | 215 | 237 | 238 => K::MinDamage,
        222 | 231 => K::ElementalDamage,
        240 | 241 | 1133 | 1134 | 1356 => K::DamagePct,
        243 | 244 => K::ElementalDamagePct,
        253 => K::CritChancePct,
        258 => K::CritDamagePct,
        268 => K::BlockChancePct,
        339 => K::Thorns,
        345 | 1130 => K::LifeStealPct,
        352 => K::LifeOnHit,
        353 => K::LifeOnKill,
        391 => K::Sockets,
        700..=707 => K::CcReductionPct,
        78 | 239 => K::DamagePct,
        1293 => K::ProcPower,
        740 => K::ResourceCostReductionPct,
        1076 => K::PickupRadius,
        1117..=1124 | 1140..=1153 => K::HitEffectPct,
        1196..=1207 => K::SkillDamagePct,
        1208 => K::Strength,
        1209 => K::Dexterity,
        1210 => K::Intelligence,
        1211 => K::Vitality,
        1212 => K::LevelReqReduce,
        1215 | 1321 => K::Indestructible,
        1355 => K::AreaDamagePct,
        _ => return None,
    })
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
    /// Item type GBID and its ancestors.
    pub type_hashes: Vec<i32>,
    /// One-handed melee weapon (the hero rigs' stance) or any non-weapon.
    pub usable: bool,
}

#[derive(Clone, Debug)]
pub struct AffixData {
    pub id: String,
    pub kind: AffixKind,
    pub min: f32,
    pub max: f32,
    pub ilvl_min: u16,
    pub ilvl_max: u16,
    pub group: i32,
    pub item_types: Vec<i32>,
    pub legendary_only: bool,
}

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
    pub result: String,
    pub fixed_affixes: Vec<String>,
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
    pub affixes: Vec<AffixData>,
    pub recipes: Vec<RecipeData>,
    pub gems: Vec<GemData>,
    pub gem_recipes: Vec<GemRecipeData>,
    pub coverage: Vec<Category>,
}

/// Prefix of coverage categories that list data outside the story campaign (followers,
/// adventure-mode reagents, secret levels); reported, not counted.
pub const EXCLUDED_PREFIX: &str = "excluded_";

fn is_junk(name: &str) -> bool {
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

/// Equip slot of an item type, walking up its parents.
fn equip_slot(types: &HashMap<i32, ItemTypeRow>, mut hash: i32) -> Option<u8> {
    for _ in 0..8 {
        let row = types.get(&hash)?;
        let slot = match row.name.as_str() {
            "Weapon" => Some(0),
            "Shield" | "CrusaderShield" | "Offhand" | "OffHand" => Some(1),
            "Helm" | "SpiritStone" | "VoodooMask" | "WizardHat" => Some(2),
            "ChestArmor" | "Cloak" => Some(3),
            "Shoulders" => Some(4),
            "Gloves" => Some(5),
            "Bracers" => Some(6),
            "Belt" | "MightyBelt" => Some(7),
            "Boots" => Some(8),
            "Legs" => Some(12),
            "Ring" => Some(9),
            "Amulet" => Some(11),
            _ => None,
        };
        if slot.is_some() {
            return slot;
        }
        if row.parent_hash == -1 || row.parent_hash == hash {
            break;
        }
        hash = row.parent_hash;
    }
    None
}

fn type_chain(types: &HashMap<i32, ItemTypeRow>, mut hash: i32) -> Vec<i32> {
    let mut out = Vec::new();
    for _ in 0..8 {
        out.push(hash);
        let Some(row) = types.get(&hash) else { break };
        if row.parent_hash == -1 || row.parent_hash == hash {
            break;
        }
        hash = row.parent_hash;
    }
    out
}

fn one_hand_melee(types: &HashMap<i32, ItemTypeRow>, hash: i32) -> bool {
    types.get(&hash).is_some_and(|r| {
        matches!(
            r.name.as_str(),
            "Axe" | "Sword" | "Mace" | "Dagger" | "MightyWeapon1H" | "Flail1H" | "Spear"
        )
    })
}

/// Material slot (`0..4`) an ingredient item fills, from its name.
fn material_slot(name: &str) -> Option<usize> {
    let low = name.to_ascii_lowercase();
    if !low.starts_with("crafting_") {
        return None;
    }
    if low.contains("looted_reagent") {
        Some(4)
    } else if low.contains("assortedparts") {
        Some(0)
    } else if low.contains("magic") {
        Some(1)
    } else if low.contains("rare") {
        Some(2)
    } else if low.contains("legendary") {
        Some(3)
    } else {
        None
    }
}

fn affix_data(row: &AffixRow, legendary_hash: i32) -> Option<AffixData> {
    let mut kinds: Vec<(AffixKind, (f32, f32))> = Vec::new();
    for s in &row.specs {
        if let (Some(k), Some(r)) = (attribute_kind(s.attribute), s.range) {
            kinds.push((k, r));
        }
    }
    let primaries = kinds
        .iter()
        .filter(|(k, _)| {
            matches!(
                k,
                AffixKind::Strength
                    | AffixKind::Dexterity
                    | AffixKind::Intelligence
                    | AffixKind::Vitality
            )
        })
        .count();
    let (mut kind, (mut min, mut max)) = *kinds.first()?;
    if primaries >= 3 {
        kind = AffixKind::AllStats;
    }
    // Percent attributes are stored as fractions.
    if kind.is_percent() && max <= 1.0 {
        min *= 100.0;
        max *= 100.0;
    }
    Some(AffixData {
        id: row.name.clone(),
        kind,
        min,
        max,
        ilvl_min: row.ilvl_min.clamp(0, 999) as u16,
        ilvl_max: row.ilvl_max.clamp(0, 999) as u16,
        group: row.group,
        item_types: row
            .item_types
            .iter()
            .copied()
            .filter(|&t| t != legendary_hash)
            .collect(),
        legendary_only: row.item_types.contains(&legendary_hash),
    })
}

/// Read the whole economy from data.
pub fn build_economy(arc: &CascArchive) -> Economy {
    let names = arc
        .read_sno(ITEMS_STRINGLIST_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default();
    let mut types: HashMap<i32, ItemTypeRow> = HashMap::new();
    let mut item_rows: Vec<(ItemRow, u8)> = Vec::new();
    let mut affix_rows: Vec<AffixRow> = Vec::new();
    let mut recipe_rows: Vec<(RecipeRow, u8)> = Vec::new();
    let mut socket_rows: Vec<SocketedEffectRow> = Vec::new();
    let mut entries = arc.all_in_group(SnoGroup::GameBalance as i32);
    entries.sort_by_key(|e| e.sno_id);
    for e in entries {
        let lower = e.name.to_ascii_lowercase();
        let Ok(buf) = arc.read_sno_base(e.sno_id) else {
            continue;
        };
        let Ok(gb) = GameBalance::parse(&buf) else {
            continue;
        };
        match gb.table {
            GameBalanceTable::ItemTypes(rows) => {
                for r in rows {
                    types.insert(r.hash, r);
                }
            }
            GameBalanceTable::Items(rows) if !is_junk(&lower) => {
                let hint = if lower.contains("legendary") { 4 } else { 0 };
                item_rows.extend(rows.into_iter().map(|r| (r, hint)));
            }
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
                    continue;
                };
                recipe_rows.extend(rows.into_iter().map(|r| (r, a)));
            }
            _ => {}
        }
    }

    // Items.
    let mut items_cov = Category::new("items");
    let mut items: Vec<ItemData> = Vec::new();
    let mut by_hash: HashMap<i32, usize> = HashMap::new();
    let mut item_names: HashMap<i32, String> = HashMap::new();
    let mut seen_names: BTreeMap<String, usize> = BTreeMap::new();
    let base_rows: HashMap<i32, ItemRow> =
        item_rows.iter().map(|(r, _)| (r.hash, r.clone())).collect();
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
    for (row, _) in &item_rows {
        if is_junk(&row.name) || !type_named(row.item_type_hash, "Gem") {
            continue;
        }
        let Some(loc) = names.get(&row.name.to_ascii_lowercase()) else {
            continue;
        };
        let mut effects = Vec::new();
        for e in socket_rows.iter().filter(|e| e.gem == row.hash) {
            if let (Some(k), Some((_, mut v))) = (attribute_kind(e.spec.attribute), e.spec.range) {
                if k.is_percent() && v <= 1.0 {
                    v *= 100.0;
                }
                effects.push((e.item_type, k, v));
            }
        }
        gem_cov.add(!effects.is_empty(), || row.name.clone());
        if effects.is_empty() {
            continue;
        }
        gem_by_hash.insert(row.hash, row.name.clone());
        gems.push(GemData {
            id: row.name.clone(),
            name: loc.trim().to_string(),
            item_level: row.item_level.clamp(1, 70) as u16,
            effects,
        });
    }
    for (row, hint) in &item_rows {
        item_names.insert(row.hash, row.name.clone());
        item_types.insert(row.hash, row.item_type_hash);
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
        let row = &row;
        if is_junk(&row.name) {
            continue;
        }
        let Some(slot) = equip_slot(&types, row.item_type_hash) else {
            continue;
        };
        let lower = row.name.to_ascii_lowercase();
        let Some(loc) = names.get(&lower).map(|s| s.trim().to_string()) else {
            continue;
        };
        if loc.is_empty() || loc.contains('{') {
            continue;
        }
        if let Some(&i) = seen_names.get(&loc) {
            // Same item under another id (difficulty / season copies).
            by_hash.insert(row.hash, i);
            continue;
        }
        let stats_ok = match slot {
            0 => row.weapon_dmg_min > 0.0,
            1..=8 => row.armor_min > 0.0 || slot == 1,
            _ => true,
        };
        items_cov.add(stats_ok, || row.name.clone());
        if !stats_ok {
            continue;
        }
        let rarity_hint = if row.name.starts_with("Set_") || row.name.contains("_Set_") {
            3
        } else {
            *hint
        };
        let idx = items.len();
        seen_names.insert(loc.clone(), idx);
        by_hash.insert(row.hash, idx);
        items.push(ItemData {
            id: row.name.clone(),
            name: loc,
            actor_sno: row.actor_sno,
            slot,
            rarity_hint,
            item_level: row.item_level.clamp(1, 70) as u16,
            req_level: row.required_level.clamp(1, 70) as u16,
            base_gold: row.base_gold.max(25),
            dmg_min: row.weapon_dmg_min,
            dmg_max: row.weapon_dmg_min + row.weapon_dmg_delta,
            aps: if row.attacks_per_sec > 0.0 {
                row.attacks_per_sec
            } else {
                1.3
            },
            armor: row.armor_min + row.armor_delta * 0.5,
            type_hashes: type_chain(&types, row.item_type_hash),
            usable: slot != 0 || one_hand_melee(&types, row.item_type_hash),
        });
    }

    // Affixes.
    let legendary_hash = gbid_hash("LegendaryOnly");
    let mut affix_cov = Category::new("affixes");
    let mut affixes = Vec::new();
    let mut affix_by_hash: HashMap<i32, String> = HashMap::new();
    for row in &affix_rows {
        if row.specs.is_empty() || is_junk(&row.name) {
            continue;
        }
        let a = affix_data(row, legendary_hash);
        affix_cov.add(a.is_some(), || {
            format!(
                "{} (attr {})",
                row.name,
                row.specs.first().map_or(-1, |s| s.attribute)
            )
        });
        if let Some(a) = a {
            affix_by_hash.insert(row.hash, a.id.clone());
            affixes.push(a);
        }
    }

    // Recipes.
    let mut smith_cov = Category::new("recipes_blacksmith");
    let mut jeweler_cov = Category::new("recipes_jeweler");
    let mut mystic_cov = Category::new("recipes_mystic");
    let mut excluded = Category::new("excluded_recipes");
    let mut recipes = Vec::new();
    let mut gem_recipes = Vec::new();
    for (row, art) in &recipe_rows {
        if row.recipe_sno <= 0 || row.ingredients.is_empty() {
            continue; // artisan training levels
        }
        let rec = arc
            .read_sno(row.recipe_sno)
            .ok()
            .and_then(|b| RecipeRecord::parse(&b).ok());
        // Gem combines.
        if let Some(to) = rec.as_ref().and_then(|r| gem_by_hash.get(&r.item)) {
            let mut from = None;
            let mut breath = 0;
            let mut ok = true;
            for (g, n) in &row.ingredients {
                if let Some(id) = gem_by_hash.get(g) {
                    ok &= from.is_none();
                    from = Some((id.clone(), *n));
                } else if item_names.get(g).and_then(|n| material_slot(n)) == Some(4) {
                    breath += n;
                } else {
                    ok = false;
                }
            }
            let ok = ok && from.is_some();
            jeweler_cov.add(ok, || row.name.clone());
            if let (Some((from, count)), true) = (from, ok) {
                gem_recipes.push(GemRecipeData {
                    id: row.name.clone(),
                    from,
                    count,
                    gold: row.gold,
                    to: to.clone(),
                    breath,
                });
            }
            continue;
        }
        // Outside the campaign: follower gear, adventure-mode / secret-level reagents.
        let follower = rec
            .as_ref()
            .and_then(|r| item_types.get(&r.item))
            .is_some_and(|&t| {
                type_chain(&types, t).iter().any(|h| {
                    types
                        .get(h)
                        .is_some_and(|r| r.name.to_ascii_lowercase().contains("follower"))
                })
            });
        let foreign_reagent = row.ingredients.iter().any(|(g, _)| {
            item_names
                .get(g)
                .is_some_and(|n| material_slot(n).is_none() && !gem_by_hash.contains_key(g))
        });
        if follower || foreign_reagent {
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
        let result = rec.as_ref().and_then(|r| by_hash.get(&r.item)).copied();
        let mut materials = [0u32; 5];
        let mut gem_cost: Vec<(String, u32)> = Vec::new();
        let mut mats_ok = true;
        for &(g, n) in &row.ingredients {
            if let Some(id) = gem_by_hash.get(&g) {
                gem_cost.push((id.clone(), n));
                continue;
            }
            match item_names.get(&g).and_then(|n| material_slot(n)) {
                Some(i) => materials[i] += n,
                None => mats_ok = false,
            }
        }
        let ok = result.is_some() && mats_ok;
        let cov = match *art {
            artisan::JEWELER => &mut jeweler_cov,
            artisan::MYSTIC => &mut mystic_cov,
            _ => &mut smith_cov,
        };
        cov.add(ok, || row.name.clone());
        let (Some(ri), Some(rec), true) = (result, rec, mats_ok) else {
            continue;
        };
        let item = &items[ri];
        let rarity = if item.rarity_hint >= 3 {
            item.rarity_hint
        } else if materials[3] > 0 {
            4
        } else if materials[2] > 0 {
            2
        } else {
            1
        };
        recipes.push(RecipeData {
            id: row.name.clone(),
            name: item.name.clone(),
            artisan: *art,
            slot: item.slot,
            rarity,
            level: item.req_level.max(item.item_level.min(70)),
            gold: row.gold,
            materials,
            gems: gem_cost,
            result: item.id.clone(),
            fixed_affixes: rec
                .fixed_affixes
                .iter()
                .filter_map(|h| affix_by_hash.get(h).cloned())
                .collect(),
        });
    }
    Economy {
        items,
        affixes,
        recipes,
        gems,
        gem_recipes,
        coverage: vec![
            items_cov,
            affix_cov,
            gem_cov,
            smith_cov,
            jeweler_cov,
            mystic_cov,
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
