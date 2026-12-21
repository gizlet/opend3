//! Explicit weapon percentages for single-contact components. In this client
//! the link from a damage term to a numbered SF is in the formatted tooltip.
//! Treat the link as inferred, and never infer a missing rune from another one.
use super::coverage::Category;
use crate::CatalogPack;
use opend3_formats::power::{Power, EXPECTED_POWER_VERSION};
use opend3_sim::skills::{SkillSpec, WeaponHit};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const TAG_HITS: [u8; 4] = *b"WHIT";
const BYTES: usize = 10;
pub type HitTable = BTreeMap<i32, [Option<WeaponHit>; 6]>;

fn range_cap_only(action: &str) -> bool {
    let compact: String = action.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = compact.as_str();
    while let Some((_, tail)) = rest.split_once("最多") {
        let Some(after) = tail.strip_prefix("{c_green}{ScriptFormula") else {
            return false;
        };
        let Some((digits, end)) = after.split_once("}{/c_green}码内") else {
            return false;
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        rest = end;
    }
    true
}

/// A literal percentage expression, directly attached to the weapon term.
/// Other locales and more complicated expressions need their own evidence.
fn weapon_term(text: &str) -> Option<u8> {
    let (before, after) = text.split_once("武器伤害")?;
    let (prefix, green_tail) = before.rsplit_once("{c_green}[{")?;
    let sf_prefix = "Script Formula ";
    let term = (green_tail.len() > sf_prefix.len()
        && green_tail[..sf_prefix.len()].eq_ignore_ascii_case(sf_prefix))
    .then(|| &green_tail[sf_prefix.len()..])?;
    // Resource and cooldown headers, or trailing charge paragraphs, can carry
    // per-stack/per-cast text unrelated to the direct hit. Scope those checks
    // to the damage paragraph while keeping global multi-hit rejections intact.
    let action = prefix.trim_end().rsplit("\n\n").next()?;
    let after_para = after.split("\n\n").next().unwrap_or(after);
    let after_sent = after_para.split('。').next().unwrap_or(after_para);
    let ambiguous = |s: &str, markers: &[&str]| markers.iter().any(|m| s.contains(m));
    let para_per_markers = ["每次", "每层", "每点", "每消耗", "消耗所有"];
    let para_ambiguous = ambiguous(action, &para_per_markers)
        || ambiguous(after_sent, &para_per_markers)
        || (ambiguous(after_para, &para_per_markers) && ambiguous(after_para, &["伤害", "额外"]));
    if !action.ends_with("造成")
        || after.contains("武器伤害")
        || text.contains(char::REPLACEMENT_CHARACTER)
        || ambiguous(
            text,
            &[
                "引导", "每秒", "总计", "总共", "一共", "格挡几率", "连续", "第三", "分裂",
                "重复", "连击", "多次", "逐渐", "额外造成", "弹跳",
            ],
        )
        || para_ambiguous
        || ambiguous(after, &["伤害提高", "伤害增加", "伤害都会"])
        || ambiguous(
            action,
            &[
                "秒", "持续", "延时", "期间", "每", "多段", "一串", "一簇", "两把", "道道",
                "围绕", "死亡", "被消灭", "几率", "陷阱", "着地时", "四面八方", "震荡", "振荡",
                "电击附近", "旋转前进", "发射", "触发", "如果", "额外", "再次", "反复",
            ],
        )
        || (action.contains("最多") && !range_cap_only(action))
        // Counted volleys and multiple entities may each be assigned a
        // fraction of a displayed total. Only admit single-entity summons.
        || (action.contains('股') && !action.contains("一股"))
        || (action.contains("召唤")
            && !ambiguous(action, &["召唤一把", "召唤一根", "召唤骨魂", "召唤碎矛"]))
    {
        return None;
    }
    let (token, tail) = term.split_once('}')?;
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index = token.parse::<u8>().ok()?;
    let suffix = tail
        .trim_start()
        .strip_prefix('*')?
        .trim_start()
        .strip_prefix("100]%")?;
    let end = suffix
        .strip_prefix("{/c_green}")
        .or_else(|| suffix.strip_prefix("{/c}"))?;
    (index < 64 && matches!(end.trim(), "" | "的")).then_some(index)
}

pub(super) fn compile(
    power: &Power,
    spec: &SkillSpec,
    name: &str,
    description: &str,
    attributes: &HashMap<String, String>,
) -> [Option<WeaponHit>; 6] {
    if !spec.effect.single_hit()
        || power.version != EXPECTED_POWER_VERSION
        || power.sno_id != spec.power_sno
        || power.sno_id <= 0
    {
        return [None; 6];
    }
    let key = name.to_ascii_lowercase();
    let mut texts = [description; 6];
    for (slot, letter) in texts[1..].iter_mut().zip('a'..='e') {
        *slot = attributes
            .get(&format!("combined_rune_{letter}#{key}"))
            .map_or("", String::as_str);
    }
    // Some channelled powers only label the channel in a combined rune.
    if texts.iter().any(|s| s.contains("引导")) {
        return [None; 6];
    }
    std::array::from_fn(|i| {
        let formula = weapon_term(texts[i])?;
        let coefficient = super::casts::script_value(power, formula, i as u8)?;
        let hit = WeaponHit {
            formula,
            coefficient,
        };
        hit.valid().then_some(hit)
    })
}

pub(super) fn coverage(
    ids: &BTreeSet<i32>,
    skills: &HashMap<i32, SkillSpec>,
) -> (HitTable, Category) {
    let mut hits = HitTable::new();
    let mut c = Category::new("single_hit_coefficients");
    for &id in ids {
        let row = skills.get(&id).map_or([None; 6], |s| s.hits);
        for (i, hit) in row.iter().enumerate() {
            c.add(hit.is_some(), || format!("{id} variant {i}"));
        }
        if row.iter().any(Option::is_some) {
            hits.insert(id, row);
        }
    }
    (hits, c)
}

impl CatalogPack {
    pub(crate) fn set_weapon_hits(&mut self, hits: &HitTable) {
        let count = hits.values().flatten().flatten().count();
        let mut buf = Vec::with_capacity(8 + count * BYTES);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(count as u32).to_le_bytes());
        for (id, row) in hits {
            for (rune, hit) in row.iter().enumerate() {
                if let Some(hit) = hit {
                    buf.extend_from_slice(&id.to_le_bytes());
                    buf.push(rune as u8);
                    buf.push(hit.formula);
                    buf.extend_from_slice(&hit.coefficient.to_le_bytes());
                }
            }
        }
        self.set_section(TAG_HITS, buf);
    }

    pub fn weapon_hits(&self) -> Result<HitTable, String> {
        let Some(buf) = self.section(TAG_HITS) else {
            return Ok(HitTable::new());
        };
        decode(buf).ok_or_else(|| "invalid WHIT section".into())
    }
}

fn decode(bytes: &[u8]) -> Option<HitTable> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<BYTES>();
    if header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != rows.len()
        || !tail.is_empty()
    {
        return None;
    }
    let mut table = HitTable::new();
    for row in rows {
        let id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let hit = WeaponHit {
            formula: row[5],
            coefficient: f32::from_le_bytes(row[6..].try_into().ok()?),
        };
        if id <= 0
            || !hit.valid()
            || table
                .entry(id)
                .or_default()
                .get_mut(row[4] as usize)?
                .replace(hit)
                .is_some()
        {
            return None;
        }
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_percentage_needs_one_damage_term_and_no_repeat_or_time_unit() {
        let text = "造成 {c_green}[{Script Formula 13} * 100]%{/c_green} 的武器伤害";
        assert_eq!(weapon_term(text), Some(13));
        assert_eq!(weapon_term(&text.replace("{/c_green}", "{/c}")), Some(13));
        for bad in [
            text.repeat(2),
            text.replace("造成", "增加"),
            text.replace("13", "64"),
            text.replace("13", "-1"),
            text.replace("100", "1000"),
            text.replace(" * 100", "*2*100"),
            format!("3 秒内{text}"),
            format!("每秒{text}"),
            format!("3 秒内对目标{text}"),
            format!("多段攻击，每发{text}"),
            format!("目标被消灭时{text}"),
            format!("如果暴击则{text}"),
            format!("{text}并分裂"),
            format!("{text}并额外造成伤害"),
            format!("{text}加上格挡几率"),
            text.replace("武器伤害", "资源消耗"),
        ] {
            assert_eq!(weapon_term(&bad), None, "{bad}");
        }
    }

    #[test]
    fn link_only_matching_powers_and_independently_described_variants() {
        use opend3_formats::power::{TagEntry, TagValue};
        use opend3_sim::skills::HeroClass;
        let spec = HeroClass::Barbarian.build_skills(&Default::default())[0].clone();
        let mut power = Power {
            sno_id: spec.power_sno,
            version: EXPECTED_POWER_VERSION,
            name: String::new(),
            secondary_resource: None,
            icon_normal: -1,
            icon_mouseover: -1,
            icon_inactive: -1,
            general_tags: vec![TagEntry {
                id: 0x41230,
                value: TagValue::Float(2.25),
            }],
            rune_tags: Default::default(),
            extra_tag_count: 0,
        };
        let text = "造成 {c_green}[{Script Formula 13}*100]%{/c} 的武器伤害";
        let mut attrs = HashMap::from([("combined_rune_b#example".into(), text.into())]);
        let hit = Some(WeaponHit {
            formula: 13,
            coefficient: 2.25,
        });
        let run = |p: &Power, a: &HashMap<String, String>| compile(p, &spec, "Example", text, a);
        assert_eq!(run(&power, &attrs), [hit, None, hit, None, None, None]);
        power.version += 1;
        assert_eq!(run(&power, &attrs), [None; 6]);
        power.version = EXPECTED_POWER_VERSION;
        power.sno_id += 1;
        assert_eq!(run(&power, &attrs), [None; 6]);
        power.sno_id = spec.power_sno;
        attrs.insert("combined_rune_e#example".into(), "引导".into());
        assert_eq!(run(&power, &attrs), [None; 6]);
    }

    #[test]
    fn sparse_variants_are_not_copied_and_duplicate_or_invalid_fields_fail() {
        let mut c = CatalogPack::default();
        assert!(c.weapon_hits().unwrap().is_empty());
        let mut row = [None; 6];
        row[4] = Some(WeaponHit {
            formula: 34,
            coefficient: 9.25,
        });
        let table = HitTable::from([(82, row)]);
        c.set_weapon_hits(&table);
        assert_eq!(c.weapon_hits().unwrap(), table);
        let raw = c.section(TAG_HITS).unwrap();
        for i in 0..raw.len() {
            assert!(decode(&raw[..i]).is_none());
        }
        let mut duplicate = raw.to_vec();
        duplicate[4] = 2;
        duplicate.extend_from_slice(&raw[8..]);
        assert!(decode(&duplicate).is_none());
        for (offset, v) in [(0, 2), (4, 0), (8, 0), (12, 6), (13, 64)] {
            let mut bad = raw.to_vec();
            bad[offset] = v;
            assert!(decode(&bad).is_none());
        }
        for val in [f32::NAN, 0., f32::INFINITY, 200.] {
            let mut bad = raw.to_vec();
            bad[14..].copy_from_slice(&val.to_le_bytes());
            assert!(decode(&bad).is_none());
        }
        let mut high = raw.to_vec();
        high[14..].copy_from_slice(&120.0f32.to_le_bytes());
        assert_eq!(decode(&high).unwrap()[&82][4].unwrap().coefficient, 120.);
    }

    #[test]
    fn header_charge_and_range_cap_clauses_do_not_hide_direct_hits() {
        let charge_header = "{c_gold}冷却时间：{/c_gold}每层充能 12 秒\n\n对敌人造成 {c_green}[{Script Formula 6}*100]%{/c_green} 的武器伤害。";
        assert_eq!(weapon_term(charge_header), Some(6));
        let range_cap = "对位于前方最多 {c_green}{Script Formula 14}{/c_green} 码内的敌人造成 {c_green}[{Script Formula 13}*100]%{/c_green} 的武器伤害。";
        assert_eq!(weapon_term(range_cap), Some(13));
        let frenzy_base = "奋力挥击造成 {c_green}[{Script Formula 14}*100]%{/c_green} 的武器伤害。每次挥击可使攻击速度提高 15%。";
        assert_eq!(weapon_term(frenzy_base), Some(14));
        let frenzy_stack_dmg = "奋力挥击造成 {c_green}[{Script Formula 14}*100]%{/c_green} 的武器伤害。每次狂乱效果可使造成的伤害提高 2.5%。";
        assert_eq!(weapon_term(frenzy_stack_dmg), None);
        let bounce = "掷出一个头骨，对敌人造成 {c_green}[{Script Formula 19} * 100]%{/c_green} 的武器伤害，最多可额外弹跳 2 次。";
        assert_eq!(weapon_term(bounce), None);
    }
}
