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
use opend3_formats::gamebalance::{GameBalance, GameBalanceTable};
use opend3_formats::power::Power;
use opend3_formats::skillkit::SkillKit;
use opend3_formats::stringlist::StringList;
use opend3_formats::SnoGroup;
use opend3_sim::items::{
    AffixKind, AffixModifier, EquipSlot, ItemRarity, ItemTemplate, SetCatalog, SetTier,
};

use crate::archive::PackedArea;
use crate::model::story::StoryBuild;
use crate::preset::{resolve_actor_combat_anims, resolve_hero_anims_for_actor};
use crate::{ANIM_IDLE, ANIM_SLOT_COUNT};

const OD3CAT_MAGIC: [u8; 8] = *b"OD3CAT1\0";
const OD3CAT_VERSION: u32 = 1;
const MONSTERS_STRINGLIST_SNO: i32 = 52021;
pub(crate) const POWERS_STRINGLIST_SNO: i32 = 52026;
const MONSTER_AFFIX_STRINGLIST_SNO: i32 = 52018;
const LORE_STRINGLIST_SNO: i32 = 52015;
const MAX_PACKED_WEAPON_APPS: usize = 12;

/// Editable offline economy weights. Client data does not contain server rates.
pub const TAG_LOOT_POLICY: [u8; 4] = *b"LOOT";
pub const TAG_ITEMS: [u8; 4] = *b"ITM2";
const LEGACY_ITEMS: [u8; 4] = *b"ITEM";
const TAG_INTRINSIC: [u8; 4] = *b"IATR";
const TAG_SETS: [u8; 4] = *b"SETS";
/// Affixes from data.
pub const TAG_AFFIXES: [u8; 4] = *b"AFX2";
const LEGACY_AFFIXES: [u8; 4] = *b"AFFX";
/// Artisan recipes from data.
pub const TAG_RECIPES: [u8; 4] = *b"RCP3";
const TAG_RECIPES_V2: [u8; 4] = *b"RCP2";
const LEGACY_RECIPES: [u8; 4] = *b"RCPE";
/// Gems and their socket effects.
pub const TAG_GEMS: [u8; 4] = *b"GEMS";
/// Jeweler gem combines.
pub const TAG_GEM_RECIPES: [u8; 4] = *b"GMR2";
const LEGACY_GEM_RECIPES: [u8; 4] = *b"GMRC";
pub const TAG_EXP: [u8; 4] = *b"XPTB";
pub const TAG_MONSTER_LEVELS: [u8; 4] = *b"MLVL";
pub const TAG_HANDICAP: [u8; 4] = *b"HAND";
pub const TAG_HEROES: [u8; 4] = *b"HERO";
pub const TAG_TOWN_NPCS: [u8; 4] = *b"TNPC";
pub const TAG_HERO_ANIMS: [u8; 4] = *b"HANI";
pub const TAG_SKILLKITS: [u8; 4] = *b"SKIT";
pub const TAG_POWERS: [u8; 4] = *b"POWR";
pub const TAG_MONSTER_AFFIXES: [u8; 4] = *b"MAFX";
/// Quests, objectives and conversations from data (`story_io`).
pub const TAG_STORY: [u8; 4] = *b"STRY";
pub const TAG_LORE: [u8; 4] = *b"LORE";
pub const TAG_BOSSES: [u8; 4] = *b"BOSS";
pub const TAG_GIZMOS: [u8; 4] = *b"GZMO";
const TAG_TRIGGER_VOLUMES: [u8; 4] = *b"QTRG";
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
const TAG_AREA_WEIGHTS: [u8; 4] = *b"AWGT";
/// Per-monster data-classified special skills.
const TAG_MONSTER_SKILLS_V2: [u8; 4] = *b"MSK2";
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
    pub const JEWELER: u8 = 4;
    pub const MYSTIC: u8 = 5;
    /// A placed speaker only available during the matching talk objective.
    pub const STEP_SPEAKER: u8 = 6;
    /// Non-interactive observer scoped to a single fight. The instance id
    /// includes the quest and step, so the same actor can appear elsewhere.
    pub const STEP_OBSERVER: u8 = 7;

    pub fn observer_id(actor: &str, quest: i32, step: i32) -> String {
        format!("{actor}#{quest}.{step}")
    }
    pub fn observer_step(id: &str) -> Option<(&str, i32, i32)> {
        let (actor, scope) = id.rsplit_once('#')?;
        let (quest, step) = scope.split_once('.')?;
        let (q, s) = (quest.parse().ok()?, step.parse().ok()?);
        (!actor.is_empty() && q > 0 && s >= 0).then_some((actor, q, s))
    }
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
    pub armor_delta: f32,
    /// Item type GBID and its ancestors.
    pub type_hashes: Vec<i32>,
    pub intrinsic: Vec<AffixModifier>,
    /// Eligible stat template even if the model is unavailable.
    pub usable: bool,
}

/// An affix from data (`AffixList`).
#[derive(Clone, Debug, PartialEq)]
pub struct PackedAffix {
    /// Includes the first modifier. Empty in scalar legacy records.
    pub modifiers: Vec<AffixModifier>,
    pub id: String,
    /// `opend3_sim::items::AffixKind`.
    pub kind: u8,
    pub min: f32,
    pub max: f32,
    pub ilvl_min: u16,
    pub ilvl_max: u16,
    pub group: i32,
    pub legendary_only: bool,
    pub item_types: Vec<i32>,
}

/// A gem: level and per-item-type socket effect `(type GBID, AffixKind, value)`.
#[derive(Clone, Debug, PartialEq)]
pub struct PackedGem {
    pub id: String,
    pub name: String,
    pub item_level: u16,
    pub effects: Vec<(i32, u8, f32)>,
}

/// A jeweler combine: `count` × `from` + gold → `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedGemRecipe {
    pub level: u16,
    pub id: String,
    pub from: String,
    pub count: u32,
    pub gold: u32,
    pub to: String,
    pub breath: u32,
}

/// An artisan recipe from data (`Recipes*` tables + `Recipe` records).
#[derive(Clone, Debug, PartialEq)]
pub struct PackedRecipe {
    pub id: String,
    pub name: String,
    /// `0` blacksmith, `1` jeweler, `2` mystic.
    pub artisan: u8,
    pub slot: u8,
    pub rarity: u8,
    pub level: u16,
    pub gold: u32,
    /// Reusable parts, arcane dust, veiled crystal, forgotten soul, death's breath.
    pub materials: [u32; 5],
    /// Gems consumed: `(gem id, count)`.
    pub gems: Vec<(String, u32)>,
    /// Exact template IDs and counts consumed from the backpack.
    pub equipment: Vec<(String, u32)>,
    /// Item template it makes.
    pub result: String,
    pub fixed_affixes: Vec<String>,
    pub random_affixes: u32,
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
    /// Non-finite when the runtime places it (stitched areas).
    pub pos: [f32; 3],
    pub yaw: f32,
    pub app_sno: i32,
    pub idle_anim_sno: i32,
}

impl PackedTownNpc {
    /// No packed position: the runtime places it near the area's arrival point.
    pub fn placed_at_runtime(&self) -> bool {
        !self.pos[0].is_finite()
    }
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
    /// Relative probabilities from scene placement. Old catalogs lack this field.
    pub weights: Vec<f32>,
    /// Boss ids staged in the area.
    pub bosses: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PackedSkill {
    pub params: opend3_sim::combat::PowerParams,
    /// Burst, summon, move, hazard, volley, buff, death burst, basic attack.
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
    /// Non-finite when the runtime places it (stitched areas).
    pub pos: [f32; 3],
    pub app_sno: i32,
    /// Empty for manual interactions and legacy catalogs.
    pub volumes: Vec<crate::trigger::TriggerVolume>,
}

impl PackedGizmo {
    /// No packed position: the runtime places it near the area's arrival point.
    pub fn placed_at_runtime(&self) -> bool {
        !self.pos[0].is_finite()
    }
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
    /// Stable `opend3_sim::combat::MonsterBehavior` code, including `9=Destructible`.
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

fn write_modifiers(w: &mut BinWriter, mods: &[AffixModifier]) {
    w.write_u8(u8::try_from(mods.len()).expect("too many modifiers"));
    for m in mods {
        w.write_i32(m.attribute);
        w.write_i32(m.param);
        w.write_u8(m.kind as u8);
        w.write_f32(m.min);
        w.write_f32(m.max);
    }
}

// Set tiers and rolled item rows share the wire fields but have distinct
// validation rules. The caller validates the complete row in its context.
fn read_modifier_fields(r: &mut BinReader<'_>) -> Option<Vec<AffixModifier>> {
    let mut mods = Vec::new();
    for _ in 0..r.read_u8().ok()? {
        mods.push(AffixModifier {
            attribute: r.read_i32().ok()?,
            param: r.read_i32().ok()?,
            kind: AffixKind::from_u8(r.read_u8().ok()?)?,
            min: r.read_f32().ok()?,
            max: r.read_f32().ok()?,
        });
    }
    Some(mods)
}

fn read_modifiers(r: &mut BinReader<'_>) -> Option<Vec<AffixModifier>> {
    let mods = read_modifier_fields(r)?;
    (mods.is_empty() || AffixModifier::is_valid_row(&mods)).then_some(mods)
}

fn decode_sets(buf: &[u8], templates: &BTreeMap<&str, EquipSlot>) -> Option<SetCatalog> {
    let mut r = BinReader::new(buf);
    let count = r.read_u32().ok()? as usize;
    if count != templates.len() {
        return None;
    }
    let mut out = SetCatalog::default();
    for _ in 0..count {
        let id = r.read_str().ok()?;
        let set = r.read_i32().ok()?;
        let slot = EquipSlot::from_u8(r.read_u8().ok()?)?;
        if set == -1
            || id.is_empty()
            || templates.get(id.as_str()) != Some(&slot)
            || out.members.insert(id, (set, slot)).is_some()
        {
            return None;
        }
    }
    let count = r.read_u32().ok()? as usize;
    if count > out.members.len() {
        return None;
    }
    for _ in 0..count {
        let set = r.read_i32().ok()?;
        let tier = SetTier {
            pieces: r.read_u8().ok()?,
            modifiers: read_modifier_fields(&mut r)?,
        };
        if !tier.valid()
            || usize::from(tier.pieces) > crate::model::items::piece_capacity(&out, set)
        {
            return None;
        }
        let rows = out.tiers.entry(set).or_default();
        if rows.last().is_some_and(|last| last.pieces >= tier.pieces) {
            return None;
        }
        rows.push(tier);
    }
    (r.remaining() == 0).then_some(out)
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

    pub fn drop_policy(&self) -> std::result::Result<opend3_sim::items::DropPolicy, String> {
        let Some(bytes) = self.section(TAG_LOOT_POLICY) else {
            return Ok(opend3_sim::items::default_drop_policy().clone());
        };
        let text = std::str::from_utf8(bytes).map_err(|e| format!("invalid LOOT text: {e}"))?;
        opend3_sim::items::DropPolicy::parse(text)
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
            w.write_f32(it.armor_delta);
            w.write_u8(it.type_hashes.len().min(255) as u8);
            for &h in it.type_hashes.iter().take(255) {
                w.write_i32(h);
            }
            w.write_bool(it.usable);
        }
        self.set_section(TAG_ITEMS, w.into_bytes());
        // A sparse companion keeps the legacy ITM2 layout. A reordered or
        // stale entry cannot attach effects to the wrong template.
        let mut extra = BinWriter::with_capacity(512);
        let count = items.iter().filter(|it| !it.intrinsic.is_empty()).count();
        extra.write_u32(count as u32);
        for (index, item) in items
            .iter()
            .enumerate()
            .filter(|(_, it)| !it.intrinsic.is_empty())
        {
            extra.write_u32(index as u32);
            extra.write_str(&item.id);
            write_modifiers(&mut extra, &item.intrinsic);
        }
        self.set_section(TAG_INTRINSIC, extra.into_bytes());
    }

    pub fn set_equipment_sets(&mut self, sets: &SetCatalog) {
        let mut w = BinWriter::with_capacity(1024);
        w.write_u32(sets.members.len() as u32);
        for (id, &(set, slot)) in &sets.members {
            w.write_str(id);
            w.write_i32(set);
            w.write_u8(slot as u8);
        }
        w.write_u32(sets.tiers.values().map(|v| v.len() as u32).sum());
        for (&set, tiers) in &sets.tiers {
            for tier in tiers {
                w.write_i32(set);
                w.write_u8(tier.pieces);
                write_modifiers(&mut w, &tier.modifiers);
            }
        }
        self.set_section(TAG_SETS, w.into_bytes());
    }

    /// Old catalogs have no membership data. A present section is validated
    /// as one unit against the actual runtime templates before it can grant stats.
    pub fn equipment_sets(
        &self,
        items: &[ItemTemplate],
    ) -> std::result::Result<SetCatalog, String> {
        let Some(buf) = self.section(TAG_SETS) else {
            return Ok(SetCatalog::default());
        };
        let mut templates = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for item in items {
            if !ids.insert(item.id.as_str()) {
                return Err("duplicate equipment template".to_owned());
            }
            if item.usable && item.rarity_hint == ItemRarity::Set {
                templates.insert(item.id.as_str(), item.slot);
            }
        }
        decode_sets(buf, &templates).ok_or_else(|| "invalid equipment set catalog".to_owned())
    }

    pub fn set_affixes(&mut self, rows: &[PackedAffix]) {
        let mut w = BinWriter::with_capacity(rows.len() * 48 + 4);
        w.write_u32(rows.len() as u32);
        for a in rows {
            w.write_str(&a.id);
            w.write_u8(a.kind);
            w.write_f32(a.min);
            w.write_f32(a.max);
            w.write_u16(a.ilvl_min);
            w.write_u16(a.ilvl_max);
            w.write_i32(a.group);
            w.write_bool(a.legendary_only);
            w.write_u8(a.item_types.len().min(255) as u8);
            for &t in a.item_types.iter().take(255) {
                w.write_i32(t);
            }
            write_modifiers(&mut w, &a.modifiers);
        }
        self.set_section(TAG_AFFIXES, w.into_bytes());
    }

    pub fn affixes(&self) -> Vec<PackedAffix> {
        let current = self.section(TAG_AFFIXES);
        let Some(buf) = current.or_else(|| self.section(LEGACY_AFFIXES)) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let read = |r: &mut BinReader| -> Option<PackedAffix> {
            let id = r.read_str().ok()?;
            let kind = r.read_u8().ok()?;
            let min = r.read_f32().ok()?;
            let max = r.read_f32().ok()?;
            let ilvl_min = r.read_u16().ok()?;
            let ilvl_max = r.read_u16().ok()?;
            let group = r.read_i32().ok()?;
            let legendary_only = r.read_bool().ok()?;
            let n = r.read_u8().ok()?;
            let mut item_types = Vec::with_capacity(n as usize);
            for _ in 0..n {
                item_types.push(r.read_i32().ok()?);
            }
            let modifiers = if current.is_some() {
                read_modifiers(r)?
            } else {
                Vec::new()
            };
            Some(PackedAffix {
                modifiers,
                id,
                kind,
                min,
                max,
                ilvl_min,
                ilvl_max,
                group,
                legendary_only,
                item_types,
            })
        };
        let n = r.read_u32().unwrap_or(0);
        (0..n).map_while(|_| read(&mut r)).collect()
    }

    pub fn set_gems(&mut self, rows: &[PackedGem], combines: &[PackedGemRecipe]) {
        let mut w = BinWriter::with_capacity(rows.len() * 64 + 4);
        w.write_u32(rows.len() as u32);
        for g in rows {
            w.write_str(&g.id);
            w.write_str(&g.name);
            w.write_u16(g.item_level);
            w.write_u16(g.effects.len().min(u16::MAX as usize) as u16);
            for &(t, k, v) in &g.effects {
                w.write_i32(t);
                w.write_u8(k);
                w.write_f32(v);
            }
        }
        self.set_section(TAG_GEMS, w.into_bytes());
        let mut w = BinWriter::with_capacity(combines.len() * 48 + 4);
        w.write_u32(combines.len() as u32);
        for c in combines {
            w.write_str(&c.id);
            w.write_str(&c.from);
            w.write_u32(c.count);
            w.write_u32(c.gold);
            w.write_str(&c.to);
            w.write_u32(c.breath);
            w.write_u16(c.level);
        }
        self.set_section(TAG_GEM_RECIPES, w.into_bytes());
    }

    pub fn gems(&self) -> Vec<PackedGem> {
        let Some(buf) = self.section(TAG_GEMS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let read = |r: &mut BinReader| -> Option<PackedGem> {
            let id = r.read_str().ok()?;
            let name = r.read_str().ok()?;
            let item_level = r.read_u16().ok()?;
            let n = r.read_u16().ok()?;
            let mut effects = Vec::with_capacity(n as usize);
            for _ in 0..n {
                effects.push((r.read_i32().ok()?, r.read_u8().ok()?, r.read_f32().ok()?));
            }
            Some(PackedGem {
                id,
                name,
                item_level,
                effects,
            })
        };
        let n = r.read_u32().unwrap_or(0);
        (0..n).map_while(|_| read(&mut r)).collect()
    }

    pub fn gem_recipes(&self) -> Vec<PackedGemRecipe> {
        let current = self.section(TAG_GEM_RECIPES);
        let Some(buf) = current.or_else(|| self.section(LEGACY_GEM_RECIPES)) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let read = |r: &mut BinReader| -> Option<PackedGemRecipe> {
            Some(PackedGemRecipe {
                id: r.read_str().ok()?,
                from: r.read_str().ok()?,
                count: r.read_u32().ok()?,
                gold: r.read_u32().ok()?,
                to: r.read_str().ok()?,
                breath: r.read_u32().ok()?,
                level: if current.is_some() {
                    r.read_u16().ok()?
                } else {
                    1
                },
            })
        };
        let n = r.read_u32().unwrap_or(0);
        (0..n).map_while(|_| read(&mut r)).collect()
    }

    pub fn set_recipes(&mut self, rows: &[PackedRecipe]) {
        let mut w = BinWriter::with_capacity(rows.len() * 64 + 4);
        w.write_u32(rows.len() as u32);
        for rc in rows {
            w.write_str(&rc.id);
            w.write_str(&rc.name);
            w.write_u8(rc.artisan);
            w.write_u8(rc.slot);
            w.write_u8(rc.rarity);
            w.write_u16(rc.level);
            w.write_u32(rc.gold);
            for m in rc.materials {
                w.write_u32(m);
            }
            w.write_u8(rc.gems.len().min(255) as u8);
            for (g, n) in rc.gems.iter().take(255) {
                w.write_str(g);
                w.write_u32(*n);
            }
            w.write_str(&rc.result);
            w.write_u8(rc.fixed_affixes.len().min(255) as u8);
            for f in rc.fixed_affixes.iter().take(255) {
                w.write_str(f);
            }
            w.write_u32(rc.random_affixes);
            w.write_u32(rc.equipment.len() as u32);
            for (id, count) in &rc.equipment {
                w.write_str(id);
                w.write_u32(*count);
            }
        }
        self.set_section(TAG_RECIPES, w.into_bytes());
    }

    pub fn recipes(&self) -> Vec<PackedRecipe> {
        let v3 = self.section(TAG_RECIPES);
        let with_roll_counts = v3.or_else(|| self.section(TAG_RECIPES_V2));
        let Some(buf) = with_roll_counts.or_else(|| self.section(LEGACY_RECIPES)) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let read = |r: &mut BinReader| -> Option<PackedRecipe> {
            let id = r.read_str().ok()?;
            let name = r.read_str().ok()?;
            let artisan = r.read_u8().ok()?;
            let slot = r.read_u8().ok()?;
            let rarity = r.read_u8().ok()?;
            let level = r.read_u16().ok()?;
            let gold = r.read_u32().ok()?;
            let mut materials = [0u32; 5];
            for m in &mut materials {
                *m = r.read_u32().ok()?;
            }
            let ng = r.read_u8().ok()?;
            let mut gems = Vec::with_capacity(ng as usize);
            for _ in 0..ng {
                gems.push((r.read_str().ok()?, r.read_u32().ok()?));
            }
            let result = r.read_str().ok()?;
            let n = r.read_u8().ok()?;
            let mut fixed_affixes = Vec::with_capacity(n as usize);
            for _ in 0..n {
                fixed_affixes.push(r.read_str().ok()?);
            }
            let random_affixes = if with_roll_counts.is_some() {
                r.read_u32().ok()?
            } else {
                ItemRarity::from_u8(rarity)
                    .affix_count()
                    .saturating_sub(fixed_affixes.len()) as u32
            };
            let mut equipment = Vec::new();
            if v3.is_some() {
                for _ in 0..r.read_u32().ok()? {
                    equipment.push((r.read_str().ok()?, r.read_u32().ok()?));
                }
            }
            Some(PackedRecipe {
                equipment,
                random_affixes,
                id,
                name,
                artisan,
                slot,
                rarity,
                level,
                gold,
                materials,
                gems,
                result,
                fixed_affixes,
            })
        };
        let n = r.read_u32().unwrap_or(0);
        (0..n).map_while(|_| read(&mut r)).collect()
    }

    pub fn items(&self) -> Vec<PackedItemTemplate> {
        let current = self.section(TAG_ITEMS);
        let Some(buf) = current.or_else(|| self.section(LEGACY_ITEMS)) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        if n as usize > r.remaining() / 24 {
            return Vec::new();
        }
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
            let armor_delta = if current.is_some() {
                let Ok(delta) = r.read_f32() else { break };
                delta
            } else {
                0.0
            };
            // Before the AFFX table was introduced, the row ended after armor.
            let (type_hashes, usable) =
                if current.is_some() || self.section(LEGACY_AFFIXES).is_some() {
                    let Ok(nt) = r.read_u8() else { break };
                    let type_hashes: Vec<i32> = (0..nt).map_while(|_| r.read_i32().ok()).collect();
                    let Ok(usable) = r.read_bool() else { break };
                    (type_hashes, usable)
                } else {
                    (Vec::new(), true)
                };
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
                armor_delta,
                type_hashes,
                intrinsic: vec![],
                usable,
            });
        }
        if let Some(buf) = self.section(TAG_INTRINSIC) {
            let mut r = BinReader::new(buf);
            let Ok(count) = r.read_u32() else {
                return Vec::new();
            };
            if count > n || out.len() != n as usize {
                return Vec::new();
            }
            for _ in 0..count {
                let Some(item) = r.read_u32().ok().and_then(|i| out.get_mut(i as usize)) else {
                    return Vec::new();
                };
                if !item.intrinsic.is_empty() || r.read_str().ok().as_ref() != Some(&item.id) {
                    return Vec::new();
                }
                let Some(mods) = read_modifiers(&mut r).filter(|m| {
                    (1..=16).contains(&m.len())
                        && (!m[0].kind.is_shield() || item.slot == EquipSlot::Offhand as u8)
                }) else {
                    return Vec::new();
                };
                item.intrinsic = mods;
            }
            if r.remaining() != 0 {
                return Vec::new();
            }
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

    pub fn set_story(&mut self, story: &opend3_sim::story::Story) {
        self.set_section(TAG_STORY, crate::story_io::encode_story(story));
    }

    pub fn story(&self) -> opend3_sim::story::Story {
        self.section(TAG_STORY)
            .and_then(crate::story_io::decode_story)
            .unwrap_or_default()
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
        let mut zones = BinWriter::with_capacity(rows.len() * 16);
        zones.write_u32(rows.len() as u32);
        for g in rows {
            zones.write_str(&g.area_id);
            zones.write_str(&g.id);
            zones.write_u32(g.volumes.len() as u32);
            for z in &g.volumes {
                z.write(&mut zones);
            }
        }
        self.set_section(TAG_TRIGGER_VOLUMES, zones.into_bytes());
    }

    pub fn gizmos(&self) -> Vec<PackedGizmo> {
        let Some(buf) = self.section(TAG_GIZMOS) else {
            return Vec::new();
        };
        let mut r = BinReader::new(buf);
        let Ok(n) = r.read_u32() else {
            return Vec::new();
        };
        if n as usize > r.remaining() / 16 {
            return Vec::new();
        }
        let mut zones = self.section(TAG_TRIGGER_VOLUMES).map(BinReader::new);
        if zones.as_mut().is_some_and(|z| z.read_u32().ok() != Some(n)) {
            return Vec::new();
        }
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
                return Vec::new();
            };
            let mut volumes = Vec::new();
            if let Some(z) = zones.as_mut() {
                if z.read_str().ok().as_ref() != Some(&area_id)
                    || z.read_str().ok().as_ref() != Some(&id)
                {
                    return Vec::new();
                }
                let Ok(count) = z.read_u32() else {
                    return Vec::new();
                };
                if count as usize > z.remaining() / 21 {
                    return Vec::new();
                }
                for _ in 0..count {
                    let Some(volume) = crate::trigger::TriggerVolume::read(z) else {
                        return Vec::new();
                    };
                    volumes.push(volume);
                }
            }
            out.push(PackedGizmo {
                id,
                area_id,
                name,
                pos: [px, py, pz],
                app_sno,
                volumes,
            });
        }
        if r.remaining() != 0 || zones.is_some_and(|z| z.remaining() != 0) {
            return Vec::new();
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
            w.write_u8(n.links.len().min(u8::MAX as usize) as u8);
            for l in n.links.iter().take(u8::MAX as usize) {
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
        let mut weights = BinWriter::new();
        weights.write_u32(rows.len() as u32);
        for a in rows {
            weights.write_str(&a.area_id);
            weights.write_u32(a.weights.len() as u32);
            for &weight in &a.weights {
                weights.write_f32(weight);
            }
        }
        self.set_section(TAG_AREA_WEIGHTS, weights.into_bytes());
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
                weights: Vec::new(),
                bosses,
            });
        }
        if let Some(raw) = self.section(TAG_AREA_WEIGHTS) {
            let mut weights = BinReader::new(raw);
            if weights.read_u32().ok() != Some(out.len() as u32) {
                return Vec::new();
            }
            for a in &mut out {
                if weights.read_str().as_ref().ok() != Some(&a.area_id) {
                    return Vec::new();
                }
                let Ok(n) = weights.read_u32() else {
                    return Vec::new();
                };
                if n != 0 && n as usize != a.monsters.len() {
                    return Vec::new();
                }
                for _ in 0..n {
                    let Ok(v) = weights.read_f32() else {
                        return Vec::new();
                    };
                    if !v.is_finite() || v < 0. {
                        return Vec::new();
                    }
                    a.weights.push(v);
                }
            }
            if weights.remaining() != 0 {
                return Vec::new();
            }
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
                w.write_f32(sk.params.rate);
                w.write_f32(sk.params.damage);
                w.write_f32(sk.params.tick);
                w.write_f32(sk.params.distance);
                w.write_u8(sk.params.element.unwrap_or(u8::MAX));
            }
        }
        self.set_section(TAG_MONSTER_SKILLS_V2, w.into_bytes());
    }

    pub fn monster_skills(&self) -> Vec<PackedMonsterSkills> {
        let tuned = self.section(TAG_MONSTER_SKILLS_V2);
        let Some(buf) = tuned.or_else(|| self.section(TAG_MONSTER_SKILLS)) else {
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
                let params = if tuned.is_some() {
                    let (Ok(rate), Ok(damage), Ok(tick), Ok(distance), Ok(element)) = (
                        r.read_f32(),
                        r.read_f32(),
                        r.read_f32(),
                        r.read_f32(),
                        r.read_u8(),
                    ) else {
                        break 'rows;
                    };
                    if [rate, damage, tick, distance]
                        .iter()
                        .any(|x| !x.is_finite() || *x < 0.)
                        || (element > 6 && element != u8::MAX)
                    {
                        break 'rows;
                    }
                    opend3_sim::combat::PowerParams {
                        rate,
                        damage,
                        tick,
                        distance,
                        element: (element != u8::MAX).then_some(element),
                    }
                } else {
                    Default::default()
                };
                skills.push(PackedSkill {
                    params,
                    kind,
                    range,
                    cooldown,
                });
            }
            out.push(PackedMonsterSkills { id, skills });
        }
        out
    }

    /// Monster type is independent of combat role. Missing data on older
    /// catalogs never defaults to type zero (undead).
    pub fn set_monster_types(&mut self, types: &BTreeMap<String, i32>) {
        let mut w = BinWriter::new();
        w.write_u32(types.len() as u32);
        for (id, kind) in types {
            w.write_str(id);
            w.write_i32(*kind);
        }
        self.set_section(*b"MTYP", w.into_bytes());
    }

    pub fn monster_types(&self) -> BTreeMap<String, i32> {
        let Some(buf) = self.section(*b"MTYP") else {
            return BTreeMap::new();
        };
        let mut r = BinReader::new(buf);
        let count = r.read_u32().unwrap_or_default();
        (0..count)
            .map_while(|_| Some((r.read_str().ok()?, r.read_i32().ok()?)))
            .collect()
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
    environment: (&crate::model::DataModel, &crate::model::graph::AreaGraph),
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
    aset_cache: &mut HashMap<i32, Option<AnimSet>>,
) -> CatalogBuildSummary {
    let mut catalog = CatalogPack::default();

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

    // Every equippable item, affix and recipe from data (`model::items`); weapons the hero
    // rigs can hold get a 3D model (up to `MAX_PACKED_WEAPON_APPS`).
    let economy = crate::model::items::build_economy(arc);
    let mut weapon_app_set: BTreeSet<i32> = BTreeSet::new();
    if default_weapon_app_sno > 0 {
        weapon_app_set.insert(default_weapon_app_sno);
    }
    let (items, affixes, recipes, gems, gem_recipes) =
        economy_to_packed(arc, &economy, &mut weapon_app_set, needed_apps);

    // Story NPCs and gizmos are placed from quest data by the packer (`model::story`).
    let town_npcs: Vec<PackedTownNpc> = Vec::new();
    let gizmos: Vec<PackedGizmo> = Vec::new();

    // Bosses come from `BossEncounter` data (`model::content`); the packer sets them.
    let bosses: Vec<PackedBossDef> = Vec::new();

    // Pack reusable 3D templates for destructible props, chests, and shrines (`area_id = "@tpl"`).
    let (model, graph) = environment;
    let interact_props = interaction_templates(arc, model, graph, needed_apps);
    let lore = collect_lore(arc);
    let (area_lights, area_weather) = collect_environment(arc, model, graph);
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
    catalog.set_equipment_sets(&economy.sets);
    catalog.set_affixes(&affixes);
    catalog.set_recipes(&recipes);
    catalog.set_gems(&gems, &gem_recipes);
    catalog.set_exp_table(&exp_table);
    catalog.set_monster_levels(&monster_levels);
    catalog.set_handicap_levels(&handicap_levels);
    catalog.set_heroes(&heroes);
    catalog.set_town_npcs(&town_npcs);
    catalog.set_hero_anims(&hero_anims_list);
    catalog.set_skillkits(&skillkits);
    catalog.set_powers(&powers);
    catalog.set_skill_catalog(&skill_catalog);
    catalog.set_rune_data(&economy.runes);
    catalog.set_weapon_hits(&economy.hits);
    catalog.set_primary_gains(&economy.primary);
    catalog.set_affix_groups(&economy.groups);
    catalog.set_passive_rules(&economy.passives);
    catalog.set_passive_targets(&economy.passive_targets);
    catalog.set_passive_extras(&economy.passive_extras);
    catalog.set_healing_curve(economy.healing_curve.as_ref());
    catalog.set_cast_inputs(&economy.cast_inputs, economy.discipline.as_ref());
    catalog.set_monster_affixes(&monster_affixes);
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

/// Resolve template roles from the installed actors. Prefer actors actually
/// placed by this graph. The role codes are shared with the simulation.
fn interaction_templates(
    arc: &CascArchive,
    model: &crate::model::DataModel,
    graph: &crate::model::graph::AreaGraph,
    needed: &mut BTreeMap<i32, (bool, bool)>,
) -> Vec<PackedInteractProp> {
    fn role(name: &str) -> Option<(u8, u8, &'static str)> {
        let name = name.to_ascii_lowercase();
        let words: Vec<_> = name.split('_').collect();
        if name.contains("healthwell") {
            return Some((2, 4, "治疗之井"));
        }
        if words.contains(&"shrine") {
            for (sub, keyword, label) in [
                (0, "blessed", "祝福圣坛"),
                (1, "frenzied", "狂乱圣坛"),
                (2, "enlightened", "启迪圣坛"),
                (3, "fortune", "幸运圣坛"),
            ] {
                if words.contains(&keyword) {
                    return Some((2, sub, label));
                }
            }
        }
        if words.contains(&"chest") {
            return Some(if words.contains(&"rare") {
                (1, 1, "华丽宝箱")
            } else {
                (1, 0, "宝箱")
            });
        }
        if words.contains(&"barrel") {
            return Some((0, 0, "木桶"));
        }
        if words.contains(&"urn") {
            return Some((0, 1, "骨灰坛"));
        }
        None
    }
    let placed: BTreeSet<_> = graph
        .nodes
        .iter()
        .flat_map(|n| &n.plan.tiles)
        .filter_map(|t| model.scenes.get(t.scene_sno))
        .flat_map(|s| {
            s.placements
                .iter()
                .filter(|p| !p.is_encounter)
                .map(|p| p.sno)
        })
        .collect();
    let mut candidates: Vec<_> = arc
        .all_in_group(SnoGroup::Actor as i32)
        .into_iter()
        .filter_map(|e| Some((role(&e.name)?, e)))
        .collect();
    candidates.sort_by_key(|(_, e)| {
        (
            !placed.contains(&e.sno_id),
            !e.name.to_ascii_lowercase().contains("global"),
            e.name.len(),
            e.sno_id,
        )
    });
    let mut templates = BTreeMap::new();
    for ((kind, subtype, label), e) in candidates {
        if templates.contains_key(&(kind, subtype)) {
            continue;
        }
        let Ok(actor) = arc.read_sno(e.sno_id).and_then(|b| Actor::parse(&b)) else {
            continue;
        };
        let app_sno = actor.appearance_sno;
        if !actor.is_gizmo() || app_sno <= 0 || arc.read_sno(app_sno).is_err() {
            continue;
        }
        needed.entry(app_sno).or_insert((false, false));
        templates.insert(
            (kind, subtype),
            PackedInteractProp {
                area_id: "@tpl".into(),
                kind,
                subtype,
                pos: [0.; 3],
                label: label.into(),
                app_sno,
            },
        );
    }
    templates.into_values().collect()
}

/// Scene markers supply positions. Weather references supply particle types.
/// Colors and ranges are renderer presets, not claimed as the client's shader values.
fn collect_environment(
    arc: &CascArchive,
    model: &crate::model::DataModel,
    graph: &crate::model::graph::AreaGraph,
) -> (Vec<PackedAreaLight>, Vec<PackedAreaWeather>) {
    use opend3_formats::{markerset::MarkerSet, read_i32};
    let mut lights = Vec::new();
    let mut weather = Vec::new();
    for node in &graph.nodes {
        let plan = &node.plan;
        if !matches!(plan.kind, crate::model::AreaLayoutKind::Stitched { .. }) {
            for t in &plan.tiles {
                let Some(sc) = model.scenes.get(t.scene_sno) else {
                    continue;
                };
                for &ms in &sc.marker_sets {
                    let Ok(markers) = arc.read_sno(ms).and_then(|raw| MarkerSet::parse(&raw))
                    else {
                        continue;
                    };
                    for m in markers
                        .markers
                        .iter()
                        .filter(|m| m.sno_group == SnoGroup::Light as i32 && m.sno_id > 0)
                    {
                        let label = model
                            .name(m.sno_id)
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        let warm = ["torch", "fire", "candle", "brazier"]
                            .iter()
                            .any(|k| label.contains(k));
                        lights.push(PackedAreaLight {
                            area_id: plan.id.clone(),
                            pos: [t.origin[0] + m.pos[0], t.origin[1] + m.pos[1], m.pos[2]],
                            color: if warm {
                                [1., 0.62, 0.26]
                            } else {
                                [0.56, 0.72, 1.]
                            },
                            radius: 24. * m.scale.clamp(0.5, 2.),
                            intensity: 1.,
                            flicker: if warm { 0.15 } else { 0. },
                        });
                    }
                }
            }
        }
        let Some(w) = model.worlds.get(&plan.world_sno) else {
            continue;
        };
        if model.group_of(w.weather_sno) != Some(SnoGroup::Weather as i32) {
            continue;
        }
        let Ok(raw) = arc.read_sno(w.weather_sno) else {
            continue;
        };
        let particle = read_i32(&raw, 16 + 176)
            .ok()
            .and_then(|id| model.name(id))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let rain = particle.contains("rain");
        let outdoor = matches!(plan.kind, crate::model::AreaLayoutKind::Grid);
        weather.push(PackedAreaWeather {
            area_id: plan.id.clone(),
            fog_color: if outdoor {
                [0.06, 0.09, 0.13]
            } else {
                [0.04, 0.05, 0.08]
            },
            fog_start: 85.,
            fog_range: 140.,
            sun_color: if outdoor {
                [0.68, 0.74, 0.88]
            } else {
                [0.76, 0.72, 0.68]
            },
            hemi_sky: [0.30, 0.38, 0.56],
            hemi_ground: [0.18, 0.17, 0.16],
            rain_rate: if rain { 100. } else { 0. },
            mote_rate: if particle.is_empty() { 0. } else { 12. },
            mote_color: if rain {
                [0.72, 0.86, 1.]
            } else {
                [1., 0.72, 0.34]
            },
        });
    }
    (lights, weather)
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

/// Every `Lore` record with localized text: title from the lore StringList, body from the
/// lines of its conversation.
fn collect_lore(arc: &CascArchive) -> Vec<PackedLore> {
    let lore_titles = read_sl_map(arc, LORE_STRINGLIST_SNO);
    let mut entries = arc.all_in_group(SnoGroup::Lore as i32);
    entries.sort_by_key(|e| e.sno_id);
    let mut out = Vec::new();
    for e in entries {
        let Ok(lore) = arc.read_sno(e.sno_id).and_then(|b| Lore::parse(&b)) else {
            continue;
        };
        let Some(conv_name) = arc.sno_name(lore.conversation_sno) else {
            continue;
        };
        let Some(sl_sno) = arc.find_sno(SnoGroup::StringList as i32, &format!("Conv_{conv_name}"))
        else {
            continue;
        };
        let sl = read_sl_map(arc, sl_sno);
        let mut parts: Vec<(&String, &String)> = sl
            .iter()
            .filter(|(k, v)| {
                k.strip_prefix("line")
                    .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))
                    && !v.trim().is_empty()
            })
            .collect();
        parts.sort_by_key(|(k, _)| k[4..].parse::<u32>().unwrap_or(0));
        let body = parts
            .into_iter()
            .map(|(_, v)| crate::model::quests::strip_markup(v))
            .collect::<Vec<_>>()
            .join(" ");
        let id = e.name.to_ascii_lowercase();
        let Some(title) = lore_titles
            .get(&id)
            .filter(|t| !t.trim().is_empty())
            .cloned()
        else {
            continue;
        };
        if !body.is_empty() {
            out.push(PackedLore {
                id,
                sno_id: e.sno_id,
                title,
                body,
            });
        }
    }
    out
}

/// Packed NPCs and gizmos for the story's placed actors. Unanchored ones (no marker in a
/// fixed layout) are snapped next to their area's arrival point.
pub fn story_actors_to_packed(
    arc: &CascArchive,
    story: &StoryBuild,
    areas: &[PackedArea],
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
    needed_clips: &mut BTreeSet<(i32, i32)>,
    aset_cache: &mut HashMap<i32, Option<AnimSet>>,
) -> (Vec<PackedTownNpc>, Vec<PackedGizmo>) {
    let names = read_sl_map(arc, MONSTERS_STRINGLIST_SNO);
    let place = |area_id: &str, pos: Option<[f32; 3]>, k: usize| -> Option<[f32; 3]> {
        let area = areas.iter().find(|a| a.id == area_id);
        match (pos, area) {
            (Some(p), Some(a)) => Some(snap_to_area_walkable(a, [p[0], p[1]])),
            (Some(p), None) => Some(p),
            (None, Some(a)) => {
                let base = a.spawn_hint.unwrap_or([0.0, 0.0]);
                let ang = k as f32 * 1.3;
                Some(snap_to_area_walkable(
                    a,
                    [base[0] + 9.0 * ang.cos(), base[1] + 9.0 * ang.sin()],
                ))
            }
            // Stitched (DRLG) areas: the runtime places it near the arrival point.
            (None, None) => Some([f32::NAN; 3]),
        }
    };
    let mut npcs = Vec::new();
    for (k, a) in story.npcs.iter().enumerate() {
        let Some(actor) = arc
            .read_sno(a.actor_sno)
            .ok()
            .and_then(|b| Actor::parse(&b).ok())
        else {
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
        let Some(pos) = place(&a.area_id, a.pos, k) else {
            continue;
        };
        let actor_key = if a.role == npc_role::STEP_OBSERVER {
            let Some((key, _, _)) = npc_role::observer_step(&a.id) else {
                continue;
            };
            key
        } else {
            &a.id
        };
        npcs.push(PackedTownNpc {
            id: a.id.clone(),
            area_id: a.area_id.clone(),
            name: names
                .get(actor_key)
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| actor_key.to_owned()),
            title: String::new(),
            role: if a.role == 0 {
                npc_role::QUEST_GIVER
            } else {
                a.role
            },
            pos,
            yaw: 0.0,
            app_sno: actor.appearance_sno,
            idle_anim_sno: idle,
        });
    }
    let mut gizmos = Vec::new();
    for (k, a) in story.gizmos.iter().enumerate() {
        let app_sno = arc
            .read_sno(a.actor_sno)
            .ok()
            .and_then(|b| Actor::parse(&b).ok())
            .map_or(-1, |x| x.appearance_sno);
        if app_sno > 0 && arc.read_sno(app_sno).is_ok() {
            needed_apps.entry(app_sno).or_insert((false, false));
        }
        let Some(pos) = place(&a.area_id, a.pos, k + 3) else {
            continue;
        };
        let name = names
            .get(&a.id)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .or_else(|| (!a.label.is_empty()).then(|| a.label.clone()))
            .unwrap_or_else(|| a.id.clone());
        gizmos.push(PackedGizmo {
            volumes: story
                .volumes
                .get(&(a.area_id.clone(), a.id.clone()))
                .cloned()
                .unwrap_or_default(),
            id: a.id.clone(),
            area_id: a.area_id.clone(),
            name,
            pos,
            app_sno,
        });
    }
    (npcs, gizmos)
}

/// Packed economy sections from the data economy; weapons the hero can hold get a 3D model
/// while `weapon_apps` has room.
#[allow(clippy::type_complexity)]
pub fn economy_to_packed(
    arc: &CascArchive,
    economy: &crate::model::items::Economy,
    weapon_app_set: &mut BTreeSet<i32>,
    needed_apps: &mut BTreeMap<i32, (bool, bool)>,
) -> (
    Vec<PackedItemTemplate>,
    Vec<PackedAffix>,
    Vec<PackedRecipe>,
    Vec<PackedGem>,
    Vec<PackedGemRecipe>,
) {
    let mut items = Vec::with_capacity(economy.items.len());
    for it in &economy.items {
        let mut app_sno = -1;
        if it.slot == 0 && it.weapon_visual && it.actor_sno > 0 {
            if let Some(app) = arc
                .read_sno_base(it.actor_sno)
                .ok()
                .and_then(|b| Actor::parse(&b).ok())
                .map(|a| a.appearance_sno)
                .filter(|&a| a > 0)
            {
                if weapon_app_set.contains(&app) {
                    app_sno = app;
                } else if weapon_app_set.len() < MAX_PACKED_WEAPON_APPS
                    && arc.read_sno_base(app).is_ok()
                {
                    weapon_app_set.insert(app);
                    needed_apps.entry(app).or_insert((false, false));
                    app_sno = app;
                }
            }
        }
        items.push(PackedItemTemplate {
            id: it.id.clone(),
            name: it.name.clone(),
            slot: it.slot,
            rarity_hint: it.rarity_hint,
            item_level: it.item_level,
            req_level: it.req_level,
            base_gold: it.base_gold,
            app_sno,
            dmg_min: it.dmg_min,
            dmg_max: it.dmg_max,
            aps: it.aps,
            armor: it.armor,
            armor_delta: it.armor_delta,
            type_hashes: it.type_hashes.clone(),
            intrinsic: it.intrinsic.clone(),
            usable: it.usable,
        });
    }
    let affixes: Vec<PackedAffix> = economy
        .affixes
        .iter()
        .map(|a| PackedAffix {
            modifiers: a.modifiers.clone(),
            id: a.id.clone(),
            kind: a.kind as u8,
            min: a.min,
            max: a.max,
            ilvl_min: a.ilvl_min,
            ilvl_max: a.ilvl_max,
            group: a.group,
            legendary_only: a.legendary_only,
            item_types: a.item_types.clone(),
        })
        .collect();
    let gems: Vec<PackedGem> = economy
        .gems
        .iter()
        .map(|g| PackedGem {
            id: g.id.clone(),
            name: g.name.clone(),
            item_level: g.item_level,
            effects: g.effects.iter().map(|&(t, k, v)| (t, k as u8, v)).collect(),
        })
        .collect();
    let gem_recipes: Vec<PackedGemRecipe> = economy
        .gem_recipes
        .iter()
        .map(|r| PackedGemRecipe {
            level: r.level,
            id: r.id.clone(),
            from: r.from.clone(),
            count: r.count,
            gold: r.gold,
            to: r.to.clone(),
            breath: r.breath,
        })
        .collect();
    let recipes: Vec<PackedRecipe> = economy
        .recipes
        .iter()
        .map(|r| PackedRecipe {
            id: r.id.clone(),
            name: r.name.clone(),
            artisan: r.artisan,
            slot: r.slot,
            rarity: r.rarity,
            level: r.level,
            gold: r.gold,
            materials: r.materials,
            gems: r.gems.clone(),
            equipment: r.equipment.clone(),
            result: r.result.clone(),
            fixed_affixes: r.fixed_affixes.clone(),
            random_affixes: r.random_affixes,
        })
        .collect();
    (items, affixes, recipes, gems, gem_recipes)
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
    fn base_stats_round_trip_only_inside_set_bonuses() {
        let mut cat = CatalogPack::default();
        let slots = BTreeMap::from([("a", EquipSlot::Helm), ("b", EquipSlot::Belt)]);
        let stat = AffixModifier {
            attribute: 12,
            param: -1,
            kind: AffixKind::Intelligence,
            min: 130.,
            max: 130.,
        };
        let mut sets = SetCatalog {
            members: slots
                .iter()
                .map(|(&id, &slot)| (id.to_string(), (2, slot)))
                .collect(),
            tiers: BTreeMap::from([(
                2,
                vec![SetTier {
                    pieces: 2,
                    modifiers: vec![stat],
                }],
            )]),
        };
        cat.set_equipment_sets(&sets);
        assert_eq!(
            decode_sets(cat.section(TAG_SETS).unwrap(), &slots),
            Some(sets.clone())
        );
        let mut w = BinWriter::with_capacity(32);
        write_modifiers(&mut w, &[stat]);
        assert!(read_modifiers(&mut BinReader::new(&w.into_bytes())).is_none());
        sets.tiers.get_mut(&2).unwrap()[0].modifiers[0].attribute = 13;
        cat.set_equipment_sets(&sets);
        assert!(decode_sets(cat.section(TAG_SETS).unwrap(), &slots).is_none());
    }

    #[test]
    fn equipment_sets_validate_members_tiers_and_legacy_absence() {
        let mut cat = CatalogPack::default();
        assert_eq!(cat.equipment_sets(&[]).unwrap(), SetCatalog::default());
        let slots = BTreeMap::from([("first", EquipSlot::Ring1), ("second", EquipSlot::Ring1)]);
        let tier = SetTier {
            pieces: 2,
            modifiers: vec![AffixModifier {
                attribute: 96,
                param: -1,
                kind: AffixKind::AllResist,
                min: 5.,
                max: 5.,
            }],
        };
        let mut sets = SetCatalog {
            members: slots
                .iter()
                .map(|(&id, &slot)| (id.to_owned(), (-123, slot)))
                .collect(),
            tiers: BTreeMap::from([(-123, vec![tier.clone()])]),
        };
        cat.set_equipment_sets(&sets);
        let data = cat.section(TAG_SETS).unwrap().to_vec();
        assert_eq!(decode_sets(&data, &slots), Some(sets.clone()));
        for end in 0..data.len() {
            assert!(decode_sets(&data[..end], &slots).is_none());
        }
        assert!(decode_sets(&[data.as_slice(), &[0]].concat(), &slots).is_none());
        let mut stale = slots.clone();
        stale.insert("first", EquipSlot::Weapon);
        assert!(decode_sets(&data, &stale).is_none());
        sets.tiers.get_mut(&-123).unwrap().push(tier);
        cat.set_equipment_sets(&sets);
        assert!(decode_sets(cat.section(TAG_SETS).unwrap(), &slots).is_none());
        let rows = sets.tiers.get_mut(&-123).unwrap();
        rows.pop();
        rows[0].pieces = 3;
        cat.set_equipment_sets(&sets);
        assert!(decode_sets(cat.section(TAG_SETS).unwrap(), &slots).is_none());
        sets.tiers.get_mut(&-123).unwrap()[0].pieces = 2;
        sets.tiers.get_mut(&-123).unwrap()[0].modifiers[0].max = 6.;
        cat.set_equipment_sets(&sets);
        assert!(decode_sets(cat.section(TAG_SETS).unwrap(), &slots).is_none());
    }

    #[test]
    fn trigger_bounds_round_trip_and_cannot_leak_across_areas() {
        use crate::trigger::{TriggerShape, TriggerVolume};
        let mut c = CatalogPack::default();
        let mut g = PackedGizmo {
            id: "gate".into(),
            area_id: "room".into(),
            name: "entry".into(),
            pos: [0.; 3],
            app_sno: -1,
            volumes: vec![TriggerVolume {
                scene: 42,
                center: [3., 4., 0.],
                shape: TriggerShape::Circle(3.),
            }],
        };
        c.set_gizmos(std::slice::from_ref(&g));
        assert_eq!(c.gizmos(), [g.clone()]);
        let mut old = CatalogPack::default();
        old.set_section(TAG_GIZMOS, c.section(TAG_GIZMOS).unwrap().to_vec());
        assert!(old.gizmos()[0].volumes.is_empty());
        g.area_id = "other".into();
        c.set_gizmos(&[g]);
        old.set_section(
            TAG_TRIGGER_VOLUMES,
            c.section(TAG_TRIGGER_VOLUMES).unwrap().to_vec(),
        );
        assert!(old.gizmos().is_empty());
        let mut bad = c.section(TAG_TRIGGER_VOLUMES).unwrap().to_vec();
        bad.pop();
        c.set_section(TAG_TRIGGER_VOLUMES, bad);
        assert!(c.gizmos().is_empty());
    }

    #[test]
    fn encounter_weights_are_paired_with_their_original_area() {
        let mut c = CatalogPack::default();
        let mut rows = vec![PackedAreaContent {
            area_id: "a".into(),
            monsters: vec!["u".into(), "v".into()],
            weights: vec![2., 1.],
            bosses: vec![],
        }];
        c.set_area_content(&rows);
        assert_eq!(c.area_content(), rows);
        let mut legacy = CatalogPack::default();
        legacy.set_section(
            TAG_AREA_CONTENT,
            c.section(TAG_AREA_CONTENT).unwrap().to_owned(),
        );
        assert!(legacy.area_content()[0].weights.is_empty());
        rows[0].weights.pop();
        c.set_area_content(&rows);
        assert!(c.area_content().is_empty());
    }

    #[test]
    fn absent_monster_types_do_not_default_to_undead() {
        let mut c = CatalogPack::default();
        assert!(c.monster_types().is_empty());
        let types = BTreeMap::from([("one".to_owned(), 0), ("two".to_owned(), 2)]);
        c.set_monster_types(&types);
        assert_eq!(c.monster_types(), types);
    }

    #[test]
    fn tuned_monster_powers_keep_distinct_slots_and_read_legacy_rows() {
        let mut c = CatalogPack::default();
        let mut old = BinWriter::new();
        old.write_u32(1);
        old.write_str("fixture");
        old.write_u8(1);
        old.write_u8(3);
        old.write_f32(7.0);
        old.write_f32(4.0);
        c.set_section(TAG_MONSTER_SKILLS, old.into_bytes());
        let mut skills = c.monster_skills();
        assert_eq!(skills[0].skills[0].params, Default::default());
        skills[0].skills.push(PackedSkill {
            kind: 3,
            cooldown: 3.,
            range: 4.,
            params: opend3_sim::combat::PowerParams {
                rate: 1.5,
                damage: 0.75,
                element: Some(3),
                tick: 0.25,
                distance: 5.,
            },
        });
        c.set_monster_skills(&skills);
        assert_eq!(c.monster_skills(), skills);
    }

    #[test]
    fn legacy_economy_uses_scalar_affixes_and_original_defaults() {
        let mut cat = CatalogPack::default();
        let mut w = BinWriter::with_capacity(64);
        w.write_u32(1);
        w.write_str("scalar");
        w.write_u8(0);
        w.write_f32(4.);
        w.write_f32(5.);
        w.write_u16(1);
        w.write_u16(10);
        w.write_i32(-1);
        w.write_bool(false);
        w.write_u8(0);
        cat.set_section(*b"AFFX", w.into_bytes());
        assert!(cat.affixes()[0].modifiers.is_empty());
        let mut w = BinWriter::with_capacity(64);
        w.write_u32(1);
        w.write_str("old");
        w.write_str("from");
        w.write_u32(2);
        w.write_u32(3);
        w.write_str("to");
        w.write_u32(1);
        cat.set_section(*b"GMRC", w.into_bytes());
        assert_eq!(cat.gem_recipes()[0].level, 1);
        let mut w = BinWriter::with_capacity(64);
        w.write_u32(1);
        w.write_str("smith");
        w.write_str("result");
        w.write_u8(0);
        w.write_u8(0);
        w.write_u8(2);
        w.write_u16(4);
        w.write_u32(3);
        for _ in 0..5 {
            w.write_u32(0);
        }
        w.write_u8(0);
        w.write_str("item");
        w.write_u8(1);
        w.write_str("scalar");
        let mut bytes = w.into_bytes();
        cat.set_section(*b"RCPE", bytes.clone());
        assert_eq!(cat.recipes()[0].random_affixes, 2);
        assert!(cat.recipes()[0].equipment.is_empty());
        bytes.extend_from_slice(&7u32.to_le_bytes());
        cat.set_section(*b"RCP2", bytes.clone());
        assert_eq!(cat.recipes()[0].random_affixes, 7);
        assert!(cat.recipes()[0].equipment.is_empty());
        // A missing equipment list in RCP3 must never turn into a free upgrade.
        cat.set_section(*b"RCP3", bytes);
        assert!(cat.recipes().is_empty());
        let mut w = BinWriter::with_capacity(64);
        w.write_u32(1);
        w.write_str("item");
        w.write_str("result");
        w.write_u8(0);
        w.write_u8(0);
        w.write_u16(3);
        w.write_u16(3);
        w.write_u32(50);
        w.write_i32(-1);
        for x in [1., 2., 1.3, 0.] {
            w.write_f32(x);
        }
        w.write_u8(1);
        w.write_i32(345);
        w.write_bool(true);
        cat.set_section(*b"ITEM", w.into_bytes());
        assert_eq!(cat.items()[0].armor_delta, 0.);
        assert_eq!(cat.items()[0].type_hashes, [345]);
    }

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
            armor_delta: 1.25,
            type_hashes: vec![109694, 485534122],
            intrinsic: vec![AffixModifier {
                attribute: 1208,
                param: -1,
                kind: AffixKind::Strength,
                min: 1.,
                max: 5.,
            }],
            usable: true,
        }]);
        let affix = PackedAffix {
            modifiers: vec![
                AffixModifier {
                    attribute: 1208,
                    param: -1,
                    kind: AffixKind::Strength,
                    min: 5.0,
                    max: 11.0,
                },
                AffixModifier {
                    attribute: 1211,
                    param: -1,
                    kind: AffixKind::Vitality,
                    min: 10.0,
                    max: 12.0,
                },
            ],
            id: "Str 1".into(),
            kind: 0,
            min: 5.0,
            max: 11.0,
            ilvl_min: 1,
            ilvl_max: 10,
            group: 7,
            legendary_only: false,
            item_types: vec![485534122],
        };
        cat.set_affixes(std::slice::from_ref(&affix));
        let recipe = PackedRecipe {
            id: "T01_Weapon_Axe_1H".into(),
            name: "手斧".into(),
            artisan: 0,
            slot: 0,
            rarity: 1,
            level: 1,
            gold: 1000,
            materials: [2, 2, 0, 0, 0],
            gems: vec![("x1_Ruby_01".into(), 1)],
            equipment: vec![("base".into(), 2), ("second".into(), 1)],
            result: "Axe_1H_001".into(),
            fixed_affixes: vec!["Str 1".into()],
            random_affixes: 4,
        };
        cat.set_recipes(std::slice::from_ref(&recipe));
        let gem = PackedGemRecipe {
            id: "combine".into(),
            level: 7,
            from: "a".into(),
            count: 3,
            gold: 12,
            to: "b".into(),
            breath: 2,
        };
        cat.set_gems(&[], std::slice::from_ref(&gem));
        assert_eq!(cat.gem_recipes(), vec![gem]);
        assert_eq!(cat.items()[0].armor_delta, 1.25);
        assert_eq!(cat.affixes(), vec![affix]);
        assert_eq!(cat.recipes(), vec![recipe]);
        assert_eq!(cat.items()[0].type_hashes, vec![109694, 485534122]);
        cat.set_exp_table(&[280, 2700, 4500]);
        cat.set_monster_levels(&[(3.26, 2.51), (4.78, 3.84)]);
        cat.set_section(*b"CUST", b"hello".to_vec());

        let tmp = std::env::temp_dir().join("opend3_catalog_test.od3cat");
        cat.write_to_file(&tmp).unwrap();
        let got = CatalogPack::open(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(got.items().len(), 1);
        assert_eq!(got.items()[0].name, "手斧");
        assert_eq!(got.items()[0].intrinsic, cat.items()[0].intrinsic);
        assert_eq!(got.items()[0].intrinsic[0].max, 5.);
        let mut legacy = CatalogPack::default();
        legacy.set_section(TAG_ITEMS, got.section(TAG_ITEMS).unwrap().to_vec());
        assert!(legacy.items()[0].intrinsic.is_empty());
        let mut corrupt = got.section(TAG_INTRINSIC).unwrap().to_vec();
        corrupt[4] = 1;
        legacy.set_section(TAG_INTRINSIC, corrupt);
        assert!(legacy.items().is_empty());
        assert_eq!(got.exp_table(), vec![280, 2700, 4500]);
        assert_eq!(got.monster_levels().len(), 2);
        assert_eq!(got.section(*b"CUST"), Some(b"hello".as_slice()));
    }
}
