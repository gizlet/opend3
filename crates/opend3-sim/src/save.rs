//! Zero-dependency, human-readable JSON save/load for offline hero progression.
//!
//! Writes atomically via `<path>.tmp` + `rename` so power loss on a handheld cannot
//! corrupt an existing save file.

use std::fs;
use std::path::Path;

use crate::items::{
    AffixKind, CraftingMaterials, EquipSlot, Inventory, ItemAffix, ItemInstance, ItemRarity,
    EQUIP_SLOT_COUNT,
};

pub const SAVE_FORMAT_VERSION: u32 = 1;
pub const DEFAULT_SAVE_FILE: &str = "save.json";

#[derive(Clone, Debug, PartialEq)]
pub struct SaveData {
    pub version: u32,
    pub hero_class: String,
    pub area_id: String,
    pub level: u32,
    pub xp: u32,
    pub kills: u32,
    pub muted: bool,
    pub inventory: Inventory,
    pub completed_quests: Vec<String>,
    /// Absent in earlier version 1 saves and after the last quest.
    pub quest_checkpoint: Option<crate::story::QuestCheckpoint>,
    /// Optional equipped active skill `Power` SNOs (4 slots) & rune indices (`0..=5`).
    pub skill_snos: Vec<u32>,
    pub skill_runes: Vec<u8>,
    /// Manual selections only. None is an older save, Some([]) deliberately clears all slots.
    pub passive_snos: Option<Vec<i32>>,
}

impl SaveData {
    pub fn to_json(&self) -> String {
        let eq: Vec<String> = (0..EQUIP_SLOT_COUNT)
            .map(
                |i| match self.inventory.equipped.get(i).and_then(|o| o.as_ref()) {
                    Some(it) => item_to_json(it),
                    None => "null".to_string(),
                },
            )
            .collect();
        let bag: Vec<String> = self.inventory.bag.iter().map(item_to_json).collect();
        let checkpoint = self
            .quest_checkpoint
            .as_ref()
            .map_or_else(|| "null".into(), checkpoint_to_json);
        let snos: Vec<String> = self.skill_snos.iter().map(|v| v.to_string()).collect();
        let runes: Vec<String> = self.skill_runes.iter().map(|v| v.to_string()).collect();
        let m = self.inventory.materials;
        let passives = self.passive_snos.as_ref().map_or_else(String::new, |ids| {
            format!(
                "  \"passive_snos\": [{}],\n",
                ids.iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        });
        let gems: Vec<String> = self
            .inventory
            .gems
            .iter()
            .map(|(g, n)| format!("\"{}:{n}\"", esc(g)))
            .collect();
        format!(
            "{{\n  \"version\": {},\n  \"hero_class\": \"{}\",\n  \"area_id\": \"{}\",\n  \"level\": {},\n  \"xp\": {},\n  \"kills\": {},\n  \"muted\": {},\n  \"gold\": {},\n  \"next_uid\": {},\n  \"materials\": [{}, {}, {}, {}, {}],\n  \"gems\": [{}],\n  \"completed_quests\": [{}],\n  \"quest_checkpoint\": {},\n  \"skill_snos\": [{}],\n  \"skill_runes\": [{}],\n{passives}  \"equipped\": [{}],\n  \"bag\": [{}]\n}}\n",
            self.version,
            esc(&self.hero_class),
            esc(&self.area_id),
            self.level,
            self.xp,
            self.kills,
            self.muted,
            self.inventory.gold,
            self.inventory.next_uid,
            m.reusable_parts,
            m.arcane_dust,
            m.veiled_crystal,
            m.forgotten_soul,
            m.deaths_breath,
            gems.join(", "),
            quoted_strings(&self.completed_quests),
            checkpoint,
            snos.join(", "),
            runes.join(", "),
            eq.join(", "),
            bag.join(", "),
        )
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let p = Parser::new(text);
        let version = p.find_u64("version").unwrap_or(SAVE_FORMAT_VERSION as u64) as u32;
        if version != SAVE_FORMAT_VERSION {
            return Err(format!("unsupported save version {version}"));
        }
        let hero_class = p
            .find_str("hero_class")
            .unwrap_or_else(|| "Barbarian".into());
        let area_id = p.find_str("area_id").unwrap_or_default();
        let level = (p.find_u64("level").unwrap_or(1) as u32).max(1);
        let xp = p.find_u64("xp").unwrap_or(0) as u32;
        let kills = p.find_u64("kills").unwrap_or(0) as u32;
        let muted = p.find_bool("muted").unwrap_or(false);
        let gold = p.find_u64("gold").unwrap_or(0) as u32;
        let next_uid = p.find_u64("next_uid").unwrap_or(1).max(1);
        let mats_vec = p.find_u32_array("materials").unwrap_or_default();
        let materials = CraftingMaterials {
            reusable_parts: mats_vec.first().copied().unwrap_or(0),
            arcane_dust: mats_vec.get(1).copied().unwrap_or(0),
            veiled_crystal: mats_vec.get(2).copied().unwrap_or(0),
            forgotten_soul: mats_vec.get(3).copied().unwrap_or(0),
            deaths_breath: mats_vec.get(4).copied().unwrap_or(0),
        };
        let completed_quests = p.find_str_array("completed_quests").unwrap_or_default();
        let gems: Vec<(String, u32)> = p
            .find_str_array("gems")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|e| {
                let (g, n) = e.rsplit_once(':')?;
                Some((g.to_string(), n.parse().ok()?))
            })
            .collect();
        let skill_snos = p.find_u32_array("skill_snos").unwrap_or_default();
        let skill_runes: Vec<u8> = p
            .find_u32_array("skill_runes")
            .unwrap_or_default()
            .into_iter()
            .map(|v| v.min(5) as u8)
            .collect();
        let passive_snos = p.find_u32_array("passive_snos").and_then(|ids| {
            if ids.len() > 4 {
                return None;
            }
            let mut result = Vec::new();
            for id in ids {
                let v = i32::try_from(id).ok()?;
                if v <= 0 || result.contains(&v) {
                    return None;
                }
                result.push(v);
            }
            Some(result)
        });
        let mut equipped = p.find_item_array("equipped", true)?;
        equipped.resize(EQUIP_SLOT_COUNT, None);
        let bag: Vec<ItemInstance> = p
            .find_item_array("bag", false)?
            .into_iter()
            .flatten()
            .collect();
        Ok(Self {
            version,
            hero_class,
            area_id,
            level,
            xp,
            kills,
            muted,
            inventory: Inventory {
                equipped,
                bag,
                gold,
                materials,
                next_uid,
                gems,
            },
            completed_quests,
            quest_checkpoint: p.find_checkpoint(),
            skill_snos,
            skill_runes,
            passive_snos,
        })
    }

    pub fn write_atomic<P: AsRef<Path>>(&self, path: P) -> Result<(), String> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create save dir {}: {e}", parent.display()))?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, self.to_json())
            .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| format!("failed to rename save: {e}"))
    }

    pub fn read_file<P: AsRef<Path>>(path: P) -> Result<Self, String> {
        let text = fs::read_to_string(path.as_ref())
            .map_err(|e| format!("failed to read save {}: {e}", path.as_ref().display()))?;
        Self::from_json(&text)
    }
}

fn quoted_strings(values: &[String]) -> String {
    values
        .iter()
        .map(|v| format!("\"{}\"", esc(v)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn checkpoint_to_json(checkpoint: &crate::story::QuestCheckpoint) -> String {
    let sets = checkpoint
        .objectives
        .iter()
        .map(|set| {
            let pairs = set
                .iter()
                .map(|(id, done)| format!("[{id},{done}]"))
                .collect::<Vec<_>>();
            format!("[{}]", pairs.join(","))
        })
        .collect::<Vec<_>>();
    format!(
        r#"{{"quest_id":"{}","step_id":{},"objectives":[{}],"activated_gizmos":[{}]}}"#,
        esc(&checkpoint.quest_id),
        checkpoint.step_id,
        sets.join(","),
        quoted_strings(&checkpoint.activated_gizmos),
    )
}

fn item_to_json(it: &ItemInstance) -> String {
    let aff: Vec<String> = it
        .affixes
        .iter()
        .map(|a| {
            if a.kind.targets_power() {
                format!("[{},{},{}]", a.kind as u8, a.value, a.power_sno)
            } else {
                format!("[{},{}]", a.kind as u8, a.value)
            }
        })
        .collect();
    format!(
        "{{\"uid\":{},\"tid\":\"{}\",\"n\":\"{}\",\"s\":{},\"r\":{},\"il\":{},\"rl\":{},\"app\":{},\"d0\":{},\"d1\":{},\"aps\":{},\"arm\":{},\"sv\":{},\"af\":[{}],\"gm\":[{}]}}",
        it.uid,
        esc(&it.template_id),
        esc(&it.name),
        it.slot as u8,
        it.rarity as u8,
        it.item_level,
        it.req_level,
        it.app_sno,
        it.dmg_min,
        it.dmg_max,
        it.aps,
        it.armor,
        it.sell_value,
        aff.join(","),
        it.gems
            .iter()
            .map(|g| format!("\"{}\"", esc(g)))
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

struct Parser<'a> {
    src: &'a str,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src }
    }

    fn key_slice(&self, key: &str) -> Option<&'a str> {
        let needle = format!("\"{key}\"");
        let bytes = self.src.as_bytes();
        let mut from = 0;
        while let Some(rel) = self.src[from..].find(&needle) {
            let idx = from + rel;
            let escaped = idx > 0 && bytes[idx - 1] == b'\\';
            from = idx + needle.len();
            if escaped {
                continue;
            }
            let rest = self.src[from..].trim_start();
            if let Some(after) = rest.strip_prefix(':') {
                return Some(after.trim_start());
            }
        }
        None
    }

    fn find_str(&self, key: &str) -> Option<String> {
        read_string(self.key_slice(key)?).ok().map(|(s, _)| s)
    }

    fn find_u64(&self, key: &str) -> Option<u64> {
        let v = self.key_slice(key)?;
        let end = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
        v[..end].parse().ok()
    }

    fn find_i32(&self, key: &str) -> Option<i32> {
        let v = self.key_slice(key)?;
        let end = v
            .find(|c: char| !(c.is_ascii_digit() || c == '-'))
            .unwrap_or(v.len());
        v[..end].parse().ok()
    }

    fn find_f32(&self, key: &str) -> Option<f32> {
        let v = self.key_slice(key)?;
        let end = v
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
            .unwrap_or(v.len());
        v[..end].parse().ok()
    }

    fn find_bool(&self, key: &str) -> Option<bool> {
        let v = self.key_slice(key)?;
        if v.starts_with("true") {
            Some(true)
        } else if v.starts_with("false") {
            Some(false)
        } else {
            None
        }
    }

    fn find_u32_array(&self, key: &str) -> Option<Vec<u32>> {
        let inner = extract_bracketed(self.key_slice(key)?, '[', ']')?.0;
        let inner = &inner[1..inner.len() - 1];
        if inner.trim().is_empty() {
            return Some(Vec::new());
        }
        inner
            .split(',')
            .map(|tok| tok.trim().parse::<u32>().ok())
            .collect()
    }

    fn find_str_array(&self, key: &str) -> Option<Vec<String>> {
        let (values, _) = read_array(self.key_slice(key)?, |s| read_string(s).ok())?;
        Some(values)
    }

    /// A malformed optional checkpoint must not cost the player the rest of the save.
    fn find_checkpoint(&self) -> Option<crate::story::QuestCheckpoint> {
        let (object, _) = extract_bracketed(self.key_slice("quest_checkpoint")?, '{', '}')?;
        let p = Parser::new(object);
        let step_id = p
            .key_slice("step_id")?
            .split([',', '}'])
            .next()?
            .trim()
            .parse()
            .ok()?;
        let (objectives, _) = read_array(p.key_slice("objectives")?, |set| {
            read_array(set, |pair| {
                let (row, rest) = extract_bracketed(pair, '[', ']')?;
                let (id, done) = row[1..row.len() - 1].split_once(',')?;
                Some(((id.trim().parse().ok()?, done.trim().parse().ok()?), rest))
            })
        })?;
        Some(crate::story::QuestCheckpoint {
            quest_id: p.find_str("quest_id")?,
            step_id,
            objectives,
            activated_gizmos: p.find_str_array("activated_gizmos")?,
        })
    }

    fn find_item_array(
        &self,
        key: &str,
        allow_null: bool,
    ) -> Result<Vec<Option<ItemInstance>>, String> {
        let Some(start) = self.key_slice(key) else {
            return Ok(Vec::new());
        };
        let (arr, _) = extract_bracketed(start, '[', ']')
            .ok_or_else(|| format!("malformed array for `{key}`"))?;
        let mut s = arr[1..arr.len() - 1].trim_start();
        let mut out = Vec::new();
        while !s.is_empty() {
            if let Some(rest) = s.strip_prefix("null") {
                if allow_null {
                    out.push(None);
                }
                s = rest.trim_start();
            } else if s.starts_with('{') {
                let (obj, rest) = extract_bracketed(s, '{', '}')
                    .ok_or_else(|| format!("malformed item object in `{key}`"))?;
                out.push(Some(parse_item_obj(obj)?));
                s = rest.trim_start();
            } else {
                return Err(format!("unexpected token in `{key}`"));
            }
            s = s.strip_prefix(',').unwrap_or(s).trim_start();
        }
        Ok(out)
    }
}

fn parse_item_obj(obj: &str) -> Result<ItemInstance, String> {
    let p = Parser::new(obj);
    let slot_u8 = p.find_u64("s").unwrap_or(0) as u8;
    let slot = EquipSlot::from_u8(slot_u8).unwrap_or(EquipSlot::Weapon);
    let mut affixes = Vec::new();
    if let Some(af_slice) = p.key_slice("af") {
        if let Some((arr, _)) = extract_bracketed(af_slice, '[', ']') {
            let mut s = arr[1..arr.len() - 1].trim_start();
            while s.starts_with('[') {
                if let Some((pair, rest)) = extract_bracketed(s, '[', ']') {
                    let inner = &pair[1..pair.len() - 1];
                    let mut values = inner.split(',').map(str::trim);
                    let kind = values
                        .next()
                        .and_then(|v| v.parse().ok())
                        .and_then(AffixKind::from_u8);
                    let value = values
                        .next()
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|v| v.is_finite());
                    if let (Some(kind), Some(value)) = (kind, value) {
                        if kind == AffixKind::PassiveGrant && value != 1. {
                            return Err("invalid passive grant amount".into());
                        }
                        let power_sno = if kind.targets_power() {
                            values
                                .next()
                                .and_then(|v| v.parse::<i32>().ok())
                                .filter(|&id| id > 0)
                                .ok_or("missing skill modifier target")?
                        } else {
                            -1
                        };
                        affixes.push(ItemAffix {
                            kind,
                            value,
                            power_sno,
                        });
                    }
                    s = rest.trim_start();
                    s = s.strip_prefix(',').unwrap_or(s).trim_start();
                } else {
                    break;
                }
            }
        }
    }
    Ok(ItemInstance {
        uid: p.find_u64("uid").unwrap_or(1),
        template_id: p.find_str("tid").unwrap_or_default(),
        name: p.find_str("n").unwrap_or_else(|| "未知装备".into()),
        slot,
        rarity: ItemRarity::from_u8(p.find_u64("r").unwrap_or(0) as u8),
        item_level: p.find_u64("il").unwrap_or(1) as u16,
        req_level: p.find_u64("rl").unwrap_or(1) as u16,
        app_sno: p.find_i32("app").unwrap_or(-1),
        dmg_min: p.find_f32("d0").unwrap_or(0.0),
        dmg_max: p.find_f32("d1").unwrap_or(0.0),
        aps: p.find_f32("aps").unwrap_or(1.3),
        armor: p.find_f32("arm").unwrap_or(0.0),
        affixes,
        sell_value: p.find_u64("sv").unwrap_or(10) as u32,
        gems: p.find_str_array("gm").unwrap_or_default(),
    })
}

fn read_array<'a, T>(
    src: &'a str,
    read: impl Fn(&'a str) -> Option<(T, &'a str)>,
) -> Option<(Vec<T>, &'a str)> {
    let mut s = src.strip_prefix('[')?.trim_start();
    let mut out = Vec::new();
    if let Some(rest) = s.strip_prefix(']') {
        return Some((out, rest));
    }
    loop {
        let (value, rest) = read(s)?;
        out.push(value);
        if let Some(rest) = rest.trim_start().strip_prefix(']') {
            return Some((out, rest));
        }
        s = rest.trim_start().strip_prefix(',')?.trim_start();
    }
}

fn read_string(v: &str) -> Result<(String, &str), String> {
    if !v.starts_with('"') {
        return Err("expected string".into());
    }
    let mut out = String::new();
    let mut chars = v[1..].char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &v[1 + i + 1..])),
            '\\' => match chars.next().map(|(_, c)| c) {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => return Err("unterminated escape".into()),
            },
            c => out.push(c),
        }
    }
    Err("unterminated string".into())
}

fn extract_bracketed(s: &str, open: char, close: char) -> Option<(&str, &str)> {
    if !s.starts_with(open) {
        return None;
    }
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    for (i, ch) in s.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if ch == '"' {
            in_str = true;
        } else if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                let end = i + ch.len_utf8();
                return Some((&s[..end], &s[end..]));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_invalid_checkpoints_keep_completed_quests() {
        let legacy = r#"{"version":1,"completed_quests":["q1"],"level":8}"#;
        let save = SaveData::from_json(legacy).unwrap();
        assert_eq!(save.completed_quests, ["q1"]);
        assert!(save.quest_checkpoint.is_none());
        assert_eq!(SaveData::from_json(&save.to_json()).unwrap(), save);
        for objectives in [
            "[[[1,-1]]]",
            "[[[1,4294967296]]]",
            "[[[1,2],[3]]]",
            "[null]",
        ] {
            let json = format!(
                r#"{{"level":8,"completed_quests":["q1"],"quest_checkpoint":{{"quest_id":"q2","step_id":5,"objectives":{objectives},"activated_gizmos":[]}}}}"#
            );
            assert_eq!(SaveData::from_json(&json).unwrap(), save);
        }
    }

    #[test]
    fn manual_passive_loadout_distinguishes_empty_legacy_and_malformed_fields() {
        for json in [
            "{}",
            r#"{"passive_snos":[0]}"#,
            r#"{"passive_snos":[34,34]}"#,
            r#"{"passive_snos":[1,2,3,4,5]}"#,
            r#"{"passive_snos":[2147483648]}"#,
        ] {
            assert_eq!(SaveData::from_json(json).unwrap().passive_snos, None);
        }
        for json in [r#"{"passive_snos":[]}"#, r#"{"passive_snos":[4,2,6,1]}"#] {
            let save = SaveData::from_json(json).unwrap();
            assert!(save.passive_snos.is_some());
            assert_eq!(SaveData::from_json(&save.to_json()).unwrap(), save);
        }
    }

    #[test]
    fn save_data_roundtrips_with_items_and_cjk() {
        let mut inv = Inventory::new();
        inv.gold = 1234;
        inv.materials = CraftingMaterials {
            reusable_parts: 9,
            arcane_dust: 5,
            veiled_crystal: 2,
            forgotten_soul: 1,
            deaths_breath: 0,
        };
        let axe = ItemInstance {
            uid: 7,
            template_id: "Axe_1H_104".into(),
            name: "战斧 \"测试\"".into(),
            slot: EquipSlot::Weapon,
            rarity: ItemRarity::Legendary,
            item_level: 12,
            req_level: 1,
            app_sno: 12704,
            dmg_min: 38.0,
            dmg_max: 69.0,
            aps: 1.3,
            armor: 0.0,
            affixes: vec![
                ItemAffix {
                    power_sno: 40404,
                    kind: AffixKind::PowerDamagePct,
                    value: 7.8125,
                },
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::Strength,
                    value: 14.0,
                },
                ItemAffix {
                    power_sno: -1,
                    kind: AffixKind::CritChancePct,
                    value: 4.5,
                },
            ],
            sell_value: 220,
            gems: vec!["x1_Ruby_01".into()],
        };
        inv.add_gems("x1_Amethyst_02", 3);
        inv.equipped[EquipSlot::Weapon as usize] = Some(axe.clone());
        inv.add_to_bag(axe);
        let save = SaveData {
            version: SAVE_FORMAT_VERSION,
            hero_class: "Barbarian".into(),
            area_id: "tristram".into(),
            level: 5,
            xp: 420,
            kills: 37,
            muted: true,
            inventory: inv,
            completed_quests: vec!["q_fallen_star".into()],
            quest_checkpoint: Some(crate::story::QuestCheckpoint {
                quest_id: "任务\"二\"".into(),
                step_id: -7,
                objectives: vec![vec![(-1, 2), (5, 0)], vec![], vec![(5, u32::MAX)]],
                activated_gizmos: vec!["门\\闩#2".into(), "钥匙]}\"".into()],
            }),
            skill_snos: vec![80263, 96296, 97435, 79446],
            skill_runes: vec![0, 2, 1, 5],
            passive_snos: Some(vec![23, 67]),
        };
        let json = save.to_json();
        let got = SaveData::from_json(&json).unwrap();
        assert_eq!(got, save);
    }
}
