//! Base and rune elemental tags live on the Power. Localized short names
//! live in AttributeDescriptions, independently of the skill descriptions.
use super::coverage::Category;
use crate::CatalogPack;
use opend3_formats::casc::CascArchive;
use opend3_formats::power::{Power, TagValue, EXPECTED_POWER_VERSION};
use opend3_formats::stringlist::{StringList, EXPECTED_STRINGLIST_VERSION};
use opend3_formats::SnoGroup;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const ELEMENT: u32 = 0xb0170;
const TAG_ELEMENTS: [u8; 4] = *b"ELMS";
const STRIDE: usize = 10;
pub type Elements = BTreeMap<i32, [u8; 6]>;

#[derive(Default, Debug, Clone)]
pub struct RuneData {
    pub elements: Elements,
    pub names: BTreeMap<i32, [Option<String>; 5]>,
}

fn element_row(power: &Power, id: i32) -> Option<[u8; 6]> {
    if id <= 0 || power.sno_id != id || power.version != EXPECTED_POWER_VERSION {
        return None;
    }
    let mut values = [u8::MAX; 6];
    for t in &power.general_tags {
        let Some(i) = t.id.checked_sub(ELEMENT).filter(|i| *i < 6) else {
            continue;
        };
        let TagValue::Int(code @ 0..=6) = t.value else {
            return None;
        };
        if values[i as usize] != u8::MAX {
            return None;
        }
        values[i as usize] = code as u8;
    }
    (!values.contains(&u8::MAX)).then_some(values)
}

// The two lists use different keys for base and combined descriptions.
// Ambiguous keys are unusable even when the duplicate values are identical.
fn unique_texts(list: StringList, powers: bool) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for e in list.entries {
        let key = e.key.to_ascii_lowercase();
        let wanted = if powers {
            key.ends_with("_desc") || key.ends_with("_name") || key.ends_with("_var_stats")
        } else {
            key.starts_with("namerune_") || key.starts_with("combined_rune_")
        };
        if !wanted {
            continue;
        }
        let name = e.value.trim();
        names
            .entry(key)
            .and_modify(String::clear)
            .or_insert_with(|| name.to_owned());
    }
    names.retain(|k, v| {
        !v.is_empty() && (!k.starts_with("namerune_") || !v.chars().any(char::is_control))
    });
    names
}

pub(super) fn texts(arc: &CascArchive, id: i32) -> HashMap<String, String> {
    arc.read_sno(id)
        .ok()
        .and_then(|b| StringList::parse(&b).ok())
        .filter(|list| list.sno_id == id && list.version == EXPECTED_STRINGLIST_VERSION)
        .map(|list| unique_texts(list, id == crate::catalog::POWERS_STRINGLIST_SNO))
        .unwrap_or_default()
}

pub(super) fn attributes(arc: &CascArchive) -> HashMap<String, String> {
    arc.find_sno(SnoGroup::StringList as i32, "AttributeDescriptions")
        .map(|id| texts(arc, id))
        .unwrap_or_default()
}

impl RuneData {
    pub(super) fn add(
        &mut self,
        power: &Power,
        id: i32,
        key: &str,
        names: &HashMap<String, String>,
    ) {
        if let Some(row) = element_row(power, id) {
            self.elements.insert(id, row);
        }
        if power.sno_id != id {
            return;
        }
        let key = key.to_ascii_lowercase();
        self.names.insert(
            id,
            std::array::from_fn(|i| {
                let rune = (b'a' + i as u8) as char;
                names.get(&format!("namerune_{rune}#{key}")).cloned()
            }),
        );
    }

    pub(super) fn coverage(&self, ids: &BTreeSet<i32>) -> [Category; 2] {
        let mut elements = Category::new("active_element_rows");
        let mut names = Category::new("active_rune_names");
        for id in ids {
            elements.add(self.elements.contains_key(id), || id.to_string());
            for i in 0..5 {
                names.add(
                    self.names.get(id).is_some_and(|row| row[i].is_some()),
                    || format!("{id} {}", (b'A' + i as u8) as char),
                );
            }
        }
        [elements, names]
    }
}

impl CatalogPack {
    pub(crate) fn set_rune_data(&mut self, data: &RuneData) {
        let mut skills = self.skill_catalog();
        for s in skills.iter_mut().filter(|s| !s.is_passive) {
            if let Some(names) = data.names.get(&s.power_sno) {
                for (dst, src) in s.runes.iter_mut().zip(names) {
                    if let Some(name) = src {
                        dst.clone_from(name);
                    }
                }
            }
        }
        self.set_skill_catalog(&skills);
        let mut out = Vec::with_capacity(data.elements.len() * STRIDE + 8);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(data.elements.len() as u32).to_le_bytes());
        for (id, row) in &data.elements {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(row);
        }
        self.set_section(TAG_ELEMENTS, out);
    }

    pub fn skill_elements(&self) -> Result<Elements, String> {
        let Some(bytes) = self.section(TAG_ELEMENTS) else {
            return Ok(Elements::new());
        };
        decode(bytes).ok_or_else(|| "invalid ELMS section".into())
    }
}

fn decode(bytes: &[u8]) -> Option<Elements> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<STRIDE>();
    if !tail.is_empty()
        || header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != rows.len()
    {
        return None;
    }
    let mut result = Elements::new();
    for row in rows {
        let id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let codes: [u8; 6] = row[4..].try_into().ok()?;
        if id <= 0 || codes.iter().any(|&c| c > 6) || result.insert(id, codes).is_some() {
            return None;
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_formats::{power::TagEntry, stringlist::StringEntry};
    #[test]
    fn six_typed_tags_are_required_regardless_of_order() {
        let mut p = Power {
            version: EXPECTED_POWER_VERSION,
            sno_id: 42,
            secondary_resource: None,
            name: String::new(),
            icon_normal: -1,
            icon_inactive: -1,
            icon_mouseover: -1,
            general_tags: (0..6)
                .rev()
                .map(|i| TagEntry {
                    id: ELEMENT + i,
                    value: TagValue::Int(6 - i as i32),
                })
                .collect(),
            rune_tags: Default::default(),
            extra_tag_count: 0,
        };
        assert_eq!(element_row(&p, 42), Some([6, 5, 4, 3, 2, 1]));
        assert_eq!(element_row(&p, 7), None);
        p.general_tags.push(p.general_tags[0].clone());
        assert_eq!(element_row(&p, 42), None);
        p.general_tags.pop();
        for bad in [
            TagValue::Int(7),
            TagValue::Int(-1),
            TagValue::Sno(3),
            TagValue::Float(1.),
        ] {
            p.general_tags[0].value = bad;
            assert_eq!(element_row(&p, 42), None);
        }
        p.general_tags.pop();
        assert_eq!(element_row(&p, 42), None);
    }
    #[test]
    fn legacy_catalog_and_invalid_companion_sections_are_distinct() {
        let mut c = CatalogPack::default();
        assert!(c.skill_elements().unwrap().is_empty());
        let data = RuneData {
            elements: BTreeMap::from([(24, [0, 4, 2, 5, 1, 6])]),
            ..Default::default()
        };
        c.set_rune_data(&data);
        assert_eq!(c.skill_elements().unwrap(), data.elements);
        let raw = c.section(TAG_ELEMENTS).unwrap();
        for i in 0..raw.len() {
            assert_eq!(decode(&raw[..i]), None);
        }
        let mut d = raw.to_vec();
        d[4] = 2;
        d.extend_from_slice(&raw[8..]);
        assert_eq!(decode(&d), None);
        let mut invalid = raw.to_vec();
        invalid[17] = 7;
        assert_eq!(decode(&invalid), None);
    }
    #[test]
    fn descriptions_and_ambiguous_names_never_replace_names() {
        let list = StringList {
            version: 45,
            sno_id: 1,
            entries: [
                ("Rune_A#Skill", "details"),
                ("NameRune_A#Skill", "short"),
                ("NameRune_B#Skill", "one"),
                ("namerune_b#skill", "two"),
                ("NameRune_C#Skill", " "),
                ("Combined_Rune_B#Skill", "details"),
                ("combined_rune_b#skill", "details"),
                ("Skill_Desc", "details"),
                ("skill_desc", "different"),
                ("Other_desc", "one\ntwo"),
            ]
            .into_iter()
            .map(|(k, v)| StringEntry {
                key: k.into(),
                value: v.into(),
            })
            .collect(),
        };
        assert_eq!(
            unique_texts(list.clone(), true),
            HashMap::from([("other_desc".into(), "one\ntwo".into())])
        );
        assert_eq!(
            unique_texts(list, false),
            HashMap::from([("namerune_a#skill".into(), "short".into())])
        );
    }
}
