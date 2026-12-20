//! Generic power archetypes: every monster skill is executed by a small set of
//! data-parameterized components instead of per-skill code.
//!
//! Classification uses the power's own tag map (attack range, movement distance, animation
//! tag) plus the verbs in its record name; parameters come from the tag map.

use opend3_formats::casc::CascArchive;
use opend3_formats::power::{Power, TagValue};
use opend3_sim::combat::PowerParams;

/// Attack range formula (`3` melee, `35` projectiles, `60` hooks).
pub const TAG_RANGE: u32 = 0x050850;
/// Attack / cast time formula.
pub const TAG_ATTACK_TIME: u32 = 0x050860;
/// Movement distance formula (teleports, charges, hooks).
pub const TAG_MOVE_DISTANCE: u32 = 0x050440;
/// Movement flag. Also present on some ranged and melee attacks.
pub const TAG_IS_MOVEMENT: u32 = 0x050430;
/// Animation tag played while casting.
pub const TAG_ANIM: u32 = 0x040200;
/// Cooldown formula.
pub const TAG_COOLDOWN: u32 = 0x098001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PowerArchetype {
    /// Strike targets in front within range.
    Melee = 0,
    /// Launch a projectile toward the target.
    Projectile = 1,
    /// Damage everything around the caster (whirlwind, nova, slam, explosion).
    AreaBurst = 2,
    /// Spawn minions.
    Summon = 3,
    /// Reposition: teleport, charge, leap, hook.
    Movement = 4,
    /// Lingering damage zone at the target (fire floor, poison pool, meteor).
    Hazard = 5,
    /// Self or ally effect (shield, heal, frenzy, enrage).
    Buff = 6,
    /// Fires when the owner dies.
    OnDeath = 7,
}

impl PowerArchetype {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Melee,
            1 => Self::Projectile,
            2 => Self::AreaBurst,
            3 => Self::Summon,
            4 => Self::Movement,
            5 => Self::Hazard,
            6 => Self::Buff,
            7 => Self::OnDeath,
            _ => return None,
        })
    }
}

/// A classified power with the parameters its component needs.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerSpec {
    pub sno: i32,
    pub params: PowerParams,
    pub archetype: PowerArchetype,
    /// Reach in world units.
    pub range: f32,
    /// Movement distance for [`PowerArchetype::Movement`].
    pub distance: f32,
    /// Seconds between uses.
    pub cooldown: f32,
    /// Animation tag (`-1` when none).
    pub anim_tag: i32,
}

/// Evaluate products with one known scalar. Reject tables, unknown variables,
/// sums and multiple damage terms instead of treating them as zero.
fn coefficient(expr: &str, symbol: &str) -> Option<f32> {
    let mut seen = false;
    let mut factor = 1.0f32;
    for s in expr.split('*').map(str::trim) {
        if s == symbol && !seen {
            seen = true;
        } else {
            factor *= s.parse::<f32>().ok()?;
        }
    }
    (seen && factor.is_finite() && factor > 0.).then_some(factor)
}

fn parameters(p: &Power, distance: f32) -> PowerParams {
    // Normalize the two speed inputs to the simulator's base animation rate.
    let rate = p
        .find_formula(TAG_ATTACK_TIME)
        .and_then(|s| {
            coefficient(s, "Casting_Speed_Total")
                .or_else(|| coefficient(s, "Attacks_Per_Second_Total"))
        })
        .or_else(|| formula_number(p, TAG_ATTACK_TIME))
        .unwrap_or_default();
    let formulas = p.formulas();
    let mut damage_terms = formulas
        .iter()
        .filter(|(id, text)| (0x41100..0x41300).contains(id) && text.contains("mDamageMin"));
    let mut params = PowerParams {
        rate,
        distance,
        tick: formula_number(p, 0x0508ff).unwrap_or_default(),
        ..Default::default()
    };
    if let Some((_, text)) = damage_terms.next() {
        if damage_terms.next().is_none() {
            for (index, name) in [
                "Physical",
                "Fire",
                "Lightning",
                "Cold",
                "Poison",
                "Arcane",
                "Holy",
            ]
            .iter()
            .enumerate()
            {
                if let Some(scale) = coefficient(text, &format!("mDamageMin#{name}")) {
                    params.element = Some(index as u8);
                    params.damage = scale;
                    break;
                }
            }
            if let Some(scale) = coefficient(text, "mDamageMin") {
                params.damage = scale;
            }
        }
    }
    params
}

fn formula_number(p: &Power, id: u32) -> Option<f32> {
    p.general_tags
        .iter()
        .find_map(|t| match &t.value {
            TagValue::Formula { text, .. } if t.id == id => text.trim().parse::<f32>().ok(),
            TagValue::Float(v) if t.id == id => Some(*v),
            TagValue::Int(v) if t.id == id => Some(*v as f32),
            _ => None,
        })
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn has_word(tokens: &[String], words: &[&str]) -> bool {
    tokens.iter().any(|t| words.contains(&t.as_str()))
}

/// Lower-case words of a power name, splitting `_` and camelCase.
fn name_tokens(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let b = piece.as_bytes();
        let mut start = 0;
        for i in 1..b.len() {
            if b[i].is_ascii_uppercase()
                && (b[i - 1].is_ascii_lowercase() || b[i - 1].is_ascii_digit())
            {
                out.push(piece[start..i].to_ascii_lowercase());
                start = i;
            }
        }
        if start < piece.len() {
            out.push(piece[start..].to_ascii_lowercase());
        }
    }
    out
}

/// Navigation directives and presentation-only records are identified from
/// their names alone, independent of successful parsing or classification.
pub(super) fn presentation_or_ai(name: &str) -> bool {
    let toks = name_tokens(name);
    toks.first().is_some_and(|t| t == "ai")
        || has_word(
            &toks,
            &[
                "laugh",
                "cleanup",
                "taunt",
                "emote",
                "dialog",
                "cinematic",
                "intro",
                "idle",
                "visual",
                "sound",
                "turning",
            ],
        )
        || name.ends_with("_GetHit")
}

/// Unrecognized, passive and presentation records are not active attacks.
pub fn classify_power(name: &str, p: &Power) -> Option<PowerSpec> {
    let toks = name_tokens(name);
    if presentation_or_ai(name) || has_word(&toks, &["passive"]) || name.ends_with("_CanTransform")
    {
        return None;
    }
    let range = formula_number(p, TAG_RANGE).unwrap_or(0.0);
    let distance = formula_number(p, TAG_MOVE_DISTANCE).unwrap_or(0.0);
    let anim_tag = p.find_i32(TAG_ANIM).unwrap_or(-1);
    let has = |words: &[&str]| has_word(&toks, words);
    // The casting range/approach flags are shared across skills. Prefer explicit
    // actions and animation tags. Owner words like Summoner or DeathMaiden must
    // not turn a projectile or a slam into a summon or death trigger.
    let archetype = if name.to_ascii_lowercase().ends_with("death") || anim_tag == 0x11010 {
        PowerArchetype::OnDeath
    } else if has(&[
        "summon",
        "spawn",
        "raise",
        "resurrect",
        "revive",
        "minion",
        "egg",
        "birth",
        "clones",
        "loogiespawn",
    ]) {
        PowerArchetype::Summon
    } else if has(&[
        "teleport", "charge", "leap", "jump", "dash", "hook", "grapple", "burrow", "blink",
        "dodge", "sprint", "escape", "vanish", "portal", "grab", "kamikaze",
    ]) || name.ends_with("_RunAway")
    {
        PowerArchetype::Movement
    } else if has(&[
        "shield",
        "heal",
        "frenzy",
        "enrage",
        "buff",
        "aura",
        "haste",
        "armor",
        "reflect",
        "empower",
        "shout",
        "bandage",
        "transform",
        "inspire",
        "guardian",
        "loyalty",
        "mind",
        "reduction",
        "hysteria",
        "amplify",
    ]) {
        PowerArchetype::Buff
    } else if (has(&["damage"])
        && formula_number(p, 0x0508ff).is_some_and(|tick| tick > 0.0)
        && p.formulas()
            .iter()
            .any(|(_, text)| text.contains("mDamageMin")))
        || has(&[
            "floor", "panel", "pool", "meteor", "trap", "ground", "cloud", "lava", "rain", "zone",
            "mine", "twister", "collapse", "corpses", "web", "spikes", "earth", "wreath", "gas",
        ])
    {
        PowerArchetype::Hazard
    } else if has(&[
        "whirlwind",
        "nova",
        "slam",
        "stomp",
        "explode",
        "explosion",
        "shockwave",
        "quake",
        "aoe",
        "spin",
        "smash",
        "blast",
        "burst",
        "ring",
        "vortex",
        "overpower",
        "scream",
        "push",
    ]) {
        PowerArchetype::AreaBurst
    } else if has(&[
        "projectile",
        "ranged",
        "missile",
        "arrow",
        "bolt",
        "spit",
        "throw",
        "spear",
        "orb",
        "beam",
        "laser",
        "shot",
        "volley",
        "boulder",
        "cannonball",
        "globe",
        "breath",
        "siphon",
    ]) || anim_tag == 0x110d0
    {
        PowerArchetype::Projectile
    } else if has(&["melee", "cleave", "bite", "claw", "swing", "hit", "strike"])
        || anim_tag == 0x11090
    {
        PowerArchetype::Melee
    } else if p.find_i32(TAG_IS_MOVEMENT) == Some(1) && distance > 0.0 {
        PowerArchetype::Movement
    } else if range > 15.0 {
        PowerArchetype::Projectile
    } else if range > 0.0 && anim_tag > 0 {
        PowerArchetype::Melee
    } else {
        // No evidence for a component. Do not silently invent a melee hit.
        return None;
    };
    let range = match archetype {
        PowerArchetype::Projectile => range.max(25.0),
        PowerArchetype::Melee => range.clamp(3.0, 15.0) + 4.0,
        PowerArchetype::Movement => distance.max(range).max(20.0),
        _ => range.max(10.0),
    };
    let cooldown = formula_number(p, TAG_COOLDOWN).unwrap_or(match archetype {
        PowerArchetype::Melee | PowerArchetype::Projectile => 0.0,
        PowerArchetype::Summon => 12.0,
        PowerArchetype::Movement => 8.0,
        _ => 6.0,
    });
    Some(PowerSpec {
        sno: 0,
        params: parameters(p, distance),
        archetype,
        range,
        distance,
        cooldown,
        anim_tag,
    })
}

/// `Ok(Some)` for a power a component runs, `Ok(None)` for cosmetic, AI-only or
/// unrecognized records, `Err` when the record cannot be read.
pub fn resolve(arc: &CascArchive, power_sno: i32) -> Result<Option<PowerSpec>, String> {
    let raw = arc.read_sno(power_sno).map_err(|e| e.to_string())?;
    let p = Power::parse(&raw).map_err(|e| e.to_string())?;
    let name = arc.sno_name(power_sno).unwrap_or(&p.name);
    Ok(classify_power(name, &p).map(|mut s| {
        s.sno = power_sno;
        s
    }))
}

/// Read and classify a power SNO.
pub fn classify(arc: &CascArchive, power_sno: i32) -> Option<PowerSpec> {
    resolve(arc, power_sno).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(tags: Vec<(u32, TagValue)>) -> Power {
        Power {
            secondary_resource: None,
            version: 0,
            sno_id: 1,
            name: String::new(),
            icon_normal: -1,
            icon_mouseover: -1,
            icon_inactive: -1,
            general_tags: tags
                .into_iter()
                .map(|(id, value)| opend3_formats::power::TagEntry { id, value })
                .collect(),
            rune_tags: Default::default(),
            extra_tag_count: 0,
        }
    }

    fn f(text: &str) -> TagValue {
        TagValue::Formula {
            text: text.into(),
            bytecode_len: 0,
        }
    }

    #[test]
    fn owner_and_approach_tags_do_not_override_actions() {
        let shot = power(vec![
            (TAG_RANGE, f("35")),
            (TAG_MOVE_DISTANCE, f("10")),
            (TAG_IS_MOVEMENT, TagValue::Int(1)),
            (TAG_ANIM, TagValue::Int(0x110d0)),
        ]);
        let spec = classify_power("StoneSummoner_Projectile", &shot).unwrap();
        assert_eq!(spec.archetype, PowerArchetype::Projectile);
        assert_eq!(spec.range, 35.0);
        assert_eq!(
            classify_power("DeathFlower_Slam", &power(vec![]))
                .unwrap()
                .archetype,
            PowerArchetype::AreaBurst
        );
        assert_eq!(
            classify_power("StoneSummoner_Shield", &power(vec![]))
                .unwrap()
                .archetype,
            PowerArchetype::Buff
        );
        assert_eq!(
            classify_power("StoneKeeper_Phase2Buff", &power(vec![]))
                .unwrap()
                .archetype,
            PowerArchetype::Buff
        );
        assert!(classify_power("AI_RunNearby", &shot).is_none());
        assert!(classify_power("Unknown", &power(vec![])).is_none());
    }

    #[test]
    fn evaluates_only_unambiguous_monster_coefficients() {
        let p = power(vec![
            (TAG_ATTACK_TIME, f("1.25 * Casting_Speed_Total")),
            (0x41120, f("mDamageMin#Poison * 0.25")),
            (0x0508ff, f("0.3")),
        ]);
        let params = parameters(&p, 4.);
        assert_eq!(
            params,
            PowerParams {
                rate: 1.25,
                damage: 0.25,
                element: Some(4),
                tick: 0.3,
                distance: 4.
            }
        );
        let p = power(vec![
            (0x41100, f("mDamageMin#Fire")),
            (0x41110, f("mDamageMin#Fire * 2")),
        ]);
        assert_eq!(parameters(&p, 0.).damage, 0.);
        assert_eq!(coefficient("mDamageMin * table(foo)", "mDamageMin"), None);
        assert_eq!(coefficient("0.4 * mDamageMin", "mDamageMin"), Some(0.4));
    }

    #[test]
    fn ongoing_damage_requires_a_positive_interval_and_damage_expression() {
        let p = power(vec![
            (0x0508ff, f("0.2")),
            (0x041100, f("mDamageMin * 0.1")),
        ]);
        assert_eq!(
            classify_power("Field_Damage", &p).unwrap().archetype,
            PowerArchetype::Hazard
        );
        assert!(classify_power("Field_Damage", &power(vec![])).is_none());
        assert!(presentation_or_ai("Guide_PlayAlertSound"));
        assert!(!presentation_or_ai("Field_Unknown"));
    }

    #[test]
    fn invalid_numeric_tags_do_not_reach_simulation() {
        let p = power(vec![
            (TAG_RANGE, f("NaN")),
            (TAG_MOVE_DISTANCE, TagValue::Float(f32::INFINITY)),
            (TAG_COOLDOWN, f("-3")),
        ]);
        let spec = classify_power("Warden_Dash", &p).unwrap();
        assert_eq!((spec.range, spec.distance, spec.cooldown), (20.0, 0.0, 8.0));
    }

    #[test]
    fn classifies_by_tags_and_names() {
        let melee = power(vec![(TAG_RANGE, f("3"))]);
        assert_eq!(
            classify_power("Weapon_Melee_Instant", &melee)
                .unwrap()
                .archetype,
            PowerArchetype::Melee
        );
        let ranged = power(vec![(TAG_RANGE, f("35"))]);
        assert_eq!(
            classify_power("Monster_Ranged_Projectile", &ranged)
                .unwrap()
                .archetype,
            PowerArchetype::Projectile
        );
        let tele = power(vec![
            (TAG_IS_MOVEMENT, TagValue::Int(1)),
            (TAG_MOVE_DISTANCE, f("30")),
        ]);
        let t = classify_power("SkeletonKing_Teleport", &tele).unwrap();
        assert_eq!(t.archetype, PowerArchetype::Movement);
        assert_eq!(t.range, 30.0);
        assert_eq!(
            classify_power("SkeletonKing_Summon_Skeleton", &power(vec![]))
                .unwrap()
                .archetype,
            PowerArchetype::Summon
        );
        assert_eq!(
            classify_power(
                "SkeletonKing_Whirlwind",
                &power(vec![(TAG_RANGE, f("100"))])
            )
            .unwrap()
            .archetype,
            PowerArchetype::AreaBurst
        );
        assert_eq!(
            classify_power("Butcher_FloorPanelFire", &power(vec![]))
                .unwrap()
                .archetype,
            PowerArchetype::Hazard
        );
        assert!(classify_power("Laugh_SkeletonKing", &power(vec![])).is_none());
        assert!(classify_power("CleanupSummons_OnDeath", &power(vec![])).is_none());
    }
}
