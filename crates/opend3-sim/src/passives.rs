//! Fully linked numeric passives. Class and item ownership are checked before
//! a rule is applied. Percentages here are fractions, not display points.
use crate::items::DerivedStats;
use crate::skills::HeroClass;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reduction,
    Cooldown,
    NonPhysical,
    Thorns,
    ArmorThorns,
    MaxEssence,
    FuryRegen,
    WrathOnBlock,
    Close,
    Distant,
    Wounded,
    Healthy,
    IsolatedCrit,
    ShieldGuard,
    ColdTarget,
    DisabledTarget,
    NearbyRegen,
    GemStrength,
    PrimaryHatred,
    PrimaryWrath,
}

impl Kind {
    pub const ALL: [Self; 20] = [
        Self::Reduction,
        Self::Cooldown,
        Self::NonPhysical,
        Self::Thorns,
        Self::ArmorThorns,
        Self::MaxEssence,
        Self::FuryRegen,
        Self::WrathOnBlock,
        Self::Close,
        Self::Distant,
        Self::Wounded,
        Self::Healthy,
        Self::IsolatedCrit,
        Self::ShieldGuard,
        Self::ColdTarget,
        Self::DisabledTarget,
        Self::NearbyRegen,
        Self::GemStrength,
        Self::PrimaryHatred,
        Self::PrimaryWrath,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub class: HeroClass,
    pub kind: Kind,
    pub value: f32,
    pub secondary: f32,
    /// Optional ItemPassive Power that grants this hero passive.
    pub grant: Option<i32>,
}

impl Rule {
    pub fn valid(self) -> bool {
        let Self {
            class,
            kind,
            value: v,
            secondary: s,
            grant,
        } = self;
        if !v.is_finite() || !s.is_finite() || v <= 0. || grant.is_some_and(|id| id <= 0) {
            return false;
        }
        match kind {
            Kind::Reduction | Kind::Cooldown | Kind::NonPhysical => v < 1. && s == 0.,
            Kind::Thorns => v <= 10. && s == 0.,
            Kind::ArmorThorns => v <= 1. && s > 0. && s <= 10.,
            Kind::MaxEssence => class == HeroClass::Necromancer && v <= 1000. && s == 0.,
            Kind::FuryRegen => class == HeroClass::Barbarian && v <= 100. && s == 1.,
            Kind::WrathOnBlock => class == HeroClass::Crusader && v <= 100. && s == 0.,
            Kind::PrimaryHatred => class == HeroClass::DemonHunter && v <= 100. && s == 0.,
            Kind::PrimaryWrath => class == HeroClass::Crusader && v <= 100. && s > 0. && s <= 1000.,
            Kind::Close | Kind::Distant => v <= 5. && s > 0. && s <= 200.,
            Kind::Wounded | Kind::Healthy => v <= 5. && s > 0. && s < 1.,
            Kind::IsolatedCrit => v <= 1. && s > 0. && s <= 200.,
            Kind::ShieldGuard => class == HeroClass::Barbarian && v < 1. && s > 0. && s < 1.,
            Kind::ColdTarget => class == HeroClass::Wizard && v <= 1. && s == 0.,
            Kind::DisabledTarget => class == HeroClass::Monk && v <= 1. && s == 0.,
            Kind::GemStrength => class == HeroClass::Crusader && v <= 1. && s == 0.,
            Kind::NearbyRegen => class == HeroClass::Necromancer && v <= 1. && s > 0. && s <= 200.,
        }
    }

    pub(crate) fn apply(self, stats: &mut DerivedStats) {
        let Self {
            kind,
            value: v,
            secondary: s,
            ..
        } = self;
        match kind {
            Kind::Reduction => stats.damage_reduction = combine(stats.damage_reduction, v),
            Kind::Cooldown => stats.cooldown_reduction = combine(stats.cooldown_reduction, v),
            Kind::NonPhysical => {
                for x in &mut stats.element_reduction[1..] {
                    *x = combine(*x, v);
                }
            }
            Kind::Thorns | Kind::ArmorThorns => {
                let bonus = if kind == Kind::ArmorThorns {
                    stats.armor *= 1. + v;
                    s
                } else {
                    v
                };
                stats.thorns *= 1. + bonus;
                stats.fire_thorns *= 1. + bonus;
                stats.holy_thorns *= 1. + bonus;
            }
            Kind::MaxEssence => stats.resources[8].max += v,
            Kind::FuryRegen => stats.passives.fury_per_second = Some(v),
            Kind::WrathOnBlock => stats.passives.wrath_on_block += v,
            Kind::PrimaryHatred => stats.passives.primary_hatred += v,
            Kind::PrimaryWrath => {
                stats.passives.primary_wrath += v;
                stats.resources[7].max += s;
            }
            Kind::Close => stats.passives.close = Some((s * s, v)),
            Kind::Distant => stats.passives.distant = Some((s * s, v)),
            Kind::Wounded => stats.passives.wounded = Some((s, v)),
            Kind::Healthy => stats.passives.healthy = Some((s, v)),
            Kind::IsolatedCrit => stats.passives.isolated_crit = Some((s * s, v)),
            Kind::ShieldGuard => {
                // Only an active offhand with the complete shield prefix counts.
                if stats.shield_block.is_some() {
                    stats.damage_reduction = combine(stats.damage_reduction, v);
                    stats.resource_cost_reduction = combine(stats.resource_cost_reduction, s);
                }
            }
            Kind::ColdTarget => stats.passives.cold_target = v,
            Kind::DisabledTarget => stats.passives.disabled_target = v,
            // Applied before deriving damage and armor from the primary stat.
            Kind::GemStrength => {}
            Kind::NearbyRegen => stats.passives.nearby_regen = Some((s * s, v)),
        }
    }

    pub fn description(self) -> String {
        let v = self.value;
        let s = self.secondary;
        let pct = v * 100.;
        match self.kind {
            Kind::Reduction => format!("承受伤害降低 {pct:.1}%"),
            Kind::Cooldown => format!("冷却时间减少 {pct:.1}%"),
            Kind::NonPhysical => format!("非物理伤害减免 {pct:.1}%"),
            Kind::Thorns => format!("荆棘伤害 +{pct:.1}%"),
            Kind::ArmorThorns => format!("护甲 +{pct:.1}%，荆棘伤害 +{:.1}%", s * 100.),
            Kind::MaxEssence => format!("精魂上限 +{v}"),
            Kind::FuryRegen => format!("停止怒气衰减，每秒回复 {v} 点"),
            Kind::WrathOnBlock => format!("成功格挡时回复 {v} 点圣怒"),
            Kind::PrimaryHatred => format!("主要技能额外生成 {v} 点憎恨"),
            Kind::PrimaryWrath => format!("主要技能额外生成 {v} 点圣怒，圣怒上限 +{s}"),
            Kind::Close => format!("{s} 码内伤害 +{pct:.1}%"),
            Kind::Distant => format!("超过 {s} 码时伤害 +{pct:.1}%"),
            Kind::Wounded => format!("敌人生命低于 {:.1}% 时伤害 +{pct:.1}%", s * 100.),
            Kind::Healthy => format!("敌人生命高于 {:.1}% 时伤害 +{pct:.1}%", s * 100.),
            Kind::IsolatedCrit => format!("目标 {s} 码内无其他敌人时暴击率 +{pct:.1}%"),
            Kind::ShieldGuard => format!("持盾时减伤 {pct:.1}%，怒气消耗降低 {:.1}%", s * 100.),
            Kind::ColdTarget => format!("寒冷或冰冻目标受到的伤害 +{pct:.1}%"),
            Kind::DisabledTarget => format!("对致盲、冰冻或昏迷目标的伤害 +{pct:.1}%"),
            Kind::GemStrength => format!("已装备的每颗镶嵌宝石使力量 +{pct:.1}%"),
            Kind::NearbyRegen => format!("{s} 码内每个敌人使生命回复速度 +{pct:.1}%"),
        }
    }
}

// Reductions compose on the remaining fraction of the original quantity.
fn combine(points: f32, fraction: f32) -> f32 {
    points + (100. - points).max(0.) * fraction
}

/// Derived once on loadout changes. No equipment scan in the hit loop.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bonuses {
    pub(crate) fury_per_second: Option<f32>,
    pub(crate) wrath_on_block: f32,
    pub(crate) primary_hatred: f32,
    pub(crate) primary_wrath: f32,
    close: Option<(f32, f32)>,
    distant: Option<(f32, f32)>,
    wounded: Option<(f32, f32)>,
    healthy: Option<(f32, f32)>,
    pub(crate) isolated_crit: Option<(f32, f32)>,
    pub(crate) nearby_regen: Option<(f32, f32)>,
    cold_target: f32,
    disabled_target: f32,
}

impl Bonuses {
    /// Multiple statuses in the same condition award the bonus only once.
    pub(crate) fn control(self, chilled: bool, frozen: bool, blind: bool, stunned: bool) -> f32 {
        let cold = if chilled || frozen {
            self.cold_target
        } else {
            0.
        };
        let disabled = if blind || frozen || stunned {
            self.disabled_target
        } else {
            0.
        };
        (1. + cold) * (1. + disabled)
    }
    pub fn damage(self, distance_squared: f32, hp: f32, max_hp: f32) -> f32 {
        let mut mult = 1.;
        if let Some((limit, v)) = self.close {
            if distance_squared <= limit {
                mult *= 1. + v;
            }
        }
        if let Some((limit, v)) = self.distant {
            if distance_squared > limit {
                mult *= 1. + v;
            }
        }
        if let Some((limit, v)) = self.wounded {
            if hp > 0. && max_hp > 0. && hp / max_hp < limit {
                mult *= 1. + v;
            }
        }
        if let Some((limit, v)) = self.healthy {
            if max_hp > 0. && hp / max_hp > limit {
                mult *= 1. + v;
            }
        }
        mult
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_rules_are_class_specific_and_preserve_kind_indices() {
        for (i, &kind) in Kind::ALL.iter().enumerate() {
            assert_eq!(kind as usize, i);
        }
        for (kind, class, secondary) in [
            (Kind::PrimaryHatred, HeroClass::DemonHunter, 0.),
            (Kind::PrimaryWrath, HeroClass::Crusader, 25.),
        ] {
            let rule = Rule {
                class,
                kind,
                value: 5.,
                secondary,
                grant: None,
            };
            assert!(rule.valid());
            assert!(!Rule {
                class: HeroClass::Monk,
                ..rule
            }
            .valid());
            for value in [0., -1., 101., f32::NAN, f32::INFINITY] {
                assert!(!Rule { value, ..rule }.valid());
            }
            for s in [25. - secondary, -1., 1001., f32::NAN] {
                assert!(!Rule {
                    secondary: s,
                    ..rule
                }
                .valid());
            }
        }
    }

    #[test]
    fn distance_and_health_thresholds_use_the_current_target() {
        let mut s = DerivedStats::default();
        for (kind, value, secondary) in [
            (Kind::Close, 0.3, 15.),
            (Kind::Distant, 0.35, 30.),
            (Kind::Wounded, 0.4, 0.3),
        ] {
            let r = Rule {
                class: HeroClass::Wizard,
                kind,
                value,
                secondary,
                grant: None,
            };
            assert!(r.valid());
            r.apply(&mut s);
        }
        assert_eq!(s.passives.damage(225., 30., 100.), 1.3);
        assert_eq!(s.passives.damage(226., 30.01, 100.), 1.);
        assert_eq!(s.passives.damage(900., 29., 100.), 1.4);
        assert_eq!(s.passives.damage(901., 100., 100.), 1.35);
        assert_eq!(s.passives.damage(1000., 29., 100.), 1.35 * 1.4);
        s.passives.healthy = Some((0.75, 0.4));
        assert_eq!(s.passives.damage(400., 75., 100.), 1.);
        assert_eq!(s.passives.damage(400., 75.1, 100.), 1.4);
        assert_eq!(s.passives.damage(400., 75., 0.), 1.);
    }
}
