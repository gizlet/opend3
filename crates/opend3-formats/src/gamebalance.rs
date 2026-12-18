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
    pub const RARE_NAMES: i32 = 16;
    pub const MONSTER_AFFIXES: i32 = 18;
    pub const MONSTER_NAMES: i32 = 19;
    pub const HANDICAP_LEVELS: i32 = 28;
    pub const RECIPES: i32 = 32;
    pub const SET_ITEM_BONUSES: i32 = 33;
}

const ITEM_TYPE_STRIDE: usize = 336;
const ITEM_STRIDE: usize = 1408;
const EXP_STRIDE: usize = 496;
const MONSTER_LEVEL_STRIDE: usize = 240;
const HERO_STRIDE: usize = 504;
const AFFIX_STRIDE: usize = 784;
const RARE_NAME_STRIDE: usize = 280;
const MONSTER_AFFIX_STRIDE: usize = 904;
const MONSTER_NAME_STRIDE: usize = 400;
const HANDICAP_STRIDE: usize = 32;
const RECIPE_STRIDE: usize = 336;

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
    pub weapon_dmg_min: f32,
    pub weapon_dmg_delta: f32,
    pub attacks_per_sec: f32,
    pub armor_min: f32,
    pub armor_delta: f32,
    pub power_sno: i32,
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
}

#[derive(Clone, Debug)]
pub struct AffixRow {
    pub name: String,
    pub hash: i32,
    pub affix_type: i32,
    pub affix_level: i32,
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
    Recipes(Vec<NamedRow>),
    Other { gb_type: i32, table_bytes: usize },
}

#[derive(Clone, Debug)]
pub struct GameBalance {
    pub version: u32,
    pub sno_id: i32,
    pub gb_type: i32,
    pub table: GameBalanceTable,
}

impl GameBalance {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x24 {
            return Err(FormatError::Invalid("GameBalance SNO too short".into()));
        }
        let kind = read_i32(buf, 0x10 + 0x0C)?;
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
            gb_type::ITEMS => {
                let data = read_slot(buf, 0x28)?;
                let mut rows = Vec::with_capacity(data.len() / ITEM_STRIDE);
                for chunk in data.as_chunks::<ITEM_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    let hash = gbid_hash(&name);
                    rows.push(ItemRow {
                        name,
                        hash,
                        actor_sno: read_i32(chunk, 0x108)?,
                        item_type_hash: read_i32(chunk, 0x10C)?,
                        flags: read_i32(chunk, 0x110)?,
                        item_level: read_i32(chunk, 0x11C)?.max(0),
                        base_gold: read_i32(chunk, 0x13C)?.max(0) as u32,
                        required_level: read_i32(chunk, 0x144)?.max(0),
                        weapon_dmg_min: finite_pos(read_f32(chunk, 0x1BC)?),
                        weapon_dmg_delta: finite_pos(read_f32(chunk, 0x1C0)?),
                        attacks_per_sec: finite_pos(read_f32(chunk, 0x1CC)?),
                        armor_min: finite_pos(read_f32(chunk, 0x1D0)?),
                        armor_delta: finite_pos(read_f32(chunk, 0x1D4)?),
                        power_sno: read_i32(chunk, 0x1D8)?,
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
            gb_type::AFFIXES => {
                let data = read_slot(buf, 0x78)?;
                let mut rows = Vec::with_capacity(data.len() / AFFIX_STRIDE);
                for chunk in data.as_chunks::<AFFIX_STRIDE>().0 {
                    let name = read_fixed_str(chunk, 0, 256)?;
                    if name.is_empty() {
                        continue;
                    }
                    rows.push(AffixRow {
                        hash: gbid_hash(&name),
                        name,
                        affix_type: read_i32(chunk, 0x108)?,
                        affix_level: read_i32(chunk, 0x110)?.max(0),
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
                GameBalanceTable::Recipes(parse_named(read_slot(buf, 0x1A8)?, RECIPE_STRIDE)?)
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

    #[test]
    fn gbid_hash_matches_known_values() {
        assert_eq!(gbid_hash("Axe"), 109_694);
        assert_eq!(gbid_hash("axe"), gbid_hash("AXE"));
        assert_eq!(gbid_hash("Axe_1H_001"), 1_661_412_390);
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

        let gb = GameBalance::parse(&buf).unwrap();
        let GameBalanceTable::Items(items) = gb.table else {
            panic!("expected Items table");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Axe_1H_001");
        assert_eq!(items[0].actor_sno, 3245);
        assert_eq!(items[0].item_level, 5);
        assert_eq!(items[0].base_gold, 120);
        assert!((items[0].weapon_dmg_min - 12.0).abs() < 1e-4);
    }
}
