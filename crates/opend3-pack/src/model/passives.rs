//! Link the exact passive name in a grant to the hero kit, then resolve only
//! complete, recognized stat templates. Never treat a general item proc as a grant.
use super::{casts, coverage::Category};
use crate::CatalogPack;
use opend3_formats::{
    casc::CascArchive,
    gamebalance::{AffixRow, PowerFormulaTables},
    power::{Power, TagValue, EXPECTED_POWER_VERSION},
    stringlist::{StringList, EXPECTED_STRINGLIST_VERSION},
    SnoGroup,
};
use opend3_sim::{
    passives::{HealingCurve, Kind, Rule},
    skills::HeroClass,
};
use std::collections::{BTreeMap, HashMap, HashSet};

const TAG: [u8; 4] = *b"PSKL";
const STRIDE: usize = 18;
const TARGETS_TAG: [u8; 4] = *b"PSKT";
const TARGET_STRIDE: usize = 9;
const EXTRA_TAG: [u8; 4] = *b"PSKE";
const EXTRA_STRIDE: usize = 12;
const HEALING_TAG: [u8; 4] = *b"HCUR";
pub type Rules = BTreeMap<i32, Rule>;
/// Optional companion targets for skill-targeted passives: `passive_sno -> [(group, active_skill_sno)]`.
pub type Targets = BTreeMap<i32, Vec<(u8, i32)>>;
/// Optional companion extra parameters for 3- and 4-parameter passives: `passive_sno -> [extra0, extra1]`.
pub type Extras = BTreeMap<i32, [f32; 2]>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Param {
    Scalar(f32),
    HealingCoeff(f32),
}

pub(super) fn extract_healing_curve(tables: Option<&PowerFormulaTables>) -> Option<HealingCurve> {
    let tables = tables?;
    let mut curve = [0.0f32; 70];
    for (i, slot) in curve.iter_mut().enumerate() {
        let v = tables.value("Healing", i + 1)?;
        if !v.is_finite() || v <= 0. {
            return None;
        }
        *slot = v;
    }
    Some(curve)
}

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
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .filter(|s| {
            let mut depth = 0i32;
            for ch in s.chars() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth < 0 {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            depth == 0
        })
        .unwrap_or(trimmed);
    let (gate, arms) = inner.split_once('?')?;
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

// Parse `<literal> * Table(Healing, Effective_Level)` only when the slot is
// unique in `general_tags` and absent from `rune_tags`.
fn passive_healing_coeff(power: &Power, index: u8) -> Option<f32> {
    let tag = super::casts::script_tag(u32::from(index))?;
    if power
        .rune_tags
        .iter()
        .flatten()
        .any(|entry| entry.id == tag)
    {
        return None;
    }
    let mut matches = power.general_tags.iter().filter(|entry| entry.id == tag);
    let entry = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let TagValue::Formula { text, .. } = &entry.value else {
        return None;
    };
    if text.len() > 1024 {
        return None;
    }
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let coeff = compact
        .strip_suffix("*Table(Healing,Effective_Level)")
        .or_else(|| compact.strip_suffix("*Table(Healing,Level)"))?;
    if coeff.is_empty() || !coeff.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let value = coeff.parse::<f32>().ok()?;
    (value.is_finite() && value > 0.).then_some(value)
}

fn passive_param(power: &Power, index: u8, has_healing_curve: bool) -> Option<Param> {
    if let Some(v) = passive_value(power, index) {
        return Some(Param::Scalar(v));
    }
    if has_healing_curve {
        if let Some(c) = passive_healing_coeff(power, index) {
            return Some(Param::HealingCoeff(c));
        }
    }
    None
}

fn parse_formula_index(field: &str) -> Option<u8> {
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
    number.parse::<u8>().ok().filter(|i| *i < 64)
}

type ParsedPassive = (Rule, Vec<(u8, i32)>, [f32; 2]);

// Require the entire template, including units and secondary clauses. Formula
// indices come from each term. The same text may refer to different slots.
fn rule(
    text: &str,
    class: HeroClass,
    lookup: impl Fn(u8) -> Option<Param>,
    resolve_skill: impl Fn(&str) -> Option<i32>,
) -> Option<ParsedPassive> {
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rest = normalized.as_str();
    let mut shape = String::new();
    let mut params = Vec::new();
    while let Some((before, tail)) = rest.split_once("{c_green}") {
        if params.len() >= 4 || before.contains(['@', '%', '~', '^']) {
            return None;
        }
        shape.push_str(before);
        let (term, close) = tail.split_once("{/c")?;
        let next = close
            .strip_prefix("_green}")
            .or_else(|| close.strip_prefix('}'))?;
        let (field, unit) = if let Some(raw) = term.strip_prefix('[').and_then(|t| {
            t.strip_suffix("|1|*100]%")
                .or_else(|| t.strip_suffix("*100]%"))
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
        let val = if let Some(index) = parse_formula_index(field) {
            lookup(index)?
        } else if unit == '%' {
            let (lhs, rhs) = field.split_once('*')?;
            let (Param::Scalar(a), Param::Scalar(b)) = (
                lookup(parse_formula_index(lhs)?)?,
                lookup(parse_formula_index(rhs)?)?,
            ) else {
                return None;
            };
            Param::Scalar(a * b)
        } else {
            return None;
        };
        params.push(val);
        shape.push(unit);
        rest = next;
    }
    if rest.contains(['@', '%', '~', '^']) {
        return None;
    }
    shape.push_str(rest);
    let mut target_groups: Vec<(u8, &[&str])> = Vec::new();
    let mut extra = [0.0f32; 2];
    let (kind, value, secondary) = match (shape.as_str(), params.as_slice()) {
        ("使受到的伤害降低%。", &[Param::Scalar(v)]) => (Kind::Reduction, v, 0.),
        ("使所有冷却时间缩短%。", &[Param::Scalar(v)]) => (Kind::Cooldown, v, 0.),
        ("受到的所有非物理伤害降低%。", &[Param::Scalar(v)]) => (Kind::NonPhysical, v, 0.),
        ("你的荆棘伤害提高%。", &[Param::Scalar(v)]) => (Kind::Thorns, v, 0.),
        ("护甲值提高%。棘刺伤害提高%。", &[Param::Scalar(v), Param::Scalar(s)]) => {
            (Kind::ArmorThorns, v, s)
        }
        ("你的最大精魂值提高@点。", &[Param::Scalar(v)]) => (Kind::MaxEssence, v, 0.),
        ("你的怒气不再衰减。相反，你每@秒获得@点怒气。", &[Param::Scalar(s), Param::Scalar(v)]) => {
            (Kind::FuryRegen, v, s)
        }
        ("格挡一次攻击生成@点愤怒值。", &[Param::Scalar(v)]) => (Kind::WrathOnBlock, v, 0.),
        ("对@码内的敌人造成额外%的伤害。", &[Param::Scalar(s), Param::Scalar(v)]) => {
            (Kind::Close, v, s)
        }
        ("你对@码开外的敌人造成的伤害额外提高%。", &[Param::Scalar(s), Param::Scalar(v)]) => {
            (Kind::Distant, v, s)
        }
        ("对生命值低于%的敌人造成额外%的伤害。", &[Param::Scalar(s), Param::Scalar(v)]) => {
            (Kind::Wounded, v, s)
        }
        ("你对生命值高于%的敌人造成%的额外伤害。", &[Param::Scalar(s), Param::Scalar(v)]) => {
            (Kind::Healthy, v, s)
        }
        (
            "当目标周围@码范围内没有其他敌人时，对其造成暴击的几率提高%。",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::IsolatedCrit, v, s),
        (
            "持盾时，受到的所有伤害减少%，并且怒气消耗降低%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::ShieldGuard, v, s),
        (
            "在寒冷或冰冻持续期间，陷入寒冷或被冰冻的敌人受到的所有伤害提高%。",
            &[Param::Scalar(v)],
        ) => (Kind::ColdTarget, v, 0.),
        (
            "你对被致盲、冰冻或陷入昏迷状态的敌人造成的伤害提高%。",
            &[Param::Scalar(v)],
        ) => (Kind::DisabledTarget, v, 0.),
        (
            "周围@码范围内每个敌人都可以使你的生命恢复速度提高%。",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::NearbyRegen, v, s),
        ("你在装备上每镶嵌一颗宝石，可获得~点力量。", &[Param::Scalar(v)]) => {
            (Kind::GemStrength, v, 0.)
        }
        ("你的主要技能生成额外@点憎恨值。", &[Param::Scalar(v)]) => {
            (Kind::PrimaryHatred, v, 0.)
        }
        (
            "你的主要技能可额外生成@点愤怒值。使愤怒值上限提高@点。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::PrimaryWrath, v, s),
        ("对被减速或陷入寒冷敌人所造成的伤害提高%。", &[Param::Scalar(v)]) => {
            (Kind::SlowedOrColdTarget, v, 0.)
        }
        (
            "被你的憎恨值消耗技能命中的敌人其移动速度降低%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::HatredSpenderSlow, v, s),
        (
            "每当你击中敌人时，移动速度提高%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::HitMoveSpeed, v, s),
        (
            "闪电法术有%的几率使所有被击中的目标昏迷@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::LightningStun, v, s),
        ("受到奥能伤害的敌人减速%，持续@秒。", &[Param::Scalar(v), Param::Scalar(s)]) => {
            (Kind::ArcaneSlow, v, s)
        }
        (
            "当你对一名敌人造成毒性伤害时，其造成的伤害会降低%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::PoisonWeaken, v, s),
        (
            "你所造成的伤害可使敌人造成的伤害降低%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::DamageWeaken, v, s),
        (
            "使你的奥能上限提高@点，每秒恢复额外@点奥能。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::ArcaneReserve, v, s),
        (
            "使你造成的所有伤害提高%，但你的护甲值和抗性降低%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::GlassCannon, v, s),
        (
            "使你造成的所有伤害提高%，但你的法力值消耗也会提高%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::PierceTheVeil, v, s),
        (
            "法力值上限提高%。并于每秒恢复法力值上限的%。巫医的攻击与防御技能都需要消耗法力值。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::ManaAttunement, v, s),
        (
            "使所有技能的戒律值消耗降低%。使你的护甲值以及对所有伤害的抗性提高%。猎魔人的许多战术或防御技能都需要消耗戒律值。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::Perfectionist, v, s),
        (
            "只要在@码范围内没有任何敌人，你所造成的所有伤害即可提高%。",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::SteadyAim, v, s),
        (
            "怒气生成速度提高%。怒气上限提高@点。野蛮人需要消耗怒气来发起最为强力的攻击。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::Animosity, v, s),
        (
            "对敌人造成的火焰伤害，可在敌人身上附加燃烧效果，使其受到暴击的几率提高%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::FireConflagration, v, s),
        (
            "护甲值提高%，但是每激活一个仆从，护甲值就会降低%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::StandAlone, v, s),
        ("你从物品中获得的单一元素抗性加成的%会转为提高全元素抗性。", &[Param::Scalar(v)]) => {
            (Kind::Harmony, v, 0.)
        }
        ("使你和宠物受到的所有伤害降低%。", &[Param::Scalar(v)]) => (Kind::JungleFortitude, v, 0.),
        ("你无法躲闪，但格挡几率提高^。", &[Param::Scalar(v)]) => {
            (Kind::HoldYourGround, v / 100., 0.)
        }
        (
            "使你武器造成的伤害提高%。当你造成神圣伤害时，会获得最多相当于生命值上限%的治疗量。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::HolyCause, v, s),
        (
            "使%的法力值消耗用生命值抵偿。此外，你可于每秒恢复生命值上限的%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::BloodRitual, v, s),
        (
            "只要你在过去的@秒内没有受到伤害，你即可获得一道护盾，吸收接下来受到的相当于你生命值%的伤害。",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::GalvanizingWard, v, s),
        ("使内力生成技能的攻击速度提高%。", &[Param::Scalar(v)]) => (Kind::SpiritGenSpeed, v, 0.),
        (
            "当你施放修为法术造成伤害时，你即可获得@点奥能。修为法术包括：{icon:bullet}魔法飞弹{icon:bullet}冲击震波{icon:bullet}幽魂之刃{icon:bullet}电刑",
            &[Param::Scalar(v)],
        ) => (Kind::SignatureArcanePower, v, 0.),
        (
            "鬼魂类法术可在@秒内返还@点法力值。鬼魂法术包括：{icon:bullet}蚀魂{icon:bullet}惧灵{icon:bullet}群体混乱{icon:bullet}灵魂收割{icon:bullet}灵魂弹幕{icon:bullet}灵魂行走",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::SpiritManaReturn, v, s),
        (
            "使激活真言消耗的内力降低%，并且当有真言处于激活状态时，你可于每秒获得@点内力。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::MantraResonance, v, s),
        (
            "累计损失最大生命值的%后，所有技能的冷却时间都将缩短%。每次当该被动特效触发时，每个技能的冷却时间只能以此种方式被缩短一次。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => (Kind::BloodIsPower, v, s),
        (
            "你的仆从击中一个敌人后为你恢复生命值，数值相当于你的击中回复生命数值的%。",
            &[Param::Scalar(v)],
        ) => (Kind::GrislyTribute, v, 0.),
        (
            "毒性技能还会使敌人的速度降低%，攻击速度降低%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(a), Param::Scalar(s)],
        ) if (v - a).abs() < 1e-6 => (Kind::RigorMortis, v, s),
        ("骨刺、鲜血虹吸和恐镰的攻击速度加快%。", &[Param::Scalar(v)]) => {
            target_groups.push((0, &["骨刺", "鲜血虹吸", "恐镰"]));
            (Kind::SkillGroupAttackSpeed, v, 0.)
        }
        ("惩罚、烈焰斩、链击和正义的攻击速度提高%。", &[Param::Scalar(v)]) => {
            target_groups.push((0, &["惩罚", "烈焰斩", "链击", "正义"]));
            (Kind::SkillGroupAttackSpeed, v, 0.)
        }
        ("使正义和祝福之锤的伤害提高%。", &[Param::Scalar(v)]) => {
            target_groups.push((0, &["正义", "祝福之锤"]));
            (Kind::SkillGroupDamage, v, 0.)
        }
        (
            "惩罚、盾牌猛击和祝福之盾的伤害提高%。盾闪的冷却时间缩短%。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["惩罚", "盾牌猛击", "祝福之盾"]));
            target_groups.push((1, &["盾闪"]));
            (Kind::SkillGroupDamageAndCooldown, v, s)
        }
        (
            "用上古之矛、武器飞掷、裂地斩以及山崩地裂对@码以外的敌人造成的伤害提高%。",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => {
            target_groups.push((0, &["上古之矛", "武器飞掷", "裂地斩", "山崩地裂"]));
            (Kind::DistantSkillDamage, v, s)
        }
        ("当山崩地裂或地震被触发时，获得@点怒气。", &[Param::Scalar(v)]) => {
            target_groups.push((0, &["山崩地裂", "地震"]));
            (Kind::SkillCastResource, v, 0.)
        }
        (
            "当你使用尸蛛、烈焰炸弹、蟾蜍之疫或剧毒飞镖造成伤害时，你的法力值恢复速度提高%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["尸蛛", "烈焰炸弹", "蟾蜍之疫", "剧毒飞镖"]));
            (Kind::SkillHitManaRegen, v, s)
        }
        (
            "使以下技能的冷却时间缩短%：{icon:bullet}妖术{icon:bullet}僵尸巨兽{icon:bullet}鬼娃大军{icon:bullet}召唤僵尸犬{icon:bullet}巫毒狂舞{icon:bullet}群体混乱",
            &[Param::Scalar(v)],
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
        ("号令骸骨的精魂消耗和号令傀儡的冷却时间降低%。", &[Param::Scalar(v)]) => {
            target_groups.push((0, &["号令骸骨"]));
            target_groups.push((1, &["号令傀儡"]));
            (Kind::SkillCostAndCooldown, v, 0.)
        }
        (
            "骨矛、骨刺和骨魂有%的几率将敌人困在白骨牢笼中，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["骨矛", "骨刺", "骨魂"]));
            (Kind::SkillHitRoot, v, s)
        }
        (
            "每当你使用影轮翻、暗影之力、烟雾弹，或在使用闪避射击进行后空翻时，你的移动速度即可提高%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["影轮翻", "暗影之力", "烟雾弹", "闪避射击"]));
            (Kind::SkillCastMoveSpeed, v, s)
        }
        (
            "每消耗1点怒气即可恢复@点生命值。治疗量加成为生命球治疗加成的%。",
            &[Param::HealingCoeff(v), Param::Scalar(s)],
        ) => (Kind::ResourceSpentHeal, v, s),
        (
            "你所消耗的每1点内力，都可为你恢复@点生命值。治疗量的加成为生命球治疗加成的%。",
            &[Param::HealingCoeff(v), Param::Scalar(s)],
        ) => (Kind::ResourceSpentHeal, v, s),
        (
            "每消耗1点愤怒值可使你恢复@点生命值。治疗量加成为生命球治疗加成的%。",
            &[Param::HealingCoeff(v), Param::Scalar(s)],
        ) => (Kind::ResourceSpentHeal, v, s),
        (
            "恢复的生命值提高@点。受到的所有非物理伤害降低%。",
            &[Param::HealingCoeff(v), Param::Scalar(s)],
        ) => (Kind::VigilantRegen, v, s),
        ("每当你成功格挡时，都可获得@点生命值。", &[Param::HealingCoeff(v)]) => {
            (Kind::BlockHeal, v, 0.)
        }
        (
            "获得@点击中回复生命。治疗量提高，数值相当于你的消灭回复生命的%。",
            &[Param::HealingCoeff(v), Param::Scalar(s)],
        ) => (Kind::LeechLifeOnHit, v, s),
        ("当怒气接近上限时，野蛮人可造成额外%的伤害。", &[Param::Scalar(v)]) => {
            let Some(Param::Scalar(s)) = lookup(2) else {
                return None;
            };
            (Kind::HighResourceDamage, v, s)
        }
        (
            "当生命值低于%时，所有技能消耗的怒气减少%，消耗怒气恢复的生命值加倍，受到的伤害降低%。",
            &[Param::Scalar(v), Param::Scalar(c), Param::Scalar(d)],
        ) if (c - d).abs() < 1e-6 => (Kind::LowHealthFuryGuard, v, c),
        (
            "你的僵尸犬、僵尸巨兽以及你自身的生命值提高%。此外，你同一时间只能额外召唤@只僵尸犬。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["召唤僵尸犬"]));
            target_groups.push((1, &["僵尸巨兽"]));
            (Kind::PetHealthAndCap, v, s)
        }
        (
            "你的僵尸犬和僵尸巨兽的伤害提高%。此外，你同一时间只能额外召唤@只僵尸犬。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["召唤僵尸犬"]));
            target_groups.push((1, &["僵尸巨兽"]));
            (Kind::PetDamageAndCap, v, s)
        }
        (
            "被刀扇、尖刺陷阱、铁蒺藜、手雷以及箭塔击中或造成减速、寒冷效果的敌人，造成的伤害降低%，持续@秒。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["刀扇", "尖刺陷阱", "铁蒺藜", "手雷", "箭塔"]));
            (Kind::SkillOrChillWeaken, v, s)
        }
        (
            "每当你施放修为法术时，你即可获得“灵光一闪”的效果。当累积@次“灵光一闪”效果时，你的下一个非修为法术可造成额外%的伤害。修为法术包括：{icon:bullet}魔法飞弹{icon:bullet}冲击震波{icon:bullet}幽魂之刃{icon:bullet}电刑",
            &[Param::Scalar(s), Param::Scalar(v)],
        ) => (Kind::SignatureEmpower, v, s),
        (
            "对敌人造成奥术、冰霜、火焰或闪电伤害时将会使他们从你的攻击中受到的伤害提高%，持续@秒。每种类型伤害可叠加一层效果，最多可叠加@层。武器造成的元素伤害将会累加至元素易伤上。",
            &[Param::Scalar(v), Param::Scalar(s), Param::Scalar(cap)],
        ) if (cap - 4.0).abs() < 1e-6 => (Kind::ElementalExposure, v, s),
        (
            "使用亡者领域、亡者大军和血魂双分后的@秒内你不会损失生命值。该效果每@秒只能生效一次。",
            &[Param::Scalar(v), Param::Scalar(s)],
        ) => {
            target_groups.push((0, &["亡者领域", "亡者大军", "血魂双分"]));
            (Kind::SkillCastInvuln, v, s)
        }
        (
            "当受到致命伤害时，你将转而恢复生命值上限的%，以及内力上限的%，且对伤害和控制类限制效果免疫，持续@秒。该效果每@秒只能生效一次。",
            &[Param::Scalar(hp), Param::Scalar(sp), Param::Scalar(dur), Param::Scalar(icd)],
        ) if (hp - sp).abs() < 1e-6 => {
            extra = [icd, 0.];
            (Kind::CheatDeathNearDeath, hp, dur)
        }
        (
            "致命伤害现在将使你的生命值降低至%。在随后的@秒内，你受到的伤害降低%，并且对所有控制类限制效果免疫。该效果每@秒内只能生效一次。",
            &[Param::Scalar(hp), Param::Scalar(dur), Param::Scalar(dr), Param::Scalar(icd)],
        ) => {
            extra = [dur, icd];
            (Kind::CheatDeathNervesOfSteel, hp, dr)
        }
        (
            "当你受到致命伤害时，你会自动进入灵魂界域，持续@秒，并能恢复至生命值上限的%。该效果每@秒只能生效一次。",
            &[Param::Scalar(dur), Param::Scalar(hp), Param::Scalar(icd)],
        ) => {
            extra = [icd, 0.];
            (Kind::CheatDeathSpiritVessel, hp, dur)
        }
        (
            "当你受到致命伤害时不会死亡，而会隐形@秒，并恢复生命值上限的%。该效果每@秒只能触发一次。",
            &[Param::Scalar(dur), Param::Scalar(hp), Param::Scalar(icd)],
        ) => {
            extra = [icd, 0.];
            (Kind::CheatDeathAwareness, hp, dur)
        }
        (
            "当你受到一次致命伤害时，你将获得一个相当于生命值上限%的护盾，持续@秒，同时释放一道冲击波击退敌人并使其昏迷@秒。该效果每@秒只能生效一次。",
            &[Param::Scalar(sh), Param::Scalar(dur), Param::Scalar(stun), Param::Scalar(icd)],
        ) => {
            extra = [stun, icd];
            (Kind::CheatDeathShieldShock, sh, dur)
        }
        (
            "当你受到致命伤害时，你免疫所有伤害，持续@秒。此外，你每一名仆从恢复你生命值的%。该效果每@秒只能生效一次。",
            &[Param::Scalar(dur), Param::Scalar(per), Param::Scalar(icd)],
        ) => {
            extra = [icd, 0.];
            (Kind::CheatDeathFinalService, per, dur)
        }
        (
            "当你受到致命伤害时，会对伤害免疫，并且造成的伤害提高%，同时每次消灭获得@点生命值，持续@秒。该效果每@秒只能生效一次。",
            &[Param::Scalar(dmg), Param::HealingCoeff(lok), Param::Scalar(dur), Param::Scalar(icd)],
        ) => {
            extra = [dur, icd];
            (Kind::CheatDeathIndestructible, dmg, lok)
        }
        (
            "你对生命值高于%的敌人造成伤害时，可使攻击速度提高%，持续@秒。",
            &[Param::Scalar(thresh), Param::Scalar(as_bonus), Param::Scalar(dur)],
        ) => {
            extra = [dur, 0.];
            (Kind::HealthyHitAttackSpeed, as_bonus, thresh)
        }
        (
            "每当在@码内有敌人死去时，即可恢复你生命值上限和法力值上限的%，你所有技能的冷却时间也可被缩短@秒。有些物品可提升你的金钱拾取范围，该类物品也能提升这一效果的影响范围。",
            &[Param::Scalar(radius), Param::Scalar(pct), Param::Scalar(cdr)],
        ) => {
            extra = [cdr, 0.];
            (Kind::NearbyDeathRestore, pct, radius)
        }
        (
            "在消灭或协助消灭一名敌人后，力量提高%，持续@秒。该效果最多可叠加@层。",
            &[Param::Scalar(per), Param::Scalar(dur), Param::Scalar(cap)],
        ) => {
            extra = [cap, 0.];
            (Kind::KillPrimaryStack, per, dur)
        }
        (
            "每移动@码距离将使你造成的伤害提高%，持续@秒。",
            &[Param::Scalar(dist), Param::Scalar(dmg), Param::Scalar(dur)],
        ) => {
            extra = [dur, 0.];
            (Kind::MoveDistanceDamage, dmg, dist)
        }
        (
            "在你附近@码内的每个敌人都可使你伤害提高%，最多可提高%。",
            &[Param::Scalar(radius), Param::Scalar(per), Param::Scalar(cap)],
        ) => {
            extra = [cap, 0.];
            (Kind::NearbyEnemyDamageCap, per, radius)
        }
        (
            "静止不动时每秒可获得生命值上限~的生命恢复加成，最多可叠加@次。该加成效果会在移动后@秒重置。",
            &[Param::Scalar(per), Param::Scalar(cap), Param::Scalar(reset)],
        ) => {
            extra = [reset, 0.];
            (Kind::StillRegenStacks, per, cap)
        }
        (
            "静止站立@秒，使下列属性得到提升：{icon:bullet}护甲值：提高%{icon:bullet}所有抗性：提高%{icon:bullet}伤害：提高%",
            &[Param::Scalar(delay), Param::Scalar(armor), Param::Scalar(res), Param::Scalar(dmg)],
        ) if (armor - res).abs() < 1e-6 => {
            extra = [dmg, 0.];
            (Kind::StillArmorResistDamage, delay, armor)
        }
        (
            "当你受到生命球治疗时，每秒获得%的生命恢复速度以及%的移动速度加成，持续@秒。该加成效果最多叠加@次。",
            &[Param::Scalar(regen), Param::Scalar(spd), Param::Scalar(dur), Param::Scalar(cap)],
        ) => {
            extra = [dur, cap];
            (Kind::GlobeRegenSpeedStacks, regen, spd)
        }
        (
            "每当你被生命球治疗时，你即可获得自身法力值上限的%，且智力提高%，持续@秒。智力加成效果最多可叠加@次。",
            &[Param::Scalar(mana), Param::Scalar(intel), Param::Scalar(dur), Param::Scalar(cap)],
        ) => {
            extra = [dur, cap];
            (Kind::GlobeManaIntStacks, mana, intel)
        }
        (
            "战马冲锋的冷却时间缩短%，轰击的冷却时间缩短%。斗阵造成的伤害提高%。",
            &[Param::Scalar(steed), Param::Scalar(bomb), Param::Scalar(phalanx)],
        ) => {
            target_groups.push((0, &["战马冲锋"]));
            target_groups.push((1, &["轰击"]));
            target_groups.push((2, &["斗阵"]));
            extra = [phalanx, 0.];
            (Kind::TripleSkillGroupBonus, steed, bomb)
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
    if !result.valid() || !result.valid_extra(extra) {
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
    Some((result, resolved, extra))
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
    pub extras: Extras,
    pub healing_curve: Option<HealingCurve>,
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
    healing_curve: Option<HealingCurve>,
) -> (Compiled, [Category; 2]) {
    let mut numeric = Category::new("passive_rule_inputs");
    let mut links = Category::new("item_grant_links");
    let mut out = Compiled {
        healing_curve,
        ..Compiled::default()
    };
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
    let has_healing_curve = healing_curve.is_some();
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
                |index| passive_param(&power, index, has_healing_curve),
                |skill_name| {
                    class_actives
                        .get(&(class, skill_name.to_owned()))
                        .copied()
                        .flatten()
                },
            )
            .filter(|(r, _, _)| {
                !matches!(r.kind, Kind::PrimaryHatred | Kind::PrimaryWrath)
                    || generators.contains(&class)
            })
        })();
        numeric.add(value.is_some(), || id.to_string());
        if let Some((v, tgts, ext)) = value {
            out.rules.insert(id, v);
            if !tgts.is_empty() {
                out.targets.insert(id, tgts);
            }
            if v.kind.needs_extra() {
                out.extras.insert(id, ext);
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
    pub(crate) fn set_passive_extras(&mut self, extras: &Extras) {
        let mut bytes = Vec::with_capacity(8 + extras.len() * EXTRA_STRIDE);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(extras.len() as u32).to_le_bytes());
        for (&passive_id, &[e0, e1]) in extras {
            bytes.extend_from_slice(&passive_id.to_le_bytes());
            bytes.extend_from_slice(&e0.to_le_bytes());
            bytes.extend_from_slice(&e1.to_le_bytes());
        }
        self.set_section(EXTRA_TAG, bytes);
    }
    pub fn passive_extras(&self) -> Result<Extras, String> {
        let Some(b) = self.section(EXTRA_TAG) else {
            return Ok(Extras::new());
        };
        decode_extras(b).ok_or_else(|| "invalid PSKE section".into())
    }
    pub(crate) fn set_healing_curve(&mut self, curve: Option<&HealingCurve>) {
        let Some(curve) = curve else {
            return;
        };
        let mut bytes = Vec::with_capacity(8 + curve.len() * 4);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(curve.len() as u32).to_le_bytes());
        for &v in curve {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.set_section(HEALING_TAG, bytes);
    }
    pub fn healing_curve(&self) -> Result<Option<HealingCurve>, String> {
        let Some(b) = self.section(HEALING_TAG) else {
            return Ok(None);
        };
        decode_healing_curve(b)
            .map(Some)
            .ok_or_else(|| "invalid HCUR section".into())
    }
}
fn decode_healing_curve(bytes: &[u8]) -> Option<HealingCurve> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (cells, tail) = body.as_chunks::<4>();
    if !tail.is_empty()
        || header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != 70
        || cells.len() != 70
    {
        return None;
    }
    let mut out = [0.0f32; 70];
    for (slot, raw) in out.iter_mut().zip(cells) {
        let v = f32::from_le_bytes(*raw);
        if !v.is_finite() || v <= 0. {
            return None;
        }
        *slot = v;
    }
    Some(out)
}
fn decode_extras(bytes: &[u8]) -> Option<Extras> {
    let (header, body) = bytes.split_at_checked(8)?;
    let (rows, tail) = body.as_chunks::<EXTRA_STRIDE>();
    if !tail.is_empty()
        || header[..4] != 1u32.to_le_bytes()
        || u32::from_le_bytes(header[4..].try_into().ok()?) as usize != rows.len()
    {
        return None;
    }
    let mut out = Extras::new();
    for row in rows {
        let passive_id = i32::from_le_bytes(row[..4].try_into().ok()?);
        let e0 = f32::from_le_bytes(row[4..8].try_into().ok()?);
        let e1 = f32::from_le_bytes(row[8..12].try_into().ok()?);
        if passive_id <= 0
            || !e0.is_finite()
            || !e1.is_finite()
            || e0 < 0.
            || e1 < 0.
            || out.insert(passive_id, [e0, e1]).is_some()
        {
            return None;
        }
    }
    Some(out)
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
            || group > 2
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
        assert_eq!(passive_value(&make("(sLevel ? 1 : 0)"), 2), Some(1.0));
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
                    1 => Some(Param::Scalar(0.34)),
                    3 => Some(Param::Scalar(0.12)),
                    _ => None,
                },
                no_skill,
            )
            .map(|(r, _, _)| r)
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
                        Some(Param::Scalar(25.))
                    } else {
                        Some(Param::Scalar(0.1))
                    }
                },
                no_skill,
            )
            .map(|(r, _, _)| r)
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
                    7 => Some(Param::Scalar(15.)),
                    3 => Some(Param::Scalar(0.3)),
                    _ => None,
                },
                |_| None,
            )
            .map(|(r, _, _)| r)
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
        bad_group[12] = 3;
        assert!(decode_targets(&bad_group).is_none());
        let mut dup = tb.to_vec();
        let first_row = dup[8..17].to_vec();
        dup[17..26].copy_from_slice(&first_row);
        assert!(decode_targets(&dup).is_none());

        assert!(c.passive_extras().unwrap().is_empty());
        let exts = Extras::from([(156484, [60.0, 0.0]), (217819, [3.0, 60.0])]);
        c.set_passive_extras(&exts);
        assert_eq!(c.passive_extras().unwrap(), exts);
        let eb = c.section(EXTRA_TAG).unwrap();
        assert!(decode_extras(&eb[..eb.len() - 4]).is_none());
        let mut neg = eb.to_vec();
        neg[12..16].copy_from_slice(&(-1.0f32).to_le_bytes());
        assert!(decode_extras(&neg).is_none());

        assert!(c.healing_curve().unwrap().is_none());
        let mut curve = [0.0f32; 70];
        for (i, slot) in curve.iter_mut().enumerate() {
            *slot = (i as f32 + 1.) * 390.;
        }
        c.set_healing_curve(Some(&curve));
        assert_eq!(c.healing_curve().unwrap(), Some(curve));
        let hb = c.section(HEALING_TAG).unwrap();
        assert_eq!(hb.len(), 8 + 70 * 4);
        assert!(decode_healing_curve(&hb[..hb.len() - 4]).is_none());
        let mut bad_cell = hb.to_vec();
        bad_cell[8..12].copy_from_slice(&0.0f32.to_le_bytes());
        assert!(decode_healing_curve(&bad_cell).is_none());
    }

    #[test]
    fn on_hit_and_cull_templates_parse_exact_zhcn_units() {
        let no_skill = |_: &str| -> Option<i32> { None };
        let cull = rule(
            "对被减速或陷入寒冷敌人所造成的伤害提高{c_green}[{ScriptFormula0}*100%]%{/c_green}。",
            HeroClass::DemonHunter,
            |i| (i == 0).then_some(Param::Scalar(0.2)),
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
            |i| [0.8, 2.].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.2, 4.].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.15, 1.5].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [2., 0.8].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.25, 5.].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.2, 4.].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [20., 2.5].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.2, 10.].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| (i == 2).then_some(Param::Scalar(0.4)),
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
            |i| (i == 1).then_some(Param::Scalar(30.)),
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
            |i| [0.3, 5., 0.3].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.3, 5., 0.2].get(usize::from(i)).copied().map(Param::Scalar),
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
        let (ts_rule, ts_tgts, _) = rule(
            "惩罚、盾牌猛击和祝福之盾的伤害提高 {c_green}[{Script Formula 0} * 100]%{/c_green} 。\n\n盾闪的冷却时间缩短 {c_green}[{Script Formula 1} * 100]%{/c_green} 。",
            HeroClass::Crusader,
            |i| [0.2, 0.3].get(usize::from(i)).copied().map(Param::Scalar),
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
            |i| [0.2, 0.3].get(usize::from(i)).copied().map(Param::Scalar),
            |name| (name != "盾闪").then(|| skills.get(name).copied()).flatten(),
        )
        .is_none());
        let (cotd_rule, cotd_tgts, _) = rule(
            "号令骸骨的精魂消耗和号令傀儡的冷却时间降低 {c_green}[{Script Formula 0}*100]%{/c_green} 。",
            HeroClass::Necromancer,
            |i| (i == 0).then_some(Param::Scalar(0.3)),
            |name| skills.get(name).copied(),
        )
        .unwrap();
        assert_eq!(
            (cotd_rule.kind, cotd_rule.value, cotd_rule.secondary),
            (Kind::SkillCostAndCooldown, 0.3, 0.)
        );
        assert_eq!(cotd_tgts, vec![(0, 453801), (1, 451537)]);

        // Awareness product-of-formulas and Indestructible multi-param + Healing curve.
        let (aware_rule, _, aware_ext) = rule(
            "当你受到致命伤害时不会死亡，而会隐形 {c_green}{Script Formula 0}{/c_green} 秒，并恢复生命值上限的 {c_green}[{Script Formula 0}*{Script Formula 1}*100]%{/c_green} 。\n\n该效果每 {c_green}{Script Formula 2}{/c_green} 秒只能触发一次。",
            HeroClass::DemonHunter,
            |i| [2.0, 0.25, 60.0].get(usize::from(i)).copied().map(Param::Scalar),
            no_skill,
        )
        .unwrap();
        assert_eq!(
            (
                aware_rule.kind,
                aware_rule.value,
                aware_rule.secondary,
                aware_ext
            ),
            (Kind::CheatDeathAwareness, 0.5, 2.0, [60.0, 0.0])
        );
        let (ind_rule, _, ind_ext) = rule(
            "当你受到致命伤害时，会对伤害免疫，并且造成的伤害提高 {c_green}[{Script Formula 0} * 100]%{/c_green} ，同时每次消灭获得 {c_green}{Script Formula 1}{/c_green} 点生命值，持续 {c_green}{Script Formula 2}{/c_green} 秒。\n\n该效果每 {c_green}{Script Formula 3}{/c_green} 秒只能生效一次。",
            HeroClass::Crusader,
            |i| match i {
                0 => Some(Param::Scalar(0.35)),
                1 => Some(Param::HealingCoeff(0.2)),
                2 => Some(Param::Scalar(5.0)),
                3 => Some(Param::Scalar(60.0)),
                _ => None,
            },
            no_skill,
        )
        .unwrap();
        assert_eq!(
            (ind_rule.kind, ind_rule.value, ind_rule.secondary, ind_ext),
            (Kind::CheatDeathIndestructible, 0.35, 0.2, [5.0, 60.0])
        );

        // Healing-curve templates require HealingCoeff and reject plain scalars.
        let trans = rule(
            "你所消耗的每1点内力，都可为你恢复 {c_green}[{Script Formula 0}]{/c_green} 点生命值。\n\n治疗量的加成为生命球治疗加成的 {c_green}[{Script Formula 1}|1| * 100]%{/c_green} 。",
            HeroClass::Monk,
            |i| match i {
                0 => Some(Param::HealingCoeff(0.0008)),
                1 => Some(Param::Scalar(0.004)),
                _ => None,
            },
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (trans.kind, trans.value, trans.secondary),
            (Kind::ResourceSpentHeal, 0.0008, 0.004)
        );
        assert!(rule(
            "每当你成功格挡时，都可获得 {c_green}{Script Formula 0}{/c_green} 点生命值。",
            HeroClass::Crusader,
            |i| (i == 0).then_some(Param::Scalar(0.03)),
            no_skill,
        )
        .is_none());
        let renewal = rule(
            "每当你成功格挡时，都可获得 {c_green}{Script Formula 0}{/c_green} 点生命值。",
            HeroClass::Crusader,
            |i| (i == 0).then_some(Param::HealingCoeff(0.03)),
            no_skill,
        )
        .unwrap()
        .0;
        assert_eq!(
            (renewal.kind, renewal.value, renewal.secondary),
            (Kind::BlockHeal, 0.03, 0.)
        );
    }
}
