//! Link the exact passive name in a grant to the hero kit, then resolve only
//! complete, recognized stat templates. Never treat a general item proc as a grant.
use super::{casts, coverage::Category};
use crate::CatalogPack;
use opend3_formats::{
    casc::CascArchive,
    gamebalance::AffixRow,
    power::{Power, TagValue, EXPECTED_POWER_VERSION},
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
const TARGETS_TAG: [u8; 4] = *b"PSKT";
const TARGET_STRIDE: usize = 9;
pub type Rules = BTreeMap<i32, Rule>;
/// Optional companion targets for skill-targeted passives: `passive_sno -> [(group, active_skill_sno)]`.
pub type Targets = BTreeMap<i32, Vec<(u8, i32)>>;

fn source_power(arc: &CascArchive, id: i32) -> Option<Power> {
    if id <= 0 || arc.toc_entry(id)?.group != SnoGroup::Power as i32 {
        return None;
    }
    let p = Power::parse(&arc.read_sno_base(id).ok()?).ok()?;
    (p.sno_id == id && p.version == EXPECTED_POWER_VERSION).then_some(p)
}

// Passive ownership supplies a positive skill rank, not the hero level.
// Fold only an explicit presence test with a literal reward and zero off
// value. Numeric rank scaling and formulas in either arm are unresolved.
fn when_enabled(text: &str) -> Option<&str> {
    if text.len() > 1024 {
        return None;
    }
    let (gate, arms) = text.split_once('?')?;
    let (yes, no) = arms.split_once(':')?;
    let amount = yes.trim();
    let cond: String = gate.chars().filter(|c| !c.is_whitespace()).collect();
    if (cond != "sLevel" && cond != "(sLevel>0)")
        || no.trim() != "0"
        || !amount.bytes().all(|c| c.is_ascii_digit() || c == b'.')
    {
        return None;
    }
    let value = amount.parse::<f32>().ok()?;
    (value.is_finite() && value > 0.).then_some(amount)
}

fn passive_value(power: &Power, index: u8) -> Option<f32> {
    let tag = super::casts::script_tag(u32::from(index))?;
    let mut active;
    let power = if let Some(literal) = power.find_formula(tag).and_then(when_enabled) {
        active = power.clone();
        let TagValue::Formula { text, .. } =
            &mut active.general_tags.iter_mut().find(|t| t.id == tag)?.value
        else {
            return None;
        };
        *text = literal.to_owned();
        &active
    } else {
        power
    };
    let value = casts::script_value(power, index, 0)?;
    (1..=5)
        .all(|r| casts::script_value(power, index, r) == Some(value))
        .then_some(value)
}

// Require the entire template, including units and secondary clauses. Formula
// indices come from each term. The same text may refer to different slots.
fn rule(
    text: &str,
    class: HeroClass,
    lookup: impl Fn(u8) -> Option<f32>,
    resolve_skill: impl Fn(&str) -> Option<i32>,
) -> Option<(Rule, Vec<(u8, i32)>)> {
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = normalized.as_str();
    let mut shape = String::new();
    let mut params = Vec::new();
    while let Some((before, tail)) = rest.split_once("{c_green}") {
        if params.len() >= 3 || before.contains(['@', '%', '~', '^']) {
            return None;
        }
        shape.push_str(before);
        let (term, close) = tail.split_once("{/c")?;
        let next = close
            .strip_prefix("_green}")
            .or_else(|| close.strip_prefix('}'))?;
        let (field, unit) = if let Some(raw) = term.strip_prefix('[').and_then(|t| {
            t.strip_suffix("*100]%")
                .or_else(|| t.strip_suffix("*100%]%"))
        }) {
            (raw, '%')
        } else if let Some(raw) = term
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix("*100|1|]%"))
        {
            // Explicit one-decimal presentation. Keep the unrounded fraction.
            (raw, '~')
        } else if let Some(raw) = term.strip_suffix('%') {
            // Formula already evaluates to display percentage points (e.g. SF_0 * 100).
            (
                raw.strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(raw),
                '^',
            )
        } else if let Some(raw) = term.strip_prefix('[').and_then(|s| s.strip_suffix("|1|]")) {
            (raw, '@')
        } else {
            (
                term.strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(term),
                '@',
            )
        };
        let number = field
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|s| {
                let prefix = "ScriptFormula";
                (s.len() > prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
                    .then(|| &s[prefix.len()..])
            })?;
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let index = number.parse::<u8>().ok().filter(|i| *i < 64)?;
        params.push(lookup(index)?);
        shape.push(unit);
        rest = next;
    }
    if rest.contains(['@', '%', '~', '^']) {
        return None;
    }
    shape.push_str(rest);
    let mut target_groups: Vec<(u8, &[&str])> = Vec::new();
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
        ("持盾时，受到的所有伤害减少%，并且怒气消耗降低%。", &[v, s]) => {
            (Kind::ShieldGuard, v, s)
        }
        ("在寒冷或冰冻持续期间，陷入寒冷或被冰冻的敌人受到的所有伤害提高%。", &[v]) => {
            (Kind::ColdTarget, v, 0.)
        }
        ("你对被致盲、冰冻或陷入昏迷状态的敌人造成的伤害提高%。", &[v]) => {
            (Kind::DisabledTarget, v, 0.)
        }
        ("周围@码范围内每个敌人都可以使你的生命恢复速度提高%。", &[s, v]) => {
            (Kind::NearbyRegen, v, s)
        }
        ("你在装备上每镶嵌一颗宝石，可获得~点力量。", &[v]) => {
            (Kind::GemStrength, v, 0.)
        }
        ("你的主要技能生成额外@点憎恨值。", &[v]) => (Kind::PrimaryHatred, v, 0.),
        ("你的主要技能可额外生成@点愤怒值。使愤怒值上限提高@点。", &[v, s]) => {
            (Kind::PrimaryWrath, v, s)
        }
        ("对被减速或陷入寒冷敌人所造成的伤害提高%。", &[v]) => {
            (Kind::SlowedOrColdTarget, v, 0.)
        }
        ("被你的憎恨值消耗技能命中的敌人其移动速度降低%，持续@秒。", &[v, s]) => {
            (Kind::HatredSpenderSlow, v, s)
        }
        ("每当你击中敌人时，移动速度提高%，持续@秒。", &[v, s]) => {
            (Kind::HitMoveSpeed, v, s)
        }
        ("闪电法术有%的几率使所有被击中的目标昏迷@秒。", &[v, s]) => {
            (Kind::LightningStun, v, s)
        }
        ("受到奥能伤害的敌人减速%，持续@秒。", &[v, s]) => (Kind::ArcaneSlow, v, s),
        ("当你对一名敌人造成毒性伤害时，其造成的伤害会降低%，持续@秒。", &[v, s]) => {
            (Kind::PoisonWeaken, v, s)
        }
        ("你所造成的伤害可使敌人造成的伤害降低%，持续@秒。", &[v, s]) => {
            (Kind::DamageWeaken, v, s)
        }
        ("使你的奥能上限提高@点，每秒恢复额外@点奥能。", &[v, s]) => {
            (Kind::ArcaneReserve, v, s)
        }
        ("使你造成的所有伤害提高%，但你的护甲值和抗性降低%。", &[v, s]) => {
            (Kind::GlassCannon, v, s)
        }
        ("使你造成的所有伤害提高%，但你的法力值消耗也会提高%。", &[v, s]) => {
            (Kind::PierceTheVeil, v, s)
        }
        (
            "法力值上限提高%。并于每秒恢复法力值上限的%。巫医的攻击与防御技能都需要消耗法力值。",
            &[v, s],
        ) => (Kind::ManaAttunement, v, s),
        (
            "使所有技能的戒律值消耗降低%。使你的护甲值以及对所有伤害的抗性提高%。猎魔人的许多战术或防御技能都需要消耗戒律值。",
            &[v, s],
        ) => (Kind::Perfectionist, v, s),
        ("只要在@码范围内没有任何敌人，你所造成的所有伤害即可提高%。", &[s, v]) => {
            (Kind::SteadyAim, v, s)
        }
        ("怒气生成速度提高%。怒气上限提高@点。野蛮人需要消耗怒气来发起最为强力的攻击。", &[v, s]) => {
            (Kind::Animosity, v, s)
        }
        ("对敌人造成的火焰伤害，可在敌人身上附加燃烧效果，使其受到暴击的几率提高%，持续@秒。", &[v, s]) => {
            (Kind::FireConflagration, v, s)
        }
        ("护甲值提高%，但是每激活一个仆从，护甲值就会降低%。", &[v, s]) => {
            (Kind::StandAlone, v, s)
        }
        ("你从物品中获得的单一元素抗性加成的%会转为提高全元素抗性。", &[v]) => {
            (Kind::Harmony, v, 0.)
        }
        ("使你和宠物受到的所有伤害降低%。", &[v]) => (Kind::JungleFortitude, v, 0.),
        ("你无法躲闪，但格挡几率提高^。", &[v]) => (Kind::HoldYourGround, v / 100., 0.),
        (
            "使你武器造成的伤害提高%。当你造成神圣伤害时，会获得最多相当于生命值上限%的治疗量。",
            &[v, s],
        ) => (Kind::HolyCause, v, s),
        (
            "使%的法力值消耗用生命值抵偿。此外，你可于每秒恢复生命值上限的%。",
            &[v, s],
        ) => (Kind::BloodRitual, v, s),
        (
            "只要你在过去的@秒内没有受到伤害，你即可获得一道护盾，吸收接下来受到的相当于你生命值%的伤害。",
            &[s, v],
        ) => (Kind::GalvanizingWard, v, s),
        ("使内力生成技能的攻击速度提高%。", &[v]) => (Kind::SpiritGenSpeed, v, 0.),
        (
            "当你施放修为法术造成伤害时，你即可获得@点奥能。修为法术包括：{icon:bullet}魔法飞弹{icon:bullet}冲击震波{icon:bullet}幽魂之刃{icon:bullet}电刑",
            &[v],
        ) => (Kind::SignatureArcanePower, v, 0.),
        (
            "鬼魂类法术可在@秒内返还@点法力值。鬼魂法术包括：{icon:bullet}蚀魂{icon:bullet}惧灵{icon:bullet}群体混乱{icon:bullet}灵魂收割{icon:bullet}灵魂弹幕{icon:bullet}灵魂行走",
            &[s, v],
        ) => (Kind::SpiritManaReturn, v, s),
        (
            "使激活真言消耗的内力降低%，并且当有真言处于激活状态时，你可于每秒获得@点内力。",
            &[v, s],
        ) => (Kind::MantraResonance, v, s),
        (
            "累计损失最大生命值的%后，所有技能的冷却时间都将缩短%。每次当该被动特效触发时，每个技能的冷却时间只能以此种方式被缩短一次。",
            &[v, s],
        ) => (Kind::BloodIsPower, v, s),
        (
            "你的仆从击中一个敌人后为你恢复生命值，数值相当于你的击中回复生命数值的%。",
            &[v],
        ) => (Kind::GrislyTribute, v, 0.),
        (
            "毒性技能还会使敌人的速度降低%，攻击速度降低%，持续@秒。",
            &[v, a, s],
        ) if (v - a).abs() < 1e-6 => (Kind::RigorMortis, v, s),
        ("骨刺、鲜血虹吸和恐镰的攻击速度加快%。", &[v]) => {
            target_groups.push((0, &["骨刺", "鲜血虹吸", "恐镰"]));
            (Kind::SkillGroupAttackSpeed, v, 0.)
        }
        ("惩罚、烈焰斩、链击和正义的攻击速度提高%。", &[v]) => {
            target_groups.push((0, &["惩罚", "烈焰斩", "链击", "正义"]));
            (Kind::SkillGroupAttackSpeed, v, 0.)
        }
        ("使正义和祝福之锤的伤害提高%。", &[v]) => {
            target_groups.push((0, &["正义", "祝福之锤"]));
            (Kind::SkillGroupDamage, v, 0.)
        }
        ("惩罚、盾牌猛击和祝福之盾的伤害提高%。盾闪的冷却时间缩短%。", &[v, s]) => {
            target_groups.push((0, &["惩罚", "盾牌猛击", "祝福之盾"]));
            target_groups.push((1, &["盾闪"]));
            (Kind::SkillGroupDamageAndCooldown, v, s)
        }
        ("用上古之矛、武器飞掷、裂地斩以及山崩地裂对@码以外的敌人造成的伤害提高%。", &[s, v]) => {
            target_groups.push((0, &["上古之矛", "武器飞掷", "裂地斩", "山崩地裂"]));
            (Kind::DistantSkillDamage, v, s)
        }
        ("当山崩地裂或地震被触发时，获得@点怒气。", &[v]) => {
            target_groups.push((0, &["山崩地裂", "地震"]));
            (Kind::SkillCastResource, v, 0.)
        }
        ("当你使用尸蛛、烈焰炸弹、蟾蜍之疫或剧毒飞镖造成伤害时，你的法力值恢复速度提高%，持续@秒。", &[v, s]) => {
            target_groups.push((0, &["尸蛛", "烈焰炸弹", "蟾蜍之疫", "剧毒飞镖"]));
            (Kind::SkillHitManaRegen, v, s)
        }
        (
            "使以下技能的冷却时间缩短%：{icon:bullet}妖术{icon:bullet}僵尸巨兽{icon:bullet}鬼娃大军{icon:bullet}召唤僵尸犬{icon:bullet}巫毒狂舞{icon:bullet}群体混乱",
            &[v],
        ) => {
            target_groups.push((
                0,
                &[
                    "妖术",
                    "僵尸巨兽",
                    "鬼娃大军",
                    "召唤僵尸犬",
                    "巫毒狂舞",
                    "群体混乱",
                ],
            ));
            (Kind::SkillGroupCooldown, v, 0.)
        }
        ("号令骸骨的精魂消耗和号令傀儡的冷却时间降低%。", &[v]) => {
            target_groups.push((0, &["号令骸骨"]));
            target_groups.push((1, &["号令傀儡"]));
            (Kind::SkillCostAndCooldown, v, 0.)
        }
        ("骨矛、骨刺和骨魂有%的几率将敌人困在白骨牢笼中，持续@秒。", &[v, s]) => {
            target_groups.push((0, &["骨矛", "骨刺", "骨魂"]));
            (Kind::SkillHitRoot, v, s)
        }
        (
            "每当你使用影轮翻、暗影之力、烟雾弹，或在使用闪避射击进行后空翻时，你的移动速度即可提高%，持续@秒。",
            &[v, s],
        ) => {
            target_groups.push((0, &["影轮翻", "暗影之力", "烟雾弹", "闪避射击"]));
            (Kind::SkillCastMoveSpeed, v, s)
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
    if !result.valid() {
        return None;
    }
    let mut resolved = Vec::new();
    let mut seen = HashSet::new();
    for (group, skill_names) in target_groups {
        for &skill_name in skill_names {
            let sno = resolve_skill(skill_name)?;
            if sno <= 0 || !seen.insert((group, sno)) {
                return None;
            }
            resolved.push((group, sno));
        }
    }
    resolved.sort_unstable();
    let groups_ok = (0..kind.required_groups()).all(|g| resolved.iter().any(|&(rg, _)| rg == g));
    if (kind.needs_targets() && !groups_ok) || (!kind.needs_targets() && !resolved.is_empty()) {
        return None;
    }
    Some((result, resolved))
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
    pub targets: Targets,
    // Affix hash to the granting ItemPassive SNO. The original parameter is
    // retained in the save. The catalog resolves it to the current skill.
    pub affixes: HashMap<i32, i32>,
}

pub(super) fn compile(
    arc: &CascArchive,
    heroes: &BTreeMap<i32, Option<HeroClass>>,
    active_owners: &BTreeMap<i32, Option<HeroClass>>,
    text: &HashMap<String, String>,
    affixes: &[AffixRow],
    generators: &HashSet<HeroClass>,
) -> (Compiled, [Category; 2]) {
    let mut numeric = Category::new("passive_rule_inputs");
    let mut links = Category::new("item_grant_links");
    let mut out = Compiled::default();
    let mut names = HashMap::new();
    let supported_locale = arc
        .active_locale()
        .is_some_and(|s| s.eq_ignore_ascii_case("zhCN"));
    let mut class_actives: HashMap<(HeroClass, String), Option<i32>> = HashMap::new();
    if supported_locale {
        for (&id, &cls) in active_owners {
            let Some(class) = cls else {
                continue;
            };
            let Some(key) = arc.sno_name(id).map(str::to_ascii_lowercase) else {
                continue;
            };
            let Some(raw) = text.get(&format!("{key}_name")) else {
                continue;
            };
            let norm: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
            if norm.is_empty() {
                continue;
            }
            class_actives
                .entry((class, norm))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(id));
        }
    }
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
            rule(
                text.get(&format!("{key}_var_stats"))?,
                class,
                |index| passive_value(&power, index),
                |skill_name| {
                    class_actives
                        .get(&(class, skill_name.to_owned()))
                        .copied()
                        .flatten()
                },
            )
            .filter(|(r, _)| {
                !matches!(r.kind, Kind::PrimaryHatred | Kind::PrimaryWrath)
                    || generators.contains(&class)
            })
        })();
        numeric.add(value.is_some(), || id.to_string());
        if let Some((v, tgts)) = value {
            out.rules.insert(id, v);
            if !tgts.is_empty() {
                out.targets.insert(id, tgts);
            }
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
    pub(crate) fn set_passive_targets(&mut self, targets: &Targets) {
        let total: usize = targets.values().map(Vec::len).sum();
        let mut bytes = Vec::with_capacity(8 + total * TARGET_STRIDE);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(total as u32).to_le_bytes());
        for (&passive_id, list) in targets {
            let mut sorted = list.clone();
            sorted.sort_unstable();
            for (group, skill_sno) in sorted {
                bytes.extend_from_slice(&passive_id.to_le_bytes());
                bytes.push(group);
                bytes.extend_from_slice(&skill_sno.to_le_bytes());
            }
        }
        self.set_section(TARGETS_TAG, bytes);
    }
    pub fn passive_targets(&self) -> Result<Targets, String> {
        let Some(b) = self.section(TARGETS_TAG) else {
            return Ok(Targets::new());
        };
        decode_targets(b).ok_or_else(|| "invalid PSKT section".into())
    }
}
fn decode_targets(bytes: &[u8]) -> Option<Targets> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<TARGET_STRIDE>();
    if !tail.is_empty()
        || header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != rows.len()
    {
        return None;
    }
    let mut seen = HashSet::new();
    let mut out = Targets::new();
    for row in rows {
        let passive_id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let group = row[4];
        let skill_sno = i32::from_le_bytes(row[5..9].try_into().ok()?);
        if passive_id <= 0
            || skill_sno <= 0
            || group > 1
            || !seen.insert((passive_id, group, skill_sno))
        {
            return None;
        }
        out.entry(passive_id).or_default().push((group, skill_sno));
    }
    Some(out)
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
    fn active_rank_accepts_only_a_literal_on_off_switch() {
        use opend3_formats::power::TagEntry;
        let make = |text: &str| Power {
            version: EXPECTED_POWER_VERSION,
            sno_id: 15,
            name: "test".into(),
            icon_normal: 0,
            icon_mouseover: 0,
            icon_inactive: 0,
            secondary_resource: None,
            general_tags: vec![TagEntry {
                id: 0x41120,
                value: TagValue::Formula {
                    text: text.into(),
                    bytecode_len: 8,
                },
            }],
            rune_tags: Default::default(),
            extra_tag_count: 0,
        };
        let mut p = make("sLevel ? 0.20 : 0");
        assert_eq!(passive_value(&p, 2), Some(0.2));
        assert_eq!(
            passive_value(&make("(sLevel > 0) ? 0.25 : 0"), 2),
            Some(0.25)
        );
        assert_eq!(casts::script_value(&p, 2, 0), None);
        assert_eq!(passive_value(&p, 3), None);
        p.rune_tags[3].push(p.general_tags[0].clone());
        assert_eq!(passive_value(&p, 2), None);
        p.rune_tags[3].clear();
        p.general_tags.push(p.general_tags[0].clone());
        assert_eq!(passive_value(&p, 2), None);
        for expr in [
            "sLevel ? .20 : 1",
            "(sLevel > 1) ? 0.25 : 0",
            "Level ? .25 : 0",
            "sLevel ? 0.2 * sLevel : 0",
            "sLevel?2:0+1",
            "sLevel ? 0 .3 : 0",
            "sLevel ? NaN : 0",
            "sLevel ? -1 : 0",
            "sLevel*0.05",
        ] {
            assert!(when_enabled(expr).is_none());
            assert!(passive_value(&make(expr), 2).is_none(), "{expr}");
        }
    }
    #[test]
    fn conditional_shapes_require_matching_class_and_complete_units() {
        let no_skill = |_: &str| -> Option<i32> { None };
        let text="持盾时，受到的所有伤害减少{c_green}[{Script Formula 1} * 100]%{/c}，并且怒气消耗降低{c_green}[{Script Formula 3}*100]%{/c}。";
        let parse = |s: &str, class| {
            rule(
                s,
                class,
                |i| match i {
                    1 => Some(0.34),
                    3 => Some(0.12),
                    _ => None,
                },
                no_skill,
            )
            .map(|(r, _)| r)
        };
        let r = parse(text, HeroClass::Barbarian).unwrap();
        assert_eq!(
            (r.kind, r.value, r.secondary),
            (Kind::ShieldGuard, 0.34, 0.12)
        );
        assert!(parse(text, HeroClass::Wizard).is_none());
        for bad in [
            text.replace("*100", "*10"),
            text.replace("{/c}", "{/c_red}"),
            text.replace("持盾时，", ""),
            text.replace("3}", "4}"),
        ] {
            assert!(parse(&bad, HeroClass::Barbarian).is_none());
        }
        let radius="周围{c_green}[{Script Formula 0}]{/c_green}码范围内每个敌人都可以使你的生命恢复速度提高{c_green}[{Script Formula 1}*100]%{/c_green}。";
        let check = |s: &str| {
            rule(
                s,
                HeroClass::Necromancer,
                |i| {
                    if i == 0 {
                        Some(25.)
                    } else {
                        Some(0.1)
                    }
                },
                no_skill,
            )
            .map(|(r, _)| r)
        };
        let r = check(radius).unwrap();
        assert_eq!(
            (r.kind, r.value, r.secondary),
            (Kind::NearbyRegen, 0.1, 25.)
        );
        assert!(check(&radius.replace("]{/c_green}", "]%{/c_green}")).is_none());
    }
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
            rule(
                s,
                HeroClass::Wizard,
                |i| match i {
                    7 => Some(15.),
                    3 => Some(0.3),
                    _ => None,
                },
                |_| None,
            )
            .map(|(r, _)| r)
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
        assert!(c.passive_targets().unwrap().is_empty());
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

        let tgts = Targets::from([(356052, vec![(0, 266951), (0, 285903), (1, 268530)])]);
        c.set_passive_targets(&tgts);
        assert_eq!(c.passive_targets().unwrap(), tgts);
        let tb = c.section(TARGETS_TAG).unwrap();
        for i in 0..tb.len() {
            assert!(decode_targets(&tb[..i]).is_none());
        }
        let mut bad_group = tb.to_vec();
        bad_group[12] = 2;
        assert!(decode_targets(&bad_group).is_none());
        let mut dup = tb.to_vec();
        let first_row = dup[8..17].to_vec();
        dup[17..26].copy_from_slice(&first_row);
        assert!(decode_targets(&dup).is_none());
    }

    #[test]
    fn on_hit_and_cull_templates_parse_exact_zhcn_units() {
        let no_skill = |_: &str| -> Option<i32> { None };
        let cull = rule(
            "对被减速或陷入寒冷敌人所造成的伤害提高{c_green}[{ScriptFormula0}*100%]%{/c_green}。",
            HeroClass::DemonHunter,
            |i| (i == 0).then_some(0.2),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (cull.kind, cull.value, cull.secondary),
            (Kind::SlowedOrColdTarget, 0.2, 0.)
        );
        let thrill = rule(
            "被你的憎恨值消耗技能命中的敌人其移动速度降低{c_green}[{ScriptFormula0}*100]%{/c_green}，持续{c_green}{ScriptFormula1}{/c_green}秒。",
            HeroClass::DemonHunter,
            |i| [0.8, 2.].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (thrill.kind, thrill.value, thrill.secondary),
            (Kind::HatredSpenderSlow, 0.8, 2.)
        );
        let pursuit = rule(
            "每当你击中敌人时，移动速度提高{c_green}[{ScriptFormula0}*100]%{/c_green}，持续{c_green}{ScriptFormula1}{/c_green}秒。",
            HeroClass::DemonHunter,
            |i| [0.2, 4.].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (pursuit.kind, pursuit.value, pursuit.secondary),
            (Kind::HitMoveSpeed, 0.2, 4.)
        );
        let paralysis = rule(
            "闪电法术有{c_green}[{ScriptFormula0}*100]%{/c_green}的几率使所有被击中的目标昏迷{c_green}[{ScriptFormula1}|1|]{/c_green}秒。",
            HeroClass::Wizard,
            |i| [0.15, 1.5].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (paralysis.kind, paralysis.value, paralysis.secondary),
            (Kind::LightningStun, 0.15, 1.5)
        );
        let flux = rule(
            "受到奥能伤害的敌人减速{c_green}[{ScriptFormula1}*100]%{/c_green}，持续{c_green}{ScriptFormula0}{/c_green}秒。",
            HeroClass::Wizard,
            |i| [2., 0.8].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (flux.kind, flux.value, flux.secondary),
            (Kind::ArcaneSlow, 0.8, 2.)
        );
        let bad_med = rule(
            "当你对一名敌人造成毒性伤害时，其造成的伤害会降低{c_green}[{ScriptFormula0}*100]%{/c_green}，持续{c_green}{ScriptFormula1}{/c_green}秒。",
            HeroClass::WitchDoctor,
            |i| [0.25, 5.].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (bad_med.kind, bad_med.value, bad_med.secondary),
            (Kind::PoisonWeaken, 0.25, 5.)
        );
        let resolve = rule(
            "你所造成的伤害可使敌人造成的伤害降低{c_green}[{ScriptFormula0}*100]%{/c_green}，持续{c_green}[{ScriptFormula1}]{/c_green}秒。",
            HeroClass::Monk,
            |i| [0.2, 4.].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (resolve.kind, resolve.value, resolve.secondary),
            (Kind::DamageWeaken, 0.2, 4.)
        );
        // Case-insensitive script formula tokens + new stat/resource/positional templates
        let astral = rule(
            "使你的奥能上限提高 {c_green}{script formula 0}{/c_green} 点，每秒恢复额外 {c_green}[{Script Formula 1}|1|]{/c_green} 点奥能。",
            HeroClass::Wizard,
            |i| [20., 2.5].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (astral.kind, astral.value, astral.secondary),
            (Kind::ArcaneReserve, 20., 2.5)
        );
        let steady = rule(
            "只要在 {c_green}{script formula 1}{/c_green} 码范围内没有任何敌人，你所造成的所有伤害即可提高 {c_green}[{script formula 0}*100]%{/c_green} 。",
            HeroClass::DemonHunter,
            |i| [0.2, 10.].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (steady.kind, steady.value, steady.secondary),
            (Kind::SteadyAim, 0.2, 10.)
        );
        let harmony = rule(
            "你从物品中获得的单一元素抗性加成的 {c_green}[{Script Formula 2} * 100]%{/c_green} 会转为提高全元素抗性。",
            HeroClass::Monk,
            |i| (i == 2).then_some(0.4),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (harmony.kind, harmony.value, harmony.secondary),
            (Kind::Harmony, 0.4, 0.)
        );
        let hold = rule(
            "你无法躲闪，但格挡几率提高 {c_green}{Script Formula 1}%{/c_green} 。",
            HeroClass::Crusader,
            |i| (i == 1).then_some(30.),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (hold.kind, hold.value, hold.secondary),
            (Kind::HoldYourGround, 0.3, 0.)
        );
        let rigor = rule(
            "毒性技能还会使敌人的速度降低 {c_green}[{Script Formula 0}*100]%{/c_green} ，攻击速度降低 {c_green}[{Script Formula 2}*100]%{/c_green} ，持续 {c_green}[{Script Formula 1}]{/c_green} 秒。",
            HeroClass::Necromancer,
            |i| [0.3, 5., 0.3].get(usize::from(i)).copied(),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (rigor.kind, rigor.value, rigor.secondary),
            (Kind::RigorMortis, 0.3, 5.)
        );
        assert!(rule(
            "毒性技能还会使敌人的速度降低 {c_green}[{Script Formula 0}*100]%{/c_green} ，攻击速度降低 {c_green}[{Script Formula 2}*100]%{/c_green} ，持续 {c_green}[{Script Formula 1}]{/c_green} 秒。",
            HeroClass::Necromancer,
            |i| [0.3, 5., 0.2].get(usize::from(i)).copied(),
            no_skill,
        )
        .is_none());

        // Skill-targeted templates require every named skill to resolve uniquely.
        let skills = HashMap::from([
            ("惩罚", 285903),
            ("盾牌猛击", 353492),
            ("祝福之盾", 266951),
            ("盾闪", 268530),
            ("号令骸骨", 453801),
            ("号令傀儡", 451537),
        ]);
        let (ts_rule, ts_tgts) = rule(
            "惩罚、盾牌猛击和祝福之盾的伤害提高 {c_green}[{Script Formula 0} * 100]%{/c_green} 。\n\n盾闪的冷却时间缩短 {c_green}[{Script Formula 1} * 100]%{/c_green} 。",
            HeroClass::Crusader,
            |i| [0.2, 0.3].get(usize::from(i)).copied(),
            |name| skills.get(name).copied(),
        )
        .unwrap();
        assert_eq!(
            (ts_rule.kind, ts_rule.value, ts_rule.secondary),
            (Kind::SkillGroupDamageAndCooldown, 0.2, 0.3)
        );
        assert_eq!(
            ts_tgts,
            vec![(0, 266951), (0, 285903), (0, 353492), (1, 268530)]
        );
        assert!(rule(
            "惩罚、盾牌猛击和祝福之盾的伤害提高 {c_green}[{Script Formula 0} * 100]%{/c_green} 。\n\n盾闪的冷却时间缩短 {c_green}[{Script Formula 1} * 100]%{/c_green} 。",
            HeroClass::Crusader,
            |i| [0.2, 0.3].get(usize::from(i)).copied(),
            |name| (name != "盾闪").then(|| skills.get(name).copied()).flatten(),
        )
        .is_none());
        let (cotd_rule, cotd_tgts) = rule(
            "号令骸骨的精魂消耗和号令傀儡的冷却时间降低 {c_green}[{Script Formula 0}*100]%{/c_green} 。",
            HeroClass::Necromancer,
            |i| (i == 0).then_some(0.3),
            |name| skills.get(name).copied(),
        )
        .unwrap();
        assert_eq!(
            (cotd_rule.kind, cotd_rule.value, cotd_rule.secondary),
            (Kind::SkillCostAndCooldown, 0.3, 0.)
        );
        assert_eq!(cotd_tgts, vec![(0, 453801), (1, 451537)]);
    }
}
