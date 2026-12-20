//! Parser for SNO `GameBalance` records (version 2469).
//!
//! Covers items, item types, affixes, rare names, characters (all 7 heroes),
//! experience/monster-level curves, difficulty handicaps, monster affixes, and recipes.

use crate::{
    read_f32, read_fixed_str, read_i32, read_sno_header, read_u32, FormatError, Result, SerData,
};

pub const EXPECTED_GAMEBALANCE_VERSION: u32 = 2469;

pub mod gb_type {
    pub const ITEM_TYPES: i32 = 1;
    pub const ITEMS: i32 = 2;
    pub const EXPERIENCE: i32 = 3;
    pub const HIRELINGS: i32 = 4;
    pub const MONSTER_LEVELS: i32 = 5;
    pub const HEROES: i32 = 7;
    pub const AFFIXES: i32 = 8;
    pub const INVENTORY: i32 = 9;
    pub const RARE_NAMES: i32 = 16;
    pub const MONSTER_AFFIXES: i32 = 18;
    pub const MONSTER_NAMES: i32 = 19;
    pub const HANDICAP_LEVELS: i32 = 28;
    pub const ITEM_LEVELS: i32 = 29;
    pub const RECIPES: i32 = 32;
    pub const SET_ITEM_BONUSES: i32 = 33;
    pub const POWER_FORMULA_TABLES: i32 = 36;
    pub const SOCKETED_EFFECTS: i32 = 21;
}

const ITEM_TYPE_STRIDE: usize = 336;
const ITEM_STRIDE: usize = 1408;
const ITEM_LEVEL_STRIDE: usize = 16;
const SET_BONUS_STRIDE: usize = 464;
const BALANCE_HEADER_SIZE: usize = 0x238;
const EXP_STRIDE: usize = 496;
const MONSTER_LEVEL_STRIDE: usize = 240;
const HERO_STRIDE: usize = 504;
const AFFIX_STRIDE: usize = 784;
const RARE_NAME_STRIDE: usize = 280;
const MONSTER_AFFIX_STRIDE: usize = 904;
const MONSTER_NAME_STRIDE: usize = 400;
const HANDICAP_STRIDE: usize = 32;
const RECIPE_STRIDE: usize = 336;
const SOCKETED_EFFECT_STRIDE: usize = 1416;

/// Lowercase ASCII multiplicative hash (`h = h * 33 + c`) used for `GameBalance` IDs (GBID).
pub fn gbid_hash(name: &str) -> i32 {
    let mut h: u32 = 0;
    for &b in name.as_bytes() {
        h = h
            .wrapping_mul(0x21)
            .wrapping_add(b.to_ascii_lowercase() as u32);
    }
    h as i32
}

#[derive(Clone, Debug)]
pub struct ItemTypeRow {
    pub name: String,
    pub hash: i32,
    pub parent_hash: i32,
    pub flags: i32,
    pub equip_slots: [i32; 4],
}

/// Type 29 is shared by `ItemRequiredLevels` and `ItemSalvageLevels`.
/// Identify the table by its TOC entry. The four columns have no labels here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemLevelRow {
    /// One-based position in the source table.
    pub level: u32,
    /// Signed references in source order. `-1` is empty. These are not quantities.
    pub references: [i32; 4],
}

#[derive(Clone, Debug)]
pub struct ItemRow {
    pub name: String,
    pub hash: i32,
    pub actor_sno: i32,
    pub item_type_hash: i32,
    pub flags: i32,
    pub item_level: i32,
    pub base_gold: u32,
    pub required_level: i32,
    /// Adjacent level field, distinct from the equip requirement on some rows.
    pub level_154: i32,
    /// Two independent counted (item GBID, quantity) lists at 0x470 and 0x4a4.
    /// None means malformed. The direction of these transfers is unknown.
    pub material_lists: [Option<Vec<(i32, u32)>>; 2],
    /// Populated slots in the first inline attribute block, in source order.
    /// A missing or unsupported expression keeps its slot with a `None` range.
    pub inline_specs: Vec<AffixSpec>,
    /// Parallel signed group and level columns. -1 is the empty group sentinel.
    pub affix_slots: [(i32, i32); 6],
    /// Deferred references to a separate GameBalance table, in inline slot order.
    pub curve_rolls: Vec<ItemCurveRoll>,
    pub weapon_dmg_min: f32,
    pub weapon_dmg_delta: f32,
    pub attacks_per_sec: f32,
    pub armor_min: f32,
    pub armor_delta: f32,
    pub power_sno: i32,
    /// Base item GBID a legendary / set item inherits its base stats from (`-1` none).
    pub base_item: i32,
    /// Signed GBID of the set header in type 33, or -1 for no membership.
    pub set_id: i32,
}

/// Type 33 uses header rows followed by zero or more independently keyed
/// tiers. Only a positive piece requirement declares an active tier.
#[derive(Clone, Debug)]
pub struct SetBonusRow {
    pub name: String,
    pub hash: i32,
    pub parent: i32,
    pub pieces: i32,
    pub specs: Vec<AffixSpec>,
}

const CURVE_NAME_BYTES: usize = 1024;
const CURVE_CELLS: usize = 76;
const CURVE_STRIDE: usize = CURVE_NAME_BYTES + 4 * CURVE_CELLS;

/// Named arrays indexed by the level itself, including a cell at index zero.
/// Rows are keyed by name, not by position in a particular installation.
#[derive(Clone, Debug)]
pub struct PowerFormulaTables {
    rows: std::collections::BTreeMap<String, [f32; CURVE_CELLS]>,
}

impl PowerFormulaTables {
    fn parse(buf: &[u8]) -> Result<Self> {
        let slot = SerData::read(buf, 0x10 + 0x198)?;
        let data = slot.slice(buf)?;
        let (chunks, tail) = data.as_chunks::<CURVE_STRIDE>();
        if slot.offset as usize != BALANCE_HEADER_SIZE
            || chunks.is_empty()
            || !tail.is_empty()
            || buf.len() != 0x10 + BALANCE_HEADER_SIZE + data.len()
        {
            return Err(FormatError::Invalid(
                "invalid power formula table bounds".into(),
            ));
        }
        let mut rows = std::collections::BTreeMap::new();
        for chunk in chunks {
            let key = read_fixed_str(chunk, 0, CURVE_NAME_BYTES)?;
            let mut cells = [0.; CURVE_CELLS];
            for (index, cell) in cells.iter_mut().enumerate() {
                *cell = read_f32(chunk, CURVE_NAME_BYTES + index * 4)?;
            }
            if key.is_empty()
                || key.len() >= CURVE_NAME_BYTES
                || !key.is_ascii()
                || rows.insert(key, cells).is_some()
            {
                return Err(FormatError::Invalid(
                    "invalid or duplicate formula table name".into(),
                ));
            }
        }
        Ok(Self { rows })
    }

    pub fn value(&self, name: &str, index: usize) -> Option<f32> {
        self.rows
            .get(name)?
            .get(index)
            .copied()
            .filter(|v| v.is_finite())
    }
}

/// A complete Rand(Table(...)/k, Table(...)/k) expression. Only the observed
/// typed item inputs are allowed. Unresolved expressions never become zeroes.
#[derive(Clone, Debug)]
pub struct ItemCurveRoll {
    pub slot: usize,
    /// A literal index, or None for the item-level input (reference 2).
    pub literal_level: Option<usize>,
    tables: [&'static str; 2],
    divisors: [f32; 2],
}

impl ItemCurveRoll {
    fn parse(code: &[u8], spec: &AffixSpec, slot: usize) -> Option<Self> {
        // In v2469 the table references follow the named LegendaryProcDmg
        // input. Check both the destination property and the input pair.
        let (ids, tables) = match (spec.attribute, spec.param) {
            (214, 0) => ([103, 104], ["OffhandDmgMinMin", "OffhandDmgMinMax"]),
            (212, 0) => ([105, 106], ["OffhandDmgDeltaMin", "OffhandDmgDeltaMax"]),
            (277, -1) => ([107, 108], ["ShieldBlockMinMin", "ShieldBlockMinMax"]),
            (278, -1) => ([109, 110], ["ShieldBlockDeltaMin", "ShieldBlockDeltaMax"]),
            (339, 0) | (1149 | 1150, -1) => ([102, 102], ["LegendaryProcDmg"; 2]),
            _ => return None,
        };
        let (words, tail) = code.as_chunks::<4>();
        if !tail.is_empty() {
            return None;
        }
        let mut words = words.iter().map(|w| i32::from_le_bytes(*w)).peekable();
        let mut levels = [None; 2];
        let mut divisors = [1.; 2];
        for i in 0..2 {
            if !words.by_ref().take(5).eq([5, ids[i], 0, 0, 0]) {
                return None;
            }
            levels[i] = match words.next()? {
                5 if words.by_ref().take(4).eq([2, 0, 0, 0]) => None,
                6 => {
                    let level = f32::from_bits(words.next()? as u32);
                    if !(1.0..CURVE_CELLS as f32).contains(&level) || level.fract() != 0. {
                        return None;
                    }
                    Some(level as usize)
                }
                _ => return None,
            };
            if !words.by_ref().take(2).eq([1, 11]) {
                return None;
            }
            if words.next_if_eq(&6).is_some() {
                let k = f32::from_bits(words.next()? as u32);
                if !k.is_finite() || k <= 0. || words.next()? != 14 {
                    return None;
                }
                divisors[i] = k;
            }
        }
        (levels[0] == levels[1] && words.eq([1, 4, 0])).then_some(Self {
            slot,
            literal_level: levels[0],
            tables,
            divisors,
        })
    }

    fn range(&self, curves: &PowerFormulaTables, item_level: i32) -> Option<(f32, f32)> {
        let level = self
            .literal_level
            .or_else(|| usize::try_from(item_level).ok())?;
        if level == 0 {
            return None;
        }
        let lo = curves.value(self.tables[0], level)? / self.divisors[0];
        let hi = curves.value(self.tables[1], level)? / self.divisors[1];
        // Empty cells at the end of shorter curves are zero-filled.
        (lo > 0. && lo <= hi && hi.is_finite()).then_some((lo, hi))
    }
}

impl ItemRow {
    /// Bind after all tables have been read so TOC order cannot affect rolls.
    /// Reference 2 is interpreted as the template item level, never hero level.
    pub fn resolve_curves(&mut self, curves: &PowerFormulaTables) {
        for roll in &self.curve_rolls {
            if let Some(spec) = self.inline_specs.get_mut(roll.slot) {
                spec.range = roll.range(curves, self.item_level);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExperienceRow {
    pub level: u32,
    pub exp_to_next: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct MonsterLevelRow {
    pub level: u32,
    pub hp_base: f32,
    pub damage_base: f32,
}

#[derive(Clone, Debug)]
pub struct CharacterRow {
    pub name: String,
    pub hash: i32,
    pub actor_male_sno: i32,
    pub actor_female_sno: i32,
    pub skillkit_sno: i32,
    pub base_str: f32,
    pub base_dex: f32,
    pub base_int: f32,
    pub base_vit: f32,
    pub base_life: f32,
    pub life_per_level: f32,
    pub primary_resource_max: f32,
    /// Only the known primary/secondary pair with a level-independent cap.
    pub hunter_resources: Option<HunterResources>,
}

#[derive(Clone, Debug)]
pub struct AffixRow {
    pub name: String,
    pub hash: i32,
    pub affix_type: i32,
    pub affix_level: i32,
    /// Item level range the affix rolls on.
    pub ilvl_min: i32,
    pub ilvl_max: i32,
    /// Affix group GBID: one affix per group per item.
    pub group: i32,
    /// A second selector used by item slots spanning several primary groups.
    pub family: i32,
    /// Item type GBIDs (or pseudo types such as `LegendaryOnly`) the affix applies to.
    pub item_types: Vec<i32>,
    /// Attribute modifiers: `(attribute id, param, value range)`.
    pub specs: Vec<AffixSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AffixSpec {
    pub attribute: i32,
    pub param: i32,
    /// Formula range (`None` when the formula uses an unsupported op).
    pub range: Option<(f32, f32)>,
}

/// Evaluate a compiled affix formula into its `(min, max)` range. Ops: `6 f32` push,
/// `1 4` call `Rand(a, b)`, `11..14` add / sub / mul / div, `0` end.
pub fn eval_affix_formula(code: &[u8]) -> Option<(f32, f32)> {
    // Each Rand is independent. Evaluating the whole expression twice with
    // synchronized rolls loses extrema for subtraction and mixed-sign products.
    let mut stack: Vec<(f32, f32)> = Vec::new();
    let mut i = 0;
    loop {
        let op = read_i32(code, i).ok()?;
        i += 4;
        let range = match op {
            0 if stack.len() == 1 && i == code.len() => return stack.pop(),
            6 => {
                let value = read_f32(code, i).ok()?;
                i += 4;
                (value, value)
            }
            1 if read_i32(code, i).ok()? == 4 => {
                i += 4;
                let b = stack.pop()?;
                let a = stack.pop()?;
                (a.0.min(b.0), a.1.max(b.1))
            }
            11..=14 => {
                let (lo, hi) = stack.pop()?;
                let (a, b) = stack.pop()?;
                match op {
                    11 => (a + lo, b + hi),
                    12 => (a - hi, b - lo),
                    14 if lo <= 0.0 && hi >= 0.0 => return None,
                    _ => {
                        let f = |x: f32, y: f32| if op == 13 { x * y } else { x / y };
                        let v = [f(a, lo), f(a, hi), f(b, lo), f(b, hi)];
                        (
                            v.into_iter().fold(f32::INFINITY, f32::min),
                            v.into_iter().fold(f32::NEG_INFINITY, f32::max),
                        )
                    }
                }
            }
            _ => return None,
        };
        if !range.0.is_finite() || !range.1.is_finite() {
            return None;
        }
        stack.push(range);
    }
}

fn read_spec(buf: &[u8], row: &[u8], base: usize) -> Result<AffixSpec> {
    read_spec_after(buf, row, base, 0).map(|(spec, _)| spec)
}

fn read_spec_after<'a>(
    buf: &'a [u8],
    row: &[u8],
    base: usize,
    start_offset: usize,
) -> Result<(AffixSpec, Option<&'a [u8]>)> {
    let offset = read_i32(row, base + 16)?;
    let size = read_i32(row, base + 20)?;
    let code = (offset > 0 && offset as usize >= start_offset && size > 0)
        .then(|| {
            let start = 0x10usize.checked_add(offset as usize)?;
            buf.get(start..start.checked_add(size as usize)?)
        })
        .flatten();
    Ok((
        AffixSpec {
            attribute: read_i32(row, base)?,
            param: read_i32(row, base + 4)?,
            range: code.and_then(eval_affix_formula),
        },
        code,
    ))
}

/// What a gem grants when socketed into an item type (`SocketedEffects`).
#[derive(Clone, Debug)]
pub struct SocketedEffectRow {
    pub gem: i32,
    pub item_type: i32,
    pub spec: AffixSpec,
}

/// A crafting recipe row (`RecipesBlacksmith` / `RecipesJeweler` / `RecipesMystic`).
#[derive(Clone, Debug)]
pub struct RecipeRow {
    pub name: String,
    pub hash: i32,
    pub recipe_sno: i32,
    pub artisan_level: i32,
    pub level: i32,
    pub gold: u32,
    /// `(ingredient item GBID, count)`.
    pub ingredients: Vec<(i32, u32)>,
}

/// `Recipe` SNO (group 49): what a recipe makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeRecord {
    pub sno_id: i32,
    /// Result item GBID.
    pub item: i32,
    /// Active fixed affix GBIDs in declared slot order.
    pub fixed_affixes: Vec<i32>,
    /// Random affixes rolled on top.
    pub random_affixes: i32,
}

impl RecipeRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        let w = |i: usize| read_i32(buf, 0x10 + i * 4);
        let item = w(3)?;
        if matches!(item, 0 | -1) {
            return Err(FormatError::Invalid("missing recipe result GBID".into()));
        }
        // Only v35 has a verified fixed-slot count. Trailing slots frequently
        // contain valid but inactive IDs. Never promote them into a recipe.
        let count = if version == 35 { w(4)? } else { 6 };
        if !(0..=6).contains(&count) {
            return Err(FormatError::Invalid(format!(
                "invalid fixed affix count {count}"
            )));
        }
        let mut fixed = Vec::new();
        for i in 0..count as usize {
            let v = w(5 + i)?;
            if v != -1 && v != 0 && !fixed.contains(&v) {
                fixed.push(v);
            } else if version == 35 {
                return Err(FormatError::Invalid(format!(
                    "empty or duplicate fixed affix slot {i}"
                )));
            }
        }
        let random_affixes = w(11)?;
        if random_affixes < 0 {
            return Err(FormatError::Invalid("negative recipe affix count".into()));
        }
        Ok(Self {
            sno_id,
            item,
            fixed_affixes: fixed,
            random_affixes,
        })
    }
}

#[derive(Clone, Debug)]
pub struct NamedRow {
    pub name: String,
    pub hash: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct HandicapRow {
    pub index: u32,
    pub hp_mult: f32,
    pub dmg_mult: f32,
    pub xp_bonus: f32,
    pub gold_bonus: f32,
}

#[derive(Clone, Debug)]
pub enum GameBalanceTable {
    ItemTypes(Vec<ItemTypeRow>),
    Items(Vec<ItemRow>),
    Experience(Vec<ExperienceRow>),
    MonsterLevels(Vec<MonsterLevelRow>),
    Heroes(Vec<CharacterRow>),
    Affixes(Vec<AffixRow>),
    RareNames(Vec<NamedRow>),
    MonsterAffixes(Vec<NamedRow>),
    MonsterNames(Vec<NamedRow>),
    HandicapLevels(Vec<HandicapRow>),
    ItemLevels(Vec<ItemLevelRow>),
    PowerFormulaTables(PowerFormulaTables),
    SetItemBonuses(Vec<SetBonusRow>),
    Recipes(Vec<RecipeRow>),
    SocketedEffects(Vec<SocketedEffectRow>),
    Other { gb_type: i32, table_bytes: usize },
}

#[derive(Clone, Debug)]
pub struct GameBalance {
    pub version: u32,
    pub sno_id: i32,
    pub gb_type: i32,
    pub table: GameBalanceTable,
}

/// Hero resource slots at 0x130/0x134 index the same resources as the
/// attribute parameters. A default cap alone is also present on single-pool heroes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HunterResources {
    pub hatred_regen: f32,
    pub discipline_max: f32,
    pub discipline_regen: f32,
}

fn discipline_fields(row: &[u8]) -> Option<HunterResources> {
    if read_i32(row, 0x130).ok()? != 5
        || read_i32(row, 0x134).ok()? != 6
        || read_f32(row, 0x16c).ok()? != 0.
        || read_f32(row, 0x178).ok()? != 0.
    {
        return None;
    }
    let limit = read_f32(row, 0x174).ok()?;
    let regen = read_f32(row, 0x17c).ok()?;
    let hatred_regen = read_f32(row, 0x170).ok()?;
    (limit.is_finite()
        && limit > 0.
        && regen.is_finite()
        && regen >= 0.
        && hatred_regen.is_finite()
        && hatred_regen >= 0.)
        .then_some(HunterResources {
            hatred_regen,
            discipline_max: limit,
            discipline_regen: regen,
        })
}

impl GameBalance {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x24 {
            return Err(FormatError::Invalid("GameBalance SNO too short".into()));
        }
        let kind = read_i32(buf, 0x10 + 0x0C)?;
        if matches!(
            kind,
            gb_type::ITEMS
                | gb_type::ITEM_LEVELS
                | gb_type::POWER_FORMULA_TABLES
                | gb_type::SET_ITEM_BONUSES
        ) && version != EXPECTED_GAMEBALANCE_VERSION
        {
            return Err(FormatError::Unsupported(format!(
                "GameBalance type {kind} version {version}"
            )));
        }
        let table = match kind {
            gb_type::ITEM_TYPES => {
                let data = read_slot(buf, 0x18)?;
                let mut rows = Vec::with_capacity(data.len() / ITEM_TYPE_STRIDE);
                for chunk in data.as_chunks::<ITEM_TYPE_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    let hash = gbid_hash(&name);
                    let parent_hash = read_i32(chunk, 0x108)?;
                    let flags = read_i32(chunk, 0x110)?;
                    let equip_slots = [
                        read_i32(chunk, 0x11C)?,
                        read_i32(chunk, 0x120)?,
                        read_i32(chunk, 0x124)?,
                        read_i32(chunk, 0x128)?,
                    ];
                    rows.push(ItemTypeRow {
                        name,
                        hash,
                        parent_hash,
                        flags,
                        equip_slots,
                    });
                }
                GameBalanceTable::ItemTypes(rows)
            }
            gb_type::POWER_FORMULA_TABLES => {
                GameBalanceTable::PowerFormulaTables(PowerFormulaTables::parse(buf)?)
            }
            gb_type::ITEM_LEVELS => {
                let slot = SerData::read(buf, 0x10 + 0x148)?;
                let data = slot.slice(buf)?;
                let (chunks, tail) = data.as_chunks::<ITEM_LEVEL_STRIDE>();
                // This table is a flat array with no trailing formula payload.
                if slot.offset as usize != BALANCE_HEADER_SIZE
                    || chunks.is_empty()
                    || !tail.is_empty()
                    || buf.len() != 0x10 + BALANCE_HEADER_SIZE + data.len()
                {
                    return Err(FormatError::Invalid(
                        "invalid item level table bounds".into(),
                    ));
                }
                let mut rows = Vec::with_capacity(chunks.len());
                for (index, chunk) in chunks.iter().enumerate() {
                    rows.push(ItemLevelRow {
                        level: index as u32 + 1,
                        references: [
                            read_i32(chunk, 0)?,
                            read_i32(chunk, 4)?,
                            read_i32(chunk, 8)?,
                            read_i32(chunk, 12)?,
                        ],
                    });
                }
                GameBalanceTable::ItemLevels(rows)
            }
            gb_type::ITEMS => {
                let slot = SerData::read(buf, 0x10 + 0x28)?;
                let data = slot.slice(buf)?;
                let formula_start = slot.offset as usize + data.len();
                let mut rows = Vec::with_capacity(data.len() / ITEM_STRIDE);
                for chunk in data.as_chunks::<ITEM_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    let hash = gbid_hash(&name);
                    let (inline_specs, curve_rolls) = item_specs(buf, chunk, formula_start)?;
                    let mut affix_slots = [(-1, 0); 6];
                    if version == EXPECTED_GAMEBALANCE_VERSION {
                        for (i, slot) in affix_slots.iter_mut().enumerate() {
                            *slot = (
                                read_i32(chunk, 0x3e8 + 4 * i)?,
                                read_i32(chunk, 0x400 + 4 * i)?,
                            );
                        }
                    }
                    rows.push(ItemRow {
                        name,
                        hash,
                        actor_sno: read_i32(chunk, 0x108)?,
                        item_type_hash: read_i32(chunk, 0x10C)?,
                        flags: read_i32(chunk, 0x110)?,
                        item_level: read_i32(chunk, 0x11C)?.max(0),
                        base_gold: read_i32(chunk, 0x13C)?.max(0) as u32,
                        // 0x144 scales past the hero level cap (often 2–3 times the
                        // item level). The equip requirement belongs to the level pair.
                        required_level: read_i32(chunk, 0x150)?.max(0),
                        level_154: read_i32(chunk, 0x154)?,
                        material_lists: [0x470, 0x4a4].map(|base| item_materials(chunk, base)),
                        inline_specs,
                        affix_slots,
                        curve_rolls,
                        weapon_dmg_min: finite_pos(read_f32(chunk, 0x1BC)?),
                        weapon_dmg_delta: finite_pos(read_f32(chunk, 0x1C0)?),
                        attacks_per_sec: finite_pos(read_f32(chunk, 0x1CC)?),
                        armor_min: finite_pos(read_f32(chunk, 0x1D0)?),
                        armor_delta: finite_pos(read_f32(chunk, 0x1D4)?),
                        power_sno: read_i32(chunk, 0x1D8)?,
                        base_item: read_i32(chunk, 0x170)?,
                        set_id: read_i32(chunk, 0x174)?,
                    });
                }
                GameBalanceTable::Items(rows)
            }
            gb_type::EXPERIENCE => {
                let data = read_slot(buf, 0x38)?;
                let mut rows = Vec::with_capacity(data.len() / EXP_STRIDE);
                for (i, chunk) in data.as_chunks::<EXP_STRIDE>().0.iter().enumerate() {
                    rows.push(ExperienceRow {
                        level: (i + 1) as u32,
                        exp_to_next: read_u32(chunk, 0)?,
                    });
                }
                GameBalanceTable::Experience(rows)
            }
            gb_type::MONSTER_LEVELS => {
                let data = read_slot(buf, 0x68)?;
                let mut rows = Vec::with_capacity(data.len() / MONSTER_LEVEL_STRIDE);
                for (i, chunk) in data
                    .as_chunks::<MONSTER_LEVEL_STRIDE>()
                    .0
                    .iter()
                    .enumerate()
                {
                    let hp_base = finite_pos(read_f32(chunk, 5 * 4)?);
                    let damage_base = finite_pos(read_f32(chunk, 11 * 4)?);
                    rows.push(MonsterLevelRow {
                        level: (i + 1) as u32,
                        hp_base,
                        damage_base,
                    });
                }
                GameBalanceTable::MonsterLevels(rows)
            }
            gb_type::HEROES => {
                let data = read_slot(buf, 0x88)?;
                let mut rows = Vec::with_capacity(data.len() / HERO_STRIDE);
                for chunk in data.as_chunks::<HERO_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    let hash = gbid_hash(&name);
                    let primary_res = finite_pos(read_f32(chunk, 0x168)?);
                    rows.push(CharacterRow {
                        hunter_resources: discipline_fields(chunk),
                        name,
                        hash,
                        actor_male_sno: read_i32(chunk, 0x108)?,
                        actor_female_sno: read_i32(chunk, 0x10C)?,
                        skillkit_sno: read_i32(chunk, 0x120)?,
                        base_str: finite_pos(read_f32(chunk, 0x144)?).max(1.0),
                        base_dex: finite_pos(read_f32(chunk, 0x148)?).max(1.0),
                        base_int: finite_pos(read_f32(chunk, 0x14C)?).max(1.0),
                        base_vit: finite_pos(read_f32(chunk, 0x150)?).max(1.0),
                        base_life: finite_pos(read_f32(chunk, 0x154)?).max(10.0),
                        life_per_level: finite_pos(read_f32(chunk, 0x158)?),
                        primary_resource_max: if primary_res > 0.0 {
                            primary_res
                        } else {
                            100.0
                        },
                    });
                }
                GameBalanceTable::Heroes(rows)
            }
            gb_type::SET_ITEM_BONUSES => {
                let slot = SerData::read(buf, 0x10 + 0x168)?;
                let data = slot.slice(buf)?;
                let (chunks, tail) = data.as_chunks::<SET_BONUS_STRIDE>();
                if slot.offset as usize != BALANCE_HEADER_SIZE
                    || chunks.is_empty()
                    || !tail.is_empty()
                {
                    return Err(FormatError::Invalid(
                        "invalid set bonus table bounds".into(),
                    ));
                }
                let start = BALANCE_HEADER_SIZE + data.len();
                let mut rows = Vec::with_capacity(chunks.len());
                for chunk in chunks {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    let mut specs = Vec::new();
                    for base in (0x110..SET_BONUS_STRIDE).step_by(24) {
                        // Preserve a missing formula or an orphaned payload as an
                        // invalid slot. The consumer must reject a partial tier.
                        if read_i32(chunk, base)? != -1 || read_i32(chunk, base + 20)? != 0 {
                            specs.push(read_spec_after(buf, chunk, base, start)?.0);
                        }
                    }
                    rows.push(SetBonusRow {
                        hash: gbid_hash(&name),
                        name,
                        parent: read_i32(chunk, 0x108)?,
                        pieces: read_i32(chunk, 0x10c)?,
                        specs,
                    });
                }
                GameBalanceTable::SetItemBonuses(rows)
            }
            gb_type::AFFIXES => {
                let data = read_slot(buf, 0x78)?;
                let mut rows = Vec::with_capacity(data.len() / AFFIX_STRIDE);
                for chunk in data.as_chunks::<AFFIX_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    let mut item_types = Vec::new();
                    for k in 0..24 {
                        let v = read_i32(chunk, 0x194 + k * 4)?;
                        if v != 0 && v != -1 {
                            item_types.push(v);
                        }
                    }
                    // The second block holds the actual type restrictions for
                    // LegendaryOnly. Do not promote it to the ordinary roll pool.
                    if item_types.contains(&gbid_hash("LegendaryOnly")) {
                        for k in 0..24 {
                            let ty = read_i32(chunk, 0x1f4 + k * 4)?;
                            if !matches!(ty, -1 | 0) && !item_types.contains(&ty) {
                                item_types.push(ty);
                            }
                        }
                    }
                    let mut specs = Vec::new();
                    for k in 0..4 {
                        let spec = read_spec(buf, chunk, 0x260 + k * 24)?;
                        // A populated slot with a missing formula invalidates the
                        // entire affix. Keep it visible for coverage.
                        if spec.attribute != -1 {
                            specs.push(spec);
                        }
                    }
                    rows.push(AffixRow {
                        hash: gbid_hash(&name),
                        name,
                        affix_type: read_i32(chunk, 0x108)?,
                        affix_level: read_i32(chunk, 0x110)?.max(0),
                        ilvl_min: read_i32(chunk, 0x13C)?,
                        ilvl_max: read_i32(chunk, 0x140)?,
                        group: read_i32(chunk, 0x16C)?,
                        family: if version == EXPECTED_GAMEBALANCE_VERSION {
                            read_i32(chunk, 0x170)?
                        } else {
                            -1
                        },
                        item_types,
                        specs,
                    });
                }
                GameBalanceTable::Affixes(rows)
            }
            gb_type::RARE_NAMES => {
                GameBalanceTable::RareNames(parse_named(read_slot(buf, 0xC8)?, RARE_NAME_STRIDE)?)
            }
            gb_type::MONSTER_AFFIXES => GameBalanceTable::MonsterAffixes(parse_named(
                read_slot(buf, 0xD8)?,
                MONSTER_AFFIX_STRIDE,
            )?),
            gb_type::MONSTER_NAMES => GameBalanceTable::MonsterNames(parse_named(
                read_slot(buf, 0xE8)?,
                MONSTER_NAME_STRIDE,
            )?),
            gb_type::HANDICAP_LEVELS => {
                let data = read_slot(buf, 0x138)?;
                let mut rows = Vec::with_capacity(data.len() / HANDICAP_STRIDE);
                for (i, chunk) in data.as_chunks::<HANDICAP_STRIDE>().0.iter().enumerate() {
                    rows.push(HandicapRow {
                        index: i as u32,
                        hp_mult: finite_pos(read_f32(chunk, 0)?).max(1.0),
                        dmg_mult: finite_pos(read_f32(chunk, 4)?).max(1.0),
                        xp_bonus: finite_pos(read_f32(chunk, 12)?),
                        gold_bonus: finite_pos(read_f32(chunk, 16)?),
                    });
                }
                GameBalanceTable::HandicapLevels(rows)
            }
            gb_type::RECIPES => {
                let data = read_slot(buf, 0x1A8)?;
                let mut rows = Vec::with_capacity(data.len() / RECIPE_STRIDE);
                for chunk in data.as_chunks::<RECIPE_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    let n = read_i32(chunk, 0x11C)?;
                    let mut ingredients = Vec::new();
                    // Invalid costs invalidate this row, never just the affected debit.
                    if (1..=6).contains(&n) && read_i32(chunk, 0x118)? >= 0 {
                        for k in 0..n as usize {
                            let g = read_i32(chunk, 0x120 + k * 8)?;
                            let c = read_i32(chunk, 0x124 + k * 8)?;
                            if matches!(g, 0 | -1) || c <= 0 {
                                ingredients.clear();
                                break;
                            }
                            ingredients.push((g, c as u32));
                        }
                    }
                    rows.push(RecipeRow {
                        hash: gbid_hash(&name),
                        name,
                        recipe_sno: read_i32(chunk, 0x108)?,
                        artisan_level: read_i32(chunk, 0x110)?,
                        level: read_i32(chunk, 0x114)?,
                        gold: read_i32(chunk, 0x118)?.max(0) as u32,
                        ingredients,
                    });
                }
                GameBalanceTable::Recipes(rows)
            }
            gb_type::SOCKETED_EFFECTS => {
                let data = read_slot(buf, 0xF8)?;
                let mut rows = Vec::with_capacity(data.len() / SOCKETED_EFFECT_STRIDE);
                for chunk in data.as_chunks::<SOCKETED_EFFECT_STRIDE>().0 {
                    rows.push(SocketedEffectRow {
                        gem: read_i32(chunk, 0x108)?,
                        item_type: read_i32(chunk, 0x10C)?,
                        spec: read_spec(buf, chunk, 0x110)?,
                    });
                }
                GameBalanceTable::SocketedEffects(rows)
            }
            other => GameBalanceTable::Other {
                gb_type: other,
                table_bytes: buf.len().saturating_sub(0x248),
            },
        };
        Ok(Self {
            version,
            sno_id,
            gb_type: kind,
            table,
        })
    }
}

fn item_materials(row: &[u8], base: usize) -> Option<Vec<(i32, u32)>> {
    let count = read_i32(row, base).ok()?;
    if !(0..=6).contains(&count) {
        return None;
    }
    (0..count as usize)
        .map(|i| {
            let gbid = read_i32(row, base + 4 + i * 8).ok()?;
            let quantity = read_i32(row, base + 8 + i * 8).ok()?;
            (!matches!(gbid, 0 | -1) && quantity > 0).then_some((gbid, quantity as u32))
        })
        .collect()
}

fn item_specs(
    buf: &[u8],
    row: &[u8],
    formula_start: usize,
) -> Result<(Vec<AffixSpec>, Vec<ItemCurveRoll>)> {
    let mut specs = Vec::new();
    let mut rolls = Vec::new();
    for base in (0x1f8..0x378).step_by(24) {
        if read_i32(row, base)? == -1 {
            continue;
        }
        // Formula offsets are relative to the SNO body, after all item rows.
        let (spec, code) = read_spec_after(buf, row, base, formula_start)?;
        if spec.range.is_none() {
            if let Some(roll) = code.and_then(|c| ItemCurveRoll::parse(c, &spec, specs.len())) {
                rolls.push(roll);
            }
        }
        specs.push(spec);
    }
    Ok((specs, rolls))
}

fn read_slot(buf: &[u8], rel_offset: usize) -> Result<&[u8]> {
    let pos = 0x10 + rel_offset;
    if pos + 8 > buf.len() {
        return Ok(&[]);
    }
    let ser = SerData::read(buf, pos)?;
    ser.slice(buf)
}

fn parse_named(data: &[u8], stride: usize) -> Result<Vec<NamedRow>> {
    let mut rows = Vec::with_capacity(data.len() / stride);
    for chunk in data.chunks_exact(stride) {
        let name = read_fixed_str(chunk, 0, 256)?;
        if !name.is_empty() {
            rows.push(NamedRow {
                hash: gbid_hash(&name),
                name,
            });
        }
    }
    Ok(rows)
}

#[inline]
fn finite_pos(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    fn put(buf: &mut [u8], offset: usize, value: i32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn balance(kind: i32, slot: usize, size: usize) -> Vec<u8> {
        let mut buf = vec![0; 0x248 + size];
        put(&mut buf, 0, SNO_MAGIC as i32);
        put(&mut buf, 4, EXPECTED_GAMEBALANCE_VERSION as i32);
        put(&mut buf, 0x1c, kind);
        put(&mut buf, slot, 0x238);
        put(&mut buf, slot + 4, size as i32);
        buf
    }

    fn table_fixture(names: &[&str]) -> Vec<u8> {
        let mut buf = balance(36, 0x1a8, names.len() * CURVE_STRIDE);
        for (index, name) in names.iter().enumerate() {
            let start = 0x248 + index * CURVE_STRIDE;
            buf[start..start + name.len()].copy_from_slice(name.as_bytes());
            for level in 1..=3 {
                let v = (index * 10 + level) as f32;
                put(
                    &mut buf,
                    start + CURVE_NAME_BYTES + 4 * level,
                    v.to_bits() as i32,
                );
            }
        }
        buf
    }

    #[test]
    fn power_formula_table_needs_aligned_unique_rows_and_known_version() {
        let good = table_fixture(&["One", "Two"]);
        let GameBalanceTable::PowerFormulaTables(table) = GameBalance::parse(&good).unwrap().table
        else {
            panic!()
        };
        assert_eq!(table.value("Two", 3), Some(13.));
        assert_eq!(table.value("One", 76), None);
        assert_eq!(table.value("Missing", 1), None);
        assert!(GameBalance::parse(&table_fixture(&["One", "One"])).is_err());
        assert!(GameBalance::parse(&table_fixture(&[""])).is_err());
        assert!(GameBalance::parse(&good[..good.len() - 1]).is_err());
        for (offset, value) in [(4, 2000), (0x1a8, 32), (0x1ac, 1327)] {
            let mut bad = good.clone();
            put(&mut bad, offset, value);
            assert!(GameBalance::parse(&bad).is_err());
        }
    }

    #[test]
    fn indexed_roll_needs_both_names_same_level_and_exact_end() {
        let GameBalanceTable::PowerFormulaTables(mut table) =
            GameBalance::parse(&table_fixture(&[
                "OffhandDmgMinMin",
                "OffhandDmgMinMax",
                "LegendaryProcDmg",
            ]))
            .unwrap()
            .table
        else {
            panic!()
        };
        let spec = AffixSpec {
            attribute: 214,
            param: 0,
            range: None,
        };
        let code = [
            5, 103, 0, 0, 0, 5, 2, 0, 0, 0, 1, 11, 5, 104, 0, 0, 0, 5, 2, 0, 0, 0, 1, 11, 1, 4, 0,
        ];
        let parse = |code: &[i32]| {
            ItemCurveRoll::parse(
                &code
                    .iter()
                    .flat_map(|i| i.to_le_bytes())
                    .collect::<Vec<_>>(),
                &spec,
                0,
            )
        };
        let roll = parse(&code).unwrap();
        assert_eq!(roll.range(&table, 2), Some((2., 12.)));
        for i in [-1, 0, 4, 76] {
            assert_eq!(roll.range(&table, i), None);
        }
        for i in 0..code.len() {
            assert!(parse(&code[..i]).is_none());
        }
        for (i, value) in [
            (0, 6),
            (1, 107),
            (6, 3),
            (8, 1),
            (10, 0),
            (11, 10),
            (13, 105),
            (26, 5),
        ] {
            let mut bad = code;
            bad[i] = value;
            assert!(parse(&bad).is_none());
        }
        let f = |v: f32| v.to_bits() as i32;
        let mut fixed = [
            5,
            103,
            0,
            0,
            0,
            6,
            f(3.),
            1,
            11,
            5,
            104,
            0,
            0,
            0,
            6,
            f(3.),
            1,
            11,
            1,
            4,
            0,
        ];
        assert_eq!(parse(&fixed).unwrap().range(&table, 1), Some((3., 13.)));
        for bad in [1., 0., 1.5, f32::NAN] {
            fixed[6] = f(bad);
            assert!(parse(&fixed).is_none());
        }
        let scaled = [
            5,
            102,
            0,
            0,
            0,
            5,
            2,
            0,
            0,
            0,
            1,
            11,
            6,
            f(4.),
            14,
            5,
            102,
            0,
            0,
            0,
            5,
            2,
            0,
            0,
            0,
            1,
            11,
            6,
            f(2.),
            14,
            1,
            4,
            0,
        ]
        .map(i32::to_le_bytes);
        let spec = AffixSpec {
            attribute: 339,
            ..spec
        };
        let proc_roll = ItemCurveRoll::parse(scaled.as_flattened(), &spec, 0).unwrap();
        assert_eq!(proc_roll.range(&table, 2), Some((5.5, 11.)));
        table.rows.get_mut("OffhandDmgMinMax").unwrap()[2] = f32::NAN;
        assert_eq!(roll.range(&table, 2), None);
        table.rows.remove("OffhandDmgMinMax");
        assert_eq!(roll.range(&table, 3), None);
    }

    #[test]
    fn set_rows_keep_signed_links_and_reject_formula_offsets_inside_table() {
        let mut buf = balance(33, 0x178, 2 * SET_BONUS_STRIDE);
        let end = (buf.len() - 16) as i32;
        for (idx, row) in buf[0x248..]
            .as_chunks_mut::<SET_BONUS_STRIDE>()
            .0
            .iter_mut()
            .enumerate()
        {
            row[0] = b'A' + idx as u8;
            put(row, 0x108, if idx == 0 { -1 } else { -23 });
            put(row, 0x10c, if idx == 0 { 0 } else { 3 });
            for p in (0x110..SET_BONUS_STRIDE).step_by(24) {
                put(row, p, -1);
            }
        }
        let row = &mut buf[0x248 + SET_BONUS_STRIDE..];
        for (p, attr, offset, len) in [
            (0x110, 96, end, 12),
            (0x128, 126, end - 12, 12),
            (0x140, 203, end, 0),
            (0x1b8, -1, end, 12),
        ] {
            put(row, p, attr);
            put(row, p + 4, -1);
            put(row, p + 16, offset);
            put(row, p + 20, len);
        }
        buf.extend_from_slice(
            [6, 15f32.to_bits() as i32, 0]
                .map(i32::to_le_bytes)
                .as_flattened(),
        );
        let GameBalanceTable::SetItemBonuses(rows) = GameBalance::parse(&buf).unwrap().table else {
            panic!()
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].hash, gbid_hash("A"));
        assert!(rows[0].specs.is_empty());
        assert_eq!((rows[1].parent, rows[1].pieces), (-23, 3));
        assert_eq!(rows[1].specs.len(), 4);
        assert_eq!(rows[1].specs[0].range, Some((15., 15.)));
        assert_eq!(rows[1].specs[1].range, None);
        assert_eq!(rows[1].specs[2].range, None);
        assert_eq!(rows[1].specs[3].attribute, -1);
        for (p, v) in [(4, 1), (0x178, 0x220), (0x17c, 927)] {
            let mut malformed = buf.clone();
            put(&mut malformed, p, v);
            assert!(GameBalance::parse(&malformed).is_err());
        }
    }

    #[test]
    fn item_levels_keep_empty_rows_and_ordered_references() {
        let mut buf = balance(29, 0x158, 32);
        for (i, value) in [-1, -1, -1, -1, 13, -1, 17, 13].into_iter().enumerate() {
            put(&mut buf, 0x248 + i * 4, value);
        }
        let GameBalanceTable::ItemLevels(rows) = GameBalance::parse(&buf).unwrap().table else {
            panic!("expected item levels");
        };
        assert_eq!(
            rows,
            [
                ItemLevelRow {
                    level: 1,
                    references: [-1; 4]
                },
                ItemLevelRow {
                    level: 2,
                    references: [13, -1, 17, 13]
                },
            ]
        );
    }

    #[test]
    fn item_tables_reject_unknown_versions_and_bad_level_boundaries() {
        for kind in [gb_type::ITEMS, gb_type::ITEM_LEVELS] {
            let mut buf = balance(kind, 0x158, 16);
            put(&mut buf, 4, 1);
            assert!(matches!(
                GameBalance::parse(&buf),
                Err(FormatError::Unsupported(_))
            ));
        }
        for size in [0, 15, 17] {
            assert!(GameBalance::parse(&balance(29, 0x158, size)).is_err());
        }
        let mut buf = balance(29, 0x158, 16);
        for end in [0x15f, 0x248, buf.len() - 1] {
            assert!(GameBalance::parse(&buf[..end]).is_err());
        }
        buf.push(0);
        assert!(GameBalance::parse(&buf).is_err());
        for offset in [0, 0x228, 0x239, -1] {
            put(&mut buf, 0x158, offset);
            assert!(GameBalance::parse(&buf).is_err());
        }
    }

    #[test]
    fn item_fields_keep_levels_lists_and_incomplete_formulas_separate() {
        let mut buf = balance(2, 0x38, ITEM_STRIDE);
        let end = buf.len() - 0x10;
        let row = &mut buf[0x248..];
        row[0] = b'X';
        for (off, value) in [
            (0x11c, 33),
            (0x144, 99),
            (0x150, 31),
            (0x154, 32),
            (0x174, -345),
            (0x470, 2),
            (0x474, -7),
            (0x478, 3),
            (0x47c, 8),
            (0x480, 1),
            (0x4a4, 1),
            (0x4a8, 9),
            (0x4ac, 5),
        ] {
            put(row, off, value);
        }
        for base in (0x1f8..0x378).step_by(24) {
            put(row, base, -1);
        }
        for (base, offset) in [(0x1f8, end), (0x228, end - 12), (0x270, end + 4)] {
            put(row, base, 73);
            put(row, base + 4, -1);
            put(row, base + 16, offset as i32);
            put(row, base + 20, 12);
        }
        let code = [6, 7f32.to_bits() as i32, 0].map(i32::to_le_bytes);
        row[ITEM_STRIDE - 12..].copy_from_slice(code.as_flattened());
        buf.extend_from_slice(code.as_flattened());
        let parse = |bytes: &[u8]| {
            let GameBalanceTable::Items(mut rows) = GameBalance::parse(bytes).unwrap().table else {
                panic!("expected items");
            };
            rows.pop().unwrap()
        };
        let row = parse(&buf);
        assert_eq!(
            (row.item_level, row.required_level, row.level_154),
            (33, 31, 32)
        );
        assert_eq!(
            row.material_lists,
            [Some(vec![(-7, 3), (8, 1)]), Some(vec![(9, 5)])]
        );
        assert_eq!(row.set_id, -345);
        assert_eq!(row.inline_specs.len(), 3);
        assert_eq!(
            row.inline_specs[0],
            AffixSpec {
                attribute: 73,
                param: -1,
                range: Some((7., 7.))
            }
        );
        assert_eq!(row.inline_specs[1].range, None);
        assert_eq!(row.inline_specs[2].range, None);
        for (off, value) in [
            (0x470, -1),
            (0x470, 7),
            (0x47c, -1),
            (0x47c, 0),
            (0x480, 0),
            (0x480, -1),
        ] {
            let mut bad = buf.clone();
            put(&mut bad, 0x248 + off, value);
            assert_eq!(parse(&bad).material_lists, [None, Some(vec![(9, 5)])]);
        }
    }

    #[test]
    fn formula_bounds_respect_independent_rolls_and_invalid_code() {
        let eval = |words: &[i32]| {
            eval_affix_formula(
                &words
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect::<Vec<_>>(),
            )
        };
        let f = |v: f32| v.to_bits() as i32;
        assert_eq!(
            eval(&[6, f(1.), 6, f(4.), 1, 4, 6, f(2.), 6, f(3.), 1, 4, 12, 0]),
            Some((-2., 2.))
        );
        assert_eq!(eval(&[6, f(1.), 6, f(-2.), 6, f(2.), 1, 4, 14, 0]), None);
        assert_eq!(eval(&[6, f(2.), 6, f(3.), 0]), None);
        assert_eq!(eval(&[6, f(2.)]), None);
        assert_eq!(eval(&[6, f(f32::INFINITY), 0]), None);
    }

    #[test]
    fn recipe_v35_binds_only_declared_slots_without_compacting_holes() {
        let parse = |count: i32, slots: [i32; 6]| {
            let mut buf = [0u8; 88];
            buf[..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
            buf[4..8].copy_from_slice(&35u32.to_le_bytes());
            buf[0x1c..0x20].copy_from_slice(&17i32.to_le_bytes());
            buf[0x20..0x24].copy_from_slice(&count.to_le_bytes());
            for (dst, id) in buf[0x24..0x3c].as_chunks_mut::<4>().0.iter_mut().zip(slots) {
                dst.copy_from_slice(&id.to_le_bytes());
            }
            buf[0x3c..0x40].copy_from_slice(&4i32.to_le_bytes());
            RecipeRecord::parse(&buf)
        };
        let slots = [-24, 19, 21, 19, 0, -1];
        assert!(parse(0, slots).unwrap().fixed_affixes.is_empty());
        let rec = parse(2, slots).unwrap();
        assert_eq!(rec.fixed_affixes, [-24, 19]);
        assert_eq!(rec.random_affixes, 4);
        assert!(parse(4, slots).is_err());
        for bad in [0, -1, 7] {
            assert!(parse(2, [7, bad, 9, -1, -1, -1]).is_err());
        }
        for count in [-1, 7] {
            assert!(parse(count, slots).is_err());
        }
    }

    #[test]
    fn recipe_keeps_distinct_signed_ids_and_the_authored_random_count() {
        let mut buf = vec![0u8; 88];
        buf[..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&35u32.to_le_bytes());
        let put = |buf: &mut [u8], i: usize, value: i32| {
            buf[16 + i * 4..20 + i * 4].copy_from_slice(&value.to_le_bytes());
        };
        put(&mut buf, 0, 31);
        put(&mut buf, 3, -77);
        put(&mut buf, 4, 3);
        for (i, id) in [-23, 19, -24, 0, -1, 777].into_iter().enumerate() {
            put(&mut buf, 5 + i, id);
        }
        put(&mut buf, 11, 4);
        assert_eq!(
            RecipeRecord::parse(&buf).unwrap(),
            RecipeRecord {
                sno_id: 31,
                item: -77,
                fixed_affixes: vec![-23, 19, -24],
                random_affixes: 4,
            }
        );
        assert!(RecipeRecord::parse(&buf[..63]).is_err());
        put(&mut buf, 11, -1);
        assert!(RecipeRecord::parse(&buf).is_err());
        put(&mut buf, 11, 0);
        for id in [0, -1] {
            put(&mut buf, 3, id);
            assert!(RecipeRecord::parse(&buf).is_err());
        }
    }

    #[test]
    fn gbid_hash_matches_known_values() {
        assert_eq!(gbid_hash("Axe"), 109_694);
        assert_eq!(gbid_hash("axe"), gbid_hash("AXE"));
        assert_eq!(gbid_hash("Axe_1H_001"), 1_661_412_390);
    }

    #[test]
    fn secondary_resource_needs_both_indices_and_valid_static_values() {
        let mut row = [0u8; HERO_STRIDE];
        put(&mut row, 0x130, 5);
        put(&mut row, 0x174, 30f32.to_bits() as i32);
        put(&mut row, 0x17c, 1f32.to_bits() as i32);
        assert_eq!(discipline_fields(&row), None);
        put(&mut row, 0x134, 6);
        put(&mut row, 0x170, 4f32.to_bits() as i32);
        assert_eq!(
            discipline_fields(&row),
            Some(HunterResources {
                hatred_regen: 4.,
                discipline_max: 30.,
                discipline_regen: 1.
            })
        );
        for (at, val) in [
            (0x130, 4),
            (0x178, 1),
            (0x174, 0),
            (0x174, f32::NAN.to_bits() as i32),
            (0x17c, (-1f32).to_bits() as i32),
        ] {
            let mut invalid = row;
            put(&mut invalid, at, val);
            assert_eq!(discipline_fields(&invalid), None);
        }
    }

    #[test]
    fn parses_synthetic_items_and_heroes() {
        let table_off = 568usize;
        let mut buf = vec![0u8; 0x10 + table_off + ITEM_STRIDE];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_GAMEBALANCE_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&19754i32.to_le_bytes());
        buf[0x1C..0x20].copy_from_slice(&gb_type::ITEMS.to_le_bytes());
        buf[0x38..0x3C].copy_from_slice(&(table_off as u32).to_le_bytes());
        buf[0x3C..0x40].copy_from_slice(&(ITEM_STRIDE as u32).to_le_bytes());
        let row = &mut buf[0x10 + table_off..];
        row[..10].copy_from_slice(b"Axe_1H_001");
        row[0x108..0x10C].copy_from_slice(&3245i32.to_le_bytes());
        row[0x10C..0x110].copy_from_slice(&gbid_hash("Axe").to_le_bytes());
        row[0x11C..0x120].copy_from_slice(&5i32.to_le_bytes());
        row[0x13C..0x140].copy_from_slice(&120i32.to_le_bytes());
        row[0x1BC..0x1C0].copy_from_slice(&12.0f32.to_le_bytes());
        row[0x1C0..0x1C4].copy_from_slice(&6.0f32.to_le_bytes());
        row[0x1CC..0x1D0].copy_from_slice(&1.3f32.to_le_bytes());
        for (i, (group, level)) in [
            (-45i32, 5i32),
            (-1, 12),
            (23, 0),
            (76, 4),
            (-1, 0),
            (-27, 6),
        ]
        .into_iter()
        .enumerate()
        {
            row[0x3e8 + i * 4..0x3ec + i * 4].copy_from_slice(&group.to_le_bytes());
            row[0x400 + i * 4..0x404 + i * 4].copy_from_slice(&level.to_le_bytes());
        }

        let gb = GameBalance::parse(&buf).unwrap();
        let GameBalanceTable::Items(items) = gb.table else {
            panic!("expected Items table");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Axe_1H_001");
        assert_eq!(items[0].actor_sno, 3245);
        assert_eq!(
            items[0].affix_slots,
            [(-45, 5), (-1, 12), (23, 0), (76, 4), (-1, 0), (-27, 6)]
        );
        assert_eq!(items[0].item_level, 5);
        assert_eq!(items[0].base_gold, 120);
        assert!((items[0].weapon_dmg_min - 12.0).abs() < 1e-4);
    }
}
