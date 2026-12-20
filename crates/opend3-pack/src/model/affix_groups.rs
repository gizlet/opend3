//! Item selectors point at either column of the affix table. A group GBID
//! can also be the hash of its first member. Never bind that row as a fixed roll.
use super::{coverage::Category, items::ItemData};
use crate::CatalogPack;
use opend3_formats::gamebalance::{gbid_hash, AffixRow, ItemRow};
use opend3_sim::items::{AffixDef, AffixSlot, ItemRarity, ItemTemplate};
use std::collections::{BTreeMap, HashMap, HashSet};

const TAG: [u8; 4] = *b"GRPS";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupData {
    pub items: BTreeMap<i32, Vec<AffixSlot>>,
    pub families: BTreeMap<i32, i32>,
}

pub(super) fn compile(
    items: &[ItemData],
    source: &HashMap<i32, &ItemRow>,
    rows: &[AffixRow],
    pool: &[AffixDef],
) -> (GroupData, [Category; 3]) {
    let mut groups = GroupData::default();
    let known: HashSet<_> = rows
        .iter()
        .flat_map(|a| [a.group, a.family])
        .filter(|id| !matches!(id, 0 | -1))
        .collect();
    let mut selectors = Category::new("item_affix_slot_links");
    let mut choices = Category::new("item_affix_slot_candidates");
    let mut inherited = Category::new("item_affix_slot_inferred_level");
    let mut by_group: HashMap<i32, Vec<&AffixDef>> = HashMap::new();
    for a in pool {
        by_group.entry(a.group).or_default().push(a);
        if !matches!(a.family, 0 | -1) {
            groups.families.insert(gbid_hash(&a.id), a.family);
            by_group.entry(a.family).or_default().push(a);
        }
    }
    for item in items {
        let hash = gbid_hash(&item.id);
        let Some(row) = source.get(&hash) else {
            continue;
        };
        let mut slots = Vec::new();
        for (i, &(group, level)) in row.affix_slots.iter().enumerate() {
            if group == -1 {
                continue;
            }
            let valid = known.contains(&group)
                && u16::try_from(level).is_ok()
                && row.affix_slots.iter().filter(|r| r.0 == group).count() == 1;
            selectors.add(valid, || {
                format!("{} slot {} group {} level {}", item.id, i, group, level)
            });
            if valid {
                slots.push(AffixSlot {
                    index: i as u8,
                    group,
                    level: level as u16,
                });
            } else {
                choices.add(false, || format!("{} slot {} invalid selector", item.id, i));
            }
        }
        for slot in &slots {
            let ok = by_group.get(&slot.group).is_some_and(|defs| {
                defs.iter().any(|a| {
                    slot.accepts(
                        a,
                        &slots,
                        ItemRarity::from_u8(item.rarity_hint),
                        item.item_level,
                        &item.type_hashes,
                        &item.intrinsic,
                    )
                })
            });
            let label = || {
                format!(
                    "{} slot {} group {} level {}",
                    item.id,
                    slot.index,
                    slot.group,
                    slot.level_for(item.item_level)
                )
            };
            choices.add(ok, label);
            if slot.level == 0 {
                inherited.add(ok, label);
            }
        }
        if !slots.is_empty() {
            groups.items.insert(hash, slots);
        }
    }
    (groups, [selectors, choices, inherited])
}

impl GroupData {
    fn encode(&self) -> Vec<u8> {
        let n = self.items.values().map(Vec::len).sum::<usize>();
        let mut b = Vec::with_capacity(12 + n * 11 + self.families.len() * 8);
        for v in [1, n as u32, self.families.len() as u32] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for (hash, slots) in &self.items {
            for s in slots {
                b.extend_from_slice(&hash.to_le_bytes());
                b.push(s.index);
                b.extend_from_slice(&s.group.to_le_bytes());
                b.extend_from_slice(&s.level.to_le_bytes());
            }
        }
        for (hash, family) in &self.families {
            b.extend_from_slice(&hash.to_le_bytes());
            b.extend_from_slice(&family.to_le_bytes());
        }
        b
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let (header, data) = b.split_at_checked(12)?;
        let [version, n, m] = header.as_chunks::<4>().0 else {
            return None;
        };
        if *version != 1u32.to_le_bytes() {
            return None;
        }
        let (slots, families) =
            data.split_at_checked((u32::from_le_bytes(*n) as usize).checked_mul(11)?)?;
        if families.len() != (u32::from_le_bytes(*m) as usize).checked_mul(8)? {
            return None;
        }
        let mut result = Self::default();
        for raw in slots.as_chunks::<11>().0 {
            let id = i32::from_le_bytes(raw[..4].try_into().ok()?);
            let index = raw[4];
            let group = i32::from_le_bytes(raw[5..9].try_into().ok()?);
            let level = u16::from_le_bytes(raw[9..].try_into().ok()?);
            let row = result.items.entry(id).or_default();
            if index >= 6
                || matches!(group, -1 | 0)
                || row.iter().any(|s| s.index >= index || s.group == group)
            {
                return None;
            }
            row.push(AffixSlot {
                index,
                group,
                level,
            });
        }
        for raw in families.as_chunks::<8>().0 {
            let id = i32::from_le_bytes(raw[..4].try_into().ok()?);
            let group = i32::from_le_bytes(raw[4..].try_into().ok()?);
            if matches!(group, -1 | 0) || result.families.insert(id, group).is_some() {
                return None;
            }
        }
        Some(result)
    }
}

impl CatalogPack {
    pub(crate) fn set_affix_groups(&mut self, groups: &GroupData) {
        self.set_section(TAG, groups.encode());
    }

    /// Validate all IDs before mutating either list. The regular item and
    /// affix sections remain independently readable by older clients.
    pub fn install_affix_groups(
        &self,
        items: &mut [ItemTemplate],
        pool: &mut [AffixDef],
    ) -> Result<(), String> {
        let Some(buf) = self.section(TAG) else {
            return Ok(());
        };
        let data = GroupData::decode(buf).ok_or("invalid GRPS section")?;
        let it: HashMap<_, _> = items
            .iter()
            .enumerate()
            .map(|(i, v)| (gbid_hash(&v.id), i))
            .collect();
        let defs: HashMap<_, _> = pool
            .iter()
            .enumerate()
            .map(|(i, v)| (gbid_hash(&v.id), i))
            .collect();
        if it.len() != items.len()
            || defs.len() != pool.len()
            || !data.items.keys().all(|k| it.contains_key(k))
            || !data.families.keys().all(|k| defs.contains_key(k))
        {
            return Err("GRPS references missing or ambiguous items or affixes".into());
        }
        for (id, slots) in data.items {
            items[it[&id]].affix_slots = slots;
        }
        for (id, family) in data.families {
            pool[defs[&id]].family = family;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_groups_keep_slot_order_zero_levels_and_reject_inconsistent_rows() {
        let first = AffixSlot {
            index: 1,
            group: -234,
            level: 0,
        };
        let last = AffixSlot {
            index: 5,
            group: 7,
            level: 42,
        };
        let mut data = GroupData {
            items: BTreeMap::from([(-15, vec![first, last])]),
            families: BTreeMap::from([(-21, -341)]),
        };
        let encoded = data.encode();
        assert_eq!(GroupData::decode(&encoded), Some(data.clone()));
        for i in 0..encoded.len() {
            assert!(GroupData::decode(&encoded[..i]).is_none());
        }
        for v in [
            first,
            AffixSlot { index: 0, ..last },
            AffixSlot { index: 6, ..last },
            AffixSlot { group: -1, ..last },
            AffixSlot {
                group: first.group,
                ..last
            },
        ] {
            data.items.get_mut(&-15).unwrap()[1] = v;
            assert!(GroupData::decode(&data.encode()).is_none());
        }
        let mut c = CatalogPack::default();
        assert!(c.install_affix_groups(&mut [], &mut []).is_ok());
        c.set_section(TAG, encoded);
        assert!(c.install_affix_groups(&mut [], &mut []).is_err());
    }
}
