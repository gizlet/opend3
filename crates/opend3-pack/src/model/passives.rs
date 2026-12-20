//! Link the exact passive name in a grant to the hero kit, then resolve only
//! complete, recognized stat templates. Never treat a general item proc as a grant.
use super::{casts, coverage::Category};
use crate::CatalogPack;
use opend3_formats::{
    casc::CascArchive,
    gamebalance::AffixRow,
    power::{Power, EXPECTED_POWER_VERSION},
    stringlist::{StringList, EXPECTED_STRINGLIST_VERSION},
    SnoGroup,
};
use opend3_sim::{
    passives::{Kind, Rule},
    skills::HeroClass,
};
use std::collections::{BTreeMap, HashMap, HashSet};

const TAG: [u8; 4] = *b"PSKL";
const STRIDE: usize = 18;
pub type Rules = BTreeMap<i32, Rule>;

fn source_power(arc: &CascArchive, id: i32) -> Option<Power> {
    if id <= 0 || arc.toc_entry(id)?.group != SnoGroup::Power as i32 {
        return None;
    }
    let p = Power::parse(&arc.read_sno_base(id).ok()?).ok()?;
    (p.sno_id == id && p.version == EXPECTED_POWER_VERSION).then_some(p)
}

// Require the entire template, including units and secondary clauses. Formula
// indices come from each term. The same text may refer to different slots.
fn rule(text: &str, class: HeroClass, lookup: impl Fn(u8) -> Option<f32>) -> Option<Rule> {
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = normalized.as_str();
    let mut shape = String::new();
    let mut params = Vec::new();
    while let Some((before, tail)) = rest.split_once("{c_green}") {
        if params.len() >= 2 || before.contains(['@', '%']) {
            return None;
        }
        shape.push_str(before);
        let (term, next) = tail.split_once("{/c_green}")?;
        let (field, unit) = if let Some(raw) = term
            .strip_prefix('[')
            .and_then(|t| t.strip_suffix("*100]%"))
        {
            (raw, '%')
        } else {
            (term, '@')
        };
        let number = field.strip_prefix("{ScriptFormula")?.strip_suffix('}')?;
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let index = number.parse::<u8>().ok().filter(|i| *i < 64)?;
        params.push(lookup(index)?);
        shape.push(unit);
        rest = next;
    }
    if rest.contains(['@', '%']) {
        return None;
    }
    shape.push_str(rest);
    let (kind, value, secondary) = match (shape.as_str(), params.as_slice()) {
        ("使受到的伤害降低%。", &[v]) => (Kind::Reduction, v, 0.),
        ("使所有冷却时间缩短%。", &[v]) => (Kind::Cooldown, v, 0.),
        ("受到的所有非物理伤害降低%。", &[v]) => (Kind::NonPhysical, v, 0.),
        ("你的荆棘伤害提高%。", &[v]) => (Kind::Thorns, v, 0.),
        ("护甲值提高%。棘刺伤害提高%。", &[v, s]) => (Kind::ArmorThorns, v, s),
        ("你的最大精魂值提高@点。", &[v]) => (Kind::MaxEssence, v, 0.),
        ("你的怒气不再衰减。相反，你每@秒获得@点怒气。", &[s, v]) => {
            (Kind::FuryRegen, v, s)
        }
        ("格挡一次攻击生成@点愤怒值。", &[v]) => (Kind::WrathOnBlock, v, 0.),
        ("对@码内的敌人造成额外%的伤害。", &[s, v]) => (Kind::Close, v, s),
        ("你对@码开外的敌人造成的伤害额外提高%。", &[s, v]) => {
            (Kind::Distant, v, s)
        }
        ("对生命值低于%的敌人造成额外%的伤害。", &[s, v]) => (Kind::Wounded, v, s),
        ("你对生命值高于%的敌人造成%的额外伤害。", &[s, v]) => {
            (Kind::Healthy, v, s)
        }
        ("当目标周围@码范围内没有其他敌人时，对其造成暴击的几率提高%。", &[s, v]) => {
            (Kind::IsolatedCrit, v, s)
        }
        _ => return None,
    };
    let result = Rule {
        class,
        kind,
        value,
        secondary,
        grant: None,
    };
    result.valid().then_some(result)
}

fn grant_target<'a>(
    text: &str,
    names: &'a HashMap<String, Option<(i32, HeroClass)>>,
) -> Option<&'a (i32, HeroClass)> {
    let name = text
        .trim()
        .strip_prefix("获得")?
        .strip_suffix("被动技能。")?;
    names.get(name)?.as_ref()
}

fn grant_texts(arc: &CascArchive) -> Option<HashMap<String, String>> {
    let id = arc.find_sno(SnoGroup::StringList as i32, "ItemPassivePowerDescriptions")?;
    let list = StringList::parse(&arc.read_sno(id).ok()?).ok()?;
    if list.sno_id != id || list.version != EXPECTED_STRINGLIST_VERSION {
        return None;
    }
    let mut result = HashMap::new();
    for e in list.entries {
        result
            .entry(e.key.to_ascii_lowercase())
            .and_modify(String::clear)
            .or_insert(e.value);
    }
    Some(result)
}

#[derive(Default)]
pub(super) struct Compiled {
    pub rules: Rules,
    // Affix hash to the granting ItemPassive SNO. The original parameter is
    // retained in the save. The catalog resolves it to the current skill.
    pub affixes: HashMap<i32, i32>,
}

pub(super) fn compile(
    arc: &CascArchive,
    heroes: &BTreeMap<i32, Option<HeroClass>>,
    text: &HashMap<String, String>,
    affixes: &[AffixRow],
) -> (Compiled, [Category; 2]) {
    let mut numeric = Category::new("passive_rule_inputs");
    let mut links = Category::new("item_grant_links");
    let mut out = Compiled::default();
    let mut names = HashMap::new();
    let supported_locale = arc
        .active_locale()
        .is_some_and(|s| s.eq_ignore_ascii_case("zhCN"));
    for (&id, &cls) in heroes {
        let value = (|| {
            let class = cls?;
            let power = source_power(arc, id)?;
            let key = arc.sno_name(id)?.to_ascii_lowercase();
            if let Some(name) = text.get(&format!("{key}_name")) {
                names
                    .entry(name.clone())
                    .and_modify(|v| *v = None)
                    .or_insert(Some((id, class)));
            }
            if !supported_locale {
                return None;
            }
            rule(text.get(&format!("{key}_var_stats"))?, class, |index| {
                let value = casts::script_value(&power, index, 0)?;
                (1..=5)
                    .all(|r| casts::script_value(&power, index, r) == Some(value))
                    .then_some(value)
            })
        })();
        numeric.add(value.is_some(), || id.to_string());
        if let Some(v) = value {
            out.rules.insert(id, v);
        }
    }
    let descriptions = if supported_locale {
        grant_texts(arc).unwrap_or_default()
    } else {
        HashMap::new()
    };
    let mut targets: BTreeMap<i32, HashSet<i32>> = BTreeMap::new();
    let mut pending = Vec::new();
    for a in affixes {
        let [spec] = a.specs.as_slice() else { continue };
        if spec.attribute != 1293
            || spec.range != Some((1., 1.))
            || matches!(a.group, -1 | 0)
            || a.item_types.is_empty()
        {
            continue;
        }
        let Some(key) = arc.sno_name(spec.param) else {
            continue;
        };
        let Some(desc) = descriptions.get(&key.to_ascii_lowercase()) else {
            continue;
        };
        if !desc.trim().starts_with("获得") || !desc.trim().ends_with("被动技能。") {
            continue;
        }
        let valid = grant_target(desc, &names).filter(|(_, class)| {
            a.name
                .split('_')
                .any(|s| s.eq_ignore_ascii_case(class.id()))
                && source_power(arc, spec.param).is_some()
        });
        links.add(valid.is_some(), || {
            format!("{} power {}", a.hash, spec.param)
        });
        if let Some(&(id, _)) = valid {
            targets.entry(id).or_default().insert(spec.param);
            pending.push((a.hash, id, spec.param));
        }
    }
    for (hash, id, grant) in pending {
        if let Some(r) = out.rules.get_mut(&id).filter(|_| targets[&id].len() == 1) {
            r.grant = Some(grant);
            out.affixes.insert(hash, grant);
        }
    }
    (out, [numeric, links])
}

impl CatalogPack {
    pub(crate) fn set_passive_rules(&mut self, rules: &Rules) {
        let mut bytes = Vec::with_capacity(8 + rules.len() * STRIDE);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(rules.len() as u32).to_le_bytes());
        for (id, r) in rules {
            bytes.extend_from_slice(&id.to_le_bytes());
            bytes.push(r.class as u8);
            bytes.push(r.kind as u8);
            bytes.extend_from_slice(&r.value.to_le_bytes());
            bytes.extend_from_slice(&r.secondary.to_le_bytes());
            bytes.extend_from_slice(&r.grant.unwrap_or(-1).to_le_bytes());
        }
        self.set_section(TAG, bytes);
    }
    pub fn passive_rules(&self) -> Result<Rules, String> {
        let Some(b) = self.section(TAG) else {
            return Ok(Rules::new());
        };
        decode(b).ok_or_else(|| "invalid PSKL section".into())
    }
}
fn decode(bytes: &[u8]) -> Option<Rules> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<STRIDE>();
    if !tail.is_empty()
        || header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != rows.len()
    {
        return None;
    }
    let mut ids = HashSet::new();
    let mut grants = HashSet::new();
    let mut out = Rules::new();
    for row in rows {
        let id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let src = i32::from_le_bytes(row[14..].try_into().ok()?);
        let r = Rule {
            class: *HeroClass::ALL.get(row[4] as usize)?,
            kind: *Kind::ALL.get(row[5] as usize)?,
            value: f32::from_le_bytes(row[6..10].try_into().ok()?),
            secondary: f32::from_le_bytes(row[10..14].try_into().ok()?),
            grant: (src != -1).then_some(src),
        };
        if !r.valid() || id <= 0 || !ids.insert(id) || (src != -1 && !grants.insert(src)) {
            return None;
        }
        out.insert(id, r);
    }
    ids.is_disjoint(&grants).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_passive_names_exclude_substrings_and_ambiguous_keys() {
        let names = HashMap::from([
            ("专注".into(), Some((100, HeroClass::Wizard))),
            ("专注之力".into(), Some((112, HeroClass::Monk))),
            ("冲锋".into(), None),
        ]);
        assert_eq!(
            grant_target("获得专注之力被动技能。", &names),
            Some(&(112, HeroClass::Monk))
        );
        for t in [
            "获得冲锋被动技能。",
            "有几率获得专注被动技能。",
            "获得专注被动技能。持续 5 秒。",
        ] {
            assert!(grant_target(t, &names).is_none());
        }
    }
    #[test]
    fn distance_and_percent_are_independent_references() {
        let t="对 {c_green}{Script Formula 7}{/c_green} 码内的敌人造成额外 {c_green}[{Script Formula 3} * 100]%{/c_green} 的伤害。";
        let parse = |s: &str| {
            rule(s, HeroClass::Wizard, |i| match i {
                7 => Some(15.),
                3 => Some(0.3),
                _ => None,
            })
        };
        let r = parse(t).unwrap();
        assert_eq!((r.kind, r.value, r.secondary), (Kind::Close, 0.3, 15.));
        for bad in [
            t.replace("7", "1"),
            t.replace("100", "10"),
            t.replace("码", "秒"),
            format!("{t}持续。"),
            t.replace("{Script Formula 7}", "15"),
        ] {
            assert!(parse(&bad).is_none());
        }
    }
    #[test]
    fn rule_rows_are_complete_unique_and_typed() {
        let mut c = CatalogPack::default();
        assert!(c.passive_rules().unwrap().is_empty());
        let r = Rule {
            class: HeroClass::Crusader,
            kind: Kind::WrathOnBlock,
            value: 6.,
            secondary: 0.,
            grant: Some(23),
        };
        let rows = Rules::from([(5, r), (8, Rule { grant: None, ..r })]);
        c.set_passive_rules(&rows);
        assert_eq!(c.passive_rules().unwrap(), rows);
        let b = c.section(TAG).unwrap();
        for i in 0..b.len() {
            assert!(decode(&b[..i]).is_none());
        }
        for (i, v) in [(0, 2), (8, 0), (12, 8), (12, 0), (13, 80), (26, 5)] {
            let mut x = b.to_vec();
            x[i] = v;
            assert!(decode(&x).is_none());
        }
        for id in [0, 5, 23, -2] {
            let mut x = b.to_vec();
            x[40..].copy_from_slice(&i32::to_le_bytes(id));
            assert!(decode(&x).is_none());
        }
    }
}
