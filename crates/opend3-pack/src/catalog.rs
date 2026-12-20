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
use opend3_formats::animset::{stance, AnimSet};
use opend3_formats::casc::CascArchive;
use opend3_formats::conversation::Lore;
use opend3_formats::gamebalance::{GameBalance, GameBalanceTable, ItemRow, ItemTypeRow};
use opend3_formats::power::Power;
use opend3_formats::quest::Quest;
use opend3_formats::skillkit::SkillKit;
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;

use crate::archive::PackedArea;
use crate::preset::{resolve_actor_combat_anims, resolve_hero_anims_for_actor};
use crate::{ANIM_IDLE, ANIM_SLOT_COUNT};

const OD3CAT_MAGIC: [u8; 8] = *b"OD3CAT1\0";
const OD3CAT_VERSION: u32 = 1;
const ITEMS_STRINGLIST_SNO: i32 = 52008;
const MONSTERS_STRINGLIST_SNO: i32 = 52021;
const POWERS_STRINGLIST_SNO: i32 = 52026;
const MONSTER_AFFIX_STRINGLIST_SNO: i32 = 52018;
const LORE_STRINGLIST_SNO: i32 = 52015;
const MAX_PACKED_WEAPON_APPS: usize = 12;

pub const TAG_ITEMS: [u8; 4] = *b"ITEM";
pub const TAG_EXP: [u8; 4] = *b"XPTB";
pub const TAG_MONSTER_LEVELS: [u8; 4] = *b"MLVL";
pub const TAG_HANDICAP: [u8; 4] = *b"HAND";
pub const TAG_HEROES: [u8; 4] = *b"HERO";
pub const TAG_TOWN_NPCS: [u8; 4] = *b"TNPC";
pub const TAG_HERO_ANIMS: [u8; 4] = *b"HANI";
pub const TAG_SKILLKITS: [u8; 4] = *b"SKIT";
pub const TAG_POWERS: [u8; 4] = *b"POWR";
pub const TAG_MONSTER_AFFIXES: [u8; 4] = *b"MAFX";
pub const TAG_QUESTS: [u8; 4] = *b"QEST";
pub const TAG_CONVERSATIONS: [u8; 4] = *b"CONV";
pub const TAG_LORE: [u8; 4] = *b"LORE";
pub const TAG_BOSSES: [u8; 4] = *b"BOSS";
pub const TAG_GIZMOS: [u8; 4] = *b"GZMO";
pub const TAG_LIGHTS: [u8; 4] = *b"LGHT";
pub const TAG_WEATHER: [u8; 4] = *b"WTHR";
pub const TAG_PARTICLES: [u8; 4] = *b"PART";
pub const TAG_PORTALS: [u8; 4] = *b"PORT";
pub const TAG_WORLD_NODES: [u8; 4] = *b"WNOD";
/// Source `(LevelArea, World)` SNOs of each world node, in node order.
pub const TAG_WORLD_NODE_SOURCES: [u8; 4] = *b"WNSR";
pub const TAG_DRLG_POOLS: [u8; 4] = *b"DRLG";
pub const TAG_SHAKES: [u8; 4] = *b"SHAK";
pub const TAG_SKILL_CATALOG: [u8; 4] = *b"SCAT";
pub const TAG_MONSTER_META: [u8; 4] = *b"MMET";
/// Per-area monster and boss lists derived from scene placements and boss encounters.
pub const TAG_AREA_CONTENT: [u8; 4] = *b"ACNT";
/// Per-monster data-classified special skills.
pub const TAG_MONSTER_SKILLS: [u8; 4] = *b"MSKL";
pub const TAG_PROPS_INTERACT: [u8; 4] = *b"IPRP";
pub const TAG_UI_SPRITES: [u8; 4] = *b"UISP";

pub mod portal_kind {
    pub const DOOR: u8 = 0;
    pub const STAIRS_DOWN: u8 = 1;
    pub const STAIRS_UP: u8 = 2;
    pub const PORTAL: u8 = 3;
    pub const WAYPOINT: u8 = 4;
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedHeroAnims {
    pub hero_id: String,
    pub app_sno: i32,
    pub weapon_app_sno: i32,
    pub anims: [i32; ANIM_SLOT_COUNT],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedSkillKit {
    pub sno_id: i32,
    pub hero_id: String,
    /// `(power_sno, category, unlock_level)`
    pub active_powers: Vec<(i32, i32, i32)>,
    /// `(power_sno, unlock_level)`
    pub passive_powers: Vec<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedPowerInfo {
    pub sno_id: i32,
    pub internal_name: String,
    pub display_name: String,
    pub tag_count: u16,
    pub formula_count: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedMonsterAffix {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedQuestSummary {
    pub sno_id: i32,
    pub id: String,
    pub step_count: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedDialogueLine {
    pub speaker: String,
    /// Empty string matches all classes; otherwise `"Barbarian"`, `"Wizard"`, etc.
    pub class_filter: String,
    pub text: String,
    pub voice_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedDialogue {
    pub id: String,
    pub lines: Vec<PackedDialogueLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedLore {
    pub id: String,
    pub sno_id: i32,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PackedAreaContent {
    pub area_id: String,
    /// Monster archetype ids, most frequently placed first.
    pub monsters: Vec<String>,
    /// Boss ids staged in the area.
    pub bosses: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PackedSkill {
    /// `0` burst, `1` summon, `2` movement, `3` hazard, `4` volley, `5` buff.
    pub kind: u8,
    pub range: f32,
    pub cooldown: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PackedMonsterSkills {
    pub id: String,
    pub skills: Vec<PackedSkill>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedBossDef {
    pub id: String,
    pub name: String,
    pub actor_sno: i32,
    pub app_sno: i32,
    pub weapon_app_sno: i32,
    pub anims: [i32; ANIM_SLOT_COUNT],
    pub max_hp: f32,
    pub damage: f32,
    pub radius: f32,
    pub scale: f32,
    pub xp: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedGizmo {
    pub id: String,
    pub area_id: String,
    pub name: String,
    pub pos: [f32; 3],
    pub app_sno: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedAreaLight {
    pub area_id: String,
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub flicker: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedAreaWeather {
    pub area_id: String,
    pub fog_color: [f32; 3],
    pub fog_start: f32,
    pub fog_range: f32,
    pub sun_color: [f32; 3],
    pub hemi_sky: [f32; 3],
    pub hemi_ground: [f32; 3],
    pub rain_rate: f32,
    pub mote_rate: f32,
    pub mote_color: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedVfxPreset {
    pub id: String,
    pub sno_id: i32,
    pub color: [f32; 4],
    pub rate: f32,
    pub lifetime: f32,
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedPortal {
    pub from_area: String,
    pub to_area: String,
    pub pos: [f32; 3],
    pub label: String,
    pub kind: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedWorldNode {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub act: u8,
    pub is_town: bool,
    pub is_drlg: bool,
    /// Open outdoor map (static grid) rather than an interior or a dungeon.
    pub is_outdoor: bool,
    /// Act hub (waypoint home, vendors).
    pub is_hub: bool,
    /// Source `LevelArea` SNO (`-1` when unknown).
    pub level_area_sno: i32,
    /// Source `Worlds` SNO (`-1` when unknown).
    pub world_sno: i32,
    pub pool_id: String,
    pub rooms: u8,
    pub seed: u64,
    pub map_x: f32,
    pub map_y: f32,
    pub links: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedShake {
    pub id: String,
    pub sno_id: i32,
    pub duration: f32,
    pub amplitude: f32,
    pub frequency: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedSkillEntry {
    pub hero_id: String,
    pub power_sno: i32,
    pub category: i32,
    pub unlock_level: u8,
    pub is_passive: bool,
    pub internal_name: String,
    pub display_name: String,
    pub runes: [String; 5],
    pub dmg_formula: String,
    pub sf_scalars: [f32; 8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedMonsterMeta {
    pub id: String,
    /// `0=Melee, 1=Ranged, 2=Summoner, 3=Charger, 4=Exploder, 5=Resurrector, 6=Burrower, 7=Shielded`
    pub behavior: u8,
    pub is_skeleton: bool,
    /// Bitmask: bit 0 = old_ruins/outdoor, bit 1 = cathedral/cath_*, bit 2 = crypt.
    pub area_mask: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedInteractProp {
    /// Area id (e.g. `"cathedral"`), or `"@tpl"` for reusable appearance templates.
    pub area_id: String,
    /// `0 = Destructible, 1 = Chest, 2 = Shrine`
    pub kind: u8,
    /// Destructible: `0=barrel, 1=urn, 2=crate`; Chest: `0=normal, 1=rare`;
    /// Shrine: `0=Blessed, 1=Frenzied, 2=Enlightened, 3=Fortune, 4=Healing`.
    pub subtype: u8,
    pub pos: [f32; 3],
    pub label: String,
    pub app_sno: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackedUiSprite {
    pub key: String,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedDrlgPoolTile {
    pub pool_id: String,
    pub area_key: String,
    pub scene_sno: i32,
    pub exit_mask: u8,
    pub role: u8,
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

    pub fn set_hero_anims(&mut self, rows: &[PackedHeroAnims]) {
        let mut w = BinWriter::with_capacity(rows.len() * 64);
        w.write_u32(rows.len() as u32);
        for h in rows {
            w.write_str(&h.hero_id);
            w.write_i32(h.app_sno);
            w.write_i32(h.weapon_app_sno);
            for &a in &h.anims {
                w.write_i32(a);
            }
        }
        self.set_section(TAG_HERO_ANIMS, w.into_bytes());
    }

    pub fn hero_anims(&self) -> Vec<PackedHeroAnims> {
        let Some(buf) = self.section(TAG_HERO_ANIMS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(hero_id) = r.read_str() else { break };
            let Ok(app_sno) = r.read_i32() else { break };
            let Ok(weapon_app_sno) = r.read_i32() else {
                break;
            };
            let mut anims = [-1i32; ANIM_SLOT_COUNT];
            let mut ok = true;
            for slot in &mut anims {
                match r.read_i32() {
                    Ok(v) => *slot = v,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            out.push(PackedHeroAnims {
                hero_id,
                app_sno,
                weapon_app_sno,
                anims,
            });
        }
        out
    }

    pub fn set_skillkits(&mut self, rows: &[PackedSkillKit]) {
        let mut w = BinWriter::with_capacity(rows.len() * 384);
        w.write_u32(rows.len() as u32);
        for sk in rows {
            w.write_i32(sk.sno_id);
            w.write_str(&sk.hero_id);
            w.write_u32(sk.active_powers.len() as u32);
            for &(pw, cat, lv) in &sk.active_powers {
                w.write_i32(pw);
                w.write_i32(cat);
                w.write_i32(lv);
            }
            w.write_u32(sk.passive_powers.len() as u32);
            for &(pw, lv) in &sk.passive_powers {
                w.write_i32(pw);
                w.write_i32(lv);
            }
        }
        self.set_section(TAG_SKILLKITS, w.into_bytes());
    }

    pub fn skillkits(&self) -> Vec<PackedSkillKit> {
        let Some(buf) = self.section(TAG_SKILLKITS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(sno_id) = r.read_i32() else { break };
            let Ok(hero_id) = r.read_str() else { break };
            let Ok(na) = r.read_u32() else { break };
            let mut active_powers = Vec::with_capacity(na as usize);
            for _ in 0..na {
                let (Ok(pw), Ok(cat), Ok(lv)) = (r.read_i32(), r.read_i32(), r.read_i32()) else {
                    break;
                };
                active_powers.push((pw, cat, lv));
            }
            let Ok(np) = r.read_u32() else { break };
            let mut passive_powers = Vec::with_capacity(np as usize);
            for _ in 0..np {
                let (Ok(pw), Ok(lv)) = (r.read_i32(), r.read_i32()) else {
                    break;
                };
                passive_powers.push((pw, lv));
            }
            out.push(PackedSkillKit {
                sno_id,
                hero_id,
                active_powers,
                passive_powers,
            });
        }
        out
    }

    pub fn set_powers(&mut self, rows: &[PackedPowerInfo]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48);
        w.write_u32(rows.len() as u32);
        for p in rows {
            w.write_i32(p.sno_id);
            w.write_str(&p.internal_name);
            w.write_str(&p.display_name);
            w.write_u16(p.tag_count);
            w.write_u16(p.formula_count);
        }
        self.set_section(TAG_POWERS, w.into_bytes());
    }

    pub fn powers(&self) -> Vec<PackedPowerInfo> {
        let Some(buf) = self.section(TAG_POWERS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(sno_id) = r.read_i32() else { break };
            let Ok(internal_name) = r.read_str() else {
                break;
            };
            let Ok(display_name) = r.read_str() else {
                break;
            };
            let Ok(tag_count) = r.read_u16() else { break };
            let Ok(formula_count) = r.read_u16() else {
                break;
            };
            out.push(PackedPowerInfo {
                sno_id,
                internal_name,
                display_name,
                tag_count,
                formula_count,
            });
        }
        out
    }

    pub fn set_monster_affixes(&mut self, rows: &[PackedMonsterAffix]) {
        let mut w = BinWriter::with_capacity(rows.len() * 32);
        w.write_u32(rows.len() as u32);
        for a in rows {
            w.write_str(&a.id);
            w.write_str(&a.name);
        }
        self.set_section(TAG_MONSTER_AFFIXES, w.into_bytes());
    }

    pub fn monster_affixes(&self) -> Vec<PackedMonsterAffix> {
        let Some(buf) = self.section(TAG_MONSTER_AFFIXES) else {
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
            out.push(PackedMonsterAffix { id, name });
        }
        out
    }

    pub fn set_quests(&mut self, rows: &[PackedQuestSummary]) {
        let mut w = BinWriter::with_capacity(rows.len() * 32);
        w.write_u32(rows.len() as u32);
        for q in rows {
            w.write_i32(q.sno_id);
            w.write_str(&q.id);
            w.write_u16(q.step_count);
        }
        self.set_section(TAG_QUESTS, w.into_bytes());
    }

    pub fn set_dialogues(&mut self, rows: &[PackedDialogue]) {
        let mut w = BinWriter::with_capacity(4096);
        w.write_u32(rows.len() as u32);
        for d in rows {
            w.write_str(&d.id);
            w.write_u32(d.lines.len() as u32);
            for l in &d.lines {
                w.write_str(&l.speaker);
                w.write_str(&l.class_filter);
                w.write_str(&l.text);
                w.write_str(&l.voice_key);
            }
        }
        self.set_section(TAG_CONVERSATIONS, w.into_bytes());
    }

    pub fn dialogues(&self) -> Vec<PackedDialogue> {
        let Some(buf) = self.section(TAG_CONVERSATIONS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(id) = r.read_str() else { break };
            let Ok(nl) = r.read_u32() else { break };
            let mut lines = Vec::with_capacity(nl as usize);
            for _ in 0..nl {
                let (Ok(speaker), Ok(class_filter), Ok(text), Ok(voice_key)) =
                    (r.read_str(), r.read_str(), r.read_str(), r.read_str())
                else {
                    break;
                };
                lines.push(PackedDialogueLine {
                    speaker,
                    class_filter,
                    text,
                    voice_key,
                });
            }
            out.push(PackedDialogue { id, lines });
        }
        out
    }

    pub fn set_lore(&mut self, rows: &[PackedLore]) {
        let mut w = BinWriter::with_capacity(4096);
        w.write_u32(rows.len() as u32);
        for l in rows {
            w.write_str(&l.id);
            w.write_i32(l.sno_id);
            w.write_str(&l.title);
            w.write_str(&l.body);
        }
        self.set_section(TAG_LORE, w.into_bytes());
    }

    pub fn lore(&self) -> Vec<PackedLore> {
        let Some(buf) = self.section(TAG_LORE) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(sno_id), Ok(title), Ok(body)) =
                (r.read_str(), r.read_i32(), r.read_str(), r.read_str())
            else {
                break;
            };
            out.push(PackedLore {
                id,
                sno_id,
                title,
                body,
            });
        }
        out
    }

    pub fn set_bosses(&mut self, rows: &[PackedBossDef]) {
        let mut w = BinWriter::with_capacity(rows.len() * 96);
        w.write_u32(rows.len() as u32);
        for b in rows {
            w.write_str(&b.id);
            w.write_str(&b.name);
            w.write_i32(b.actor_sno);
            w.write_i32(b.app_sno);
            w.write_i32(b.weapon_app_sno);
            for &a in &b.anims {
                w.write_i32(a);
            }
            w.write_f32(b.max_hp);
            w.write_f32(b.damage);
            w.write_f32(b.radius);
            w.write_f32(b.scale);
            w.write_u32(b.xp);
        }
        self.set_section(TAG_BOSSES, w.into_bytes());
    }

    pub fn bosses(&self) -> Vec<PackedBossDef> {
        let Some(buf) = self.section(TAG_BOSSES) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(name), Ok(actor_sno), Ok(app_sno), Ok(weapon_app_sno)) = (
                r.read_str(),
                r.read_str(),
                r.read_i32(),
                r.read_i32(),
                r.read_i32(),
            ) else {
                break;
            };
            let mut anims = [-1i32; ANIM_SLOT_COUNT];
            let mut ok = true;
            for slot in &mut anims {
                match r.read_i32() {
                    Ok(v) => *slot = v,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            let (Ok(max_hp), Ok(damage), Ok(radius), Ok(scale), Ok(xp)) = (
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
                r.read_u32(),
            ) else {
                break;
            };
            out.push(PackedBossDef {
                id,
                name,
                actor_sno,
                app_sno,
                weapon_app_sno,
                anims,
                max_hp,
                damage,
                radius,
                scale,
                xp,
            });
        }
        out
    }

    pub fn set_gizmos(&mut self, rows: &[PackedGizmo]) {
        let mut w = BinWriter::with_capacity(rows.len() * 64);
        w.write_u32(rows.len() as u32);
        for g in rows {
            w.write_str(&g.id);
            w.write_str(&g.area_id);
            w.write_str(&g.name);
            for &p in &g.pos {
                w.write_f32(p);
            }
            w.write_i32(g.app_sno);
        }
        self.set_section(TAG_GIZMOS, w.into_bytes());
    }

    pub fn gizmos(&self) -> Vec<PackedGizmo> {
        let Some(buf) = self.section(TAG_GIZMOS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(area_id), Ok(name), Ok(px), Ok(py), Ok(pz), Ok(app_sno)) = (
                r.read_str(),
                r.read_str(),
                r.read_str(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
                r.read_i32(),
            ) else {
                break;
            };
            out.push(PackedGizmo {
                id,
                area_id,
                name,
                pos: [px, py, pz],
                app_sno,
            });
        }
        out
    }

    pub fn set_area_lights(&mut self, rows: &[PackedAreaLight]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48);
        w.write_u32(rows.len() as u32);
        for l in rows {
            w.write_str(&l.area_id);
            for &v in &l.pos {
                w.write_f32(v);
            }
            for &v in &l.color {
                w.write_f32(v);
            }
            w.write_f32(l.radius);
            w.write_f32(l.intensity);
            w.write_f32(l.flicker);
        }
        self.set_section(TAG_LIGHTS, w.into_bytes());
    }

    pub fn area_lights(&self) -> Vec<PackedAreaLight> {
        let Some(buf) = self.section(TAG_LIGHTS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Ok(area_id) = r.read_str() else { break };
            let (Ok(px), Ok(py), Ok(pz)) = (r.read_f32(), r.read_f32(), r.read_f32()) else {
                break;
            };
            let (Ok(cr), Ok(cg), Ok(cb)) = (r.read_f32(), r.read_f32(), r.read_f32()) else {
                break;
            };
            let (Ok(radius), Ok(intensity), Ok(flicker)) =
                (r.read_f32(), r.read_f32(), r.read_f32())
            else {
                break;
            };
            out.push(PackedAreaLight {
                area_id,
                pos: [px, py, pz],
                color: [cr, cg, cb],
                radius,
                intensity,
                flicker,
            });
        }
        out
    }

    pub fn set_area_weather(&mut self, rows: &[PackedAreaWeather]) {
        let mut w = BinWriter::with_capacity(rows.len() * 88);
        w.write_u32(rows.len() as u32);
        for wt in rows {
            w.write_str(&wt.area_id);
            for &v in &wt.fog_color {
                w.write_f32(v);
            }
            w.write_f32(wt.fog_start);
            w.write_f32(wt.fog_range);
            for &v in &wt.sun_color {
                w.write_f32(v);
            }
            for &v in &wt.hemi_sky {
                w.write_f32(v);
            }
            for &v in &wt.hemi_ground {
                w.write_f32(v);
            }
            w.write_f32(wt.rain_rate);
            w.write_f32(wt.mote_rate);
            for &v in &wt.mote_color {
                w.write_f32(v);
            }
        }
        self.set_section(TAG_WEATHER, w.into_bytes());
    }

    pub fn set_portals(&mut self, rows: &[PackedPortal]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48 + 4);
        w.write_u32(rows.len() as u32);
        for p in rows {
            w.write_str(&p.from_area);
            w.write_str(&p.to_area);
            for &v in &p.pos {
                w.write_f32(v);
            }
            w.write_str(&p.label);
            w.write_u8(p.kind);
        }
        self.set_section(TAG_PORTALS, w.into_bytes());
    }

    pub fn portals(&self) -> Vec<PackedPortal> {
        let Some(buf) = self.section(TAG_PORTALS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(from_area), Ok(to_area)) = (r.read_str(), r.read_str()) else {
                break;
            };
            let (Ok(px), Ok(py), Ok(pz)) = (r.read_f32(), r.read_f32(), r.read_f32()) else {
                break;
            };
            let (Ok(label), Ok(kind)) = (r.read_str(), r.read_u8()) else {
                break;
            };
            out.push(PackedPortal {
                from_area,
                to_area,
                pos: [px, py, pz],
                label,
                kind,
            });
        }
        out
    }

    pub fn set_world_nodes(&mut self, rows: &[PackedWorldNode]) {
        let mut w = BinWriter::with_capacity(rows.len() * 72 + 4);
        w.write_u32(rows.len() as u32);
        for n in rows {
            w.write_str(&n.id);
            w.write_str(&n.title);
            w.write_str(&n.subtitle);
            w.write_u8(n.act);
            let flags = (u8::from(n.is_town))
                | (u8::from(n.is_drlg) << 1)
                | (u8::from(n.is_outdoor) << 2)
                | (u8::from(n.is_hub) << 3);
            w.write_u8(flags);
            w.write_str(&n.pool_id);
            w.write_u8(n.rooms);
            w.write_u64(n.seed);
            w.write_f32(n.map_x);
            w.write_f32(n.map_y);
            w.write_u8(n.links.len().min(16) as u8);
            for l in n.links.iter().take(16) {
                w.write_str(l);
            }
        }
        self.set_section(TAG_WORLD_NODES, w.into_bytes());
        let mut src = BinWriter::with_capacity(rows.len() * 8 + 4);
        src.write_u32(rows.len() as u32);
        for n in rows {
            src.write_i32(n.level_area_sno);
            src.write_i32(n.world_sno);
        }
        self.set_section(TAG_WORLD_NODE_SOURCES, src.into_bytes());
    }

    pub fn world_nodes(&self) -> Vec<PackedWorldNode> {
        let Some(buf) = self.section(TAG_WORLD_NODES) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(title), Ok(subtitle)) = (r.read_str(), r.read_str(), r.read_str())
            else {
                break;
            };
            let (Ok(act), Ok(flags), Ok(pool_id), Ok(rooms), Ok(seed)) = (
                r.read_u8(),
                r.read_u8(),
                r.read_str(),
                r.read_u8(),
                r.read_u64(),
            ) else {
                break;
            };
            let (Ok(map_x), Ok(map_y), Ok(nl)) = (r.read_f32(), r.read_f32(), r.read_u8()) else {
                break;
            };
            let mut links = Vec::with_capacity(nl as usize);
            for _ in 0..nl {
                if let Ok(l) = r.read_str() {
                    links.push(l);
                }
            }
            out.push(PackedWorldNode {
                id,
                title,
                subtitle,
                act,
                is_town: (flags & 1) != 0,
                is_drlg: (flags & 2) != 0,
                is_outdoor: (flags & 4) != 0,
                is_hub: (flags & 8) != 0,
                level_area_sno: -1,
                world_sno: -1,
                pool_id,
                rooms,
                seed,
                map_x,
                map_y,
                links,
            });
        }
        if let Some(buf) = self.section(TAG_WORLD_NODE_SOURCES) {
            let mut r = BinReader::new(buf);
            if let Ok(n) = r.read_u32() {
                for node in out.iter_mut().take(n as usize) {
                    if let (Ok(la), Ok(w)) = (r.read_i32(), r.read_i32()) {
                        node.level_area_sno = la;
                        node.world_sno = w;
                    }
                }
            }
        }
        out
    }

    pub fn set_shakes(&mut self, rows: &[PackedShake]) {
        let mut w = BinWriter::with_capacity(rows.len() * 32 + 4);
        w.write_u32(rows.len() as u32);
        for s in rows {
            w.write_str(&s.id);
            w.write_i32(s.sno_id);
            w.write_f32(s.duration);
            w.write_f32(s.amplitude);
            w.write_f32(s.frequency);
        }
        self.set_section(TAG_SHAKES, w.into_bytes());
    }

    pub fn shakes(&self) -> Vec<PackedShake> {
        let Some(buf) = self.section(TAG_SHAKES) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(sno_id), Ok(duration), Ok(amplitude), Ok(frequency)) = (
                r.read_str(),
                r.read_i32(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
            ) else {
                break;
            };
            out.push(PackedShake {
                id,
                sno_id,
                duration,
                amplitude,
                frequency,
            });
        }
        out
    }

    pub fn set_skill_catalog(&mut self, rows: &[PackedSkillEntry]) {
        let mut w = BinWriter::with_capacity(rows.len() * 140 + 4);
        w.write_u32(rows.len() as u32);
        for s in rows {
            w.write_str(&s.hero_id);
            w.write_i32(s.power_sno);
            w.write_i32(s.category);
            w.write_u8(s.unlock_level);
            w.write_u8(u8::from(s.is_passive));
            w.write_str(&s.internal_name);
            w.write_str(&s.display_name);
            for rn in &s.runes {
                w.write_str(rn);
            }
            w.write_str(&s.dmg_formula);
            for &sf in &s.sf_scalars {
                w.write_f32(sf);
            }
        }
        self.set_section(TAG_SKILL_CATALOG, w.into_bytes());
    }

    pub fn skill_catalog(&self) -> Vec<PackedSkillEntry> {
        let Some(buf) = self.section(TAG_SKILL_CATALOG) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (
                Ok(hero_id),
                Ok(power_sno),
                Ok(category),
                Ok(unlock_level),
                Ok(flags),
                Ok(internal_name),
                Ok(display_name),
            ) = (
                r.read_str(),
                r.read_i32(),
                r.read_i32(),
                r.read_u8(),
                r.read_u8(),
                r.read_str(),
                r.read_str(),
            )
            else {
                break;
            };
            let mut runes: [String; 5] = std::array::from_fn(|_| String::new());
            let mut ok = true;
            for rn in &mut runes {
                match r.read_str() {
                    Ok(v) => *rn = v,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            let Ok(dmg_formula) = r.read_str() else {
                break;
            };
            let mut sf_scalars = [0.0f32; 8];
            for sf in &mut sf_scalars {
                match r.read_f32() {
                    Ok(v) => *sf = v,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
            out.push(PackedSkillEntry {
                hero_id,
                power_sno,
                category,
                unlock_level,
                is_passive: (flags & 1) != 0,
                internal_name,
                display_name,
                runes,
                dmg_formula,
                sf_scalars,
            });
        }
        out
    }

    pub fn set_area_content(&mut self, rows: &[PackedAreaContent]) {
        let mut w = BinWriter::with_capacity(rows.len() * 96 + 4);
        w.write_u32(rows.len() as u32);
        for a in rows {
            w.write_str(&a.area_id);
            for list in [&a.monsters, &a.bosses] {
                w.write_u32(list.len() as u32);
                for id in list {
                    w.write_str(id);
                }
            }
        }
        self.set_section(TAG_AREA_CONTENT, w.into_bytes());
    }

    pub fn area_content(&self) -> Vec<PackedAreaContent> {
        let Some(buf) = self.section(TAG_AREA_CONTENT) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        'rows: for _ in 0..n {
            let Ok(area_id) = r.read_str() else { break };
            let mut lists = [Vec::new(), Vec::new()];
            for list in lists.iter_mut() {
                let Ok(k) = r.read_u32() else { break 'rows };
                for _ in 0..k {
                    let Ok(id) = r.read_str() else { break 'rows };
                    list.push(id);
                }
            }
            let [monsters, bosses] = lists;
            out.push(PackedAreaContent {
                area_id,
                monsters,
                bosses,
            });
        }
        out
    }

    pub fn set_monster_skills(&mut self, rows: &[PackedMonsterSkills]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48 + 4);
        w.write_u32(rows.len() as u32);
        for m in rows {
            w.write_str(&m.id);
            w.write_u8(m.skills.len().min(255) as u8);
            for sk in m.skills.iter().take(255) {
                w.write_u8(sk.kind);
                w.write_f32(sk.range);
                w.write_f32(sk.cooldown);
            }
        }
        self.set_section(TAG_MONSTER_SKILLS, w.into_bytes());
    }

    pub fn monster_skills(&self) -> Vec<PackedMonsterSkills> {
        let Some(buf) = self.section(TAG_MONSTER_SKILLS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        'rows: for _ in 0..n {
            let (Ok(id), Ok(k)) = (r.read_str(), r.read_u8()) else {
                break;
            };
            let mut skills = Vec::with_capacity(k as usize);
            for _ in 0..k {
                let (Ok(kind), Ok(range), Ok(cooldown)) = (r.read_u8(), r.read_f32(), r.read_f32())
                else {
                    break 'rows;
                };
                skills.push(PackedSkill {
                    kind,
                    range,
                    cooldown,
                });
            }
            out.push(PackedMonsterSkills { id, skills });
        }
        out
    }

    pub fn set_monster_meta(&mut self, rows: &[PackedMonsterMeta]) {
        let mut w = BinWriter::with_capacity(rows.len() * 20 + 4);
        w.write_u32(rows.len() as u32);
        for m in rows {
            w.write_str(&m.id);
            w.write_u8(m.behavior);
            w.write_u8(u8::from(m.is_skeleton));
            w.write_u8(m.area_mask);
        }
        self.set_section(TAG_MONSTER_META, w.into_bytes());
    }

    pub fn monster_meta(&self) -> Vec<PackedMonsterMeta> {
        let Some(buf) = self.section(TAG_MONSTER_META) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(id), Ok(behavior), Ok(skel), Ok(area_mask)) =
                (r.read_str(), r.read_u8(), r.read_u8(), r.read_u8())
            else {
                break;
            };
            out.push(PackedMonsterMeta {
                id,
                behavior,
                is_skeleton: skel != 0,
                area_mask,
            });
        }
        out
    }

    pub fn set_interact_props(&mut self, rows: &[PackedInteractProp]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48 + 4);
        w.write_u32(rows.len() as u32);
        for p in rows {
            w.write_str(&p.area_id);
            w.write_u8(p.kind);
            w.write_u8(p.subtype);
            for &v in &p.pos {
                w.write_f32(v);
            }
            w.write_str(&p.label);
            w.write_i32(p.app_sno);
        }
        self.set_section(TAG_PROPS_INTERACT, w.into_bytes());
    }

    pub fn interact_props(&self) -> Vec<PackedInteractProp> {
        let Some(buf) = self.section(TAG_PROPS_INTERACT) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(area_id), Ok(kind), Ok(subtype), Ok(px), Ok(py), Ok(pz), Ok(label), Ok(app)) = (
                r.read_str(),
                r.read_u8(),
                r.read_u8(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
                r.read_str(),
                r.read_i32(),
            ) else {
                break;
            };
            out.push(PackedInteractProp {
                area_id,
                kind,
                subtype,
                pos: [px, py, pz],
                label,
                app_sno: app,
            });
        }
        out
    }

    pub fn set_ui_sprites(&mut self, rows: &[PackedUiSprite]) {
        let mut w = BinWriter::with_capacity(rows.len() * 36 + 4);
        w.write_u32(rows.len() as u32);
        for s in rows {
            w.write_str(&s.key);
            w.write_f32(s.u0);
            w.write_f32(s.v0);
            w.write_f32(s.u1);
            w.write_f32(s.v1);
        }
        self.set_section(TAG_UI_SPRITES, w.into_bytes());
    }

    pub fn ui_sprites(&self) -> Vec<PackedUiSprite> {
        let Some(buf) = self.section(TAG_UI_SPRITES) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(key), Ok(u0), Ok(v0), Ok(u1), Ok(v1)) = (
                r.read_str(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
                r.read_f32(),
            ) else {
                break;
            };
            out.push(PackedUiSprite {
                key,
                u0,
                v0,
                u1,
                v1,
            });
        }
        out
    }

    pub fn set_drlg_pools(&mut self, rows: &[PackedDrlgPoolTile]) {
        let mut w = BinWriter::with_capacity(rows.len() * 40 + 4);
        w.write_u32(rows.len() as u32);
        for t in rows {
            w.write_str(&t.pool_id);
            w.write_str(&t.area_key);
            w.write_i32(t.scene_sno);
            w.write_u8(t.exit_mask);
            w.write_u8(t.role);
        }
        self.set_section(TAG_DRLG_POOLS, w.into_bytes());
    }

    pub fn drlg_pools(&self) -> Vec<PackedDrlgPoolTile> {
        let Some(buf) = self.section(TAG_DRLG_POOLS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let (Ok(pool_id), Ok(area_key), Ok(scene_sno), Ok(exit_mask), Ok(role)) = (
                r.read_str(),
                r.read_str(),
                r.read_i32(),
                r.read_u8(),
                r.read_u8(),
            ) else {
                break;
            };
            out.push(PackedDrlgPoolTile {
                pool_id,
                area_key,
                scene_sno,
                exit_mask,
                role,
            });
        }
        out
    }

    pub fn area_weather(&self) -> Vec<PackedAreaWeather> {
        let Some(buf) = self.section(TAG_WEATHER) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        let read3 = |r: &mut BinReader<'_>| -> Option<[f32; 3]> {
            Some([r.read_f32().ok()?, r.read_f32().ok()?, r.read_f32().ok()?])
        };
        for _ in 0..n {
            let Ok(area_id) = r.read_str() else { break };
            let Some(fog_color) = read3(&mut r) else {
                break;
            };
            let (Ok(fog_start), Ok(fog_range)) = (r.read_f32(), r.read_f32()) else {
                break;
            };
            let Some(sun_color) = read3(&mut r) else {
                break;
            };
            let Some(hemi_sky) = read3(&mut r) else { break };
            let Some(hemi_ground) = read3(&mut r) else {
                break;
            };
            let (Ok(rain_rate), Ok(mote_rate)) = (r.read_f32(), r.read_f32()) else {
                break;
            };
            let Some(mote_color) = read3(&mut r) else {
                break;
            };
            out.push(PackedAreaWeather {
                area_id,
                fog_color,
                fog_start,
                fog_range,
                sun_color,
                hemi_sky,
                hemi_ground,
                rain_rate,
                mote_rate,
                mote_color,
            });
        }
        out
    }

    pub fn set_vfx_presets(&mut self, rows: &[PackedVfxPreset]) {
        let mut w = BinWriter::with_capacity(rows.len() * 40);
        w.write_u32(rows.len() as u32);
        for v in rows {
            w.write_str(&v.id);
            w.write_i32(v.sno_id);
            for &c in &v.color {
                w.write_f32(c);
            }
            w.write_f32(v.rate);
            w.write_f32(v.lifetime);
            w.write_f32(v.size);
        }
        self.set_section(TAG_PARTICLES, w.into_bytes());
    }
}

pub struct CatalogBuildSummary {
    pub catalog: CatalogPack,
    pub item_count: usize,
    pub packed_weapon_apps: usize,
    pub npc_count: usize,
    pub hero_count: usize,
    pub power_count: usize,
    pub affix_count: usize,
    pub lore_count: usize,
    pub boss_count: usize,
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
    let power_strings = arc
        .read_sno(POWERS_STRINGLIST_SNO)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default();
    let affix_strings = arc
        .read_sno(MONSTER_AFFIX_STRINGLIST_SNO)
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
    let mut hero_anims_list = Vec::new();
    let mut skillkits = Vec::new();
    let mut power_snos: BTreeSet<i32> = BTreeSet::new();
    let mut monster_affixes = Vec::new();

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
            GameBalanceTable::MonsterAffixes(rows) => {
                for r in rows {
                    if r.name.is_empty() || r.name.starts_with("MonsterAffix_Test") {
                        continue;
                    }
                    let key = r
                        .name
                        .trim_start_matches("MonsterAffix_")
                        .to_ascii_lowercase();
                    let loc = affix_strings
                        .get(&key)
                        .or_else(|| affix_strings.get(&r.name.to_ascii_lowercase()))
                        .cloned()
                        .unwrap_or_default();
                    if !loc.is_empty()
                        && !monster_affixes
                            .iter()
                            .any(|a: &PackedMonsterAffix| a.id == r.name)
                    {
                        monster_affixes.push(PackedMonsterAffix {
                            id: r.name,
                            name: loc,
                        });
                    }
                }
            }
            GameBalanceTable::Heroes(rows) => {
                for h in rows {
                    let (use_female, starter_weapon, stance_idx, overrides) =
                        hero_visual_preset(&h.name, default_weapon_app_sno);
                    let chosen_actor = if use_female && h.actor_female_sno > 0 {
                        h.actor_female_sno
                    } else {
                        h.actor_male_sno
                    };
                    let app_sno = arc
                        .read_sno_base(chosen_actor)
                        .ok()
                        .and_then(|b| Actor::parse(&b).ok())
                        .map_or(-1, |a| a.appearance_sno);
                    let weapon_app_sno =
                        if starter_weapon > 0 && arc.read_sno_base(starter_weapon).is_ok() {
                            needed_apps.entry(starter_weapon).or_insert((false, false));
                            starter_weapon
                        } else {
                            default_weapon_app_sno
                        };
                    if app_sno > 0 && arc.read_sno_base(app_sno).is_ok() {
                        needed_apps.entry(app_sno).or_insert((false, false));
                        let anims = resolve_hero_anims_for_actor(
                            arc,
                            aset_cache,
                            chosen_actor,
                            stance_idx,
                            overrides,
                        );
                        for a in anims {
                            if a > 0 {
                                needed_clips.insert((app_sno, a));
                            }
                        }
                        hero_anims_list.push(PackedHeroAnims {
                            hero_id: h.name.clone(),
                            app_sno,
                            weapon_app_sno,
                            anims,
                        });
                    }
                    if h.skillkit_sno > 0 {
                        if let Ok(sb) = arc.read_sno_base(h.skillkit_sno) {
                            if let Ok(sk) = SkillKit::parse(&sb) {
                                let actives: Vec<(i32, i32, i32)> = sk
                                    .actives
                                    .iter()
                                    .map(|a| (a.power_sno, a.category, a.unlock_level))
                                    .collect();
                                let passives: Vec<(i32, i32)> = sk
                                    .passives
                                    .iter()
                                    .map(|p| (p.power_sno, p.unlock_level))
                                    .collect();
                                for &(pw, _, _) in &actives {
                                    power_snos.insert(pw);
                                }
                                for &(pw, _) in &passives {
                                    power_snos.insert(pw);
                                }
                                skillkits.push(PackedSkillKit {
                                    sno_id: h.skillkit_sno,
                                    hero_id: h.name.clone(),
                                    active_powers: actives,
                                    passive_powers: passives,
                                });
                            }
                        }
                    }
                    let display = hero_display_zh(&h.name).to_string();
                    heroes.push(PackedHeroDef {
                        id: h.name,
                        name: display,
                        actor_male_sno: h.actor_male_sno,
                        actor_female_sno: h.actor_female_sno,
                        app_sno,
                        weapon_app_sno,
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
            (
                "leah",
                "Leah",
                "莉娅",
                "主线任务",
                npc_role::QUEST_GIVER,
                [160.0, 92.0],
                -1.4,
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

    // Place Deckard Cain inside Cain's House (`cain`).
    if let Some(cain_area) = areas.iter().find(|a| a.id == "cain") {
        if let Some(actor_sno) = arc.find_sno(SnoGroup::Actor as i32, "Cain") {
            if let Ok(ab) = arc.read_sno_base(actor_sno) {
                if let Ok(actor) = Actor::parse(&ab) {
                    if actor.appearance_sno > 0 {
                        let anims = resolve_actor_combat_anims(arc, aset_cache, actor.anim_set_sno);
                        let idle = anims[ANIM_IDLE];
                        needed_apps
                            .entry(actor.appearance_sno)
                            .or_insert((false, false));
                        if idle > 0 {
                            needed_clips.insert((actor.appearance_sno, idle));
                        }
                        let pos = snap_to_area_walkable(cain_area, [132.0, 102.0]);
                        town_npcs.push(PackedTownNpc {
                            id: "cain".into(),
                            area_id: "cain".into(),
                            name: "迪卡德·凯恩".into(),
                            title: "主线任务".into(),
                            role: npc_role::QUEST_GIVER,
                            pos,
                            yaw: 1.5,
                            app_sno: actor.appearance_sno,
                            idle_anim_sno: idle,
                        });
                    }
                }
            }
        }
    }

    // Place Captain Rumford at the burning New Tristram Gate (`town_attack`).
    if let Some(gate_area) = areas.iter().find(|a| a.id == "town_attack") {
        let rumford_actor = arc
            .find_sno(SnoGroup::Actor as i32, "CaptainRumfoord")
            .or_else(|| arc.find_sno(SnoGroup::Actor as i32, "TristramGuard_C_GateAttack"));
        if let Some(actor_sno) = rumford_actor {
            if let Ok(ab) = arc.read_sno_base(actor_sno) {
                if let Ok(actor) = Actor::parse(&ab) {
                    if actor.appearance_sno > 0 {
                        let anims = resolve_actor_combat_anims(arc, aset_cache, actor.anim_set_sno);
                        let idle = anims[ANIM_IDLE];
                        needed_apps
                            .entry(actor.appearance_sno)
                            .or_insert((false, false));
                        if idle > 0 {
                            needed_clips.insert((actor.appearance_sno, idle));
                        }
                        let pos = snap_to_area_walkable(gate_area, [142.0, 204.0]);
                        town_npcs.push(PackedTownNpc {
                            id: "rumford".into(),
                            area_id: "town_attack".into(),
                            name: "拉姆福德队长".into(),
                            title: "新崔斯特姆民兵".into(),
                            role: npc_role::QUEST_GIVER,
                            pos,
                            yaw: -2.4,
                            app_sno: actor.appearance_sno,
                            idle_anim_sno: idle,
                        });
                    }
                }
            }
        }
    }

    // Place interactive shrine gizmo in Cathedral (`cathedral`).
    let mut gizmos = Vec::new();
    if let Some(cath) = areas.iter().find(|a| a.id == "cathedral") {
        let shrine_app = arc
            .read_sno_base(176074)
            .ok()
            .and_then(|b| Actor::parse(&b).ok())
            .map_or(-1, |a| a.appearance_sno);
        if shrine_app > 0 && arc.read_sno_base(shrine_app).is_ok() {
            needed_apps.entry(shrine_app).or_insert((false, false));
            gizmos.push(PackedGizmo {
                id: "cath_seal".into(),
                area_id: "cathedral".into(),
                name: "古代封印祭坛".into(),
                pos: snap_to_area_walkable(cath, [129.0, 236.0]),
                app_sno: shrine_app,
            });
        }
    }

    // Bosses come from `BossEncounter` data (`model::content`); the packer sets them.
    let bosses: Vec<PackedBossDef> = Vec::new();

    // Pack reusable 3D templates for destructible props, chests, and shrines (`area_id = "@tpl"`).
    let mut interact_props = Vec::new();
    let tpl_specs: &[(u8, u8, i32, &str)] = &[
        (0, 0, 81431, "木桶"),
        (0, 1, 5852, "骨灰坛"),
        (0, 2, 101192, "旧木桶"),
        (1, 0, 96522, "宝箱"),
        (1, 1, 96993, "华丽宝箱"),
        (2, 0, 176074, "祝福圣坛"),
        (2, 1, 176077, "狂乱圣坛"),
        (2, 2, 176075, "启迪圣坛"),
        (2, 3, 176076, "幸运圣坛"),
        (2, 4, 138989, "治疗之井"),
    ];
    for &(kind, subtype, actor_sno, label) in tpl_specs {
        let app_sno = arc
            .read_sno_base(actor_sno)
            .ok()
            .and_then(|b| Actor::parse(&b).ok())
            .map_or(-1, |a| a.appearance_sno);
        if app_sno > 0 && arc.read_sno_base(app_sno).is_ok() {
            needed_apps.entry(app_sno).or_insert((false, false));
            interact_props.push(PackedInteractProp {
                area_id: "@tpl".into(),
                kind,
                subtype,
                pos: [0.0; 3],
                label: label.into(),
                app_sno,
            });
        }
    }

    // Parse real Quest summaries.
    let mut quests = Vec::new();
    for (sno_id, id) in [(72061, "SkeletonKing"), (87700, "ProtectorOfTristram")] {
        if let Ok(qb) = arc.read_sno_base(sno_id) {
            if let Ok(q) = Quest::parse(&qb) {
                quests.push(PackedQuestSummary {
                    sno_id,
                    id: id.into(),
                    step_count: q.parsed_step_count.min(u16::MAX as usize) as u16,
                });
            }
        }
    }

    // Extract real localized Act I dialogues.
    let dialogues = collect_act1_dialogues(arc);
    let lore = collect_act1_lore(arc);
    let area_lights = collect_area_lights(areas);
    let area_weather = collect_area_weather(arc);
    let vfx_presets = collect_vfx_presets(arc);
    // Pack a few offhand appearance meshes for full-body paperdoll gear swaps.
    for off_sno in [405428, 14841, 141547] {
        if arc.read_sno_base(off_sno).is_ok() {
            needed_apps.entry(off_sno).or_insert((false, false));
        }
    }

    let mut powers = Vec::with_capacity(power_snos.len());
    type PowerDetail = (String, String, [String; 5], String, [f32; 8]);
    let mut power_details: HashMap<i32, PowerDetail> = HashMap::with_capacity(power_snos.len());
    const RUNE_KEYS: [&str; 5] = ["a", "b", "c", "d", "e"];
    const RUNE_FALLBACK: [&str; 5] = ["符文 A", "符文 B", "符文 C", "符文 D", "符文 E"];
    for psno in power_snos {
        let toc_name = arc.sno_name(psno).unwrap_or("").to_string();
        let parsed = arc
            .read_sno_base(psno)
            .ok()
            .and_then(|b| Power::parse(&b).ok());
        let (internal_name, tag_count, formula_count, dmg_formula, sf_scalars) =
            if let Some(ref p) = parsed {
                let nm = if p.name.is_empty() {
                    toc_name.clone()
                } else {
                    p.name.clone()
                };
                let valid_formulas: Vec<&str> = p
                    .formulas()
                    .into_iter()
                    .map(|(_, s)| s.trim())
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 96
                            && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
                            && (s.contains("SF_") || s.bytes().any(|b| b.is_ascii_digit()))
                    })
                    .collect();
                let f_str = valid_formulas
                    .iter()
                    .copied()
                    .find(|s| {
                        s.contains("SF_")
                            && (s.contains('+')
                                || s.contains('-')
                                || s.contains('*')
                                || s.contains('/')
                                || s.contains('('))
                    })
                    .or_else(|| valid_formulas.iter().copied().find(|s| s.contains("SF_")))
                    .or_else(|| {
                        valid_formulas.iter().copied().find(|s| {
                            s.contains('+') || s.contains('*') || s.contains('/') || s.contains('(')
                        })
                    })
                    .or_else(|| valid_formulas.first().copied())
                    .unwrap_or("")
                    .to_string();
                (
                    nm,
                    (p.general_tags.len().min(u16::MAX as usize)) as u16,
                    (p.formula_count().min(u16::MAX as usize)) as u16,
                    f_str,
                    p.script_scalars(),
                )
            } else {
                (toc_name.clone(), 0, 0, String::new(), [0.0; 8])
            };
        let lk = toc_name.to_ascii_lowercase();
        let display_name = power_strings
            .get(&format!("{lk}_name"))
            .or_else(|| power_strings.get(&lk))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| internal_name.clone());
        let runes: [String; 5] = std::array::from_fn(|ri| {
            let rk = RUNE_KEYS[ri];
            power_strings
                .get(&format!("rune_{rk}#{lk}"))
                .or_else(|| power_strings.get(&format!("{lk}_var_{rk}_name")))
                .or_else(|| power_strings.get(&format!("{lk}_rune_{rk}_name")))
                .or_else(|| power_strings.get(&format!("{lk}_rune_{rk}")))
                .or_else(|| power_strings.get(&format!("{lk}#rune_{rk}")))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| RUNE_FALLBACK[ri].to_string())
        });
        power_details.insert(
            psno,
            (
                internal_name.clone(),
                display_name.clone(),
                runes,
                dmg_formula,
                sf_scalars,
            ),
        );
        powers.push(PackedPowerInfo {
            sno_id: psno,
            internal_name,
            display_name,
            tag_count,
            formula_count,
        });
    }

    let mut skill_catalog = Vec::new();
    for sk in &skillkits {
        for &(psno, category, unlock_lv) in &sk.active_powers {
            let Some((iname, dname, runes, formula, sf)) = power_details.get(&psno) else {
                continue;
            };
            skill_catalog.push(PackedSkillEntry {
                hero_id: sk.hero_id.clone(),
                power_sno: psno,
                category,
                unlock_level: unlock_lv.clamp(1, 70) as u8,
                is_passive: false,
                internal_name: iname.clone(),
                display_name: dname.clone(),
                runes: runes.clone(),
                dmg_formula: formula.clone(),
                sf_scalars: *sf,
            });
        }
        for &(psno, unlock_lv) in &sk.passive_powers {
            let Some((iname, dname, _, formula, sf)) = power_details.get(&psno) else {
                continue;
            };
            skill_catalog.push(PackedSkillEntry {
                hero_id: sk.hero_id.clone(),
                power_sno: psno,
                category: -1,
                unlock_level: unlock_lv.clamp(1, 70) as u8,
                is_passive: true,
                internal_name: iname.clone(),
                display_name: dname.clone(),
                runes: std::array::from_fn(|_| String::new()),
                dmg_formula: formula.clone(),
                sf_scalars: *sf,
            });
        }
    }

    let item_count = items.len();
    let npc_count = town_npcs.len();
    let hero_count = hero_anims_list.len();
    let power_count = powers.len();
    let affix_count = monster_affixes.len();
    let lore_count = lore.len();
    let boss_count = bosses.len();
    let packed_weapon_apps = weapon_app_set.len();
    catalog.set_items(&items);
    catalog.set_exp_table(&exp_table);
    catalog.set_monster_levels(&monster_levels);
    catalog.set_handicap_levels(&handicap_levels);
    catalog.set_heroes(&heroes);
    catalog.set_town_npcs(&town_npcs);
    catalog.set_hero_anims(&hero_anims_list);
    catalog.set_skillkits(&skillkits);
    catalog.set_powers(&powers);
    catalog.set_skill_catalog(&skill_catalog);
    catalog.set_monster_affixes(&monster_affixes);
    catalog.set_quests(&quests);
    catalog.set_dialogues(&dialogues);
    catalog.set_lore(&lore);
    catalog.set_bosses(&bosses);
    catalog.set_gizmos(&gizmos);
    catalog.set_interact_props(&interact_props);
    catalog.set_area_lights(&area_lights);
    catalog.set_area_weather(&area_weather);
    catalog.set_vfx_presets(&vfx_presets);

    CatalogBuildSummary {
        catalog,
        item_count,
        packed_weapon_apps,
        npc_count,
        hero_count,
        power_count,
        affix_count,
        lore_count,
        boss_count,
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

fn hero_visual_preset(
    name: &str,
    default_weapon: i32,
) -> (bool, i32, usize, [Option<&'static str>; 4]) {
    match name {
        "Barbarian" => (
            false,
            12704, // Axe_norm_base_04
            stance::ONE_HAND_SLASH,
            [
                Some("barbarian_male_1HS_Cleave_01"),
                Some("barbarian_male_1HS_Cleave_02"),
                Some("barbarian_male_1HS_Whirlwind"),
                Some("barbarian_male_1HS_Furious_Charge_Loop"),
            ],
        ),
        "DemonHunter" => (
            true,
            82625, // HandXBow_norm_base_01
            8,
            [
                Some("demonhunter_female_1hxbow_attack_01"),
                Some("demonhunter_female_1hxbow_attack_01"),
                Some("demonhunter_female_1hxbow_attack_01"),
                None,
            ],
        ),
        "Wizard" => (
            true,
            17462, // Wand_norm_base_01
            stance::ONE_HAND_SLASH,
            [
                Some("wizard_female_1hs_attack_01_spell"),
                Some("wizard_female_1hs_attack_01"),
                Some("wizard_female_1hs_attack_01_spell"),
                None,
            ],
        ),
        "WitchDoctor" => (
            false,
            139103, // CeremonialDagger_norm_base_01
            stance::ONE_HAND_SLASH,
            [
                Some("witchdoctor_male_1hs_attack_01"),
                Some("witchdoctor_male_1hs_attack_04"),
                Some("witchdoctor_male_1hs_attack_01"),
                None,
            ],
        ),
        "Monk" => (
            false,
            908, // FistWeapon_norm_base_01
            stance::ONE_HAND_SLASH,
            [
                Some("monk_male_1hf_attack_01"),
                Some("monk_male_1hs_attack_01"),
                Some("monk_male_1hf_attack_01"),
                None,
            ],
        ),
        "Crusader" => (
            false,
            403811, // p1_flail1h_norm_unique_01
            stance::ONE_HAND_SLASH,
            [
                Some("x1_crusader_male_1hs_attack_01"),
                Some("x1_crusader_male_1hs_attack_blessedhammer"),
                Some("x1_crusader_male_1hs_attack_crushing_whirl"),
                None,
            ],
        ),
        "Necromancer" => (
            false,
            450339, // p4_scythe_norm_base_01
            stance::ONE_HAND_SLASH,
            [
                Some("p6_necro_male_1hs_attack_01"),
                Some("p6_necro_male_1hs_attack_01"),
                Some("p6_necro_male_1hs_attack_01"),
                None,
            ],
        ),
        _ => (false, default_weapon, stance::ONE_HAND_SLASH, [None; 4]),
    }
}

fn collect_area_lights(areas: &[PackedArea]) -> Vec<PackedAreaLight> {
    let mut out = Vec::new();
    let specs = [
        (
            "tristram",
            [161.7, 75.0],
            4.5,
            [0.32, 0.72, 1.0],
            26.0,
            1.15,
            0.08,
        ),
        (
            "tristram",
            [173.0, 67.0],
            6.0,
            [1.0, 0.62, 0.24],
            28.0,
            1.25,
            0.22,
        ),
        (
            "tristram",
            [145.0, 89.0],
            6.0,
            [1.0, 0.70, 0.30],
            24.0,
            1.00,
            0.16,
        ),
        (
            "tristram",
            [160.0, 94.0],
            6.0,
            [1.0, 0.76, 0.38],
            22.0,
            0.90,
            0.14,
        ),
        (
            "cathedral",
            [129.0, 236.0],
            7.0,
            [1.0, 0.84, 0.40],
            34.0,
            1.40,
            0.18,
        ),
        (
            "cathedral",
            [118.0, 224.0],
            6.5,
            [1.0, 0.56, 0.20],
            30.0,
            1.25,
            0.26,
        ),
        (
            "cathedral",
            [144.0, 224.0],
            6.5,
            [1.0, 0.56, 0.20],
            30.0,
            1.25,
            0.26,
        ),
        (
            "cathedral",
            [126.0, 254.0],
            6.5,
            [0.36, 0.76, 1.0],
            32.0,
            1.05,
            0.12,
        ),
        (
            "cain",
            [131.0, 108.0],
            6.5,
            [1.0, 0.72, 0.36],
            32.0,
            1.25,
            0.15,
        ),
        (
            "inn",
            [116.0, 80.0],
            6.5,
            [1.0, 0.64, 0.28],
            34.0,
            1.35,
            0.20,
        ),
        (
            "town_attack",
            [142.0, 204.0],
            6.5,
            [1.0, 0.56, 0.20],
            36.0,
            1.45,
            0.26,
        ),
        (
            "town_attack",
            [112.0, 186.0],
            6.0,
            [1.0, 0.48, 0.16],
            32.0,
            1.25,
            0.22,
        ),
        (
            "old_ruins",
            [220.0, 220.0],
            6.5,
            [1.0, 0.62, 0.26],
            32.0,
            1.20,
            0.20,
        ),
        (
            "weeping_hollow",
            [64.0, 64.0],
            6.5,
            [0.44, 0.72, 1.0],
            34.0,
            1.15,
            0.14,
        ),
        (
            "festering_woods",
            [60.0, 60.0],
            6.5,
            [0.42, 0.92, 0.52],
            34.0,
            1.15,
            0.18,
        ),
        (
            "highlands",
            [340.0, 140.0],
            7.0,
            [1.0, 0.62, 0.26],
            36.0,
            1.30,
            0.22,
        ),
        (
            "halls_of_agony",
            [120.0, 120.0],
            7.0,
            [1.0, 0.36, 0.14],
            38.0,
            1.45,
            0.28,
        ),
    ];
    for (area_id, xy, dz, color, radius, intensity, flicker) in specs {
        let z = areas
            .iter()
            .find(|a| a.id == area_id)
            .map_or(0.0, |a| snap_to_area_walkable(a, xy)[2]);
        out.push(PackedAreaLight {
            area_id: area_id.into(),
            pos: [xy[0], xy[1], z + dz],
            color,
            radius,
            intensity,
            flicker,
        });
    }
    out
}

fn collect_area_weather(arc: &CascArchive) -> Vec<PackedAreaWeather> {
    let has_rain_sno = arc
        .read_sno_base(414628)
        .ok()
        .and_then(|b| opend3_formats::vfx::parse_weather(&b).ok())
        .is_some();
    vec![
        PackedAreaWeather {
            area_id: "tristram".into(),
            fog_color: [0.06, 0.09, 0.13],
            fog_start: 85.0,
            fog_range: 140.0,
            sun_color: [0.68, 0.74, 0.88],
            hemi_sky: [0.30, 0.38, 0.56],
            hemi_ground: [0.18, 0.17, 0.16],
            rain_rate: if has_rain_sno { 110.0 } else { 80.0 },
            mote_rate: 12.0,
            mote_color: [0.72, 0.86, 1.0],
        },
        PackedAreaWeather {
            area_id: "cathedral".into(),
            fog_color: [0.04, 0.05, 0.08],
            fog_start: 75.0,
            fog_range: 130.0,
            sun_color: [0.76, 0.72, 0.68],
            hemi_sky: [0.28, 0.32, 0.44],
            hemi_ground: [0.16, 0.14, 0.13],
            rain_rate: 0.0,
            mote_rate: 32.0,
            mote_color: [1.0, 0.72, 0.34],
        },
        PackedAreaWeather {
            area_id: "cain".into(),
            fog_color: [0.07, 0.05, 0.04],
            fog_start: 70.0,
            fog_range: 120.0,
            sun_color: [0.88, 0.74, 0.54],
            hemi_sky: [0.40, 0.34, 0.28],
            hemi_ground: [0.22, 0.16, 0.12],
            rain_rate: 0.0,
            mote_rate: 20.0,
            mote_color: [1.0, 0.86, 0.54],
        },
        PackedAreaWeather {
            area_id: "inn".into(),
            fog_color: [0.08, 0.05, 0.04],
            fog_start: 70.0,
            fog_range: 120.0,
            sun_color: [0.92, 0.72, 0.50],
            hemi_sky: [0.42, 0.32, 0.24],
            hemi_ground: [0.24, 0.16, 0.12],
            rain_rate: 0.0,
            mote_rate: 22.0,
            mote_color: [1.0, 0.78, 0.42],
        },
        PackedAreaWeather {
            area_id: "town_attack".into(),
            fog_color: [0.07, 0.07, 0.11],
            fog_start: 78.0,
            fog_range: 132.0,
            sun_color: [0.76, 0.68, 0.74],
            hemi_sky: [0.34, 0.36, 0.52],
            hemi_ground: [0.22, 0.16, 0.14],
            rain_rate: if has_rain_sno { 95.0 } else { 70.0 },
            mote_rate: 26.0,
            mote_color: [1.0, 0.64, 0.24],
        },
        PackedAreaWeather {
            area_id: "old_ruins".into(),
            fog_color: [0.05, 0.07, 0.11],
            fog_start: 76.0,
            fog_range: 132.0,
            sun_color: [0.64, 0.72, 0.88],
            hemi_sky: [0.28, 0.36, 0.54],
            hemi_ground: [0.16, 0.16, 0.16],
            rain_rate: 55.0,
            mote_rate: 16.0,
            mote_color: [0.78, 0.86, 1.0],
        },
        PackedAreaWeather {
            area_id: "weeping_hollow".into(),
            fog_color: [0.04, 0.07, 0.11],
            fog_start: 68.0,
            fog_range: 120.0,
            sun_color: [0.58, 0.70, 0.90],
            hemi_sky: [0.24, 0.36, 0.56],
            hemi_ground: [0.14, 0.16, 0.18],
            rain_rate: 65.0,
            mote_rate: 22.0,
            mote_color: [0.56, 0.82, 1.0],
        },
        PackedAreaWeather {
            area_id: "festering_woods".into(),
            fog_color: [0.04, 0.08, 0.06],
            fog_start: 64.0,
            fog_range: 116.0,
            sun_color: [0.62, 0.78, 0.64],
            hemi_sky: [0.24, 0.42, 0.32],
            hemi_ground: [0.14, 0.18, 0.12],
            rain_rate: 30.0,
            mote_rate: 28.0,
            mote_color: [0.56, 0.96, 0.58],
        },
        PackedAreaWeather {
            area_id: "highlands".into(),
            fog_color: [0.07, 0.06, 0.09],
            fog_start: 80.0,
            fog_range: 138.0,
            sun_color: [0.80, 0.70, 0.64],
            hemi_sky: [0.34, 0.34, 0.46],
            hemi_ground: [0.20, 0.16, 0.14],
            rain_rate: 40.0,
            mote_rate: 20.0,
            mote_color: [1.0, 0.76, 0.42],
        },
        PackedAreaWeather {
            area_id: "halls_of_agony".into(),
            fog_color: [0.08, 0.03, 0.03],
            fog_start: 62.0,
            fog_range: 112.0,
            sun_color: [0.92, 0.56, 0.40],
            hemi_sky: [0.38, 0.20, 0.18],
            hemi_ground: [0.22, 0.10, 0.08],
            rain_rate: 0.0,
            mote_rate: 42.0,
            mote_color: [1.0, 0.42, 0.16],
        },
    ]
}

fn collect_vfx_presets(arc: &CascArchive) -> Vec<PackedVfxPreset> {
    let mut out = Vec::new();
    for (id, sno, color, rate, life, size) in [
        ("ember_smoke", 1543, [1.0, 0.58, 0.20, 0.85], 24.0, 1.4, 0.8),
        ("hit_spark", 1543, [1.0, 0.86, 0.48, 0.95], 16.0, 0.38, 0.55),
        (
            "arcane_mote",
            1543,
            [0.72, 0.46, 1.0, 0.90],
            20.0,
            0.65,
            0.65,
        ),
    ] {
        let verified = arc
            .read_sno_base(sno)
            .ok()
            .and_then(|b| opend3_formats::vfx::parse_particle(&b).ok())
            .is_some();
        out.push(PackedVfxPreset {
            id: id.into(),
            sno_id: if verified { sno } else { -1 },
            color,
            rate,
            lifetime: life,
            size,
        });
    }
    out
}

fn read_sl_map(arc: &CascArchive, sno_id: i32) -> HashMap<String, String> {
    arc.read_sno(sno_id)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default()
}

fn collect_act1_dialogues(arc: &CascArchive) -> Vec<PackedDialogue> {
    let mut out = Vec::new();

    // Captain Rumford — New Tristram Gate opening (exact Act I start)
    let rum2_sl = read_sl_map(arc, 198200); // Conv_Rumford_GateIntro2
    let rum1_sl = read_sl_map(arc, 151088); // Conv_Rumford_GateIntro
    let rum_open_sl = read_sl_map(arc, 151103); // Conv_Rumford_OpenGates
    out.push(PackedDialogue {
        id: "rumford_gate".into(),
        lines: vec![
            PackedDialogueLine {
                speaker: "民兵哨兵".into(),
                class_filter: String::new(),
                text: rum2_sl
                    .get("line5")
                    .cloned()
                    .unwrap_or_else(|| "拉姆福德队长，有更多的亡灵出现了！".into()),
                voice_key: "voice_rumford_warn".into(),
            },
            PackedDialogueLine {
                speaker: "拉姆福德队长".into(),
                class_filter: String::new(),
                text: rum2_sl
                    .get("line6")
                    .cloned()
                    .unwrap_or_else(|| "先把这波活死人摆平了再给你开门吧！".into()),
                voice_key: "voice_rumford_gate".into(),
            },
            PackedDialogueLine {
                speaker: "拉姆福德队长".into(),
                class_filter: String::new(),
                text: rum1_sl.get("line3").cloned().unwrap_or_else(|| {
                    "它砸在了老教堂的房顶上。当时只有一个幸存者——莉娅。你应该跟她谈谈。".into()
                }),
                voice_key: "voice_rumford_star".into(),
            },
        ],
    });
    out.push(PackedDialogue {
        id: "rumford_open".into(),
        lines: vec![PackedDialogueLine {
            speaker: "拉姆福德队长".into(),
            class_filter: String::new(),
            text: rum_open_sl.get("line1").cloned().unwrap_or_else(|| {
                "我从没见过这么英勇的战士！守卫，打开大门！莉娅就在屠牛旅馆。".into()
            }),
            voice_key: "voice_rumford_open".into(),
        }],
    });

    let cain_sl = read_sl_map(arc, 51499); // Conv_A1C1CainIntro
    let mut cain_lines = Vec::new();
    let greet = cain_sl
        .get("line6")
        .cloned()
        .unwrap_or_else(|| "谢谢，但你为什么要冒险前来救我呢？".into());
    cain_lines.push(PackedDialogueLine {
        speaker: "迪卡德·凯恩".into(),
        class_filter: String::new(),
        text: greet,
        voice_key: "voice_cain_greet".into(),
    });
    let class_keys = [
        ("Barbarian", "line25", "野蛮人"),
        ("DemonHunter", "line25dhunter", "猎魔人"),
        ("Wizard", "line25wiz", "魔法师"),
        ("WitchDoctor", "line25witchdoc", "巫医"),
        ("Monk", "line25monk", "武僧"),
        ("Crusader", "line25crusader", "圣教军"),
        ("Necromancer", "line25necromancer", "死灵法师"),
    ];
    for (cls_id, key, speaker) in class_keys {
        if let Some(txt) = cain_sl.get(key) {
            cain_lines.push(PackedDialogueLine {
                speaker: speaker.into(),
                class_filter: cls_id.into(),
                text: txt.clone(),
                voice_key: "voice_cain_sk_quest".into(),
            });
        }
    }
    out.push(PackedDialogue {
        id: "cain_intro".into(),
        lines: cain_lines,
    });

    let sk_sl = read_sl_map(arc, 51525); // Conv_A1C1SkeletonKingTauntCain
    out.push(PackedDialogue {
        id: "sk_taunt".into(),
        lines: vec![
            PackedDialogueLine {
                speaker: "骷髅王".into(),
                class_filter: String::new(),
                text: sk_sl.get("line2").cloned().unwrap_or_else(|| {
                    "陨星的力量唤醒了我，很快，所有人都将遭受我所经历的痛苦。卫兵！拿他的首级来见我。"
                        .into()
                }),
                voice_key: "voice_sk_taunt".into(),
            },
            PackedDialogueLine {
                speaker: "迪卡德·凯恩".into(),
                class_filter: String::new(),
                text: sk_sl
                    .get("line8")
                    .cloned()
                    .unwrap_or_else(|| "骷髅王？".into()),
                voice_key: "voice_cain_gasp".into(),
            },
        ],
    });

    let leah_sl = read_sl_map(arc, 198542); // conv_leah_cainrescueintro_new
    let mut leah_lines = Vec::new();
    let leah_voices = ["voice_leah_intro_0", "voice_leah_intro_1"];
    let mut keys: Vec<&String> = leah_sl
        .keys()
        .filter(|k| !k.ends_with('f') && !k.ends_with('m') && k.starts_with("line"))
        .collect();
    keys.sort();
    for (idx, k) in keys.into_iter().take(2).enumerate() {
        if let Some(v) = leah_sl.get(k) {
            if !v.trim().is_empty() {
                leah_lines.push(PackedDialogueLine {
                    speaker: "莉娅".into(),
                    class_filter: String::new(),
                    text: v.clone(),
                    voice_key: leah_voices[idx.min(1)].into(),
                });
            }
        }
    }
    if leah_lines.is_empty() {
        leah_lines.push(PackedDialogueLine {
            speaker: "莉娅".into(),
            class_filter: String::new(),
            text: "陨星坠落在大教堂里，迪卡德叔叔仍在等我们。请先去凯恩的房子找他，再前往李奥瑞克的密道。"
                .into(),
            voice_key: "voice_leah_intro_0".into(),
        });
    }
    out.push(PackedDialogue {
        id: "leah_intro".into(),
        lines: leah_lines,
    });
    out.push(PackedDialogue {
        id: "leah_turnin".into(),
        lines: vec![PackedDialogueLine {
            speaker: "莉娅".into(),
            class_filter: String::new(),
            text: "你击败了骷髅王，救下了新崔斯特姆！这件传奇遗物与赏金请你收下，我们的旅程才刚刚开始。"
                .into(),
            voice_key: "voice_leah_turnin".into(),
        }],
    });
    let bs_sl = read_sl_map(arc, 198293); // Conv_BlacksmithIntro_New
    out.push(PackedDialogue {
        id: "blacksmith_intro".into(),
        lines: vec![PackedDialogueLine {
            speaker: "铁匠 海德格".into(),
            class_filter: String::new(),
            text: bs_sl
                .get("line14")
                .cloned()
                .unwrap_or_else(|| "这批活死人越来越猖狂了，来我这儿打造趁手的兵刃吧！".into()),
            voice_key: "voice_blacksmith_intro".into(),
        }],
    });
    out
}

fn collect_act1_lore(arc: &CascArchive) -> Vec<PackedLore> {
    let lore_titles = read_sl_map(arc, LORE_STRINGLIST_SNO);
    let specs = [
        (211570, "lore_skeletonking", "lore_skeletonking", "骷髅王"),
        (115115, "cainjournal", "cainjournal", "凯恩的日志"),
        (211567, "lore_newtristram", "lore_newtristram", "新崔斯特姆"),
        (
            84556,
            "leoricjournal_part1",
            "leoricjournal_part1",
            "李奥瑞克的日志一",
        ),
        (
            86639,
            "leahjournal_partone",
            "leahjournal_partone",
            "莉娅的日志一",
        ),
    ];
    let mut out = Vec::new();
    for (sno_id, id, title_key, fallback_title) in specs {
        let title = lore_titles
            .get(title_key)
            .cloned()
            .unwrap_or_else(|| fallback_title.into());
        let mut body = String::new();
        if let Ok(lb) = arc.read_sno_base(sno_id) {
            if let Ok(lore) = Lore::parse(&lb) {
                if let Some(conv_name) = arc.sno_name(lore.conversation_sno) {
                    let sl_name = format!("Conv_{conv_name}");
                    if let Some(sl_sno) = arc.find_sno(SnoGroup::StringList as i32, &sl_name) {
                        let sl = read_sl_map(arc, sl_sno);
                        let mut parts: Vec<(&String, &String)> = sl
                            .iter()
                            .filter(|(k, v)| {
                                !k.ends_with('f') && !k.ends_with('m') && !v.trim().is_empty()
                            })
                            .collect();
                        parts.sort_by_key(|(k, _)| *k);
                        body = parts
                            .into_iter()
                            .map(|(_, v)| v.trim())
                            .collect::<Vec<_>>()
                            .join(" ");
                    }
                }
            }
        }
        if !body.is_empty() {
            out.push(PackedLore {
                id: id.into(),
                sno_id,
                title,
                body,
            });
        }
    }
    out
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

pub(crate) fn snap_to_area_walkable(area: &PackedArea, hint: [f32; 2]) -> [f32; 3] {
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
