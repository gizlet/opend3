//! Generic power archetypes: every monster skill is executed by a small set of
//! data-parameterized components instead of per-skill code.
//!
//! Classification uses the power's own tag map (attack range, movement distance, animation
//! tag) plus the verbs in its record name; parameters come from the tag map.

use opend3_formats::casc::CascArchive;
use opend3_formats::power::{Power, TagValue};

/// Attack range formula (`3` melee, `35` projectiles, `60` hooks).
pub const TAG_RANGE: u32 = 0x050850;
/// Attack / cast time formula.
pub const TAG_ATTACK_TIME: u32 = 0x050860;
/// Movement distance formula (teleports, charges, hooks).
pub const TAG_MOVE_DISTANCE: u32 = 0x050440;
/// Movement power flag.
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

fn formula_number(p: &Power, id: u32) -> Option<f32> {
    p.general_tags.iter().find_map(|t| match &t.value {
        TagValue::Formula { text, .. } if t.id == id => text.trim().parse::<f32>().ok(),
        TagValue::Float(v) if t.id == id => Some(*v),
        TagValue::Int(v) if t.id == id => Some(*v as f32),
        _ => None,
    })
}

fn has_word(tokens: &[String], words: &[&str]) -> bool {
    tokens.iter().any(|t| {
        words
            .iter()
            .any(|w| t == w || (w.len() >= 5 && t.starts_with(w)))
    })
}

/// Lower-case words of a power name, splitting `_` and camelCase.
fn name_tokens(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let b = piece.as_bytes();
        let mut start = 0;
        for i in 1..b.len() {
            if b[i].is_ascii_uppercase() && b[i - 1].is_ascii_lowercase() {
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

/// Classify a parsed power. `None` for powers with no gameplay effect a component can run
/// (pure cosmetics, laughs, cleanup triggers).
pub fn classify_power(name: &str, p: &Power) -> Option<PowerSpec> {
    let toks = name_tokens(name);
    if has_word(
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
        ],
    ) {
        return None;
    }
    let range = formula_number(p, TAG_RANGE).unwrap_or(0.0);
    let distance = formula_number(p, TAG_MOVE_DISTANCE).unwrap_or(0.0);
    let is_move = p.find_i32(TAG_IS_MOVEMENT).unwrap_or(0) != 0;
    let archetype = if has_word(&toks, &["ondeath", "death", "corpse"]) {
        PowerArchetype::OnDeath
    } else if has_word(
        &toks,
        &["summon", "spawn", "raise", "minion", "egg", "birth"],
    ) {
        PowerArchetype::Summon
    } else if is_move
        || distance > 0.0
        || has_word(
            &toks,
            &[
                "teleport", "charge", "leap", "jump", "dash", "hook", "grapple", "burrow", "blink",
            ],
        )
    {
        PowerArchetype::Movement
    } else if has_word(
        &toks,
        &[
            "shield", "heal", "frenzy", "enrage", "buff", "aura", "haste", "armor", "reflect",
        ],
    ) {
        PowerArchetype::Buff
    } else if has_word(
        &toks,
        &[
            "floor", "panel", "pool", "meteor", "trap", "ground", "cloud", "lava", "rain", "zone",
        ],
    ) {
        PowerArchetype::Hazard
    } else if has_word(
        &toks,
        &[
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
        ],
    ) {
        PowerArchetype::AreaBurst
    } else if range > 15.0
        || has_word(
            &toks,
            &[
                "projectile",
                "ranged",
                "missile",
                "arrow",
                "bolt",
                "spit",
                "throw",
                "spear",
                "orb",
            ],
        )
    {
        PowerArchetype::Projectile
    } else {
        PowerArchetype::Melee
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
        archetype,
        range,
        distance,
        cooldown,
        anim_tag: p.find_i32(TAG_ANIM).unwrap_or(-1),
    })
}

/// `Ok(Some)` for a power a component runs, `Ok(None)` for a cosmetic power (handled by
/// playing nothing), `Err` when the record cannot be read.
pub fn resolve(arc: &CascArchive, power_sno: i32) -> Result<Option<PowerSpec>, String> {
    let raw = arc.read_sno(power_sno).map_err(|e| e.to_string())?;
    let p = Power::parse(&raw).map_err(|e| e.to_string())?;
    let name = arc
        .sno_name(power_sno)
        .unwrap_or(p.name.as_str())
        .to_string();
    Ok(classify_power(&name, &p).map(|mut s| {
        s.sno = power_sno;
        s
    }))
}

/// Read and classify a power SNO.
pub fn classify(arc: &CascArchive, power_sno: i32) -> Option<PowerSpec> {
    let raw = arc.read_sno(power_sno).ok()?;
    let p = Power::parse(&raw).ok()?;
    let name = arc
        .sno_name(power_sno)
        .unwrap_or(p.name.as_str())
        .to_string();
    let mut spec = classify_power(&name, &p)?;
    spec.sno = power_sno;
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(tags: Vec<(u32, TagValue)>) -> Power {
        Power {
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
