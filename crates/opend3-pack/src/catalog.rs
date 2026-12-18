//! Extensible tagged-section binary archive `catalog.od3cat` (`b"OD3CAT1\0"`, v1)
//! holding structured gameplay metadata extracted from `GameBalance`, `StringList`,
//! and subsequent milestone SNO tables (`Power`, `Quest`, `Conversation`, `Particle`, etc.).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use game_kit_pack::binio::{BinReader, BinWriter};
use game_kit_pack::{PackError, Result};
use opend3_formats::actor::Actor;
use opend3_formats::animset::AnimSet;
use opend3_formats::casc::CascArchive;
use opend3_formats::gamebalance::{GameBalance, GameBalanceTable, ItemRow, ItemTypeRow};
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;

use crate::archive::PackedArea;
use crate::preset::resolve_actor_combat_anims;
use crate::ANIM_IDLE;

const OD3CAT_MAGIC: [u8; 8] = *b"OD3CAT1\0";
const OD3CAT_VERSION: u32 = 1;
const ITEMS_STRINGLIST_SNO: i32 = 52008;
const MONSTERS_STRINGLIST_SNO: i32 = 52019;
const MAX_PACKED_WEAPON_APPS: usize = 12;

pub const TAG_ITEMS: [u8; 4] = *b"ITEM";
pub const TAG_EXP: [u8; 4] = *b"XPTB";
pub const TAG_MONSTER_LEVELS: [u8; 4] = *b"MLVL";
pub const TAG_HANDICAP: [u8; 4] = *b"HAND";
pub const TAG_HEROES: [u8; 4] = *b"HERO";
pub const TAG_TOWN_NPCS: [u8; 4] = *b"TNPC";

pub mod npc_role {
    pub const BLACKSMITH: u8 = 1;
    pub const MERCHANT: u8 = 2;
    pub const QUEST_GIVER: u8 = 3;
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedItemTemplate {
    pub id: String,
    pub name: String,
    pub slot: u8,
    pub rarity_hint: u8,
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
pub struct PackedHeroDef {
    pub id: String,
    pub name: String,
    pub actor_male_sno: i32,
    pub actor_female_sno: i32,
    pub app_sno: i32,
    pub weapon_app_sno: i32,
    pub skillkit_sno: i32,
    pub base_str: f32,
    pub base_dex: f32,
    pub base_int: f32,
    pub base_vit: f32,
    pub base_life: f32,
    pub life_per_level: f32,
    pub primary_resource_max: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedTownNpc {
    pub id: String,
    pub area_id: String,
    pub name: String,
    pub title: String,
    pub role: u8,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub app_sno: i32,
    pub idle_anim_sno: i32,
}

#[derive(Clone, Debug, Default)]
pub struct CatalogPack {
    sections: BTreeMap<[u8; 4], Vec<u8>>,
}

impl CatalogPack {
    pub fn set_section(&mut self, tag: [u8; 4], bytes: Vec<u8>) {
        self.sections.insert(tag, bytes);
    }

    pub fn section(&self, tag: [u8; 4]) -> Option<&[u8]> {
        self.sections.get(&tag).map(Vec::as_slice)
    }

    pub fn write_to_file<P: AsRef<Path>>(&self, path: P) -> Result<u64> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut w = BinWriter::with_capacity(64 * 1024);
        w.write_bytes(&OD3CAT_MAGIC);
        w.write_u32(OD3CAT_VERSION);
        w.write_u32(self.sections.len() as u32);
        for (tag, payload) in &self.sections {
            w.write_bytes(tag);
            w.write_u32(payload.len() as u32);
            w.write_bytes(payload);
        }
        let bytes = w.into_bytes();
        let mut file = File::create(path.as_ref())?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(bytes.len() as u64)
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let bytes = fs::read(path.as_ref())?;
        let mut r = BinReader::new(&bytes);
        if r.read_array::<8>()? != OD3CAT_MAGIC {
            return Err(PackError::InvalidData("bad catalog magic".into()));
        }
        let ver = r.read_u32()?;
        if ver != OD3CAT_VERSION {
            return Err(PackError::Unsupported(format!(
                "unsupported catalog version {ver}"
            )));
        }
        let count = r.read_u32()? as usize;
        let mut sections = BTreeMap::new();
        for _ in 0..count {
            let tag = r.read_array::<4>()?;
            let len = r.read_u32()? as usize;
            let payload = r.read_slice(len)?.to_vec();
            sections.insert(tag, payload);
        }
        Ok(Self { sections })
    }

    pub fn set_items(&mut self, items: &[PackedItemTemplate]) {
        let mut w = BinWriter::with_capacity(items.len() * 64);
        w.write_u32(items.len() as u32);
        for it in items {
            w.write_str(&it.id);
            w.write_str(&it.name);
            w.write_u8(it.slot);
            w.write_u8(it.rarity_hint);
            w.write_u16(it.item_level);
            w.write_u16(it.req_level);
            w.write_u32(it.base_gold);
            w.write_i32(it.app_sno);
            w.write_f32(it.dmg_min);
            w.write_f32(it.dmg_max);
            w.write_f32(it.aps);
            w.write_f32(it.armor);
        }
        self.set_section(TAG_ITEMS, w.into_bytes());
    }

    pub fn items(&self) -> Vec<PackedItemTemplate> {
        let Some(buf) = self.section(TAG_ITEMS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(id) = r.read_str() else { break };
            let Ok(name) = r.read_str() else { break };
            let Ok(slot) = r.read_u8() else { break };
            let Ok(rarity_hint) = r.read_u8() else { break };
            let Ok(item_level) = r.read_u16() else { break };
            let Ok(req_level) = r.read_u16() else { break };
            let Ok(base_gold) = r.read_u32() else { break };
            let Ok(app_sno) = r.read_i32() else { break };
            let Ok(dmg_min) = r.read_f32() else { break };
            let Ok(dmg_max) = r.read_f32() else { break };
            let Ok(aps) = r.read_f32() else { break };
            let Ok(armor) = r.read_f32() else { break };
            out.push(PackedItemTemplate {
                id,
                name,
                slot,
                rarity_hint,
                item_level,
                req_level,
                base_gold,
                app_sno,
                dmg_min,
                dmg_max,
                aps,
                armor,
            });
        }
        out
    }

    pub fn set_exp_table(&mut self, rows: &[u32]) {
        let mut w = BinWriter::with_capacity(4 + rows.len() * 4);
        w.write_u32(rows.len() as u32);
        for &v in rows {
            w.write_u32(v);
        }
        self.set_section(TAG_EXP, w.into_bytes());
    }

    pub fn exp_table(&self) -> Vec<u32> {
        let Some(buf) = self.section(TAG_EXP) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        (0..n).filter_map(|_| r.read_u32().ok()).collect()
    }

    pub fn set_monster_levels(&mut self, rows: &[(f32, f32)]) {
        let mut w = BinWriter::with_capacity(4 + rows.len() * 8);
        w.write_u32(rows.len() as u32);
        for &(hp, dmg) in rows {
            w.write_f32(hp);
            w.write_f32(dmg);
        }
        self.set_section(TAG_MONSTER_LEVELS, w.into_bytes());
    }

    pub fn monster_levels(&self) -> Vec<(f32, f32)> {
        let Some(buf) = self.section(TAG_MONSTER_LEVELS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        (0..n)
            .filter_map(|_| Some((r.read_f32().ok()?, r.read_f32().ok()?)))
            .collect()
    }

    pub fn set_handicap_levels(&mut self, rows: &[[f32; 4]]) {
        let mut w = BinWriter::with_capacity(4 + rows.len() * 16);
        w.write_u32(rows.len() as u32);
        for r in rows {
            for &v in r {
                w.write_f32(v);
            }
        }
        self.set_section(TAG_HANDICAP, w.into_bytes());
    }

    pub fn set_heroes(&mut self, heroes: &[PackedHeroDef]) {
        let mut w = BinWriter::with_capacity(heroes.len() * 96);
        w.write_u32(heroes.len() as u32);
        for h in heroes {
            w.write_str(&h.id);
            w.write_str(&h.name);
            w.write_i32(h.actor_male_sno);
            w.write_i32(h.actor_female_sno);
            w.write_i32(h.app_sno);
            w.write_i32(h.weapon_app_sno);
            w.write_i32(h.skillkit_sno);
            w.write_f32(h.base_str);
            w.write_f32(h.base_dex);
            w.write_f32(h.base_int);
            w.write_f32(h.base_vit);
            w.write_f32(h.base_life);
            w.write_f32(h.life_per_level);
            w.write_f32(h.primary_resource_max);
        }
        self.set_section(TAG_HEROES, w.into_bytes());
    }

    pub fn heroes(&self) -> Vec<PackedHeroDef> {
        let Some(buf) = self.section(TAG_HEROES) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(id) = r.read_str() else { break };
            let Ok(name) = r.read_str() else { break };
            let Ok(actor_male_sno) = r.read_i32() else {
                break;
            };
            let Ok(actor_female_sno) = r.read_i32() else {
                break;
            };
            let Ok(app_sno) = r.read_i32() else { break };
            let Ok(weapon_app_sno) = r.read_i32() else {
                break;
            };
            let Ok(skillkit_sno) = r.read_i32() else {
                break;
            };
            let Ok(base_str) = r.read_f32() else { break };
            let Ok(base_dex) = r.read_f32() else { break };
            let Ok(base_int) = r.read_f32() else { break };
            let Ok(base_vit) = r.read_f32() else { break };
            let Ok(base_life) = r.read_f32() else { break };
            let Ok(life_per_level) = r.read_f32() else {
                break;
            };
            let Ok(primary_resource_max) = r.read_f32() else {
                break;
            };
            out.push(PackedHeroDef {
                id,
                name,
                actor_male_sno,
                actor_female_sno,
                app_sno,
                weapon_app_sno,
                skillkit_sno,
                base_str,
                base_dex,
                base_int,
                base_vit,
                base_life,
                life_per_level,
                primary_resource_max,
            });
        }
        out
    }

    pub fn set_town_npcs(&mut self, npcs: &[PackedTownNpc]) {
        let mut w = BinWriter::with_capacity(npcs.len() * 80);
        w.write_u32(npcs.len() as u32);
        for n in npcs {
            w.write_str(&n.id);
            w.write_str(&n.area_id);
            w.write_str(&n.name);
            w.write_str(&n.title);
            w.write_u8(n.role);
            for &p in &n.pos {
                w.write_f32(p);
            }
            w.write_f32(n.yaw);
            w.write_i32(n.app_sno);
            w.write_i32(n.idle_anim_sno);
        }
        self.set_section(TAG_TOWN_NPCS, w.into_bytes());
    }

    pub fn town_npcs(&self) -> Vec<PackedTownNpc> {
        let Some(buf) = self.section(TAG_TOWN_NPCS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(id) = r.read_str() else { break };
            let Ok(area_id) = r.read_str() else { break };
            let Ok(name) = r.read_str() else { break };
            let Ok(title) = r.read_str() else { break };
            let Ok(role) = r.read_u8() else { break };
            let Ok(px) = r.read_f32() else { break };
            let Ok(py) = r.read_f32() else { break };
            let Ok(pz) = r.read_f32() else { break };
            let Ok(yaw) = r.read_f32() else { break };
            let Ok(app_sno) = r.read_i32() else { break };
            let Ok(idle_anim_sno) = r.read_i32() else {
                break;
            };
            out.push(PackedTownNpc {
                id,
                area_id,
                name,
                title,
                role,
                pos: [px, py, pz],
                yaw,
                app_sno,
                idle_anim_sno,
            });
        }
        out
    }
}

pub struct CatalogBuildSummary {
    pub catalog: CatalogPack,
    pub item_count: usize,
    pub packed_weapon_apps: usize,
    pub npc_count: usize,
    pub monster_levels: Vec<(f32, f32)>,
}

/// Extract `GameBalance` items, curves, heroes, and interactive town NPCs into `CatalogPack`.
pub fn collect_game_catalog(
    arc: &CascArchive,
    default_weapon_app_sno: i32,
    areas: &[PackedArea],
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
    aset_cache: &mut HashMap<i32, Option<AnimSet>>,
) -> CatalogBuildSummary {
    let mut catalog = CatalogPack::default();

    let item_strings = arc
        .read_sno(ITEMS_STRINGLIST_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default();
    let monster_strings = arc
        .read_sno(MONSTERS_STRINGLIST_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default();

    let mut type_map: HashMap<i32, ItemTypeRow> = HashMap::new();
    let mut raw_items: Vec<(ItemRow, u8)> = Vec::new();
    let mut exp_table = Vec::new();
    let mut monster_levels = Vec::new();
    let mut handicap_levels = Vec::new();
    let mut heroes = Vec::new();

    for entry in arc.all_in_group(SnoGroup::GameBalance as i32) {
        let lower = entry.name.to_ascii_lowercase();
        let Ok(buf) = arc.read_sno_base(entry.sno_id) else {
            continue;
        };
        let Ok(gb) = GameBalance::parse(&buf) else {
            continue;
        };
        match gb.table {
            GameBalanceTable::ItemTypes(rows) => {
                for r in rows {
                    type_map.insert(r.hash, r);
                }
            }
            GameBalanceTable::Items(rows) => {
                if matches!(
                    lower.as_str(),
                    "items_weapons" | "items_armor" | "items_legendary_weapons"
                ) || (lower == "items_other")
                {
                    let rarity_hint = if lower.contains("legendary") { 4 } else { 0 };
                    for r in rows {
                        raw_items.push((r, rarity_hint));
                    }
                }
            }
            GameBalanceTable::Experience(rows) if lower == "experiencetable" => {
                exp_table = rows.into_iter().map(|r| r.exp_to_next).collect();
            }
            GameBalanceTable::MonsterLevels(rows) => {
                monster_levels = rows
                    .into_iter()
                    .map(|r| (r.hp_base, r.damage_base))
                    .collect();
            }
            GameBalanceTable::HandicapLevels(rows) => {
                handicap_levels = rows
                    .into_iter()
                    .map(|r| [r.hp_mult, r.dmg_mult, r.xp_bonus, r.gold_bonus])
                    .collect();
            }
            GameBalanceTable::Heroes(rows) => {
                for h in rows {
                    let app_sno = arc
                        .read_sno_base(h.actor_male_sno)
                        .ok()
                        .and_then(|b| Actor::parse(&b).ok())
                        .map_or(-1, |a| a.appearance_sno);
                    let display = hero_display_zh(&h.name).to_string();
                    heroes.push(PackedHeroDef {
                        id: h.name,
                        name: display,
                        actor_male_sno: h.actor_male_sno,
                        actor_female_sno: h.actor_female_sno,
                        app_sno,
                        weapon_app_sno: default_weapon_app_sno,
                        skillkit_sno: h.skillkit_sno,
                        base_str: h.base_str,
                        base_dex: h.base_dex,
                        base_int: h.base_int,
                        base_vit: h.base_vit,
                        base_life: h.base_life,
                        life_per_level: h.life_per_level,
                        primary_resource_max: h.primary_resource_max,
                    });
                }
            }
            _ => {}
        }
    }

    // Build curated, diverse item templates across all slots and pack distinct 1H weapon 3D models.
    let mut slot_counts = [0usize; 12];
    let mut weapon_app_set: BTreeSet<i32> = BTreeSet::new();
    if default_weapon_app_sno > 0 {
        weapon_app_set.insert(default_weapon_app_sno);
    }
    let mut items = Vec::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

    for (row, rarity_hint) in raw_items {
        let lower = row.name.to_ascii_lowercase();
        if lower.contains("test")
            || lower.contains("pvp")
            || lower.contains("bad data")
            || lower.contains("debug")
            || lower.contains("placeholder")
            || lower.contains("promo")
            || lower.contains("console")
            || lower.contains("beta")
            || lower.contains("2h")
        {
            continue;
        }
        let Some(slot) = classify_equip_slot(&type_map, row.item_type_hash) else {
            continue;
        };
        if slot == 0 && !is_one_hand_melee_type(&type_map, row.item_type_hash) {
            continue;
        }
        let cap = if slot == 0 { 28 } else { 10 };
        if slot_counts[slot as usize] >= cap {
            continue;
        }
        let Some(loc_name) = item_strings.get(&lower) else {
            continue;
        };
        let loc_name = loc_name.trim();
        if loc_name.is_empty() || loc_name.contains('{') || !seen_names.insert(loc_name.to_string())
        {
            continue;
        }
        if slot == 0 && row.weapon_dmg_min <= 0.0 {
            continue;
        }
        if matches!(slot, 2..=8) && row.armor_min <= 0.0 {
            continue;
        }

        let mut app_sno = -1;
        if slot == 0 && row.actor_sno > 0 {
            if let Ok(ab) = arc.read_sno_base(row.actor_sno) {
                if let Ok(actor) = Actor::parse(&ab) {
                    if actor.appearance_sno > 0 {
                        if weapon_app_set.contains(&actor.appearance_sno) {
                            app_sno = actor.appearance_sno;
                        } else if weapon_app_set.len() < MAX_PACKED_WEAPON_APPS
                            && arc.read_sno_base(actor.appearance_sno).is_ok()
                        {
                            weapon_app_set.insert(actor.appearance_sno);
                            needed_apps
                                .entry(actor.appearance_sno)
                                .or_insert((false, false));
                            app_sno = actor.appearance_sno;
                        }
                    }
                }
            }
        }
        let eff_rarity = if row.name.starts_with("Set_") {
            3
        } else {
            rarity_hint
        };
        items.push(PackedItemTemplate {
            id: row.name,
            name: loc_name.to_string(),
            slot,
            rarity_hint: eff_rarity,
            item_level: row.item_level.clamp(1, 70) as u16,
            req_level: row.required_level.clamp(1, 70) as u16,
            base_gold: row.base_gold.max(25),
            app_sno,
            dmg_min: row.weapon_dmg_min,
            dmg_max: row.weapon_dmg_min + row.weapon_dmg_delta,
            aps: if row.attacks_per_sec > 0.0 {
                row.attacks_per_sec
            } else {
                1.3
            },
            armor: row.armor_min + row.armor_delta * 0.5,
        });
        slot_counts[slot as usize] += 1;
    }

    // Place Blacksmith and Merchant NPCs near the New Tristram waypoint.
    let mut town_npcs = Vec::new();
    if let Some(tristram) = areas.iter().find(|a| a.id == "tristram") {
        let specs = [
            (
                "blacksmith",
                "PT_Blacksmith",
                "铁匠 海德格",
                "分解与锻造",
                npc_role::BLACKSMITH,
                [172.0, 68.0],
                2.4,
            ),
            (
                "merchant",
                "A1_UniqueVendor_Fence_InTown",
                "商人 塔什",
                "装备买卖",
                npc_role::MERCHANT,
                [146.0, 88.0],
                -0.7,
            ),
        ];
        for (id, actor_name, fallback_name, title, role, hint, yaw) in specs {
            let actor_sno = arc
                .find_sno(SnoGroup::Actor as i32, actor_name)
                .or_else(|| arc.find_sno(SnoGroup::Actor as i32, "PT_Blacksmith"));
            let Some(actor_sno) = actor_sno else {
                continue;
            };
            let Ok(ab) = arc.read_sno_base(actor_sno) else {
                continue;
            };
            let Ok(actor) = Actor::parse(&ab) else {
                continue;
            };
            if actor.appearance_sno <= 0 {
                continue;
            }
            let anims = resolve_actor_combat_anims(arc, aset_cache, actor.anim_set_sno);
            let idle = anims[ANIM_IDLE];
            needed_apps
                .entry(actor.appearance_sno)
                .or_insert((false, false));
            if idle > 0 {
                needed_clips.insert((actor.appearance_sno, idle));
            }
            let pos = snap_to_area_walkable(tristram, hint);
            let display = monster_strings
                .get(&actor_name.to_ascii_lowercase())
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| fallback_name.to_string());
            town_npcs.push(PackedTownNpc {
                id: id.to_string(),
                area_id: "tristram".to_string(),
                name: display,
                title: title.to_string(),
                role,
                pos,
                yaw,
                app_sno: actor.appearance_sno,
                idle_anim_sno: idle,
            });
        }
    }

    let item_count = items.len();
    let npc_count = town_npcs.len();
    let packed_weapon_apps = weapon_app_set.len();
    catalog.set_items(&items);
    catalog.set_exp_table(&exp_table);
    catalog.set_monster_levels(&monster_levels);
    catalog.set_handicap_levels(&handicap_levels);
    catalog.set_heroes(&heroes);
    catalog.set_town_npcs(&town_npcs);

    CatalogBuildSummary {
        catalog,
        item_count,
        packed_weapon_apps,
        npc_count,
        monster_levels,
    }
}

fn classify_equip_slot(types: &HashMap<i32, ItemTypeRow>, mut hash: i32) -> Option<u8> {
    for _ in 0..8 {
        let row = types.get(&hash)?;
        let slot = match row.name.as_str() {
            "Weapon" => Some(0),
            "Shield" | "CrusaderShield" => Some(1),
            "Helm" | "SpiritStone" | "VoodooMask" | "WizardHat" => Some(2),
            "ChestArmor" | "Cloak" => Some(3),
            "Shoulders" => Some(4),
            "Gloves" => Some(5),
            "Bracers" => Some(6),
            "Belt" | "MightyBelt" => Some(7),
            "Boots" => Some(8),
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

fn is_one_hand_melee_type(types: &HashMap<i32, ItemTypeRow>, hash: i32) -> bool {
    let Some(row) = types.get(&hash) else {
        return false;
    };
    matches!(
        row.name.as_str(),
        "Axe" | "Sword" | "Mace" | "Dagger" | "MightyWeapon1H" | "Flail1H" | "Spear"
    )
}

fn hero_display_zh(name: &str) -> &'static str {
    match name {
        "Barbarian" => "野蛮人",
        "DemonHunter" => "猎魔人",
        "Wizard" => "魔法师",
        "WitchDoctor" => "巫医",
        "Monk" => "武僧",
        "Crusader" => "圣教军",
        "Necromancer" => "死灵法师",
        _ => "冒险者",
    }
}

fn snap_to_area_walkable(area: &PackedArea, hint: [f32; 2]) -> [f32; 3] {
    let cell = opend3_formats::NAV_CELL_SIZE;
    let mut best = [hint[0], hint[1], 0.0];
    let mut best_d2 = f32::MAX;
    for t in &area.tiles {
        let sx = t.squares_x as usize;
        let sy = t.squares_y as usize;
        for gy in 0..sy {
            for gx in 0..sx {
                let sq = t.squares[gy * sx + gx];
                if !sq.is_walkable() {
                    continue;
                }
                let wx = t.origin_x + (gx as f32 + 0.5) * cell;
                let wy = t.origin_y + (gy as f32 + 0.5) * cell;
                let d2 = (wx - hint[0]).powi(2) + (wy - hint[1]).powi(2);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best = [wx, wy, sq.height];
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_roundtrip() {
        let mut cat = CatalogPack::default();
        cat.set_items(&[PackedItemTemplate {
            id: "Axe_1H_001".into(),
            name: "手斧".into(),
            slot: 0,
            rarity_hint: 0,
            item_level: 1,
            req_level: 1,
            base_gold: 50,
            app_sno: 12704,
            dmg_min: 2.0,
            dmg_max: 3.0,
            aps: 1.3,
            armor: 0.0,
        }]);
        cat.set_exp_table(&[280, 2700, 4500]);
        cat.set_monster_levels(&[(3.26, 2.51), (4.78, 3.84)]);
        cat.set_section(*b"CUST", b"hello".to_vec());

        let tmp = std::env::temp_dir().join("opend3_catalog_test.od3cat");
        cat.write_to_file(&tmp).unwrap();
        let got = CatalogPack::open(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(got.items().len(), 1);
        assert_eq!(got.items()[0].name, "手斧");
        assert_eq!(got.exp_table(), vec![280, 2700, 4500]);
        assert_eq!(got.monster_levels().len(), 2);
        assert_eq!(got.section(*b"CUST"), Some(b"hello".as_slice()));
    }
}
