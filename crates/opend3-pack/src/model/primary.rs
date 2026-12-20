//! Resource generation on primary attacks. Infer the group from the unique
//! starter in a typed kit. Cross-check every member with the resource header
//! and cost before granting a passive that applies to this entire group.
use super::{casts, coverage::Category};
use crate::CatalogPack;
use opend3_formats::{
    casc::CascArchive,
    power::{Power, TagValue},
    skillkit::{SkillKit, EXPECTED_SKILLKIT_VERSION},
    stringlist::{StringList, EXPECTED_STRINGLIST_VERSION},
    SnoGroup,
};
use opend3_sim::skills::{HeroClass, PrimaryGain, SkillEffect, SkillSpec};
use std::collections::{BTreeMap, HashMap, HashSet};

const TAG: [u8; 4] = *b"PGEN";
const ROW: usize = 36;
#[derive(Clone, Debug, PartialEq)]
pub struct Generator {
    pub class: HeroClass,
    pub group: i32,
    /// Six low bits. Inherited values require an independent rune note
    /// that does not mention a resource change and no combined text key.
    pub inherited: u8,
    pub gains: [PrimaryGain; 6],
}
pub type Table = BTreeMap<i32, Generator>;

fn supported(class: HeroClass) -> bool {
    matches!(class, HeroClass::DemonHunter | HeroClass::Crusader)
}

impl Generator {
    pub fn compatible(&self, class: HeroClass, skill: &SkillSpec) -> bool {
        self.class == class
            && supported(class)
            && skill.category == self.group
            && skill.resource_per_sec == 0.
            && skill
                .casts
                .iter()
                .all(|v| v.cost.is_none_or(|n| n == 0.) && v.first_hit.is_none())
            && (matches!(skill.effect, SkillEffect::Projectile { .. })
                || (class == HeroClass::Crusader
                    && self.gains[0].on_hit
                    && matches!(skill.effect, SkillEffect::MeleeCone { .. })))
    }
}

/// Keep tombstones for empty and duplicate entries: only a genuinely absent
/// combined description allows an independent, unmodified rune note.
#[derive(Default)]
pub(super) struct RuneNotes(HashMap<String, Option<String>>);
impl RuneNotes {
    pub fn load(arc: &CascArchive) -> Option<Self> {
        let id = arc.find_sno(SnoGroup::StringList as i32, "AttributeDescriptions")?;
        let list = StringList::parse(&arc.read_sno(id).ok()?).ok()?;
        if list.version != EXPECTED_STRINGLIST_VERSION || list.sno_id != id {
            return None;
        }
        let mut notes = Self::default();
        for e in list.entries {
            let key = e.key.to_ascii_lowercase();
            if key.starts_with("rune_") || key.starts_with("combined_rune_") {
                let valid =
                    !e.value.trim().is_empty() && !e.value.contains(char::REPLACEMENT_CHARACTER);
                notes
                    .0
                    .entry(key)
                    .and_modify(|n| *n = None)
                    .or_insert_with(|| valid.then_some(e.value));
            }
        }
        Some(notes)
    }
    fn term<'a>(&'a self, base: &'a str, key: &str, rune: u8) -> Option<(&'a str, bool)> {
        if rune == 0 {
            return Some((base, false));
        }
        if rune > 5 {
            return None;
        }
        let letter = char::from(b'a' + rune - 1);
        let suffix = format!("rune_{letter}#{key}");
        if let Some(desc) = self.0.get(&format!("combined_{suffix}")) {
            return Some((desc.as_deref()?, false));
        }
        let note = self.0.get(&suffix)?.as_deref()?;
        (![
            "生成", "返还", "消耗", "资源", "憎恨", "愤怒", "戒律", "圣怒", "Resource",
        ]
        .iter()
        .any(|s| note.contains(s)))
        .then_some((base, true))
    }
}

fn formula(text: &str) -> Option<u8> {
    let digits = text.strip_prefix("{ScriptFormula")?.strip_suffix('}')?;
    if digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n| n < 64)
}

/// Never scan the whole description for an amount. Later clauses may
/// grant another resource on a proc or charge for a secondary effect.
fn amount(text: &str, class: HeroClass, eval: impl Fn(u8) -> Option<f32>) -> Option<f32> {
    let unit = match class {
        HeroClass::DemonHunter => "点憎恨值",
        HeroClass::Crusader => "点愤怒值",
        _ => return None,
    };
    let header: String = text
        .trim()
        .lines()
        .next()?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let tail = header.strip_prefix("{c_gold}生成：")?;
    let expr = tail
        .strip_prefix("{/c_gold}")
        .or_else(|| tail.strip_prefix("{/c}"))?
        .strip_prefix("{c_green}")?
        .strip_suffix(unit)?;
    let term = expr
        .strip_suffix("{/c_green}")
        .or_else(|| expr.strip_suffix("{/c}"))?;
    if let Some(sum) = term.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let (a, b) = sum.split_once('+')?;
        let (a, b) = (formula(a)?, formula(b)?);
        let (left, right) = (eval(a)?, eval(b)?);
        return (a != b && left > 0. && right >= 0.).then_some(left + right);
    }
    eval(formula(term)?)
}

#[derive(Default)]
pub(super) struct Candidates {
    // An ambiguous or incomplete class must never unlock its equipment grants.
    groups: BTreeMap<u8, Option<(i32, Vec<i32>)>>,
}
impl Candidates {
    pub fn observe(&mut self, class: HeroClass, kit: &SkillKit, expected: i32) {
        if !supported(class) {
            return;
        }
        let group = (|| {
            if kit.version != EXPECTED_SKILLKIT_VERSION || kit.sno_id != expected {
                return None;
            }
            let mut starters = kit.actives.iter().filter(|a| a.unlock_level == 1);
            let group = starters.next()?.skill_group;
            if group < 0 || starters.next().is_some() {
                return None;
            }
            let mut ids = vec![];
            for row in kit.actives.iter().filter(|a| a.skill_group == group) {
                if row.category != group || row.unlock_level <= 0 || ids.contains(&row.power_sno) {
                    return None;
                }
                ids.push(row.power_sno);
            }
            (ids.len() > 1).then_some((group, ids))
        })();
        self.groups
            .entry(class as u8)
            .and_modify(|g| *g = None)
            .or_insert(group);
    }

    pub fn compile(
        self,
        arc: &CascArchive,
        skills: &HashMap<i32, SkillSpec>,
        descriptions: &HashMap<String, String>,
    ) -> (Table, [Category; 2], HashSet<HeroClass>) {
        let notes = arc
            .active_locale()
            .filter(|s| s.eq_ignore_ascii_case("zhCN"))
            .and_then(|_| RuneNotes::load(arc));
        let mut table = Table::new();
        let mut complete = HashSet::new();
        let mut identified = Category::new("primary_generation_kits");
        let mut direct = Category::new("primary_generation_headers");
        for class in HeroClass::ALL.into_iter().filter(|c| supported(*c)) {
            let members = self.groups.get(&(class as u8)).and_then(Option::as_ref);
            let mut all = members.is_some();
            let mut kit = Table::new();
            if let Some((group, ids)) = members {
                for &id in ids {
                    let generator = (|| {
                        let sk = skills.get(&id)?;
                        let power = Power::parse(&arc.read_sno_base(id).ok()?).ok()?;
                        if power.sno_id != id || arc.toc_entry(id)?.group != SnoGroup::Power as i32
                        {
                            return None;
                        }
                        let key = arc.sno_name(id)?.to_ascii_lowercase();
                        let base = descriptions.get(&format!("{key}_desc"))?;
                        let row = compile_one(&power, class, *group, &key, base, notes.as_ref()?)?;
                        row.compatible(class, sk).then_some(row)
                    })();
                    for rune in 0..6 {
                        let explicit = generator
                            .as_ref()
                            .is_some_and(|g| g.inherited & (1 << rune) == 0);
                        direct.add(explicit, || {
                            format!(
                                "{id} variant {rune} {}",
                                if generator.is_some() {
                                    "inferred from base"
                                } else {
                                    "unresolved"
                                }
                            )
                        });
                    }
                    if let Some(row) = generator {
                        kit.insert(id, row);
                    } else {
                        all = false;
                    }
                }
            }
            identified.add(all, || class.id().to_owned());
            if all {
                complete.insert(class);
                table.extend(kit);
            }
        }
        (table, [identified, direct], complete)
    }
}

fn compile_one(
    power: &Power,
    class: HeroClass,
    group: i32,
    key: &str,
    base: &str,
    notes: &RuneNotes,
) -> Option<Generator> {
    let hit = casts::generator_inputs(power)?;
    let flag = power
        .general_tags
        .iter()
        .find(|t| t.id == 0x50097)
        .map(|t| &t.value);
    if (class == HeroClass::DemonHunter && (flag.is_none() || hit.is_some()))
        || flag.is_some_and(|v| *v != TagValue::Int(1))
    {
        return None;
    }
    let mut gen = Generator {
        class,
        group,
        inherited: 0,
        gains: [PrimaryGain {
            amount: 0.,
            on_hit: hit.is_some(),
        }; 6],
    };
    for (i, g) in gen.gains.iter_mut().enumerate() {
        let (desc, inherited) = notes.term(base, key, i as u8)?;
        let value = amount(desc, class, |index| {
            casts::script_value(power, index, i as u8)
        })?;
        if inherited {
            gen.inherited |= 1 << i;
        }
        g.amount = value;
        if !g.valid() || hit.is_some_and(|h| h[i] != value) {
            return None;
        }
    }
    Some(gen)
}

impl CatalogPack {
    pub(crate) fn set_primary_gains(&mut self, table: &Table) {
        let mut buf = Vec::with_capacity(8 + table.len() * ROW);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(table.len() as u32).to_le_bytes());
        for (id, g) in table {
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&g.group.to_le_bytes());
            buf.extend_from_slice(&[g.class as u8, g.gains[0].on_hit as u8, g.inherited, 0]);
            for v in g.gains {
                buf.extend_from_slice(&v.amount.to_le_bytes());
            }
        }
        self.set_section(TAG, buf);
    }
    pub fn primary_gains(&self) -> Result<Table, String> {
        let Some(b) = self.section(TAG) else {
            return Ok(Table::new());
        };
        decode(b).ok_or_else(|| "invalid PGEN section".into())
    }
}
fn decode(b: &[u8]) -> Option<Table> {
    let (head, body) = b.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<ROW>();
    if !tail.is_empty()
        || head[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(head[4..].try_into().ok()?) as usize != rows.len()
    {
        return None;
    }
    let mut table = Table::new();
    let mut groups = HashMap::new();
    for row in rows {
        let id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let group = i32::from_le_bytes(row[4..8].try_into().ok()?);
        let class = *HeroClass::ALL.get(row[8] as usize)?;
        let inherited = row[10];
        if id <= 0
            || group < 0
            || !supported(class)
            || row[9] > 1
            || (class == HeroClass::DemonHunter && row[9] != 0)
            || inherited & !0x3e != 0
            || row[11] != 0
            || groups.insert(class, group).is_some_and(|n| n != group)
        {
            return None;
        }
        let mut gains = [PrimaryGain {
            amount: 0.,
            on_hit: row[9] == 1,
        }; 6];
        for (slot, src) in gains.iter_mut().zip(row[12..].as_chunks::<4>().0) {
            slot.amount = f32::from_le_bytes(*src);
            if !slot.valid() {
                return None;
            }
        }
        if table
            .insert(
                id,
                Generator {
                    class,
                    group,
                    inherited,
                    gains,
                },
            )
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
    use opend3_formats::{
        power::{TagEntry, EXPECTED_POWER_VERSION},
        skillkit::ActiveSkillRow,
    };
    #[test]
    fn unique_starter_group_is_not_the_resource_selector() {
        let row = |id, group, level| ActiveSkillRow {
            power_sno: id,
            category: 6,
            skill_group: group,
            unlock_level: level,
        };
        let kit = SkillKit {
            version: EXPECTED_SKILLKIT_VERSION,
            sno_id: 74,
            passives: vec![],
            actives: vec![row(19, 6, 4), row(20, 7, 3), row(24, 6, 1)],
        };
        let inspect = |k: &SkillKit| {
            let mut pool = Candidates::default();
            pool.observe(HeroClass::Crusader, k, 74);
            pool.groups.remove(&(HeroClass::Crusader as u8)).flatten()
        };
        assert_eq!(inspect(&kit), Some((6, vec![19, 24])));
        let mut bad = kit.clone();
        bad.actives[0].unlock_level = 1;
        assert!(inspect(&bad).is_none());
        bad = kit.clone();
        bad.actives[0].category = 9;
        assert!(inspect(&bad).is_none());
        bad = kit.clone();
        bad.version += 1;
        assert!(inspect(&bad).is_none());
        let mut pool = Candidates::default();
        pool.observe(HeroClass::Crusader, &kit, 74);
        pool.observe(HeroClass::Crusader, &kit, 74);
        assert!(pool.groups[&(HeroClass::Crusader as u8)].is_none());
    }
    fn header(term: &str) -> String {
        format!("{{c_gold}}生成：{{/c}} {{c_green}}{term}{{/c_green}} 点憎恨值\n\n额外条款")
    }
    #[test]
    fn gain_uses_the_whole_first_line_and_valid_addends() {
        let parse = |t: &str| {
            amount(t, HeroClass::DemonHunter, |i| match i {
                2 => Some(4.),
                7 => Some(3.),
                _ => None,
            })
        };
        let raw = header("[{Script Formula 2}+{Script Formula 7}]");
        assert_eq!(parse(&raw), Some(7.));
        assert_eq!(parse(&header("{Script Formula 2}")), Some(4.));
        for bad in [
            raw.replace("生成", "消耗"),
            raw.replace("憎恨值", "愤怒值"),
            raw.replace("憎恨值", "憎恨值（每个敌人）"),
            raw.replace('7', "2"),
            raw.replace('7', "9"),
            raw.replace('+', "-"),
            format!("触发时\n{raw}"),
            raw.replace('2', "64"),
        ] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
    }
    #[test]
    fn missing_rune_must_have_a_separate_unambiguous_note() {
        let mut notes = RuneNotes::default();
        let k = "rune_b#sample".to_owned();
        assert_eq!(notes.term("base", "sample", 2), None);
        notes.0.insert(k.clone(), Some("改变攻击范围".into()));
        assert_eq!(notes.term("base", "sample", 2), Some(("base", true)));
        notes.0.insert(format!("combined_{k}"), None);
        assert_eq!(notes.term("base", "sample", 2), None);
        notes.0.remove(&format!("combined_{k}"));
        notes.0.insert(k, Some("额外生成".into()));
        assert_eq!(notes.term("base", "sample", 2), None);
    }
    #[test]
    fn generator_is_static_free_and_agrees_with_first_contact() {
        let tag = |id, value| TagEntry {
            id,
            value: TagValue::Int(value),
        };
        let mut power = Power {
            version: EXPECTED_POWER_VERSION,
            sno_id: 21,
            name: String::new(),
            icon_normal: -1,
            icon_mouseover: -1,
            icon_inactive: -1,
            secondary_resource: Some(false),
            general_tags: vec![tag(0x50790, 0), tag(0x41120, 4), tag(0x5079b, 4)],
            rune_tags: Default::default(),
            extra_tag_count: 0,
        };
        let base = header("{Script Formula 2}").replace("憎恨值", "愤怒值");
        let notes = RuneNotes(
            ('a'..='e')
                .map(|letter| (format!("combined_rune_{letter}#sample"), Some(base.clone())))
                .collect(),
        );
        let parse = |p: &Power| compile_one(p, HeroClass::Crusader, 8, "sample", &base, &notes);
        assert!(parse(&power)
            .unwrap()
            .gains
            .iter()
            .all(|g| g.on_hit && g.amount == 4.));
        power.general_tags[2] = tag(0x5079b, 5);
        assert!(parse(&power).is_none());
        power.general_tags.pop();
        assert!(!parse(&power).unwrap().gains[0].on_hit);
        power.rune_tags[3].push(tag(0x50790, 5));
        assert!(parse(&power).is_none());
        power.rune_tags[3].clear();
        for val in [tag(0x50791, 1), tag(0x50097, 0), tag(0x41120, 4)] {
            power.general_tags.push(val);
            assert!(parse(&power).is_none());
            power.general_tags.pop();
        }
        power.secondary_resource = Some(true);
        assert!(parse(&power).is_none());
        power.secondary_resource = Some(false);
        power.general_tags[0] = tag(0x50790, 1);
        assert!(parse(&power).is_none());
    }
    #[test]
    fn packed_primary_rows_distinguish_legacy_data_and_bad_metadata() {
        let mut c = CatalogPack::default();
        assert!(c.primary_gains().unwrap().is_empty());
        let row = Generator {
            class: HeroClass::Crusader,
            group: 12,
            inherited: 4,
            gains: [PrimaryGain {
                amount: 4.,
                on_hit: true,
            }; 6],
        };
        let table = Table::from([(23, row.clone()), (25, row)]);
        c.set_primary_gains(&table);
        assert_eq!(c.primary_gains().unwrap(), table);
        let raw = c.section(TAG).unwrap();
        for end in 0..raw.len() {
            assert!(decode(&raw[..end]).is_none());
        }
        for (i, v) in [
            (0, 0),
            (4, 1),
            (8, 0),
            (16, 0),
            (17, 2),
            (18, 1),
            (18, 64),
            (19, 1),
            (8 + ROW, 23),
            (12 + ROW, 11),
        ] {
            let mut b = raw.to_vec();
            b[i] = v;
            assert!(decode(&b).is_none());
        }
        for value in [f32::INFINITY, f32::NAN, -1., 0., 101.] {
            let mut b = raw.to_vec();
            b[20..24].copy_from_slice(&value.to_le_bytes());
            assert!(decode(&b).is_none());
        }
    }
}
