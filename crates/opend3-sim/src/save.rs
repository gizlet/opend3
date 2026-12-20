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
    /// Optional quest/flag payload reserved for M4+.
    pub completed_quests: Vec<String>,
    /// Optional equipped active skill `Power` SNOs (4 slots) & rune indices (`0..=5`).
    pub skill_snos: Vec<u32>,
    pub skill_runes: Vec<u8>,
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
        let quests: Vec<String> = self
            .completed_quests
            .iter()
            .map(|q| format!("\"{}\"", esc(q)))
            .collect();
        let snos: Vec<String> = self.skill_snos.iter().map(|v| v.to_string()).collect();
        let runes: Vec<String> = self.skill_runes.iter().map(|v| v.to_string()).collect();
        let m = self.inventory.materials;
        let gems: Vec<String> = self
            .inventory
            .gems
            .iter()
            .map(|(g, n)| format!("\"{}:{n}\"", esc(g)))
            .collect();
        format!(
            "{{\n  \"version\": {},\n  \"hero_class\": \"{}\",\n  \"area_id\": \"{}\",\n  \"level\": {},\n  \"xp\": {},\n  \"kills\": {},\n  \"muted\": {},\n  \"gold\": {},\n  \"next_uid\": {},\n  \"materials\": [{}, {}, {}, {}, {}],\n  \"gems\": [{}],\n  \"completed_quests\": [{}],\n  \"skill_snos\": [{}],\n  \"skill_runes\": [{}],\n  \"equipped\": [{}],\n  \"bag\": [{}]\n}}\n",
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
            quests.join(", "),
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
            skill_snos,
            skill_runes,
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

fn item_to_json(it: &ItemInstance) -> String {
    let aff: Vec<String> = it
        .affixes
        .iter()
        .map(|a| format!("[{},{:.2}]", a.kind as u8, a.value))
        .collect();
    format!(
        "{{\"uid\":{},\"tid\":\"{}\",\"n\":\"{}\",\"s\":{},\"r\":{},\"il\":{},\"rl\":{},\"app\":{},\"d0\":{:.2},\"d1\":{:.2},\"aps\":{:.2},\"arm\":{:.2},\"sv\":{},\"af\":[{}],\"gm\":[{}]}}",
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
        let (arr, _) = extract_bracketed(self.key_slice(key)?, '[', ']')?;
        let mut s = arr[1..arr.len() - 1].trim_start();
        let mut out = Vec::new();
        while !s.is_empty() {
            let (val, rest) = read_string(s).ok()?;
            out.push(val);
            s = rest.trim_start();
            s = s.strip_prefix(',').unwrap_or(s).trim_start();
        }
        Some(out)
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
                    if let Some((k, v)) = inner.split_once(',') {
                        if let (Ok(ku), Ok(vf)) = (k.trim().parse::<u8>(), v.trim().parse::<f32>())
                        {
                            if let Some(kind) = AffixKind::from_u8(ku) {
                                affixes.push(ItemAffix { kind, value: vf });
                            }
                        }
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
                    kind: AffixKind::Strength,
                    value: 14.0,
                },
                ItemAffix {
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
            skill_snos: vec![80263, 96296, 97435, 79446],
            skill_runes: vec![0, 2, 1, 5],
        };
        let json = save.to_json();
        let got = SaveData::from_json(&json).unwrap();
        assert_eq!(got, save);
    }
}
