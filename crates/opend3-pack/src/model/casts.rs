//! Resolve static cast inputs once at pack time. The numeric tag slots are
//! independent of tag order. No string evaluator is needed on the handheld.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use opend3_formats::power::{Power, TagValue, EXPECTED_POWER_VERSION};
use opend3_sim::formula::eval_static_formula;
use opend3_sim::skills::{CastValues, HeroClass, SkillEffect, SkillSpec};

use super::coverage::Category;
use crate::catalog::CatalogPack;

const COST: u32 = 0x50790;
const ADDITIONAL_COST: u32 = 0x50791;
const GAIN_ON_FIRST_HIT: u32 = 0x5079b;
const COOLDOWN: u32 = 0x50058;
const TAG_CAST: [u8; 4] = *b"CAST";
const RUNES: usize = 6;
const FIELDS: usize = 3;
const ROW_BYTES: usize = 4 + RUNES * FIELDS * 4;

/// Only resolved inputs are present. A missing row is the legacy behavior.
pub type CastTable = BTreeMap<i32, [CastValues; RUNES]>;

type Formulas<'a> = BTreeMap<u32, &'a TagValue>;

// Script Formula 0..63 are decimal digits embedded in the 0x41xyz tags.
// For instance SF_9, SF_10 and SF_35 map to 0x41190, 0x41200, 0x41450.
fn script_tag(index: u32) -> Option<u32> {
    (index < 64).then(|| 0x41100 + (index / 10) * 0x100 + (index % 10) * 0x10)
}

fn resolve(
    tags: &Formulas<'_>,
    tag: u32,
    rune: u8,
    path: u64,
    budget: &Cell<usize>,
) -> Option<f32> {
    if path.count_ones() > 16 {
        return None;
    }
    budget.set(budget.get().checked_sub(1)?);
    let value = match *tags.get(&tag)? {
        TagValue::Float(v) => *v,
        TagValue::Int(v) => *v as f32,
        TagValue::Formula { text, .. } if text.len() <= 1024 => {
            eval_static_formula(text, rune, |index| {
                let child = script_tag(index)?;
                let bit = 1u64 << index;
                if path & bit != 0 {
                    return None;
                }
                resolve(tags, child, rune, path | bit, budget)
            })?
        }
        _ => return None,
    };
    value.is_finite().then_some(value)
}

// Require all six results for each field. Never substitute zero for a missing
// symbol, a dynamic buff, another Power's state, or a broken formula graph.
fn variants(tags: &Formulas<'_>, id: u32) -> Option<[f32; RUNES]> {
    let mut out = [0.; RUNES];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = resolve(tags, id, i as u8, 0, &Cell::new(128))?;
        if *slot < 0.0 {
            return None;
        }
    }
    Some(out)
}

pub(super) fn compile(
    power: &Power,
    class: HeroClass,
    spec: &SkillSpec,
    description: &str,
) -> [CastValues; RUNES] {
    let mut tags = Formulas::new();
    if power.version != EXPECTED_POWER_VERSION
        || power.sno_id != spec.power_sno
        || matches!(spec.effect, SkillEffect::ChannelAoe { .. })
        || power
            .general_tags
            .iter()
            .any(|t| tags.insert(t.id, &t.value).is_some())
    {
        return Default::default();
    }
    let positive = |v: &[f32; RUNES]| v.iter().any(|&x| x > 0.0);
    let cooldown = variants(&tags, COOLDOWN).filter(positive);
    // The utility group on the dual-resource class mixes pools. Until the
    // secondary pool is supported, keep it separate from primary costs.
    let primary = class != HeroClass::DemonHunter || matches!(spec.category, 9 | 10);
    let simple = !tags.contains_key(&ADDITIONAL_COST)
        || variants(&tags, ADDITIONAL_COST) == Some([0.; RUNES]);
    let cost = variants(&tags, COST)
        .filter(|values| primary && simple && (positive(values) || spec.resource_delta < 0.));
    // First-hit credit requires a real hit event. A dash reports it later,
    // while starting a projectile or hazard currently gives no such signal.
    let gain = (primary
        && simple
        && matches!(
            spec.effect,
            SkillEffect::MeleeCone { .. }
                | SkillEffect::CrowdControl { .. }
                | SkillEffect::Dash { .. }
        )
        && description.contains("{Resource Gained On First Hit}")
        && (!tags.contains_key(&COST) || variants(&tags, COST) == Some([0.; RUNES])))
    .then(|| variants(&tags, GAIN_ON_FIRST_HIT))
    .flatten()
    .filter(positive);
    std::array::from_fn(|i| CastValues {
        cost: cost.filter(|_| gain.is_none()).map(|v| v[i]),
        first_hit: gain.map(|v| v[i]),
        cooldown: cooldown.map(|v| v[i]),
    })
}

/// Count every unique active reference in the hero kits, including absent
/// Power records. These are per-field counts, not full ability coverage.
pub(super) fn coverage(ids: &BTreeSet<i32>, active: &HashMap<i32, SkillSpec>) -> [Category; 4] {
    let mut any = Category::new("active_cast_inputs");
    let mut costs = Category::new("active_cost_inputs");
    let mut gains = Category::new("active_first_hit_inputs");
    let mut cds = Category::new("active_cooldown_inputs");
    for id in ids {
        let label = || id.to_string();
        let c = active.get(id).map(|s| s.casts[0]).unwrap_or_default();
        any.add(c != CastValues::default(), label);
        costs.add(c.cost.is_some(), label);
        gains.add(c.first_hit.is_some(), label);
        cds.add(c.cooldown.is_some(), label);
    }
    [any, costs, gains, cds]
}

impl CatalogPack {
    pub(crate) fn set_cast_inputs(&mut self, table: &CastTable) {
        let mut buf = Vec::with_capacity(8 + table.len() * ROW_BYTES);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(table.len() as u32).to_le_bytes());
        for (id, variants) in table {
            buf.extend_from_slice(&id.to_le_bytes());
            for v in variants {
                for field in [v.cost, v.first_hit, v.cooldown] {
                    buf.extend_from_slice(&field.unwrap_or(-1.).to_le_bytes());
                }
            }
        }
        self.set_section(TAG_CAST, buf);
    }

    pub fn cast_inputs(&self) -> Result<CastTable, String> {
        let Some(buf) = self.section(TAG_CAST) else {
            return Ok(CastTable::new());
        };
        decode(buf).ok_or_else(|| "invalid CAST section".to_string())
    }
}

fn decode(buf: &[u8]) -> Option<CastTable> {
    let (header, rows) = buf.split_at_checked(8)?;
    let (chunks, tail) = rows.as_chunks::<ROW_BYTES>();
    if header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != chunks.len()
        || !tail.is_empty()
    {
        return None;
    }
    let mut result = CastTable::new();
    for row in chunks {
        let id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let mut fields = row[4..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b));
        let mut next = || match fields.next()? {
            -1.0 => Some(None),
            v if v.is_finite() && v >= 0. => Some(Some(v)),
            _ => None,
        };
        let mut values = [CastValues::default(); RUNES];
        let mut shape = None;
        for v in &mut values {
            *v = CastValues {
                cost: next()?,
                first_hit: next()?,
                cooldown: next()?,
            };
            let mask = (
                v.cost.is_some(),
                v.first_hit.is_some(),
                v.cooldown.is_some(),
            );
            if (mask.0 && mask.1)
                || *v == CastValues::default()
                || shape.replace(mask).is_some_and(|old| old != mask)
            {
                return None;
            }
        }
        if id <= 0 || result.insert(id, values).is_some() {
            return None;
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_formats::power::TagEntry;

    fn example(entries: &[(u32, &str)]) -> (Power, SkillSpec) {
        let spec = HeroClass::Barbarian.build_skills(&Default::default())[0].clone();
        let power = Power {
            version: EXPECTED_POWER_VERSION,
            sno_id: spec.power_sno,
            name: String::new(),
            icon_normal: -1,
            icon_mouseover: -1,
            icon_inactive: -1,
            general_tags: entries
                .iter()
                .map(|&(id, text)| TagEntry {
                    id,
                    value: TagValue::Formula {
                        text: text.to_string(),
                        bytecode_len: 0,
                    },
                })
                .collect(),
            rune_tags: Default::default(),
            extra_tag_count: 0,
        };
        (power, spec)
    }

    #[test]
    fn resolves_numbered_fields_per_rune_without_tag_order_assumptions() {
        let (p, s) = example(&[
            (0x41450, "Rune_E ? 3 : 11"),
            (COST, "Rune_A ? 0 : SF_10 * 2"),
            (0x41200, "SF_9 + 1"),
            (COOLDOWN, "MAX(0,SF_35 - 2)"),
            (0x41190, "7"),
        ]);
        let result = compile(&p, HeroClass::Barbarian, &s, "");
        assert_eq!(
            result.map(|v| v.cost.unwrap()),
            [16., 0., 16., 16., 16., 16.]
        );
        assert_eq!(
            result.map(|v| v.cooldown.unwrap()),
            [9., 9., 9., 9., 9., 1.]
        );
        assert_eq!(script_tag(63), Some(0x41730));
        assert_eq!(script_tag(u32::MAX), None);
        let mut altered = p.clone();
        altered.general_tags.reverse();
        assert_eq!(result, compile(&altered, HeroClass::Barbarian, &s, ""));
    }

    #[test]
    fn cycles_and_unresolved_dependencies_cannot_grant_a_free_cast() {
        for expr in [
            "SF_7",
            "SF_8",
            "SF_64",
            "1/0",
            "0 - 1",
            "Rune_A ? unknown : 5",
            "PowerTag.Other",
        ] {
            let (p, s) = example(&[(COST, expr), (0x41170, "SF_7"), (COOLDOWN, "15")]);
            let result = compile(&p, HeroClass::Barbarian, &s, "");
            assert!(result
                .iter()
                .all(|c| c.cooldown == Some(15.) && c.cost.is_none()));
        }
        for entries in [
            [(COST, "12"), (COST, "9")],
            [(COST, "20"), (ADDITIONAL_COST, "3")],
        ] {
            let (p, s) = example(&entries);
            assert_eq!(
                compile(&p, HeroClass::Barbarian, &s, ""),
                [CastValues::default(); RUNES]
            );
        }
    }

    #[test]
    fn require_applicable_pool_and_explicit_first_hit_semantics() {
        let (p, mut s) = example(&[(COST, "12")]);
        s.category = 11;
        assert!(compile(&p, HeroClass::DemonHunter, &s, "")[0]
            .cost
            .is_none());
        s.category = 10;
        assert_eq!(
            compile(&p, HeroClass::DemonHunter, &s, "")[0].cost,
            Some(12.)
        );
        let (p, s) = example(&[(COST, "0"), (GAIN_ON_FIRST_HIT, "6")]);
        assert_eq!(compile(&p, HeroClass::Barbarian, &s, "")[0].first_hit, None);
        assert_eq!(
            compile(
                &p,
                HeroClass::Barbarian,
                &s,
                "{Resource Gained On First Hit}"
            )[0]
            .first_hit,
            Some(6.)
        );
    }

    #[test]
    fn missing_powers_remain_in_each_field_denominator() {
        let (p, mut s) = example(&[(COST, "8")]);
        s.casts = compile(&p, HeroClass::Barbarian, &s, "");
        let ids = BTreeSet::from([s.power_sno, i32::MAX]);
        let rows = coverage(&ids, &HashMap::from([(s.power_sno, s)]));
        assert!(rows.iter().all(|r| r.total == 2));
        assert_eq!(rows.map(|r| r.supported), [1, 1, 0, 0]);
    }

    #[test]
    fn tagged_fields_preserve_absent_and_zero_and_reject_invalid_records() {
        let mut cat = CatalogPack::default();
        assert!(cat.cast_inputs().unwrap().is_empty());
        let row = [CastValues {
            cost: Some(0.),
            first_hit: None,
            cooldown: Some(1.5),
        }; RUNES];
        let table = CastTable::from([(42, row)]);
        cat.set_cast_inputs(&table);
        assert_eq!(cat.cast_inputs().unwrap(), table);
        let original = cat.section(TAG_CAST).unwrap();
        for i in 0..original.len() {
            assert!(decode(&original[..i]).is_none());
        }
        for (offset, bytes) in [
            (0, 2u32.to_le_bytes()),
            (8, 0i32.to_le_bytes()),
            (12, f32::NAN.to_le_bytes()),
            (12, (-1f32).to_le_bytes()),
            (16, 2f32.to_le_bytes()),
        ] {
            let mut invalid = original.to_vec();
            invalid[offset..offset + 4].copy_from_slice(&bytes);
            assert!(decode(&invalid).is_none());
        }
        let mut doubled = original.to_vec();
        doubled[4..8].copy_from_slice(&2u32.to_le_bytes());
        doubled.extend_from_slice(&original[8..]);
        assert!(decode(&doubled).is_none());
    }
}
